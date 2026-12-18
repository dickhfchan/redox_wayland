//! Robustness of the M1 parsers against untrusted data: mutated and random
//! EDIDs, mutated VBIOS display tables and random PLL limits never panic,
//! and what they return stays self-consistent.
#![allow(clippy::indexing_slicing)]
#[path = "common/display_edid.rs"]
mod edid_fixture;
#[path = "common/display_rng.rs"]
mod rng;
#[path = "common/display_vbios.rs"]
mod vbios_fixture;

use amdgpu_logic::atom::VbiosImage;
use amdgpu_logic::display::edid::Edid;
use amdgpu_logic::display::limits::{validate, ModeLimits};
use amdgpu_logic::display::pll::{compute, PllLimits};
use amdgpu_logic::display::vbios::{display_clocks, display_paths, has_dce_engine, i2c_buses};
use rng::{iterations, Prng};

fn mutate(rng: &mut Prng, buf: &mut [u8], range: core::ops::Range<usize>, max: u64) {
    for _ in 0..=rng.below(max) {
        let at = range.start + rng.below((range.end - range.start) as u64) as usize;
        buf[at] = if rng.chance(4) { 0xFF } else { rng.byte() };
    }
}

fn check_edid(raw: &[u8]) {
    let Ok(e) = Edid::parse(raw) else { return };
    let lim = ModeLimits {
        max_pixel_clock_khz: 400_000,
        line_buffer_pixels: 8192,
    };
    for m in e.preferred.iter().chain(e.detailed.iter()) {
        assert!(m.hdisplay <= m.hsync_start);
        assert!(m.hsync_start <= m.hsync_end && m.hsync_end <= m.htotal);
        assert!(m.vsync_start <= m.vsync_end && m.vsync_end <= m.vtotal);
        let _ = m.refresh_hz();
    }
    let m = e.choose_mode(&lim);
    assert_eq!(validate(&m, &lim), Ok(()));
}

#[test]
fn edid_mutations_never_panic() {
    let mut rng = Prng(0xED1D_5EED);
    let (mut parsed, mut total) = (0usize, 0usize);
    for i in 0..iterations(20_000) {
        let mut raw = edid_fixture::edid();
        if i % 5 == 0 {
            raw.iter_mut().for_each(|b| *b = rng.byte());
            raw[..8].copy_from_slice(&edid_fixture::HEADER);
        } else {
            mutate(&mut rng, &mut raw, 8..127, 12);
        }
        if !rng.chance(5) {
            edid_fixture::fix_checksum(&mut raw);
        }
        let len = if rng.chance(10) {
            rng.below(140) as usize
        } else {
            128
        };
        raw.resize(len, 0);
        total += 1;
        parsed += usize::from(Edid::parse(&raw).is_ok());
        check_edid(&raw);
    }
    assert!(
        parsed > total / 2,
        "the fuzz should mostly reach the timing decoders"
    );
}

fn check_vbios(img: &[u8]) -> bool {
    let Ok(vb) = VbiosImage::parse(img) else {
        return false;
    };
    let _ = has_dce_engine(&vb);
    let _ = display_clocks(&vb);
    if let Ok(buses) = i2c_buses(&vb) {
        assert!(buses.len() <= 16);
    }
    match display_paths(&vb) {
        Ok(paths) => {
            assert!(paths.len() <= 255);
            for p in &paths {
                assert!(p.encoders.len() <= 16 * 255);
                assert!(p.hpd.is_none_or(|h| h.pin < 6));
            }
            true
        }
        Err(_) => false,
    }
}

#[test]
fn object_info_mutations_never_panic() {
    let mut rng = Prng(0x0B1E_C7AB);
    let obj = vbios_fixture::OBJ;
    let mut ok = 0usize;
    for _ in 0..iterations(20_000) {
        let mut img = vbios_fixture::vbios();
        let region = match rng.below(4) {
            0 => obj..obj + 0x20,
            1 => obj + 0x20..obj + 0x60,
            2 => obj + 0x80..obj + 0x180,
            _ => vbios_fixture::FIRMWARE_INFO..obj + 0x200,
        };
        mutate(&mut rng, &mut img, region, 8);
        if rng.chance(8) {
            let len = rng.below(img.len() as u64) as usize;
            img.truncate(len.max(0x100));
        }
        ok += usize::from(check_vbios(&img));
    }
    assert!(ok > 0);
}

fn r(rng: &mut Prng) -> u32 {
    match rng.below(4) {
        0 => 0,
        1 => rng.below(16) as u32,
        2 => rng.below(200_000) as u32,
        _ => rng.next() as u32,
    }
}

#[test]
fn random_pll_limits_never_panic() {
    let mut rng = Prng(0x0911_D1F5);
    for _ in 0..iterations(20_000) {
        let l = PllLimits {
            reference_freq: r(&mut rng),
            reference_div: r(&mut rng),
            post_div: r(&mut rng),
            pll_out_min: r(&mut rng),
            pll_out_max: r(&mut rng),
            lcd_pll_out_min: r(&mut rng),
            lcd_pll_out_max: r(&mut rng),
            min_post_div: r(&mut rng),
            max_post_div: r(&mut rng),
            min_ref_div: r(&mut rng),
            max_ref_div: r(&mut rng),
            min_feedback_div: r(&mut rng),
            max_feedback_div: r(&mut rng),
            ..PllLimits::dce6_defaults()
        };
        let freq = r(&mut rng);
        let flags = rng.next() as u32;
        if let Ok(d) = compute(&l, freq, flags) {
            assert!(d.ref_div > 0 && d.post_div > 0 && d.frac_fb_div < 10);
        }
    }
}
