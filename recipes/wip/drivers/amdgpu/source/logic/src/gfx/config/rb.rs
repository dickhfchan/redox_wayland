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
//! Render backends (RBs) and the SPI CU mask: the parts of
//! `gfx_v6_0_constants_init` that read per-SE/SH registers first.
//!
//! Ported from Linux amdgpu (MIT, notice above): gfx_v6_0.c
//! `gfx_v6_0_get_rb_active_bitmap`, `gfx_v6_0_raster_config` (Tahiti and
//! Pitcairn), `gfx_v6_0_write_harvested_raster_configs`,
//! `gfx_v6_0_setup_rb`, `gfx_v6_0_get_cu_enabled`, `gfx_v6_0_setup_spi`;
//! amdgpu_gfx.h `amdgpu_gfx_create_bitmask`.
//!
//! The daemon does the reads: for each [`super::se_sh_list`] entry it
//! writes that GRBM_GFX_INDEX and reads the registers of [`RbRead`] (or
//! [`SpiRead`]), then restores [`super::GRBM_GFX_INDEX_BROADCAST`]. The
//! functions here turn those reads, in that order, into the writes Linux
//! makes. Linux's final read-back of the RB registers into
//! `rb_config[][]` (for userspace queries) is not ported.
use alloc::vec::Vec;
use core::fmt;

use super::{grbm_gfx_index, se_sh_list, GfxConfig, UnsupportedChip, GRBM_GFX_INDEX_BROADCAST};
use crate::gfx::regs::*;
use crate::pci_ids::Chip;
use crate::RegWrite;

/// The per-SE/SH reads did not match `se_sh_list` in length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadCountMismatch {
    /// Entries in `se_sh_list`.
    pub expected: usize,
    /// Reads given.
    pub got: usize,
}

impl fmt::Display for ReadCountMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "expected {} SE/SH reads, got {}",
            self.expected, self.got
        )
    }
}

/// What `gfx_v6_0_get_rb_active_bitmap` reads with one SE/SH selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RbRead {
    /// mmCC_RB_BACKEND_DISABLE.
    pub cc_rb_backend_disable: u32,
    /// mmGC_USER_RB_BACKEND_DISABLE.
    pub gc_user_rb_backend_disable: u32,
}

/// What `gfx_v6_0_setup_spi` reads with one SE/SH selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpiRead {
    /// mmSPI_STATIC_THREAD_MGMT_3.
    pub spi_static_thread_mgmt_3: u32,
    /// mmCC_GC_SHADER_ARRAY_CONFIG.
    pub cc_gc_shader_array_config: u32,
    /// mmGC_USER_SHADER_ARRAY_CONFIG.
    pub gc_user_shader_array_config: u32,
}

/// `v << n`, 0 when `n` is 32 or more.
fn shl(v: u32, n: u32) -> u32 {
    v.checked_shl(n).unwrap_or(0)
}

/// `amdgpu_gfx_create_bitmask`: the low `width` bits set.
fn bitmask(width: u32) -> u32 {
    shl(1, width).wrapping_sub(1)
}

/// The expected count of reads for `cfg`.
fn check_reads<T>(cfg: &GfxConfig, reads: &[T]) -> Result<(), ReadCountMismatch> {
    let expected = se_sh_list(cfg).len();
    if reads.len() == expected {
        Ok(())
    } else {
        Err(ReadCountMismatch {
            expected,
            got: reads.len(),
        })
    }
}

/// `gfx_v6_0_raster_config`: PA_SC_RASTER_CONFIG with every RB present.
/// Tahiti/Pitcairn: RB_XSEL2 2, RB_XSEL 1, PKR_MAP 2, PKR_YSEL 1, SE_MAP 2,
/// SE_XSEL 2, SE_YSEL 2.
pub fn raster_config(chip: Chip) -> Result<u32, UnsupportedChip> {
    match chip {
        Chip::Tahiti | Chip::Pitcairn => Ok((2 << RASTER_RB_XSEL2_SHIFT)
            | (1 << RASTER_RB_XSEL_SHIFT)
            | (2 << RASTER_PKR_MAP_SHIFT)
            | (1 << RASTER_PKR_YSEL_SHIFT)
            | (2 << RASTER_SE_MAP_SHIFT)
            | (2 << RASTER_SE_XSEL_SHIFT)
            | (2 << RASTER_SE_YSEL_SHIFT)),
        other => Err(UnsupportedChip(other)),
    }
}

/// `gfx_v6_0_get_rb_active_bitmap` for one SE/SH: the RBs not disabled
/// in either register, `max_backends_per_se / max_sh_per_se` bits wide.
pub fn rb_active_bitmap(cfg: &GfxConfig, read: &RbRead) -> u32 {
    let data = read.cc_rb_backend_disable | read.gc_user_rb_backend_disable;
    let disabled = (data & BACKEND_DISABLE_MASK) >> BACKEND_DISABLE_SHIFT;
    let width = cfg
        .max_backends_per_se
        .checked_div(cfg.max_sh_per_se)
        .unwrap_or(0);
    !disabled & bitmask(width)
}

/// `backend_enable_mask` of `gfx_v6_0_setup_rb`: each SE/SH's bitmap at
/// `(se * max_sh_per_se + sh) * width`. `reads` follow `se_sh_list`.
pub fn active_rbs(cfg: &GfxConfig, reads: &[RbRead]) -> Result<u32, ReadCountMismatch> {
    check_reads(cfg, reads)?;
    let width = cfg
        .max_backends_per_se
        .checked_div(cfg.max_sh_per_se)
        .unwrap_or(0);
    Ok(reads.iter().zip(0u32..).fold(0, |acc, (read, n)| {
        acc | shl(rb_active_bitmap(cfg, read), n.saturating_mul(width))
    }))
}

/// Replace the 2-bit map field at `shift` with MAP_3 when the first half
/// is missing, else with MAP_0.
fn remap(value: u32, shift: u32, first_missing: bool) -> u32 {
    let map = if first_missing {
        RASTER_CONFIG_MAP_3
    } else {
        RASTER_CONFIG_MAP_0
    };
    (value & !(RASTER_MAP_FIELD_MASK << shift)) | (map << shift)
}

/// `gfx_v6_0_write_harvested_raster_configs`: PA_SC_RASTER_CONFIG for each
/// SE when some RBs are harvested. `rb_mask` is `backend_enable_mask`,
/// `num_rb` the RB pipe count (`setup_rb`'s `num_rb_pipes`).
pub fn harvested_raster_configs(
    cfg: &GfxConfig,
    raster_config: u32,
    rb_mask: u32,
    num_rb: u32,
) -> Vec<u32> {
    let sh_per_se = cfg.max_sh_per_se.max(1);
    let num_se = cfg.max_shader_engines.max(1);
    let rb_per_pkr = (num_rb / num_se / sh_per_se).min(2);
    let rb_per_se = num_rb / num_se;

    let mut se_mask = [0u32; 4];
    let mut prev = bitmask(rb_per_se) & rb_mask;
    for (i, m) in se_mask.iter_mut().enumerate() {
        if i > 0 {
            prev = shl(prev, rb_per_se) & rb_mask;
        }
        *m = prev;
    }
    let se_mask_at = |i: u32| se_mask.get(i as usize).copied().unwrap_or(0);

    (0..num_se)
        .map(|se| {
            let mut rc = raster_config;
            let idx = (se / 2) * 2;
            if num_se > 1 && (se_mask_at(idx) == 0 || se_mask_at(idx + 1) == 0) {
                rc = remap(rc, RASTER_SE_MAP_SHIFT, se_mask_at(idx) == 0);
            }

            let base = se.saturating_mul(rb_per_se);
            let pkr0 = shl(bitmask(rb_per_pkr), base);
            let pkr1 = shl(pkr0, rb_per_pkr);
            let (pkr0, pkr1) = (pkr0 & rb_mask, pkr1 & rb_mask);
            if rb_per_se > 2 && (pkr0 == 0 || pkr1 == 0) {
                rc = remap(rc, RASTER_PKR_MAP_SHIFT, pkr0 == 0);
            }

            if rb_per_se >= 2 {
                let rb0 = shl(1, base) & rb_mask;
                let rb1 = shl(1, base.saturating_add(1)) & rb_mask;
                if rb0 == 0 || rb1 == 0 {
                    rc = remap(rc, RASTER_RB_MAP_PKR0_SHIFT, rb0 == 0);
                }
                if rb_per_se > 2 {
                    let first = base.saturating_add(rb_per_pkr);
                    let rb0 = shl(1, first) & rb_mask;
                    let rb1 = shl(1, first.saturating_add(1)) & rb_mask;
                    if rb0 == 0 || rb1 == 0 {
                        rc = remap(rc, RASTER_RB_MAP_PKR1_SHIFT, rb0 == 0);
                    }
                }
            }
            rc
        })
        .collect()
}

/// The writes of `gfx_v6_0_setup_rb` after its reads: one broadcast
/// PA_SC_RASTER_CONFIG when every RB (or none) reports present, else a
/// per-SE (GRBM_GFX_INDEX, PA_SC_RASTER_CONFIG) pair for each SE and a
/// final broadcast GRBM_GFX_INDEX. `reads` follow `se_sh_list`.
pub fn setup_rb_writes(
    cfg: &GfxConfig,
    reads: &[RbRead],
) -> Result<Vec<RegWrite>, ReadCountMismatch> {
    let mask = active_rbs(cfg, reads)?;
    let num_rb_pipes = cfg
        .max_backends_per_se
        .saturating_mul(cfg.max_shader_engines)
        .min(16);
    if mask == 0 || mask.count_ones() >= num_rb_pipes {
        return Ok(alloc::vec![RegWrite::new(
            PA_SC_RASTER_CONFIG,
            cfg.raster_config
        )]);
    }
    let per_se = harvested_raster_configs(cfg, cfg.raster_config, mask, num_rb_pipes);
    let mut out = Vec::with_capacity(per_se.len() * 2 + 1);
    for (se, value) in (0u8..).zip(per_se) {
        out.push(RegWrite::new(
            GRBM_GFX_INDEX,
            grbm_gfx_index(Some(se), None, None),
        ));
        out.push(RegWrite::new(PA_SC_RASTER_CONFIG, value));
    }
    out.push(RegWrite::new(GRBM_GFX_INDEX, GRBM_GFX_INDEX_BROADCAST));
    Ok(out)
}

/// `gfx_v6_0_get_cu_enabled` for one SE/SH: CUs not in INACTIVE_CUS of
/// either register, `max_cu_per_sh` bits wide.
pub fn cu_enabled(cfg: &GfxConfig, read: &SpiRead) -> u32 {
    let data = read.cc_gc_shader_array_config | read.gc_user_shader_array_config;
    let inactive = (data & INACTIVE_CUS_MASK) >> INACTIVE_CUS_SHIFT;
    !inactive & bitmask(cfg.max_cu_per_sh)
}

/// The SPI_STATIC_THREAD_MGMT_3 bit `gfx_v6_0_setup_spi` clears for an SH
/// with CUs `active_cu`, if any. Linux's loop is `mask = 1; for (k = 0;
/// k < 16; k++) { mask <<= k; ... }`, so the shift accumulates and only
/// bits 0, 1, 3, 6, 10, 15, 21 and 28 are tested (then 0); ported as is.
pub fn spi_cu_mask(active_cu: u32) -> Option<u32> {
    let mut mask: u32 = 1;
    for k in 0..16 {
        mask = shl(mask, k);
        if active_cu & mask != 0 {
            return Some(mask);
        }
    }
    None
}

/// The writes of `gfx_v6_0_setup_spi`: for each SE/SH its GRBM_GFX_INDEX
/// and, when [`spi_cu_mask`] finds a CU, SPI_STATIC_THREAD_MGMT_3 with
/// that bit cleared from the value read; then broadcast GRBM_GFX_INDEX.
/// `reads` follow `se_sh_list`.
pub fn setup_spi_writes(
    cfg: &GfxConfig,
    reads: &[SpiRead],
) -> Result<Vec<RegWrite>, ReadCountMismatch> {
    check_reads(cfg, reads)?;
    let mut out = Vec::with_capacity(reads.len() * 2 + 1);
    for (target, read) in se_sh_list(cfg).iter().zip(reads) {
        out.push(RegWrite::new(GRBM_GFX_INDEX, target.gfx_index));
        if let Some(mask) = spi_cu_mask(cu_enabled(cfg, read)) {
            out.push(RegWrite::new(
                SPI_STATIC_THREAD_MGMT_3,
                read.spi_static_thread_mgmt_3 & !mask,
            ));
        }
    }
    out.push(RegWrite::new(GRBM_GFX_INDEX, GRBM_GFX_INDEX_BROADCAST));
    Ok(out)
}
