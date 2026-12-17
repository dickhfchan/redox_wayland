//! The `dce_v6_0_hw_init` pieces the display needs after POST and before
//! anything else, AUX included: VGA renderer off, each UNIPHY transmitter
//! INIT (`amdgpu_atombios_encoder_init_dig`), display engine clock.
use super::seq::{args, pick_dig, rev, run};
use super::source::{transmitter, DigRevs};
use super::{DisplayHw, ModesetError};
use crate::display::atom_args::{cmd, disp_eng_pll, encoder_mode, tx_action, DigSetup};
use crate::display::crtc::vga_render_disable_write;
use crate::display::regs;

/// One DisplayPort output whose transmitter gets INIT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitOutput {
    /// The encoder's full object ID (UNIPHY, its enum picks link A/B).
    pub encoder_object_id: u16,
    /// CONNECTOR_OBJECT_ID_*.
    pub connector_object_id: u8,
    /// HPD pin, 0-based.
    pub hpd: Option<u8>,
    /// FirmwareInfo has a DP external clock.
    pub dp_extclk: bool,
}

/// Turn the VGA renderer off.
pub fn vga_render_off<H: DisplayHw>(hw: &mut H) {
    hw.step("VGA render off");
    let w = vga_render_disable_write(hw.rreg(regs::VGA_RENDER_CONTROL));
    hw.wreg(w.reg, w.value);
}

/// UNIPHYTransmitterControl INIT with no link chosen yet: clocks and lane
/// count are 0, as when Linux runs it from hw_init.
pub fn transmitter_init<H: DisplayHw>(hw: &mut H, o: &InitOutput) -> Result<(), ModesetError> {
    let (dig, link_b) =
        pick_dig(o.encoder_object_id).ok_or(ModesetError::BadOutput("not a UNIPHY encoder"))?;
    let name = "UNIPHYTransmitterControl";
    let revs = DigRevs {
        encoder: 0, // DIGxEncoderControl is not run here
        transmitter: rev(hw, cmd::UNIPHY_TRANSMITTER_CONTROL, name)?,
    };
    let s = DigSetup {
        encoder_id: o.encoder_object_id.to_le_bytes()[0],
        dig_encoder: dig,
        link_b,
        coherent: true,
        dfp: true,
        mode: encoder_mode::DP,
        pixel_clock_khz: 0,
        dual_link: false,
        dp_lanes: 0,
        dp_clock_khz: 0,
        dp_extclk: o.dp_extclk,
        hpd: o.hpd,
        bpc: 8,
        connector_object_id: o.connector_object_id,
        pll_id: 0,
    };
    transmitter(hw, revs, &s, tx_action::INIT, 0, "transmitter INIT")
}

/// Program the display engine clock (`amdgpu_atombios_crtc_set_disp_eng_pll`).
pub fn set_display_clock<H: DisplayHw>(hw: &mut H, dispclk_10khz: u32) -> Result<(), ModesetError> {
    let crev = rev(hw, cmd::SET_PIXEL_CLOCK, "SetPixelClock")?;
    let a = args("display engine PLL", disp_eng_pll(crev, dispclk_10khz))?;
    run(hw, cmd::SET_PIXEL_CLOCK, &a, "display engine PLL").map(drop)
}
