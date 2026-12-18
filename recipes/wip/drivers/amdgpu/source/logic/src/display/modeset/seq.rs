//! The modeset sequence (see the module docs of [`super`]).
//!
//! A TMDS output ([`Output::Tmds`]: an HDMI or DVI monitor, here behind a
//! DP++ adapter) runs the same sequence in encoder mode DVI or HDMI on
//! its own PLL, without the DisplayPort steps (video off/on, sink power,
//! link training), as `amdgpu_atombios_encoder_setup_dig` does. One link
//! only: DVI signalling to 165 MHz, HDMI to 297 MHz. HDMI mode also
//! sets the DIG's packets up ([`crate::display::hdmi`]) where Linux's
//! encoder `mode_set` calls `dce_v6_0_afmt_setmode`.
//!
//! Deviations from Linux, all because this drives one monitor once:
//! spread spectrum stays off (no EnableSpreadSpectrumOnPPLL call), only
//! the chosen encoder's transmitter gets INIT, no audio
//! packets, the CRTC is blanked in `prepare` only if CRTC_CONTROL shows it
//! running, and the paired CRTC counts as idle for the line buffer split.
use alloc::vec::Vec;

use super::init::{set_display_clock, vga_render_off};
use super::source::{encoder, transmitter, DigRevs, Source};
use super::{DisplayHw, ModesetError};
use crate::display::atom_args::{
    self, adjust_pll, adjust_pll_result, blank_crtc, cmd, crtc_lock, dtd_timing, enable_crtc,
    encoder_action, encoder_mode, overscan_off, panel_bpc, pixel_clock, powergate, scaler_off,
    select_crtc_source, tx_action, AdjustPll, AdjustedPll, DigSetup, PixelClockArgs, PPLL0,
};
use crate::display::bandwidth::{
    compute_watermarks, dram_channels, line_buffer_writes, watermark_writes, WatermarkParams,
};
use crate::display::dp::dpcd::{addr, LinkConfig, ReceiverCaps, SET_POWER_D3};
use crate::display::dp::train::{link_train_with, Trained};
use crate::display::dp::xfer::dpcd_writeb;
use crate::display::hdmi::{self, afmt_writes, AfmtReads};
use crate::display::limits::{MAX_DVI_SINGLE_LINK_KHZ, MAX_HDMI_KHZ};
use crate::display::mode::{flags, Mode};
use crate::display::pipe::{fmt_write, hide_cursor_write, interleave_write, load_lut_writes};
use crate::display::pll::{self, flag, PllDividers, PllLimits};
use crate::display::regs::{self, crtc as f, CRTC_OFFSETS, VGA_CONTROL};
use crate::display::surface::{set_base_writes, SetBaseReads, Surface};
use crate::RegWrite;

/// ENCODER_OBJECT_ID_INTERNAL_UNIPHY, UNIPHY1, UNIPHY2.
const UNIPHY: u8 = 0x1E;
const UNIPHY1: u8 = 0x20;
const UNIPHY2: u8 = 0x21;
/// ATOM_PPLL_INVALID: no PLL to program (DP external clock).
pub const PPLL_INVALID: u8 = 0xFF;
/// DMIF allocation poll: tries and pause (Linux: usec_timeout x 1 us).
const DMIF_POLL_TRIES: u32 = 100_000;

/// Memory and engine clocks for watermarks (10 kHz units).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clocks {
    /// Engine clock.
    pub sclk: u32,
    /// Memory clock.
    pub mclk: u32,
}

/// ATOM_PPLL2: the first PLL `dce_v6_0_pick_pll` gives a TMDS output.
const PPLL2: u8 = 1;

/// The sink and how it is driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// A DisplayPort sink.
    Dp {
        /// The sink's capabilities.
        caps: ReceiverCaps,
        /// Lanes and rate.
        link: LinkConfig,
    },
    /// An HDMI or DVI sink on one TMDS link.
    Tmds {
        /// HDMI mode with its packets (to 297 MHz); else DVI signalling
        /// (to 165 MHz), which an HDMI sink takes as well.
        hdmi: bool,
    },
}

impl Output {
    /// ATOM_ENCODER_MODE_* of the output.
    pub fn encoder_mode(&self) -> u8 {
        match self {
            Self::Dp { .. } => encoder_mode::DP,
            Self::Tmds { hdmi: true } => encoder_mode::HDMI,
            Self::Tmds { hdmi: false } => encoder_mode::DVI,
        }
    }

    /// The highest pixel clock (kHz) the modeset takes for the output.
    pub fn max_clock_khz(&self) -> u32 {
        match self {
            Self::Dp { .. } => u32::MAX,
            Self::Tmds { hdmi: true } => MAX_HDMI_KHZ,
            Self::Tmds { hdmi: false } => MAX_DVI_SINGLE_LINK_KHZ,
        }
    }

    fn link(&self) -> LinkConfig {
        match *self {
            Self::Dp { link, .. } => link,
            Self::Tmds { .. } => LinkConfig {
                lanes: 0,
                rate_khz: 0,
            },
        }
    }
}

/// Everything the sequence needs to know about the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModesetConfig {
    /// CRTC 0..=5.
    pub crtc: u8,
    /// The encoder's full object ID (UNIPHY, its enum picks link A/B).
    pub encoder_object_id: u16,
    /// CONNECTOR_OBJECT_ID_*.
    pub connector_object_id: u8,
    /// HPD pin, 0-based.
    pub hpd: Option<u8>,
    /// The mode.
    pub mode: Mode,
    /// What is on the far end.
    pub output: Output,
    /// What to scan out.
    pub surface: Surface,
    /// Pixel PLL limits from FirmwareInfo.
    pub pll: PllLimits,
    /// FirmwareInfo has a DP external clock.
    pub dp_extclk: bool,
    /// Program the display engine clock first (`set_disp_eng_pll`).
    pub dispclk_10khz: Option<u32>,
    /// Clocks for the watermarks; `None` leaves them as they are.
    pub clocks: Option<Clocks>,
}

/// What the modeset did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModesetReport {
    /// DIG block used.
    pub dig: u8,
    /// PLL used ([`PPLL_INVALID`]: none programmed).
    pub pll_id: u8,
    /// AdjustDisplayPll's answer (the mode clock if the table is absent).
    pub adjusted: AdjustedPll,
    /// PLL dividers (`None` when no PLL is programmed).
    pub dividers: Option<PllDividers>,
    /// Line buffer pixels allocated.
    pub lb_size: u32,
    /// The trained link (`None` for TMDS: nothing to train).
    pub trained: Option<Trained>,
}

/// `dce_v6_0_pick_dig_encoder` and the link of the encoder's enum.
pub fn pick_dig(encoder_object_id: u16) -> Option<(u8, bool)> {
    let link_b = (encoder_object_id >> 8) & 7 == 2;
    let base = match encoder_object_id.to_le_bytes()[0] {
        UNIPHY => 0,
        UNIPHY1 => 2,
        UNIPHY2 => 4,
        _ => return None,
    };
    Some((base + u8::from(link_b), link_b))
}

pub(super) fn rev<H: DisplayHw>(
    hw: &mut H,
    index: usize,
    name: &'static str,
) -> Result<u8, ModesetError> {
    hw.table_rev(index)
        .map(|(_, crev)| crev)
        .ok_or(ModesetError::MissingTable(name))
}

pub(super) fn run<H: DisplayHw>(
    hw: &mut H,
    index: usize,
    args: &[u8],
    name: &'static str,
) -> Result<Vec<u8>, ModesetError> {
    hw.step(name);
    hw.run_table(index, args).map_err(|e| match e {
        ModesetError::Table(_) => ModesetError::Table(name),
        other => other,
    })
}

fn write_all<H: DisplayHw>(hw: &mut H, writes: &[RegWrite]) {
    for w in writes {
        hw.wreg(w.reg, w.value);
    }
}

pub(super) fn args<T>(
    name: &'static str,
    r: Result<T, atom_args::ArgsError>,
) -> Result<T, ModesetError> {
    r.map_err(|e| ModesetError::Args(name, e))
}

/// The DigSetup of this output.
fn dig_setup(c: &ModesetConfig, dig: u8, link_b: bool, pll_id: u8) -> DigSetup {
    DigSetup {
        encoder_id: c.encoder_object_id.to_le_bytes()[0],
        dig_encoder: dig,
        link_b,
        coherent: true,
        dfp: true,
        mode: c.output.encoder_mode(),
        pixel_clock_khz: c.mode.clock,
        dual_link: false,
        dp_lanes: c.output.link().lanes,
        dp_clock_khz: c.output.link().rate_khz,
        dp_extclk: c.dp_extclk,
        hpd: c.hpd,
        bpc: 8,
        connector_object_id: c.connector_object_id,
        pll_id: if pll_id == PPLL_INVALID { 0 } else { pll_id },
    }
}

/// `mode_fixup`: AdjustDisplayPll (if the VBIOS has it).
fn fixup<H: DisplayHw>(hw: &mut H, c: &ModesetConfig) -> Result<AdjustedPll, ModesetError> {
    let unadjusted = AdjustedPll {
        clock_khz: c.mode.clock,
        ref_div: None,
        post_div: None,
    };
    let Some((_, crev)) = hw.table_rev(cmd::ADJUST_DISPLAY_PLL) else {
        return Ok(unadjusted);
    };
    let a = AdjustPll {
        clock_khz: c.mode.clock,
        dp_clock_khz: c.output.link().rate_khz,
        encoder_id: c.encoder_object_id.to_le_bytes()[0],
        encoder_mode: c.output.encoder_mode(),
        dfp: true,
        coherent: true,
        dual_link: false,
    };
    let bytes = args("AdjustDisplayPll", adjust_pll(crev, &a))?;
    let ps = run(hw, cmd::ADJUST_DISPLAY_PLL, &bytes, "AdjustDisplayPll")?;
    args("AdjustDisplayPll", adjust_pll_result(crev, &ps))
}

/// `amdgpu_atombios_crtc_set_pll` (no spread spectrum).
fn set_pll<H: DisplayHw>(
    hw: &mut H,
    c: &ModesetConfig,
    pll_id: u8,
    adj: &AdjustedPll,
) -> Result<Option<PllDividers>, ModesetError> {
    if pll_id == PPLL_INVALID {
        return Ok(None);
    }
    let mut limits = c.pll;
    let mut fl = flag::USE_FRAC_FB_DIV;
    if let Some(r) = adj.ref_div {
        fl |= flag::USE_REF_DIV;
        limits.reference_div = r;
    }
    if let Some(p) = adj.post_div {
        fl |= flag::USE_POST_DIV;
        limits.post_div = p;
    }
    let d = pll::compute(&limits, adj.clock_khz, fl).map_err(ModesetError::Pll)?;
    let crev = rev(hw, cmd::SET_PIXEL_CLOCK, "SetPixelClock")?;
    let a = PixelClockArgs {
        crtc: c.crtc,
        pll_id,
        encoder_id: c.encoder_object_id.to_le_bytes()[0],
        encoder_mode: c.output.encoder_mode(),
        clock_khz: c.mode.clock,
        dividers: d,
        bpc: 8,
    };
    let bytes = args("SetPixelClock", pixel_clock(crev, &a))?;
    run(hw, cmd::SET_PIXEL_CLOCK, &bytes, "SetPixelClock")?;
    Ok(Some(d))
}

/// Line buffer split (with the DMIF poll) and watermarks.
fn bandwidth<H: DisplayHw>(hw: &mut H, c: &ModesetConfig) -> Result<u32, ModesetError> {
    let crtc = usize::from(c.crtc);
    hw.step("line buffer");
    let (writes, lb_size) =
        line_buffer_writes(crtc, true, false).ok_or(ModesetError::BadOutput("CRTC"))?;
    write_all(hw, &writes);
    let pipe = regs::PIPE0_DMIF_BUFFER_CONTROL + 8 * u32::from(c.crtc);
    let mut done = false;
    for _ in 0..DMIF_POLL_TRIES {
        if hw.rreg(pipe) & regs::DMIF_BUFFERS_ALLOCATION_COMPLETED != 0 {
            done = true;
            break;
        }
        hw.delay_us(1);
    }
    if !done {
        return Err(ModesetError::Timeout("DMIF buffer allocation"));
    }
    let Some(clk) = c.clocks else {
        return Ok(lb_size);
    };
    hw.step("watermarks");
    let p = WatermarkParams {
        clock_khz: c.mode.clock,
        hdisplay: c.mode.hdisplay,
        htotal: c.mode.htotal,
        interlaced: c.mode.flags & flags::INTERLACE != 0,
        lb_size,
        num_heads: 1,
        dram_channels: dram_channels(hw.rreg(regs::MC_SHARED_CHMAP)),
        high_mclk: clk.mclk,
        high_sclk: clk.sclk,
        low_mclk: clk.mclk,
        low_sclk: clk.sclk,
    };
    let wm = compute_watermarks(&p).map_err(|_| ModesetError::BadOutput("watermarks"))?;
    let off = *CRTC_OFFSETS
        .get(crtc)
        .ok_or(ModesetError::BadOutput("CRTC"))?;
    let arb = hw.rreg(regs::DPG_PIPE_ARBITRATION_CONTROL3 + off);
    let writes = watermark_writes(crtc, &wm, arb).ok_or(ModesetError::BadOutput("CRTC"))?;
    write_all(hw, &writes);
    Ok(lb_size)
}

/// `dce_v6_0_afmt_setmode` without audio: the DIG's HDMI packets.
fn hdmi_packets<H: DisplayHw>(hw: &mut H, dig: u8) -> Result<(), ModesetError> {
    hw.step("HDMI packets");
    let off = hdmi::afmt_offset(dig).ok_or(ModesetError::BadOutput("DIG"))?;
    let reads = AfmtReads {
        gc: hw.rreg(hdmi::reg::HDMI_GC + off),
        vbi: hw.rreg(hdmi::reg::HDMI_VBI_PACKET_CONTROL + off),
        infoframe0: hw.rreg(hdmi::reg::HDMI_INFOFRAME_CONTROL0 + off),
        infoframe1: hw.rreg(hdmi::reg::HDMI_INFOFRAME_CONTROL1 + off),
    };
    write_all(
        hw,
        &afmt_writes(dig, reads).ok_or(ModesetError::BadOutput("DIG"))?,
    );
    Ok(())
}

/// Train the DP link and turn its video on.
fn train<H: DisplayHw>(
    hw: &mut H,
    revs: DigRevs,
    s: &DigSetup,
    caps: &ReceiverCaps,
    link: LinkConfig,
) -> Result<Trained, ModesetError> {
    hw.step("link training");
    let mut source = Source {
        hw,
        revs,
        setup: *s,
    };
    let trained = link_train_with(&mut source, caps, link, false).map_err(ModesetError::Train)?;
    encoder(hw, revs, s, encoder_action::DP_VIDEO_ON, "DP video on")?;
    Ok(trained)
}

/// Light the monitor: see the module docs.
pub fn modeset<H: DisplayHw>(hw: &mut H, c: &ModesetConfig) -> Result<ModesetReport, ModesetError> {
    let crtc = usize::from(c.crtc);
    let off = *CRTC_OFFSETS
        .get(crtc)
        .ok_or(ModesetError::BadOutput("CRTC"))?;
    let (dig, link_b) =
        pick_dig(c.encoder_object_id).ok_or(ModesetError::BadOutput("not a UNIPHY encoder"))?;
    let dp = matches!(c.output, Output::Dp { .. });
    if c.mode.clock > c.output.max_clock_khz() {
        return Err(ModesetError::BadOutput("TMDS clock over single link"));
    }
    let pll_id = match (dp, c.dp_extclk) {
        (true, true) => PPLL_INVALID,
        (true, false) => PPLL0,
        (false, _) => PPLL2,
    };
    let revs = DigRevs {
        encoder: rev(hw, cmd::DIG_ENCODER_CONTROL, "DIGxEncoderControl")?,
        transmitter: rev(
            hw,
            cmd::UNIPHY_TRANSMITTER_CONTROL,
            "UNIPHYTransmitterControl",
        )?,
    };
    let s = dig_setup(c, dig, link_b, pll_id);

    // dce_v6_0_hw_init: VGA renderer off, PHY init, display engine clock.
    vga_render_off(hw);
    transmitter(hw, revs, &s, tx_action::INIT, 0, "transmitter INIT")?;
    if let Some(clk) = c.dispclk_10khz {
        set_display_clock(hw, clk)?;
    }

    // mode_fixup
    let adjusted = fixup(hw, c)?;

    // encoder prepare: route the CRTC to the DIG, FMT.
    let crev = rev(hw, cmd::SELECT_CRTC_SOURCE, "SelectCRTC_Source")?;
    let a = args(
        "SelectCRTC_Source",
        select_crtc_source(crev, c.crtc, dig, c.output.encoder_mode(), panel_bpc(8)),
    )?;
    run(hw, cmd::SELECT_CRTC_SOURCE, &a, "SelectCRTC_Source")?;
    if let Some(Some(w)) = fmt_write(crtc, 8) {
        hw.wreg(w.reg, w.value);
    }

    // crtc prepare: power gating off, lock, DPMS off.
    run(
        hw,
        cmd::ENABLE_DISP_POWER_GATING,
        &powergate(c.crtc, false),
        "power gating off",
    )?;
    run(
        hw,
        cmd::UPDATE_CRTC_DOUBLE_BUFFER_REGISTERS,
        &crtc_lock(c.crtc, true),
        "lock",
    )?;
    if hw.rreg(regs::CRTC_CONTROL + off) & f::MASTER_EN != 0 {
        run(hw, cmd::BLANK_CRTC, &blank_crtc(c.crtc, true), "blank")?;
    }
    run(
        hw,
        cmd::ENABLE_CRTC,
        &enable_crtc(c.crtc, false),
        "CRTC off",
    )?;

    // crtc mode_set
    let dividers = set_pll(hw, c, pll_id, &adjusted)?;
    let t = args("SetCRTC_UsingDTDTiming", dtd_timing(c.crtc, &c.mode))?;
    run(
        hw,
        cmd::SET_CRTC_USING_DTD_TIMING,
        &t,
        "SetCRTC_UsingDTDTiming",
    )?;
    hw.step("scanout surface");
    let vga_reg = *VGA_CONTROL
        .get(crtc)
        .ok_or(ModesetError::BadOutput("CRTC"))?;
    let reads = SetBaseReads {
        vga_control: hw.rreg(vga_reg),
        lut_10bit_bypass: hw.rreg(regs::GRPH_LUT_10BIT_BYPASS + off),
    };
    let size = (c.mode.hdisplay, c.mode.vdisplay);
    let writes =
        set_base_writes(crtc, &c.surface, (0, 0), size, reads).map_err(ModesetError::Surface)?;
    write_all(hw, &writes);
    run(
        hw,
        cmd::SET_CRTC_OVERSCAN,
        &overscan_off(c.crtc),
        "SetCRTC_OverScan",
    )?;
    run(hw, cmd::ENABLE_SCALER, &scaler_off(c.crtc), "EnableScaler")?;
    let w = hide_cursor_write(crtc).ok_or(ModesetError::BadOutput("CRTC"))?;
    hw.wreg(w.reg, w.value);
    let lb_size = bandwidth(hw, c)?;

    // encoder mode_set: encoder DPMS off, interleave.
    if dp {
        encoder(hw, revs, &s, encoder_action::DP_VIDEO_OFF, "DP video off")?;
        hw.step("sink D3");
        let _ = dpcd_writeb(hw, addr::SET_POWER, SET_POWER_D3);
    }
    transmitter(hw, revs, &s, tx_action::DISABLE, 0, "transmitter off")?;
    let interlaced = c.mode.flags & flags::INTERLACE != 0;
    let w = interleave_write(crtc, interlaced).ok_or(ModesetError::BadOutput("CRTC"))?;
    hw.wreg(w.reg, w.value);
    if c.output == (Output::Tmds { hdmi: true }) {
        hdmi_packets(hw, dig)?;
    }

    // crtc commit: enable, unblank, LUT, unlock.
    run(hw, cmd::ENABLE_CRTC, &enable_crtc(c.crtc, true), "CRTC on")?;
    run(hw, cmd::BLANK_CRTC, &blank_crtc(c.crtc, false), "unblank")?;
    hw.step("LUT");
    write_all(
        hw,
        &load_lut_writes(crtc).ok_or(ModesetError::BadOutput("CRTC"))?,
    );
    run(
        hw,
        cmd::UPDATE_CRTC_DOUBLE_BUFFER_REGISTERS,
        &crtc_lock(c.crtc, false),
        "unlock",
    )?;

    // encoder commit: amdgpu_atombios_encoder_setup_dig(ATOM_ENABLE).
    encoder(hw, revs, &s, encoder_action::SETUP, "DIG setup")?;
    encoder(
        hw,
        revs,
        &s,
        encoder_action::SETUP_PANEL_MODE,
        "DIG panel mode",
    )?;
    transmitter(hw, revs, &s, tx_action::ENABLE, 0, "transmitter enable")?;
    let trained = match c.output {
        Output::Dp { caps, link } => Some(train(hw, revs, &s, &caps, link)?),
        Output::Tmds { .. } => None,
    };
    Ok(ModesetReport {
        dig,
        pll_id,
        adjusted,
        dividers,
        lb_size,
        trained,
    })
}
