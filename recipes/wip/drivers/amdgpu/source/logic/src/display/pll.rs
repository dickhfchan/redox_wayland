/*
 * Copyright 2014 Advanced Micro Devices, Inc.
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! Pixel PLL divider search.
//!
//! Ported from Linux amdgpu (MIT, notice above): `amdgpu_pll_compute`,
//! `amdgpu_pll_reduce_ratio` and `amdgpu_pll_get_fb_ref_div`
//! (amdgpu_pll.c, with the SI `ref_div * post_div <= 100` rule), and the
//! PPLL defaults of `amdgpu_atombios_get_clock_info`. The arithmetic is
//! done in u64, so it matches Linux wherever Linux's u32 math does not
//! overflow; untrusted limits that would divide by zero or leave no post
//! divider are errors, and divider limits beyond the hardware fields
//! (post 127, ref 1023, feedback 4095) are rejected to bound the search.

/// `AMDGPU_PLL_*` flags (amdgpu_mode.h).
pub mod flag {
    /// Use `PllLimits::reference_div`.
    pub const USE_REF_DIV: u32 = 1 << 2;
    /// Feedback divider with one decimal digit (DCE6 always sets this).
    pub const USE_FRAC_FB_DIV: u32 = 1 << 10;
    /// TV: prefer the closest lower clock (unused by the search).
    pub const PREFER_CLOSEST_LOWER: u32 = 1 << 11;
    /// Use `PllLimits::post_div`.
    pub const USE_POST_DIV: u32 = 1 << 12;
    /// Use the LCD VCO range.
    pub const IS_LCD: u32 = 1 << 13;
    /// Prefer the smallest post divider on ties.
    pub const PREFER_MINM_OVER_MAXP: u32 = 1 << 14;
}

/// `struct amdgpu_pll`: clocks in 10 kHz units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PllLimits {
    /// Reference (crystal) clock.
    pub reference_freq: u32,
    /// Forced reference divider (with `USE_REF_DIV`).
    pub reference_div: u32,
    /// Forced post divider (with `USE_POST_DIV`).
    pub post_div: u32,
    /// VCO minimum.
    pub pll_out_min: u32,
    /// VCO maximum.
    pub pll_out_max: u32,
    /// VCO minimum for LCD.
    pub lcd_pll_out_min: u32,
    /// VCO maximum for LCD.
    pub lcd_pll_out_max: u32,
    /// PLL input minimum (informational).
    pub pll_in_min: u32,
    /// PLL input maximum (informational).
    pub pll_in_max: u32,
    /// Smallest post divider.
    pub min_post_div: u32,
    /// Largest post divider.
    pub max_post_div: u32,
    /// Smallest reference divider.
    pub min_ref_div: u32,
    /// Largest reference divider.
    pub max_ref_div: u32,
    /// Smallest feedback divider.
    pub min_feedback_div: u32,
    /// Largest feedback divider.
    pub max_feedback_div: u32,
    /// Smallest fractional feedback digit.
    pub min_frac_feedback_div: u32,
    /// Largest fractional feedback digit.
    pub max_frac_feedback_div: u32,
}

impl PllLimits {
    /// The PPLL divider ranges amdgpu sets for every pre-SOC15 ASIC; the
    /// clock fields are zero (fill them from FirmwareInfo).
    pub const fn dce6_defaults() -> Self {
        Self {
            reference_freq: 0,
            reference_div: 0,
            post_div: 0,
            pll_out_min: 0,
            pll_out_max: 0,
            lcd_pll_out_min: 0,
            lcd_pll_out_max: 0,
            pll_in_min: 0,
            pll_in_max: 0,
            min_post_div: 2,
            max_post_div: 0x7f,
            min_ref_div: 2,
            max_ref_div: 0x3ff,
            min_feedback_div: 4,
            max_feedback_div: 0xfff,
            min_frac_feedback_div: 0,
            max_frac_feedback_div: 9,
        }
    }
}

/// The result: `dot_clock = ref * (fb + frac/10) / (ref_div * post_div)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PllDividers {
    /// Resulting pixel clock (10 kHz).
    pub dot_clock: u32,
    /// Feedback divider, integer part.
    pub fb_div: u32,
    /// Feedback divider, tenths.
    pub frac_fb_div: u32,
    /// Reference divider.
    pub ref_div: u32,
    /// Post divider.
    pub post_div: u32,
}

/// Why no dividers were found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PllError {
    /// The requested clock is zero.
    ZeroClock,
    /// The limits are unusable (zero reference, zero dividers, ...).
    BadLimits,
    /// No post divider puts the VCO in range.
    NoPostDivider,
}

fn div_closest(a: u64, b: u64) -> u64 {
    (a + b / 2) / b
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `amdgpu_pll_reduce_ratio`.
fn reduce_ratio(nom: u64, den: u64, nom_min: u64, den_min: u64) -> (u64, u64) {
    let g = gcd(nom, den).max(1);
    let (mut nom, mut den) = (nom / g, den / g);
    if nom < nom_min {
        let t = nom_min.div_ceil(nom.max(1));
        (nom, den) = (nom.saturating_mul(t), den.saturating_mul(t));
    }
    if den < den_min {
        let t = den_min.div_ceil(den.max(1));
        (nom, den) = (nom.saturating_mul(t), den.saturating_mul(t));
    }
    (nom, den)
}

/// `amdgpu_pll_get_fb_ref_div` for SI: (fb_div, ref_div).
fn fb_ref_div(nom: u64, den: u64, post: u64, fb_max: u64, ref_max: u64) -> (u64, u64) {
    let ref_max = (100 / post).min(ref_max);
    let ref_div = div_closest(den, post).clamp(1, ref_max.max(1));
    let fb = div_closest(nom.saturating_mul(ref_div * post), den.max(1));
    if fb > fb_max {
        (
            fb_max,
            div_closest(ref_div.saturating_mul(fb_max), fb).max(1),
        )
    } else {
        (fb, ref_div)
    }
}

struct Search {
    target: u64,
    reference: u64,
    fb_min: u64,
    fb_max: u64,
    ref_min: u64,
    ref_max: u64,
    post_min: u64,
    post_max: u64,
}

fn check(l: &PllLimits, flags: u32) -> Result<(), PllError> {
    let forced_post = flags & flag::USE_POST_DIV != 0;
    let bad = l.reference_freq == 0
        || l.max_post_div > 0x7f
        || l.max_ref_div > 0x3ff
        || l.min_post_div > 0x7f
        || l.min_ref_div > 0x3ff
        || l.min_feedback_div > 0xfff
        || l.max_feedback_div > 0xfff
        || l.max_feedback_div == 0
        || l.max_ref_div == 0
        || (!forced_post && l.min_post_div == 0)
        || (forced_post && (l.post_div == 0 || l.post_div > 0x7f))
        || (flags & flag::USE_REF_DIV != 0 && l.reference_div > 0x3ff);
    if bad {
        Err(PllError::BadLimits)
    } else {
        Ok(())
    }
}

fn search_range(l: &PllLimits, freq: u32, flags: u32) -> Result<Search, PllError> {
    let frac = flags & flag::USE_FRAC_FB_DIV != 0;
    let scale = if frac { 10 } else { 1 };
    let target = if frac {
        u64::from(freq)
    } else {
        u64::from(freq / 10)
    };
    if target == 0 {
        return Err(PllError::ZeroClock);
    }
    let use_ref = flags & flag::USE_REF_DIV != 0;
    let (post_min, post_max) = if flags & flag::USE_POST_DIV != 0 {
        (u64::from(l.post_div), u64::from(l.post_div))
    } else {
        let lcd = flags & flag::IS_LCD != 0;
        let (lo, hi) = if lcd {
            (l.lcd_pll_out_min, l.lcd_pll_out_max)
        } else {
            (l.pll_out_min, l.pll_out_max)
        };
        let (lo, hi) = (u64::from(lo) * scale, u64::from(hi) * scale);
        let min = lo.div_ceil(target).max(u64::from(l.min_post_div));
        let max = (hi / target).min(u64::from(l.max_post_div));
        (min, max)
    };
    if post_min > post_max || post_min == 0 {
        return Err(PllError::NoPostDivider);
    }
    Ok(Search {
        target,
        reference: u64::from(l.reference_freq),
        fb_min: u64::from(l.min_feedback_div) * scale,
        fb_max: u64::from(l.max_feedback_div) * scale,
        ref_min: u64::from(if use_ref {
            l.reference_div
        } else {
            l.min_ref_div
        }),
        ref_max: u64::from(if use_ref && frac {
            l.reference_div
        } else {
            l.max_ref_div
        }),
        post_min,
        post_max,
    })
}

/// The post divider with the smallest error (`amdgpu_pll_compute`'s loop).
fn best_post_div(s: &Search, nom: u64, den: u64, flags: u32) -> u64 {
    let prefer_min = flags & flag::PREFER_MINM_OVER_MAXP != 0;
    let mut best = if prefer_min { s.post_min } else { s.post_max };
    let mut diff_best = u64::MAX;
    for post in s.post_min..=s.post_max {
        let (fb, r) = fb_ref_div(nom, den, post, s.fb_max, s.ref_max);
        let diff = s
            .target
            .abs_diff(s.reference.saturating_mul(fb) / (r * post));
        if diff < diff_best || (diff == diff_best && !prefer_min) {
            best = post;
            diff_best = diff;
        }
    }
    best
}

/// `amdgpu_pll_compute`: dividers for `freq_khz` (the adjusted clock).
pub fn compute(l: &PllLimits, freq_khz: u32, flags: u32) -> Result<PllDividers, PllError> {
    if freq_khz == 0 {
        return Err(PllError::ZeroClock);
    }
    check(l, flags)?;
    let s = search_range(l, freq_khz, flags)?;
    let (nom, den) = reduce_ratio(s.target, s.reference, s.fb_min, s.post_min);
    let post = best_post_div(&s, nom, den, flags);
    let (fb, r) = fb_ref_div(nom, den, post, s.fb_max, s.ref_max);
    let (mut fb, mut r) = reduce_ratio(fb, r, s.fb_min, s.ref_min);
    let frac = flags & flag::USE_FRAC_FB_DIV != 0;
    if frac && fb % 10 != 0 {
        let fb_min = s.fb_min.max((9 - fb % 10) * 20 + 60);
        if fb < fb_min {
            let t = fb_min.div_ceil(fb);
            (fb, r) = (fb.saturating_mul(t), r.saturating_mul(t));
        }
    }
    let (fb_int, fb_frac) = if frac { (fb / 10, fb % 10) } else { (fb, 0) };
    let reference = u128::from(s.reference);
    let num = reference * u128::from(fb_int) * 10 + reference * u128::from(fb_frac);
    let dot = num / (u128::from(r.max(1)) * u128::from(post) * 10);
    let dot = u64::try_from(dot).map_err(|_| PllError::BadLimits)?;
    let to32 = |v: u64| u32::try_from(v).map_err(|_| PllError::BadLimits);
    Ok(PllDividers {
        dot_clock: to32(dot)?,
        fb_div: to32(fb_int)?,
        frac_fb_div: to32(fb_frac)?,
        ref_div: to32(r.max(1))?,
        post_div: to32(post)?,
    })
}
