/*
 * Copyright 2007-2018 Advanced Micro Devices, Inc.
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
//! VRAM that must be reserved before the allocator hands anything out.
//!
//! Ported from Linux amdgpu (MIT, notice above):
//! `gmc_v6_0_get_vbios_fb_size` (gmc_v6_0.c), `amdgpu_gmc_init_vga_resv_regions`
//! (amdgpu_gmc.c), the SR-IOV branch of `amdgpu_atombios_allocate_fb_scratch`
//! (amdgpu_atombios.c) and the size check in
//! `amdgpu_ttm_init_vram_resv_regions` (amdgpu_ttm.c). Register fields from
//! asic_reg/dce/dce_6_0_sh_mask.h.
use alloc::vec::Vec;

/// AMDGPU_VBIOS_VGA_ALLOCATION: 8 MiB VGA emulator + 1 MiB framebuffer.
pub const VBIOS_VGA_ALLOCATION: u64 = 9 << 20;
/// D1VGA_CONTROL__D1VGA_MODE_ENABLE_MASK.
const D1VGA_MODE_ENABLE: u32 = 0x1;
/// VIEWPORT_SIZE__VIEWPORT_HEIGHT_MASK (shift 0) / WIDTH (shift 16).
const VIEWPORT_FIELD: u32 = 0x3FFF;
/// The pre-OS buffer may leave no less than this much VRAM.
const MIN_VRAM_LEFT: u64 = 8 << 20;
/// ATOM_VRAM_OPERATION_FLAGS_MASK / _SHIFT and
/// ATOM_VRAM_BLOCK_SRIOV_MSG_SHARE_RESERVATION (atombios.h).
const ATOM_VRAM_FLAGS_MASK: u32 = 0xC000_0000;
const ATOM_VRAM_SRIOV_RESERVATION: u32 = 0x2 << 30;

/// A reserved byte range of VRAM (offset from the start of VRAM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reservation {
    /// Byte offset into VRAM.
    pub offset: u64,
    /// Length in bytes.
    pub size: u64,
}

/// Bytes the pre-OS (VBIOS/GOP) framebuffer uses, from the raw values of
/// mmD1VGA_CONTROL (0xCC) and mmVIEWPORT_SIZE (0x1B5D).
pub fn vbios_fb_size(d1vga_control: u32, viewport_size: u32) -> u64 {
    if d1vga_control & D1VGA_MODE_ENABLE != 0 {
        return VBIOS_VGA_ALLOCATION;
    }
    let height = u64::from(viewport_size & VIEWPORT_FIELD);
    let width = u64::from((viewport_size >> 16) & VIEWPORT_FIELD);
    height * width * 4
}

/// The stolen-VGA reservations at the start of VRAM.
///
/// `keep_stolen` is Linux's `keep_stolen_vga_memory` (on SI: Apple boards
/// with VRAM at MC 0); `has_display` is false for display-less parts.
/// Unlike Linux, a pre-OS size above `real_vram` cannot wrap the
/// "would leave less than 8 MiB" check: it reserves nothing.
pub fn stolen_vga_reservations(
    real_vram: u64,
    fb_size: u64,
    keep_stolen: bool,
    has_display: bool,
) -> Vec<Reservation> {
    let mut size = if has_display { fb_size } else { 0 };
    if has_display && keep_stolen {
        size = size.max(VBIOS_VGA_ALLOCATION);
    }
    if real_vram.saturating_sub(size) < MIN_VRAM_LEFT {
        size = 0;
    }
    let mut out = Vec::new();
    if size > VBIOS_VGA_ALLOCATION {
        out.push(Reservation {
            offset: 0,
            size: VBIOS_VGA_ALLOCATION,
        });
        out.push(Reservation {
            offset: VBIOS_VGA_ALLOCATION,
            size: size - VBIOS_VGA_ALLOCATION,
        });
    } else if size > 0 {
        out.push(Reservation { offset: 0, size });
    }
    out
}

/// The VRAM_UsageByFirmware reservation, from `ulStartAddrUsedByFirmware`
/// and `usFirmwareUseInKb`. Only the SR-IOV flag value reserves VRAM;
/// otherwise the entry just sizes the ATOM scratch buffer (see
/// `FirmwareVramUsage::scratch_bytes`). Dropped when it does not fit in
/// `visible_vram` bytes or is empty.
pub fn firmware_vram_reservation(
    start_addr: u32,
    size_kb: u16,
    visible_vram: u64,
) -> Option<Reservation> {
    if start_addr & ATOM_VRAM_FLAGS_MASK != ATOM_VRAM_SRIOV_RESERVATION {
        return None;
    }
    let size = u64::from(size_kb) << 10;
    if size == 0 || size > visible_vram {
        return None;
    }
    Some(Reservation {
        offset: u64::from(start_addr & !ATOM_VRAM_FLAGS_MASK) << 10,
        size,
    })
}
