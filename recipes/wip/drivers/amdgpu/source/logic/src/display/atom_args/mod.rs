/*
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 * Copyright 2006-2007 Advanced Micro Devices, Inc.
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
//! Arguments for the ATOM command tables used to modeset on DCE6.
//!
//! Each builder returns the bytes of the atombios.h parameter structure,
//! filled as Linux's atombios_crtc.c / atombios_encoders.c do (MIT, notice
//! above); [`pack`] turns them into the dword parameter space for
//! [`crate::atom::Interpreter::execute_table`]. Table revisions are the
//! caller's: read them from the command table header (`frev`/`crev`).
//! Spread spectrum is not supported (Linux enables it only when the
//! VBIOS's ASIC_InternalSS_Info asks for it).
use alloc::vec::Vec;

mod crtc;
mod dig;
mod output;
mod pixel_clock;

pub use crtc::{blank_crtc, crtc_lock, dtd_timing, enable_crtc, powergate, set_crtc_timing};
pub use dig::{dig_encoder, dig_transmitter, panel_bpc, DigSetup};
pub use output::{
    adjust_pll, adjust_pll_result, dig_encoder_asic_id, disp_eng_pll, overscan_off, scaler_off,
    select_crtc_source, AdjustPll, AdjustedPll, PPLL0,
};
pub use pixel_clock::{pixel_clock, PixelClockArgs};

/// Master command table indices (ATOM_MASTER_LIST_OF_COMMAND_TABLES).
pub mod cmd {
    /// DIGxEncoderControl.
    pub const DIG_ENCODER_CONTROL: usize = 4;
    /// SetPixelClock.
    pub const SET_PIXEL_CLOCK: usize = 12;
    /// EnableDispPowerGating.
    pub const ENABLE_DISP_POWER_GATING: usize = 13;
    /// AdjustDisplayPll.
    pub const ADJUST_DISPLAY_PLL: usize = 17;
    /// EnableScaler.
    pub const ENABLE_SCALER: usize = 33;
    /// BlankCRTC.
    pub const BLANK_CRTC: usize = 34;
    /// EnableCRTC.
    pub const ENABLE_CRTC: usize = 35;
    /// SetCRTC_Timing.
    pub const SET_CRTC_TIMING: usize = 39;
    /// SetCRTC_OverScan.
    pub const SET_CRTC_OVERSCAN: usize = 40;
    /// SelectCRTC_Source.
    pub const SELECT_CRTC_SOURCE: usize = 42;
    /// UpdateCRTC_DoubleBufferRegisters (CRTC lock).
    pub const UPDATE_CRTC_DOUBLE_BUFFER_REGISTERS: usize = 44;
    /// SetCRTC_UsingDTDTiming.
    pub const SET_CRTC_USING_DTD_TIMING: usize = 49;
    /// UNIPHYTransmitterControl (DIG1TransmitterControl).
    pub const UNIPHY_TRANSMITTER_CONTROL: usize = 76;
    /// ProcessAuxChannelTransaction.
    pub const PROCESS_AUX_CHANNEL_TRANSACTION: usize = 78;
    /// DPEncoderService.
    pub const DP_ENCODER_SERVICE: usize = 79;
}

/// ATOM_ENCODER_MODE_*.
pub mod encoder_mode {
    /// DisplayPort.
    pub const DP: u8 = 0;
    /// LVDS.
    pub const LVDS: u8 = 1;
    /// DVI.
    pub const DVI: u8 = 2;
    /// HDMI.
    pub const HDMI: u8 = 3;
    /// DP MST / DP audio.
    pub const DP_MST: u8 = 5;
    /// Analog.
    pub const CRT: u8 = 15;

    /// ENCODER_MODE_IS_DP.
    pub const fn is_dp(mode: u8) -> bool {
        mode == DP || mode == DP_MST
    }
}

/// ATOM_ENCODER_CMD_* (DIG encoder actions).
pub mod encoder_action {
    /// ATOM_DISABLE.
    pub const DISABLE: u8 = 0;
    /// ATOM_ENABLE.
    pub const ENABLE: u8 = 1;
    /// DP link training start.
    pub const DP_LINK_TRAINING_START: u8 = 0x08;
    /// DP training pattern 1.
    pub const DP_LINK_TRAINING_PATTERN1: u8 = 0x09;
    /// DP training pattern 2.
    pub const DP_LINK_TRAINING_PATTERN2: u8 = 0x0A;
    /// DP training complete.
    pub const DP_LINK_TRAINING_COMPLETE: u8 = 0x0B;
    /// DP video off.
    pub const DP_VIDEO_OFF: u8 = 0x0C;
    /// DP video on.
    pub const DP_VIDEO_ON: u8 = 0x0D;
    /// ATOM_ENCODER_CMD_DP_LINK_TRAINING_PATTERN3.
    pub const DP_LINK_TRAINING_PATTERN3: u8 = 0x13;
    /// Encoder setup.
    pub const SETUP: u8 = 0x0F;
    /// DP panel mode setup.
    pub const SETUP_PANEL_MODE: u8 = 0x10;
}

/// ATOM_TRANSMITTER_ACTION_*.
pub mod tx_action {
    /// Disable.
    pub const DISABLE: u8 = 0;
    /// Enable.
    pub const ENABLE: u8 = 1;
    /// Init (once, at driver load).
    pub const INIT: u8 = 7;
    /// Disable output.
    pub const DISABLE_OUTPUT: u8 = 8;
    /// Enable output.
    pub const ENABLE_OUTPUT: u8 = 9;
    /// Setup.
    pub const SETUP: u8 = 10;
    /// DP voltage swing / pre-emphasis.
    pub const SETUP_VSEMPH: u8 = 11;
    /// PHY power on.
    pub const POWER_ON: u8 = 12;
    /// PHY power off.
    pub const POWER_OFF: u8 = 13;
}

/// Dwords of parameter space handed to a table (covers every union).
pub const PS_DWORDS: usize = 16;

/// Why arguments could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgsError {
    /// The table revision is not one DCE6 VBIOSes use.
    UnsupportedRevision(u8),
    /// A value does not fit its field.
    OutOfRange,
}

/// Little-endian bytes as [`PS_DWORDS`] dwords (zero padded; longer
/// input keeps all its bytes).
pub fn pack(bytes: &[u8]) -> Vec<u32> {
    let mut out: Vec<u32> = bytes
        .chunks(4)
        .map(|c| c.iter().rev().fold(0u32, |a, &b| a << 8 | u32::from(b)))
        .collect();
    if out.len() < PS_DWORDS {
        out.resize(PS_DWORDS, 0);
    }
    out
}

/// A u16 field, or `OutOfRange`.
pub(crate) fn le16(v: u32) -> Result<[u8; 2], ArgsError> {
    u16::try_from(v)
        .map(u16::to_le_bytes)
        .map_err(|_| ArgsError::OutOfRange)
}
