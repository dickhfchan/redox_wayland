//! DPCD access and EDID over AUX (M1a) against a fake sink: chunking,
//! the native retry rules, I2C DEFERs, short replies, E-DDC segments.
#![allow(clippy::indexing_slicing)]
#[path = "common/display_edid.rs"]
mod edid_fixture;
#[path = "common/dp_sink.rs"]
mod sink;

use amdgpu_logic::display::dp::aux::{request, AuxError};
use amdgpu_logic::display::dp::xfer::{
    dpcd_read, dpcd_readb, dpcd_write, dpcd_writeb, read_edid_block, NATIVE_TRIES,
    RETRY_INTERVAL_US,
};
use amdgpu_logic::display::edid::Edid;
use sink::{Fault, Sink};

#[test]
fn dpcd_read_caps_and_chunks() {
    let mut s = Sink::dp12();
    let mut caps = [0u8; 15];
    dpcd_read(&mut s, 0, &mut caps).unwrap();
    assert_eq!(caps[..3], [0x12, 0x14, 0xC4]);
    assert_eq!(s.log.len(), 1);
    // 40 bytes: 16 + 16 + 8
    for i in 0..40u32 {
        s.dpcd.insert(0x500 + i, i as u8);
    }
    let mut buf = [0u8; 40];
    dpcd_read(&mut s, 0x500, &mut buf).unwrap();
    assert_eq!(buf[39], 39);
    let sizes: Vec<(u32, usize)> = s.log[1..]
        .iter()
        .map(|(m, _)| (m.address, m.size))
        .collect();
    assert_eq!(sizes, [(0x500, 16), (0x510, 16), (0x520, 8)]);
}

#[test]
fn dpcd_write_and_bytes() {
    let mut s = Sink::dp12();
    dpcd_write(&mut s, 0x103, &[1, 2, 3, 4]).unwrap();
    dpcd_writeb(&mut s, 0x600, 1).unwrap();
    assert_eq!(dpcd_readb(&mut s, 0x104).unwrap(), 2);
    assert_eq!(s.reg(0x600), 1);
    assert_eq!(
        s.native_writes(),
        [(0x103, vec![1, 2, 3, 4]), (0x600, vec![1])]
    );
}

#[test]
fn native_defer_then_ack_pauses() {
    let mut s = Sink::dp12();
    s.faults.extend([Fault::NativeDefer, Fault::NativeDefer]);
    assert_eq!(dpcd_readb(&mut s, 0).unwrap(), 0x12);
    assert_eq!(s.log.len(), 3);
    assert_eq!(s.delays, [RETRY_INTERVAL_US; 2]);
}

#[test]
fn native_timeouts_retry_without_pause() {
    let mut s = Sink::dp12();
    s.faults.extend([Fault::Timeout; 3]);
    assert_eq!(dpcd_readb(&mut s, 1).unwrap(), 0x14);
    assert!(s.delays.is_empty());
}

#[test]
fn native_gives_up_with_first_error() {
    let mut s = Sink::dp12();
    s.faults.push_back(Fault::NativeNack);
    s.faults.extend(std::iter::repeat_n(Fault::Timeout, 40));
    assert_eq!(dpcd_readb(&mut s, 0), Err(AuxError::Nack));
    assert_eq!(s.log.len(), NATIVE_TRIES as usize);
    let mut s = Sink::dp12();
    s.faults.extend(std::iter::repeat_n(Fault::Timeout, 40));
    assert_eq!(dpcd_readb(&mut s, 0), Err(AuxError::Timeout));
}

#[test]
fn native_short_read_is_retried() {
    let mut s = Sink::dp12();
    s.faults.push_back(Fault::Short(3));
    let mut caps = [0u8; 15];
    dpcd_read(&mut s, 0, &mut caps).unwrap();
    assert_eq!(s.log.len(), 2);
    let mut s = Sink::dp12();
    s.faults.extend(std::iter::repeat_n(Fault::Short(3), 40));
    assert_eq!(dpcd_read(&mut s, 0, &mut caps), Err(AuxError::Short));
}

#[test]
fn edid_block0_over_aux() {
    let edid = edid_fixture::edid();
    let mut s = Sink::dp12().with_edid(edid.clone());
    let block = read_edid_block(&mut s, 0).unwrap();
    assert_eq!(block[..], edid[..128]);
    assert_eq!(
        Edid::parse(&block).unwrap().name.as_deref(),
        Some("TEST MON")
    );
    // start (bare, MOT), offset write, start read, 8 x 16, stop (no MOT)
    let reqs: Vec<(u8, u32, usize)> = s
        .log
        .iter()
        .map(|(m, _)| (m.request, m.address, m.size))
        .collect();
    let w = request::I2C_WRITE | request::I2C_MOT;
    let r = request::I2C_READ | request::I2C_MOT;
    assert_eq!(reqs[..3], [(w, 0x50, 0), (w, 0x50, 1), (r, 0x50, 0)]);
    assert!(reqs[3..11].iter().all(|&q| q == (r, 0x50, 16)));
    assert_eq!(reqs[11], (request::I2C_READ, 0x50, 0));
    assert_eq!(reqs.len(), 12);
}

#[test]
fn edid_extension_blocks_use_segments() {
    let mut data: Vec<u8> = (0..512u32).map(|i| (i / 128) as u8).collect();
    data[0] = 0;
    let mut s = Sink::dp12().with_edid(data);
    assert!(read_edid_block(&mut s, 1).unwrap().iter().all(|&b| b == 1));
    let b3 = read_edid_block(&mut s, 3).unwrap();
    assert!(b3.iter().all(|&b| b == 3));
    assert!(s.log.iter().any(|(m, d)| m.address == 0x30 && d == &[1]));
}

#[test]
fn edid_i2c_defer_and_short_reads() {
    let edid = edid_fixture::edid();
    let mut s = Sink::dp12().with_edid(edid.clone());
    // an I2C DEFER on the offset write is retried
    s.faults.extend([Fault::Short(16), Fault::I2cDefer]);
    let block = read_edid_block(&mut s, 0).unwrap();
    assert_eq!(block[..], edid[..128]);
    // a 5-byte reply mid-block is continued
    let mut s = Sink::dp12().with_edid(edid.clone());
    for _ in 0..3 {
        s.faults.push_back(Fault::Short(16));
    }
    s.faults.push_back(Fault::Short(5));
    assert_eq!(read_edid_block(&mut s, 0).unwrap()[..], edid[..128]);
}

#[test]
fn edid_failures() {
    let mut s = Sink::dp12();
    s.faults.push_back(Fault::I2cNack);
    assert_eq!(read_edid_block(&mut s, 0), Err(AuxError::Nack));
    // the stop packet is still sent
    assert_eq!(s.log.last().unwrap().0.request, request::I2C_READ);
    let mut s = Sink::dp12();
    s.faults.push_back(Fault::NativeNack);
    assert_eq!(read_edid_block(&mut s, 0), Err(AuxError::Nack));
    let mut s = Sink::dp12();
    s.faults.push_back(Fault::Timeout);
    assert_eq!(read_edid_block(&mut s, 0), Err(AuxError::Timeout));
    let mut s = Sink::dp12();
    s.faults.extend(std::iter::repeat_n(Fault::I2cDefer, 40));
    assert_eq!(read_edid_block(&mut s, 0), Err(AuxError::Retries));
    // a sink that answers every read with zero bytes
    let mut s = Sink::dp12();
    s.faults.extend([Fault::Short(16); 3]);
    s.faults.extend(std::iter::repeat_n(Fault::Short(0), 40));
    assert_eq!(read_edid_block(&mut s, 0), Err(AuxError::Retries));
}

#[test]
fn probe_reads_caps_count_oui_edid() {
    use amdgpu_logic::display::dp::probe::probe_sink;
    let edid = edid_fixture::edid();
    let mut s = Sink::dp12().with_edid(edid.clone());
    s.dpcd.insert(0x200, 0x81);
    s.dpcd.extend([(0x400, 0x00), (0x401, 0x1C), (0x402, 0xF8)]);
    let p = probe_sink(&mut s).unwrap();
    assert_eq!(p.caps.rev(), 0x12);
    assert_eq!(p.sink_count, Some(0x41));
    assert_eq!(p.oui, Some([0x00, 0x1C, 0xF8]));
    assert_eq!(p.edid.unwrap()[..], edid[..128]);

    // no OUI bit: not read; EDID failure does not fail the probe
    let mut s = Sink::dp12();
    s.dpcd.insert(7, 0);
    s.faults.extend([Fault::Short(15), Fault::Short(1)]);
    s.faults.push_back(Fault::I2cNack);
    let p = probe_sink(&mut s).unwrap();
    assert_eq!(p.oui, None);
    assert_eq!(p.edid, Err(AuxError::Nack));
    assert!(!s.log.iter().any(|(m, _)| m.address == 0x400));
}

#[test]
fn probe_without_sink() {
    use amdgpu_logic::display::dp::probe::probe_sink;
    // rev 0: nothing more is asked
    let mut s = Sink::default();
    let p = probe_sink(&mut s).unwrap();
    assert!(!p.caps.present());
    assert_eq!((p.sink_count, p.oui), (None, None));
    assert_eq!(s.log.len(), 1);
    // no reply at all, through every wake round
    let mut s = Sink::default();
    s.faults.extend(std::iter::repeat_n(Fault::Timeout, 10_000));
    assert_eq!(probe_sink(&mut s), Err(AuxError::Timeout));
}
