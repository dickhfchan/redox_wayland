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
//! DisplayPort AUX channel messages.
//!
//! The request header follows `amdgpu_atombios_dp_aux_transfer`
//! (atombios_dp.c, MIT, notice above): address bytes, then the request
//! nibble with address bits 19:16, then `size - 1` with the header length
//! (3 for a bare address) in the high nibble, which the ATOM table reads.
//! Request and reply codes are the DisplayPort ones (`drm_dp.h`).
use alloc::vec::Vec;
use core::fmt;

/// Most payload bytes one AUX transaction carries.
pub const MAX_PAYLOAD: usize = 16;
/// Header bytes before a write's payload.
pub const HEADER_LEN: usize = 4;
/// A bare-address transaction's header length, as the ATOM table wants it.
const BARE_ADDRESS_LEN: u8 = 3;

/// Request codes (`DP_AUX_*`).
pub mod request {
    /// I2C-over-AUX write.
    pub const I2C_WRITE: u8 = 0x0;
    /// I2C-over-AUX read.
    pub const I2C_READ: u8 = 0x1;
    /// Middle-of-transaction: no I2C stop after this one.
    pub const I2C_MOT: u8 = 0x4;
    /// DPCD write.
    pub const NATIVE_WRITE: u8 = 0x8;
    /// DPCD read.
    pub const NATIVE_READ: u8 = 0x9;
}

/// Reply codes, in the low nibble of the reply (`DP_AUX_*_REPLY_*`).
pub mod reply {
    /// Native ACK.
    pub const NATIVE_ACK: u8 = 0x0;
    /// Native NACK.
    pub const NATIVE_NACK: u8 = 0x1;
    /// Native DEFER.
    pub const NATIVE_DEFER: u8 = 0x2;
    /// Native reply bits.
    pub const NATIVE_MASK: u8 = 0x3;
    /// I2C ACK.
    pub const I2C_ACK: u8 = 0x0;
    /// I2C NACK.
    pub const I2C_NACK: u8 = 0x4;
    /// I2C DEFER.
    pub const I2C_DEFER: u8 = 0x8;
    /// I2C reply bits.
    pub const I2C_MASK: u8 = 0xC;
}

/// One AUX transaction (`struct drm_dp_aux_msg` without its buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuxMsg {
    /// Request code, with [`request::I2C_MOT`] for I2C.
    pub request: u8,
    /// DPCD address (20 bits) or 7-bit I2C address.
    pub address: u32,
    /// Payload bytes to send or to read, 0..=[`MAX_PAYLOAD`].
    pub size: usize,
}

impl AuxMsg {
    /// A write: the payload is sent.
    pub fn is_write(&self) -> bool {
        self.request & !request::I2C_MOT & 1 == 0
    }

    /// An I2C-over-AUX transaction.
    pub fn is_i2c(&self) -> bool {
        self.request & request::NATIVE_WRITE == 0
    }
}

/// What the sink answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuxReply {
    /// Reply nibble ([`reply`]).
    pub reply: u8,
    /// Bytes read (reads), or the message size (accepted writes).
    pub len: usize,
}

/// Why a transaction got no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxError {
    /// No reply in time (nothing connected, or a sink asleep).
    Timeout,
    /// The ATOM table reported "flags not zero".
    Flags,
    /// The ATOM table reported an error.
    Hardware,
    /// The request is malformed (size over 16, write data mismatch,
    /// unknown request code).
    BadRequest,
    /// The sink NACKed (natively or on I2C).
    Nack,
    /// The sink kept deferring, or kept answering short.
    Retries,
    /// The reply was shorter than asked (native reads).
    Short,
    /// The channel cannot run (no ATOM table, no scratch, table failed).
    Channel,
}

impl fmt::Display for AuxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Timeout => "AUX timeout",
            Self::Flags => "AUX flags not zero",
            Self::Hardware => "AUX error",
            Self::BadRequest => "bad AUX request",
            Self::Nack => "AUX NACK",
            Self::Retries => "AUX: too many retries",
            Self::Short => "AUX short reply",
            Self::Channel => "AUX channel unusable",
        })
    }
}

/// An AUX channel. Implemented over the ATOM table by
/// [`super::atom_aux::AtomAux`], and by fake sinks in tests.
pub trait AuxChannel {
    /// Run one transaction: send `data` (writes, `data.len() == msg.size`),
    /// receive up to `msg.size` bytes into `buf` (reads).
    fn transfer(&mut self, msg: &AuxMsg, data: &[u8], buf: &mut [u8])
        -> Result<AuxReply, AuxError>;
    /// Wait `us` microseconds.
    fn delay_us(&mut self, us: u32);
}

/// The bytes sent for `msg`: header, then the payload of a write.
pub fn encode(msg: &AuxMsg, data: &[u8]) -> Result<Vec<u8>, AuxError> {
    let known = matches!(
        msg.request & !request::I2C_MOT,
        request::I2C_WRITE | request::I2C_READ
    ) || matches!(msg.request, request::NATIVE_WRITE | request::NATIVE_READ);
    if !known || msg.size > MAX_PAYLOAD || msg.address > 0xF_FFFF {
        return Err(AuxError::BadRequest);
    }
    let write = msg.is_write();
    if write && data.len() != msg.size {
        return Err(AuxError::BadRequest);
    }
    let [a0, a1, a2, _] = msg.address.to_le_bytes();
    let size = msg.size as u8;
    let len_nibble = match (size, write) {
        (0, _) => BARE_ADDRESS_LEN,
        (n, true) => HEADER_LEN as u8 + n,
        (_, false) => HEADER_LEN as u8,
    };
    // The C stores `tx_size << 4` in a u8: a write of 12 or more bytes keeps
    // only the low nibble of its length, and so does this u8 shift.
    let mut v = Vec::with_capacity(HEADER_LEN + msg.size);
    v.extend_from_slice(&[
        a0,
        a1,
        msg.request << 4 | (a2 & 0xF),
        size.saturating_sub(1) | len_nibble << 4,
    ]);
    if write {
        v.extend_from_slice(data);
    }
    Ok(v)
}
