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
//! DisplayPort link training (8b/10b, DP 1.1/1.2).
//!
//! The sequence of `amdgpu_atombios_dp_link_train` and its helpers
//! (atombios_dp.c, MIT, notice above): power the sink up, program
//! down-spread, lane count and rate, start training on the source, then
//! clock recovery with pattern 1 (raising swing as the sink asks, giving
//! up at maximum swing or after five tries at one voltage), then channel
//! equalisation with pattern 2 or 3 (six tries), and always finish by
//! turning the patterns off on both sides. The source side (the DIG
//! encoder and UNIPHY transmitter tables) is behind [`DpSource`].
use super::aux::{AuxChannel, AuxError};
use super::dpcd::{
    addr, adjust_train, khz_to_bw_code, train, LinkConfig, LinkStatus, ReceiverCaps,
    LANE_COUNT_ENHANCED_FRAME_EN, LINK_STATUS_SIZE, SET_POWER_D0, SPREAD_AMP_0_5,
};
use super::xfer::{dpcd_read, dpcd_write, dpcd_writeb};

/// Training patterns (TRAINING_PATTERN_SET values).
pub mod pattern {
    /// Patterns off.
    pub const DISABLE: u8 = 0;
    /// TPS1: clock recovery.
    pub const TPS1: u8 = 1;
    /// TPS2: channel equalisation.
    pub const TPS2: u8 = 2;
    /// TPS3: channel equalisation at HBR2.
    pub const TPS3: u8 = 3;
}

/// Same-voltage clock-recovery tries before giving up.
pub const CR_TRIES: u8 = 5;
/// Channel-equalisation tries after the first.
pub const EQ_TRIES: u8 = 5;
/// Settling time after setting a pattern, microseconds.
const SETTLE_US: u32 = 400;
/// Sink wake-up time after SET_POWER, microseconds.
const POWER_UP_US: u32 = 1000;

/// The source side of the link (the DIG encoder and its transmitter).
pub trait DpSource {
    /// DIG encoder: DP_LINK_TRAINING_START.
    fn start(&mut self) -> Result<(), TrainError>;
    /// DIG encoder: DP_LINK_TRAINING_PATTERN1/2/3 for `tp`.
    fn set_pattern(&mut self, tp: u8) -> Result<(), TrainError>;
    /// Transmitter SETUP_VSEMPH with `train_set` (all lanes at once).
    fn set_drive(&mut self, train_set: u8) -> Result<(), TrainError>;
    /// DIG encoder: DP_LINK_TRAINING_COMPLETE.
    fn complete(&mut self) -> Result<(), TrainError>;
}

/// Why training failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrainError {
    /// An AUX transaction failed.
    Aux(AuxError),
    /// A source table failed.
    Source,
    /// The configuration is not one the sink takes.
    BadConfig,
    /// Clock recovery failed (last link status, drive).
    ClockRecovery(LinkStatus, u8),
    /// Channel equalisation failed (last link status, drive).
    ChannelEq(LinkStatus, u8),
}

impl From<AuxError> for TrainError {
    fn from(e: AuxError) -> Self {
        Self::Aux(e)
    }
}

/// A trained link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trained {
    /// Lanes and rate.
    pub config: LinkConfig,
    /// The final drive (TRAINING_LANEx_SET).
    pub drive: u8,
    /// Clock-recovery status reads.
    pub cr_reads: u32,
    /// Channel-equalisation status reads.
    pub eq_reads: u32,
}

/// An AUX channel and a source as one object, for [`link_train_with`].
pub trait DpLink: AuxChannel + DpSource {}
impl<T: AuxChannel + DpSource> DpLink for T {}

/// [`link_train`]'s two halves joined.
struct Pair<'p, A, S> {
    aux: &'p mut A,
    src: &'p mut S,
}

impl<A: AuxChannel, S> AuxChannel for Pair<'_, A, S> {
    fn transfer(
        &mut self,
        msg: &super::aux::AuxMsg,
        data: &[u8],
        buf: &mut [u8],
    ) -> Result<super::aux::AuxReply, AuxError> {
        self.aux.transfer(msg, data, buf)
    }
    fn delay_us(&mut self, us: u32) {
        self.aux.delay_us(us);
    }
}

impl<A, S: DpSource> DpSource for Pair<'_, A, S> {
    fn start(&mut self) -> Result<(), TrainError> {
        self.src.start()
    }
    fn set_pattern(&mut self, tp: u8) -> Result<(), TrainError> {
        self.src.set_pattern(tp)
    }
    fn set_drive(&mut self, train_set: u8) -> Result<(), TrainError> {
        self.src.set_drive(train_set)
    }
    fn complete(&mut self) -> Result<(), TrainError> {
        self.src.complete()
    }
}

struct Ctx<'c, L> {
    l: &'c mut L,
    caps: ReceiverCaps,
    cfg: LinkConfig,
    train_set: [u8; 4],
}

impl<L: DpLink> Ctx<'_, L> {
    fn status(&mut self) -> Result<LinkStatus, TrainError> {
        let mut raw = [0u8; LINK_STATUS_SIZE];
        dpcd_read(self.l, addr::LANE0_1_STATUS, &mut raw)?;
        Ok(LinkStatus::new(raw))
    }

    fn update_drive(&mut self) -> Result<(), TrainError> {
        self.l.set_drive(self.train_set[0])?;
        let n = usize::from(self.cfg.lanes);
        let lanes = self.train_set.get(..n).ok_or(TrainError::BadConfig)?;
        dpcd_write(self.l, addr::TRAINING_LANE0_SET, lanes)?;
        Ok(())
    }

    fn set_pattern(&mut self, tp: u8) -> Result<(), TrainError> {
        self.l.set_pattern(tp)?;
        dpcd_writeb(self.l, addr::TRAINING_PATTERN_SET, tp)?;
        Ok(())
    }

    fn init(&mut self, edp_dp2: bool) -> Result<(), TrainError> {
        if self.caps.rev() >= 0x11 {
            dpcd_writeb(self.l, addr::SET_POWER, SET_POWER_D0)?;
            self.l.delay_us(POWER_UP_US);
        }
        let spread = if self.caps.downspread() {
            SPREAD_AMP_0_5
        } else {
            0
        };
        dpcd_writeb(self.l, addr::DOWNSPREAD_CTRL, spread)?;
        if edp_dp2 {
            dpcd_writeb(self.l, addr::EDP_CONFIGURATION_SET, 1)?;
        }
        let mut lanes = self.cfg.lanes;
        if self.caps.enhanced_frame() {
            lanes |= LANE_COUNT_ENHANCED_FRAME_EN;
        }
        dpcd_writeb(self.l, addr::LANE_COUNT_SET, lanes)?;
        dpcd_writeb(self.l, addr::LINK_BW_SET, khz_to_bw_code(self.cfg.rate_khz))?;
        self.l.start()?;
        dpcd_writeb(self.l, addr::TRAINING_PATTERN_SET, pattern::DISABLE)?;
        Ok(())
    }

    fn clock_recovery(&mut self) -> Result<u32, TrainError> {
        self.set_pattern(pattern::TPS1)?;
        self.train_set = [0; 4];
        self.update_drive()?;
        self.l.delay_us(SETTLE_US);
        let mut tries = 0u8;
        let mut voltage = 0xFFu8;
        let mut reads = 0;
        loop {
            self.l.delay_us(self.caps.cr_delay_us());
            let st = self.status()?;
            reads += 1;
            if st.cr_ok(self.cfg.lanes) {
                return Ok(reads);
            }
            let n = usize::from(self.cfg.lanes);
            let all_max = self
                .train_set
                .iter()
                .take(n)
                .all(|t| t & train::MAX_SWING_REACHED != 0);
            if all_max {
                return Err(TrainError::ClockRecovery(st, self.train_set[0]));
            }
            if self.train_set[0] & train::VOLTAGE_SWING_MASK == voltage {
                tries += 1;
                if tries == CR_TRIES {
                    return Err(TrainError::ClockRecovery(st, self.train_set[0]));
                }
            } else {
                tries = 0;
            }
            voltage = self.train_set[0] & train::VOLTAGE_SWING_MASK;
            self.train_set = adjust_train(&st, self.cfg.lanes);
            self.update_drive()?;
        }
    }

    fn channel_eq(&mut self) -> Result<u32, TrainError> {
        let tp = if self.caps.tps3() {
            pattern::TPS3
        } else {
            pattern::TPS2
        };
        self.set_pattern(tp)?;
        let mut tries = 0u8;
        let mut reads = 0;
        loop {
            self.l.delay_us(self.caps.eq_delay_us());
            let st = self.status()?;
            reads += 1;
            if st.eq_ok(self.cfg.lanes) {
                return Ok(reads);
            }
            if tries > EQ_TRIES {
                return Err(TrainError::ChannelEq(st, self.train_set[0]));
            }
            self.train_set = adjust_train(&st, self.cfg.lanes);
            self.update_drive()?;
            tries += 1;
        }
    }

    fn finish(&mut self) -> Result<(), TrainError> {
        self.l.delay_us(SETTLE_US);
        let sink = dpcd_writeb(self.l, addr::TRAINING_PATTERN_SET, pattern::DISABLE);
        let src = self.l.complete();
        sink?;
        src
    }
}

/// Train the link at `cfg`. `edp_dp2` is the eDP "internal DP2" panel
/// mode (sets EDP_CONFIGURATION_SET). The patterns are turned off on
/// both sides whether or not training succeeds.
pub fn link_train<A: AuxChannel, S: DpSource>(
    aux: &mut A,
    src: &mut S,
    caps: &ReceiverCaps,
    cfg: LinkConfig,
    edp_dp2: bool,
) -> Result<Trained, TrainError> {
    link_train_with(&mut Pair { aux, src }, caps, cfg, edp_dp2)
}

/// [`link_train`] for an object that is both the AUX channel and the
/// source (both run through one ATOM interpreter).
pub fn link_train_with<L: DpLink>(
    l: &mut L,
    caps: &ReceiverCaps,
    cfg: LinkConfig,
    edp_dp2: bool,
) -> Result<Trained, TrainError> {
    if !matches!(cfg.lanes, 1 | 2 | 4) || cfg.lanes > caps.max_lanes() {
        return Err(TrainError::BadConfig);
    }
    let mut ctx = Ctx {
        l,
        caps: *caps,
        cfg,
        train_set: [0; 4],
    };
    let res = ctx.init(edp_dp2).and_then(|()| {
        let cr = ctx.clock_recovery()?;
        let eq = ctx.channel_eq()?;
        Ok((cr, eq))
    });
    let fin = ctx.finish();
    let (cr_reads, eq_reads) = res?;
    fin?;
    Ok(Trained {
        config: cfg,
        drive: ctx.train_set[0],
        cr_reads,
        eq_reads,
    })
}
