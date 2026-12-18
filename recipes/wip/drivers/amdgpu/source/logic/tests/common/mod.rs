//! Synthetic VBIOS / VFCT fixtures. Nothing here is copied from a real VBIOS:
//! the images are laid out by hand from the structure definitions in Linux's
//! drivers/gpu/drm/amd/include/atombios.h (MIT).
#![allow(dead_code, clippy::indexing_slicing)]

pub mod asm;
pub mod host;
pub mod rng;

pub const IMAGE_SIZE: usize = 0x1000;
pub const PCIR_OFFSET: usize = 0x100;
pub const ROM_HEADER_OFFSET: usize = 0x200;
pub const MASTER_CMD_OFFSET: usize = 0x300;
pub const MASTER_DATA_OFFSET: usize = 0x400;
pub const ASIC_INIT_OFFSET: usize = 0x600;
pub const FIRMWARE_INFO_OFFSET: usize = 0x700;

pub const CMD_ENTRIES: usize = 81;
pub const DATA_ENTRIES: usize = 35;
pub const ASIC_INIT_CODE: [u8; 4] = [0x01, 0x02, 0x03, 0x5b];

pub fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// ATOM_COMMON_TABLE_HEADER: usStructureSize, format rev, content rev.
fn put_table_header(buf: &mut [u8], off: usize, size: u16, frev: u8, crev: u8) {
    put_u16(buf, off, size);
    buf[off + 2] = frev;
    buf[off + 3] = crev;
}

fn put_pcir(img: &mut [u8], vendor: u16, device: u16) {
    put_u16(img, 0x18, PCIR_OFFSET as u16);
    img[PCIR_OFFSET..PCIR_OFFSET + 4].copy_from_slice(b"PCIR");
    put_u16(img, PCIR_OFFSET + 4, vendor);
    put_u16(img, PCIR_OFFSET + 6, device);
}

fn put_rom_header(img: &mut [u8]) {
    let h = ROM_HEADER_OFFSET;
    put_u16(img, 0x48, h as u16);
    put_table_header(img, h, 36, 1, 1);
    img[h + 4..h + 8].copy_from_slice(b"ATOM");
    put_u16(img, h + 24, 0x106b); // usSubsystemVendorID
    put_u16(img, h + 26, 0x012b); // usSubsystemID
    put_u16(img, h + 28, PCIR_OFFSET as u16); // usPCI_InfoOffset
    put_u16(img, h + 30, MASTER_CMD_OFFSET as u16);
    put_u16(img, h + 32, MASTER_DATA_OFFSET as u16);
}

fn put_master_tables(img: &mut [u8]) {
    put_table_header(img, MASTER_CMD_OFFSET, (4 + 2 * CMD_ENTRIES) as u16, 1, 1);
    put_u16(img, MASTER_CMD_OFFSET + 4, ASIC_INIT_OFFSET as u16); // [0] ASIC_Init
    put_table_header(img, MASTER_DATA_OFFSET, (4 + 2 * DATA_ENTRIES) as u16, 1, 1);
    put_u16(
        img,
        MASTER_DATA_OFFSET + 4 + 2 * 4,
        FIRMWARE_INFO_OFFSET as u16,
    ); // [4]
}

fn put_tables(img: &mut [u8]) {
    let code_len = ASIC_INIT_CODE.len();
    put_table_header(img, ASIC_INIT_OFFSET, (6 + code_len) as u16, 1, 2);
    img[ASIC_INIT_OFFSET + 4] = 2; // workspace size
    img[ASIC_INIT_OFFSET + 5] = 0x84; // parameter space, top bit is a flag
    img[ASIC_INIT_OFFSET + 6..ASIC_INIT_OFFSET + 6 + code_len].copy_from_slice(&ASIC_INIT_CODE);
    put_table_header(img, FIRMWARE_INFO_OFFSET, 0x40, 2, 2);
}

/// Make the byte sum of the declared image zero, as option ROMs require.
pub fn fix_checksum(img: &mut [u8]) {
    let last = IMAGE_SIZE - 1;
    img[last] = 0;
    let sum = img[..IMAGE_SIZE]
        .iter()
        .fold(0u8, |a, b| a.wrapping_add(*b));
    img[last] = 0u8.wrapping_sub(sum);
}

/// A minimal, valid ATOM VBIOS image for a Pitcairn (1002:6810).
pub fn vbios() -> Vec<u8> {
    vbios_for(0x1002, 0x6810)
}

pub fn vbios_for(vendor: u16, device: u16) -> Vec<u8> {
    let mut img = vec![0u8; IMAGE_SIZE];
    img[0] = 0x55;
    img[1] = 0xAA;
    img[2] = (IMAGE_SIZE / 512) as u8;
    put_pcir(&mut img, vendor, device);
    put_rom_header(&mut img);
    put_master_tables(&mut img);
    put_tables(&mut img);
    fix_checksum(&mut img);
    img
}

/// One image entry for a synthetic ACPI VFCT table.
pub struct VfctEntry {
    pub bus: u32,
    pub device: u32,
    pub function: u32,
    pub vendor_id: u16,
    pub device_id: u16,
    pub image: Vec<u8>,
}

pub const VFCT_HEADER_LEN: usize = 0x4C;
pub const VFCT_IMAGE_HEADER_LEN: usize = 0x1C;

/// UEFI_ACPI_VFCT: ACPI header, UUID, VBIOSImageOffset, Lib1ImageOffset, reserved.
pub fn vfct(entries: &[VfctEntry]) -> Vec<u8> {
    let mut t = vec![0u8; VFCT_HEADER_LEN];
    t[0..4].copy_from_slice(b"VFCT");
    t[8] = 1; // revision
    put_u32(&mut t, 0x34, VFCT_HEADER_LEN as u32);
    for e in entries {
        let mut h = vec![0u8; VFCT_IMAGE_HEADER_LEN];
        put_u32(&mut h, 0x00, e.bus);
        put_u32(&mut h, 0x04, e.device);
        put_u32(&mut h, 0x08, e.function);
        put_u16(&mut h, 0x0C, e.vendor_id);
        put_u16(&mut h, 0x0E, e.device_id);
        put_u32(&mut h, 0x18, e.image.len() as u32);
        t.extend_from_slice(&h);
        t.extend_from_slice(&e.image);
    }
    let len = t.len() as u32;
    put_u32(&mut t, 4, len);
    t
}

pub fn mac_pro_entries() -> Vec<VfctEntry> {
    vec![
        VfctEntry {
            bus: 2,
            device: 0,
            function: 0,
            vendor_id: 0x1002,
            device_id: 0x6810,
            image: vbios(),
        },
        VfctEntry {
            bus: 6,
            device: 0,
            function: 0,
            vendor_id: 0x1002,
            device_id: 0x6810,
            image: vbios_for(0x1002, 0x6811),
        },
    ]
}
