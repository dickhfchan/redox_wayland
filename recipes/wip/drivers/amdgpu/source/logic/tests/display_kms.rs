//! What KMS needs from the logic crate: the mode list of a sink, dumb
//! buffer layout, and what a plane update takes.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::edid::{Edid, StdTiming};
use amdgpu_logic::display::kms::{dumb_layout, plane_action, sink_modes, PlaneAction};
use amdgpu_logic::display::limits::ModeLimits;
use amdgpu_logic::display::mode::{flags, Mode};
use amdgpu_logic::display::surface::{PixelFormat, Surface};
use amdgpu_logic::display::tiling::Tiling;

fn mode(clock: u32, h: [u32; 4], v: [u32; 4]) -> Mode {
    Mode {
        clock,
        hdisplay: h[0],
        hsync_start: h[1],
        hsync_end: h[2],
        htotal: h[3],
        vdisplay: v[0],
        vsync_start: v[1],
        vsync_end: v[2],
        vtotal: v[3],
        flags: flags::PHSYNC | flags::PVSYNC,
    }
}

fn uhd(clock: u32) -> Mode {
    mode(clock, [3840, 4016, 4104, 4400], [2160, 2168, 2178, 2250])
}
fn qhd() -> Mode {
    mode(241_500, [2560, 2608, 2640, 2720], [1440, 1443, 1448, 1481])
}
fn fhd() -> Mode {
    mode(138_500, [1920, 1968, 2000, 2080], [1080, 1083, 1088, 1111])
}

/// The Mac Pro's monitor: 4K@60 preferred, the rest in its CEA block.
fn lg() -> (Edid, Vec<Mode>) {
    let std = |h, v| StdTiming {
        hdisplay: h,
        vdisplay: v,
        refresh: 60,
        interlaced: false,
    };
    let edid = Edid {
        preferred: Some(uhd(594_000)),
        detailed: vec![uhd(594_000)],
        standard: vec![std(1920, 1080), std(1024, 768), std(800, 600)],
        ..Edid::default()
    };
    (edid, vec![uhd(297_000), qhd(), fhd()])
}

fn sizes(modes: &[Mode]) -> Vec<(u32, u32, u32)> {
    modes
        .iter()
        .map(|m| (m.hdisplay, m.vdisplay, m.refresh_hz()))
        .collect()
}

#[test]
fn hdmi_sink_modes_largest_first() {
    let (edid, cea) = lg();
    let m = sink_modes(&edid, &cea, &ModeLimits::dce6(40_000, Some(297_000), false));
    // 4K@60 (594 MHz) is over HDMI's 297 MHz; 1080p is listed once
    assert_eq!(
        sizes(&m),
        [
            (3840, 2160, 30),
            (2560, 1440, 60),
            (1920, 1080, 60),
            (1024, 768, 60),
            (800, 600, 60)
        ]
    );
    // the EDID's own timing wins over one made up for a standard timing
    assert_eq!(m[2], fhd());
}

#[test]
fn dvi_limit_drops_the_fast_modes() {
    let (edid, cea) = lg();
    let m = sink_modes(&edid, &cea, &ModeLimits::dce6(40_000, Some(165_000), false));
    assert_eq!(sizes(&m)[0], (1920, 1080, 60));
    assert!(m.iter().all(|m| m.clock <= 165_000));
}

#[test]
fn dp_keeps_the_preferred_mode_first() {
    let (edid, cea) = lg();
    let m = sink_modes(&edid, &cea, &ModeLimits::dce6(60_000, None, false));
    // same size: the faster refresh first
    assert_eq!(sizes(&m)[..2], [(3840, 2160, 60), (3840, 2160, 30)]);
}

#[test]
fn interlaced_and_empty() {
    let mut i = fhd();
    i.flags |= flags::INTERLACE;
    let edid = Edid::default();
    let limits = ModeLimits::dce6(40_000, None, false);
    // nothing usable: the mode every monitor takes
    assert_eq!(sizes(&sink_modes(&edid, &[i], &limits)), [(640, 480, 60)]);
}

#[test]
fn dumb_buffers_are_64_pixel_aligned_pages() {
    // amdgpu_mode_dumb_create: pitch to 64 pixels, size to a page
    assert_eq!(dumb_layout(3840, 2160), Some((15_360, 33_177_600)));
    assert_eq!(dumb_layout(1366, 768), Some((1408 * 4, 4_325_376)));
    assert_eq!(dumb_layout(1, 1), Some((256, 4096)));
    assert_eq!(dumb_layout(0, 10), None);
    assert_eq!(dumb_layout(10, 0), None);
    assert_eq!(dumb_layout(0x8000, 1), None);
    assert_eq!(dumb_layout(64, 0x8000), None);
}

fn surface(address: u64) -> Surface {
    Surface {
        address,
        format: PixelFormat::Xrgb8888,
        width: 3840,
        height: 2160,
        pitch: 15_360,
        tiling: Tiling::LINEAR,
    }
}

#[test]
fn plane_updates() {
    let a = surface(0xF4_0100_0000);
    let b = surface(0xF4_0400_0000);
    // nothing shown yet, or a mode waiting: full modeset
    assert_eq!(plane_action(false, None, &a), PlaneAction::Modeset);
    assert_eq!(plane_action(true, Some(&a), &a), PlaneAction::Modeset);
    // the same buffer again (DIRTYFB: scanout reads VRAM directly)
    assert_eq!(plane_action(false, Some(&a), &a), PlaneAction::Nothing);
    // another buffer of the same layout: flip at vblank
    assert_eq!(plane_action(false, Some(&a), &b), PlaneAction::Flip);
    // another layout: reprogram the surface
    let mut c = b;
    c.pitch = 16_384;
    assert_eq!(plane_action(false, Some(&a), &c), PlaneAction::SetBase);
    let mut d = b;
    d.format = PixelFormat::Xrgb2101010;
    assert_eq!(plane_action(false, Some(&a), &d), PlaneAction::SetBase);
}
