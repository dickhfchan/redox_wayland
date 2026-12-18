//! ATOM VBIOS image and ROM header parsing (M0).
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{AtomSignature, VbiosImage};
use amdgpu_logic::ParseError;
use common::*;

#[test]
fn parses_valid_image_header() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).expect("valid image");
    let h = img.rom_header();
    assert_eq!(h.offset, ROM_HEADER_OFFSET);
    assert_eq!(h.signature, AtomSignature::Atom);
    assert_eq!(h.header.structure_size, 36);
    assert_eq!(h.subsystem_vendor_id, 0x106b);
    assert_eq!(h.subsystem_id, 0x012b);
    assert_eq!(h.master_command_table, MASTER_CMD_OFFSET as u16);
    assert_eq!(h.master_data_table, MASTER_DATA_OFFSET as u16);
}

#[test]
fn accepts_reversed_mota_signature() {
    let mut bytes = vbios();
    bytes[ROM_HEADER_OFFSET + 4..ROM_HEADER_OFFSET + 8].copy_from_slice(b"MOTA");
    let img = VbiosImage::parse(&bytes).expect("MOTA is accepted like Linux");
    assert_eq!(img.rom_header().signature, AtomSignature::Mota);
}

#[test]
fn rejects_short_buffer() {
    let bytes = vbios();
    let err = VbiosImage::parse(&bytes[..0x40]).unwrap_err();
    assert!(matches!(err, ParseError::TooShort { .. }), "{err:?}");
    assert!(VbiosImage::parse(&[]).is_err());
}

#[test]
fn rejects_missing_55aa() {
    let mut bytes = vbios();
    bytes[1] = 0x00;
    assert_eq!(
        VbiosImage::parse(&bytes).unwrap_err(),
        ParseError::BadRomSignature
    );
}

#[test]
fn rejects_zero_header_pointer() {
    let mut bytes = vbios();
    put_u16(&mut bytes, 0x48, 0);
    assert_eq!(
        VbiosImage::parse(&bytes).unwrap_err(),
        ParseError::NoAtomHeader
    );
}

#[test]
fn rejects_header_pointer_past_end() {
    let mut bytes = vbios();
    put_u16(&mut bytes, 0x48, 0xfff0);
    let err = VbiosImage::parse(&bytes).unwrap_err();
    assert!(matches!(err, ParseError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn rejects_header_truncated_by_image_end() {
    let mut bytes = vbios();
    // The signature fits but the 36-byte header does not.
    let at = IMAGE_SIZE - 10;
    put_u16(&mut bytes, 0x48, at as u16);
    bytes[at + 4..at + 8].copy_from_slice(b"ATOM");
    let err = VbiosImage::parse(&bytes).unwrap_err();
    assert!(matches!(err, ParseError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn rejects_non_atom_signature() {
    let mut bytes = vbios();
    bytes[ROM_HEADER_OFFSET + 4..ROM_HEADER_OFFSET + 8].copy_from_slice(b"NOPE");
    assert_eq!(
        VbiosImage::parse(&bytes).unwrap_err(),
        ParseError::BadAtomSignature
    );
}

#[test]
fn reports_declared_size_and_checksum() {
    let mut bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    assert_eq!(img.declared_size(), IMAGE_SIZE);
    assert!(img.checksum_ok());
    bytes[0x800] ^= 0xff;
    assert!(!VbiosImage::parse(&bytes).unwrap().checksum_ok());
}

#[test]
fn checksum_fails_when_declared_size_exceeds_buffer() {
    let mut bytes = vbios();
    bytes[2] = 0xff; // claims ~128 KiB
    let img = VbiosImage::parse(&bytes).unwrap();
    assert_eq!(img.declared_size(), 0xff * 512);
    assert!(!img.checksum_ok());
}

#[test]
fn reads_pci_ids_from_pcir() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    assert_eq!(img.pci_ids(), Some((0x1002, 0x6810)));
}

#[test]
fn pci_ids_absent_when_pcir_is_bad() {
    let mut bytes = vbios();
    bytes[PCIR_OFFSET] = b'X';
    assert_eq!(VbiosImage::parse(&bytes).unwrap().pci_ids(), None);
    put_u16(&mut bytes, 0x18, 0xfffe);
    assert_eq!(VbiosImage::parse(&bytes).unwrap().pci_ids(), None);
}
