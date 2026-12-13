//! VBIOS identity strings: part number and build date, as Linux logs them
//! ("ATOM BIOS: 113-C4012PA-012") (M0d).
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::VbiosImage;
use common::*;

fn put_str(img: &mut [u8], at: usize, s: &[u8]) {
    img[at..at + s.len()].copy_from_slice(s);
}

#[test]
fn part_number_from_string_table() {
    let mut img = vbios();
    img[0x2F] = 4; // number of strings
    put_u16(&mut img, 0x6E, 0x0A0);
    put_str(&mut img, 0x0A0, b"113-C4012PA-012\0PITCAIRN\0");
    let vb = VbiosImage::parse(&img).unwrap();
    assert_eq!(vb.part_number(), Some("113-C4012PA-012"));
}

#[test]
fn part_number_at_fixed_offset_without_string_table() {
    let mut img = vbios();
    put_str(&mut img, 0x80, b"109-B1234-00\x01junk");
    let vb = VbiosImage::parse(&img).unwrap();
    assert_eq!(vb.part_number(), Some("109-B1234-00"));
}

#[test]
fn part_number_falls_back_to_atombios_prefix() {
    let mut img = vbios();
    put_str(&mut img, 0x3A0, b"ATOMBIOS\0XYZ-1");
    let vb = VbiosImage::parse(&img).unwrap();
    assert_eq!(vb.part_number(), Some("XYZ-1"));
}

#[test]
fn part_number_absent_or_out_of_range_is_none() {
    let img = vbios();
    assert_eq!(VbiosImage::parse(&img).unwrap().part_number(), None);
    let mut img = vbios();
    img[0x2F] = 1;
    put_u16(&mut img, 0x6E, 0xFFF0);
    assert_eq!(VbiosImage::parse(&img).unwrap().part_number(), None);
}

#[test]
fn build_date_is_reordered_like_linux() {
    let mut img = vbios();
    put_str(&mut img, 0x50, b"08/26/16 10:41");
    let vb = VbiosImage::parse(&img).unwrap();
    assert_eq!(vb.build_date().as_deref(), Some("2016/08/26 10:41"));
    let mut img = vbios();
    put_str(&mut img, 0x50, b"\xff8/26/16 10:41");
    assert_eq!(
        VbiosImage::parse(&img).unwrap().build_date(),
        None,
        "non-ASCII"
    );
}
