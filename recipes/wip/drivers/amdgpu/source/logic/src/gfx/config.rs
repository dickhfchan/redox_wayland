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
//! GFX block constants: the per-chip limits, GB_ADDR_CONFIG, and the
//! register writes of `gfx_v6_0_constants_init`, plus GRBM_GFX_INDEX
//! (SE/SH selection) and the render-backend / SPI setup (submodule `rb`,
//! re-exported here).
//!
//! Ported from Linux amdgpu (MIT, notice above): gfx_v6_0.c
//! `gfx_v6_0_constants_init` (Tahiti and Pitcairn) and
//! `gfx_v6_0_select_se_sh`. Registers and fields from gfx_6_0_d.h,
//! oss_1_0_d.h, bif_3_0_d.h, dce_6_0_d.h, gmc_6_0_d.h and their
//! _sh_mask.h; constants from si_enums.h and gfx_7_2_enum.h (see
//! [`super::regs`]).
//!
//! `gfx_v6_0_constants_init` in the order the daemon runs it:
//! 1. [`constants_head_writes`] (GRBM_CNTL .. BIF_FB_EN);
//! 2. read mmMC_ARB_RAMCFG, then [`gb_addr_config`] and
//!    [`addr_config_writes`]; [`mem_row_size_kb`] gives the row size;
//! 3. `tiling::tile_mode_writes` (`gfx_v6_0_tiling_mode_table_init`);
//! 4. for each [`se_sh_list`] entry write its GRBM_GFX_INDEX and read
//!    [`RbRead`]; write [`GRBM_GFX_INDEX_BROADCAST`]; then
//!    [`setup_rb_writes`] (`gfx_v6_0_setup_rb`);
//! 5. the same per-SE/SH read of [`SpiRead`], then [`setup_spi_writes`]
//!    (`gfx_v6_0_setup_spi`);
//! 6. [`constants_tail_steps`], then wait [`CONSTANTS_INIT_DELAY_US`].
use alloc::vec::Vec;
use core::fmt;

use super::regs::*;
use crate::pci_ids::Chip;
use crate::step::RegStep;
use crate::RegWrite;

mod rb;

pub use rb::{
    active_rbs, cu_enabled, harvested_raster_configs, raster_config, rb_active_bitmap,
    setup_rb_writes, setup_spi_writes, spi_cu_mask, RbRead, ReadCountMismatch, SpiRead,
};

/// A chip whose tables have not been ported (only Tahiti/Pitcairn are).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedChip(pub Chip);

impl fmt::Display for UnsupportedChip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GFX setup not ported for {:?}", self.0)
    }
}

/// `udelay(50)` at the end of `gfx_v6_0_constants_init`.
pub const CONSTANTS_INIT_DELAY_US: u32 = 50;

/// GRBM_GFX_INDEX with SE, SH and instance broadcast:
/// `gfx_v6_0_select_se_sh(adev, 0xffffffff, 0xffffffff, 0xffffffff, 0)`.
pub const GRBM_GFX_INDEX_BROADCAST: u32 = GRBM_GFX_INDEX_SE_BROADCAST_WRITES
    | GRBM_GFX_INDEX_SH_BROADCAST_WRITES
    | GRBM_GFX_INDEX_INSTANCE_BROADCAST_WRITES;

/// The `adev->gfx.config` limits `gfx_v6_0_constants_init` sets per chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GfxConfig {
    /// The chip.
    pub chip: Chip,
    /// max_shader_engines.
    pub max_shader_engines: u32,
    /// max_tile_pipes.
    pub max_tile_pipes: u32,
    /// max_cu_per_sh.
    pub max_cu_per_sh: u32,
    /// max_sh_per_se.
    pub max_sh_per_se: u32,
    /// max_backends_per_se.
    pub max_backends_per_se: u32,
    /// max_texture_channel_caches.
    pub max_texture_channel_caches: u32,
    /// max_gprs.
    pub max_gprs: u32,
    /// max_gs_threads.
    pub max_gs_threads: u32,
    /// max_hw_contexts.
    pub max_hw_contexts: u32,
    /// sc_prim_fifo_size_frontend.
    pub sc_prim_fifo_size_frontend: u32,
    /// sc_prim_fifo_size_backend.
    pub sc_prim_fifo_size_backend: u32,
    /// sc_hiz_tile_fifo_size.
    pub sc_hiz_tile_fifo_size: u32,
    /// sc_earlyz_tile_fifo_size.
    pub sc_earlyz_tile_fifo_size: u32,
    /// The GB_ADDR_CONFIG starting value (`*_GB_ADDR_CONFIG_GOLDEN`).
    pub gb_addr_config_golden: u32,
    /// PA_SC_RASTER_CONFIG with no RB harvested (`gfx_v6_0_raster_config`).
    pub raster_config: u32,
}

impl GfxConfig {
    /// The limits for `chip` (Tahiti and Pitcairn).
    pub fn for_chip(chip: Chip) -> Result<Self, UnsupportedChip> {
        let (tile_pipes, cu_per_sh, tccs) = match chip {
            Chip::Tahiti => (12, 8, 12),
            Chip::Pitcairn => (8, 5, 8),
            other => return Err(UnsupportedChip(other)),
        };
        Ok(Self {
            chip,
            max_shader_engines: 2,
            max_tile_pipes: tile_pipes,
            max_cu_per_sh: cu_per_sh,
            max_sh_per_se: 2,
            max_backends_per_se: 4,
            max_texture_channel_caches: tccs,
            max_gprs: 256,
            max_gs_threads: 32,
            max_hw_contexts: 8,
            sc_prim_fifo_size_frontend: 0x20,
            sc_prim_fifo_size_backend: 0x100,
            sc_hiz_tile_fifo_size: 0x30,
            sc_earlyz_tile_fifo_size: 0x130,
            gb_addr_config_golden: TAHITI_GB_ADDR_CONFIG_GOLDEN,
            raster_config: raster_config(chip)?,
        })
    }
}

/// `mem_row_size_in_kb`: `4 * (1 << (8 + NOOFCOLS)) / 1024`, at most 4.
pub const fn mem_row_size_kb(mc_arb_ramcfg: u32) -> u32 {
    let cols = (mc_arb_ramcfg & MC_ARB_RAMCFG_NOOFCOLS_MASK) >> MC_ARB_RAMCFG_NOOFCOLS_SHIFT;
    let kb = (4 * (1 << (8 + cols))) / 1024;
    if kb > 4 {
        4
    } else {
        kb
    }
}

/// GB_ADDR_CONFIG: the golden value with ROW_SIZE from the DRAM row size
/// and NUM_SHADER_ENGINES from `max_shader_engines`.
pub fn gb_addr_config(chip: Chip, mc_arb_ramcfg: u32) -> Result<u32, UnsupportedChip> {
    let cfg = GfxConfig::for_chip(chip)?;
    let row = match mem_row_size_kb(mc_arb_ramcfg) {
        2 => 1,
        4 => 2,
        _ => 0,
    };
    let mut v = cfg.gb_addr_config_golden & !GB_ADDR_CONFIG_ROW_SIZE_MASK;
    v |= row << GB_ADDR_CONFIG_ROW_SIZE_SHIFT;
    v &= !GB_ADDR_CONFIG_NUM_SHADER_ENGINES_MASK;
    if cfg.max_shader_engines == 2 {
        v |= 1 << GB_ADDR_CONFIG_NUM_SHADER_ENGINES_SHIFT;
    }
    Ok(v)
}

/// The writes before the mmMC_ARB_RAMCFG read: GRBM_CNTL (READ_TIMEOUT
/// 0xff), SRBM_INT_CNTL, SRBM_INT_ACK, BIF_FB_EN (read and write).
pub const fn constants_head_writes() -> [RegWrite; 4] {
    [
        RegWrite::new(GRBM_CNTL, 0xff << GRBM_CNTL_READ_TIMEOUT_SHIFT),
        RegWrite::new(SRBM_INT_CNTL, 1),
        RegWrite::new(SRBM_INT_ACK, 1),
        RegWrite::new(BIF_FB_EN, BIF_FB_EN_READ_WRITE),
    ]
}

/// GB_ADDR_CONFIG and its copies: DMIF_ADDR_CONFIG, DMIF_ADDR_CALC,
/// HDP_ADDR_CONFIG, DMA_TILING_CONFIG of DMA0 and DMA1.
pub const fn addr_config_writes(gb_addr_config: u32) -> [RegWrite; 6] {
    let [dma0, dma1] = DMA_REGISTER_OFFSETS;
    [
        RegWrite::new(GB_ADDR_CONFIG, gb_addr_config),
        RegWrite::new(DMIF_ADDR_CONFIG, gb_addr_config),
        RegWrite::new(DMIF_ADDR_CALC, gb_addr_config),
        RegWrite::new(HDP_ADDR_CONFIG, gb_addr_config),
        RegWrite::new(DMA_TILING_CONFIG + dma0, gb_addr_config),
        RegWrite::new(DMA_TILING_CONFIG + dma1, gb_addr_config),
    ]
}

/// The writes after `gfx_v6_0_setup_spi`, in Linux order. SX_DEBUG_1 and
/// HDP_HOST_PATH_CNTL are read and written back unchanged
/// (`RegStep::Modify` keeping every bit).
pub fn constants_tail_steps(cfg: &GfxConfig) -> Vec<RegStep> {
    let w = |reg, value| RegStep::Write(RegWrite::new(reg, value));
    let write_back = |reg| RegStep::Modify {
        reg,
        keep: u32::MAX,
        set: 0,
    };
    let fifo = (cfg.sc_prim_fifo_size_frontend << SC_FRONTEND_PRIM_FIFO_SIZE_SHIFT)
        | (cfg.sc_prim_fifo_size_backend << SC_BACKEND_PRIM_FIFO_SIZE_SHIFT)
        | (cfg.sc_hiz_tile_fifo_size << SC_HIZ_TILE_FIFO_SIZE_SHIFT)
        | (cfg.sc_earlyz_tile_fifo_size << SC_EARLYZ_TILE_FIFO_SIZE_SHIFT);
    let mut out = Vec::with_capacity(22);
    out.push(w(
        CP_QUEUE_THRESHOLDS,
        (0x16 << ROQ_IB1_START_SHIFT) | (0x2b << ROQ_IB2_START_SHIFT),
    ));
    out.push(w(
        CP_MEQ_THRESHOLDS,
        (0x30 << MEQ1_START_SHIFT) | (0x60 << MEQ2_START_SHIFT),
    ));
    out.push(write_back(SX_DEBUG_1));
    out.push(w(SPI_CONFIG_CNTL_1, 4 << VTX_DONE_DELAY_SHIFT));
    out.push(w(PA_SC_FIFO_SIZE, fifo));
    out.push(w(VGT_NUM_INSTANCES, 1));
    out.push(w(CP_PERFMON_CNTL, 0));
    out.push(w(SQ_CONFIG, 0));
    out.push(w(
        PA_SC_FORCE_EOV_MAX_CNTS,
        (4095 << FORCE_EOV_MAX_CLK_CNT_SHIFT) | (255 << FORCE_EOV_MAX_REZ_CNT_SHIFT),
    ));
    out.push(w(
        VGT_CACHE_INVALIDATION,
        (VC_AND_TC << CACHE_INVALIDATION_SHIFT) | (ES_AND_GS_AUTO << AUTO_INVLD_EN_SHIFT),
    ));
    out.push(w(VGT_GS_VERTEX_REUSE, 16));
    out.push(w(PA_SC_LINE_STIPPLE_STATE, 0));
    out.extend(CB_PERFCOUNTER_SELECTS.iter().map(|&r| w(r, 0)));
    out.push(write_back(HDP_HOST_PATH_CNTL));
    out.push(w(
        PA_CL_ENHANCE,
        CLIP_VTX_REORDER_ENA | (3 << NUM_CLIP_SEQ_SHIFT),
    ));
    out
}

/// `gfx_v6_0_select_se_sh`'s GRBM_GFX_INDEX value; `None` is Linux's
/// `0xffffffff` (broadcast) for that level.
pub const fn grbm_gfx_index(se: Option<u8>, sh: Option<u8>, instance: Option<u8>) -> u32 {
    let mut data = match instance {
        None => GRBM_GFX_INDEX_INSTANCE_BROADCAST_WRITES,
        Some(i) => i as u32 & GRBM_GFX_INDEX_INSTANCE_INDEX_MASK,
    };
    data |= match se {
        None => GRBM_GFX_INDEX_SE_BROADCAST_WRITES,
        Some(se) => (se as u32) << GRBM_GFX_INDEX_SE_INDEX_SHIFT,
    };
    data |= match sh {
        None => GRBM_GFX_INDEX_SH_BROADCAST_WRITES,
        Some(sh) => (sh as u32) << GRBM_GFX_INDEX_SH_INDEX_SHIFT,
    };
    data
}

/// One shader array (SE `se`, SH `sh`) and the GRBM_GFX_INDEX value that
/// selects it (instance broadcast).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeSh {
    /// Shader engine.
    pub se: u8,
    /// Shader array within the SE.
    pub sh: u8,
    /// `grbm_gfx_index(Some(se), Some(sh), None)`.
    pub gfx_index: u32,
}

/// Every (SE, SH) in Linux's loop order (`for i in SEs { for j in SHs }`).
pub fn se_sh_list(cfg: &GfxConfig) -> Vec<SeSh> {
    let ses = u8::try_from(cfg.max_shader_engines).unwrap_or(u8::MAX);
    let shs = u8::try_from(cfg.max_sh_per_se).unwrap_or(u8::MAX);
    (0..ses)
        .flat_map(|se| {
            (0..shs).map(move |sh| SeSh {
                se,
                sh,
                gfx_index: grbm_gfx_index(Some(se), Some(sh), None),
            })
        })
        .collect()
}
