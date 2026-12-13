//! amdgpu firmware headers (amdgpu_ucode.h: common_firmware_header +
//! mc_firmware_header_v1_0) and the MC microcode load sequence of
//! gmc_v6_0_mc_load_microcode. All images are synthetic: laid out by hand
//! from the header structs, with made-up register pairs and ucode words.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gmc::mc_ucode::{
    mc_firmware_name, mc_is_running, mc_load_steps, MC_SEQ_IO_DEBUG_DATA, MC_SEQ_IO_DEBUG_INDEX,
    MC_SEQ_SUP_CNTL, MC_SEQ_SUP_PGM, MC_SEQ_TRAIN_WAKEUP_CNTL, TRAIN_DONE_D0, TRAIN_DONE_D1,
};
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::step::{OnTimeout, Poll, RegStep, USEC_TIMEOUT};
use amdgpu_logic::ucode::{CommonHeader, McFirmware, UcodeError, MC_HEADER_V1_0_BYTES};
use amdgpu_logic::RegWrite;

const IO_DEBUG_OFFSET: usize = 0x40;

fn put(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

/// An MC v1.0 image: header, `pairs` io_debug (index, data) pairs at 0x40,
/// then `words` ucode dwords.
fn mc_image(pairs: &[(u32, u32)], words: &[u32]) -> Vec<u8> {
    let io_bytes = pairs.len() * 8;
    let ucode_off = IO_DEBUG_OFFSET + io_bytes;
    let total = ucode_off + words.len() * 4;
    let mut img = vec![0u8; total];
    put(&mut img, 0, total as u32); // size_bytes
    put(&mut img, 4, MC_HEADER_V1_0_BYTES as u32); // header_size_bytes
    put16(&mut img, 8, 1); // header_version_major
    put16(&mut img, 10, 0); // header_version_minor
    put16(&mut img, 12, 6); // ip_version_major
    put16(&mut img, 14, 0); // ip_version_minor
    put(&mut img, 16, 0x00A4_7500); // ucode_version
    put(&mut img, 20, (words.len() * 4) as u32); // ucode_size_bytes
    put(&mut img, 24, ucode_off as u32); // ucode_array_offset_bytes
    put(&mut img, 28, 0xDEAD_BEEF); // crc32 (not checked, like Linux)
    put(&mut img, 32, io_bytes as u32); // io_debug_size_bytes
    put(&mut img, 36, IO_DEBUG_OFFSET as u32); // io_debug_array_offset_bytes
    for (i, (idx, data)) in pairs.iter().enumerate() {
        put(&mut img, IO_DEBUG_OFFSET + i * 8, *idx);
        put(&mut img, IO_DEBUG_OFFSET + i * 8 + 4, *data);
    }
    for (i, w) in words.iter().enumerate() {
        put(&mut img, ucode_off + i * 4, *w);
    }
    img
}

fn sample() -> Vec<u8> {
    mc_image(
        &[(0x9F, 0x0000_0001), (0xA0, 0x1234_5678)],
        &[0x1111_1111, 0x2222_2222, 0x3333_3333],
    )
}

#[test]
fn common_header_fields_are_little_endian() {
    let img = sample();
    let h = CommonHeader::parse(&img).unwrap();
    assert_eq!(h.size_bytes as usize, img.len());
    assert_eq!(h.header_size_bytes, 40);
    assert_eq!((h.header_version_major, h.header_version_minor), (1, 0));
    assert_eq!((h.ip_version_major, h.ip_version_minor), (6, 0));
    assert_eq!(h.ucode_version, 0x00A4_7500);
    assert_eq!(h.ucode_size_bytes, 12);
    assert_eq!(h.ucode_array_offset_bytes, 0x50);
    assert_eq!(h.crc32, 0xDEAD_BEEF);
}

#[test]
fn mc_firmware_yields_pairs_and_words_in_order() {
    let img = sample();
    let fw = McFirmware::parse(&img).unwrap();
    assert_eq!(fw.io_debug_pairs().count(), 2);
    assert_eq!(
        fw.io_debug_pairs().collect::<Vec<_>>(),
        [(0x9F, 1), (0xA0, 0x1234_5678)]
    );
    assert_eq!(
        fw.ucode_words().collect::<Vec<_>>(),
        [0x1111_1111, 0x2222_2222, 0x3333_3333]
    );
    assert_eq!(fw.header().ucode_version, 0x00A4_7500);
}

#[test]
fn file_size_must_match_size_bytes() {
    // amdgpu_ucode_validate: fw->size == size_bytes.
    let mut img = sample();
    img.push(0);
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::SizeMismatch { .. })
    ));
    let img = sample();
    assert!(matches!(
        McFirmware::parse(&img[..img.len() - 4]),
        Err(UcodeError::SizeMismatch { .. })
    ));
}

#[test]
fn short_or_empty_images_are_rejected() {
    for len in [0, 4, 31, 39] {
        let img = vec![0u8; len];
        assert!(McFirmware::parse(&img).is_err(), "len {len}");
    }
    // A valid common header but no room for the MC part.
    let mut img = vec![0u8; 32];
    put(&mut img, 0, 32);
    put(&mut img, 4, 32);
    put16(&mut img, 8, 1);
    assert!(CommonHeader::parse(&img).is_ok());
    assert!(McFirmware::parse(&img).is_err());
}

#[test]
fn only_header_version_1_0_is_accepted() {
    for (major, minor) in [(2, 0), (1, 1), (0, 0)] {
        let mut img = sample();
        put16(&mut img, 8, major);
        put16(&mut img, 10, minor);
        assert_eq!(
            McFirmware::parse(&img).err(),
            Some(UcodeError::UnsupportedVersion { major, minor })
        );
    }
}

#[test]
fn header_size_must_cover_the_mc_header_and_fit() {
    let mut img = sample();
    put(&mut img, 4, 36);
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::BadHeaderSize(36))
    ));
    let mut img = sample();
    let past_end = img.len() as u32 + 1;
    put(&mut img, 4, past_end);
    assert!(McFirmware::parse(&img).is_err());
}

#[test]
fn arrays_must_lie_inside_the_image() {
    let mut img = sample();
    put(&mut img, 24, 0xFFFF_FFF0); // ucode offset far away
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
    let mut img = sample();
    put(&mut img, 20, 0xFFFF_FFFC); // ucode size wraps
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
    let mut img = sample();
    put(&mut img, 32, 0x1000); // io_debug runs past the end
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
}

#[test]
fn arrays_may_not_overlap_the_header() {
    let mut img = sample();
    put(&mut img, 36, 8); // io_debug inside the header
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::OutOfBounds { .. })
    ));
}

#[test]
fn sizes_must_be_whole_dwords_and_pairs() {
    let mut img = sample();
    put(&mut img, 20, 10);
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::Unaligned { .. })
    ));
    let mut img = sample();
    put(&mut img, 32, 12); // 1.5 pairs: Linux would floor, we refuse
    assert!(matches!(
        McFirmware::parse(&img),
        Err(UcodeError::Unaligned { .. })
    ));
}

#[test]
fn empty_ucode_is_rejected() {
    let img = mc_image(&[(1, 2)], &[]);
    assert_eq!(McFirmware::parse(&img).err(), Some(UcodeError::NoUcode));
}

#[test]
fn no_io_debug_pairs_is_fine() {
    let img = mc_image(&[], &[7]);
    let fw = McFirmware::parse(&img).unwrap();
    assert_eq!(fw.io_debug_pairs().count(), 0);
    assert_eq!(fw.ucode_words().collect::<Vec<_>>(), [7]);
}

#[test]
fn firmware_name_follows_gmc_v6_0_init_microcode() {
    // MC_SEQ_MISC0[31:24] == 0x58 selects si58_mc.bin for every SI chip.
    assert_eq!(
        mc_firmware_name(Chip::Pitcairn, 0x5000_0000),
        "pitcairn_mc.bin"
    );
    assert_eq!(mc_firmware_name(Chip::Pitcairn, 0x58FF_FFFF), "si58_mc.bin");
    assert_eq!(mc_firmware_name(Chip::Pitcairn, 0x5800_0000), "si58_mc.bin");
    assert_eq!(
        mc_firmware_name(Chip::Pitcairn, 0x5900_0000),
        "pitcairn_mc.bin"
    );
    assert_eq!(mc_firmware_name(Chip::Tahiti, 0), "tahiti_mc.bin");
    assert_eq!(mc_firmware_name(Chip::Verde, 0), "verde_mc.bin");
    assert_eq!(mc_firmware_name(Chip::Oland, 0), "oland_mc.bin");
    assert_eq!(mc_firmware_name(Chip::Hainan, 0x5812_3456), "si58_mc.bin");
}

#[test]
fn register_numbers_match_gmc_6_0_d_h() {
    assert_eq!(MC_SEQ_SUP_CNTL, 0x0A32);
    assert_eq!(MC_SEQ_SUP_PGM, 0x0A33);
    assert_eq!(MC_SEQ_TRAIN_WAKEUP_CNTL, 0x0A3A);
    assert_eq!(MC_SEQ_IO_DEBUG_INDEX, 0x0A91);
    assert_eq!(MC_SEQ_IO_DEBUG_DATA, 0x0A92);
    assert_eq!(TRAIN_DONE_D0, 0x4000_0000);
    assert_eq!(TRAIN_DONE_D1, 0x8000_0000);
}

#[test]
fn running_sequencer_loads_nothing() {
    let img = sample();
    let fw = McFirmware::parse(&img).unwrap();
    assert!(mc_is_running(0x1));
    assert!(mc_is_running(0xFFFF_FFFF));
    assert!(!mc_is_running(0xFFFF_FFFE));
    assert_eq!(mc_load_steps(&fw, 0x0000_0001), None);
}

fn wr(reg: u32, value: u32) -> RegStep {
    RegStep::Write(RegWrite::new(reg, value))
}

#[test]
fn load_sequence_matches_gmc_v6_0_mc_load_microcode() {
    let img = sample();
    let fw = McFirmware::parse(&img).unwrap();
    let steps = mc_load_steps(&fw, 0x0000_0000).unwrap();
    let train = |mask| {
        RegStep::Poll(Poll {
            reg: MC_SEQ_TRAIN_WAKEUP_CNTL,
            mask,
            value: mask,
            timeout_us: USEC_TIMEOUT,
            // Linux ignores a training timeout; so does the sequence.
            on_timeout: OnTimeout::Warn,
        })
    };
    let expected = vec![
        wr(0x0A32, 0x8),  // reset the engine
        wr(0x0A32, 0x10), // and make it writable
        wr(0x0A91, 0x9F),
        wr(0x0A92, 0x1),
        wr(0x0A91, 0xA0),
        wr(0x0A92, 0x1234_5678),
        wr(0x0A33, 0x1111_1111),
        wr(0x0A33, 0x2222_2222),
        wr(0x0A33, 0x3333_3333),
        wr(0x0A32, 0x8),
        wr(0x0A32, 0x4),
        wr(0x0A32, 0x1), // run
        train(TRAIN_DONE_D0),
        train(TRAIN_DONE_D1),
    ];
    assert_eq!(steps, expected);
}

#[test]
fn load_sequence_length_scales_with_the_image() {
    let pairs: Vec<(u32, u32)> = (0..36).map(|i| (i, !i)).collect();
    let words: Vec<u32> = (0..7775).collect();
    let img = mc_image(&pairs, &words);
    let fw = McFirmware::parse(&img).unwrap();
    let steps = mc_load_steps(&fw, 0).unwrap();
    assert_eq!(steps.len(), 2 + 36 * 2 + 7775 + 3 + 2);
    assert_eq!(steps[2 + 72], wr(MC_SEQ_SUP_PGM, 0));
    assert_eq!(steps[2 + 72 + 7774], wr(MC_SEQ_SUP_PGM, 7774));
}

#[test]
fn hostile_headers_never_panic() {
    // Every 4-byte field set to a family of extreme values.
    let base = sample();
    for field in (0..40).step_by(4) {
        for v in [0, 1, 3, 4, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF, 40, 41] {
            let mut img = base.clone();
            put(&mut img, field, v);
            if let Ok(fw) = McFirmware::parse(&img) {
                let _ = mc_load_steps(&fw, 0);
            }
        }
    }
}
