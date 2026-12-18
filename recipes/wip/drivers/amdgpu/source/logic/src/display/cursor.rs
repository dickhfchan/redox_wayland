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
//! The hardware cursor of one CRTC: a 32-bit premultiplied ARGB image
//! of up to 64x64 pixels in VRAM, drawn over the primary surface.
//!
//! Ported from Linux dce_v6_0.c (MIT, notice above):
//! `dce_v6_0_crtc_cursor_set2` with `dce_v6_0_lock_cursor`,
//! `dce_v6_0_cursor_move_locked`, `dce_v6_0_show_cursor` and
//! `dce_v6_0_hide_cursor`. The position is the image's top-left corner
//! on the CRTC (a DRM hotspot is the caller's to subtract). The image's
//! pitch is its width: there is no pitch register.
use alloc::vec;
use alloc::vec::Vec;

use super::regs::CRTC_OFFSETS;
use crate::reg::{fits_40_bits, RegWrite};

/// Cursor registers of CRTC 0 (dce_6_0_d.h); others add the CRTC offset.
pub mod reg {
    /// CUR_CONTROL.
    pub const CONTROL: u32 = 0x1A66;
    /// CUR_SURFACE_ADDRESS.
    pub const SURFACE_ADDRESS: u32 = 0x1A67;
    /// CUR_SIZE: (width - 1) << 16 | (height - 1).
    pub const SIZE: u32 = 0x1A68;
    /// CUR_SURFACE_ADDRESS_HIGH.
    pub const SURFACE_ADDRESS_HIGH: u32 = 0x1A69;
    /// CUR_POSITION: x << 16 | y.
    pub const POSITION: u32 = 0x1A6A;
    /// CUR_HOT_SPOT: the image pixel shown at the position.
    pub const HOT_SPOT: u32 = 0x1A6B;
    /// CUR_UPDATE.
    pub const UPDATE: u32 = 0x1A6E;
    /// CUR_CONTROL: CURSOR_EN.
    pub const CONTROL_EN: u32 = 1;
    /// CUR_CONTROL: CURSOR_MODE = CURSOR_24_8_PRE_MULT, CURSOR_URGENT_CONTROL
    /// = CURSOR_URGENT_1_2.
    pub const CONTROL_MODE: u32 = 2 << 8 | 4 << 24;
    /// CUR_UPDATE: CURSOR_UPDATE_LOCK.
    pub const UPDATE_LOCK: u32 = 1 << 16;
}

/// Largest cursor (`CURSOR_WIDTH`, `CURSOR_HEIGHT` of amdgpu_mode.h).
pub const MAX_SIZE: u32 = 64;
/// CUR_POSITION fields are 14 bits.
const MAX_POS: i32 = 0x3FFF;
/// Cursor BOs are whole pages.
const ALIGN: u64 = 4096;

/// A cursor image in VRAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorImage {
    /// MC address.
    pub address: u64,
    /// Width in pixels (also the pitch).
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Why a cursor cannot be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorError {
    /// No such CRTC.
    BadCrtc,
    /// Zero or over [`MAX_SIZE`].
    BadSize,
    /// Address not page aligned.
    Misaligned,
    /// Address beyond 40 bits.
    AddressTooHigh,
}

/// The on-screen coordinate and the image origin for position `p`.
fn clamp(p: i32) -> (u32, u32) {
    if p < 0 {
        (0, p.unsigned_abs().min(MAX_SIZE - 1))
    } else {
        (p.min(MAX_POS).unsigned_abs(), 0)
    }
}

/// Show `img` on CRTC `crtc` with its top-left corner at `(x, y)`, or
/// move it there; `cur_update` is CUR_UPDATE as read.
pub fn show_writes(
    crtc: usize,
    cur_update: u32,
    img: &CursorImage,
    (x, y): (i32, i32),
) -> Result<Vec<RegWrite>, CursorError> {
    let off = *CRTC_OFFSETS.get(crtc).ok_or(CursorError::BadCrtc)?;
    let size = |n: u32| (1..=MAX_SIZE).contains(&n);
    if !size(img.width) || !size(img.height) {
        return Err(CursorError::BadSize);
    }
    if !img.address.is_multiple_of(ALIGN) {
        return Err(CursorError::Misaligned);
    }
    if !fits_40_bits(img.address) {
        return Err(CursorError::AddressTooHigh);
    }
    let [l0, l1, l2, l3, h0, h1, h2, h3] = img.address.to_le_bytes();
    let (x, xorigin) = clamp(x);
    let (y, yorigin) = clamp(y);
    let w = |r: u32, value: u32| RegWrite::new(r + off, value);
    Ok(vec![
        w(reg::UPDATE, cur_update | reg::UPDATE_LOCK),
        w(reg::POSITION, x << 16 | y),
        w(reg::HOT_SPOT, xorigin << 16 | yorigin),
        w(reg::SIZE, (img.width - 1) << 16 | (img.height - 1)),
        w(
            reg::SURFACE_ADDRESS_HIGH,
            u32::from_le_bytes([h0, h1, h2, h3]),
        ),
        w(reg::SURFACE_ADDRESS, u32::from_le_bytes([l0, l1, l2, l3])),
        w(reg::CONTROL, reg::CONTROL_EN | reg::CONTROL_MODE),
        w(reg::UPDATE, cur_update & !reg::UPDATE_LOCK),
    ])
}

/// Hide the cursor of CRTC `crtc` (`None`: no such CRTC).
pub fn hide_writes(crtc: usize) -> Option<Vec<RegWrite>> {
    let off = *CRTC_OFFSETS.get(crtc)?;
    Some(vec![RegWrite::new(reg::CONTROL + off, reg::CONTROL_MODE)])
}
