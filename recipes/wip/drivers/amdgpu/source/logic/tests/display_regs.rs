//! DCE6 register programming for one CRTC (M1): graphics surface, line
//! buffer split, watermarks and CRTC blank/enable, as `RegWrite` lists.
//!
//! Watermark values were worked out by hand from dce_v6_0.c's fixed20_12
//! arithmetic (an independent scratch re-implementation, overflow included).
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::bandwidth::{
    compute_watermarks, dram_channels, line_buffer_writes, watermark_writes, WatermarkError,
    WatermarkParams, Watermarks,
};
use amdgpu_logic::display::crtc::{
    blank_write, crtc_offset, disable_crtc_writes, grph_enable_write, pflip_irq_write,
    vblank_irq_write, vga_render_disable_write,
};
use amdgpu_logic::display::surface::{
    page_flip_writes, set_base_writes, PixelFormat, SetBaseReads, Surface, SurfaceError,
};
use amdgpu_logic::display::tiling::Tiling;
use amdgpu_logic::RegWrite;

fn w(reg: u32, value: u32) -> RegWrite {
    RegWrite::new(reg, value)
}

fn surface() -> Surface {
    Surface {
        address: 0xF4_0010_0000,
        format: PixelFormat::Xrgb8888,
        width: 1920,
        height: 1080,
        pitch: 7680,
        tiling: Tiling::LINEAR,
    }
}

#[test]
fn crtc_offsets_match_sid_h() {
    let got: Vec<_> = (0..6).map(|c| crtc_offset(c).unwrap()).collect();
    assert_eq!(got, vec![0, 0x300, 0x2600, 0x2900, 0x2C00, 0x2F00]);
    assert_eq!(crtc_offset(6), None);
}

#[test]
fn set_base_like_dce_v6_0_crtc_do_set_base() {
    let reads = SetBaseReads {
        vga_control: 0x0000_0101,
        lut_10bit_bypass: 0x0001_0100,
    };
    let got = set_base_writes(1, &surface(), (0, 0), (1920, 1080), reads).unwrap();
    let o = 0x300;
    assert_eq!(
        got,
        vec![
            w(0x00CE, 0x0000_0100), // D2VGA_CONTROL: VGA off
            w(0x1A12 + o, 0),       // GRPH_FLIP_CONTROL: flip in vblank
            w(0x1A07 + o, 0xF4),
            w(0x1A08 + o, 0xF4),
            w(0x1A04 + o, 0x0010_0000),
            w(0x1A05 + o, 0x0010_0000),
            w(0x1A01 + o, 0x2),         // GRPH_CONTROL: 32 bpp ARGB8888, linear
            w(0x1A03 + o, 0),           // GRPH_SWAP_CNTL
            w(0x1A02 + o, 0x0001_0000), // LUT bypass off, other bits kept
            w(0x1A09 + o, 0),
            w(0x1A0A + o, 0),
            w(0x1A0B + o, 0),
            w(0x1A0C + o, 0),
            w(0x1A0D + o, 1920),
            w(0x1A0E + o, 1080),
            w(0x1A06 + o, 1920), // pitch in pixels
            w(0x1A00 + o, 1),    // GRPH_ENABLE
            w(0x1AC1 + o, 1080), // DESKTOP_HEIGHT
            w(0x1B5C + o, 0),    // VIEWPORT_START
            w(0x1B5D + o, (1920 << 16) | 1080),
            w(0x1BBE + o, 0), // MASTER_UPDATE_MODE
        ]
    );
}

#[test]
fn set_base_formats_viewport_rounding_and_lut_bypass() {
    let reads = SetBaseReads {
        vga_control: 0,
        lut_10bit_bypass: 0,
    };
    let s = Surface {
        format: PixelFormat::Xrgb2101010,
        ..surface()
    };
    let got = set_base_writes(0, &s, (7, 5), (1366, 767), reads).unwrap();
    assert!(got.contains(&w(0x1A01, 0x102)), "32 bpp, ARGB2101010");
    assert!(got.contains(&w(0x1A02, 0x100)), "10-bit LUT bypass");
    assert!(got.contains(&w(0x1B5C, (4 << 16) | 4)), "x &= ~3, y &= ~1");
    assert!(
        got.contains(&w(0x1B5D, (1366 << 16) | 768)),
        "height rounded up to even"
    );
    let s = Surface {
        format: PixelFormat::Xbgr8888,
        ..surface()
    };
    let got = set_base_writes(0, &s, (0, 0), (1920, 1080), reads).unwrap();
    assert!(
        got.contains(&w(0x1A03, (2 << 4) | (2 << 8))),
        "red/blue crossbar swap"
    );
    let s = Surface {
        format: PixelFormat::Rgb565,
        pitch: 3840,
        tiling: Tiling::LINEAR,
        ..surface()
    };
    let got = set_base_writes(0, &s, (0, 0), (1920, 1080), reads).unwrap();
    assert!(got.contains(&w(0x1A01, 0x101)) && got.contains(&w(0x1A06, 1920)));
}

#[test]
fn set_base_rejects_bad_surfaces() {
    let r = SetBaseReads {
        vga_control: 0,
        lut_10bit_bypass: 0,
    };
    let set = |s: &Surface| set_base_writes(0, s, (0, 0), (1920, 1080), r);
    assert_eq!(
        set(&Surface {
            address: 0x80,
            ..surface()
        }),
        Err(SurfaceError::Misaligned)
    );
    assert_eq!(
        set(&Surface {
            address: 1 << 40,
            ..surface()
        }),
        Err(SurfaceError::AddressTooHigh)
    );
    assert_eq!(
        set(&Surface {
            pitch: 7681,
            tiling: Tiling::LINEAR,
            ..surface()
        }),
        Err(SurfaceError::BadPitch)
    );
    assert_eq!(
        set(&Surface {
            pitch: 4000,
            tiling: Tiling::LINEAR,
            ..surface()
        }),
        Err(SurfaceError::BadPitch)
    );
    assert_eq!(
        set(&Surface {
            width: 0,
            ..surface()
        }),
        Err(SurfaceError::BadSize)
    );
    assert_eq!(
        set(&Surface {
            height: 1000,
            ..surface()
        }),
        Err(SurfaceError::ViewportOutside)
    );
    assert_eq!(
        set_base_writes(6, &surface(), (0, 0), (1920, 1080), r),
        Err(SurfaceError::BadCrtc)
    );
}

#[test]
fn page_flip_like_dce_v6_0_page_flip() {
    let got = page_flip_writes(2, &surface(), false).unwrap();
    let o = 0x2600;
    assert_eq!(
        got,
        vec![
            w(0x1A12 + o, 0),
            w(0x1A06 + o, 1920),
            w(0x1A07 + o, 0xF4),
            w(0x1A04 + o, 0x0010_0000)
        ]
    );
    assert_eq!(
        page_flip_writes(2, &surface(), true).unwrap()[0],
        w(0x1A12 + o, 1)
    );
}

#[test]
fn line_buffer_split() {
    let (got, lb) = line_buffer_writes(0, true, true).unwrap();
    assert_eq!((got, lb), (vec![w(0x1AC3, 0), w(0x0328, 1)], 4096 * 2));
    let (got, lb) = line_buffer_writes(3, true, false).unwrap();
    assert_eq!(
        (got, lb),
        (vec![w(0x1AC3 + 0x2900, 2 << 20), w(0x0340, 2)], 8192 * 2)
    );
    let (got, lb) = line_buffer_writes(5, false, true).unwrap();
    assert_eq!((got, lb), (vec![w(0x1AC3 + 0x2F00, 0), w(0x0350, 0)], 0));
    assert!(line_buffer_writes(6, true, true).is_none());
}

#[test]
fn dram_channel_decode() {
    let got: Vec<_> = (0..10u32).map(|n| dram_channels(n << 12)).collect();
    assert_eq!(got, vec![1, 2, 4, 8, 3, 6, 10, 12, 16, 1]);
}

fn params(lb: u32, heads: u32, ch: u32, high: (u32, u32), low: (u32, u32)) -> WatermarkParams {
    WatermarkParams {
        clock_khz: 148_500,
        hdisplay: 1920,
        htotal: 2200,
        interlaced: false,
        lb_size: lb,
        num_heads: heads,
        dram_channels: ch,
        high_mclk: high.0,
        high_sclk: high.1,
        low_mclk: low.0,
        low_sclk: low.1,
    }
}

#[test]
fn watermarks_for_1080p() {
    let wm = compute_watermarks(&params(8192, 1, 8, (120_000, 86_000), (15_000, 30_000))).unwrap();
    assert_eq!(
        wm,
        Watermarks {
            latency_a: 17762,
            latency_b: 17788,
            line_time: 14814,
            priority_a_cnt: 33,
            priority_b_cnt: 34,
            lb_vblank_lead_lines: 5,
        }
    );
    // Starved memory clock: latency saturates and priority is forced high.
    let wm = compute_watermarks(&params(8192, 2, 1, (15_000, 30_000), (15_000, 30_000))).unwrap();
    assert_eq!((wm.latency_a, wm.latency_b), (65535, 65535));
    assert_eq!(
        (wm.priority_a_cnt, wm.priority_b_cnt),
        ((1 << 20) | 18, (1 << 20) | 18)
    );
}

#[test]
fn watermarks_reject_zero_inputs() {
    let p = params(8192, 1, 8, (120_000, 86_000), (15_000, 30_000));
    assert_eq!(
        compute_watermarks(&WatermarkParams { clock_khz: 0, ..p }),
        Err(WatermarkError::ZeroInput)
    );
    assert_eq!(
        compute_watermarks(&WatermarkParams { num_heads: 0, ..p }),
        Err(WatermarkError::ZeroInput)
    );
    assert_eq!(
        compute_watermarks(&WatermarkParams { low_sclk: 0, ..p }),
        Err(WatermarkError::ZeroInput)
    );
    assert_eq!(
        compute_watermarks(&WatermarkParams { hdisplay: 0, ..p }),
        Err(WatermarkError::ZeroInput)
    );
}

#[test]
fn watermark_register_sequence() {
    let wm = Watermarks {
        latency_a: 17762,
        latency_b: 17788,
        line_time: 14814,
        priority_a_cnt: 33,
        priority_b_cnt: 34,
        lb_vblank_lead_lines: 5,
    };
    let o = 0x300;
    assert_eq!(
        watermark_writes(1, &wm, 0x0003_0005).unwrap(),
        vec![
            w(0x1B32 + o, 0x0001_0005),
            w(0x1B33 + o, 17762 | (14814 << 16)),
            w(0x1B32 + o, 0x0002_0005),
            w(0x1B33 + o, 17788 | (14814 << 16)),
            w(0x1B32 + o, 0x0003_0005),
            w(0x1AC6 + o, 33),
            w(0x1AC7 + o, 34),
        ]
    );
    let off = Watermarks::disabled();
    assert_eq!(
        (off.priority_a_cnt, off.priority_b_cnt, off.line_time),
        (1 << 16, 1 << 16, 0)
    );
}

#[test]
fn crtc_enable_blank_and_irq_masks() {
    let o = 0x2900;
    assert_eq!(
        disable_crtc_writes(3, 0x0101_0001).unwrap(),
        vec![
            w(0x1BB5 + o, 1),
            w(0x1B9C + o, 0x0101_0000),
            w(0x1BB5 + o, 0)
        ]
    );
    assert!(
        disable_crtc_writes(3, 0x0101_0000).unwrap().is_empty(),
        "already off"
    );
    assert_eq!(
        blank_write(3, true, 0x0001_0000),
        Some(w(0x1B9D + o, 0x0001_0100))
    );
    assert_eq!(
        blank_write(3, false, 0x0001_0100),
        Some(w(0x1B9D + o, 0x0001_0000))
    );
    assert_eq!(grph_enable_write(3, false), Some(w(0x1A00 + o, 0)));
    assert_eq!(
        vga_render_disable_write(0x0003_0001),
        w(0x00C0, 0x0000_0001)
    );
    assert_eq!(vblank_irq_write(3, true, 0x10), Some(w(0x1AD0 + o, 0x11)));
    assert_eq!(vblank_irq_write(3, false, 0x11), Some(w(0x1AD0 + o, 0x10)));
    assert_eq!(pflip_irq_write(3, true, 0x100), Some(w(0x1A17 + o, 0x101)));
    assert_eq!(blank_write(7, true, 0), None);
}
