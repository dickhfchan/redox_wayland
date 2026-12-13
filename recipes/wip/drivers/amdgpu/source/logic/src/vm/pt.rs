/*
 * Copyright 2008-2022 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 * Copyright 2009 Jerome Glisse.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! Building the PDE/PTE writes for a VM mapping.
//!
//! Ported from Linux amdgpu (MIT, and amdgpu_vm_pt.c's GPL-2.0 OR MIT
//! used under MIT; notice above): `amdgpu_vm_pte_fragment` and the
//! `amdgpu_vm_ptes_update` loop (amdgpu_vm_pt.c), `amdgpu_vm_pde_update`.
//! Instead of allocating page tables itself, [`PageTables`] reports which
//! are missing ([`PageTables::missing_pts`]) and the caller supplies them
//! ([`PageTables::add_pt`]); [`PageTables::map`] then has no side effects.
//! Writes come as runs, like `amdgpu_vm_update_funcs.update(pe, addr,
//! count, incr, flags)`.
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::layout::VmLayout;
use super::pte::{encode_pde, encode_pte, frag, FRAG_MASK};
use super::VmError;
use crate::reg::fits_40_bits;

const PAGE: u64 = 4096;

/// What backs a mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing<'a> {
    /// Physically contiguous memory from this address (VRAM offset).
    Contiguous(u64),
    /// One address per 4 KiB page (system pages, DMA addresses).
    Pages(&'a [u64]),
}

/// A VA range to map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mapping<'a> {
    /// GPU virtual address (4 KiB aligned).
    pub va: u64,
    /// Bytes (4 KiB multiple, non-zero).
    pub size: u64,
    /// Target memory.
    pub backing: Backing<'a>,
    /// PTE flags (see [`super::pte`]); no fragment bits.
    pub flags: u64,
}

/// Entries `index .. index + count` of the table at MC address `table`;
/// entry `index + i` gets `value + i * step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableWrite {
    /// MC address of the PD or PT.
    pub table: u64,
    /// First entry.
    pub index: u64,
    /// Number of entries.
    pub count: u64,
    /// Value of the first entry.
    pub value: u64,
    /// Increment per entry (4096 for contiguous runs, 0 for clears).
    pub step: u64,
}

impl TableWrite {
    /// The `(index, value)` pairs this run writes.
    pub fn entries(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        (0..self.count).map(|i| {
            let value = self.value.wrapping_add(i.wrapping_mul(self.step));
            (self.index.wrapping_add(i), value)
        })
    }
}

/// The page directory of one VM and the page tables hanging off it.
#[derive(Debug, Clone)]
pub struct PageTables {
    layout: VmLayout,
    pd_addr: u64,
    pts: BTreeMap<u64, u64>,
}

/// The largest fragment for pfns `start..end` backed from `phys_pfn`:
/// `amdgpu_vm_pte_fragment`, also limited by the physical alignment.
fn fragment(start: u64, end: u64, phys_pfn: u64, max_frag: u32) -> (u32, u64) {
    let align = start.trailing_zeros().min(phys_pfn.trailing_zeros());
    let frag = align.min((end - start).ilog2());
    if frag >= max_frag {
        (max_frag, end & !((1u64 << max_frag) - 1))
    } else {
        (frag, start + (1 << frag))
    }
}

impl PageTables {
    /// A VM whose page directory is at MC address `pd_addr`.
    pub fn new(layout: VmLayout, pd_addr: u64) -> Result<Self, VmError> {
        if !pd_addr.is_multiple_of(PAGE) {
            return Err(VmError::Misaligned);
        }
        let end = pd_addr.checked_add(layout.pd_bytes());
        if !end.is_some_and(|e| fits_40_bits(e - 1)) {
            return Err(VmError::AddressTooHigh);
        }
        Ok(Self {
            layout,
            pd_addr,
            pts: BTreeMap::new(),
        })
    }

    /// The geometry.
    pub const fn layout(&self) -> &VmLayout {
        &self.layout
    }

    /// MC address of the page directory.
    pub const fn pd_addr(&self) -> u64 {
        self.pd_addr
    }

    /// MC address of page table `pde_index`, if present.
    pub fn pt_addr(&self, pde_index: u64) -> Option<u64> {
        self.pts.get(&pde_index).copied()
    }

    /// Validate `va .. va + size` and return its first pfn and page count.
    fn check_range(&self, va: u64, size: u64) -> Result<(u64, u64), VmError> {
        if !va.is_multiple_of(PAGE) || !size.is_multiple_of(PAGE) {
            return Err(VmError::Misaligned);
        }
        if size == 0 {
            return Err(VmError::ZeroSize);
        }
        match va.checked_add(size) {
            Some(end) if end <= self.layout.va_limit() => Ok((va / PAGE, size / PAGE)),
            _ => Err(VmError::OutOfRange),
        }
    }

    /// PDE indices of `va .. va + size` that have no page table yet.
    pub fn missing_pts(&self, va: u64, size: u64) -> Result<Vec<u64>, VmError> {
        let (pfn, pages) = self.check_range(va, size)?;
        let bs = self.layout.block_size();
        let (first, last) = (pfn >> bs, (pfn + pages - 1) >> bs);
        Ok((first..=last)
            .filter(|i| !self.pts.contains_key(i))
            .collect())
    }

    /// Record page table `pde_index` at MC address `pt_addr` (a zeroed
    /// buffer of [`VmLayout::pt_bytes`]); returns the PDE write.
    pub fn add_pt(&mut self, pde_index: u64, pt_addr: u64) -> Result<TableWrite, VmError> {
        if pde_index >= self.layout.pd_entries() {
            return Err(VmError::OutOfRange);
        }
        if self.pts.contains_key(&pde_index) {
            return Err(VmError::PageTableExists);
        }
        let value = encode_pde(pt_addr)?;
        self.pts.insert(pde_index, pt_addr);
        Ok(TableWrite {
            table: self.pd_addr,
            index: pde_index,
            count: 1,
            value,
            step: 0,
        })
    }

    /// The PTE writes for `m`. Every page table it touches must exist.
    pub fn map(&self, m: &Mapping<'_>) -> Result<Vec<TableWrite>, VmError> {
        let (pfn, pages) = self.check_range(m.va, m.size)?;
        if m.flags & FRAG_MASK != 0 {
            return Err(VmError::BadFlags);
        }
        encode_pte(0, m.flags)?;
        check_backing(&m.backing, pages)?;
        if let Some(&idx) = self.missing_pts(m.va, m.size)?.first() {
            return Err(VmError::MissingPageTable(idx));
        }
        let mut out = Vec::new();
        match m.backing {
            Backing::Contiguous(phys) => {
                self.map_contiguous(&mut out, pfn, pages, phys, m.flags)?
            }
            Backing::Pages(list) => self.map_pages(&mut out, pfn, list, m.flags)?,
        }
        Ok(out)
    }

    /// Writes that clear `va .. va + size`; ranges without a page table
    /// are skipped (nothing is mapped there).
    pub fn unmap(&self, va: u64, size: u64) -> Result<Vec<TableWrite>, VmError> {
        let (pfn, pages) = self.check_range(va, size)?;
        let mut out = Vec::new();
        let (mut cur, end) = (pfn, pfn + pages);
        while cur < end {
            let n = self.run_len(cur, end - cur);
            if let Some(table) = self.pt_addr(cur >> self.layout.block_size()) {
                out.push(self.pte_run(table, cur, n, 0, 0));
            }
            cur += n;
        }
        Ok(out)
    }

    fn map_contiguous(
        &self,
        out: &mut Vec<TableWrite>,
        pfn: u64,
        pages: u64,
        phys: u64,
        flags: u64,
    ) -> Result<(), VmError> {
        let (end, max_frag) = (pfn + pages, self.layout.fragment_size());
        let mut cur = pfn;
        while cur < end {
            let phys_at = phys + (cur - pfn) * PAGE;
            let (f, frag_end) = fragment(cur, end, phys_at / PAGE, max_frag);
            let value = encode_pte(phys_at, flags | frag(f))?;
            self.emit(out, cur, frag_end - cur, value, PAGE)?;
            cur = frag_end;
        }
        Ok(())
    }

    fn map_pages(
        &self,
        out: &mut Vec<TableWrite>,
        pfn: u64,
        list: &[u64],
        flags: u64,
    ) -> Result<(), VmError> {
        let mut i = 0;
        while let Some(&first) = list.get(i) {
            // Coalesce physically consecutive pages into one run.
            let mut n = 1;
            while list.get(i + n) == Some(&(first + n as u64 * PAGE)) {
                n += 1;
            }
            let value = encode_pte(first, flags)?;
            self.emit(out, pfn + i as u64, n as u64, value, PAGE)?;
            i += n;
        }
        Ok(())
    }

    /// Pages from `pfn` (at most `count`) that stay inside one page table.
    fn run_len(&self, pfn: u64, count: u64) -> u64 {
        let left = self.layout.pt_entries() - (pfn & (self.layout.pt_entries() - 1));
        count.min(left)
    }

    fn pte_run(&self, table: u64, pfn: u64, count: u64, value: u64, step: u64) -> TableWrite {
        TableWrite {
            table,
            index: pfn & (self.layout.pt_entries() - 1),
            count,
            value,
            step,
        }
    }

    /// Split a run of PTEs at page-table boundaries.
    fn emit(
        &self,
        out: &mut Vec<TableWrite>,
        mut pfn: u64,
        mut count: u64,
        mut value: u64,
        step: u64,
    ) -> Result<(), VmError> {
        while count > 0 {
            let idx = pfn >> self.layout.block_size();
            let table = self.pt_addr(idx).ok_or(VmError::MissingPageTable(idx))?;
            let n = self.run_len(pfn, count);
            out.push(self.pte_run(table, pfn, n, value, step));
            (pfn, count, value) = (pfn + n, count - n, value + n * step);
        }
        Ok(())
    }
}

fn check_backing(backing: &Backing<'_>, pages: u64) -> Result<(), VmError> {
    let check = |addr: u64, n: u64| {
        if !addr.is_multiple_of(PAGE) {
            return Err(VmError::Misaligned);
        }
        match addr.checked_add(n * PAGE) {
            Some(end) if fits_40_bits(end - 1) => Ok(()),
            _ => Err(VmError::AddressTooHigh),
        }
    };
    match backing {
        Backing::Contiguous(phys) => check(*phys, pages),
        Backing::Pages(list) => {
            if list.len() as u64 != pages {
                return Err(VmError::BadPageList);
            }
            list.iter().try_for_each(|p| check(*p, 1))
        }
    }
}
