//! EDID base-block parsing (M1): header, checksum, identity, preferred
//! detailed timing, established/standard timings and range limits.
#![allow(clippy::indexing_slicing)]
#[path = "common/display_edid.rs"]
mod fixture;

use amdgpu_logic::display::edid::{Edid, EdidError, StdTiming};
use amdgpu_logic::display::mode::flags;
use fixture::{edid, encode_dtd, fix_checksum, Dtd, DTD_1080P, DTD_1440P};

#[test]
fn identity_fields() {
    let e = Edid::parse(&edid()).unwrap();
    assert_eq!(&e.vendor, b"DEL");
    assert_eq!(e.product, 0xA0B1);
    assert_eq!(e.serial, 0x0102_0304);
    assert_eq!((e.version, e.revision), (1, 4));
    assert!(e.digital);
    assert_eq!(e.extension_count, 1);
    assert_eq!(e.name.as_deref(), Some("TEST MON"));
}

#[test]
fn preferred_mode_is_first_detailed_timing() {
    let e = Edid::parse(&edid()).unwrap();
    let m = e.preferred.unwrap();
    assert_eq!(m.clock, 148_500);
    assert_eq!(
        (m.hdisplay, m.hsync_start, m.hsync_end, m.htotal),
        (1920, 2008, 2052, 2200)
    );
    assert_eq!(
        (m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal),
        (1080, 1084, 1089, 1125)
    );
    assert_eq!(m.flags, flags::PHSYNC | flags::PVSYNC);
    assert_eq!(m.refresh_hz(), 60);
    assert_eq!(e.detailed.len(), 1);
}

#[test]
fn sync_polarity_and_12_bit_fields() {
    let mut raw = edid();
    raw[54..72].copy_from_slice(&encode_dtd(&DTD_1440P));
    fix_checksum(&mut raw);
    let m = Edid::parse(&raw).unwrap().preferred.unwrap();
    assert_eq!(m.clock, 241_500);
    assert_eq!(
        (m.hdisplay, m.hsync_start, m.hsync_end, m.htotal),
        (2560, 2608, 2640, 2720)
    );
    assert_eq!(
        (m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal),
        (1440, 1443, 1448, 1481)
    );
    assert_eq!(m.flags, flags::PHSYNC | flags::NVSYNC);
}

#[test]
fn established_and_standard_timings() {
    let e = Edid::parse(&edid()).unwrap();
    let est = |w, h, r| StdTiming {
        hdisplay: w,
        vdisplay: h,
        refresh: r,
        interlaced: false,
    };
    assert_eq!(
        e.established,
        vec![est(640, 480, 60), est(800, 600, 60), est(1024, 768, 60)]
    );
    assert_eq!(e.standard, vec![est(1680, 1050, 60), est(1280, 1024, 60)]);
}

#[test]
fn standard_timing_aspect_codes() {
    let mut raw = edid();
    raw[38..46].copy_from_slice(&[0xD1, 0x40, 0xD1, 0xC0, 0x81, 0x4A, 0x01, 0x01]);
    fix_checksum(&mut raw);
    let e = Edid::parse(&raw).unwrap();
    let got: Vec<_> = e
        .standard
        .iter()
        .map(|t| (t.hdisplay, t.vdisplay, t.refresh))
        .collect();
    // 0xD1 -> (0xD1 + 31) * 8 = 1920; 4:3, 16:9; 0x81 -> 1280 @ 70 Hz 4:3.
    assert_eq!(
        got,
        vec![(1920, 1440, 60), (1920, 1080, 60), (1280, 960, 70)]
    );
}

#[test]
fn edid_1_2_aspect_code_zero_means_1_to_1() {
    let mut raw = edid();
    raw[19] = 2;
    fix_checksum(&mut raw);
    let e = Edid::parse(&raw).unwrap();
    assert_eq!(
        (e.standard[0].hdisplay, e.standard[0].vdisplay),
        (1680, 1680)
    );
}

#[test]
fn range_limits_and_max_pixel_clock() {
    let e = Edid::parse(&edid()).unwrap();
    let r = e.range.unwrap();
    assert_eq!(
        (r.min_v_hz, r.max_v_hz, r.min_h_khz, r.max_h_khz),
        (56, 76, 30, 83)
    );
    assert_eq!(r.max_pixel_clock_khz, Some(170_000));
    assert_eq!(e.max_pixel_clock_khz(), Some(170_000));
}

#[test]
fn rejects_short_bad_header_and_bad_checksum() {
    let raw = edid();
    assert_eq!(Edid::parse(&raw[..127]), Err(EdidError::TooShort));
    let mut bad = raw.clone();
    bad[0] = 1;
    fix_checksum(&mut bad);
    assert_eq!(Edid::parse(&bad), Err(EdidError::BadHeader));
    let mut bad = raw.clone();
    bad[60] ^= 1;
    assert_eq!(Edid::parse(&bad), Err(EdidError::BadChecksum));
}

#[test]
fn extension_blocks_are_ignored_except_their_count() {
    let mut raw = edid();
    raw.extend_from_slice(&[0xAB; 128]); // garbage CEA block: not parsed
    assert_eq!(Edid::parse(&raw).unwrap().extension_count, 1);
}

#[test]
fn bogus_detailed_timings_are_skipped() {
    let mut raw = edid();
    // Tiny (< 64 pixels) and zero-width sync pulses are dropped (drm_edid).
    let tiny = Dtd {
        hactive: 32,
        ..DTD_1080P
    };
    raw[54..72].copy_from_slice(&encode_dtd(&tiny));
    let no_sync = Dtd {
        vsync_w: 0,
        ..DTD_1080P
    };
    raw[90..108].copy_from_slice(&encode_dtd(&no_sync));
    fix_checksum(&mut raw);
    let e = Edid::parse(&raw).unwrap();
    assert_eq!(e.preferred, None);
    assert!(e.detailed.is_empty());
    assert_eq!(e.name, None);
}

#[test]
fn stereo_detailed_timing_is_skipped() {
    let mut raw = edid();
    let stereo = Dtd {
        flags: 0x1E | 0x20,
        ..DTD_1080P
    };
    raw[54..72].copy_from_slice(&encode_dtd(&stereo));
    fix_checksum(&mut raw);
    assert_eq!(Edid::parse(&raw).unwrap().preferred, None);
}

#[test]
fn sync_past_blanking_extends_the_total_like_drm() {
    let mut raw = edid();
    let bad = Dtd {
        hsync_off: 200,
        hsync_w: 100,
        vsync_off: 40,
        vsync_w: 10,
        ..DTD_1080P
    };
    raw[54..72].copy_from_slice(&encode_dtd(&bad));
    fix_checksum(&mut raw);
    let m = Edid::parse(&raw).unwrap().preferred.unwrap();
    assert_eq!((m.hsync_end, m.htotal), (2220, 2221));
    assert_eq!((m.vsync_end, m.vtotal), (1130, 1131));
}

#[test]
fn interlaced_detailed_timing_is_flagged() {
    let mut raw = edid();
    let i = Dtd {
        flags: 0x9E,
        ..DTD_1080P
    };
    raw[54..72].copy_from_slice(&encode_dtd(&i));
    fix_checksum(&mut raw);
    let m = Edid::parse(&raw).unwrap().preferred.unwrap();
    assert_ne!(m.flags & flags::INTERLACE, 0);
}
