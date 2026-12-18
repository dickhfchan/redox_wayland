//! The DIG encoder and UNIPHY transmitter as a [`DpSource`]
//! (`amdgpu_atombios_dp_set_tp`, `_update_vs_emph`, and the training
//! start/complete commands of `amdgpu_atombios_dp_link_train_*`).
use super::{DisplayHw, ModesetError};
use crate::display::atom_args::{
    cmd, dig_encoder, dig_transmitter, encoder_action, tx_action, DigSetup,
};
use crate::display::dp::aux::{AuxChannel, AuxError, AuxMsg, AuxReply};
use crate::display::dp::train::{pattern, DpSource, TrainError};

/// Content revisions of the two DIG tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DigRevs {
    pub encoder: u8,
    pub transmitter: u8,
}

/// Run DIGxEncoderControl with `action`.
pub(super) fn encoder<H: DisplayHw>(
    hw: &mut H,
    revs: DigRevs,
    s: &DigSetup,
    action: u8,
    name: &'static str,
) -> Result<(), ModesetError> {
    let args = dig_encoder(revs.encoder, s, action).map_err(|e| ModesetError::Args(name, e))?;
    hw.step(name);
    hw.run_table(cmd::DIG_ENCODER_CONTROL, &args)
        .map(drop)
        .map_err(|_| ModesetError::Table(name))
}

/// Run UNIPHYTransmitterControl with `action`.
pub(super) fn transmitter<H: DisplayHw>(
    hw: &mut H,
    revs: DigRevs,
    s: &DigSetup,
    action: u8,
    lane_set: u8,
    name: &'static str,
) -> Result<(), ModesetError> {
    let args = dig_transmitter(revs.transmitter, s, action, 0, lane_set)
        .map_err(|e| ModesetError::Args(name, e))?;
    hw.step(name);
    hw.run_table(cmd::UNIPHY_TRANSMITTER_CONTROL, &args)
        .map(drop)
        .map_err(|_| ModesetError::Table(name))
}

/// The hardware with the DIG it trains through.
pub(super) struct Source<'h, H> {
    pub hw: &'h mut H,
    pub revs: DigRevs,
    pub setup: DigSetup,
}

fn src(r: Result<(), ModesetError>) -> Result<(), TrainError> {
    r.map_err(|_| TrainError::Source)
}

impl<H: DisplayHw> DpSource for Source<'_, H> {
    fn start(&mut self) -> Result<(), TrainError> {
        let a = encoder_action::DP_LINK_TRAINING_START;
        src(encoder(
            self.hw,
            self.revs,
            &self.setup,
            a,
            "training start",
        ))
    }

    fn set_pattern(&mut self, tp: u8) -> Result<(), TrainError> {
        let a = match tp {
            pattern::TPS1 => encoder_action::DP_LINK_TRAINING_PATTERN1,
            pattern::TPS2 => encoder_action::DP_LINK_TRAINING_PATTERN2,
            pattern::TPS3 => encoder_action::DP_LINK_TRAINING_PATTERN3,
            _ => return Err(TrainError::BadConfig),
        };
        src(encoder(
            self.hw,
            self.revs,
            &self.setup,
            a,
            "training pattern",
        ))
    }

    fn set_drive(&mut self, train_set: u8) -> Result<(), TrainError> {
        let a = tx_action::SETUP_VSEMPH;
        src(transmitter(
            self.hw,
            self.revs,
            &self.setup,
            a,
            train_set,
            "drive",
        ))
    }

    fn complete(&mut self) -> Result<(), TrainError> {
        let a = encoder_action::DP_LINK_TRAINING_COMPLETE;
        src(encoder(
            self.hw,
            self.revs,
            &self.setup,
            a,
            "training complete",
        ))
    }
}

impl<H: DisplayHw> AuxChannel for Source<'_, H> {
    fn transfer(
        &mut self,
        msg: &AuxMsg,
        data: &[u8],
        buf: &mut [u8],
    ) -> Result<AuxReply, AuxError> {
        self.hw.transfer(msg, data, buf)
    }

    fn delay_us(&mut self, us: u32) {
        self.hw.delay_us(us);
    }
}
