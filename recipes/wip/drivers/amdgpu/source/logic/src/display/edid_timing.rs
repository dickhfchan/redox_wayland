//! EDID timing decoders: 18-byte detailed timing descriptors, established
//! timings (bytes 35..38) and standard timings (bytes 38..54).
//!
//! Written from the VESA E-EDID 1.4 layout. The acceptance rules for
//! detailed timings follow Linux's drm_edid.c `drm_mode_detailed`: tiny
//! (< 64) or zero-sync-width timings and stereo timings are dropped, and a
//! sync pulse ending past the total extends the total to `sync_end + 1`.
use alloc::vec::Vec;

use super::edid::StdTiming;
use super::mode::{flags, Mode};
use crate::bytes::{u16_at, u8_at};

/// Byte 17 bits of a detailed timing.
const DTD_INTERLACED: u8 = 0x80;
const DTD_STEREO: u8 = 0x60;
const DTD_VSYNC_POSITIVE: u8 = 0x04;
const DTD_HSYNC_POSITIVE: u8 = 0x02;

fn b(d: &[u8], i: usize) -> u32 {
    u32::from(u8_at(d, i, "EDID descriptor").unwrap_or(0))
}

/// Decode an 18-byte descriptor as a detailed timing. `None` if it is a
/// display descriptor (pixel clock 0) or a timing drm_edid would drop.
pub(crate) fn detailed(d: &[u8]) -> Option<Mode> {
    if d.len() < 18 {
        return None;
    }
    let clock = u32::from(u16_at(d, 0, "EDID descriptor").ok()?) * 10;
    let misc = u8_at(d, 17, "EDID descriptor").ok()?;
    if clock == 0 || misc & DTD_STEREO != 0 {
        return None;
    }
    let hactive = b(d, 2) | (b(d, 4) & 0xF0) << 4;
    let hblank = b(d, 3) | (b(d, 4) & 0x0F) << 8;
    let vactive = b(d, 5) | (b(d, 7) & 0xF0) << 4;
    let vblank = b(d, 6) | (b(d, 7) & 0x0F) << 8;
    let hsync_off = b(d, 8) | (b(d, 11) & 0xC0) << 2;
    let hsync_w = b(d, 9) | (b(d, 11) & 0x30) << 4;
    let vsync_off = b(d, 10) >> 4 | (b(d, 11) & 0x0C) << 2;
    let vsync_w = (b(d, 10) & 0x0F) | (b(d, 11) & 0x03) << 4;
    if hactive < 64 || vactive < 64 || hsync_w == 0 || vsync_w == 0 {
        return None;
    }
    let mut m = Mode {
        clock,
        hdisplay: hactive,
        hsync_start: hactive + hsync_off,
        hsync_end: hactive + hsync_off + hsync_w,
        htotal: hactive + hblank,
        vdisplay: vactive,
        vsync_start: vactive + vsync_off,
        vsync_end: vactive + vsync_off + vsync_w,
        vtotal: vactive + vblank,
        flags: sync_flags(misc),
    };
    if m.hsync_end > m.htotal {
        m.htotal = m.hsync_end + 1;
    }
    if m.vsync_end > m.vtotal {
        m.vtotal = m.vsync_end + 1;
    }
    Some(m)
}

fn sync_flags(misc: u8) -> u32 {
    let h = if misc & DTD_HSYNC_POSITIVE != 0 {
        flags::PHSYNC
    } else {
        flags::NHSYNC
    };
    let v = if misc & DTD_VSYNC_POSITIVE != 0 {
        flags::PVSYNC
    } else {
        flags::NVSYNC
    };
    let i = if misc & DTD_INTERLACED != 0 {
        flags::INTERLACE
    } else {
        0
    };
    h | v | i
}

/// Established timings I/II and manufacturer timing (bytes 35..=37), bit
/// 7 of byte 35 first.
const ESTABLISHED: [(u32, u32, u32, bool); 17] = [
    (720, 400, 70, false),
    (720, 400, 88, false),
    (640, 480, 60, false),
    (640, 480, 67, false),
    (640, 480, 72, false),
    (640, 480, 75, false),
    (800, 600, 56, false),
    (800, 600, 60, false),
    (800, 600, 72, false),
    (800, 600, 75, false),
    (832, 624, 75, false),
    (1024, 768, 87, true),
    (1024, 768, 60, false),
    (1024, 768, 70, false),
    (1024, 768, 75, false),
    (1280, 1024, 75, false),
    (1152, 870, 75, false),
];

/// Decode the established-timing bitmap (three bytes, MSB first).
pub(crate) fn established(bits: [u8; 3]) -> Vec<StdTiming> {
    let word = u32::from(bits[0]) << 16 | u32::from(bits[1]) << 8 | u32::from(bits[2]);
    ESTABLISHED
        .iter()
        .enumerate()
        .filter(|(i, _)| word & (1 << (23 - i)) != 0)
        .map(|(_, &(w, h, r, i))| StdTiming {
            hdisplay: w,
            vdisplay: h,
            refresh: r,
            interlaced: i,
        })
        .collect()
}

/// Decode one 2-byte standard timing; `None` for unused (0x0101 / 0x00).
/// Aspect code 0 is 16:10 from EDID 1.3 on and 1:1 before.
pub(crate) fn standard(b0: u8, b1: u8, revision: u8) -> Option<StdTiming> {
    if b0 == 0 || (b0 == 1 && b1 == 1) {
        return None;
    }
    let w = (u32::from(b0) + 31) * 8;
    let h = match b1 >> 6 {
        0 if revision < 3 => w,
        0 => w * 10 / 16,
        1 => w * 3 / 4,
        2 => w * 4 / 5,
        _ => w * 9 / 16,
    };
    Some(StdTiming {
        hdisplay: w,
        vdisplay: h,
        refresh: u32::from(b1 & 0x3F) + 60,
        interlaced: false,
    })
}
