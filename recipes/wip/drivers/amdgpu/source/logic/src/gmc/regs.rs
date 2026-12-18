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
//! GMC v6 register numbers (dword indices) and fields used by M2, from
//! asic_reg/gmc/gmc_6_0_d.h, gmc_6_0_sh_mask.h and bif/bif_3_0_d.h.
#![allow(missing_docs)]

pub const MC_VM_FB_LOCATION: u32 = 0x0809;
pub const MC_VM_AGP_TOP: u32 = 0x080A;
pub const MC_VM_AGP_BOT: u32 = 0x080B;
pub const MC_VM_AGP_BASE: u32 = 0x080C;
pub const MC_VM_SYSTEM_APERTURE_LOW_ADDR: u32 = 0x080D;
pub const MC_VM_SYSTEM_APERTURE_HIGH_ADDR: u32 = 0x080E;
pub const MC_VM_SYSTEM_APERTURE_DEFAULT_ADDR: u32 = 0x080F;
pub const MC_VM_MX_L1_TLB_CNTL: u32 = 0x0819;
pub const HDP_REG_COHERENCY_FLUSH_CNTL: u32 = 0x1528;
/// First of the 32 groups of 5 HDP registers cleared by gmc_v6_0_mc_program.
pub const HDP_INIT_BASE: u32 = 0x0B05;

pub const VM_L2_CNTL: u32 = 0x0500;
pub const VM_L2_CNTL2: u32 = 0x0501;
pub const VM_L2_CNTL3: u32 = 0x0502;
pub const VM_CONTEXT0_CNTL: u32 = 0x0504;
pub const VM_CONTEXT1_CNTL: u32 = 0x0505;
pub const VM_CONTEXT0_CNTL2: u32 = 0x050C;
pub const VM_CONTEXT1_CNTL2: u32 = 0x050D;
pub const VM_CONTEXT8_PAGE_TABLE_BASE_ADDR: u32 = 0x050E;
pub const VM_INVALIDATE_REQUEST: u32 = 0x051E;
pub const VM_CONTEXT0_PROTECTION_FAULT_DEFAULT_ADDR: u32 = 0x0546;
pub const VM_CONTEXT1_PROTECTION_FAULT_DEFAULT_ADDR: u32 = 0x0547;
pub const VM_CONTEXT0_PAGE_TABLE_BASE_ADDR: u32 = 0x054F;
pub const VM_CONTEXT0_PAGE_TABLE_START_ADDR: u32 = 0x0557;
pub const VM_CONTEXT1_PAGE_TABLE_START_ADDR: u32 = 0x0558;
pub const VM_CONTEXT0_PAGE_TABLE_END_ADDR: u32 = 0x055F;
pub const VM_CONTEXT1_PAGE_TABLE_END_ADDR: u32 = 0x0560;
pub const VM_CONTEXT1_PROTECTION_FAULT_STATUS: u32 = 0x0537;
pub const VM_CONTEXT1_PROTECTION_FAULT_ADDR: u32 = 0x053F;
/// Unnamed registers gmc_v6_0_gart_enable zeroes (0x575..=0x577).
pub const GART_ENABLE_ZEROED: [u32; 3] = [0x0575, 0x0576, 0x0577];

/// MC_VM_MX_L1_TLB_CNTL fields.
pub mod l1_tlb {
    pub const ENABLE_L1_TLB: u32 = 0x1;
    pub const ENABLE_L1_FRAGMENT_PROCESSING: u32 = 0x2;
    pub const SYSTEM_ACCESS_MODE_MASK: u32 = 0x18;
    pub const ENABLE_ADVANCED_DRIVER_MODEL: u32 = 0x40;
    /// The undocumented `0xA << 7` gmc_v6_0_gart_enable ORs in.
    pub const GART_ENABLE_MAGIC: u32 = 0xA << 7;
}

/// VM_L2_CNTL / VM_L2_CNTL2 / VM_L2_CNTL3 fields.
pub mod l2 {
    pub const ENABLE_L2_CACHE: u32 = 0x1;
    pub const ENABLE_L2_FRAGMENT_PROCESSING: u32 = 0x2;
    pub const ENABLE_L2_PTE_CACHE_LRU_UPDATE_BY_WRITE: u32 = 0x200;
    pub const ENABLE_L2_PDE0_CACHE_LRU_UPDATE_BY_WRITE: u32 = 0x400;
    pub const EFFECTIVE_L2_QUEUE_SIZE_SHIFT: u32 = 15;
    pub const CONTEXT1_IDENTITY_ACCESS_MODE_SHIFT: u32 = 19;
    pub const INVALIDATE_ALL_L1_TLBS: u32 = 0x1;
    pub const INVALIDATE_L2_CACHE: u32 = 0x2;
    pub const BANK_SELECT_SHIFT: u32 = 0;
    pub const L2_CACHE_BIGK_FRAGMENT_SIZE_SHIFT: u32 = 15;
    pub const L2_CACHE_BIGK_ASSOCIATIVITY: u32 = 0x10_0000;
}

/// VM_CONTEXT0_CNTL / VM_CONTEXT1_CNTL fields.
pub mod ctx {
    pub const ENABLE_CONTEXT: u32 = 0x1;
    pub const PAGE_TABLE_DEPTH_SHIFT: u32 = 1;
    pub const RANGE_PROTECTION_FAULT_ENABLE_DEFAULT: u32 = 0x10;
    pub const DUMMY_PAGE_PROTECTION_FAULT_ENABLE_DEFAULT: u32 = 0x80;
    pub const PDE0_PROTECTION_FAULT_ENABLE_DEFAULT: u32 = 0x400;
    pub const VALID_PROTECTION_FAULT_ENABLE_DEFAULT: u32 = 0x2000;
    pub const READ_PROTECTION_FAULT_ENABLE_DEFAULT: u32 = 0x1_0000;
    pub const WRITE_PROTECTION_FAULT_ENABLE_DEFAULT: u32 = 0x8_0000;
    pub const PAGE_TABLE_BLOCK_SIZE_SHIFT: u32 = 24;
    /// The bits gmc_v6_0_set_fault_enable_default sets or clears.
    pub const FAULT_ENABLE_DEFAULTS: u32 = RANGE_PROTECTION_FAULT_ENABLE_DEFAULT
        | DUMMY_PAGE_PROTECTION_FAULT_ENABLE_DEFAULT
        | PDE0_PROTECTION_FAULT_ENABLE_DEFAULT
        | VALID_PROTECTION_FAULT_ENABLE_DEFAULT
        | READ_PROTECTION_FAULT_ENABLE_DEFAULT
        | WRITE_PROTECTION_FAULT_ENABLE_DEFAULT;
}
