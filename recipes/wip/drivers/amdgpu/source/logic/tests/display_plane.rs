//! M1c2: scanout of tiled buffers (GRPH_CONTROL from a BO's tiling
//! flags) and the hardware cursor, as dce_v6_0.c programs them.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::cursor::{hide_writes, show_writes, CursorError, CursorImage};
use amdgpu_logic::display::kms::{plane_action, PlaneAction};
use amdgpu_logic::display::surface::{
    page_flip_writes, set_base_writes, PixelFormat, SetBaseReads, Surface,
};
use amdgpu_logic::display::tiling::Tiling;
use amdgpu_logic::RegWrite;

fn w(reg: u32, value: u32) -> RegWrite {
    RegWrite::new(reg, value)
}

/// AMDGPU_TILING_SET fields (amdgpu_drm.h).
fn flags(array: u64, pipe: u64, split: u64, bankw: u64, bankh: u64, mta: u64, banks: u64) -> u64 {
    array | pipe << 4 | split << 9 | bankw << 15 | bankh << 17 | mta << 19 | banks << 21
}

#[test]
fn linear_buffers_have_no_tiling_bits() {
    assert_eq!(Tiling::from_flags(0), Some(Tiling::LINEAR));
    assert_eq!(Tiling::LINEAR.grph_control(), 0);
    assert!(Tiling::LINEAR.is_linear());
    // ARRAY_LINEAR_ALIGNED scans out as linear; the pipe config is kept
    let t = Tiling::from_flags(flags(1, 4, 0, 0, 0, 0, 0)).unwrap();
    assert_eq!(t.grph_control(), 4 << 24);
    assert!(t.is_linear());
}

#[test]
fn tiling_flags_to_grph_control() {
    // radeonsi's scanout surface on Pitcairn: 2D thin, P4_8x16, micro
    // tile mode (bits 12..14) is not the CRTC's business
    let f = flags(4, 4, 2, 0, 1, 1, 3) | 1 << 12;
    let t = Tiling::from_flags(f).unwrap();
    assert_eq!(
        t.grph_control(),
        3 << 2 | 1 << 11 | 2 << 13 | 1 << 18 | 4 << 20 | 4 << 24
    );
    assert_eq!(t.grph_control(), 0x0444_480C);
    assert!(!t.is_linear());
    // 1D thin: the array mode and the pipe config only
    let t = Tiling::from_flags(flags(2, 4, 2, 1, 1, 1, 3)).unwrap();
    assert_eq!(t.grph_control(), 2 << 20 | 4 << 24);
}

#[test]
fn tiling_modes_a_crtc_cannot_scan_out() {
    // thick, 3D and PRT modes: Linux would show them as linear garbage
    for array in [3, 5, 6, 7, 8, 13, 15] {
        assert_eq!(Tiling::from_flags(flags(array, 4, 0, 0, 0, 0, 0)), None);
    }
}

fn surface(address: u64, tiling: Tiling) -> Surface {
    Surface {
        address,
        format: PixelFormat::Xrgb8888,
        width: 3840,
        height: 2160,
        pitch: 15_360,
        tiling,
    }
}

#[test]
fn set_base_programs_the_tiling() {
    let t = Tiling::from_flags(flags(4, 4, 2, 0, 1, 1, 3)).unwrap();
    let reads = SetBaseReads {
        vga_control: 0,
        lut_10bit_bypass: 0,
    };
    let got = set_base_writes(0, &surface(0xF4_0100_0000, t), (0, 0), (3840, 2160), reads).unwrap();
    // 32 bpp ARGB8888 plus the tiling fields
    assert!(got.contains(&w(0x1A01, 0x0444_480C | 2)));
    let lin = surface(0xF4_0100_0000, Tiling::LINEAR);
    let got = set_base_writes(0, &lin, (0, 0), (3840, 2160), reads).unwrap();
    assert!(got.contains(&w(0x1A01, 2)));
}

#[test]
fn a_flip_keeps_the_tiling_so_another_tiling_is_a_set_base() {
    let t = Tiling::from_flags(flags(4, 4, 2, 0, 1, 1, 3)).unwrap();
    let dumb = surface(0xF4_0100_0000, Tiling::LINEAR);
    let gpu = surface(0xF4_0400_0000, t);
    let gpu2 = surface(0xF4_0800_0000, t);
    assert_eq!(plane_action(false, Some(&dumb), &gpu), PlaneAction::SetBase);
    assert_eq!(plane_action(false, Some(&gpu), &dumb), PlaneAction::SetBase);
    assert_eq!(plane_action(false, Some(&gpu), &gpu2), PlaneAction::Flip);
    assert_eq!(plane_action(false, Some(&gpu), &gpu), PlaneAction::Nothing);
    // dce_v6_0_page_flip does not write GRPH_CONTROL
    let flip = page_flip_writes(0, &gpu2, false).unwrap();
    assert!(flip.iter().all(|x| x.reg != 0x1A01));
}

const IMG: CursorImage = CursorImage {
    address: 0xF4_0021_1000,
    width: 64,
    height: 64,
};
/// CURSOR_24_8_PRE_MULT, CURSOR_URGENT_1_2.
const CONTROL: u32 = 2 << 8 | 4 << 24;

#[test]
fn cursor_show_like_dce_v6_0_crtc_cursor_set2() {
    // CRTC 5 (offset 0x2F00); CUR_UPDATE read back with another bit set
    let o = 0x2F00;
    let got = show_writes(5, 0x0100_0000, &IMG, (100, 200)).unwrap();
    assert_eq!(
        got,
        vec![
            w(0x1A6E + o, 0x0101_0000),     // CUR_UPDATE: lock
            w(0x1A6A + o, 100 << 16 | 200), // CUR_POSITION
            w(0x1A6B + o, 0),               // CUR_HOT_SPOT
            w(0x1A68 + o, 63 << 16 | 63),   // CUR_SIZE
            w(0x1A69 + o, 0xF4),            // CUR_SURFACE_ADDRESS_HIGH
            w(0x1A67 + o, 0x0021_1000),     // CUR_SURFACE_ADDRESS
            w(0x1A66 + o, CONTROL | 1),     // CUR_CONTROL: enabled
            w(0x1A6E + o, 0x0100_0000),     // CUR_UPDATE: unlock
        ]
    );
}

#[test]
fn cursor_partly_off_the_top_left() {
    // dce_v6_0_cursor_move_locked: the origin moves into the image
    let got = show_writes(0, 0, &IMG, (-10, -70)).unwrap();
    assert_eq!(got[1], w(0x1A6A, 0));
    assert_eq!(got[2], w(0x1A6B, 10 << 16 | 63));
    // far right and bottom: the position fields are 14 bits
    let got = show_writes(0, 0, &IMG, (100_000, 20_000)).unwrap();
    assert_eq!(got[1], w(0x1A6A, 0x3FFF << 16 | 0x3FFF));
    // a smaller image
    let small = CursorImage {
        width: 32,
        height: 16,
        ..IMG
    };
    let got = show_writes(0, 0, &small, (0, 0)).unwrap();
    assert_eq!(got[3], w(0x1A68, 31 << 16 | 15));
}

#[test]
fn cursor_hide_and_refusals() {
    assert_eq!(hide_writes(1), Some(vec![w(0x1A66 + 0x300, CONTROL)]));
    assert_eq!(hide_writes(6), None);
    let bad = |img: CursorImage| show_writes(0, 0, &img, (0, 0)).unwrap_err();
    assert_eq!(
        show_writes(6, 0, &IMG, (0, 0)).unwrap_err(),
        CursorError::BadCrtc
    );
    assert_eq!(bad(CursorImage { width: 65, ..IMG }), CursorError::BadSize);
    assert_eq!(bad(CursorImage { height: 0, ..IMG }), CursorError::BadSize);
    assert_eq!(
        bad(CursorImage {
            address: 0xF4_0021_1100,
            ..IMG
        }),
        CursorError::Misaligned
    );
    assert_eq!(
        bad(CursorImage {
            address: 1 << 40,
            ..IMG
        }),
        CursorError::AddressTooHigh
    );
}

#[test]
fn gamma_ramp_like_dce_v6_0_crtc_load_lut() {
    use amdgpu_logic::display::pipe::{gamma_lut_writes, load_lut_writes, lut_entry, reg};
    // 16-bit components to the 10 bits of DC_LUT_30_COLOR
    assert_eq!(
        lut_entry([0xFFFF, 0x8000, 0x0040]),
        0x3FF << 20 | 0x200 << 10 | 1
    );
    assert_eq!(lut_entry([0x003F, 0, 0]), 0);
    // the ramp DRM starts with (i * 0x101) is the identity ramp but for
    // the two bits the identity one leaves at zero
    let linear: Vec<[u16; 3]> = (0..256u16).map(|i| [i << 8; 3]).collect();
    assert_eq!(gamma_lut_writes(2, &linear), load_lut_writes(2));
    // an inverted ramp: only the 256 colour writes differ
    let inverted: Vec<[u16; 3]> = (0..256u16).map(|i| [(255 - i) << 8, 0, i << 8]).collect();
    let got = gamma_lut_writes(0, &inverted).unwrap();
    let base = load_lut_writes(0).unwrap();
    assert_eq!(got.len(), base.len());
    assert_eq!(got[..14], base[..14]);
    assert_eq!(got[14], w(reg::DC_LUT_30_COLOR, 0x3FC << 20));
    assert_eq!(got[14 + 255], w(reg::DC_LUT_30_COLOR, 0x3FC));
    assert_eq!(got[270..], base[270..]);
    // not 256 entries, or no such CRTC
    assert_eq!(gamma_lut_writes(0, &linear[..255]), None);
    assert_eq!(gamma_lut_writes(6, &linear), None);
}

#[test]
fn gamma_blob_is_256_drm_color_luts() {
    use amdgpu_logic::display::kms::gamma_from_blob;
    // struct drm_color_lut: red, green, blue, reserved (u16 each)
    let mut blob = Vec::new();
    for i in 0..256u16 {
        for v in [i, 2 * i, 3 * i, 0xDEAD] {
            blob.extend(v.to_le_bytes());
        }
    }
    let lut = gamma_from_blob(&blob).unwrap();
    assert_eq!(lut.len(), 256);
    assert_eq!(lut[0], [0, 0, 0]);
    assert_eq!(lut[255], [255, 510, 765]);
    assert_eq!(gamma_from_blob(&blob[..2040]), None);
    assert_eq!(gamma_from_blob(&[]), None);
}
