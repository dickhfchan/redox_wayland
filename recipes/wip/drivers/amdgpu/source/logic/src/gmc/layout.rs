/*
 * Copyright 2008-2018 Advanced Micro Devices, Inc.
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
//! Where VRAM, the GART aperture and AGP sit in the 40-bit MC address space,
//! and how big the per-process GPUVM is.
//!
//! Ported from Linux amdgpu (MIT, notice above):
//! gmc_v6_0.c `gmc_v6_0_vram_gtt_location`, `gmc_v6_0_mc_init` (GART size),
//! `gmc_v6_0_sw_init` (`amdgpu_vm_adjust_size(adev, 64, 9, 1, 40)`, mc_mask),
//! amdgpu_gmc.c `amdgpu_gmc_vram_location`, `amdgpu_gmc_gart_location`
//! (AMDGPU_GART_PLACEMENT_LOW), `amdgpu_gmc_set_agp_default`, and amdgpu_vm.c
//! `amdgpu_vm_adjust_size` / `amdgpu_vm_get_block_size` with the module
//! parameters at their defaults.

/// `adev->gmc.mc_mask` on SI: 40-bit MC addresses.
pub const MC_MASK: u64 = 0xFF_FFFF_FFFF;
/// GART size gmc_v6_0_mc_init picks for Tahiti/Pitcairn/Verde/Oland.
pub const GART_SIZE_PITCAIRN: u64 = 1 << 30;
/// GART size for Hainan and anything else.
pub const GART_SIZE_DEFAULT: u64 = 256 << 20;
/// `amdgpu_gmc_set_agp_default`: start above end disables AGP.
pub const AGP_DISABLED_START: u64 = 0xFFFF_FFFF_FFFF;
const SZ_4G: u64 = 1 << 32;
const GPU_PAGE: u64 = 4096;

/// Inputs read from the hardware or chosen by the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McInputs {
    /// Raw mmMC_VM_FB_LOCATION as left by the VBIOS.
    pub fb_location: u32,
    /// VRAM size in bytes (`si::vram_bytes(CONFIG_MEMSIZE)`).
    pub vram_bytes: u64,
    /// CPU-visible VRAM aperture (BAR0) size in bytes.
    pub aperture_bytes: u64,
    /// Requested GART size in bytes (e.g. [`GART_SIZE_PITCAIRN`]).
    pub gart_bytes: u64,
}

/// The resulting MC address map (inclusive ends, like Linux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McLayout {
    /// First MC address of VRAM.
    pub vram_start: u64,
    /// Last MC address of VRAM.
    pub vram_end: u64,
    /// Usable VRAM bytes.
    pub real_vram_size: u64,
    /// CPU-visible VRAM bytes.
    pub visible_vram_size: u64,
    /// First MC address of the GART aperture.
    pub gart_start: u64,
    /// Last MC address of the GART aperture.
    pub gart_end: u64,
    /// GART bytes (may be smaller than requested if it did not fit).
    pub gart_size: u64,
    /// AGP aperture start (disabled: [`AGP_DISABLED_START`]).
    pub agp_start: u64,
    /// AGP aperture end (disabled: 0).
    pub agp_end: u64,
    /// AGP aperture size (disabled: 0).
    pub agp_size: u64,
}

/// Why no layout could be computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutError {
    /// VRAM size is zero.
    ZeroVram,
    /// VRAM does not fit below [`MC_MASK`] at the FB location.
    VramOutsideMc,
    /// GART size is zero or not a multiple of 4 KiB.
    BadGartSize,
    /// No room for any GART aperture.
    GartDoesNotFit,
}

/// VRAM's MC base from mmMC_VM_FB_LOCATION (bits 15:0, 16 MiB units).
pub fn vram_base_from_fb_location(fb_location: u32) -> u64 {
    u64::from(fb_location & 0xFFFF) << 24
}

/// The mmMC_VM_FB_LOCATION value describing `layout`'s VRAM (top in bits
/// 31:16, base in 15:0). amdgpu only reads this register; radeon's
/// `si_mc_program` wrote it this way. Useful to check the VBIOS value.
pub fn fb_location_value(layout: &McLayout) -> u32 {
    let top = (layout.vram_end >> 24) & 0xFFFF;
    let base = (layout.vram_start >> 24) & 0xFFFF;
    // Both halves are masked to 16 bits, so this cannot truncate.
    u32::try_from((top << 16) | base).unwrap_or(0)
}

fn align_4g(x: u64) -> Option<u64> {
    Some(x.checked_add(SZ_4G - 1)? & !(SZ_4G - 1))
}

/// Place VRAM at the VBIOS FB location, GART low, AGP disabled.
pub fn mc_layout(inputs: &McInputs) -> Result<McLayout, LayoutError> {
    if inputs.vram_bytes == 0 {
        return Err(LayoutError::ZeroVram);
    }
    if inputs.gart_bytes == 0 || !inputs.gart_bytes.is_multiple_of(GPU_PAGE) {
        return Err(LayoutError::BadGartSize);
    }
    let vram_start = vram_base_from_fb_location(inputs.fb_location);
    let vram_end = vram_start
        .checked_add(inputs.vram_bytes - 1)
        .filter(|end| *end <= MC_MASK)
        .ok_or(LayoutError::VramOutsideMc)?;
    let (gart_start, gart_size) = gart_location(vram_start, vram_end, inputs.gart_bytes)?;
    Ok(McLayout {
        vram_start,
        vram_end,
        real_vram_size: inputs.vram_bytes,
        visible_vram_size: inputs.aperture_bytes.min(inputs.vram_bytes),
        gart_start,
        gart_end: gart_start + gart_size - 1,
        gart_size,
        agp_start: AGP_DISABLED_START,
        agp_end: 0,
        agp_size: 0,
    })
}

/// `amdgpu_gmc_gart_location(..., AMDGPU_GART_PLACEMENT_LOW)`.
fn gart_location(fb_start: u64, fb_end: u64, size: u64) -> Result<(u64, u64), LayoutError> {
    // The GMC hole starts far above 40 bits, so mc_mask is the limit.
    let size_bf = fb_start;
    let size_af = align_4g(fb_end + 1)
        .map(|a| (MC_MASK + 1).saturating_sub(a))
        .unwrap_or(0);
    let size = size.min(size_bf.max(size_af));
    if size == 0 {
        return Err(LayoutError::GartDoesNotFit);
    }
    let start = if size_bf >= size {
        0
    } else {
        // Linux aligns fb_end (not fb_end + 1); kept as is.
        align_4g(fb_end).ok_or(LayoutError::GartDoesNotFit)?
    };
    let start = start & !(SZ_4G - 1);
    match start.checked_add(size - 1) {
        Some(end) if end <= MC_MASK => Ok((start, size)),
        _ => Err(LayoutError::GartDoesNotFit),
    }
}

/// GPUVM geometry (`adev->vm_manager`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmConfig {
    /// Per-process VM size in GiB.
    pub vm_size_gb: u32,
    /// Number of 4 KiB GPU pages in a VM.
    pub max_pfn: u64,
    /// Directory levels above the page tables (1 on SI: PD + PT).
    pub num_level: u32,
    /// log2 of PTEs per page table.
    pub block_size: u32,
    /// log2 of the largest PTE fragment, in pages.
    pub fragment_size: u32,
}

/// `amdgpu_vm_adjust_size(adev, 64, 9, 1, 40)` for a machine with
/// `phys_ram_bytes` of RAM: VM = RAM * 3 rounded up to a power of two,
/// clamped to 64 GiB .. 1 TiB.
pub fn vm_config(phys_ram_bytes: u64) -> VmConfig {
    const MIN_GB: u64 = 64;
    const MAX_GB: u64 = 1 << (40 - 30);
    let ram_gb = phys_ram_bytes.div_ceil(1 << 30);
    let want = ram_gb.saturating_mul(3).clamp(MIN_GB, MAX_GB);
    let vm_size_gb = u32::try_from(want.next_power_of_two()).unwrap_or(1 << 10);
    let max_pfn = u64::from(vm_size_gb) << 18;
    // Linux reuses `tmp` (the level count) as the input of
    // amdgpu_vm_get_block_size; kept, it gives 10 bits on SI.
    let bits = max_pfn.next_power_of_two().ilog2();
    let tmp = bits.div_ceil(9).saturating_sub(1).max(1);
    let num_level = tmp.min(1);
    let block_size = if num_level > 1 {
        9
    } else {
        get_block_size(u64::from(tmp))
    };
    VmConfig {
        vm_size_gb,
        max_pfn,
        num_level,
        block_size,
        fragment_size: 9,
    }
}

/// `amdgpu_vm_get_block_size`.
fn get_block_size(vm_size: u64) -> u32 {
    let bits = vm_size.max(1).ilog2() + 18;
    if vm_size <= 8 {
        bits - 9
    } else {
        (bits + 3) / 2
    }
}
