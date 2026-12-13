/*
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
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
//! SetPixelClock arguments (PIXEL_CLOCK_PARAMETERS_V5 / _V6).
//!
//! Ported from `amdgpu_atombios_crtc_program_pll` (atombios_crtc.c, MIT,
//! notice above), revisions 1.5 and 1.6 (DCE5 / DCE6), without spread
//! spectrum (so the REF_DIV_SRC misc bit is never set). A clock of 0
//! with zero dividers turns the PLL off (`dce_v6_0_crtc_disable`).
use alloc::vec::Vec;

use super::{encoder_mode, le16, ArgsError};
use crate::display::pll::PllDividers;

/// What `amdgpu_atombios_crtc_program_pll` is called with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelClockArgs {
    /// ATOM_CRTC1.. (0-based).
    pub crtc: u8,
    /// ATOM_PPLL1 (0), ATOM_PPLL2 (1), ATOM_PPLL0 / DCPLL (2).
    pub pll_id: u8,
    /// Encoder object ID (low byte, e.g. 0x1E for UNIPHY).
    pub encoder_id: u8,
    /// ATOM_ENCODER_MODE_*.
    pub encoder_mode: u8,
    /// The mode clock (kHz); the adjusted clock for deep-colour HDMI.
    pub clock_khz: u32,
    /// From [`crate::display::pll::compute`].
    pub dividers: PllDividers,
    /// Bits per colour (8 normally).
    pub bpc: u8,
}

fn misc_v5(a: &PixelClockArgs) -> u8 {
    if a.encoder_mode != encoder_mode::HDMI {
        return 0;
    }
    // "yes this is correct, the atom define is wrong"
    match a.bpc {
        10 => 0x08,
        12 => 0x04,
        _ => 0x00,
    }
}

fn misc_v6(a: &PixelClockArgs) -> u8 {
    if a.encoder_mode != encoder_mode::HDMI {
        return 0;
    }
    match a.bpc {
        10 => 0x04,
        12 => 0x08,
        16 => 0x0C,
        _ => 0x00,
    }
}

fn byte(v: u32) -> Result<u8, ArgsError> {
    u8::try_from(v).map_err(|_| ArgsError::OutOfRange)
}

/// The shared tail of v5/v6: fb div, post, ref, ppll, transmitter, mode,
/// misc, fractional feedback (millionths).
fn tail(a: &PixelClockArgs, misc: u8) -> Result<Vec<u8>, ArgsError> {
    let d = &a.dividers;
    let mut t = Vec::with_capacity(12);
    t.extend_from_slice(&le16(d.fb_div)?);
    t.extend_from_slice(&[
        byte(d.post_div)?,
        byte(d.ref_div)?,
        a.pll_id,
        a.encoder_id,
        a.encoder_mode,
        misc,
    ]);
    let frac = d
        .frac_fb_div
        .checked_mul(100_000)
        .ok_or(ArgsError::OutOfRange)?;
    t.extend_from_slice(&frac.to_le_bytes());
    Ok(t)
}

/// SetPixelClock arguments for content revision `crev` (frev 1).
pub fn pixel_clock(crev: u8, a: &PixelClockArgs) -> Result<Vec<u8>, ArgsError> {
    let pclk = a.clock_khz / 10;
    match crev {
        5 => {
            let mut v = Vec::with_capacity(16);
            v.extend_from_slice(&[a.crtc, 0]);
            v.extend_from_slice(&le16(pclk)?);
            v.extend(tail(a, misc_v5(a))?);
            Ok(v)
        }
        6 => {
            if pclk >= 1 << 24 {
                return Err(ArgsError::OutOfRange);
            }
            let mut v = Vec::with_capacity(16);
            v.extend_from_slice(&(u32::from(a.crtc) << 24 | pclk).to_le_bytes());
            v.extend(tail(a, misc_v6(a))?);
            Ok(v)
        }
        other => Err(ArgsError::UnsupportedRevision(other)),
    }
}
