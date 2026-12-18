/*
 * Copyright 2007-11 Advanced Micro Devices, Inc.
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
//! DIG encoder and UNIPHY transmitter control arguments.
//! Arguments for the output-path tables around a modeset:
//! AdjustDisplayPll (`amdgpu_atombios_crtc_adjust_pll`, revisions 1.1 to
//! 1.3), SelectCRTC_Source (`amdgpu_atombios_encoder_set_crtc_source`,
//! 1.2 and 1.3, DIG encoders only), SetCRTC_OverScan and EnableScaler
//! without scaling (`amdgpu_atombios_crtc_overscan_setup` /
//! `_scaler_setup` with RMX_OFF), and the display engine clock through
//! SetPixelClock (`amdgpu_atombios_crtc_set_disp_eng_pll`, 1.5 / 1.6).
//! From atombios_crtc.c and atombios_encoders.c (MIT, notice above).
//! Spread spectrum stays off.
use super::{encoder_mode, le16, ArgsError};

/// DISPPLL_CONFIG_COHERENT_MODE.
const DISPPLL_COHERENT: u8 = 0x20;
/// DISPPLL_CONFIG_DUAL_LINK.
const DISPPLL_DUAL_LINK: u8 = 0x40;
/// ATOM_CRTC_INVALID.
const CRTC_INVALID: u8 = 0xFF;
/// ATOM_DCPLL / ATOM_PPLL0 (the same PLL on DCE6).
pub const PPLL0: u8 = 2;

/// What `amdgpu_atombios_crtc_adjust_pll` passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdjustPll {
    /// Mode clock (kHz).
    pub clock_khz: u32,
    /// DP link clock (kHz), used instead of the mode clock for DP on 1.3.
    pub dp_clock_khz: u32,
    /// Encoder object ID, low byte.
    pub encoder_id: u8,
    /// ATOM_ENCODER_MODE_*.
    pub encoder_mode: u8,
    /// The encoder drives a DFP (TMDS) device.
    pub dfp: bool,
    /// TMDS coherent mode.
    pub coherent: bool,
    /// Dual-link TMDS.
    pub dual_link: bool,
}

/// What AdjustDisplayPll answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdjustedPll {
    /// The clock to compute PLL dividers for (kHz).
    pub clock_khz: u32,
    /// A reference divider the PLL must use.
    pub ref_div: Option<u32>,
    /// A post divider the PLL must use.
    pub post_div: Option<u32>,
}

/// ADJUST_DISPLAY_PLL_PARAMETERS (1.1, 1.2) or _INPUT_PARAMETERS_V3.
pub fn adjust_pll(crev: u8, a: &AdjustPll) -> Result<[u8; 8], ArgsError> {
    match crev {
        1 | 2 => {
            let [c0, c1] = le16(a.clock_khz / 10)?;
            Ok([c0, c1, a.encoder_id, a.encoder_mode, 0, 0, 0, 0])
        }
        3 => {
            let dp = encoder_mode::is_dp(a.encoder_mode);
            let (clock, config) = if dp {
                (a.dp_clock_khz, DISPPLL_COHERENT)
            } else if a.dfp {
                let c = if a.coherent { DISPPLL_COHERENT } else { 0 };
                let d = if a.dual_link { DISPPLL_DUAL_LINK } else { 0 };
                (a.clock_khz, c | d)
            } else {
                (a.clock_khz, 0)
            };
            let [c0, c1] = le16(clock / 10)?;
            Ok([c0, c1, a.encoder_id, a.encoder_mode, config, 0, 0, 0])
        }
        other => Err(ArgsError::UnsupportedRevision(other)),
    }
}

/// Decode the parameter space after AdjustDisplayPll ran.
pub fn adjust_pll_result(crev: u8, ps: &[u8]) -> Result<AdjustedPll, ArgsError> {
    let b = |i: usize| ps.get(i).copied().ok_or(ArgsError::OutOfRange);
    match crev {
        1 | 2 => Ok(AdjustedPll {
            clock_khz: u32::from(u16::from_le_bytes([b(0)?, b(1)?])) * 10,
            ref_div: None,
            post_div: None,
        }),
        3 => {
            let freq = u32::from_le_bytes([b(0)?, b(1)?, b(2)?, b(3)?]);
            let nz = |v: u8| (v != 0).then_some(u32::from(v));
            Ok(AdjustedPll {
                clock_khz: freq.checked_mul(10).ok_or(ArgsError::OutOfRange)?,
                ref_div: nz(b(4)?),
                post_div: nz(b(5)?),
            })
        }
        other => Err(ArgsError::UnsupportedRevision(other)),
    }
}

/// ASIC_INT_DIGn_ENCODER_ID for DIG block `dig` (0..=6).
pub fn dig_encoder_asic_id(dig: u8) -> Option<u8> {
    match dig {
        0 => Some(0x03),
        1 => Some(0x09),
        2..=6 => Some(0x0A + dig - 2),
        _ => None,
    }
}

/// SELECT_CRTC_SOURCE_PARAMETERS_V2 / _V3 for a DIG encoder. `bpc` is
/// the panel-bpc code of v3's ucDstBpc (as for the DIG encoder).
pub fn select_crtc_source(
    crev: u8,
    crtc: u8,
    dig: u8,
    mode: u8,
    bpc_code: u8,
) -> Result<[u8; 4], ArgsError> {
    let id = dig_encoder_asic_id(dig).ok_or(ArgsError::OutOfRange)?;
    match crev {
        2 => Ok([crtc, id, mode, 0]),
        3 => Ok([crtc, id, mode, bpc_code]),
        other => Err(ArgsError::UnsupportedRevision(other)),
    }
}

/// SET_CRTC_OVERSCAN_PARAMETERS with no borders.
pub fn overscan_off(crtc: u8) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[8] = crtc;
    b
}

/// ENABLE_SCALER_PARAMETERS: ATOM_SCALER_DISABLE.
pub fn scaler_off(crtc: u8) -> [u8; 4] {
    [crtc, 0, 0, 0]
}

/// SetPixelClock for the display engine clock (`dispclk_10khz`).
pub fn disp_eng_pll(crev: u8, dispclk_10khz: u32) -> Result<[u8; 16], ArgsError> {
    let mut b = [0u8; 16];
    match crev {
        5 => {
            b[0] = CRTC_INVALID;
            b[2..4].copy_from_slice(&le16(dispclk_10khz)?);
            b[8] = PPLL0;
        }
        6 => {
            if dispclk_10khz >= 1 << 24 {
                return Err(ArgsError::OutOfRange);
            }
            b[0..4].copy_from_slice(&dispclk_10khz.to_le_bytes());
            b[8] = PPLL0;
        }
        other => return Err(ArgsError::UnsupportedRevision(other)),
    }
    Ok(b)
}
