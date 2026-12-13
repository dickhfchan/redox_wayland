//! VFCT lookup with Linux's fallback: when no image names this GPU's bus,
//! device and function, match by vendor and device ID. The Mac Pro's VFCT
//! holds one image tagged bus 2, and Linux 7.2 logs "VFCT bus number
//! mismatch: table 2 != runtime 6, matching by device identity" for the
//! display GPU at 06:00.0.
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::vfct::{find_for_device, PciLocation, VfctMatch};
use common::*;

const AT: fn(u32) -> PciLocation = |bus| PciLocation {
    bus,
    device: 0,
    function: 0,
};

fn entry(bus: u32, device_id: u16, image: Vec<u8>) -> VfctEntry {
    VfctEntry {
        bus,
        device: 0,
        function: 0,
        vendor_id: 0x1002,
        device_id,
        image,
    }
}

#[test]
fn exact_location_wins() {
    let table = vfct(&[entry(2, 0x6810, vec![1; 16]), entry(6, 0x6810, vec![2; 16])]);
    let found = find_for_device(&table, AT(6), 0x1002, 0x6810)
        .unwrap()
        .unwrap();
    assert_eq!(found.how, VfctMatch::Exact);
    assert_eq!(found.image.image, &[2; 16][..]);
}

#[test]
fn falls_back_to_vendor_and_device_id() {
    // The Mac Pro: one image, tagged with the other GPU's bus
    let table = vfct(&[entry(2, 0x6810, vec![7; 16])]);
    let found = find_for_device(&table, AT(6), 0x1002, 0x6810)
        .unwrap()
        .unwrap();
    assert_eq!(found.how, VfctMatch::DeviceIdentity);
    assert_eq!(found.image.location, AT(2));
    assert_eq!(found.image.image, &[7; 16][..]);
}

#[test]
fn an_exact_match_later_in_the_table_beats_an_earlier_identity_match() {
    let table = vfct(&[entry(2, 0x6810, vec![1; 16]), entry(6, 0x6810, vec![2; 16])]);
    let found = find_for_device(&table, AT(6), 0x1002, 0x6810)
        .unwrap()
        .unwrap();
    assert_eq!(found.image.image, &[2; 16][..]);
}

#[test]
fn the_fallback_still_needs_the_same_ids_and_an_image() {
    let table = vfct(&[entry(2, 0x6811, vec![1; 16]), entry(3, 0x6810, vec![])]);
    assert!(find_for_device(&table, AT(6), 0x1002, 0x6810)
        .unwrap()
        .is_none());
    assert!(find_for_device(&table, AT(6), 0x10DE, 0x6811)
        .unwrap()
        .is_none());
}

#[test]
fn malformed_tables_are_still_errors() {
    let mut table = vfct(&[entry(2, 0x6810, vec![1; 16])]);
    table.truncate(table.len() - 4);
    // Shrinking the buffer below the ACPI length is a parse error
    assert!(find_for_device(&table, AT(6), 0x1002, 0x6810).is_err());
}
