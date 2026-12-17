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
//! DPCD registers, receiver capabilities, link status and link config.
//!
//! `link_config` is `amdgpu_atombios_dp_get_dp_link_config` and
//! `adjust_train` is `amdgpu_atombios_dp_get_adjust_train` (atombios_dp.c,
//! MIT, notice above); the field decoders are written from the DPCD
//! layout in `drm_dp.h` and the DisplayPort spec.

/// DPCD addresses (`drm_dp.h`).
pub mod addr {
    /// DPCD_REV, first of the receiver capability block.
    pub const DPCD_REV: u32 = 0x000;
    /// MAX_LANE_COUNT (TPS3 and enhanced-frame bits).
    pub const MAX_LANE_COUNT: u32 = 0x002;
    /// eDP configuration capability.
    pub const EDP_CONFIGURATION_CAP: u32 = 0x00D;
    /// LINK_BW_SET.
    pub const LINK_BW_SET: u32 = 0x100;
    /// LANE_COUNT_SET.
    pub const LANE_COUNT_SET: u32 = 0x101;
    /// TRAINING_PATTERN_SET.
    pub const TRAINING_PATTERN_SET: u32 = 0x102;
    /// TRAINING_LANE0_SET (lanes 1..3 follow).
    pub const TRAINING_LANE0_SET: u32 = 0x103;
    /// DOWNSPREAD_CTRL.
    pub const DOWNSPREAD_CTRL: u32 = 0x107;
    /// EDP_CONFIGURATION_SET.
    pub const EDP_CONFIGURATION_SET: u32 = 0x10A;
    /// SINK_COUNT.
    pub const SINK_COUNT: u32 = 0x200;
    /// LANE0_1_STATUS, first of the link status block.
    pub const LANE0_1_STATUS: u32 = 0x202;
    /// SINK_OUI.
    pub const SINK_OUI: u32 = 0x400;
    /// SET_POWER.
    pub const SET_POWER: u32 = 0x600;
}

/// Size of the receiver capability block (`DP_RECEIVER_CAP_SIZE`).
pub const RECEIVER_CAP_SIZE: usize = 15;
/// Size of the link status block (`DP_LINK_STATUS_SIZE`).
pub const LINK_STATUS_SIZE: usize = 6;
/// SET_POWER: D0.
pub const SET_POWER_D0: u8 = 1;
/// SET_POWER: D3.
pub const SET_POWER_D3: u8 = 2;
/// LANE_COUNT_SET: enhanced framing.
pub const LANE_COUNT_ENHANCED_FRAME_EN: u8 = 0x80;
/// DOWNSPREAD_CTRL: 0.5% down-spread.
pub const SPREAD_AMP_0_5: u8 = 0x10;

/// TRAINING_LANEx_SET fields.
pub mod train {
    /// Voltage swing level.
    pub const VOLTAGE_SWING_MASK: u8 = 0x3;
    /// The source is at its highest swing.
    pub const MAX_SWING_REACHED: u8 = 0x4;
    /// Pre-emphasis level (bits 4:3).
    pub const PRE_EMPHASIS_MASK: u8 = 0x18;
    /// Pre-emphasis shift.
    pub const PRE_EMPHASIS_SHIFT: u8 = 3;
    /// The source is at its highest pre-emphasis.
    pub const MAX_PRE_EMPHASIS_REACHED: u8 = 0x20;
    /// Highest swing (level 3).
    pub const VOLTAGE_MAX: u8 = 3;
    /// Highest pre-emphasis (level 3).
    pub const PRE_EMPHASIS_MAX: u8 = 3 << 3;
}

/// Link rates the DCE6 encoders drive (kHz of link symbol clock).
pub const LINK_RATES_KHZ: [u32; 3] = [162_000, 270_000, 540_000];

/// The receiver capability block (DPCD 0x000..0x00E).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiverCaps {
    /// The raw bytes (Linux keeps them as `dig_connector->dpcd`).
    pub raw: [u8; RECEIVER_CAP_SIZE],
}

impl ReceiverCaps {
    /// Wrap the 15 bytes read from DPCD 0.
    pub fn new(raw: [u8; RECEIVER_CAP_SIZE]) -> Self {
        Self { raw }
    }

    /// DPCD_REV (0x10 = 1.0, 0x11, 0x12, 0x14).
    pub fn rev(&self) -> u8 {
        self.raw[0]
    }

    /// No sink answered with a real block (Linux treats rev 0 as no DPCD).
    pub fn present(&self) -> bool {
        self.rev() != 0
    }

    /// MAX_LINK_RATE as a bandwidth code (0x06, 0x0A, 0x14).
    pub fn max_bw_code(&self) -> u8 {
        self.raw[1]
    }

    /// Highest link rate in kHz (`drm_dp_max_link_rate`).
    pub fn max_link_rate_khz(&self) -> u32 {
        bw_code_to_khz(self.max_bw_code())
    }

    /// MAX_LANE_COUNT (1, 2 or 4).
    pub fn max_lanes(&self) -> u8 {
        self.raw[2] & 0x1F
    }

    /// Enhanced framing supported.
    pub fn enhanced_frame(&self) -> bool {
        self.raw[2] & 0x80 != 0
    }

    /// Training pattern 3 supported (DP 1.2).
    pub fn tps3(&self) -> bool {
        self.raw[2] & 0x40 != 0
    }

    /// 0.5% down-spread supported.
    pub fn downspread(&self) -> bool {
        self.raw[3] & 0x01 != 0
    }

    /// The sink has an IEEE OUI (DOWN_STREAM_PORT_COUNT bit 7).
    pub fn oui_support(&self) -> bool {
        self.raw[7] & 0x80 != 0
    }

    /// TRAINING_AUX_RD_INTERVAL (0..=4 on 8b/10b links).
    pub fn aux_rd_interval(&self) -> u8 {
        self.raw[14] & 0x7F
    }

    /// Wait between clock-recovery status reads
    /// (`drm_dp_link_train_clock_recovery_delay`).
    pub fn cr_delay_us(&self) -> u32 {
        if self.rev() >= 0x14 {
            100
        } else {
            interval_us(self.aux_rd_interval(), 100)
        }
    }

    /// Wait between channel-equalisation status reads
    /// (`drm_dp_link_train_channel_eq_delay`).
    pub fn eq_delay_us(&self) -> u32 {
        interval_us(self.aux_rd_interval(), 400)
    }
}

fn interval_us(rd: u8, zero: u32) -> u32 {
    match rd {
        0 => zero,
        n => u32::from(n) * 4000,
    }
}

/// Bandwidth code to link rate in kHz (`drm_dp_bw_code_to_link_rate`).
pub fn bw_code_to_khz(code: u8) -> u32 {
    u32::from(code) * 27_000
}

/// Link rate in kHz to bandwidth code (`drm_dp_link_rate_to_bw_code`).
pub fn khz_to_bw_code(khz: u32) -> u8 {
    u8::try_from(khz / 27_000).unwrap_or(u8::MAX)
}

/// A link configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkConfig {
    /// Lanes (1, 2, 4).
    pub lanes: u8,
    /// Link rate, kHz.
    pub rate_khz: u32,
}

/// The slowest rate, then fewest lanes, that carries `pixel_clock_khz`
/// at `bpc` bits per colour (0 = unknown, 8) within the sink's limits.
pub fn link_config(caps: &ReceiverCaps, pixel_clock_khz: u32, bpc: u8) -> Option<LinkConfig> {
    let bpp = match bpc {
        0 => 24,
        n => u64::from(n) * 3,
    };
    let max_rate = caps.max_link_rate_khz();
    let max_lanes = caps.max_lanes();
    for &rate in LINK_RATES_KHZ.iter().take_while(|&&r| r <= max_rate) {
        let mut lanes = 1u8;
        while lanes <= max_lanes && lanes != 0 {
            if u64::from(lanes) * u64::from(rate) * 8 / bpp >= u64::from(pixel_clock_khz) {
                return Some(LinkConfig {
                    lanes,
                    rate_khz: rate,
                });
            }
            lanes = lanes.wrapping_shl(1);
        }
    }
    None
}

/// The link status block (DPCD 0x202..0x207).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkStatus {
    /// The raw bytes.
    pub raw: [u8; LINK_STATUS_SIZE],
}

const LANE_CR_DONE: u8 = 0x1;
const LANE_CHANNEL_EQ_DONE: u8 = 0x2;
const LANE_SYMBOL_LOCKED: u8 = 0x4;
const INTERLANE_ALIGN_DONE: u8 = 0x1;

impl LinkStatus {
    /// Wrap the 6 bytes read from DPCD 0x202.
    pub fn new(raw: [u8; LINK_STATUS_SIZE]) -> Self {
        Self { raw }
    }

    fn lane(&self, lane: u8) -> u8 {
        let b = self.raw.get(usize::from(lane / 2)).copied().unwrap_or(0);
        b >> ((lane & 1) * 4) & 0xF
    }

    fn lanes(&self, lanes: u8) -> impl Iterator<Item = u8> + '_ {
        (0..lanes.min(4)).map(|l| self.lane(l))
    }

    /// Every lane has clock recovery (`drm_dp_clock_recovery_ok`).
    pub fn cr_ok(&self, lanes: u8) -> bool {
        self.lanes(lanes).all(|s| s & LANE_CR_DONE != 0)
    }

    /// Lanes aligned, equalised and locked (`drm_dp_channel_eq_ok`).
    pub fn eq_ok(&self, lanes: u8) -> bool {
        let all = LANE_CR_DONE | LANE_CHANNEL_EQ_DONE | LANE_SYMBOL_LOCKED;
        self.raw[2] & INTERLANE_ALIGN_DONE != 0 && self.lanes(lanes).all(|s| s & all == all)
    }

    fn adjust(&self, lane: u8) -> u8 {
        let b = self
            .raw
            .get(4 + usize::from(lane / 2))
            .copied()
            .unwrap_or(0);
        b >> ((lane & 1) * 4) & 0xF
    }

    /// The swing the sink asks for on `lane`, in TRAINING_LANEx_SET bits.
    pub fn adjust_voltage(&self, lane: u8) -> u8 {
        self.adjust(lane) & 0x3
    }

    /// The pre-emphasis the sink asks for on `lane`, in TRAINING_LANEx_SET
    /// bits.
    pub fn adjust_pre_emphasis(&self, lane: u8) -> u8 {
        (self.adjust(lane) & 0xC) << 1
    }
}

/// The drive settings for all four lanes from the sink's requests: the
/// highest swing and pre-emphasis any active lane asks for, with the
/// "max reached" flags at level 3.
pub fn adjust_train(status: &LinkStatus, lanes: u8) -> [u8; 4] {
    let mut v = 0;
    let mut p = 0;
    for lane in 0..lanes.min(4) {
        v = v.max(status.adjust_voltage(lane));
        p = p.max(status.adjust_pre_emphasis(lane));
    }
    if v >= train::VOLTAGE_MAX {
        v |= train::MAX_SWING_REACHED;
    }
    if p >= train::PRE_EMPHASIS_MAX {
        p |= train::MAX_PRE_EMPHASIS_REACHED;
    }
    [v | p; 4]
}
