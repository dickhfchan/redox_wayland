//! Synthetic VBIOS images carrying the display data tables (FirmwareInfo,
//! GPIO_I2C_Info, GPIO_Pin_LUT, Object_Header). Nothing is copied from a
//! real VBIOS: the layouts come from the structure definitions in Linux's
//! drivers/gpu/drm/amd/include/atombios.h and ObjectID.h (MIT).
#![allow(dead_code, clippy::indexing_slicing)]

pub const IMAGE_SIZE: usize = 0x2000;
const PCIR: usize = 0x100;
const ROM_HEADER: usize = 0x200;
const MASTER_CMD: usize = 0x300;
const MASTER_DATA: usize = 0x400;
pub const FIRMWARE_INFO: usize = 0x700;
pub const GPIO_I2C: usize = 0x800;
pub const GPIO_PIN_LUT: usize = 0x900;
/// Object_Header; its sub-tables follow at fixed offsets from here.
pub const OBJ: usize = 0xA00;
pub const OBJ_PATHS: usize = 0x20;
pub const OBJ_CONNECTORS: usize = 0x80;
pub const OBJ_ENCODERS: usize = 0xA0;
pub const OBJ_ROUTERS: usize = 0xC0;
pub const OBJ_RECORDS: usize = 0x100;

pub const CONN_DP: u16 = 0x3113; // connector, enum 1, DisplayPort
pub const CONN_HDMI: u16 = 0x310C; // connector, enum 1, HDMI type A
pub const CONN_YPBPR: u16 = 0x3108; // maps to DRM "Unknown": skipped
pub const ENC_UNIPHY_A: u16 = 0x211E; // encoder, enum 1, UNIPHY
pub const ENC_UNIPHY_B: u16 = 0x221E; // encoder, enum 2, UNIPHY
pub const ROUTER: u16 = 0x4101;
pub const GPU: u16 = 0x1101;

pub fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put_header(b: &mut [u8], off: usize, size: u16, frev: u8, crev: u8) {
    put_u16(b, off, size);
    b[off + 2] = frev;
    b[off + 3] = crev;
}

fn skeleton() -> Vec<u8> {
    let mut img = vec![0u8; IMAGE_SIZE];
    img[0] = 0x55;
    img[1] = 0xAA;
    img[2] = (IMAGE_SIZE / 512) as u8;
    put_u16(&mut img, 0x18, PCIR as u16);
    img[PCIR..PCIR + 4].copy_from_slice(b"PCIR");
    put_u16(&mut img, PCIR + 4, 0x1002);
    put_u16(&mut img, PCIR + 6, 0x6810);
    put_u16(&mut img, 0x48, ROM_HEADER as u16);
    put_header(&mut img, ROM_HEADER, 36, 1, 1);
    img[ROM_HEADER + 4..ROM_HEADER + 8].copy_from_slice(b"ATOM");
    put_u16(&mut img, ROM_HEADER + 30, MASTER_CMD as u16);
    put_u16(&mut img, ROM_HEADER + 32, MASTER_DATA as u16);
    put_header(&mut img, MASTER_CMD, 4 + 2 * 81, 1, 1);
    put_header(&mut img, MASTER_DATA, 4 + 2 * 35, 1, 1);
    img
}

fn set_data_entry(img: &mut [u8], index: usize, offset: usize) {
    put_u16(img, MASTER_DATA + 4 + 2 * index, offset as u16);
}

/// FirmwareInfo v2.1: 27 MHz reference, PPLL output 0 (-> 648 MHz) ..
/// 1200 MHz, input 10.00 .. 13.50 MHz, max pixel clock 400 MHz, dispclk
/// 600 MHz, no DP external clock.
fn put_firmware_info(img: &mut [u8]) {
    let f = FIRMWARE_INFO;
    put_header(img, f, 0x60, 2, 1);
    put_u32(img, f + 8, 30_000); // sclk
    put_u32(img, f + 12, 120_000); // mclk
    put_u32(img, f + 32, 120_000); // ulMaxPixelClockPLL_Output
    put_u32(img, f + 40, 60_000); // ulDefaultDispEngineClkFreq
    put_u32(img, f + 56, 0); // ulMinPixelClockPLL_Output
    put_u16(img, f + 72, 40_000); // usMaxPixelClock
    put_u16(img, f + 74, 1000); // usMinPixelClockPLL_Input
    put_u16(img, f + 76, 1350); // usMaxPixelClockPLL_Input
    put_u16(img, f + 82, 2700); // usReferenceClock
    put_u16(img, f + 86, 0); // usUniphyDPModeExtClkFreq
    set_data_entry(img, 4, f);
}

/// One ATOM_GPIO_I2C_ASSIGMENT (27 bytes).
pub fn i2c_entry(id: u8, base_reg: u16, shift: u8) -> [u8; 27] {
    let mut e = [0u8; 27];
    for i in 0..8 {
        let reg = base_reg + i as u16;
        e[2 * i..2 * i + 2].copy_from_slice(&reg.to_le_bytes());
    }
    e[16] = id;
    for i in 0..8 {
        e[17 + i] = shift + (i as u8 % 2) * 8;
    }
    e
}

fn put_gpio_tables(img: &mut [u8]) {
    let entries = [i2c_entry(0x90, 0x1950, 0), i2c_entry(0x91, 0x1954, 1)];
    put_header(img, GPIO_I2C, (4 + 27 * entries.len()) as u16, 1, 1);
    for (i, e) in entries.iter().enumerate() {
        let at = GPIO_I2C + 4 + 27 * i;
        img[at..at + 27].copy_from_slice(e);
    }
    set_data_entry(img, 10, GPIO_I2C);
    // GPIO_Pin_LUT: id 7 -> DC_GPIO_HPD_A bit 0 (HPD1), id 8 -> bit 8 (HPD2),
    // id 9 -> another register (no HPD).
    let pins: [(u16, u8, u8); 3] = [(0x196D, 0, 7), (0x196D, 8, 8), (0x1960, 0, 9)];
    put_header(img, GPIO_PIN_LUT, (4 + 4 * pins.len()) as u16, 1, 1);
    for (i, (reg, shift, id)) in pins.iter().enumerate() {
        let at = GPIO_PIN_LUT + 4 + 4 * i;
        put_u16(img, at, *reg);
        img[at + 2] = *shift;
        img[at + 3] = *id;
    }
    set_data_entry(img, 12, GPIO_PIN_LUT);
}

/// Writes an ATOM_OBJECT_TABLE with (id, src_dst_offset, record_offset).
fn put_object_table(img: &mut [u8], at: usize, objs: &[(u16, u16, u16)]) {
    img[at] = objs.len() as u8;
    for (i, (id, srcdst, rec)) in objs.iter().enumerate() {
        let o = at + 4 + 8 * i;
        put_u16(img, o, *id);
        put_u16(img, o + 2, *srcdst);
        put_u16(img, o + 4, *rec);
    }
}

/// Paths: DP (DFP1) via UNIPHY A; HDMI (DFP2) via UNIPHY B and a router;
/// a TV1 path and a YPbPr path, both skipped like Linux does.
fn put_paths(img: &mut [u8]) {
    let p = OBJ + OBJ_PATHS;
    let paths: [(u16, u16, &[u16]); 4] = [
        (0x0008, CONN_DP, &[ENC_UNIPHY_A]),
        (0x0080, CONN_HDMI, &[ENC_UNIPHY_B, ROUTER]),
        (0x0004, CONN_DP, &[ENC_UNIPHY_A]),
        (0x0200, CONN_YPBPR, &[ENC_UNIPHY_A]),
    ];
    img[p] = paths.len() as u8;
    let mut at = p + 4;
    for (tag, conn, objs) in paths {
        let size = 8 + 2 * objs.len();
        put_u16(img, at, tag);
        put_u16(img, at + 2, size as u16);
        put_u16(img, at + 4, conn);
        put_u16(img, at + 6, GPU);
        for (i, id) in objs.iter().enumerate() {
            put_u16(img, at + 8 + 2 * i, *id);
        }
        at += size;
    }
}

fn put_records(img: &mut [u8]) {
    let r = OBJ + OBJ_RECORDS;
    // DP connector: I2C 0x90, HPD gpio 7 plugged-state 1, end.
    img[r..r + 10].copy_from_slice(&[1, 4, 0x90, 0, 2, 4, 7, 1, 0xFF, 0]);
    // HDMI connector: I2C 0x91, HPD gpio 8, end.
    img[r + 0x10..r + 0x1A].copy_from_slice(&[1, 4, 0x91, 0, 2, 4, 8, 0, 0xFF, 0]);
    // Encoder A: ENCODER_CAP (HBR2 capable), end.
    img[r + 0x20..r + 0x26].copy_from_slice(&[20, 4, 0x01, 0x00, 0xFF, 0]);
    // Encoder B: no records.
    img[r + 0x30..r + 0x32].copy_from_slice(&[0xFF, 0]);
    // Router: I2C 0x91 addr 0xE0, DDC mux (type 1, pin 5, states 2/3),
    // clock-data mux (type 1, pin 6, states 4/5), end.
    img[r + 0x40..r + 0x50]
        .copy_from_slice(&[1, 4, 0x91, 0xE0, 14, 6, 1, 5, 2, 3, 15, 6, 1, 6, 4, 5]);
    img[r + 0x50..r + 0x52].copy_from_slice(&[0xFF, 0]);
    // Router src/dst table: 1 src (GPU), 2 dst (HDMI, DP).
    let s = r + 0x60;
    img[s] = 1;
    put_u16(img, s + 1, GPU);
    img[s + 3] = 2;
    put_u16(img, s + 4, CONN_HDMI);
    put_u16(img, s + 6, CONN_DP);
}

fn put_object_header(img: &mut [u8]) {
    put_header(img, OBJ, 16, 1, 3);
    put_u16(img, OBJ + 4, 0x0008 | 0x0080 | 0x0004 | 0x0200);
    put_u16(img, OBJ + 6, OBJ_CONNECTORS as u16);
    put_u16(img, OBJ + 8, OBJ_ROUTERS as u16);
    put_u16(img, OBJ + 10, OBJ_ENCODERS as u16);
    put_u16(img, OBJ + 14, OBJ_PATHS as u16);
    put_paths(img);
    let rec = OBJ_RECORDS as u16;
    put_object_table(
        img,
        OBJ + OBJ_CONNECTORS,
        &[(CONN_DP, 0, rec), (CONN_HDMI, 0, rec + 0x10)],
    );
    put_object_table(
        img,
        OBJ + OBJ_ENCODERS,
        &[(ENC_UNIPHY_A, 0, rec + 0x20), (ENC_UNIPHY_B, 0, rec + 0x30)],
    );
    put_object_table(img, OBJ + OBJ_ROUTERS, &[(ROUTER, rec + 0x60, rec + 0x40)]);
    put_records(img);
    set_data_entry(img, 22, OBJ);
}

/// The full display fixture.
pub fn vbios() -> Vec<u8> {
    let mut img = skeleton();
    put_firmware_info(&mut img);
    put_gpio_tables(&mut img);
    put_object_header(&mut img);
    img
}

/// The skeleton without any display tables.
pub fn bare_vbios() -> Vec<u8> {
    skeleton()
}
