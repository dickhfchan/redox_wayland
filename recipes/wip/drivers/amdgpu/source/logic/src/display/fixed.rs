//! drm_fixed.h's 20.12 fixed point (`fixed20_12`), with its u32
//! truncation, so watermark values match Linux bit for bit.
//!
//! Same semantics as the kernel macros: `dfixed_const` shifts in u32 (and
//! so wraps for values >= 2^20), `dfixed_mul` rounds and truncates to u32,
//! `dfixed_div` rounds. Division by zero gives 0 instead of trapping.

/// `dfixed_const(a)`.
pub(crate) fn fx(a: u32) -> u32 {
    a.wrapping_shl(12)
}

/// `dfixed_mul(a, b)`.
pub(crate) fn mul(a: u32, b: u32) -> u32 {
    ((u64::from(a) * u64::from(b) + 2048) >> 12) as u32
}

/// `dfixed_div(a, b)`.
pub(crate) fn div(a: u32, b: u32) -> u32 {
    if b == 0 {
        return 0;
    }
    let t = (u64::from(a) << 13) / u64::from(b);
    t.div_ceil(2) as u32
}

/// `dfixed_trunc(a)`.
pub(crate) fn trunc(a: u32) -> u32 {
    a >> 12
}
