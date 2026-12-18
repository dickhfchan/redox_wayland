//! PPLL divider search (M1): `amdgpu_pll_compute` with DCE6 limits.
//!
//! Expected dividers were worked out from the Linux algorithm by hand (an
//! independent re-implementation in a scratch script), for a 27 MHz
//! reference and amdgpu_atombios_get_clock_info's PPLL defaults with a
//! 648 .. 1200 MHz VCO.
use amdgpu_logic::display::pll::{compute, flag, PllDividers, PllError, PllLimits};

fn limits() -> PllLimits {
    PllLimits {
        reference_freq: 2700,
        pll_out_min: 64_800,
        pll_out_max: 120_000,
        lcd_pll_out_min: 64_800,
        lcd_pll_out_max: 120_000,
        ..PllLimits::dce6_defaults()
    }
}

fn div(dot: u32, fb: u32, frac: u32, r: u32, p: u32) -> PllDividers {
    PllDividers {
        dot_clock: dot,
        fb_div: fb,
        frac_fb_div: frac,
        ref_div: r,
        post_div: p,
    }
}

#[test]
fn dce6_defaults_match_amdgpu_atombios() {
    let d = PllLimits::dce6_defaults();
    assert_eq!((d.min_post_div, d.max_post_div), (2, 0x7f));
    assert_eq!((d.min_ref_div, d.max_ref_div), (2, 0x3ff));
    assert_eq!((d.min_feedback_div, d.max_feedback_div), (4, 0xfff));
    assert_eq!((d.min_frac_feedback_div, d.max_frac_feedback_div), (0, 9));
}

#[test]
fn common_clocks_with_fractional_feedback() {
    let f = flag::USE_FRAC_FB_DIV;
    // 27 MHz * 69 / (2 * 37) = 25.176 MHz
    assert_eq!(compute(&limits(), 25_175, f), Ok(div(2517, 69, 0, 2, 37)));
    // 27 * 88 / (2 * 16) = 74.25
    assert_eq!(compute(&limits(), 74_250, f), Ok(div(7425, 88, 0, 2, 16)));
    // 27 * 88 / (2 * 8) = 148.5
    assert_eq!(compute(&limits(), 148_500, f), Ok(div(14850, 88, 0, 2, 8)));
    // 27 * 80.5 / (3 * 3) = 241.5
    assert_eq!(compute(&limits(), 241_500, f), Ok(div(24150, 80, 5, 3, 3)));
    // 27 * 62.6 / (2 * 13) = 65.008
    assert_eq!(compute(&limits(), 65_000, f), Ok(div(6500, 62, 6, 2, 13)));
}

#[test]
fn integer_feedback_without_the_frac_flag() {
    assert_eq!(compute(&limits(), 241_500, 0), Ok(div(24150, 161, 0, 6, 3)));
    assert_eq!(compute(&limits(), 65_000, 0), Ok(div(6496, 77, 0, 2, 16)));
}

#[test]
fn forced_reference_and_post_dividers() {
    // AdjustDisplayPll v1.3 may return ucRefDiv / ucPostDiv.
    let l = PllLimits {
        reference_div: 4,
        post_div: 6,
        ..limits()
    };
    let f = flag::USE_FRAC_FB_DIV | flag::USE_REF_DIV | flag::USE_POST_DIV;
    let d = compute(&l, 148_500, f).unwrap();
    assert_eq!((d.ref_div, d.post_div), (4, 6));
    assert_eq!(d, div(14850, 132, 0, 4, 6));
}

#[test]
fn lcd_vco_range_and_prefer_min_m() {
    let l = PllLimits {
        lcd_pll_out_min: 90_000,
        ..limits()
    };
    let d = compute(&l, 74_250, flag::USE_FRAC_FB_DIV | flag::IS_LCD).unwrap();
    assert_eq!(d.dot_clock, 7425);
    assert!(u64::from(d.post_div) * 74_250 >= 900_000);
    let d = compute(
        &limits(),
        74_250,
        flag::USE_FRAC_FB_DIV | flag::PREFER_MINM_OVER_MAXP,
    );
    assert_eq!(d.map(|d| d.dot_clock), Ok(7425));
}

#[test]
fn rejects_unusable_input() {
    let f = flag::USE_FRAC_FB_DIV;
    assert_eq!(compute(&limits(), 0, f), Err(PllError::ZeroClock));
    let l = PllLimits {
        reference_freq: 0,
        ..limits()
    };
    assert_eq!(compute(&l, 148_500, f), Err(PllError::BadLimits));
    // VCO range that no post divider can reach.
    let l = PllLimits {
        pll_out_min: 120_000,
        pll_out_max: 64_800,
        ..limits()
    };
    assert_eq!(compute(&l, 148_500, f), Err(PllError::NoPostDivider));
    let l = PllLimits {
        min_post_div: 0,
        ..limits()
    };
    assert_eq!(compute(&l, 148_500, f), Err(PllError::BadLimits));
    let l = PllLimits {
        post_div: 0,
        ..limits()
    };
    assert_eq!(
        compute(&l, 148_500, f | flag::USE_POST_DIV),
        Err(PllError::BadLimits)
    );
}

#[test]
fn never_panics_on_extreme_values() {
    let flags = [
        0,
        flag::USE_FRAC_FB_DIV,
        flag::USE_FRAC_FB_DIV | flag::USE_REF_DIV,
    ];
    for freq in [1, 10, 25_175, 600_000, u32::MAX] {
        for f in flags {
            for l in [
                limits(),
                PllLimits {
                    reference_freq: u32::MAX,
                    ..limits()
                },
                PllLimits {
                    pll_out_max: u32::MAX,
                    max_post_div: u32::MAX,
                    ..limits()
                },
            ] {
                if let Ok(d) = compute(&l, freq, f) {
                    assert!(d.ref_div > 0 && d.post_div > 0);
                }
            }
        }
    }
}
