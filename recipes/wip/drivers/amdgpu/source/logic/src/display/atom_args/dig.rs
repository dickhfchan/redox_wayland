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
//!
//! Ported from `amdgpu_atombios_encoder_setup_dig_encoder` (revision 1.4)
//! and `amdgpu_atombios_encoder_setup_dig_transmitter` (revisions 1.4 and
//! 1.5) in atombios_encoders.c (MIT, notice above). DCE6 routing: DIGn
//! drives UNIPHY(n/2) link A (even n) or B (odd n).
use alloc::vec::Vec;

use super::{encoder_action, encoder_mode, le16, tx_action, ArgsError};

/// ENCODER_OBJECT_ID_INTERNAL_UNIPHY .. UNIPHY3 (ObjectID.h).
const UNIPHY: u8 = 0x1E;
const UNIPHY1: u8 = 0x20;
const UNIPHY2: u8 = 0x21;
const UNIPHY3: u8 = 0x25;
/// ENCODER_REFCLK_SRC_DCPLL / _EXTCLK.
const REFCLK_DCPLL: u8 = 2;
const REFCLK_EXTCLK: u8 = 3;

/// Everything the two builders read from the encoder, connector and CRTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DigSetup {
    /// Encoder object ID, low byte (UNIPHY 0x1E, UNIPHY1 0x20, ...).
    pub encoder_id: u8,
    /// DIG block 0..5 (`dig->dig_encoder`).
    pub dig_encoder: u8,
    /// Link B of the UNIPHY (`dig->linkb`).
    pub link_b: bool,
    /// TMDS coherent mode (`dig->coherent_mode`).
    pub coherent: bool,
    /// The encoder drives a DFP device (ATOM_DEVICE_DFP_SUPPORT).
    pub dfp: bool,
    /// ATOM_ENCODER_MODE_*.
    pub mode: u8,
    /// Pixel clock (kHz).
    pub pixel_clock_khz: u32,
    /// Dual-link TMDS ([`crate::display::limits::is_dual_link`]).
    pub dual_link: bool,
    /// DP lane count.
    pub dp_lanes: u8,
    /// DP link clock (kHz: 162000, 270000, 540000).
    pub dp_clock_khz: u32,
    /// FirmwareInfo has a DP external clock (`adev->clock.dp_extclk != 0`).
    pub dp_extclk: bool,
    /// HPD pin, 0-based.
    pub hpd: Option<u8>,
    /// Bits per colour.
    pub bpc: u8,
    /// CONNECTOR_OBJECT_ID_* of the connector.
    pub connector_object_id: u8,
    /// The CRTC's PPLL (ATOM_PPLL1 = 0, ...).
    pub pll_id: u8,
}

/// `amdgpu_atombios_encoder_get_bpc` (PANEL_*BIT_PER_COLOR).
pub fn panel_bpc(bpc: u8) -> u8 {
    match bpc {
        0 => 0,
        6 => 1,
        10 => 3,
        12 => 4,
        16 => 5,
        _ => 2,
    }
}

fn lanes(s: &DigSetup, dp: bool) -> u8 {
    if dp {
        s.dp_lanes
    } else if s.dual_link {
        8
    } else {
        4
    }
}

fn dp_rate(khz: u32) -> u8 {
    match khz {
        540_000 => 2,
        324_000 => 3,
        270_000 => 1,
        _ => 0,
    }
}

/// DIGxEncoderControl arguments (DIG_ENCODER_CONTROL_PARAMETERS_V4).
/// `SETUP_PANEL_MODE` puts panel mode 0 (external DP) in the mode byte.
pub fn dig_encoder(crev: u8, s: &DigSetup, action: u8) -> Result<Vec<u8>, ArgsError> {
    if crev != 4 {
        return Err(ArgsError::UnsupportedRevision(crev));
    }
    let mode = if action == encoder_action::SETUP_PANEL_MODE {
        0
    } else {
        s.mode
    };
    let dp = encoder_mode::is_dp(mode);
    let rate = if dp { dp_rate(s.dp_clock_khz) } else { 0 };
    let config = rate | (s.dig_encoder & 7) << 4;
    let hpd = s.hpd.map_or(0, |h| h.saturating_add(1));
    let mut v = Vec::with_capacity(8);
    v.extend_from_slice(&le16(s.pixel_clock_khz / 10)?);
    v.extend_from_slice(&[config, action, mode, lanes(s, dp), panel_bpc(s.bpc), hpd]);
    Ok(v)
}

/// usPixelClock of the v1.4 transmitter table (or its union partners).
fn tx_clock_field(
    s: &DigSetup,
    action: u8,
    dp: bool,
    lane_num: u8,
    lane_set: u8,
) -> Result<[u8; 2], ArgsError> {
    match action {
        tx_action::INIT => Ok([s.connector_object_id, 0]),
        tx_action::SETUP_VSEMPH => Ok([lane_num, lane_set]),
        _ if dp => le16(s.dp_clock_khz / 10),
        _ if s.dual_link => le16(s.pixel_clock_khz / 2 / 10),
        _ => le16(s.pixel_clock_khz / 10),
    }
}

fn config_v4(s: &DigSetup, dp: bool) -> u8 {
    let tmds = !dp && s.dfp;
    let dual = u8::from(tmds && s.dual_link);
    let coherent = u8::from(dp || (tmds && s.coherent));
    let refclk = match (dp, s.dp_extclk) {
        (true, true) => REFCLK_EXTCLK,
        (true, false) => REFCLK_DCPLL,
        _ => s.pll_id & 3,
    };
    let sel = match s.encoder_id {
        UNIPHY1 => 1,
        UNIPHY2 => 2,
        _ => 0,
    };
    dual | coherent << 1
        | u8::from(s.link_b) << 2
        | (s.dig_encoder & 1) << 3
        | refclk << 4
        | sel << 6
}

fn phy_id(s: &DigSetup) -> u8 {
    let b = u8::from(s.link_b);
    match s.encoder_id {
        UNIPHY => b,
        UNIPHY1 => 2 + b,
        UNIPHY2 => 4 + b,
        UNIPHY3 => 6,
        _ => 0,
    }
}

fn transmitter_v5(s: &DigSetup, action: u8, dp: bool, lane_set: u8) -> Result<Vec<u8>, ArgsError> {
    let sym = if dp {
        s.dp_clock_khz
    } else {
        s.pixel_clock_khz
    } / 10;
    let clk = if dp && s.dp_extclk {
        REFCLK_EXTCLK
    } else {
        s.pll_id & 3
    };
    let coherent = u8::from(dp || (s.dfp && s.coherent));
    let hpd = s.hpd.map_or(0, |h| h.saturating_add(1)) & 7;
    let config = coherent << 1 | clk << 2 | hpd << 4;
    let mut v = Vec::with_capacity(12);
    v.extend_from_slice(&le16(sym)?);
    v.extend_from_slice(&[
        phy_id(s),
        action,
        lanes(s, dp),
        s.connector_object_id,
        s.mode,
        config,
    ]);
    v.extend_from_slice(&[
        1u8.checked_shl(u32::from(s.dig_encoder)).unwrap_or(0),
        lane_set,
        0,
        0,
    ]);
    Ok(v)
}

/// UNIPHYTransmitterControl arguments (DIG_TRANSMITTER_CONTROL_PARAMETERS
/// _V4 / _V1_5). `lane_num` / `lane_set` are for SETUP_VSEMPH (v1.4) and
/// ucDPLaneSet (v1.5).
pub fn dig_transmitter(
    crev: u8,
    s: &DigSetup,
    action: u8,
    lane_num: u8,
    lane_set: u8,
) -> Result<Vec<u8>, ArgsError> {
    let dp = encoder_mode::is_dp(s.mode);
    match crev {
        4 => {
            let mut v = Vec::with_capacity(8);
            v.extend_from_slice(&tx_clock_field(s, action, dp, lane_num, lane_set)?);
            v.extend_from_slice(&[config_v4(s, dp), action, lanes(s, dp), 0, 0, 0]);
            Ok(v)
        }
        5 => transmitter_v5(s, action, dp, lane_set),
        other => Err(ArgsError::UnsupportedRevision(other)),
    }
}
