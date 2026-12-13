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
//! The primary graphics surface of one CRTC.
//!
//! Ported from Linux dce_v6_0.c (MIT, notice above):
//! `dce_v6_0_crtc_do_set_base` (with `dce_v6_0_vga_enable(false)` and
//! `dce_v6_0_grph_enable(true)`) and `dce_v6_0_page_flip`. Linear
//! surfaces only (tiling flags 0: ARRAY_LINEAR_GENERAL, pipe config 0),
//! little-endian (no swap). Read-modify-write registers take the value
//! the daemon read. The surface checks that the DRM core would do
//! (viewport inside the framebuffer, pitch) are done here.
use alloc::vec;
use alloc::vec::Vec;

use super::regs::{self, grph, CRTC_OFFSETS, VGA_CONTROL};
use crate::reg::{fits_40_bits, RegWrite};

/// Scan-out formats DCE6 supports (DRM fourcc names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum PixelFormat {
    C8,
    Xrgb4444,
    Xrgb1555,
    Bgrx5551,
    Rgb565,
    Xrgb8888,
    Xbgr8888,
    Xrgb2101010,
    Bgrx1010102,
}

impl PixelFormat {
    /// Bytes per pixel.
    pub fn cpp(self) -> u32 {
        match self {
            Self::C8 => 1,
            Self::Xrgb4444 | Self::Xrgb1555 | Self::Bgrx5551 | Self::Rgb565 => 2,
            _ => 4,
        }
    }

    /// (GRPH_CONTROL depth|format, GRPH_SWAP_CNTL, 10-bit LUT bypass).
    fn control(self) -> (u32, u32, bool) {
        use grph::*;
        let c = |depth: u32, format: u32| depth << DEPTH_SHIFT | format << FORMAT_SHIFT;
        match self {
            Self::C8 => (c(DEPTH_8BPP, FORMAT_INDEXED), 0, false),
            Self::Xrgb4444 => (c(DEPTH_16BPP, FORMAT_ARGB4444), 0, false),
            Self::Xrgb1555 => (c(DEPTH_16BPP, FORMAT_ARGB1555), 0, false),
            Self::Bgrx5551 => (c(DEPTH_16BPP, FORMAT_BGRA5551), 0, false),
            Self::Rgb565 => (c(DEPTH_16BPP, FORMAT_ARGB565), 0, false),
            Self::Xrgb8888 => (c(DEPTH_32BPP, FORMAT_ARGB8888), 0, false),
            Self::Xbgr8888 => {
                let swap = RED_SEL_B << RED_CROSSBAR_SHIFT | BLUE_SEL_R << BLUE_CROSSBAR_SHIFT;
                (c(DEPTH_32BPP, FORMAT_ARGB8888), swap, false)
            }
            Self::Xrgb2101010 => (c(DEPTH_32BPP, FORMAT_ARGB2101010), 0, true),
            Self::Bgrx1010102 => (c(DEPTH_32BPP, FORMAT_BGRA1010102), 0, true),
        }
    }
}

/// A framebuffer in VRAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    /// MC address (256-byte aligned, 40 bits).
    pub address: u64,
    /// Pixel format.
    pub format: PixelFormat,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes per line.
    pub pitch: u32,
}

/// Register values `dce_v6_0_crtc_do_set_base` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetBaseReads {
    /// DnVGA_CONTROL.
    pub vga_control: u32,
    /// GRPH_LUT_10BIT_BYPASS.
    pub lut_10bit_bypass: u32,
}

/// Why a surface cannot be scanned out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceError {
    /// No such CRTC.
    BadCrtc,
    /// Address not 256-byte aligned.
    Misaligned,
    /// Address beyond 40 bits.
    AddressTooHigh,
    /// Pitch not a whole number of pixels, too small or too large.
    BadPitch,
    /// Zero or too large width/height.
    BadSize,
    /// The viewport does not fit in the surface.
    ViewportOutside,
}

/// GRPH_X_END / GRPH_PITCH are 15 bits.
const MAX_DIM: u32 = 0x7FFF;
/// VIEWPORT_SIZE fields are 14 bits.
const MAX_VIEWPORT: u32 = 0x3FFF;

fn check(s: &Surface) -> Result<u32, SurfaceError> {
    if !s.address.is_multiple_of(256) {
        return Err(SurfaceError::Misaligned);
    }
    if !fits_40_bits(s.address) {
        return Err(SurfaceError::AddressTooHigh);
    }
    if s.width == 0 || s.height == 0 || s.width > MAX_DIM || s.height > MAX_DIM {
        return Err(SurfaceError::BadSize);
    }
    let cpp = s.format.cpp();
    let pitch_px = s.pitch / cpp;
    if !s.pitch.is_multiple_of(cpp) || pitch_px < s.width || pitch_px > MAX_DIM {
        return Err(SurfaceError::BadPitch);
    }
    Ok(pitch_px)
}

fn split(address: u64) -> (u32, u32) {
    let [l0, l1, l2, l3, h0, h1, h2, h3] = address.to_le_bytes();
    (
        u32::from_le_bytes([h0, h1, h2, h3]),
        u32::from_le_bytes([l0, l1, l2, l3]),
    )
}

/// The aligned viewport origin and the even viewport height, if the
/// viewport fits in the surface and the VIEWPORT_SIZE fields.
fn viewport(
    s: &Surface,
    (x, y): (u32, u32),
    (hdisplay, vdisplay): (u32, u32),
) -> Result<((u32, u32), u32), SurfaceError> {
    let (x, y) = (x & !3, y & !1);
    let inside = |pos: u32, len: u32, max: u32| pos.checked_add(len).is_some_and(|end| end <= max);
    let view_h = vdisplay.saturating_add(1) & !1;
    if hdisplay == 0
        || vdisplay == 0
        || !inside(x, hdisplay, s.width)
        || !inside(y, vdisplay, s.height)
        || hdisplay > MAX_VIEWPORT
        || view_h > MAX_VIEWPORT
    {
        return Err(SurfaceError::ViewportOutside);
    }
    Ok(((x, y), view_h))
}

/// `dce_v6_0_crtc_do_set_base` for CRTC `crtc`, scanning out `surface`
/// from `(x, y)` with an `hdisplay` x `vdisplay` mode.
pub fn set_base_writes(
    crtc: usize,
    s: &Surface,
    (x, y): (u32, u32),
    (hdisplay, vdisplay): (u32, u32),
    reads: SetBaseReads,
) -> Result<Vec<RegWrite>, SurfaceError> {
    let off = *CRTC_OFFSETS.get(crtc).ok_or(SurfaceError::BadCrtc)?;
    let vga = *VGA_CONTROL.get(crtc).ok_or(SurfaceError::BadCrtc)?;
    let pitch_px = check(s)?;
    let ((x, y), view_h) = viewport(s, (x, y), (hdisplay, vdisplay))?;
    let (control, swap, bypass) = s.format.control();
    let (hi, lo) = split(s.address);
    let lo = lo & grph::SURFACE_ADDRESS_MASK;
    let lut = (reads.lut_10bit_bypass & !grph::LUT_10BIT_BYPASS_EN)
        | if bypass { grph::LUT_10BIT_BYPASS_EN } else { 0 };
    let w = |reg: u32, value: u32| RegWrite::new(reg + off, value);
    Ok(vec![
        RegWrite::new(vga, reads.vga_control & !1),
        w(regs::GRPH_FLIP_CONTROL, 0),
        w(regs::GRPH_PRIMARY_SURFACE_ADDRESS_HIGH, hi),
        w(regs::GRPH_SECONDARY_SURFACE_ADDRESS_HIGH, hi),
        w(regs::GRPH_PRIMARY_SURFACE_ADDRESS, lo),
        w(regs::GRPH_SECONDARY_SURFACE_ADDRESS, lo),
        w(
            regs::GRPH_CONTROL,
            control | grph::ARRAY_LINEAR_GENERAL << grph::ARRAY_MODE_SHIFT,
        ),
        w(regs::GRPH_SWAP_CNTL, swap),
        w(regs::GRPH_LUT_10BIT_BYPASS, lut),
        w(regs::GRPH_SURFACE_OFFSET_X, 0),
        w(regs::GRPH_SURFACE_OFFSET_Y, 0),
        w(regs::GRPH_X_START, 0),
        w(regs::GRPH_Y_START, 0),
        w(regs::GRPH_X_END, s.width),
        w(regs::GRPH_Y_END, s.height),
        w(regs::GRPH_PITCH, pitch_px),
        w(regs::GRPH_ENABLE, 1),
        w(regs::DESKTOP_HEIGHT, s.height),
        w(regs::VIEWPORT_START, x << 16 | y),
        w(regs::VIEWPORT_SIZE, hdisplay << 16 | view_h),
        w(regs::MASTER_UPDATE_MODE, 0),
    ])
}

/// `dce_v6_0_page_flip`: point CRTC `crtc` at `s` (same size and format
/// as the current surface); writing the low address triggers the flip.
/// `async_flip` flips at hsync instead of vsync.
pub fn page_flip_writes(
    crtc: usize,
    s: &Surface,
    async_flip: bool,
) -> Result<Vec<RegWrite>, SurfaceError> {
    let off = *CRTC_OFFSETS.get(crtc).ok_or(SurfaceError::BadCrtc)?;
    let pitch_px = check(s)?;
    let (hi, lo) = split(s.address);
    let flip = if async_flip {
        grph::SURFACE_UPDATE_H_RETRACE_EN
    } else {
        0
    };
    Ok(vec![
        RegWrite::new(regs::GRPH_FLIP_CONTROL + off, flip),
        RegWrite::new(regs::GRPH_PITCH + off, pitch_px),
        RegWrite::new(regs::GRPH_PRIMARY_SURFACE_ADDRESS_HIGH + off, hi),
        RegWrite::new(regs::GRPH_PRIMARY_SURFACE_ADDRESS + off, lo),
    ])
}
