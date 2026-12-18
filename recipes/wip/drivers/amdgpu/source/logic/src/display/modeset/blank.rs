//! Blanking a running CRTC: the output keeps its timing and link, and
//! shows black (the `amdgpu_atombios_crtc_blank` half of
//! `dce_v6_0_crtc_dpms`; the CRTC and the transmitter stay on, so
//! unblanking needs no modeset).
use super::seq::run;
use super::{DisplayHw, ModesetError};
use crate::display::atom_args::{blank_crtc, cmd};

/// Blank or unblank CRTC `crtc` (BlankCRTC).
pub fn set_blank<H: DisplayHw>(hw: &mut H, crtc: u8, blank: bool) -> Result<(), ModesetError> {
    let name = if blank { "blank" } else { "unblank" };
    run(hw, cmd::BLANK_CRTC, &blank_crtc(crtc, blank), name).map(|_| ())
}
