/*
 * Copyright 2008 Advanced Micro Devices, Inc.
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
//! AMDGPU_INFO_DEV_INFO: `struct drm_amdgpu_info_device`.
//!
//! Ported from Linux v6.12 amdgpu (MIT, notice above): amdgpu_kms.c
//! `amdgpu_info_ioctl` (the DEV_INFO case, as it runs on SI without DPM),
//! gfx_v6_0.c `gfx_v6_0_get_cu_info`; constants from amdgpu_vm.h
//! (AMDGPU_VA_RESERVED_*), amdgpu_gmc.h (AMDGPU_GMC_HOLE_*), amd_pcie.h
//! (CAIL_*) and gfx_v6_0.c `gfx_v6_0_sw_init` (ce_ram_size). Fields Linux
//! never sets on SI (NGG, gfx10+, gfx11+) stay 0.
use alloc::vec::Vec;

use super::abi::AMDGPU_FAMILY_SI;
use super::wire::Writer;
use super::{external_rev_id, DeviceFacts};

/// sizeof(struct drm_amdgpu_info_device) in Linux v6.12.
pub const DEV_INFO_BYTES: usize = 440;

/// AMDGPU_GPU_PAGE_SIZE; also PAGE_SIZE on x86_64 Redox.
const GPU_PAGE_SIZE: u32 = 4096;
/// AMDGPU_VA_RESERVED_BOTTOM.
const VA_RESERVED_BOTTOM: u64 = 1 << 16;
/// AMDGPU_VA_RESERVED_TOP: TRAP (8 KiB) + SEQ64 (2 MiB) + CSA (2 MiB).
const VA_RESERVED_TOP: u64 = (2 << 12) + (2 << 20) + (2 << 20);
/// AMDGPU_GMC_HOLE_START.
const GMC_HOLE_START: u64 = 0x0000_8000_0000_0000;
/// AMDGPU_GMC_HOLE_END.
const GMC_HOLE_END: u64 = 0xffff_8000_0000_0000;
/// `adev->gfx.ce_ram_size` (gfx_v6_0_sw_init).
const CE_RAM_SIZE: u32 = 0x8000;
/// CAIL_PCIE_LINK_WIDTH_SUPPORT_X32 .. X2 and their lane counts.
const LINK_WIDTHS: [(u32, u32); 6] = [
    (0x0040_0000, 32),
    (0x0020_0000, 16),
    (0x0010_0000, 12),
    (0x0008_0000, 8),
    (0x0004_0000, 4),
    (0x0002_0000, 2),
];

/// The SI-relevant fields of `struct drm_amdgpu_info_device`; everything
/// else in the struct is written as 0, as Linux leaves it on SI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevInfo {
    /// device_id.
    pub device_id: u32,
    /// chip_rev.
    pub chip_rev: u32,
    /// external_rev.
    pub external_rev: u32,
    /// pci_rev.
    pub pci_rev: u32,
    /// family.
    pub family: u32,
    /// num_shader_engines.
    pub num_shader_engines: u32,
    /// num_shader_arrays_per_engine.
    pub num_shader_arrays_per_engine: u32,
    /// gpu_counter_freq (kHz).
    pub gpu_counter_freq: u32,
    /// max_engine_clock and min_engine_clock (kHz; no DPM, so equal).
    pub engine_clock: u64,
    /// max_memory_clock and min_memory_clock (kHz).
    pub memory_clock: u64,
    /// cu_active_number.
    pub cu_active_number: u32,
    /// cu_ao_mask.
    pub cu_ao_mask: u32,
    /// cu_bitmap[se][sh].
    pub cu_bitmap: [[u32; 4]; 4],
    /// enabled_rb_pipes_mask.
    pub enabled_rb_pipes_mask: u32,
    /// num_rb_pipes.
    pub num_rb_pipes: u32,
    /// num_hw_gfx_contexts.
    pub num_hw_gfx_contexts: u32,
    /// pcie_gen.
    pub pcie_gen: u32,
    /// virtual_address_offset.
    pub virtual_address_offset: u64,
    /// virtual_address_max.
    pub virtual_address_max: u64,
    /// virtual_address_alignment.
    pub virtual_address_alignment: u32,
    /// pte_fragment_size.
    pub pte_fragment_size: u32,
    /// gart_page_size.
    pub gart_page_size: u32,
    /// ce_ram_size.
    pub ce_ram_size: u32,
    /// vram_type.
    pub vram_type: u32,
    /// vram_bit_width.
    pub vram_bit_width: u32,
    /// num_shader_visible_vgprs.
    pub num_shader_visible_vgprs: u32,
    /// num_cu_per_sh.
    pub num_cu_per_sh: u32,
    /// num_tcc_blocks.
    pub num_tcc_blocks: u32,
    /// max_gs_waves_per_vgt.
    pub max_gs_waves_per_vgt: u32,
    /// pcie_num_lanes.
    pub pcie_num_lanes: u32,
    /// cu_ao_bitmap[se][sh].
    pub cu_ao_bitmap: [[u32; 4]; 4],
    /// high_va_offset.
    pub high_va_offset: u64,
    /// high_va_max.
    pub high_va_max: u64,
}

/// `fls`: index of the highest set bit, 1-based; 0 for 0.
const fn fls(v: u32) -> u32 {
    32 - v.leading_zeros()
}

impl DevInfo {
    /// Fill the struct as `amdgpu_info_ioctl` does on SI.
    pub fn from_facts(f: &DeviceFacts) -> Self {
        let cfg = &f.gfx;
        let (cu_active_number, cu_ao_mask, cu_bitmap, cu_ao_bitmap) = cu_info(f);
        let vm_size =
            (f.vm_max_pfn.saturating_mul(u64::from(GPU_PAGE_SIZE))).saturating_sub(VA_RESERVED_TOP);
        let (high_va_offset, high_va_max) = if vm_size > GMC_HOLE_START {
            (GMC_HOLE_END, GMC_HOLE_END | vm_size)
        } else {
            (0, 0)
        };
        let pcie_gen_mask = f.pcie_gen_mask & (f.pcie_gen_mask >> 16);
        let pcie_num_lanes = LINK_WIDTHS
            .iter()
            .find(|&&(bit, _)| f.pcie_mlw_mask & bit != 0)
            .map_or(1, |&(_, lanes)| lanes);
        Self {
            device_id: u32::from(f.device_id),
            chip_rev: f.rev_id,
            external_rev: external_rev_id(cfg.chip, f.rev_id),
            pci_rev: u32::from(f.pci_rev),
            family: AMDGPU_FAMILY_SI,
            num_shader_engines: cfg.max_shader_engines,
            num_shader_arrays_per_engine: cfg.max_sh_per_se,
            gpu_counter_freq: f.xclk.wrapping_mul(10),
            engine_clock: u64::from(f.default_sclk) * 10,
            memory_clock: u64::from(f.default_mclk) * 10,
            cu_active_number,
            cu_ao_mask,
            cu_bitmap,
            enabled_rb_pipes_mask: f.backend_enable_mask,
            num_rb_pipes: cfg.max_backends_per_se.wrapping_mul(cfg.max_shader_engines),
            num_hw_gfx_contexts: cfg.max_hw_contexts,
            pcie_gen: fls(pcie_gen_mask),
            virtual_address_offset: VA_RESERVED_BOTTOM,
            virtual_address_max: vm_size.min(GMC_HOLE_START),
            virtual_address_alignment: GPU_PAGE_SIZE,
            pte_fragment_size: 1u32
                .checked_shl(f.vm_fragment_size)
                .unwrap_or(0)
                .wrapping_mul(GPU_PAGE_SIZE),
            gart_page_size: GPU_PAGE_SIZE,
            ce_ram_size: CE_RAM_SIZE,
            vram_type: f.vram_type,
            vram_bit_width: f.vram_width,
            num_shader_visible_vgprs: cfg.max_gprs,
            num_cu_per_sh: cfg.max_cu_per_sh,
            num_tcc_blocks: cfg.max_texture_channel_caches,
            max_gs_waves_per_vgt: cfg.max_gs_threads,
            pcie_num_lanes,
            cu_ao_bitmap,
            high_va_offset,
            high_va_max,
        }
    }

    /// The 440 little-endian bytes of the C struct.
    pub fn to_bytes(&self) -> Vec<u8> {
        let flat = |m: &[[u32; 4]; 4]| {
            let mut out = [0u32; 16];
            for (dst, src) in out.iter_mut().zip(m.iter().flatten()) {
                *dst = *src;
            }
            out
        };
        let mut w = Writer::with_capacity(DEV_INFO_BYTES);
        w.u32(self.device_id)
            .u32(self.chip_rev)
            .u32(self.external_rev)
            .u32(self.pci_rev)
            .u32(self.family)
            .u32(self.num_shader_engines)
            .u32(self.num_shader_arrays_per_engine)
            .u32(self.gpu_counter_freq)
            .u64(self.engine_clock)
            .u64(self.memory_clock)
            .u32(self.cu_active_number)
            .u32(self.cu_ao_mask)
            .u32s(&flat(&self.cu_bitmap))
            .u32(self.enabled_rb_pipes_mask)
            .u32(self.num_rb_pipes)
            .u32(self.num_hw_gfx_contexts)
            .u32(self.pcie_gen)
            .u64(0) // ids_flags: not an APU, no MCBP, no TMZ on SI.
            .u64(self.virtual_address_offset)
            .u64(self.virtual_address_max)
            .u32(self.virtual_address_alignment)
            .u32(self.pte_fragment_size)
            .u32(self.gart_page_size)
            .u32(self.ce_ram_size)
            .u32(self.vram_type)
            .u32(self.vram_bit_width)
            .u32(0) // vce_harvest_config
            .u32(0) // gc_double_offchip_lds_buf
            .pad(4 * 8 + 4 * 4) // NGG buffer addresses and sizes
            .u32(0) // wave_front_size: gfx_v6_0 never sets it
            .u32(self.num_shader_visible_vgprs)
            .u32(self.num_cu_per_sh)
            .u32(self.num_tcc_blocks)
            .u32(0) // gs_vgt_table_depth
            .u32(0) // gs_prim_buffer_depth
            .u32(self.max_gs_waves_per_vgt)
            .u32(self.pcie_num_lanes)
            .u32s(&flat(&self.cu_ao_bitmap))
            .u64(self.high_va_offset)
            .u64(self.high_va_max)
            .u32(0) // pa_sc_tile_steering_override (gfx10+)
            .pad(4) // alignment of tcc_disabled_mask
            .u64(0) // tcc_disabled_mask
            .u64(self.engine_clock) // min_engine_clock
            .u64(self.memory_clock); // min_memory_clock
                                     // tcp_cache_size .. csa_alignment: gfx11+ only, then tail padding.
        let rest = DEV_INFO_BYTES.saturating_sub(w.len());
        w.pad(rest);
        w.finish()
    }
}

/// `gfx_v6_0_get_cu_info` for a dGPU: (number, ao_cu_mask, bitmap,
/// ao_cu_bitmap). Only the chip's SE x SH entries are filled, the rest
/// stay 0 as in Linux's zeroed `cu_info`.
fn cu_info(f: &DeviceFacts) -> CuInfo {
    let cfg = &f.gfx;
    let ao_cu_num = cfg.max_cu_per_sh;
    let mut active = 0u32;
    let mut ao_mask = 0u32;
    let mut bitmaps = [[0u32; 4]; 4];
    let mut ao_bitmap = [[0u32; 4]; 4];
    let ses = cfg.max_shader_engines.min(4) as usize;
    let shs = cfg.max_sh_per_se.min(4) as usize;
    for (i, (row, ao_row)) in f
        .cu_bitmap
        .iter()
        .zip(ao_bitmap.iter_mut())
        .enumerate()
        .take(ses)
    {
        for (j, (&bitmap, ao)) in row.iter().zip(ao_row.iter_mut()).enumerate().take(shs) {
            if let Some(dst) = bitmaps.get_mut(i).and_then(|r| r.get_mut(j)) {
                *dst = bitmap;
            }
            let mut counter = 0;
            for k in 0..cfg.max_cu_per_sh.min(32) {
                let mask = 1u32 << k;
                if bitmap & mask != 0 {
                    if counter < ao_cu_num {
                        *ao |= mask;
                    }
                    counter += 1;
                }
            }
            active += counter;
            if i < 2 && j < 2 {
                ao_mask |= *ao << (i * 16 + j * 8);
            }
        }
    }
    (active, ao_mask, bitmaps, ao_bitmap)
}

type CuInfo = (u32, u32, [[u32; 4]; 4], [[u32; 4]; 4]);
