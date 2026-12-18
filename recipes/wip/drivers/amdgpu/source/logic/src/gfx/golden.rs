/*
 * Copyright 2008 Advanced Micro Devices, Inc.
 * Copyright 2015 Advanced Micro Devices, Inc.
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
//! SI golden register settings: the per-chip `(reg, and_mask, or_mask)`
//! tables and how they are applied.
//!
//! Ported from Linux amdgpu (MIT, notice above): si.c
//! `pitcairn_golden_registers`, `pitcairn_golden_rlc_registers`,
//! `pitcairn_mgcg_cgcg_init` and `si_init_golden_registers` (Pitcairn
//! only), and amdgpu_device.c `amdgpu_device_program_register_sequence`.
//! Register numbers are dword indices from gfx_6_0_d.h, gmc_6_0_d.h,
//! dce_6_0_d.h, oss_1_0_d.h and bif_3_0_d.h (named per row); the raw
//! offsets si.c itself writes as numbers are kept as they are.
//!
//! Applying a row (`amdgpu_device_program_register_sequence`, family
//! before AMDGPU_FAMILY_AI as SI is): when `and_mask == 0xffffffff` write
//! `or_mask` without reading; otherwise `(old & !and_mask) | or_mask`.
//! The `or_mask` is *not* masked with `and_mask` on SI (only AI and later
//! do that), and several Pitcairn rows rely on it, e.g. mmCB_HW_CONTROL
//! (and 0x00010000, or 0x00018208) and mmPA_SC_MODE_CNTL_1.
use alloc::vec::Vec;

use super::config::UnsupportedChip;
use crate::pci_ids::Chip;
use crate::step::RegStep;
use crate::RegWrite;

/// One golden-register row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoldenReg {
    /// Register (dword index).
    pub reg: u32,
    /// Bits replaced; `0xffffffff` means a plain write.
    pub and_mask: u32,
    /// Bits set after the `and_mask` bits are cleared.
    pub or_mask: u32,
}

impl GoldenReg {
    /// Shorthand constructor.
    pub const fn new(reg: u32, and_mask: u32, or_mask: u32) -> Self {
        Self {
            reg,
            and_mask,
            or_mask,
        }
    }

    /// The row as a register step: a write when `and_mask` is all ones,
    /// else a read-modify-write keeping `!and_mask` and setting `or_mask`.
    pub const fn step(&self) -> RegStep {
        if self.and_mask == u32::MAX {
            RegStep::Write(RegWrite::new(self.reg, self.or_mask))
        } else {
            RegStep::Modify {
                reg: self.reg,
                keep: !self.and_mask,
                set: self.or_mask,
            }
        }
    }
}

/// The value written for `row` when the register currently holds `old`.
pub const fn apply(row: &GoldenReg, old: u32) -> u32 {
    if row.and_mask == u32::MAX {
        row.or_mask
    } else {
        (old & !row.and_mask) | row.or_mask
    }
}

/// The tables `si_init_golden_registers` applies for `chip`, in order.
pub fn golden_tables(chip: Chip) -> Result<[&'static [GoldenReg]; 3], UnsupportedChip> {
    match chip {
        Chip::Pitcairn => Ok([
            PITCAIRN_GOLDEN_REGISTERS,
            PITCAIRN_GOLDEN_RLC_REGISTERS,
            PITCAIRN_MGCG_CGCG_INIT,
        ]),
        other => Err(UnsupportedChip(other)),
    }
}

/// `si_init_golden_registers` as register steps for the executor.
pub fn golden_steps(chip: Chip) -> Result<Vec<RegStep>, UnsupportedChip> {
    let tables = golden_tables(chip)?;
    Ok(tables
        .iter()
        .flat_map(|t| t.iter().map(GoldenReg::step))
        .collect())
}

const fn g(reg: u32, and_mask: u32, or_mask: u32) -> GoldenReg {
    GoldenReg::new(reg, and_mask, or_mask)
}

/// si.c `pitcairn_golden_registers` (32 rows).
#[rustfmt::skip]
pub const PITCAIRN_GOLDEN_REGISTERS: &[GoldenReg] = &[
    g(0x17BC, 0x00000030, 0x00000011), // mmAZALIA_SCLK_CONTROL (dce_6_0_d.h)
    g(0x2684, 0x00010000, 0x00018208), // mmCB_HW_CONTROL (gfx_6_0_d.h)
    g(0x260C, 0xffffffff, 0x00000000), // mmDB_DEBUG (gfx_6_0_d.h)
    g(0x260D, 0xf00fffff, 0x00000400), // mmDB_DEBUG2 (gfx_6_0_d.h)
    g(0x260E, 0x0002021c, 0x00020200), // mmDB_DEBUG3 (gfx_6_0_d.h)
    g(0x031E, 0x00000080, 0x00000000), // mmDCI_CLK_CNTL (dce_6_0_d.h)
    g(0x340C, 0x000300c0, 0x00800040), // raw offset in si.c
    g(0x360C, 0x000300c0, 0x00800040), // raw offset in si.c
    g(0x16EC, 0x000000f0, 0x00000070), // mmFBC_DEBUG_COMP (dce_6_0_d.h)
    g(0x16F0, 0x00200000, 0x50100000), // mmFBC_MISC (dce_6_0_d.h)
    g(0x1C0C, 0x31000311, 0x00000011), // mmDIG0_HDMI_CONTROL (dce_6_0_d.h)
    g(0x0AB9, 0x00073ffe, 0x000022a2), // mmMC_SEQ_PMG_PG_HWCNTL (gmc_6_0_d.h)
    g(0x0903, 0x000007ff, 0x00000000), // mmMC_XPB_P2P_BAR_CFG (gmc_6_0_d.h)
    g(0x2285, 0xf000001f, 0x00000007), // mmPA_CL_ENHANCE (gfx_6_0_d.h)
    g(0x22C9, 0xffffffff, 0x00ffffff), // mmPA_SC_FORCE_EOV_MAX_CNTS (gfx_6_0_d.h)
    g(0x22C4, 0x0000ff0f, 0x00000000), // mmPA_SC_LINE_STIPPLE_STATE (gfx_6_0_d.h)
    g(0xA293, 0x07ffffff, 0x4e000000), // mmPA_SC_MODE_CNTL_1 (gfx_6_0_d.h)
    g(0xA0D4, 0x3f3f3fff, 0x2a00126a), // mmPA_SC_RASTER_CONFIG (gfx_6_0_d.h)
    g(0x000C, 0xffffffff, 0x00000040), // raw offset in si.c
    g(0x000D, 0x00000040, 0x00004040), // raw offset in si.c
    g(0x2440, 0x07ffffff, 0x03000000), // mmSPI_CONFIG_CNTL (gfx_6_0_d.h)
    g(0x2418, 0x0000007f, 0x00000020), // mmSX_DEBUG_1 (gfx_6_0_d.h)
    g(0x2542, 0x00010000, 0x00010000), // mmTA_CNTL_AUX (gfx_6_0_d.h)
    g(0x2B05, 0x000003ff, 0x000000f7), // mmTCP_ADDR_CONFIG (gfx_6_0_d.h)
    g(0x2B04, 0xffffffff, 0x00000000), // mmTCP_CHAN_STEER_HI (gfx_6_0_d.h)
    g(0x2B03, 0xffffffff, 0x32761054), // mmTCP_CHAN_STEER_LO (gfx_6_0_d.h)
    g(0x2235, 0x0000001f, 0x00000010), // mmVGT_GS_VERTEX_REUSE (gfx_6_0_d.h)
    g(0x0570, 0x000c0fc0, 0x000c0400), // mmVM_L2_CG (gmc_6_0_d.h)
    g(0x052C, 0x0fffffff, 0xffffffff), // mmVM_PRT_APERTURE0_LOW_ADDR (gmc_6_0_d.h)
    g(0x052D, 0x0fffffff, 0x0fffffff), // mmVM_PRT_APERTURE1_LOW_ADDR (gmc_6_0_d.h)
    g(0x052E, 0x0fffffff, 0x0fffffff), // mmVM_PRT_APERTURE2_LOW_ADDR (gmc_6_0_d.h)
    g(0x052F, 0x0fffffff, 0x0fffffff), // mmVM_PRT_APERTURE3_LOW_ADDR (gmc_6_0_d.h)
];

/// si.c `pitcairn_golden_rlc_registers` (6 rows).
#[rustfmt::skip]
pub const PITCAIRN_GOLDEN_RLC_REGISTERS: &[GoldenReg] = &[
    g(0x263E, 0xffffffff, 0x12011003), // mmGB_ADDR_CONFIG (gfx_6_0_d.h)
    g(0x3109, 0xffffffff, 0x00601004), // mmRLC_LB_PARAMS (gfx_6_0_d.h)
    g(0x311F, 0xffffffff, 0x10102020), // raw offset in si.c
    g(0x3122, 0xffffffff, 0x01000020), // raw offset in si.c
    g(0x30C5, 0xffffffff, 0x00000800), // mmRLC_LB_CNTR_MAX (gfx_6_0_d.h)
    g(0x30C3, 0xffffffff, 0x800000a4), // mmRLC_LB_CNTL (gfx_6_0_d.h)
];

/// si.c `pitcairn_mgcg_cgcg_init` (94 rows).
#[rustfmt::skip]
pub const PITCAIRN_MGCG_CGCG_INIT: &[GoldenReg] = &[
    g(0x3100, 0xffffffff, 0xfffffffc), // mmRLC_CGTT_MGCG_OVERRIDE (gfx_6_0_d.h)
    g(0x200B, 0xffffffff, 0xe0000000), // mmGRBM_GFX_INDEX (gfx_6_0_d.h)
    g(0x2698, 0xffffffff, 0x00000100), // mmCB_CGTT_SCLK_CTRL (gfx_6_0_d.h)
    g(0x24A9, 0xffffffff, 0x00000100), // mmCGTT_BCI_CLK_CTRL (gfx_6_0_d.h)
    g(0x3059, 0xffffffff, 0x00000100), // mmCGTT_CP_CLK_CTRL (gfx_6_0_d.h)
    g(0x25DD, 0xffffffff, 0x00000100), // mmCGTT_GDS_CLK_CTRL (gfx_6_0_d.h)
    g(0x2261, 0xffffffff, 0x06000100), // mmCGTT_IA_CLK_CTRL (gfx_6_0_d.h)
    g(0x2286, 0xffffffff, 0x00000100), // mmCGTT_PA_CLK_CTRL (gfx_6_0_d.h)
    g(0x24A8, 0xffffffff, 0x00000100), // mmCGTT_PC_CLK_CTRL (gfx_6_0_d.h)
    g(0x30E0, 0xffffffff, 0x00000100), // mmCGTT_RLC_CLK_CTRL (gfx_6_0_d.h)
    g(0x22CA, 0xffffffff, 0x00000100), // mmCGTT_SC_CLK_CTRL (gfx_6_0_d.h)
    g(0x2451, 0xffffffff, 0x00000100), // mmCGTT_SPI_CLK_CTRL (gfx_6_0_d.h)
    g(0x2362, 0xffffffff, 0x00000100), // mmCGTT_SQ_CLK_CTRL (gfx_6_0_d.h)
    g(0x2363, 0xffffffff, 0x00000100), // mmCGTT_SQG_CLK_CTRL (gfx_6_0_d.h)
    g(0x240C, 0xffffffff, 0x00000100), // mmCGTT_SX_CLK_CTRL0 (gfx_6_0_d.h)
    g(0x240D, 0xffffffff, 0x00000100), // mmCGTT_SX_CLK_CTRL1 (gfx_6_0_d.h)
    g(0x240E, 0xffffffff, 0x00000100), // mmCGTT_SX_CLK_CTRL2 (gfx_6_0_d.h)
    g(0x240F, 0xffffffff, 0x00000100), // mmCGTT_SX_CLK_CTRL3 (gfx_6_0_d.h)
    g(0x2B60, 0xffffffff, 0x00000100), // mmCGTT_TCI_CLK_CTRL (gfx_6_0_d.h)
    g(0x2B15, 0xffffffff, 0x00000100), // mmCGTT_TCP_CLK_CTRL (gfx_6_0_d.h)
    g(0x225F, 0xffffffff, 0x06000100), // mmCGTT_VGT_CLK_CTRL (gfx_6_0_d.h)
    g(0x261A, 0xffffffff, 0x00000100), // mmDB_CGTT_CLK_CTRL_0 (gfx_6_0_d.h)
    g(0x2544, 0xffffffff, 0x00000100), // mmTA_CGTT_CTRL (gfx_6_0_d.h)
    g(0x2BC1, 0xffffffff, 0x00000100), // mmTCA_CGTT_SCLK_CTRL (gfx_6_0_d.h)
    g(0x2B81, 0xffffffff, 0x00000100), // mmTCC_CGTT_SCLK_CTRL (gfx_6_0_d.h)
    g(0x2527, 0xffffffff, 0x00000100), // mmTD_CGTT_CTRL (gfx_6_0_d.h)
    g(0x200B, 0xffffffff, 0xe0000000), // mmGRBM_GFX_INDEX (gfx_6_0_d.h)
    g(0x2458, 0xffffffff, 0x00010000), // raw offset in si.c
    g(0x2459, 0xffffffff, 0x00030002), // raw offset in si.c
    g(0x245A, 0xffffffff, 0x00040007), // raw offset in si.c
    g(0x245B, 0xffffffff, 0x00060005), // raw offset in si.c
    g(0x245C, 0xffffffff, 0x00090008), // raw offset in si.c
    g(0x245D, 0xffffffff, 0x00020001), // raw offset in si.c
    g(0x245E, 0xffffffff, 0x00040003), // raw offset in si.c
    g(0x245F, 0xffffffff, 0x00000007), // raw offset in si.c
    g(0x2460, 0xffffffff, 0x00060005), // raw offset in si.c
    g(0x2461, 0xffffffff, 0x00090008), // raw offset in si.c
    g(0x2462, 0xffffffff, 0x00030002), // raw offset in si.c
    g(0x2463, 0xffffffff, 0x00050004), // raw offset in si.c
    g(0x2464, 0xffffffff, 0x00000008), // raw offset in si.c
    g(0x2465, 0xffffffff, 0x00070006), // raw offset in si.c
    g(0x2466, 0xffffffff, 0x000a0009), // raw offset in si.c
    g(0x2467, 0xffffffff, 0x00040003), // raw offset in si.c
    g(0x2468, 0xffffffff, 0x00060005), // raw offset in si.c
    g(0x2469, 0xffffffff, 0x00000009), // raw offset in si.c
    g(0x246A, 0xffffffff, 0x00080007), // raw offset in si.c
    g(0x246B, 0xffffffff, 0x000b000a), // raw offset in si.c
    g(0x246C, 0xffffffff, 0x00050004), // raw offset in si.c
    g(0x246D, 0xffffffff, 0x00070006), // raw offset in si.c
    g(0x246E, 0xffffffff, 0x0008000b), // raw offset in si.c
    g(0x246F, 0xffffffff, 0x000a0009), // raw offset in si.c
    g(0x2470, 0xffffffff, 0x000d000c), // raw offset in si.c
    g(0x2480, 0xffffffff, 0x00090008), // raw offset in si.c
    g(0x2481, 0xffffffff, 0x000b000a), // raw offset in si.c
    g(0x2482, 0xffffffff, 0x000c000f), // raw offset in si.c
    g(0x2483, 0xffffffff, 0x000e000d), // raw offset in si.c
    g(0x2484, 0xffffffff, 0x00110010), // raw offset in si.c
    g(0x2485, 0xffffffff, 0x000a0009), // raw offset in si.c
    g(0x2486, 0xffffffff, 0x000c000b), // raw offset in si.c
    g(0x2487, 0xffffffff, 0x0000000f), // raw offset in si.c
    g(0x2488, 0xffffffff, 0x000e000d), // raw offset in si.c
    g(0x2489, 0xffffffff, 0x00110010), // raw offset in si.c
    g(0x248A, 0xffffffff, 0x000b000a), // raw offset in si.c
    g(0x248B, 0xffffffff, 0x000d000c), // raw offset in si.c
    g(0x248C, 0xffffffff, 0x00000010), // raw offset in si.c
    g(0x248D, 0xffffffff, 0x000f000e), // raw offset in si.c
    g(0x248E, 0xffffffff, 0x00120011), // raw offset in si.c
    g(0x248F, 0xffffffff, 0x000c000b), // raw offset in si.c
    g(0x2490, 0xffffffff, 0x000e000d), // raw offset in si.c
    g(0x2491, 0xffffffff, 0x00000011), // raw offset in si.c
    g(0x2492, 0xffffffff, 0x0010000f), // raw offset in si.c
    g(0x2493, 0xffffffff, 0x00130012), // raw offset in si.c
    g(0x2494, 0xffffffff, 0x000d000c), // raw offset in si.c
    g(0x2495, 0xffffffff, 0x000f000e), // raw offset in si.c
    g(0x2496, 0xffffffff, 0x00100013), // raw offset in si.c
    g(0x2497, 0xffffffff, 0x00120011), // raw offset in si.c
    g(0x2498, 0xffffffff, 0x00150014), // raw offset in si.c
    g(0x2454, 0xffffffff, 0x96940200), // mmCGTS_SM_CTRL_REG (gfx_6_0_d.h)
    g(0x21C2, 0xffffffff, 0x00900100), // mmCP_RB_WPTR_POLL_CNTL (gfx_6_0_d.h)
    g(0x311E, 0xffffffff, 0x00000080), // mmRLC_GCPM_GENERAL_3 (gfx_6_0_d.h)
    g(0x3101, 0xffffffff, 0x0020003f), // mmRLC_CGCG_CGLS_CTRL (gfx_6_0_d.h)
    g(0x000C, 0xffffffff, 0x0000001c), // raw offset in si.c
    g(0x000D, 0x000f0000, 0x000f0000), // raw offset in si.c
    g(0x0583, 0xffffffff, 0x00000100), // raw offset in si.c
    g(0x0409, 0xffffffff, 0x00000100), // mmXDMA_CLOCK_GATING_CNTL (dce_6_0_d.h)
    g(0x040B, 0x00000101, 0x00000000), // mmXDMA_MEM_POWER_CNTL (dce_6_0_d.h)
    g(0x082A, 0xffffffff, 0x00000104), // mmMC_MEM_POWER_LS (gmc_6_0_d.h)
    g(0x1579, 0xff000fff, 0x00000100), // mmCGTT_DRM_CLK_CTRL0 (oss_1_0_d.h)
    g(0x157A, 0x00000001, 0x00000001), // raw offset in si.c
    g(0x0BD4, 0x00000001, 0x00000001), // mmHDP_MEM_POWER_LS (oss_1_0_d.h)
    g(0x0C33, 0xc0000fff, 0x00000104), // mmHDP_XDP_CGTT_BLK_CTRL (oss_1_0_d.h)
    g(0x3079, 0x00000001, 0x00000001), // mmCP_MEM_SLP_CNTL (gfx_6_0_d.h)
    g(0x3430, 0xfffffff0, 0x00000100), // raw offset in si.c
    g(0x3630, 0xfffffff0, 0x00000100), // raw offset in si.c
];
