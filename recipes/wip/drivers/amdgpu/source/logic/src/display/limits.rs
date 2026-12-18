/*
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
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
//! Mode validation against DCE6 limits.
//!
//! Ported from Linux amdgpu (MIT, notice above): the clock checks of
//! `amdgpu_connector_dvi_mode_valid` / `_vga_mode_valid`
//! (amdgpu_connectors.c), `amdgpu_dig_monitor_is_duallink`
//! (amdgpu_encoders.c), `amdgpu_atombios_dp_get_max_dp_pix_clock`
//! (atombios_dp.c), plus DCE6 hardware limits from dce_6_0_sh_mask.h
//! (13-bit CRTC_H/V_TOTAL) and the line-buffer sizes of
//! `dce_v6_0_line_buffer_adjust`.
use super::mode::{flags, Mode};

/// CRTC_H_TOTAL / CRTC_V_TOTAL hold `total - 1` in 13 bits.
pub const MAX_TOTAL: u32 = 0x2000;
/// Single-link TMDS limit (kHz).
pub const MAX_DVI_SINGLE_LINK_KHZ: u32 = 165_000;
/// `amdgpu_max_hdmi_pixel_clock` before Tonga (kHz).
pub const MAX_HDMI_KHZ: u32 = 297_000;
/// FirmwareInfo usMaxPixelClock default when the VBIOS gives 0 (10 kHz).
pub const DEFAULT_MAX_PIXEL_CLOCK: u32 = 40_000;

/// Why a mode cannot be driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeError {
    /// Pixel clock is zero.
    ClockZero,
    /// Pixel clock above the limit (`MODE_CLOCK_HIGH`).
    ClockHigh,
    /// Sync/blank positions out of order or zero sizes.
    BadTiming,
    /// Horizontal total does not fit CRTC_H_TOTAL.
    HTotalTooLarge,
    /// Vertical total does not fit CRTC_V_TOTAL.
    VTotalTooLarge,
    /// Wider than the line buffer can hold two lines of.
    TooWide,
    /// Interlace / double scan: not supported in M1.
    Unsupported,
}

/// What a CRTC + connector can drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeLimits {
    /// Highest pixel clock (kHz).
    pub max_pixel_clock_khz: u32,
    /// Line buffer allocated to the CRTC, in pixels (the return value of
    /// `dce_v6_0_line_buffer_adjust`: 8192 shared, 16384 whole).
    pub line_buffer_pixels: u32,
}

impl ModeLimits {
    /// Limits from FirmwareInfo's usMaxPixelClock (10 kHz units, 0 means
    /// 400 MHz), an optional connector limit (kHz) and whether the CRTC
    /// shares its line buffer with its pair.
    pub fn dce6(max_pixel_clock_10khz: u32, connector_khz: Option<u32>, lb_shared: bool) -> Self {
        let fw = if max_pixel_clock_10khz == 0 {
            DEFAULT_MAX_PIXEL_CLOCK
        } else {
            max_pixel_clock_10khz
        };
        let fw_khz = fw.saturating_mul(10);
        Self {
            max_pixel_clock_khz: connector_khz.map_or(fw_khz, |c| c.min(fw_khz)),
            line_buffer_pixels: if lb_shared { 4096 * 2 } else { 8192 * 2 },
        }
    }
}

fn ordered(active: u32, start: u32, end: u32, total: u32) -> bool {
    active > 0 && active <= start && start <= end && end <= total && active < total
}

/// Check `mode` against `limits` (the clock checks of the connector
/// `mode_valid` hooks plus the DCE6 register and line-buffer limits).
pub fn validate(mode: &Mode, limits: &ModeLimits) -> Result<(), ModeError> {
    if mode.clock == 0 {
        return Err(ModeError::ClockZero);
    }
    if mode.flags & (flags::INTERLACE | flags::DBLSCAN) != 0 {
        return Err(ModeError::Unsupported);
    }
    let h = ordered(mode.hdisplay, mode.hsync_start, mode.hsync_end, mode.htotal);
    let v = ordered(mode.vdisplay, mode.vsync_start, mode.vsync_end, mode.vtotal);
    if !h || !v {
        return Err(ModeError::BadTiming);
    }
    if mode.htotal > MAX_TOTAL {
        return Err(ModeError::HTotalTooLarge);
    }
    if mode.vtotal > MAX_TOTAL {
        return Err(ModeError::VTotalTooLarge);
    }
    if mode.hdisplay > limits.line_buffer_pixels / 2 {
        return Err(ModeError::TooWide);
    }
    if mode.clock > limits.max_pixel_clock_khz {
        return Err(ModeError::ClockHigh);
    }
    Ok(())
}

/// The digital clock limit of a DVI/HDMI connector by its
/// CONNECTOR_OBJECT_ID (`amdgpu_connector_dvi_mode_valid`); `is_hdmi` is
/// the sink's EDID HDMI flag. `None` for other connectors (`MODE_BAD`).
pub fn digital_max_clock_khz(connector_object_id: u8, is_hdmi: bool) -> Option<u32> {
    let limit = match connector_object_id {
        0x0C => MAX_HDMI_KHZ,
        0x01 | 0x03 => MAX_DVI_SINGLE_LINK_KHZ,
        0x02 | 0x04 | 0x0D => MAX_DVI_SINGLE_LINK_KHZ * 2,
        _ => return None,
    };
    Some(if is_hdmi { MAX_HDMI_KHZ } else { limit })
}

/// Highest pixel clock (kHz) a DP link carries: rate (kHz) x lanes x 8 / bpp.
pub fn dp_max_pixel_clock_khz(link_rate_khz: u32, lanes: u32, bpp: u32) -> u32 {
    if bpp == 0 {
        return 0;
    }
    let c = u64::from(link_rate_khz) * u64::from(lanes) * 8 / u64::from(bpp);
    u32::try_from(c).unwrap_or(u32::MAX)
}

/// Whether a digital (DVI/HDMI) mode needs both TMDS links
/// (`amdgpu_dig_monitor_is_duallink` for dual-link capable connectors).
pub fn is_dual_link(clock_khz: u32, is_hdmi: bool) -> bool {
    if is_hdmi {
        clock_khz > 340_000
    } else {
        clock_khz > MAX_DVI_SINGLE_LINK_KHZ
    }
}
