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
//! AMDGPU_INFO_READ_MMR_REG on SI: validate, plan, encode.
//!
//! Ported from Linux v6.12 amdgpu (MIT, notice above): amdgpu_kms.c
//! `amdgpu_info_ioctl` (the READ_MMR_REG case), si.c
//! `si_allowed_read_registers`, `si_get_register_value` and
//! `si_read_register`. Register numbers from sid.h, gfx_6_0_d.h,
//! oss_1_0_d.h and gmc_6_0_d.h.
//!
//! Every GRBM-indexed register on the SI whitelist is answered from the
//! values cached at init, so the only hardware reads are plain status
//! registers and no SE/SH selection is ever needed.
use alloc::vec::Vec;

use super::abi::{
    AMDGPU_INFO_MMR_SE_INDEX_MASK, AMDGPU_INFO_MMR_SE_INDEX_SHIFT, AMDGPU_INFO_MMR_SH_INDEX_MASK,
    AMDGPU_INFO_MMR_SH_INDEX_SHIFT,
};
use super::{DeviceFacts, InfoError, ReadMmrReg};

/// Most registers one request may read.
pub const MAX_MMR_COUNT: u32 = 128;

/// AMDGPU_GFX_MAX_SE.
const GFX_MAX_SE: u32 = 4;
/// AMDGPU_GFX_MAX_SH_PER_SE.
const GFX_MAX_SH_PER_SE: u32 = 2;

const GRBM_STATUS: u32 = 0x2004;
const GRBM_STATUS2: u32 = 0x2002;
const GRBM_STATUS_SE0: u32 = 0x2005;
const GRBM_STATUS_SE1: u32 = 0x2006;
const SRBM_STATUS: u32 = 0x0394;
const SRBM_STATUS2: u32 = 0x0393;
const DMA_STATUS_REG: u32 = 0x340d;
const DMA1_REGISTER_OFFSET: u32 = 0x200;
const CP_STAT: u32 = 0x21a0;
const CP_STALLED_STAT1: u32 = 0x219d;
const CP_STALLED_STAT2: u32 = 0x219e;
const CP_STALLED_STAT3: u32 = 0x219c;
const GB_ADDR_CONFIG: u32 = 0x263e;
const MC_ARB_RAMCFG: u32 = 0x09d8;
const GB_TILE_MODE0: u32 = 0x2644;
const CC_RB_BACKEND_DISABLE: u32 = 0x263d;
const GC_USER_RB_BACKEND_DISABLE: u32 = 0x26df;
const PA_SC_RASTER_CONFIG: u32 = 0xa0d4;

/// `si_allowed_read_registers`: (register, GRBM-indexed), in si.c order.
#[rustfmt::skip]
pub const SI_ALLOWED_READ_REGISTERS: &[(u32, bool)] = &[
    (GRBM_STATUS, false),
    (GRBM_STATUS2, false),
    (GRBM_STATUS_SE0, false),
    (GRBM_STATUS_SE1, false),
    (SRBM_STATUS, false),
    (SRBM_STATUS2, false),
    (DMA_STATUS_REG, false),
    (DMA_STATUS_REG + DMA1_REGISTER_OFFSET, false),
    (CP_STAT, false),
    (CP_STALLED_STAT1, false),
    (CP_STALLED_STAT2, false),
    (CP_STALLED_STAT3, false),
    (GB_ADDR_CONFIG, false),
    (MC_ARB_RAMCFG, false),
    (GB_TILE_MODE0, false),
    (GB_TILE_MODE0 + 1, false),
    (GB_TILE_MODE0 + 2, false),
    (GB_TILE_MODE0 + 3, false),
    (GB_TILE_MODE0 + 4, false),
    (GB_TILE_MODE0 + 5, false),
    (GB_TILE_MODE0 + 6, false),
    (GB_TILE_MODE0 + 7, false),
    (GB_TILE_MODE0 + 8, false),
    (GB_TILE_MODE0 + 9, false),
    (GB_TILE_MODE0 + 10, false),
    (GB_TILE_MODE0 + 11, false),
    (GB_TILE_MODE0 + 12, false),
    (GB_TILE_MODE0 + 13, false),
    (GB_TILE_MODE0 + 14, false),
    (GB_TILE_MODE0 + 15, false),
    (GB_TILE_MODE0 + 16, false),
    (GB_TILE_MODE0 + 17, false),
    (GB_TILE_MODE0 + 18, false),
    (GB_TILE_MODE0 + 19, false),
    (GB_TILE_MODE0 + 20, false),
    (GB_TILE_MODE0 + 21, false),
    (GB_TILE_MODE0 + 22, false),
    (GB_TILE_MODE0 + 23, false),
    (GB_TILE_MODE0 + 24, false),
    (GB_TILE_MODE0 + 25, false),
    (GB_TILE_MODE0 + 26, false),
    (GB_TILE_MODE0 + 27, false),
    (GB_TILE_MODE0 + 28, false),
    (GB_TILE_MODE0 + 29, false),
    (GB_TILE_MODE0 + 30, false),
    (GB_TILE_MODE0 + 31, false),
    (CC_RB_BACKEND_DISABLE, true),
    (GC_USER_RB_BACKEND_DISABLE, true),
    (PA_SC_RASTER_CONFIG, true),
];

/// Where one register's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmrSource {
    /// A value cached at init (`si_get_register_value`'s switch).
    Cached(u32),
    /// Read the register over MMIO now (no SE/SH selection).
    Mmio,
}

/// One register of a READ_MMR_REG answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmrRead {
    /// Register (dword index).
    pub reg: u32,
    /// Its source.
    pub source: MmrSource,
}

/// SE or SH index of `instance`: `None` for all-ones (broadcast).
fn index(instance: u32, shift: u32, mask: u32, max: u32) -> Result<Option<u32>, InfoError> {
    match (instance >> shift) & mask {
        v if v == mask => Ok(None),
        v if v < max => Ok(Some(v)),
        _ => Err(InfoError::Invalid),
    }
}

/// Validate `args` and list what each register's value comes from.
///
/// Errors as Linux: an SE index other than 0xff at or above 4, an SH
/// index other than 0xff at or above 2, or a count above 128 is EINVAL ([`InfoError::Invalid`]); any register
/// off the whitelist is EFAULT ([`InfoError::Fault`]), checked before any
/// hardware access. Count 0 is a successful empty answer.
pub fn plan_mmr_read(args: &ReadMmrReg, facts: &DeviceFacts) -> Result<Vec<MmrRead>, InfoError> {
    let se = index(
        args.instance,
        AMDGPU_INFO_MMR_SE_INDEX_SHIFT,
        AMDGPU_INFO_MMR_SE_INDEX_MASK,
        GFX_MAX_SE,
    )?;
    let sh = index(
        args.instance,
        AMDGPU_INFO_MMR_SH_INDEX_SHIFT,
        AMDGPU_INFO_MMR_SH_INDEX_MASK,
        GFX_MAX_SH_PER_SE,
    )?;
    if args.count > MAX_MMR_COUNT {
        return Err(InfoError::Invalid);
    }
    // si_get_register_value: broadcast selects rb_config[0][0].
    let rb = facts
        .rb_config
        .get(se.unwrap_or(0) as usize)
        .and_then(|row| row.get(sh.unwrap_or(0) as usize))
        .copied()
        .unwrap_or_default();
    (0..args.count)
        .map(|i| {
            let reg = args.dword_offset.wrapping_add(i);
            if !SI_ALLOWED_READ_REGISTERS.iter().any(|&(r, _)| r == reg) {
                return Err(InfoError::Fault);
            }
            let source = match reg {
                CC_RB_BACKEND_DISABLE => MmrSource::Cached(rb.rb_backend_disable),
                GC_USER_RB_BACKEND_DISABLE => MmrSource::Cached(rb.user_rb_backend_disable),
                PA_SC_RASTER_CONFIG => MmrSource::Cached(rb.raster_config),
                GB_ADDR_CONFIG => MmrSource::Cached(facts.gb_addr_config),
                MC_ARB_RAMCFG => MmrSource::Cached(facts.mc_arb_ramcfg),
                r if (GB_TILE_MODE0..GB_TILE_MODE0 + 32).contains(&r) => {
                    let idx = (r - GB_TILE_MODE0) as usize;
                    MmrSource::Cached(facts.tile_mode_array.get(idx).copied().unwrap_or(0))
                }
                _ => MmrSource::Mmio,
            };
            Ok(MmrRead { reg, source })
        })
        .collect()
}

/// The register values as little-endian u32s, cut to `return_size`
/// (`copy_to_user(out, regs, min(size, count * 4))`).
pub fn encode_mmr(values: &[u32], return_size: u32) -> Vec<u8> {
    let mut out: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    out.truncate(return_size as usize);
    out
}
