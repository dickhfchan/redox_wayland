//! ATOM master command/data tables and per-table headers (M0).
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{command, data, VbiosImage};
use amdgpu_logic::ParseError;
use common::*;

#[test]
fn master_command_table_lists_entries() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    let mt = img.master_command_table().unwrap();
    assert_eq!(mt.len(), CMD_ENTRIES);
    assert_eq!(mt.entry(command::ASIC_INIT), Some(ASIC_INIT_OFFSET as u16));
    assert_eq!(mt.entry(1), None, "zero offset means absent");
    assert_eq!(mt.entry(500), None, "index past the list");
}

#[test]
fn master_data_table_lists_entries() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    let mt = img.master_data_table().unwrap();
    assert_eq!(mt.len(), DATA_ENTRIES);
    assert_eq!(
        mt.entry(data::FIRMWARE_INFO),
        Some(FIRMWARE_INFO_OFFSET as u16)
    );
}

#[test]
fn reads_command_table() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    let ct = img
        .command_table(command::ASIC_INIT)
        .unwrap()
        .expect("present");
    assert_eq!(ct.offset, ASIC_INIT_OFFSET);
    assert_eq!(ct.header.format_revision, 1);
    assert_eq!(ct.header.content_revision, 2);
    assert_eq!(ct.workspace_size, 2);
    assert_eq!(ct.parameter_space, 4, "top bit of the PS byte is masked");
    assert_eq!(ct.code, &ASIC_INIT_CODE);
}

#[test]
fn reads_data_table() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    let dt = img
        .data_table(data::FIRMWARE_INFO)
        .unwrap()
        .expect("present");
    assert_eq!(dt.offset, FIRMWARE_INFO_OFFSET);
    assert_eq!(
        (dt.header.format_revision, dt.header.content_revision),
        (2, 2)
    );
    assert_eq!(dt.bytes.len(), 0x40);
}

#[test]
fn absent_tables_are_none() {
    let bytes = vbios();
    let img = VbiosImage::parse(&bytes).unwrap();
    assert!(img.command_table(1).unwrap().is_none());
    assert!(img.data_table(data::VRAM_INFO).unwrap().is_none());
    assert!(img.data_table(9999).unwrap().is_none());
}

#[test]
fn table_pointer_past_end_is_an_error() {
    let mut bytes = vbios();
    put_u16(
        &mut bytes,
        MASTER_DATA_OFFSET + 4 + 2 * data::FIRMWARE_INFO,
        0xfffe,
    );
    let err = VbiosImage::parse(&bytes)
        .unwrap()
        .data_table(data::FIRMWARE_INFO)
        .unwrap_err();
    assert!(matches!(err, ParseError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn table_size_running_past_end_is_an_error() {
    let mut bytes = vbios();
    put_u16(&mut bytes, FIRMWARE_INFO_OFFSET, 0xf000);
    let err = VbiosImage::parse(&bytes)
        .unwrap()
        .data_table(data::FIRMWARE_INFO)
        .unwrap_err();
    assert!(matches!(err, ParseError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn table_size_smaller_than_header_is_an_error() {
    let mut bytes = vbios();
    put_u16(&mut bytes, ASIC_INIT_OFFSET, 5); // command tables need 6 header bytes
    let err = VbiosImage::parse(&bytes)
        .unwrap()
        .command_table(command::ASIC_INIT)
        .unwrap_err();
    assert!(matches!(err, ParseError::BadTableSize { .. }), "{err:?}");
}

#[test]
fn master_table_overrunning_image_is_an_error() {
    let mut bytes = vbios();
    put_u16(&mut bytes, MASTER_CMD_OFFSET, 0xfff0);
    let err = VbiosImage::parse(&bytes)
        .unwrap()
        .master_command_table()
        .unwrap_err();
    assert!(matches!(err, ParseError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn missing_master_table_is_an_error() {
    let mut bytes = vbios();
    put_u16(&mut bytes, ROM_HEADER_OFFSET + 32, 0);
    let err = VbiosImage::parse(&bytes)
        .unwrap()
        .master_data_table()
        .unwrap_err();
    assert_eq!(err, ParseError::MissingMasterTable);
}
