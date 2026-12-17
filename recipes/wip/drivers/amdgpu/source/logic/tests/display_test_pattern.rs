//! The M1b test pattern.
use amdgpu_logic::display::test_pattern::{pixel, size_bytes, BARS, BORDER};

#[test]
fn border_bars_ramp() {
    let (w, h) = (1920, 1080);
    for (x, y) in [
        (0, 0),
        (1, 500),
        (1919, 3),
        (1918, 700),
        (900, 0),
        (900, 1079),
        (5, 1078),
    ] {
        assert_eq!(pixel(x, y, w, h), 0x00FF_FFFF, "({x},{y})");
    }
    for (i, &c) in BARS.iter().enumerate() {
        let x = 240 * i as u32 + 120;
        assert_eq!(pixel(x, 300, w, h), c);
    }
    assert_eq!(pixel(240, 300, w, h), BARS[1]);
    assert_eq!(pixel(239, 300, w, h), BARS[0]);
    // ramp: grey, rising left to right
    assert_eq!(pixel(BORDER, 900, w, h), 0);
    assert_eq!(pixel(15, 900, w, h), 0x0002_0202);
    assert_eq!(pixel(960, 900, w, h), 0x0080_8080);
    assert_eq!(pixel(1917, 900, w, h), 0x00FF_FFFF);
    assert_eq!(pixel(960, 719, w, h), BARS[4]);
    assert_eq!(pixel(960, 720, w, h), 0x0080_8080);
}

#[test]
fn degenerate_and_size() {
    assert_eq!(pixel(0, 0, 0, 10), 0);
    assert_eq!(pixel(0, 0, 10, 0), 0);
    assert_eq!(pixel(2, 2, 3, 3), 0x00FF_FFFF);
    assert_eq!(size_bytes(1920, 1080), Some(8_294_400));
    assert_eq!(size_bytes(u32::MAX, u32::MAX), None);
}
