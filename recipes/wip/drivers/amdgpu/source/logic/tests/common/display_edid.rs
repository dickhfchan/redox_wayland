//! Synthetic EDID base blocks, laid out by hand from the VESA E-EDID 1.4
//! structure (header, vendor, timings, 18-byte descriptors, checksum).
#![allow(dead_code, clippy::indexing_slicing)]

pub const HEADER: [u8; 8] = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];

/// A detailed timing as the fields an 18-byte DTD encodes.
#[derive(Clone, Copy)]
pub struct Dtd {
    pub clock_khz: u32,
    pub hactive: u16,
    pub hblank: u16,
    pub hsync_off: u16,
    pub hsync_w: u16,
    pub vactive: u16,
    pub vblank: u16,
    pub vsync_off: u16,
    pub vsync_w: u16,
    /// Byte 17 (flags): 0x1E = digital separate, +hsync, +vsync.
    pub flags: u8,
}

/// CEA 1080p60: 148.5 MHz, 1920+280 x 1080+45, +h +v.
pub const DTD_1080P: Dtd = Dtd {
    clock_khz: 148_500,
    hactive: 1920,
    hblank: 280,
    hsync_off: 88,
    hsync_w: 44,
    vactive: 1080,
    vblank: 45,
    vsync_off: 4,
    vsync_w: 5,
    flags: 0x1E,
};

/// 2560x1440@60 CVT-RB: 241.5 MHz, 2560+160 x 1440+41, +h -v.
pub const DTD_1440P: Dtd = Dtd {
    clock_khz: 241_500,
    hactive: 2560,
    hblank: 160,
    hsync_off: 48,
    hsync_w: 32,
    vactive: 1440,
    vblank: 41,
    vsync_off: 3,
    vsync_w: 5,
    flags: 0x1A,
};

pub fn encode_dtd(d: &Dtd) -> [u8; 18] {
    let mut b = [0u8; 18];
    let pc = (d.clock_khz / 10) as u16;
    b[0..2].copy_from_slice(&pc.to_le_bytes());
    b[2] = d.hactive as u8;
    b[3] = d.hblank as u8;
    b[4] = (((d.hactive >> 8) as u8) << 4) | ((d.hblank >> 8) as u8 & 0xF);
    b[5] = d.vactive as u8;
    b[6] = d.vblank as u8;
    b[7] = (((d.vactive >> 8) as u8) << 4) | ((d.vblank >> 8) as u8 & 0xF);
    b[8] = d.hsync_off as u8;
    b[9] = d.hsync_w as u8;
    b[10] = ((d.vsync_off as u8 & 0xF) << 4) | (d.vsync_w as u8 & 0xF);
    b[11] = (((d.hsync_off >> 8) as u8 & 3) << 6)
        | (((d.hsync_w >> 8) as u8 & 3) << 4)
        | (((d.vsync_off >> 4) as u8 & 3) << 2)
        | ((d.vsync_w >> 4) as u8 & 3);
    b[12] = 0x58; // 600 mm
    b[13] = 0x52; // 340 mm
    b[14] = 0x21;
    b[17] = d.flags;
    b
}

/// Display range limits descriptor (tag 0xFD), max pixel clock in 10 MHz.
pub fn range_descriptor(vmin: u8, vmax: u8, hmin: u8, hmax: u8, pclk_10mhz: u8) -> [u8; 18] {
    let mut b = [0u8; 18];
    b[3] = 0xFD;
    b[5] = vmin;
    b[6] = vmax;
    b[7] = hmin;
    b[8] = hmax;
    b[9] = pclk_10mhz;
    b[10] = 0x01; // range limits only
    b[11] = 0x0A;
    for x in &mut b[12..18] {
        *x = 0x20;
    }
    b
}

/// Monitor name descriptor (tag 0xFC).
pub fn name_descriptor(name: &str) -> [u8; 18] {
    let mut b = [0u8; 18];
    b[3] = 0xFC;
    let mut i = 5;
    for c in name.bytes().take(13) {
        b[i] = c;
        i += 1;
    }
    if i < 18 {
        b[i] = 0x0A;
        i += 1;
    }
    while i < 18 {
        b[i] = 0x20;
        i += 1;
    }
    b
}

/// A valid EDID 1.4 base block: vendor "DEL", product 0xA0B1, serial
/// 0x01020304, digital input, 1080p preferred, range limits 56-76 Hz /
/// 30-83 kHz / 170 MHz, standard timings 1680x1050@60 (16:10) and
/// 1280x1024@60 (5:4), established 640x480@60, 800x600@60, 1024x768@60.
pub fn edid() -> Vec<u8> {
    let mut e = vec![0u8; 128];
    e[0..8].copy_from_slice(&HEADER);
    // "DEL": D=4, E=5, L=12 -> 0b0_00100_00101_01100
    let v: u16 = (4 << 10) | (5 << 5) | 12;
    e[8..10].copy_from_slice(&v.to_be_bytes());
    e[10..12].copy_from_slice(&0xA0B1u16.to_le_bytes());
    e[12..16].copy_from_slice(&0x0102_0304u32.to_le_bytes());
    e[16] = 10; // week
    e[17] = 26; // 2016
    e[18] = 1;
    e[19] = 4;
    e[20] = 0xA5; // digital, 8 bpc, DisplayPort
    e[35] = 0x21; // 640x480@60 (bit 5), 800x600@60 (bit 0)
    e[36] = 0x08; // 1024x768@60 (bit 3)
    e[37] = 0x00;
    for i in 0..8 {
        e[38 + 2 * i] = 1;
        e[39 + 2 * i] = 1;
    }
    e[38] = (1680 / 8 - 31) as u8;
    e[39] = 0x00; // 16:10, 60 Hz
    e[40] = (1280 / 8 - 31) as u8;
    e[41] = 0x80; // 5:4, 60 Hz
    e[54..72].copy_from_slice(&encode_dtd(&DTD_1080P));
    e[72..90].copy_from_slice(&range_descriptor(56, 76, 30, 83, 17));
    e[90..108].copy_from_slice(&name_descriptor("TEST MON"));
    e[108..126].copy_from_slice(&[0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    e[126] = 1;
    fix_checksum(&mut e);
    e
}

pub fn fix_checksum(e: &mut [u8]) {
    e[127] = 0;
    let sum = e[..127].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    e[127] = 0u8.wrapping_sub(sum);
}
