//! DDC (M1a over an HDMI/DVI adapter): bit-banged I2C against a simulated
//! bus, the EDID read with its retries, the GPIO pins behind the lines,
//! and the HDMI vendor block.
#![allow(clippy::indexing_slicing)]
#[path = "common/i2c_bus.rs"]
mod bus;
#[path = "common/display_edid.rs"]
mod edid_fixture;

use std::collections::HashMap;

use amdgpu_logic::display::cea::{detailed_modes, hdmi_info};
use amdgpu_logic::display::ddc::{
    read_edid, transfer, DdcError, GpioLines, I2cError, I2cLines, Msg, EDID_TRIES,
};
use amdgpu_logic::display::edid::Edid;
use amdgpu_logic::display::vbios::I2cBus;
use amdgpu_logic::step::RegIo;
use bus::Bus;

fn sum_fix(block: &mut [u8]) {
    block[127] = 0;
    let s = block.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    block[127] = 0u8.wrapping_sub(s);
}

/// A CEA extension with an HDMI vendor block (max TMDS 300 MHz).
fn cea_block() -> Vec<u8> {
    let mut b = vec![0u8; 128];
    b[..4].copy_from_slice(&[0x02, 0x03, 4 + 3 + 8, 0]);
    b[4..7].copy_from_slice(&[0x40 | 2, 0x10, 0x04]); // video: VICs 16, 4
    b[7..15].copy_from_slice(&[0x60 | 7, 0x03, 0x0C, 0x00, 0x10, 0x00, 0x00, 60]);
    sum_fix(&mut b);
    b
}

fn edid_with(extensions: &[Vec<u8>]) -> Vec<u8> {
    let mut e = edid_fixture::edid()[..128].to_vec();
    e[126] = extensions.len() as u8;
    sum_fix(&mut e);
    for x in extensions {
        e.extend_from_slice(x);
    }
    e
}

#[test]
fn write_then_read_in_one_transaction() {
    let edid = edid_with(&[]);
    let mut b = Bus::new(Some(edid.clone()));
    let mut buf = [0u8; 8];
    let mut msgs = [Msg::Write(0x50, &[20]), Msg::Read(0x50, &mut buf)];
    transfer(&mut b, &mut msgs).unwrap();
    assert_eq!(buf[..], edid[20..28]);
    assert_eq!(b.addrs, [0xA0, 0xA1]);
    assert_eq!(b.stops, 1);
    assert!(b.scl() && b.sda());
}

#[test]
fn absent_device_nacks_and_the_bus_is_released() {
    let mut b = Bus::new(None);
    let mut buf = [0u8; 1];
    let r = transfer(&mut b, &mut [Msg::Read(0x50, &mut buf)]);
    assert_eq!(r, Err(I2cError::AddrNack(0x50)));
    assert_eq!(b.stops, 1);
    assert!(b.scl() && b.sda());
}

#[test]
fn clock_stretching_is_waited_for_up_to_a_limit() {
    let edid = edid_with(&[]);
    let mut b = Bus::new(Some(edid.clone()));
    b.stretch_each = 20;
    let mut buf = [0u8; 2];
    transfer(&mut b, &mut [Msg::Read(0x50, &mut buf)]).unwrap();
    assert_eq!(buf[..], edid[..2]);

    let mut b = Bus::new(Some(edid));
    b.stretch_each = 1_000_000;
    let r = transfer(&mut b, &mut [Msg::Read(0x50, &mut buf)]);
    assert_eq!(r, Err(I2cError::ClockTimeout));
}

#[test]
fn stuck_line_is_reported_before_anything_is_sent() {
    let mut b = Bus::new(Some(edid_with(&[])));
    b.sda_stuck = true;
    let r = transfer(&mut b, &mut [Msg::Write(0x50, &[0])]);
    assert_eq!(
        r,
        Err(I2cError::BusStuck {
            scl: true,
            sda: false
        })
    );
    assert!(b.addrs.is_empty());
}

#[test]
fn edid_base_and_extension_blocks() {
    let edid = edid_with(&[cea_block()]);
    let mut b = Bus::new(Some(edid.clone()));
    let blocks = read_edid(&mut b, 4).unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0][..], edid[..128]);
    assert_eq!(blocks[1][..], edid[128..]);
    assert_eq!(
        Edid::parse(&blocks[0]).unwrap().name.as_deref(),
        Some("TEST MON")
    );
    let h = hdmi_info(&blocks[1]).unwrap();
    assert_eq!(h.max_tmds_khz, Some(300_000));
    // more extensions than asked for are left unread
    let many = edid_with(&[cea_block(), cea_block(), cea_block()]);
    let mut b = Bus::new(Some(many.clone()));
    let blocks = read_edid(&mut b, 2).unwrap();
    assert_eq!(blocks.len(), 3);
    // block 2 is in segment 1: the segment pointer is written first
    assert_eq!(blocks[2][..], many[256..384]);
    assert!(b.addrs.contains(&0x60));
}

#[test]
fn corrupt_edid_is_read_again() {
    let edid = edid_with(&[]);
    let mut b = Bus::new(Some(edid.clone()));
    b.corrupt = 3;
    assert_eq!(read_edid(&mut b, 0).unwrap()[0][..], edid[..]);
    let mut b = Bus::new(Some(edid));
    b.corrupt = 1_000_000;
    assert_eq!(read_edid(&mut b, 0), Err(DdcError::Checksum(0)));
    assert_eq!(b.addrs.len(), 2 * EDID_TRIES as usize);
}

#[test]
fn edid_errors() {
    let mut b = Bus::new(None);
    assert_eq!(
        read_edid(&mut b, 0),
        Err(DdcError::I2c(I2cError::AddrNack(0x50)))
    );
    // a valid checksum over something that is no EDID
    let mut b = Bus::new(Some(vec![0u8; 128]));
    assert_eq!(read_edid(&mut b, 0), Err(DdcError::Header));
}

#[test]
fn hdmi_vendor_block() {
    assert_eq!(hdmi_info(&cea_block()).unwrap().max_tmds_khz, Some(300_000));
    // short HDMI block: no clock byte
    let mut b = vec![0u8; 128];
    b[..4].copy_from_slice(&[0x02, 0x03, 10, 0]);
    b[4..10].copy_from_slice(&[0x60 | 5, 0x03, 0x0C, 0x00, 0x10, 0x00]);
    assert_eq!(hdmi_info(&b).unwrap().max_tmds_khz, None);
    // another vendor, a DisplayID block, and lengths running past the end
    b[5] = 0xD8;
    assert_eq!(hdmi_info(&b), None);
    assert_eq!(hdmi_info(&[0x70; 128]), None);
    let mut bad = vec![0xFFu8; 128];
    bad[..3].copy_from_slice(&[0x02, 0x03, 0xFF]);
    assert_eq!(hdmi_info(&bad), None);
    assert_eq!(hdmi_info(&[0x02, 0x03]), None);
}

/// The Mac Pro's DDC line 0x91 (AUX2 pad), with the I2C bus behind its
/// registers: EN drives a line low, Y reads it.
struct Pins {
    regs: HashMap<u32, u32>,
    bus: Bus,
}

const MASK: u32 = 0x1950;
const A: u32 = 0x1951;
const EN: u32 = 0x1952;
const Y: u32 = 0x1953;

fn line() -> I2cBus {
    I2cBus {
        i2c_id: 0x91,
        hw_capable: true,
        mm_i2c: false,
        mask_clk_reg: MASK,
        en_clk_reg: EN,
        y_clk_reg: Y,
        a_clk_reg: A,
        mask_data_reg: MASK,
        en_data_reg: EN,
        y_data_reg: Y,
        a_data_reg: A,
        mask_clk_mask: 1,
        en_clk_mask: 1,
        y_clk_mask: 1,
        a_clk_mask: 1,
        mask_data_mask: 0x100,
        en_data_mask: 0x100,
        y_data_mask: 0x100,
        a_data_mask: 0x100,
    }
}

impl RegIo for Pins {
    fn rreg(&mut self, reg: u32) -> u32 {
        if reg == Y {
            return u32::from(self.bus.scl()) | u32::from(self.bus.sda()) << 8;
        }
        self.regs.get(&reg).copied().unwrap_or(0)
    }
    fn wreg(&mut self, reg: u32, value: u32) {
        self.regs.insert(reg, value);
        if reg == EN {
            self.bus.set_scl(value & 1 == 0);
            self.bus.set_sda(value & 0x100 == 0);
        }
    }
    fn udelay(&mut self, us: u32) {
        self.bus.delay_us(us);
    }
}

#[test]
fn gpio_pins_carry_the_edid_and_are_handed_back() {
    let edid = edid_with(&[cea_block()]);
    let mut pins = Pins {
        regs: HashMap::new(),
        bus: Bus::new(Some(edid.clone())),
    };
    // AUX mode on, stale output values and enables
    pins.regs.insert(MASK, 0x0F41_0000);
    pins.regs.insert(A, 0x101);
    pins.regs.insert(EN, 0x1000);
    {
        let mut lines = GpioLines::acquire(&mut pins, &line());
        let blocks = read_edid(&mut lines, 1).unwrap();
        assert_eq!(blocks[1][..], edid[128..]);
    }
    // during the transfer: pad in DDC mode (bit 16 off), pins masked for
    // software; afterwards unmasked and released, other bits untouched
    assert_eq!(pins.regs[&MASK], 0x0F40_0000);
    assert_eq!(pins.regs[&A], 0);
    assert_eq!(pins.regs[&EN], 0x1000);
}

#[test]
fn gpio_lines_mask_the_pins_while_held() {
    let mut pins = Pins {
        regs: HashMap::new(),
        bus: Bus::new(None),
    };
    pins.regs.insert(MASK, 0x0001_0000);
    let mut lines = GpioLines::acquire(&mut pins, &line());
    lines.set_scl(false);
    assert!(!lines.scl());
    assert!(lines.sda());
    drop(lines);
    assert_eq!(pins.regs[&MASK], 0);
}

#[test]
fn cea_detailed_timings() {
    // 1920x1080@60 CVT-RB, as in the Mac Pro monitor's extension block
    let dtd = [
        0x1A, 0x36, 0x80, 0xA0, 0x70, 0x38, 0x1F, 0x40, 0x30, 0x20, 0x35, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x1A,
    ];
    let mut b = cea_block();
    let at = usize::from(b[2]);
    b[at..at + 18].copy_from_slice(&dtd);
    let modes = detailed_modes(&b);
    assert_eq!(modes.len(), 1);
    let m = modes[0];
    assert_eq!((m.clock, m.hdisplay, m.vdisplay), (138_500, 1920, 1080));
    assert_eq!((m.htotal, m.vtotal), (2080, 1111));
    // no DTDs, not CEA, and an offset past the block
    assert!(detailed_modes(&cea_block()).is_empty());
    assert!(detailed_modes(&[0x70; 128]).is_empty());
    let mut bad = cea_block();
    bad[2] = 200;
    assert!(detailed_modes(&bad).is_empty());
    bad[2] = 2;
    assert!(detailed_modes(&bad).is_empty());
}
