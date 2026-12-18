//! The M1b modeset sequence against a recording fake: table order and
//! arguments, register writes, the PLL path, link training through the
//! DIG tables and a fake DP sink, and the failure exits.
#![allow(clippy::indexing_slicing)]
#[path = "common/dp_sink.rs"]
mod sink;

use std::collections::HashMap;

use amdgpu_logic::display::atom_args::cmd;
use amdgpu_logic::display::dp::aux::{AuxChannel, AuxError, AuxMsg, AuxReply};
use amdgpu_logic::display::dp::dpcd::{LinkConfig, ReceiverCaps};
use amdgpu_logic::display::dp::train::TrainError;
use amdgpu_logic::display::mode::{flags, Mode};
use amdgpu_logic::display::modeset::seq::{
    modeset, pick_dig, Clocks, ModesetConfig, Output, PPLL_INVALID,
};
use amdgpu_logic::display::modeset::{DisplayHw, ModesetError};
use amdgpu_logic::display::pipe::reg;
use amdgpu_logic::display::pll::PllLimits;
use amdgpu_logic::display::surface::{PixelFormat, Surface};
use amdgpu_logic::display::tiling::Tiling;
use sink::Sink;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ev {
    Table(usize, Vec<u8>),
    Write(u32, u32),
}

struct Hw {
    revs: HashMap<usize, u8>,
    regs: HashMap<u32, u32>,
    log: Vec<Ev>,
    steps: Vec<&'static str>,
    sink: Sink,
    /// AdjustDisplayPll's answer (written over the parameter space).
    adjust_out: Vec<u8>,
    fail_table: Option<usize>,
    /// The DMIF reports its buffers allocated.
    dmif_done: bool,
}

const DMIF0: u32 = 0x0328;

impl Hw {
    fn new() -> Self {
        let revs = [
            (cmd::DIG_ENCODER_CONTROL, 4),
            (cmd::UNIPHY_TRANSMITTER_CONTROL, 5),
            (cmd::SET_PIXEL_CLOCK, 6),
            (cmd::ADJUST_DISPLAY_PLL, 3),
            (cmd::SELECT_CRTC_SOURCE, 2),
            (cmd::ENABLE_DISP_POWER_GATING, 1),
            (cmd::UPDATE_CRTC_DOUBLE_BUFFER_REGISTERS, 1),
            (cmd::BLANK_CRTC, 1),
            (cmd::ENABLE_CRTC, 1),
            (cmd::SET_CRTC_USING_DTD_TIMING, 1),
            (cmd::SET_CRTC_OVERSCAN, 1),
            (cmd::ENABLE_SCALER, 1),
        ]
        .into_iter()
        .collect();
        let regs = HashMap::new();
        // 27 MHz link symbol clock, no forced dividers
        let adjust_out = vec![0x78, 0x69, 0, 0, 0, 0, 0, 0];
        Self {
            revs,
            regs,
            log: Vec::new(),
            steps: Vec::new(),
            sink: Sink::dp12(),
            adjust_out,
            fail_table: None,
            dmif_done: true,
        }
    }

    fn tables(&self) -> Vec<(usize, Vec<u8>)> {
        self.log
            .iter()
            .filter_map(|e| match e {
                Ev::Table(i, a) => Some((*i, a.clone())),
                Ev::Write(..) => None,
            })
            .collect()
    }

    fn writes(&self) -> Vec<(u32, u32)> {
        self.log
            .iter()
            .filter_map(|e| match *e {
                Ev::Write(r, v) => Some((r, v)),
                Ev::Table(..) => None,
            })
            .collect()
    }

    fn dig_actions(&self) -> Vec<u8> {
        self.tables()
            .iter()
            .filter(|(i, _)| *i == cmd::DIG_ENCODER_CONTROL)
            .map(|(_, a)| a[3])
            .collect()
    }
}

impl AuxChannel for Hw {
    fn transfer(&mut self, m: &AuxMsg, d: &[u8], b: &mut [u8]) -> Result<AuxReply, AuxError> {
        self.sink.transfer(m, d, b)
    }
    fn delay_us(&mut self, us: u32) {
        self.sink.delay_us(us);
    }
}

impl DisplayHw for Hw {
    fn table_rev(&mut self, index: usize) -> Option<(u8, u8)> {
        self.revs.get(&index).map(|&c| (1, c))
    }
    fn run_table(&mut self, index: usize, args: &[u8]) -> Result<Vec<u8>, ModesetError> {
        self.log.push(Ev::Table(index, args.to_vec()));
        if self.fail_table == Some(index) {
            return Err(ModesetError::Table("fake"));
        }
        let mut ps = args.to_vec();
        ps.resize(64, 0);
        if index == cmd::ADJUST_DISPLAY_PLL {
            ps[..self.adjust_out.len()].copy_from_slice(&self.adjust_out);
        }
        Ok(ps)
    }
    fn rreg(&mut self, r: u32) -> u32 {
        let v = self.regs.get(&r).copied().unwrap_or(0);
        let dmif = (DMIF0..DMIF0 + 6 * 8).step_by(8).any(|d| d == r);
        if dmif && self.dmif_done {
            v | 0x10
        } else {
            v
        }
    }
    fn wreg(&mut self, r: u32, v: u32) {
        self.log.push(Ev::Write(r, v));
        self.regs.insert(r, v);
    }
    fn step(&mut self, name: &'static str) {
        self.steps.push(name);
    }
}

fn mode_1080p() -> Mode {
    Mode {
        clock: 148_500,
        hdisplay: 1920,
        hsync_start: 2008,
        hsync_end: 2052,
        htotal: 2200,
        vdisplay: 1080,
        vsync_start: 1084,
        vsync_end: 1089,
        vtotal: 1125,
        flags: flags::PHSYNC | flags::PVSYNC,
    }
}

fn config(hw: &Hw) -> ModesetConfig {
    let mut raw = [0u8; 15];
    for (i, b) in raw.iter_mut().enumerate() {
        *b = hw.sink.reg(i as u32);
    }
    ModesetConfig {
        crtc: 0,
        encoder_object_id: 0x211E,
        connector_object_id: 19,
        hpd: Some(1),
        mode: mode_1080p(),
        output: Output::Dp {
            caps: ReceiverCaps::new(raw),
            link: LinkConfig {
                lanes: 4,
                rate_khz: 270_000,
            },
        },
        surface: Surface {
            address: 0xF4_0100_0000,
            format: PixelFormat::Xrgb8888,
            width: 1920,
            height: 1080,
            pitch: 1920 * 4,
            tiling: Tiling::LINEAR,
        },
        pll: PllLimits {
            reference_freq: 2700,
            pll_out_min: 64_800,
            pll_out_max: 120_000,
            lcd_pll_out_min: 64_800,
            lcd_pll_out_max: 120_000,
            ..PllLimits::dce6_defaults()
        },
        dp_extclk: false,
        dispclk_10khz: Some(60_000),
        clocks: Some(Clocks {
            sclk: 72_500,
            mclk: 125_000,
        }),
    }
}

#[test]
fn dig_choice() {
    assert_eq!(pick_dig(0x211E), Some((0, false)));
    assert_eq!(pick_dig(0x221E), Some((1, true)));
    assert_eq!(pick_dig(0x2120), Some((2, false)));
    assert_eq!(pick_dig(0x2220), Some((3, true)));
    assert_eq!(pick_dig(0x2221), Some((5, true)));
    assert_eq!(pick_dig(0x2125), None);
    assert_eq!(pick_dig(0x2113), None);
}

#[test]
fn full_sequence_in_linux_order() {
    let mut hw = Hw::new();
    let c = config(&hw);
    let r = modeset(&mut hw, &c).unwrap();
    assert_eq!((r.dig, r.pll_id), (0, 2));
    assert_eq!(r.adjusted.clock_khz, 270_000);
    assert_eq!(r.lb_size, 8192 * 2);
    let Output::Dp { link, .. } = c.output else {
        panic!()
    };
    assert_eq!(r.trained.unwrap().config, link);
    assert!(r.dividers.is_some());
    let order = [
        "VGA render off",
        "transmitter INIT",
        "display engine PLL",
        "AdjustDisplayPll",
        "SelectCRTC_Source",
        "power gating off",
        "lock",
        "CRTC off",
        "SetPixelClock",
        "SetCRTC_UsingDTDTiming",
        "scanout surface",
        "SetCRTC_OverScan",
        "EnableScaler",
        "line buffer",
        "watermarks",
        "DP video off",
        "sink D3",
        "transmitter off",
        "CRTC on",
        "unblank",
        "LUT",
        "unlock",
        "DIG setup",
        "DIG panel mode",
        "transmitter enable",
        "link training",
        "training start",
        "training pattern",
        "drive",
    ];
    assert_eq!(hw.steps[..order.len()], order);
    assert_eq!(*hw.steps.last().unwrap(), "DP video on");
    // DIG encoder actions: video off, setup, panel mode, training start,
    // TPS1, TPS3 (the sink has it), complete, video on
    assert_eq!(
        hw.dig_actions(),
        [0x0C, 0x0F, 0x10, 0x08, 0x09, 0x13, 0x0B, 0x0D]
    );
    // the sink saw the link set up and trained
    assert_eq!(hw.sink.reg(0x100), 0x0A);
    assert_eq!(hw.sink.reg(0x101), 0x84);
    assert_eq!(hw.sink.reg(0x600), 1);
    assert_eq!(*hw.sink.patterns.last().unwrap(), 0);
}

#[test]
fn table_arguments() {
    let mut hw = Hw::new();
    let c = config(&hw);
    modeset(&mut hw, &c).unwrap();
    let t = hw.tables();
    let find = |i: usize| t.iter().find(|(x, _)| *x == i).unwrap().1.clone();
    // AdjustDisplayPll v1.3 for DP: link clock / 10, UNIPHY, DP, coherent
    assert_eq!(
        find(cmd::ADJUST_DISPLAY_PLL),
        [0x78, 0x69, 0x1E, 0, 0x20, 0, 0, 0]
    );
    // SelectCRTC_Source v1.2: CRTC 0 <- DIG1, DP
    assert_eq!(find(cmd::SELECT_CRTC_SOURCE), [0, 0x03, 0, 0]);
    // first SetPixelClock is the display engine clock (v6, PPLL0)
    let pcs: Vec<_> = t
        .iter()
        .filter(|(i, _)| *i == cmd::SET_PIXEL_CLOCK)
        .collect();
    assert_eq!(pcs.len(), 2);
    assert_eq!(pcs[0].1[..4], 60_000u32.to_le_bytes());
    assert_eq!(pcs[0].1[8], 2);
    // then the CRTC's: crtc 0 << 24 | 14850, PPLL0, UNIPHY, DP
    assert_eq!(pcs[1].1[..4], 14_850u32.to_le_bytes());
    assert_eq!(pcs[1].1[8..11], [2, 0x1E, 0]);
    // DTD timing: hdisplay 1920, hblank 280
    let dtd = find(cmd::SET_CRTC_USING_DTD_TIMING);
    assert_eq!(dtd[..4], [0x80, 0x07, 0x18, 0x01]);
    // transmitter v1.5 INIT, then disable, enable with 4 lanes
    let tx: Vec<_> = t
        .iter()
        .filter(|(i, _)| *i == cmd::UNIPHY_TRANSMITTER_CONTROL)
        .map(|(_, a)| (a[3], a[4]))
        .collect();
    assert_eq!(tx[..3], [(7, 4), (0, 4), (1, 4)]);
    // drive changes during training are SETUP_VSEMPH (11)
    assert!(tx[3..].iter().all(|&(a, _)| a == 11));
}

#[test]
fn register_writes() {
    let mut hw = Hw::new();
    let c = config(&hw);
    modeset(&mut hw, &c).unwrap();
    let w = hw.writes();
    let has = |r: u32, v: u32| w.contains(&(r, v));
    // surface at MC 0xF4_0100_0000
    assert!(has(0x1A07, 0xF4)); // GRPH_PRIMARY_SURFACE_ADDRESS_HIGH
    assert!(has(0x1A04, 0x0100_0000)); // GRPH_PRIMARY_SURFACE_ADDRESS
    assert!(has(0x1A06, 1920)); // GRPH_PITCH
                                // FMT truncation, cursor hidden, interleave off, LUT identity end
    assert!(has(reg::FMT_BIT_DEPTH_CONTROL, 0x11));
    assert!(has(reg::CUR_CONTROL, 0x0400_0200));
    assert!(has(0x1AC0, 0));
    assert!(has(reg::DC_LUT_30_COLOR, 0x3FC_FF3FC));
    let luts = w.iter().filter(|(r, _)| *r == reg::DC_LUT_30_COLOR).count();
    assert_eq!(luts, 256);
    // line buffer: whole buffer to CRTC 0
    assert!(has(DMIF0, 2));
}

#[test]
fn external_dp_clock_skips_the_pll() {
    let mut hw = Hw::new();
    let mut c = config(&hw);
    c.dp_extclk = true;
    c.dispclk_10khz = None;
    let r = modeset(&mut hw, &c).unwrap();
    assert_eq!(r.pll_id, PPLL_INVALID);
    assert_eq!(r.dividers, None);
    assert!(!hw.tables().iter().any(|(i, _)| *i == cmd::SET_PIXEL_CLOCK));
}

#[test]
fn adjust_pll_absent_and_forced_dividers() {
    let mut hw = Hw::new();
    hw.revs.remove(&cmd::ADJUST_DISPLAY_PLL);
    let c = config(&hw);
    let r = modeset(&mut hw, &c).unwrap();
    assert_eq!(r.adjusted.clock_khz, 148_500);
    let mut hw = Hw::new();
    hw.adjust_out = vec![0x78, 0x69, 0, 0, 4, 6, 0, 0];
    let c = config(&hw);
    let r = modeset(&mut hw, &c).unwrap();
    let d = r.dividers.unwrap();
    assert_eq!((d.ref_div, d.post_div), (4, 6));
}

#[test]
fn link_b_and_crtc_running() {
    let mut hw = Hw::new();
    hw.regs.insert(0x1B9C + 0x300, 1); // CRTC_CONTROL of CRTC 1: running
    let mut c = config(&hw);
    c.crtc = 1;
    c.encoder_object_id = 0x2220;
    let r = modeset(&mut hw, &c).unwrap();
    assert_eq!(r.dig, 3);
    assert!(hw.steps.contains(&"blank"));
    let t = hw.tables();
    let sel = &t
        .iter()
        .find(|(i, _)| *i == cmd::SELECT_CRTC_SOURCE)
        .unwrap()
        .1;
    assert_eq!(sel[..2], [1, 0x0B]);
}

#[test]
fn failures() {
    // a missing table
    let mut hw = Hw::new();
    hw.revs.remove(&cmd::SELECT_CRTC_SOURCE);
    let c = config(&hw);
    assert_eq!(
        modeset(&mut hw, &c),
        Err(ModesetError::MissingTable("SelectCRTC_Source"))
    );
    // an unknown revision
    let mut hw = Hw::new();
    hw.revs.insert(cmd::DIG_ENCODER_CONTROL, 9);
    let c = config(&hw);
    assert!(matches!(modeset(&mut hw, &c), Err(ModesetError::Args(..))));
    // a table that fails names its step
    let mut hw = Hw::new();
    hw.fail_table = Some(cmd::SET_CRTC_USING_DTD_TIMING);
    let c = config(&hw);
    assert_eq!(
        modeset(&mut hw, &c),
        Err(ModesetError::Table("SetCRTC_UsingDTDTiming"))
    );
    // the DMIF never allocates
    let mut hw = Hw::new();
    hw.dmif_done = false;
    let c = config(&hw);
    let r = modeset(&mut hw, &c);
    assert_eq!(r, Err(ModesetError::Timeout("DMIF buffer allocation")));
    // training fails: the sink wants more swing than exists
    let mut hw = Hw::new();
    hw.sink.need_swing = 4;
    let c = config(&hw);
    assert!(matches!(
        modeset(&mut hw, &c),
        Err(ModesetError::Train(TrainError::ClockRecovery(..)))
    ));
    // not a UNIPHY, bad CRTC, surface too small for the mode
    let mut hw = Hw::new();
    let mut c = config(&hw);
    c.encoder_object_id = 0x2113;
    assert!(matches!(
        modeset(&mut hw, &c),
        Err(ModesetError::BadOutput(_))
    ));
    c = config(&hw);
    c.crtc = 6;
    assert!(matches!(
        modeset(&mut hw, &c),
        Err(ModesetError::BadOutput(_))
    ));
    c = config(&hw);
    c.surface.width = 1280;
    c.surface.pitch = 1280 * 4;
    assert!(matches!(
        modeset(&mut hw, &c),
        Err(ModesetError::Surface(_))
    ));
}

/// The Mac Pro's monitor: 1920x1080@60 CVT-RB from its EDID, over TMDS.
fn tmds_config(hw: &Hw) -> ModesetConfig {
    let mut c = config(hw);
    c.encoder_object_id = 0x2221;
    c.hpd = Some(3);
    c.output = Output::Tmds { hdmi: false };
    c.mode = Mode {
        clock: 138_500,
        hdisplay: 1920,
        hsync_start: 1968,
        hsync_end: 2000,
        htotal: 2080,
        vdisplay: 1080,
        vsync_start: 1083,
        vsync_end: 1088,
        vtotal: 1111,
        flags: flags::PHSYNC | flags::NVSYNC,
    };
    c
}

fn tmds_hw() -> Hw {
    let mut hw = Hw::new();
    // AdjustDisplayPll hands the pixel clock back
    hw.adjust_out = 13_850u32.to_le_bytes().to_vec();
    hw.adjust_out.resize(8, 0);
    hw
}

#[test]
fn tmds_sequence_has_no_dp_steps() {
    let mut hw = tmds_hw();
    let c = tmds_config(&hw);
    let r = modeset(&mut hw, &c).unwrap();
    // UNIPHY2 link B is DIG 5; TMDS takes PPLL2, never the DP clock's PLL
    assert_eq!((r.dig, r.pll_id), (5, 1));
    assert_eq!(r.adjusted.clock_khz, 138_500);
    assert_eq!(r.trained, None);
    assert!(r.dividers.is_some());
    for dp_only in ["DP video off", "sink D3", "link training", "DP video on"] {
        assert!(!hw.steps.contains(&dp_only), "{dp_only}");
    }
    let tail = [
        "unlock",
        "DIG setup",
        "DIG panel mode",
        "transmitter enable",
    ];
    assert_eq!(hw.steps[hw.steps.len() - tail.len()..], tail);
    // only setup and panel mode reach the DIG encoder, and no AUX at all
    assert_eq!(hw.dig_actions(), [0x0F, 0x10]);
    assert!(hw.sink.log.is_empty());
}

#[test]
fn tmds_table_arguments() {
    let mut hw = tmds_hw();
    let c = tmds_config(&hw);
    modeset(&mut hw, &c).unwrap();
    let t = hw.tables();
    let find = |i: usize| t.iter().find(|(x, _)| *x == i).unwrap().1.clone();
    // AdjustDisplayPll v1.3: pixel clock / 10, UNIPHY2, DVI, coherent
    assert_eq!(
        find(cmd::ADJUST_DISPLAY_PLL),
        [0x1A, 0x36, 0x21, 2, 0x20, 0, 0, 0]
    );
    // SelectCRTC_Source: CRTC 0 <- DIG6, DVI
    assert_eq!(find(cmd::SELECT_CRTC_SOURCE), [0, 0x0D, 2, 0]);
    // the CRTC's SetPixelClock: 13850, PPLL2, UNIPHY2, DVI
    let pcs: Vec<_> = t
        .iter()
        .filter(|(i, _)| *i == cmd::SET_PIXEL_CLOCK)
        .collect();
    assert_eq!(pcs[1].1[..4], 13_850u32.to_le_bytes());
    assert_eq!(pcs[1].1[8..11], [1, 0x21, 2]);
    // DIG encoder v4 setup: pixel clock, DIG 5, DVI, 4 lanes, 8 bpc, HPD 4
    let enc = find(cmd::DIG_ENCODER_CONTROL);
    assert_eq!(enc, [0x1A, 0x36, 0x50, 0x0F, 2, 4, 2, 4]);
    // transmitter v1.5: INIT, disable, enable. Enable: pixel clock, PHY 5,
    // 4 lanes, DP connector, DVI, coherent | PPLL2 << 2 | HPD 4 << 4, DIG 5
    let tx: Vec<_> = t
        .iter()
        .filter(|(i, _)| *i == cmd::UNIPHY_TRANSMITTER_CONTROL)
        .map(|(_, a)| a.clone())
        .collect();
    assert_eq!(tx.iter().map(|a| a[3]).collect::<Vec<_>>(), [7, 0, 1]);
    assert_eq!(tx[2], [0x1A, 0x36, 5, 1, 4, 19, 2, 0x46, 1 << 5, 0, 0, 0]);
}

#[test]
fn tmds_clock_over_single_link_is_refused() {
    let mut hw = tmds_hw();
    let mut c = tmds_config(&hw);
    c.mode.clock = 165_001;
    assert!(matches!(
        modeset(&mut hw, &c),
        Err(ModesetError::BadOutput(_))
    ));
    assert!(hw.tables().is_empty());
}

/// The same monitor at 3840x2160@30 (297 MHz), which needs HDMI mode.
fn hdmi_config(hw: &Hw) -> ModesetConfig {
    let mut c = tmds_config(hw);
    c.output = Output::Tmds { hdmi: true };
    c.mode = Mode {
        clock: 297_000,
        hdisplay: 3840,
        hsync_start: 4016,
        hsync_end: 4104,
        htotal: 4400,
        vdisplay: 2160,
        vsync_start: 2168,
        vsync_end: 2178,
        vtotal: 2250,
        flags: flags::PHSYNC | flags::PVSYNC,
    };
    c.surface.width = 3840;
    c.surface.height = 2160;
    c.surface.pitch = 3840 * 4;
    c
}

fn hdmi_hw() -> Hw {
    let mut hw = Hw::new();
    hw.adjust_out = 29_700u32.to_le_bytes().to_vec();
    hw.adjust_out.resize(8, 0);
    hw
}

#[test]
fn hdmi_4k30_sends_packets_before_the_crtc_starts() {
    let mut hw = hdmi_hw();
    let c = hdmi_config(&hw);
    let r = modeset(&mut hw, &c).unwrap();
    assert_eq!((r.dig, r.pll_id, r.trained), (5, 1, None));
    assert_eq!(r.adjusted.clock_khz, 297_000);
    let at = |n: &str| hw.steps.iter().position(|s| *s == n).unwrap();
    assert!(at("transmitter off") < at("HDMI packets"));
    assert!(at("HDMI packets") < at("CRTC on"));
    // DIG 5's AFMT block: the AVI infoframe, then sent on every frame
    let w = hw.writes();
    let off = 0x2F00;
    assert!(w.contains(&(0x1C21 + off, 0x0008_1057)));
    assert!(w.contains(&(0x1C24 + off, 0x0200_0000)));
    assert!(w.contains(&(0x1C10 + off, 0x31)));
    assert!(w.contains(&(0x1C11 + off, 0x3)));
    assert_eq!(
        w.iter().rfind(|x| x.0 == 0x1C16 + off),
        Some(&(0x1C16 + off, 0))
    );
    assert!(hw.sink.log.is_empty());
}

#[test]
fn hdmi_table_arguments() {
    let mut hw = hdmi_hw();
    let c = hdmi_config(&hw);
    modeset(&mut hw, &c).unwrap();
    let t = hw.tables();
    let find = |i: usize| t.iter().find(|(x, _)| *x == i).unwrap().1.clone();
    // 29700 = 0x7404; encoder mode HDMI (3) everywhere DVI (2) was
    assert_eq!(
        find(cmd::ADJUST_DISPLAY_PLL),
        [0x04, 0x74, 0x21, 3, 0x20, 0, 0, 0]
    );
    assert_eq!(find(cmd::SELECT_CRTC_SOURCE), [0, 0x0D, 3, 0]);
    let pcs: Vec<_> = t
        .iter()
        .filter(|(i, _)| *i == cmd::SET_PIXEL_CLOCK)
        .collect();
    assert_eq!(pcs[1].1[..4], 29_700u32.to_le_bytes());
    // PPLL2, UNIPHY2, HDMI, no deep colour
    assert_eq!(pcs[1].1[8..12], [1, 0x21, 3, 0]);
    assert_eq!(
        find(cmd::DIG_ENCODER_CONTROL),
        [0x04, 0x74, 0x50, 0x0F, 3, 4, 2, 4]
    );
    let tx: Vec<_> = t
        .iter()
        .filter(|(i, _)| *i == cmd::UNIPHY_TRANSMITTER_CONTROL)
        .map(|(_, a)| a.clone())
        .collect();
    // still one link of 4 lanes: HDMI is single link up to 340 MHz
    assert_eq!(tx[2], [0x04, 0x74, 5, 1, 4, 19, 3, 0x46, 1 << 5, 0, 0, 0]);
}

#[test]
fn dvi_signalling_sends_no_hdmi_packets() {
    let mut hw = tmds_hw();
    let c = tmds_config(&hw);
    modeset(&mut hw, &c).unwrap();
    assert!(!hw.steps.contains(&"HDMI packets"));
    assert!(hw.writes().iter().all(|w| !(0x4B00..0x4B50).contains(&w.0)));
}

#[test]
fn hdmi_clock_limit() {
    let mut hw = hdmi_hw();
    let mut c = hdmi_config(&hw);
    c.mode.clock = 297_001;
    assert!(matches!(
        modeset(&mut hw, &c),
        Err(ModesetError::BadOutput(_))
    ));
    assert!(hw.tables().is_empty());
}

#[test]
fn blanking_runs_blank_crtc_only() {
    use amdgpu_logic::display::modeset::blank::set_blank;
    let mut hw = tmds_hw();
    set_blank(&mut hw, 5, true).unwrap();
    set_blank(&mut hw, 5, false).unwrap();
    // BLANK_CRTC_PARAMETERS: ucCRTC, ucBlanking
    let t = hw.tables();
    assert_eq!(t.len(), 2);
    assert_eq!((t[0].0, &t[0].1[..2]), (cmd::BLANK_CRTC, &[5u8, 1][..]));
    assert_eq!((t[1].0, &t[1].1[..2]), (cmd::BLANK_CRTC, &[5u8, 0][..]));
    hw.fail_table = Some(cmd::BLANK_CRTC);
    assert_eq!(
        set_blank(&mut hw, 5, true),
        Err(ModesetError::Table("blank"))
    );
}
