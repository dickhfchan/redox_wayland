/*
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! DPCD access and I2C over AUX, with the retry rules of Linux's DRM DP
//! helpers (written from the DisplayPort spec and their behaviour, not
//! copied): native transactions are tried up to [`NATIVE_TRIES`] times
//! with a pause after a DEFER or error (none after a timeout), I2C ones
//! retry DEFERs and continue short replies, and an EDID block is read
//! as "write offset, read 128" between bare-address start/stop packets.
//! I2C write-status-update requests are not sent: a short I2C write is
//! retried whole.
use super::aux::{reply, request, AuxChannel, AuxError, AuxMsg, MAX_PAYLOAD};

/// Tries per native transaction (`drm_dp_dpcd_access`).
pub const NATIVE_TRIES: u32 = 32;
/// Pause between retries (AUX_RETRY_INTERVAL), microseconds.
pub const RETRY_INTERVAL_US: u32 = 500;
/// I2C DEFER retries (DP 1.2 asks for at least seven).
pub const I2C_DEFER_TRIES: u32 = 7 + 7;
/// The DDC address of the EDID EEPROM.
pub const EDID_I2C_ADDR: u32 = 0x50;
/// The E-DDC segment pointer.
pub const EDID_SEGMENT_ADDR: u32 = 0x30;
/// Bytes in an EDID block.
pub const EDID_BLOCK: usize = 128;

fn native(
    ch: &mut impl AuxChannel,
    req: u8,
    address: u32,
    data: &[u8],
    buf: &mut [u8],
) -> Result<(), AuxError> {
    let msg = AuxMsg {
        request: req,
        address,
        size: data.len().max(buf.len()),
    };
    let mut first = None;
    let mut last: Result<(), AuxError> = Ok(());
    for attempt in 0..NATIVE_TRIES {
        if attempt > 0 && last != Err(AuxError::Timeout) {
            ch.delay_us(RETRY_INTERVAL_US);
        }
        last = match ch.transfer(&msg, data, buf) {
            Ok(r) if r.reply & reply::NATIVE_MASK == reply::NATIVE_ACK => {
                if r.len == msg.size {
                    return Ok(());
                }
                Err(AuxError::Short)
            }
            Ok(r) if r.reply & reply::NATIVE_MASK == reply::NATIVE_NACK => Err(AuxError::Nack),
            Ok(_) => Err(AuxError::Retries),
            Err(AuxError::BadRequest) => return Err(AuxError::BadRequest),
            Err(e) => Err(e),
        };
        first = first.or(last.err());
    }
    Err(first.unwrap_or(AuxError::Retries))
}

/// Read `buf.len()` DPCD bytes from `address`, 16 at a time.
pub fn dpcd_read(ch: &mut impl AuxChannel, address: u32, buf: &mut [u8]) -> Result<(), AuxError> {
    for (i, chunk) in buf.chunks_mut(MAX_PAYLOAD).enumerate() {
        let at = address + (i * MAX_PAYLOAD) as u32;
        native(ch, request::NATIVE_READ, at, &[], chunk)?;
    }
    Ok(())
}

/// Write `data` to DPCD `address`, 16 bytes at a time.
pub fn dpcd_write(ch: &mut impl AuxChannel, address: u32, data: &[u8]) -> Result<(), AuxError> {
    for (i, chunk) in data.chunks(MAX_PAYLOAD).enumerate() {
        let at = address + (i * MAX_PAYLOAD) as u32;
        native(ch, request::NATIVE_WRITE, at, chunk, &mut [])?;
    }
    Ok(())
}

/// Read one DPCD byte.
pub fn dpcd_readb(ch: &mut impl AuxChannel, address: u32) -> Result<u8, AuxError> {
    let mut b = [0u8];
    dpcd_read(ch, address, &mut b)?;
    Ok(b[0])
}

/// Write one DPCD byte.
pub fn dpcd_writeb(ch: &mut impl AuxChannel, address: u32, value: u8) -> Result<(), AuxError> {
    dpcd_write(ch, address, &[value])
}

/// One I2C-over-AUX transaction, retried on DEFER (`drm_dp_i2c_do_msg`).
/// Returns the bytes moved.
fn i2c_msg(
    ch: &mut impl AuxChannel,
    msg: &AuxMsg,
    data: &[u8],
    buf: &mut [u8],
) -> Result<usize, AuxError> {
    for _ in 0..I2C_DEFER_TRIES {
        let r = ch.transfer(msg, data, buf)?;
        match r.reply & reply::NATIVE_MASK {
            reply::NATIVE_ACK => {}
            reply::NATIVE_DEFER => {
                ch.delay_us(RETRY_INTERVAL_US);
                continue;
            }
            _ => return Err(AuxError::Nack),
        }
        match r.reply & reply::I2C_MASK {
            reply::I2C_ACK => return Ok(r.len),
            reply::I2C_DEFER => ch.delay_us(RETRY_INTERVAL_US),
            _ => return Err(AuxError::Nack),
        }
    }
    Err(AuxError::Retries)
}

/// Bare-address packet: starts (MOT) or ends (no MOT) an I2C transaction.
fn bare(ch: &mut impl AuxChannel, req: u8, addr: u32) -> Result<(), AuxError> {
    let msg = AuxMsg {
        request: req,
        address: addr,
        size: 0,
    };
    i2c_msg(ch, &msg, &[], &mut []).map(drop)
}

/// I2C write of `data` to `addr`, with MOT set (part of a longer transfer).
fn i2c_write_mot(ch: &mut impl AuxChannel, addr: u32, data: &[u8]) -> Result<(), AuxError> {
    let req = request::I2C_WRITE | request::I2C_MOT;
    bare(ch, req, addr)?;
    let msg = AuxMsg {
        request: req,
        address: addr,
        size: data.len(),
    };
    match i2c_msg(ch, &msg, data, &mut [])? {
        n if n == data.len() => Ok(()),
        _ => Err(AuxError::Short),
    }
}

/// I2C read of `buf.len()` bytes from `addr` with MOT, continuing short
/// replies (`drm_dp_i2c_drain_msg`).
fn i2c_read_mot(ch: &mut impl AuxChannel, addr: u32, buf: &mut [u8]) -> Result<(), AuxError> {
    let req = request::I2C_READ | request::I2C_MOT;
    bare(ch, req, addr)?;
    let mut done = 0;
    let mut stalls = 0;
    while done < buf.len() {
        let want = (buf.len() - done).min(MAX_PAYLOAD);
        let msg = AuxMsg {
            request: req,
            address: addr,
            size: want,
        };
        let out = buf.get_mut(done..done + want).ok_or(AuxError::BadRequest)?;
        match i2c_msg(ch, &msg, &[], out)? {
            0 => {
                stalls += 1;
                if stalls >= I2C_DEFER_TRIES {
                    return Err(AuxError::Retries);
                }
            }
            n => done += n.min(want),
        }
    }
    Ok(())
}

/// Read EDID block `block` (E-DDC: segment `block / 2`, offset 0 or 128).
pub fn read_edid_block(ch: &mut impl AuxChannel, block: u8) -> Result<[u8; EDID_BLOCK], AuxError> {
    let mut out = [0u8; EDID_BLOCK];
    let segment = block / 2;
    let offset = (block % 2) * 128;
    let res = (|| {
        if segment != 0 {
            i2c_write_mot(ch, EDID_SEGMENT_ADDR, &[segment])?;
        }
        i2c_write_mot(ch, EDID_I2C_ADDR, &[offset])?;
        i2c_read_mot(ch, EDID_I2C_ADDR, &mut out)
    })();
    // Close the transaction whatever happened (drm_dp_i2c_xfer).
    let stop = bare(ch, request::I2C_READ, EDID_I2C_ADDR);
    res.and(stop).map(|()| out)
}
