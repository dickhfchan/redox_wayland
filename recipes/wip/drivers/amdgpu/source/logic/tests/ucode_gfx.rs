//! GFX (PFP / ME / CE) and RLC firmware headers: amdgpu_ucode.h
//! gfx_firmware_header_v1_0 and rlc_firmware_header_v1_0, as
//! gfx_v6_0_cp_gfx_load_microcode and gfx_v6_0_rlc_resume read them.
//! Synthetic images laid out like the real Pitcairn blobs (header 44 / 52
//! bytes, ucode at 256), with made-up ucode words.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::ucode::{
    GfxFirmware, RlcFirmware, UcodeError, GFX_HEADER_V1_0_BYTES, RLC_HEADER_V1_0_BYTES,
};

const UCODE_OFF: usize = 256;

fn put(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// A v1.0 image: common header, `extra` dwords after it, ucode at 256.
fn image(header_bytes: usize, extra: &[u32], words: &[u32]) -> Vec<u8> {
    let total = UCODE_OFF + words.len() * 4;
    let mut img = vec![0u8; total];
    put(&mut img, 0, total as u32);
    put(&mut img, 4, header_bytes as u32);
    put(&mut img, 8, 1); // header version 1.0
    put(&mut img, 12, 6); // IP 6.0
    put(&mut img, 16, 0x54); // ucode_version
    put(&mut img, 20, (words.len() * 4) as u32);
    put(&mut img, 24, UCODE_OFF as u32);
    put(&mut img, 28, 0x3CD3_22F6); // crc32, not checked
    for (i, &v) in extra.iter().enumerate() {
        put(&mut img, 32 + 4 * i, v);
    }
    for (i, &w) in words.iter().enumerate() {
        put(&mut img, UCODE_OFF + 4 * i, w);
    }
    img
}

fn gfx(words: &[u32]) -> Vec<u8> {
    image(GFX_HEADER_V1_0_BYTES, &[0x1D, 0, 0], words)
}

fn rlc(words: &[u32]) -> Vec<u8> {
    image(RLC_HEADER_V1_0_BYTES, &[0x1, 0, 0, 0x17C, 0], words)
}

#[test]
fn gfx_header_and_ucode_as_the_cp_loads_them() {
    let img = gfx(&[0x1111_0000, 0x2222_0001, 0x3333_0002]);
    let fw = GfxFirmware::parse(&img).unwrap();
    assert_eq!(fw.header().ucode_version, 0x54);
    assert_eq!(fw.feature_version(), 0x1D);
    assert_eq!(fw.jump_table(), (0, 0));
    assert_eq!(
        fw.ucode_words().collect::<Vec<_>>(),
        [0x1111_0000, 0x2222_0001, 0x3333_0002]
    );
    assert_eq!(fw.ucode_dwords(), 3);
}

#[test]
fn rlc_header_and_ucode() {
    let img = rlc(&[7, 8]);
    let fw = RlcFirmware::parse(&img).unwrap();
    assert_eq!(fw.feature_version(), 1);
    assert_eq!(fw.avail_scratch_ram_locations(), 0x17C);
    assert_eq!(fw.ucode_words().collect::<Vec<_>>(), [7, 8]);
}

#[test]
fn a_header_too_small_for_its_kind_is_refused() {
    // A GFX-sized header is too short to be an RLC v1.0 header.
    let img = image(GFX_HEADER_V1_0_BYTES, &[0x1D, 0, 0], &[1]);
    assert_eq!(
        RlcFirmware::parse(&img).unwrap_err(),
        UcodeError::BadHeaderSize(GFX_HEADER_V1_0_BYTES as u32)
    );
    let img = image(40, &[0x1D, 0], &[1]);
    assert_eq!(
        GfxFirmware::parse(&img).unwrap_err(),
        UcodeError::BadHeaderSize(40)
    );
}

#[test]
fn untrusted_sizes_and_offsets_are_checked() {
    let mut img = gfx(&[1, 2, 3, 4]);
    put(&mut img, 20, 4 * 5); // ucode runs past the end
    assert!(matches!(
        GfxFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
    let mut img = gfx(&[1, 2]);
    put(&mut img, 20, 6); // not whole dwords
    assert!(matches!(
        GfxFirmware::parse(&img),
        Err(UcodeError::Unaligned { .. })
    ));
    let mut img = gfx(&[1, 2]);
    put(&mut img, 24, 16); // ucode inside the header
    assert!(matches!(
        GfxFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
    let mut img = gfx(&[1]);
    put(&mut img, 20, 0);
    assert_eq!(GfxFirmware::parse(&img).unwrap_err(), UcodeError::NoUcode);
    let mut img = gfx(&[1]);
    put(&mut img, 8, 2); // header v2.0
    assert_eq!(
        GfxFirmware::parse(&img).unwrap_err(),
        UcodeError::UnsupportedVersion { major: 2, minor: 0 }
    );
    let mut img = gfx(&[1]);
    img.push(0); // file longer than size_bytes
    assert!(matches!(
        GfxFirmware::parse(&img),
        Err(UcodeError::SizeMismatch { .. })
    ));
}

#[test]
fn a_jump_table_outside_the_ucode_is_refused() {
    // jt_offset / jt_size are dwords into the ucode array
    let img = image(GFX_HEADER_V1_0_BYTES, &[0x1D, 2, 2], &[1, 2, 3, 4]);
    assert_eq!(GfxFirmware::parse(&img).unwrap().jump_table(), (2, 2));
    let img = image(GFX_HEADER_V1_0_BYTES, &[0x1D, 3, 2], &[1, 2, 3, 4]);
    assert!(matches!(
        GfxFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
}

/// The installed Pitcairn blobs, when this machine has them.
#[test]
fn real_pitcairn_blobs_parse_if_present() {
    for name in ["pfp", "me", "ce"] {
        let path = format!("/usr/lib/firmware/amdgpu/pitcairn_{name}.bin");
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let fw = GfxFirmware::parse(&data).unwrap();
        assert_eq!(fw.ucode_dwords(), 8576 / 4, "{path}");
    }
    if let Ok(data) = std::fs::read("/usr/lib/firmware/amdgpu/pitcairn_rlc.bin") {
        let fw = RlcFirmware::parse(&data).unwrap();
        assert_eq!(fw.ucode_dwords(), 8192 / 4);
    }
}
