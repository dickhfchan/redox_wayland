/*
 * Copyright 2014-2018 Advanced Micro Devices, Inc.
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
//! SI GPUVM page-table entry format.
//!
//! Ported from Linux amdgpu (MIT, notice above): the PTE
//! bits in amdgpu_vm.h, `gmc_v6_0_get_vm_pte` (SI drops EXECUTABLE and PRT),
//! `gmc_v6_0_get_vm_pde` (a PDE address is 4 KiB aligned and below 2^40),
//! `amdgpu_gmc_set_pte_pde` (address & pte_addr_mask | flags),
//! `amdgpu_ttm_tt_pde_flags` / `amdgpu_ttm_tt_pte_flags` (amdgpu_ttm.c) and
//! the mapping-flag filter of `amdgpu_vm_bo_update` (amdgpu_vm.c).
use super::VmError;
use crate::reg::fits_40_bits;

/// AMDGPU_PTE_VALID.
pub const VALID: u64 = 1 << 0;
/// AMDGPU_PTE_SYSTEM: the address is a system (DMA) address.
pub const SYSTEM: u64 = 1 << 1;
/// AMDGPU_PTE_SNOOPED: CPU-cache coherent access.
pub const SNOOPED: u64 = 1 << 2;
/// AMDGPU_PTE_EXECUTABLE (ignored on SI).
pub const EXECUTABLE: u64 = 1 << 4;
/// AMDGPU_PTE_READABLE.
pub const READABLE: u64 = 1 << 5;
/// AMDGPU_PTE_WRITEABLE.
pub const WRITEABLE: u64 = 1 << 6;
/// AMDGPU_PTE_PRT (ignored on SI).
pub const PRT: u64 = 1 << 51;
/// Shift of the 5-bit fragment field (AMDGPU_PTE_FRAG).
pub const FRAG_SHIFT: u32 = 7;
/// The fragment field.
pub const FRAG_MASK: u64 = 0x1F << FRAG_SHIFT;
/// `adev->gmc.pte_addr_mask` on SI.
pub const ADDR_MASK: u64 = 0x0000_00FF_FFFF_F000;

/// Flags a caller may pass; anything else (TMZ, address bits, high bits)
/// is rejected rather than silently written into the entry.
const ALLOWED: u64 = VALID | SYSTEM | SNOOPED | EXECUTABLE | READABLE | WRITEABLE | FRAG_MASK | PRT;
/// What `gmc_v6_0_get_vm_pte` clears.
const SI_UNSUPPORTED: u64 = EXECUTABLE | PRT;

/// `AMDGPU_PTE_FRAG(x)`: a fragment of 2^x pages (x is masked to 5 bits).
pub const fn frag(x: u32) -> u64 {
    ((x as u64) & 0x1F) << FRAG_SHIFT
}

/// `AMDGPU_VM_PAGE_*` flags of a GEM_VA mapping (amdgpu_drm.h).
pub mod va_flags {
    /// AMDGPU_VM_PAGE_READABLE.
    pub const READABLE: u32 = 1 << 1;
    /// AMDGPU_VM_PAGE_WRITEABLE.
    pub const WRITEABLE: u32 = 1 << 2;
    /// AMDGPU_VM_PAGE_EXECUTABLE.
    pub const EXECUTABLE: u32 = 1 << 3;
    /// AMDGPU_VM_PAGE_PRT.
    pub const PRT: u32 = 1 << 4;
}

fn check_addr(addr: u64) -> Result<(), VmError> {
    if addr & 0xFFF != 0 {
        return Err(VmError::Misaligned);
    }
    if !fits_40_bits(addr) {
        return Err(VmError::AddressTooHigh);
    }
    Ok(())
}

/// A PTE for the 4 KiB page at `addr` (VRAM offset, or DMA address with
/// [`SYSTEM`]).
pub fn encode_pte(addr: u64, flags: u64) -> Result<u64, VmError> {
    if flags & !ALLOWED != 0 {
        return Err(VmError::BadFlags);
    }
    check_addr(addr)?;
    Ok(addr | (flags & !SI_UNSUPPORTED))
}

/// A PDE pointing at a page table at MC address `pt_addr` (in VRAM).
pub fn encode_pde(pt_addr: u64) -> Result<u64, VmError> {
    check_addr(pt_addr)?;
    Ok(pt_addr | VALID)
}

/// The fields of a PTE or PDE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    /// Page (or page-table) address.
    pub addr: u64,
    /// [`VALID`].
    pub valid: bool,
    /// [`SYSTEM`].
    pub system: bool,
    /// [`SNOOPED`].
    pub snooped: bool,
    /// [`READABLE`].
    pub readable: bool,
    /// [`WRITEABLE`].
    pub writable: bool,
    /// Fragment field (log2 pages).
    pub fragment: u32,
}

/// Split an entry into its fields.
pub fn decode(entry: u64) -> Decoded {
    let fragment = (entry & FRAG_MASK) >> FRAG_SHIFT;
    Decoded {
        addr: entry & ADDR_MASK,
        valid: entry & VALID != 0,
        system: entry & SYSTEM != 0,
        snooped: entry & SNOOPED != 0,
        readable: entry & READABLE != 0,
        writable: entry & WRITEABLE != 0,
        fragment: u32::try_from(fragment).unwrap_or(0),
    }
}

/// Where a BO's pages live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    /// Local VRAM.
    Vram,
    /// System pages through the GART; `cached` is TTM's `ttm_cached`.
    Gtt {
        /// CPU-cached pages are mapped snooped.
        cached: bool,
    },
}

/// `amdgpu_ttm_tt_pte_flags` for a BO in `domain` (gart_pte_flags is 0 on SI).
pub fn bo_pte_flags(domain: Domain, read_only: bool) -> u64 {
    let mut flags = VALID | READABLE;
    if let Domain::Gtt { cached } = domain {
        flags |= SYSTEM;
        if cached {
            flags |= SNOOPED;
        }
    }
    if !read_only {
        flags |= WRITEABLE;
    }
    flags
}

/// `amdgpu_vm_bo_update`: a mapping without AMDGPU_VM_PAGE_READABLE /
/// WRITEABLE loses that PTE bit. Other mapping flags never add bits on SI.
pub fn mapping_pte_flags(bo_flags: u64, mapping_flags: u32) -> u64 {
    let mut flags = bo_flags;
    if mapping_flags & va_flags::READABLE == 0 {
        flags &= !READABLE;
    }
    if mapping_flags & va_flags::WRITEABLE == 0 {
        flags &= !WRITEABLE;
    }
    flags
}
