/*
 * Copyright 2014-2016 Advanced Micro Devices, Inc.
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
//! GMC v6 register programming as pure write lists.
//!
//! Ported from Linux amdgpu gmc_v6_0.c (MIT, notice above), register
//! fields from gmc_6_0_sh_mask.h: `gmc_v6_0_mc_program` (minus the VGA lock-out, which is a
//! read-modify-write the daemon does when a display is present, and the MC
//! idle waits), `gmc_v6_0_gart_enable` (including
//! `gmc_v6_0_set_fault_enable_default`'s read-modify-write, modelled as the
//! second VM_CONTEXT1_CNTL write) and `gmc_v6_0_flush_gpu_tlb`.
use alloc::vec::Vec;

use super::layout::{McLayout, VmConfig};
use super::regs::{self, ctx, l1_tlb, l2};
use crate::reg::{fits_40_bits, shifted_u32, RegWrite};

/// Number of VMIDs (AMDGPU_NUM_VMID).
pub const NUM_VMID: u32 = 16;
/// Largest page-table block size VM_CONTEXT1_CNTL can encode (9 + 15).
const MAX_BLOCK_SIZE: u32 = 24;
/// L2_CACHE_BIGK_FRAGMENT_SIZE is 5 bits.
const MAX_FRAGMENT_SIZE: u32 = 31;

/// Why a write list could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramError {
    /// An address is not 4 KiB aligned.
    Misaligned,
    /// An address does not fit in 40 bits.
    AddressTooHigh,
    /// The VM geometry cannot be encoded in the context registers.
    BadVmConfig,
}

/// Inputs to [`gart_enable_writes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GartParams {
    /// MC address of the GART page table (a VRAM BO).
    pub table_addr: u64,
    /// DMA address of the dummy page faults are redirected to.
    pub dummy_page_addr: u64,
    /// Enable the VM_CONTEXT1 protection-fault defaults (Linux: unless
    /// `amdgpu_vm_fault_stop == AMDGPU_VM_FAULT_STOP_ALWAYS`).
    pub fault_enable_default: bool,
}

/// A 4 KiB-aligned 40-bit address as a page-number register value.
fn page_reg(addr: u64) -> Result<u32, ProgramError> {
    if !addr.is_multiple_of(4096) {
        return Err(ProgramError::Misaligned);
    }
    if !fits_40_bits(addr) {
        return Err(ProgramError::AddressTooHigh);
    }
    shifted_u32(addr, 12).ok_or(ProgramError::AddressTooHigh)
}

/// `addr >> shift` truncated to 32 bits, as WREG32 would.
fn reg_bits(addr: u64, shift: u32) -> u32 {
    // Truncation is what the hardware register write does in Linux.
    (addr >> shift) as u32
}

/// `gmc_v6_0_mc_program`: clear HDP, then the system aperture (VRAM) with
/// `scratch_gpu_addr` (adev->mem_scratch) as the default page, AGP off.
pub fn mc_program_writes(
    layout: &McLayout,
    scratch_gpu_addr: u64,
) -> Result<Vec<RegWrite>, ProgramError> {
    let scratch = page_reg(scratch_gpu_addr)?;
    let mut out = Vec::with_capacity(32 * 5 + 7);
    for group in 0..32 {
        for r in 0..5 {
            out.push(RegWrite::new(regs::HDP_INIT_BASE + group * 6 + r, 0));
        }
    }
    out.push(RegWrite::new(regs::HDP_REG_COHERENCY_FLUSH_CNTL, 0));
    out.extend([
        RegWrite::new(
            regs::MC_VM_SYSTEM_APERTURE_LOW_ADDR,
            reg_bits(layout.vram_start, 12),
        ),
        RegWrite::new(
            regs::MC_VM_SYSTEM_APERTURE_HIGH_ADDR,
            reg_bits(layout.vram_end, 12),
        ),
        RegWrite::new(regs::MC_VM_SYSTEM_APERTURE_DEFAULT_ADDR, scratch),
        RegWrite::new(regs::MC_VM_AGP_BASE, 0),
        RegWrite::new(regs::MC_VM_AGP_TOP, reg_bits(layout.agp_end, 22)),
        RegWrite::new(regs::MC_VM_AGP_BOT, reg_bits(layout.agp_start, 22)),
    ]);
    Ok(out)
}

fn check_vm(vm: &VmConfig) -> Result<u32, ProgramError> {
    let ok = (9..=MAX_BLOCK_SIZE).contains(&vm.block_size)
        && vm.fragment_size <= MAX_FRAGMENT_SIZE
        && vm.max_pfn >= 1;
    let last_pfn = vm.max_pfn.checked_sub(1).map(u32::try_from);
    match last_pfn {
        Some(Ok(last)) if ok => Ok(last),
        _ => Err(ProgramError::BadVmConfig),
    }
}

/// L1 TLB and L2 cache setup.
fn tlb_and_l2(fragment_size: u32) -> [RegWrite; 4] {
    let tlb = l1_tlb::GART_ENABLE_MAGIC
        | l1_tlb::ENABLE_L1_TLB
        | l1_tlb::ENABLE_L1_FRAGMENT_PROCESSING
        | l1_tlb::SYSTEM_ACCESS_MODE_MASK
        | l1_tlb::ENABLE_ADVANCED_DRIVER_MODEL;
    let l2_cntl = l2::ENABLE_L2_CACHE
        | l2::ENABLE_L2_FRAGMENT_PROCESSING
        | l2::ENABLE_L2_PTE_CACHE_LRU_UPDATE_BY_WRITE
        | l2::ENABLE_L2_PDE0_CACHE_LRU_UPDATE_BY_WRITE
        | (7 << l2::EFFECTIVE_L2_QUEUE_SIZE_SHIFT)
        | (1 << l2::CONTEXT1_IDENTITY_ACCESS_MODE_SHIFT);
    let l2_cntl3 = l2::L2_CACHE_BIGK_ASSOCIATIVITY
        | (fragment_size << l2::BANK_SELECT_SHIFT)
        | (fragment_size << l2::L2_CACHE_BIGK_FRAGMENT_SIZE_SHIFT);
    [
        RegWrite::new(regs::MC_VM_MX_L1_TLB_CNTL, tlb),
        RegWrite::new(regs::VM_L2_CNTL, l2_cntl),
        RegWrite::new(
            regs::VM_L2_CNTL2,
            l2::INVALIDATE_ALL_L1_TLBS | l2::INVALIDATE_L2_CACHE,
        ),
        RegWrite::new(regs::VM_L2_CNTL3, l2_cntl3),
    ]
}

/// Context 0: the kernel's GART, one flat level.
fn context0(layout: &McLayout, table: u32, dummy: u32) -> [RegWrite; 9] {
    let cntl = ctx::ENABLE_CONTEXT | ctx::RANGE_PROTECTION_FAULT_ENABLE_DEFAULT;
    let [z0, z1, z2] = regs::GART_ENABLE_ZEROED;
    [
        RegWrite::new(
            regs::VM_CONTEXT0_PAGE_TABLE_START_ADDR,
            reg_bits(layout.gart_start, 12),
        ),
        RegWrite::new(
            regs::VM_CONTEXT0_PAGE_TABLE_END_ADDR,
            reg_bits(layout.gart_end, 12),
        ),
        RegWrite::new(regs::VM_CONTEXT0_PAGE_TABLE_BASE_ADDR, table),
        RegWrite::new(regs::VM_CONTEXT0_PROTECTION_FAULT_DEFAULT_ADDR, dummy),
        RegWrite::new(regs::VM_CONTEXT0_CNTL2, 0),
        RegWrite::new(regs::VM_CONTEXT0_CNTL, cntl),
        RegWrite::new(z0, 0),
        RegWrite::new(z1, 0),
        RegWrite::new(z2, 0),
    ]
}

/// Contexts 1..15: per-process VMs, PD + PT.
fn contexts1_15(
    vm: &VmConfig,
    last_pfn: u32,
    table: u32,
    dummy: u32,
    faults: bool,
) -> Vec<RegWrite> {
    let mut out = Vec::with_capacity(22);
    out.push(RegWrite::new(regs::VM_CONTEXT1_PAGE_TABLE_START_ADDR, 0));
    out.push(RegWrite::new(
        regs::VM_CONTEXT1_PAGE_TABLE_END_ADDR,
        last_pfn,
    ));
    for vmid in 1..NUM_VMID {
        if let Some(reg) = vm_context_base_reg(vmid) {
            out.push(RegWrite::new(reg, table));
        }
    }
    let cntl = ctx::ENABLE_CONTEXT
        | (1 << ctx::PAGE_TABLE_DEPTH_SHIFT)
        | ((vm.block_size - 9) << ctx::PAGE_TABLE_BLOCK_SIZE_SHIFT);
    let with_faults = if faults {
        cntl | ctx::FAULT_ENABLE_DEFAULTS
    } else {
        cntl & !ctx::FAULT_ENABLE_DEFAULTS
    };
    out.extend([
        RegWrite::new(regs::VM_CONTEXT1_PROTECTION_FAULT_DEFAULT_ADDR, dummy),
        RegWrite::new(regs::VM_CONTEXT1_CNTL2, 4),
        RegWrite::new(regs::VM_CONTEXT1_CNTL, cntl),
        RegWrite::new(regs::VM_CONTEXT1_CNTL, with_faults),
    ]);
    out
}

/// `gmc_v6_0_gart_enable`: TLB/L2 setup, context 0 over the GART aperture,
/// contexts 1..15 pointed at the GART table until a VM is bound, then a
/// TLB flush of VMID 0.
pub fn gart_enable_writes(
    layout: &McLayout,
    vm: &VmConfig,
    params: &GartParams,
) -> Result<Vec<RegWrite>, ProgramError> {
    let table = page_reg(params.table_addr)?;
    let dummy = page_reg(params.dummy_page_addr)?;
    let last_pfn = check_vm(vm)?;
    let mut out = Vec::with_capacity(40);
    out.extend(tlb_and_l2(vm.fragment_size));
    out.extend(context0(layout, table, dummy));
    out.extend(contexts1_15(
        vm,
        last_pfn,
        table,
        dummy,
        params.fault_enable_default,
    ));
    out.extend(flush_tlb_write(0));
    Ok(out)
}

/// The page-table base register of `vmid` (0..15).
pub fn vm_context_base_reg(vmid: u32) -> Option<u32> {
    match vmid {
        0..=7 => Some(regs::VM_CONTEXT0_PAGE_TABLE_BASE_ADDR + vmid),
        8..=15 => Some(regs::VM_CONTEXT8_PAGE_TABLE_BASE_ADDR + vmid - 8),
        _ => None,
    }
}

/// `gmc_v6_0_flush_gpu_tlb`: VM_INVALIDATE_REQUEST bit `vmid`.
pub fn flush_tlb_write(vmid: u32) -> Option<RegWrite> {
    (vmid < NUM_VMID).then(|| RegWrite::new(regs::VM_INVALIDATE_REQUEST, 1 << vmid))
}
