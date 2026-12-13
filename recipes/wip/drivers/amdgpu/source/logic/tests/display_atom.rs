//! ATOM command-table arguments for DCE6 modesetting (M1), laid out byte
//! for byte as atombios.h's parameter structures, packed into the dword
//! parameter space the interpreter takes.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::atom_args::{
    blank_crtc, cmd, crtc_lock, dig_encoder, dig_transmitter, dtd_timing, enable_crtc,
    encoder_action, encoder_mode, pack, pixel_clock, powergate, set_crtc_timing, tx_action,
    ArgsError, DigSetup, PixelClockArgs, PS_DWORDS,
};
use amdgpu_logic::display::mode::{flags, Mode};
use amdgpu_logic::display::pll::PllDividers;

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
        flags: flags::NHSYNC | flags::PVSYNC,
    }
}

#[test]
fn command_table_indices() {
    assert_eq!(
        (
            cmd::DIG_ENCODER_CONTROL,
            cmd::SET_PIXEL_CLOCK,
            cmd::ENABLE_DISP_POWER_GATING
        ),
        (4, 12, 13)
    );
    assert_eq!(
        (cmd::ADJUST_DISPLAY_PLL, cmd::BLANK_CRTC, cmd::ENABLE_CRTC),
        (17, 34, 35)
    );
    assert_eq!((cmd::SET_CRTC_TIMING, cmd::SELECT_CRTC_SOURCE), (39, 42));
    assert_eq!(
        (
            cmd::UPDATE_CRTC_DOUBLE_BUFFER_REGISTERS,
            cmd::SET_CRTC_USING_DTD_TIMING
        ),
        (44, 49)
    );
    assert_eq!(cmd::UNIPHY_TRANSMITTER_CONTROL, 76);
}

#[test]
fn pack_into_dwords() {
    let p = pack(&[1, 2, 3, 4, 5]);
    assert_eq!(p.len(), PS_DWORDS);
    assert_eq!(&p[..3], &[0x0403_0201, 5, 0]);
}

#[test]
fn crtc_timing_tables() {
    let t = set_crtc_timing(1, &mode_1080p()).unwrap();
    let mut want = Vec::new();
    for v in [2200u16, 1920, 2008, 44, 1125, 1080, 1084, 5] {
        want.extend_from_slice(&v.to_le_bytes());
    }
    want.extend_from_slice(&[0x02, 0x00, 1, 0, 0, 0, 0, 0]); // misc: HSYNC_POLARITY
    assert_eq!(t.to_vec(), want);
    let d = dtd_timing(1, &mode_1080p()).unwrap();
    let mut want = Vec::new();
    for v in [1920u16, 280, 1080, 45, 88, 44, 4, 5] {
        want.extend_from_slice(&v.to_le_bytes());
    }
    want.extend_from_slice(&[0x02, 0x00, 0, 0, 1, 0, 0, 0]);
    assert_eq!(d.to_vec(), want);
    let i = Mode {
        flags: flags::INTERLACE | flags::NVSYNC | flags::DBLSCAN | flags::CSYNC,
        ..mode_1080p()
    };
    let misc = u16::from_le_bytes([
        dtd_timing(0, &i).unwrap()[16],
        dtd_timing(0, &i).unwrap()[17],
    ]);
    assert_eq!(misc, 0x80 | 0x04 | 0x100 | 0x40);
    assert_eq!(
        set_crtc_timing(
            0,
            &Mode {
                htotal: 70_000,
                ..mode_1080p()
            }
        ),
        Err(ArgsError::OutOfRange)
    );
}

#[test]
fn small_crtc_tables() {
    assert_eq!(enable_crtc(2, true), [2, 1, 0, 0]);
    assert_eq!(blank_crtc(2, true), [2, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(blank_crtc(2, false), [2, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(crtc_lock(3, true), [3, 1, 0, 0]);
    assert_eq!(powergate(4, false), [4, 0, 0, 0]);
}

fn pclk(mode: u8, bpc: u8) -> PixelClockArgs {
    PixelClockArgs {
        crtc: 1,
        pll_id: 1,
        encoder_id: 0x1E,
        encoder_mode: mode,
        clock_khz: 241_500,
        dividers: PllDividers {
            dot_clock: 24150,
            fb_div: 80,
            frac_fb_div: 5,
            ref_div: 3,
            post_div: 3,
        },
        bpc,
    }
}

#[test]
fn set_pixel_clock_v6_and_v5() {
    let v6 = pixel_clock(6, &pclk(encoder_mode::DVI, 8)).unwrap();
    // ulDispEngClkFreq = crtc << 24 | clock / 10; frac * 100000 = 500000.
    assert_eq!(
        v6,
        vec![0x56, 0x5E, 0x00, 0x01, 80, 0, 3, 3, 1, 0x1E, 2, 0x00, 0x20, 0xA1, 0x07, 0x00]
    );
    let hdmi10 = pixel_clock(6, &pclk(encoder_mode::HDMI, 10)).unwrap();
    assert_eq!(hdmi10[11], 0x04, "PIXEL_CLOCK_V6_MISC_HDMI_30BPP_V6");
    let hdmi12 = pixel_clock(6, &pclk(encoder_mode::HDMI, 12)).unwrap();
    assert_eq!(hdmi12[11], 0x08, "PIXEL_CLOCK_V6_MISC_HDMI_36BPP_V6");
    let v5 = pixel_clock(5, &pclk(encoder_mode::HDMI, 10)).unwrap();
    assert_eq!(
        v5,
        vec![1, 0, 0x56, 0x5E, 80, 0, 3, 3, 1, 0x1E, 3, 0x08, 0x20, 0xA1, 0x07, 0x00]
    );
    assert_eq!(
        pixel_clock(7, &pclk(2, 8)),
        Err(ArgsError::UnsupportedRevision(7))
    );
}

fn dig(mode: u8) -> DigSetup {
    DigSetup {
        encoder_id: 0x1E,
        dig_encoder: 2,
        link_b: false,
        coherent: true,
        dfp: true,
        mode,
        pixel_clock_khz: 148_500,
        dual_link: false,
        dp_lanes: 4,
        dp_clock_khz: 270_000,
        dp_extclk: false,
        hpd: Some(0),
        bpc: 8,
        connector_object_id: 0x13,
        pll_id: 1,
    }
}

#[test]
fn dig_encoder_v4() {
    let e = dig_encoder(4, &dig(encoder_mode::DP), encoder_action::SETUP).unwrap();
    assert_eq!(e, vec![0x02, 0x3A, 0x21, 0x0F, 0, 4, 2, 1]);
    let dvi = DigSetup {
        dig_encoder: 0,
        hpd: None,
        ..dig(encoder_mode::DVI)
    };
    let e = dig_encoder(4, &dvi, encoder_action::SETUP).unwrap();
    assert_eq!(e, vec![0x02, 0x3A, 0x00, 0x0F, 2, 4, 2, 0]);
    let dl = DigSetup {
        dual_link: true,
        ..dvi
    };
    assert_eq!(dig_encoder(4, &dl, encoder_action::SETUP).unwrap()[5], 8);
    let panel = dig_encoder(4, &dig(encoder_mode::DP), encoder_action::SETUP_PANEL_MODE).unwrap();
    assert_eq!(panel[4], 0, "ucPanelMode replaces the encoder mode");
    assert_eq!(
        dig_encoder(1, &dvi, 0),
        Err(ArgsError::UnsupportedRevision(1))
    );
}

#[test]
fn dig_transmitter_v4() {
    let s = DigSetup {
        dig_encoder: 1,
        link_b: true,
        encoder_id: 0x20,
        ..dig(encoder_mode::DVI)
    };
    let t = dig_transmitter(4, &s, tx_action::ENABLE, 0, 0).unwrap();
    assert_eq!(t, vec![0x02, 0x3A, 0x5E, 1, 4, 0, 0, 0]);
    let t = dig_transmitter(4, &dig(encoder_mode::DP), tx_action::ENABLE, 0, 0).unwrap();
    // DP: link clock / 10, coherent, DCPLL reference, UNIPHY (sel 0), DIG2 -> even.
    assert_eq!(t, vec![0x78, 0x69, 0x22, 1, 4, 0, 0, 0]);
    let t = dig_transmitter(4, &dig(encoder_mode::DP), tx_action::INIT, 0, 0).unwrap();
    assert_eq!(&t[..2], &[0x13, 0x00]);
    let t = dig_transmitter(4, &dig(encoder_mode::DP), tx_action::SETUP_VSEMPH, 2, 0x09).unwrap();
    assert_eq!(&t[..2], &[2, 0x09]);
    let dl = DigSetup {
        dual_link: true,
        pixel_clock_khz: 268_500,
        ..s
    };
    let t = dig_transmitter(4, &dl, tx_action::ENABLE, 0, 0).unwrap();
    assert_eq!(
        (u16::from_le_bytes([t[0], t[1]]), t[2] & 1, t[4]),
        (13425, 1, 8)
    );
}

#[test]
fn dig_transmitter_v5() {
    let t = dig_transmitter(5, &dig(encoder_mode::DP), tx_action::ENABLE, 0, 0x0A).unwrap();
    // symclk, phy A, action, lanes, conn id, dig mode, config, encoder sel, lane set
    let cfg = (1 << 1) | (1 << 2) | (1 << 4);
    assert_eq!(
        t,
        vec![0x78, 0x69, 0, 1, 4, 0x13, 0, cfg, 1 << 2, 0x0A, 0, 0]
    );
    let s = DigSetup {
        link_b: true,
        encoder_id: 0x21,
        hpd: None,
        ..dig(encoder_mode::HDMI)
    };
    let t = dig_transmitter(5, &s, tx_action::ENABLE, 0, 0).unwrap();
    assert_eq!(
        (t[2], t[6], t[7]),
        (5, encoder_mode::HDMI, (1 << 1) | (1 << 2))
    );
    let ext = DigSetup {
        dp_extclk: true,
        ..dig(encoder_mode::DP)
    };
    assert_eq!(
        dig_transmitter(5, &ext, tx_action::ENABLE, 0, 0).unwrap()[7] & 0x0C,
        3 << 2
    );
    assert_eq!(
        dig_transmitter(6, &ext, 0, 0, 0),
        Err(ArgsError::UnsupportedRevision(6))
    );
}
