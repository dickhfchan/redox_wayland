/*
 * Copyright 2022 Advanced Micro Devices, Inc.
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
//! GPUVM geometry and the page-table walk.
//!
//! Ported from Linux amdgpu amdgpu_vm_pt.c (GPL-2.0 OR MIT, used under MIT;
//! notice above): `amdgpu_vm_pt_level_shift`,
//! `amdgpu_vm_pt_num_entries` and `amdgpu_vm_pt_size` for SI's two levels
//! (root PDB0 + PTB). The walk mirrors what the VM L2 does in hardware.
use super::pte::{ADDR_MASK, VALID};
use super::VmError;
use crate::gmc::VmConfig;

/// SI VM addresses are at most 40 bits: 2^28 pages.
const MAX_PFN_LIMIT: u64 = 1 << 28;
const GPU_PAGE_SHIFT: u32 = 12;

/// Geometry of one SI VM: a page directory of PDEs, each pointing at a
/// page table of 2^block_size PTEs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmLayout {
    block_size: u32,
    max_pfn: u64,
    fragment_size: u32,
}

impl VmLayout {
    /// Validate a geometry: block size 9..=24 (VM_CONTEXT1_CNTL field),
    /// 1..=2^28 pages, fragment size up to 31.
    pub fn new(block_size: u32, max_pfn: u64, fragment_size: u32) -> Result<Self, VmError> {
        let ok = (9..=24).contains(&block_size)
            && (1..=MAX_PFN_LIMIT).contains(&max_pfn)
            && fragment_size <= 31;
        if !ok {
            return Err(VmError::BadLayout);
        }
        Ok(Self {
            block_size,
            max_pfn,
            fragment_size,
        })
    }

    /// From the VM manager configuration.
    pub fn from_config(cfg: &VmConfig) -> Result<Self, VmError> {
        Self::new(cfg.block_size, cfg.max_pfn, cfg.fragment_size)
    }

    /// log2 of PTEs per page table.
    pub const fn block_size(&self) -> u32 {
        self.block_size
    }

    /// Largest PTE fragment, log2 pages.
    pub const fn fragment_size(&self) -> u32 {
        self.fragment_size
    }

    /// PTEs per page table.
    pub const fn pt_entries(&self) -> u64 {
        1 << self.block_size
    }

    /// PDEs in the page directory (rounded up).
    pub const fn pd_entries(&self) -> u64 {
        self.max_pfn.div_ceil(self.pt_entries())
    }

    /// Page-directory size in bytes, 4 KiB aligned.
    pub const fn pd_bytes(&self) -> u64 {
        (self.pd_entries() * 8).next_multiple_of(4096)
    }

    /// Page-table size in bytes, 4 KiB aligned.
    pub const fn pt_bytes(&self) -> u64 {
        (self.pt_entries() * 8).next_multiple_of(4096)
    }

    /// First VA past the VM.
    pub const fn va_limit(&self) -> u64 {
        self.max_pfn << GPU_PAGE_SHIFT
    }

    /// Number of GPU pages in the VM.
    pub const fn max_pfn(&self) -> u64 {
        self.max_pfn
    }

    /// PDE index for `va`.
    pub const fn pde_index(&self, va: u64) -> u64 {
        (va >> GPU_PAGE_SHIFT) >> self.block_size
    }

    /// PTE index inside its page table for `va`.
    pub const fn pte_index(&self, va: u64) -> u64 {
        (va >> GPU_PAGE_SHIFT) & (self.pt_entries() - 1)
    }
}

/// What a walk found for one address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Translation {
    /// Target address, including the offset inside the page.
    pub addr: u64,
    /// The non-address bits of the PTE.
    pub flags: u64,
}

/// Why a walk stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkError {
    /// The address is outside the VM.
    OutOfRange,
    /// The PDE is not valid.
    PdeNotValid,
    /// The PTE is not valid.
    PteNotValid,
    /// `read` could not supply an entry.
    Unreadable,
}

/// Translate `va` through the directory at `pd_addr`; `read(table, index)`
/// returns the 64-bit entry `index` of the table at MC address `table`.
pub fn walk(
    layout: &VmLayout,
    pd_addr: u64,
    va: u64,
    read: &dyn Fn(u64, u64) -> Option<u64>,
) -> Result<Translation, WalkError> {
    if va >= layout.va_limit() {
        return Err(WalkError::OutOfRange);
    }
    let pde = read(pd_addr, layout.pde_index(va)).ok_or(WalkError::Unreadable)?;
    if pde & VALID == 0 {
        return Err(WalkError::PdeNotValid);
    }
    let pte = read(pde & ADDR_MASK, layout.pte_index(va)).ok_or(WalkError::Unreadable)?;
    if pte & VALID == 0 {
        return Err(WalkError::PteNotValid);
    }
    Ok(Translation {
        addr: (pte & ADDR_MASK) | (va & 0xFFF),
        flags: pte & !ADDR_MASK,
    })
}
