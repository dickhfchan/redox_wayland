//! Display modes (M1): validation against DCE6 limits, CVT reduced
//! blanking, the DMT 640x480 fallback and the EDID-driven mode choice.
#![allow(clippy::indexing_slicing)]
#[path = "common/display_edid.rs"]
mod fixture;

use amdgpu_logic::display::edid::Edid;
use amdgpu_logic::display::limits::{
    digital_max_clock_khz, dp_max_pixel_clock_khz, is_dual_link, validate, ModeError, ModeLimits,
};
use amdgpu_logic::display::mode::{cvt_reduced, dmt_640x480_60, flags, Mode};
use fixture::{edid, fix_checksum};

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

fn dce6(max_khz: u32) -> ModeLimits {
    ModeLimits {
        max_pixel_clock_khz: max_khz,
        line_buffer_pixels: 4096 * 2,
    }
}

#[test]
fn cvt_rb_1080p_matches_the_vesa_table() {
    let m = cvt_reduced(1920, 1080, 60).unwrap();
    assert_eq!(m.clock, 138_500);
    assert_eq!(
        (m.hdisplay, m.hsync_start, m.hsync_end, m.htotal),
        (1920, 1968, 2000, 2080)
    );
    assert_eq!(
        (m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal),
        (1080, 1083, 1088, 1111)
    );
    assert_eq!(m.flags, flags::PHSYNC | flags::NVSYNC);
}

#[test]
fn cvt_rb_other_aspects() {
    // 1920x1200 (16:10, vsync 6): 154.00 MHz, vtotal 1235.
    let m = cvt_reduced(1920, 1200, 60).unwrap();
    assert_eq!(
        (m.clock, m.vtotal, m.vsync_end - m.vsync_start),
        (154_000, 1235, 6)
    );
    // 1280x1024 (5:4, vsync 7): 91.00 MHz, 1440 x 1054.
    let m = cvt_reduced(1280, 1024, 60).unwrap();
    assert_eq!(
        (m.clock, m.htotal, m.vtotal, m.vsync_end - m.vsync_start),
        (91_000, 1440, 1054, 7)
    );
    // 1024x768 (4:3, vsync 4): 56.00 MHz, 1184 x 790.
    let m = cvt_reduced(1024, 768, 60).unwrap();
    assert_eq!(
        (m.clock, m.htotal, m.vtotal, m.vsync_end - m.vsync_start),
        (56_000, 1184, 790, 4)
    );
    // 2560x1440 (16:9): 241.50 MHz, 2720 x 1481.
    let m = cvt_reduced(2560, 1440, 60).unwrap();
    assert_eq!((m.clock, m.htotal, m.vtotal), (241_500, 2720, 1481));
}

#[test]
fn cvt_rb_rounds_width_down_and_rejects_nonsense() {
    assert_eq!(cvt_reduced(1366, 768, 60).unwrap().hdisplay, 1360);
    assert_eq!(cvt_reduced(0, 768, 60), None);
    assert_eq!(cvt_reduced(1024, 0, 60), None);
    assert_eq!(cvt_reduced(1024, 768, 0), None);
    // Refresh so high that the 460 us blanking does not fit in a frame.
    assert_eq!(cvt_reduced(1024, 768, 2200), None);
    assert_eq!(cvt_reduced(u32::MAX, u32::MAX, u32::MAX), None);
}

#[test]
fn dmt_640x480_is_the_vga_mode() {
    let m = dmt_640x480_60();
    assert_eq!(m.clock, 25_175);
    assert_eq!((m.htotal, m.vtotal), (800, 525));
    assert_eq!(m.flags, flags::NHSYNC | flags::NVSYNC);
    assert_eq!(m.refresh_hz(), 60);
}

#[test]
fn validation_accepts_a_good_mode() {
    assert_eq!(validate(&mode_1080p(), &dce6(400_000)), Ok(()));
}

#[test]
fn validation_rejects_each_limit() {
    let lim = dce6(400_000);
    assert_eq!(
        validate(
            &Mode {
                clock: 0,
                ..mode_1080p()
            },
            &lim
        ),
        Err(ModeError::ClockZero)
    );
    assert_eq!(
        validate(&mode_1080p(), &dce6(148_499)),
        Err(ModeError::ClockHigh)
    );
    let wide = Mode {
        hdisplay: 4100,
        hsync_start: 4200,
        hsync_end: 4300,
        htotal: 4400,
        ..mode_1080p()
    };
    assert_eq!(validate(&wide, &lim), Err(ModeError::TooWide));
    let whole = ModeLimits {
        line_buffer_pixels: 8192 * 2,
        ..lim
    };
    assert_eq!(validate(&wide, &whole), Ok(()));
    let long = Mode {
        htotal: 8193,
        ..mode_1080p()
    };
    assert_eq!(validate(&long, &lim), Err(ModeError::HTotalTooLarge));
    let tall = Mode {
        vtotal: 8193,
        ..mode_1080p()
    };
    assert_eq!(validate(&tall, &lim), Err(ModeError::VTotalTooLarge));
    let bad = Mode {
        hsync_start: 1900,
        ..mode_1080p()
    };
    assert_eq!(validate(&bad, &lim), Err(ModeError::BadTiming));
    let bad = Mode {
        vsync_end: 1200,
        ..mode_1080p()
    };
    assert_eq!(validate(&bad, &lim), Err(ModeError::BadTiming));
    let i = Mode {
        flags: flags::INTERLACE,
        ..mode_1080p()
    };
    assert_eq!(validate(&i, &lim), Err(ModeError::Unsupported));
    let d = Mode {
        flags: flags::DBLSCAN,
        ..mode_1080p()
    };
    assert_eq!(validate(&d, &lim), Err(ModeError::Unsupported));
}

#[test]
fn limits_from_firmware_and_connector() {
    // usMaxPixelClock is in 10 kHz; the connector limit wins when lower.
    let l = ModeLimits::dce6(40_000, Some(165_000), true);
    assert_eq!(
        (l.max_pixel_clock_khz, l.line_buffer_pixels),
        (165_000, 8192)
    );
    let l = ModeLimits::dce6(40_000, None, false);
    assert_eq!(
        (l.max_pixel_clock_khz, l.line_buffer_pixels),
        (400_000, 16384)
    );
}

#[test]
fn connector_clock_limits() {
    // amdgpu_connector_dvi_mode_valid, CONNECTOR_OBJECT_ID_* numbering.
    assert_eq!(digital_max_clock_khz(0x01, false), Some(165_000)); // SL DVI-I
    assert_eq!(digital_max_clock_khz(0x04, false), Some(330_000)); // DL DVI-D
    assert_eq!(digital_max_clock_khz(0x0C, false), Some(297_000)); // HDMI A
    assert_eq!(digital_max_clock_khz(0x03, true), Some(297_000)); // HDMI sink
    assert_eq!(digital_max_clock_khz(0x13, false), None); // not DVI/HDMI
                                                          // DP: link rate x lanes x 8 / bpp.
    assert_eq!(dp_max_pixel_clock_khz(270_000, 4, 24), 360_000);
    assert_eq!(dp_max_pixel_clock_khz(162_000, 1, 24), 54_000);
    assert_eq!(dp_max_pixel_clock_khz(270_000, 4, 0), 0);
    // amdgpu_dig_monitor_is_duallink for DVI.
    assert!(!is_dual_link(165_000, false));
    assert!(is_dual_link(165_001, false));
    assert!(!is_dual_link(297_000, true));
}

#[test]
fn edid_choice_prefers_the_detailed_timing() {
    let e = Edid::parse(&edid()).unwrap();
    let lim = dce6(400_000);
    assert_eq!(e.choose_mode(&lim), mode_1080p());
}

#[test]
fn edid_choice_falls_back_to_the_largest_listed_size() {
    let mut raw = edid();
    raw[54..72].copy_from_slice(&[0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    fix_checksum(&mut raw);
    let e = Edid::parse(&raw).unwrap();
    // 1680x1050 is the largest standard timing: CVT-RB 119 MHz.
    let m = e.choose_mode(&dce6(400_000));
    assert_eq!((m.hdisplay, m.vdisplay, m.clock), (1680, 1050, 119_000));
    // With a tight clock limit the next one that fits is chosen.
    let m = e.choose_mode(&dce6(100_000));
    assert_eq!((m.hdisplay, m.vdisplay), (1280, 1024));
    // Nothing fits: DMT 640x480.
    assert_eq!(e.choose_mode(&dce6(30_000)), dmt_640x480_60());
}

#[test]
fn edid_range_limit_caps_the_choice() {
    let mut raw = edid();
    raw[54..72].copy_from_slice(&[0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    raw[81] = 10; // 100 MHz max pixel clock in the range descriptor
    fix_checksum(&mut raw);
    let m = Edid::parse(&raw).unwrap().choose_mode(&dce6(400_000));
    assert_eq!((m.hdisplay, m.vdisplay), (1280, 1024));
}
