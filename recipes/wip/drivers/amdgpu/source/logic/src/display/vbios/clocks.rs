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
//! Display clocks from FirmwareInfo.
//!
//! Ported from Linux `amdgpu_atombios_get_clock_info` (amdgpu_atombios.c,
//! MIT, notice above): the PPLL fields, the default display engine clock
//! adjustment, the DP external clock and the max pixel clock. Offsets are
//! the common ones of ATOM_FIRMWARE_INFO_V1_4 / V2_1 / V2_2 (atombios.h);
//! Linux reads them through a union whatever the revision, and so do we.
use crate::atom::{data, VbiosImage};
use crate::bytes::{u16_at, u32_at};
use crate::display::limits::DEFAULT_MAX_PIXEL_CLOCK;
use crate::display::pll::PllLimits;
use crate::ParseError;

/// Fields up to usReferenceClock (v1.x) / usCoreReferenceClock (v2.x).
const MIN_LEN: usize = 84;
/// Up to usUniphyDPModeExtClkFreq (v2.1+).
const V21_LEN: usize = 88;

/// What the display code needs from FirmwareInfo. Clocks in 10 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayClocks {
    /// Pixel PLL limits (`adev->clock.ppll[0]`).
    pub ppll: PllLimits,
    /// usMaxPixelClock (0 becomes 40000).
    pub max_pixel_clock: u32,
    /// ulDefaultDispEngineClkFreq, raised to 600 / 625 MHz like Linux.
    pub default_dispclk: u32,
    /// usUniphyDPModeExtClkFreq (0: the DP PHY clock comes from a PPLL).
    pub dp_extclk: u16,
}

fn dispclk(raw: u32) -> u32 {
    if raw < 53_900 {
        60_000
    } else if raw <= 60_000 {
        62_500
    } else {
        raw
    }
}

/// Read the display clocks from the FirmwareInfo data table.
pub fn display_clocks(vb: &VbiosImage<'_>) -> Result<DisplayClocks, ParseError> {
    let t = vb
        .data_table(data::FIRMWARE_INFO)?
        .ok_or(ParseError::TooShort {
            need: MIN_LEN,
            have: 0,
        })?;
    let b = t.bytes;
    if b.len() < MIN_LEN {
        return Err(ParseError::TooShort {
            need: MIN_LEN,
            have: b.len(),
        });
    }
    let w = |o| u16_at(b, o, "FirmwareInfo").map(u32::from);
    let d = |o| u32_at(b, o, "FirmwareInfo");
    let out_min = d(56)?;
    let out_max = d(32)?;
    let lcd_min = w(48)?.saturating_mul(100);
    let lcd_max = w(50)?.saturating_mul(100);
    let ppll = PllLimits {
        reference_freq: w(82)?,
        pll_out_min: if out_min == 0 { 64_800 } else { out_min },
        pll_out_max: out_max,
        lcd_pll_out_min: if lcd_min == 0 { out_min } else { lcd_min },
        lcd_pll_out_max: if lcd_max == 0 { out_max } else { lcd_max },
        pll_in_min: w(74)?,
        pll_in_max: w(76)?,
        ..PllLimits::dce6_defaults()
    };
    let (default_dispclk, dp_extclk) = if b.len() >= V21_LEN {
        (dispclk(d(40)?), u16_at(b, 86, "FirmwareInfo")?)
    } else {
        (dispclk(0), 0)
    };
    let max = w(72)?;
    Ok(DisplayClocks {
        ppll,
        max_pixel_clock: if max == 0 {
            DEFAULT_MAX_PIXEL_CLOCK
        } else {
            max
        },
        default_dispclk,
        dp_extclk,
    })
}
