/*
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
//! Register decodes that fill [`super::DeviceFacts`].
//!
//! Ported from Linux v6.12 amdgpu (MIT, notice above): si.c
//! `si_get_rev_id`, `si_common_early_init` (external_rev_id) and
//! `si_get_xclk`; gmc_v6_0.c `gmc_v6_0_mc_init` (vram_width) and
//! `gmc_v6_0_convert_vram_type`. Fields from oss_1_0_sh_mask.h, sid.h,
//! gmc_6_0_sh_mask.h and the MC_SEQ_MISC0 defines of gmc_v6_0.c.
use super::abi::*;
use crate::pci_ids::Chip;

/// CC_DRM_ID_STRAPS register (dword index).
pub const CC_DRM_ID_STRAPS: u32 = 0x1559;
/// CG_CLKPIN_CNTL register.
pub const CG_CLKPIN_CNTL: u32 = 0x198;
/// CG_CLKPIN_CNTL_2 register.
pub const CG_CLKPIN_CNTL_2: u32 = 0x199;
/// MC_SHARED_CHMAP register.
pub const MC_SHARED_CHMAP: u32 = 0x801;
/// MC_SEQ_MISC0 register.
pub const MC_SEQ_MISC0: u32 = 0xA80;

const ATI_REV_ID_MASK: u32 = 0xf000_0000;
const ATI_REV_ID_SHIFT: u32 = 28;
const XTALIN_DIVIDE: u32 = 1 << 1;
const MUX_TCLK_TO_XCLK: u32 = 1 << 8;
/// TCLK = PCIE_BUS_CLK / 10, PCIE_BUS_CLK = 10000 (10 kHz units).
const TCLK: u32 = 10_000 / 10;
const CHANSIZE_MASK: u32 = 0x100;
const CHANSIZE_16_BIT: u32 = 1 << 11;
const NOOFCHAN_MASK: u32 = 0xf000;
const NOOFCHAN_SHIFT: u32 = 12;
const MT_MASK: u32 = 0xf000_0000;

/// `adev->rev_id`: CC_DRM_ID_STRAPS.ATI_REV_ID (bits 31:28).
pub const fn rev_id_from_straps(cc_drm_id_straps: u32) -> u32 {
    (cc_drm_id_straps & ATI_REV_ID_MASK) >> ATI_REV_ID_SHIFT
}

/// `adev->external_rev_id` as `si_common_early_init` sets it.
pub const fn external_rev_id(chip: Chip, rev_id: u32) -> u32 {
    match chip {
        Chip::Tahiti => match rev_id {
            0 => 1,
            1 => 5,
            _ => 6,
        },
        Chip::Pitcairn => rev_id.wrapping_add(20),
        Chip::Verde => rev_id.wrapping_add(40),
        Chip::Oland => 60,
        Chip::Hainan => 70,
    }
}

/// `si_get_xclk` in 10 kHz units: TCLK if CG_CLKPIN_CNTL_2 routes it to
/// XCLK, else the SPLL reference clock (VBIOS FirmwareInfo
/// `reference_clock`), divided by 4 if CG_CLKPIN_CNTL.XTALIN_DIVIDE.
pub const fn si_xclk(cg_clkpin_cntl: u32, cg_clkpin_cntl_2: u32, reference_clock: u32) -> u32 {
    if cg_clkpin_cntl_2 & MUX_TCLK_TO_XCLK != 0 {
        TCLK
    } else if cg_clkpin_cntl & XTALIN_DIVIDE != 0 {
        reference_clock / 4
    } else {
        reference_clock
    }
}

/// `adev->gmc.vram_width`: channels (MC_SHARED_CHMAP.NOOFCHAN) times
/// channel size (MC_ARB_RAMCFG bit 11: 16, CHANSIZE: 64, else 32).
pub const fn vram_width(mc_arb_ramcfg: u32, mc_shared_chmap: u32) -> u32 {
    let chansize = if mc_arb_ramcfg & CHANSIZE_16_BIT != 0 {
        16
    } else if mc_arb_ramcfg & CHANSIZE_MASK != 0 {
        64
    } else {
        32
    };
    let numchan = match (mc_shared_chmap & NOOFCHAN_MASK) >> NOOFCHAN_SHIFT {
        1 => 2,
        2 => 4,
        3 => 8,
        4 => 3,
        5 => 6,
        6 => 10,
        7 => 12,
        8 => 16,
        _ => 1,
    };
    numchan * chansize
}

/// `gmc_v6_0_convert_vram_type` of MC_SEQ_MISC0.MT (bits 31:28).
pub const fn vram_type(mc_seq_misc0: u32) -> u32 {
    match mc_seq_misc0 & MT_MASK {
        0x1000_0000 => AMDGPU_VRAM_TYPE_GDDR1,
        0x2000_0000 => AMDGPU_VRAM_TYPE_DDR2,
        0x3000_0000 => AMDGPU_VRAM_TYPE_GDDR3,
        0x4000_0000 => AMDGPU_VRAM_TYPE_GDDR4,
        0x5000_0000 => AMDGPU_VRAM_TYPE_GDDR5,
        0xB000_0000 => AMDGPU_VRAM_TYPE_DDR3,
        _ => AMDGPU_VRAM_TYPE_UNKNOWN,
    }
}
