//! ACPI VFCT (the firmware's copy of the VBIOS, used on Macs) (M0).
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::VbiosImage;
use amdgpu_logic::vfct::{find_image, images, PciLocation};
use amdgpu_logic::ParseError;
use common::*;

const GPU0: PciLocation = PciLocation {
    bus: 2,
    device: 0,
    function: 0,
};
const GPU1: PciLocation = PciLocation {
    bus: 6,
    device: 0,
    function: 0,
};

#[test]
fn finds_image_for_each_gpu() {
    let table = vfct(&mac_pro_entries());
    let a = find_image(&table, GPU0, 0x1002, 0x6810)
        .unwrap()
        .expect("gpu0");
    assert_eq!(a.location, GPU0);
    assert_eq!(
        VbiosImage::parse(a.image).unwrap().pci_ids(),
        Some((0x1002, 0x6810))
    );
    let b = find_image(&table, GPU1, 0x1002, 0x6810)
        .unwrap()
        .expect("gpu1");
    assert_eq!(
        VbiosImage::parse(b.image).unwrap().pci_ids(),
        Some((0x1002, 0x6811))
    );
}

#[test]
fn iterates_all_images() {
    let table = vfct(&mac_pro_entries());
    let all: Vec<_> = images(&table).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].location, GPU1);
    assert_eq!(all[0].vendor_id, 0x1002);
    assert_eq!(all[0].image.len(), IMAGE_SIZE);
}

#[test]
fn no_match_is_none() {
    let table = vfct(&mac_pro_entries());
    let other = PciLocation {
        bus: 3,
        device: 0,
        function: 0,
    };
    assert!(find_image(&table, other, 0x1002, 0x6810).unwrap().is_none());
    assert!(find_image(&table, GPU0, 0x1002, 0x6798).unwrap().is_none());
}

#[test]
fn zero_length_images_are_skipped() {
    let mut entries = mac_pro_entries();
    entries[0].image.clear();
    let table = vfct(&entries);
    assert!(find_image(&table, GPU0, 0x1002, 0x6810).unwrap().is_none());
    assert!(find_image(&table, GPU1, 0x1002, 0x6810).unwrap().is_some());
}

#[test]
fn rejects_wrong_signature() {
    let mut table = vfct(&mac_pro_entries());
    table[0] = b'X';
    assert_eq!(images(&table).err(), Some(ParseError::BadAcpiSignature));
}

#[test]
fn rejects_short_table() {
    let table = vfct(&[]);
    assert!(matches!(
        images(&table[..0x30]).err(),
        Some(ParseError::TooShort { .. })
    ));
}

#[test]
fn rejects_length_field_beyond_buffer() {
    let mut table = vfct(&mac_pro_entries());
    let bogus = table.len() as u32 + 1;
    put_u32(&mut table, 4, bogus);
    assert!(matches!(
        images(&table).err(),
        Some(ParseError::OutOfBounds { .. })
    ));
}

#[test]
fn truncated_image_header_is_an_error() {
    let mut table = vfct(&mac_pro_entries());
    let len = table.len();
    put_u32(&mut table, 0x34, (len - 4) as u32); // header would run past the end
    let first = images(&table).unwrap().next().expect("one item");
    assert!(
        matches!(first, Err(ParseError::OutOfBounds { .. })),
        "{first:?}"
    );
}

#[test]
fn truncated_image_is_an_error() {
    let mut table = vfct(&mac_pro_entries());
    put_u32(&mut table, VFCT_HEADER_LEN + 0x18, u32::MAX); // ImageLength overflows
    let err = find_image(&table, GPU1, 0x1002, 0x6810).unwrap_err();
    assert!(matches!(err, ParseError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn honours_acpi_length_not_buffer_length() {
    let mut table = vfct(&mac_pro_entries());
    let acpi_len = table.len();
    table.extend_from_slice(&[0xAA; 64]); // trailing junk after the table
    assert_eq!(images(&table).unwrap().count(), 2);
    assert_eq!(
        acpi_len,
        u32::from_le_bytes(table[4..8].try_into().unwrap()) as usize
    );
}
