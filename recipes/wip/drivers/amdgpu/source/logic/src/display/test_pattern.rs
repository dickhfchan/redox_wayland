//! The M1b test pattern (XRGB8888): a white 2-pixel border, eight colour
//! bars over the top two thirds, a grey ramp below. Easy to judge by eye:
//! a shifted, cut or mis-scaled image shows at the border, a wrong pitch
//! shears the bars, a wrong format swaps their colours.

/// The bars, left to right: white, yellow, cyan, green, magenta, red,
/// blue, black.
pub const BARS: [u32; 8] = [
    0x00FF_FFFF,
    0x00FF_FF00,
    0x0000_FFFF,
    0x0000_FF00,
    0x00FF_00FF,
    0x00FF_0000,
    0x0000_00FF,
    0x0000_0000,
];
/// Border width in pixels.
pub const BORDER: u32 = 2;
const WHITE: u32 = 0x00FF_FFFF;

/// The pixel at (`x`, `y`) of a `w` x `h` pattern.
pub fn pixel(x: u32, y: u32, w: u32, h: u32) -> u32 {
    if w == 0 || h == 0 {
        return 0;
    }
    if x < BORDER || y < BORDER || x + BORDER >= w || y + BORDER >= h {
        return WHITE;
    }
    if u64::from(y) * 3 < u64::from(h) * 2 {
        let bar = (u64::from(x) * 8 / u64::from(w)) as usize;
        return BARS.get(bar).copied().unwrap_or(0);
    }
    let g = (u64::from(x) * 256 / u64::from(w)).min(255) as u32;
    g << 16 | g << 8 | g
}

/// The bytes the pattern needs at `pitch_px` pixels per line (`None` on
/// overflow).
pub fn size_bytes(pitch_px: u32, h: u32) -> Option<u64> {
    (u64::from(pitch_px) * u64::from(h)).checked_mul(4)
}
