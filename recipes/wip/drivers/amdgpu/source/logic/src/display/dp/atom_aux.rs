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
//! The AUX channel through the VBIOS ProcessAuxChannelTransaction table.
//!
//! Ported from `amdgpu_atombios_dp_process_aux_ch` (atombios_dp.c, MIT,
//! notice above): the request goes into the interpreter's scratch area at
//! byte 4, the reply comes back at byte 20, and the v2 parameter block
//! names both offsets, the AUX channel (the DDC line's I2C ID), the HPD
//! pin and the delay; the table writes the reply status and length into
//! it. `copy_swap` is a plain copy on little-endian hosts.
use alloc::vec::Vec;

use super::aux::{encode, AuxChannel, AuxError, AuxMsg, AuxReply, MAX_PAYLOAD};
use crate::atom::{AtomHost, Interpreter};
use crate::display::atom_args::{cmd, pack};

/// Byte offset of the request in the scratch area (`scratch + 1`).
pub const REQUEST_OFFSET: u16 = 4;
/// Byte offset of the reply in the scratch area.
pub const REPLY_OFFSET: u16 = 20;
/// Scratch bytes the call needs: request (20) and reply (16) areas.
const SCRATCH_NEEDED: usize = REPLY_OFFSET as usize + MAX_PAYLOAD;
/// `AMDGPU_HPD_NONE`.
pub const HPD_NONE: u8 = 0xFF;

/// ucReplyStatus values that are errors.
const STATUS_TIMEOUT: u8 = 1;
const STATUS_FLAGS: u8 = 2;
const STATUS_ERROR: u8 = 3;

/// AUX_CONTROL of the six AUX blocks (not evenly spaced), as the Mac Pro's
/// VBIOS table addresses them.
const AUX_CONTROL: [u32; 6] = [0x1880, 0x1894, 0x18A8, 0x18C0, 0x18D4, 0x18E8];
/// DC_GPIO_DDC1_MASK; the other pads follow every 4 registers.
const DDC1_MASK: u32 = 0x194C;
/// Most distinct failures [`AtomAux`] remembers.
pub const MAX_FAILURES: usize = 8;

/// The registers behind one AUX channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuxRegs {
    /// DC_GPIO_DDCn_MASK: bit 16 puts the pad in AUX mode.
    pub pad: u32,
    /// AUX_CONTROL: enable (bit 0), HPD select (bits 22:20).
    pub control: u32,
    /// AUX_SW_CONTROL.
    pub sw_control: u32,
    /// AUX_SW_STATUS, see [`status_names`].
    pub sw_status: u32,
}

/// The registers the VBIOS table uses for `channel_id` (`I2cBus::i2c_id`:
/// its low nibble is the AUX block).
pub fn aux_regs(channel_id: u8) -> Option<AuxRegs> {
    let n = channel_id & 0xF;
    let control = *AUX_CONTROL.get(usize::from(n))?;
    Some(AuxRegs {
        pad: DDC1_MASK + 4 * u32::from(n),
        control,
        sw_control: control + 1,
        sw_status: control + 4,
    })
}

/// The set AUX_SW_STATUS flags by name. The table answers "flags not
/// zero" for any of them but DONE, a plain RX_TIMEOUT included.
pub fn status_names(sw_status: u32) -> Vec<&'static str> {
    const NAMES: [(u32, &str); 14] = [
        (0, "DONE"),
        (7, "RX_TIMEOUT"),
        (8, "RX_OVERFLOW"),
        (9, "HPD_DISCON"),
        (10, "RX_PARTIAL_BYTE"),
        (11, "NON_AUX_MODE"),
        (12, "RX_MIN_COUNT_VIOL"),
        (14, "RX_INVALID_STOP"),
        (17, "RX_SYNC_INVALID_L"),
        (18, "RX_SYNC_INVALID_H"),
        (19, "RX_INVALID_START"),
        (20, "RX_RECV_NO_DET"),
        (22, "RX_RECV_INVALID_H"),
        (23, "RX_RECV_INVALID_V"),
    ];
    NAMES
        .iter()
        .filter(|(bit, _)| sw_status & 1 << bit != 0)
        .map(|&(_, name)| name)
        .collect()
}

/// A failed transaction with the registers it left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuxFailure {
    /// What the table reported.
    pub error: AuxError,
    /// AUX_SW_STATUS.
    pub sw_status: u32,
    /// AUX_CONTROL.
    pub control: u32,
    /// AUX_SW_CONTROL.
    pub sw_control: u32,
    /// DC_GPIO_DDCn_MASK.
    pub pad: u32,
    /// Transactions that failed with this error and status.
    pub count: u32,
}

/// PROCESS_AUX_CHANNEL_TRANSACTION_PARAMETERS_V2 for one call.
pub fn aux_args(channel_id: u8, hpd: u8, delay_us: u8) -> [u8; 8] {
    let [r0, r1] = REQUEST_OFFSET.to_le_bytes();
    let [o0, o1] = REPLY_OFFSET.to_le_bytes();
    [r0, r1, o0, o1, channel_id, delay_us / 10, 0, hpd]
}

/// Decode the parameter block after the call: the reply byte (ack in its
/// high nibble) and the reply length, or the table's error.
pub fn aux_result(args: &[u8; 8]) -> Result<(u8, usize), AuxError> {
    match args[5] {
        STATUS_TIMEOUT => Err(AuxError::Timeout),
        STATUS_FLAGS => Err(AuxError::Flags),
        STATUS_ERROR => Err(AuxError::Hardware),
        ack => Ok((ack >> 4, usize::from(args[6]))),
    }
}

fn write_bytes(scratch: &mut [u32], at: usize, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        let pos = at + i;
        if let Some(w) = scratch.get_mut(pos / 4) {
            let shift = (pos % 4) * 8;
            *w = *w & !(0xFF << shift) | u32::from(b) << shift;
        }
    }
}

fn read_bytes(scratch: &[u32], at: usize, out: &mut [u8]) {
    for (i, o) in out.iter_mut().enumerate() {
        let pos = at + i;
        *o = scratch
            .get(pos / 4)
            .map_or(0, |w| (w >> ((pos % 4) * 8)) as u8);
    }
}

/// ATOM_DP_ACTION_GET_SINK_TYPE.
const DP_ACTION_GET_SINK_TYPE: u8 = 1;

/// DP_ENCODER_SERVICE_PARAMETERS for GET_SINK_TYPE on AUX `channel_id`
/// (`amdgpu_atombios_dp_get_sinktype`).
pub fn sink_type_args(channel_id: u8) -> [u8; 8] {
    [0, 0, channel_id, DP_ACTION_GET_SINK_TYPE, 0, 0, 0, 0]
}

fn ps_bytes(ps: &[u32]) -> [u8; 8] {
    let mut out = [0u8; 8];
    for (i, b) in out.iter_mut().enumerate() {
        *b = ps.get(i / 4).map_or(0, |w| (w >> ((i % 4) * 8)) as u8);
    }
    out
}

/// One DP connector's AUX channel.
pub struct AtomAux<'i, 'a, H: AtomHost> {
    interp: &'i mut Interpreter<'a>,
    host: &'i mut H,
    channel_id: u8,
    hpd: u8,
    failures: Vec<AuxFailure>,
}

impl<'i, 'a, H: AtomHost> AtomAux<'i, 'a, H> {
    /// The channel of the DDC line `channel_id` (`I2cBus::i2c_id`) and HPD
    /// pin `hpd` (0-based, [`HPD_NONE`] if none).
    pub fn new(interp: &'i mut Interpreter<'a>, host: &'i mut H, channel_id: u8, hpd: u8) -> Self {
        Self {
            interp,
            host,
            channel_id,
            hpd,
            failures: Vec::new(),
        }
    }

    /// The distinct failures so far (by error and status), oldest first,
    /// at most [`MAX_FAILURES`].
    pub fn failures(&self) -> &[AuxFailure] {
        &self.failures
    }

    fn record(&mut self, error: AuxError) {
        let Some(r) = aux_regs(self.channel_id) else {
            return;
        };
        let sw_status = self.host.reg_read(r.sw_status);
        let seen = |f: &&mut AuxFailure| f.error == error && f.sw_status == sw_status;
        if let Some(f) = self.failures.iter_mut().find(seen) {
            f.count = f.count.saturating_add(1);
        } else if self.failures.len() < MAX_FAILURES {
            let failure = AuxFailure {
                error,
                sw_status,
                control: self.host.reg_read(r.control),
                sw_control: self.host.reg_read(r.sw_control),
                pad: self.host.reg_read(r.pad),
                count: 1,
            };
            self.failures.push(failure);
        }
    }
}

impl<H: AtomHost> AtomAux<'_, '_, H> {
    /// What the VBIOS says is on the far end: a CONNECTOR_OBJECT_ID_*
    /// (19 DisplayPort, 20 eDP; others are DP-to-legacy dongles), from
    /// DPEncoderService's ucStatus.
    pub fn sink_type(&mut self) -> Result<u8, AuxError> {
        let mut ps = pack(&sink_type_args(self.channel_id));
        self.interp
            .execute_table(self.host, cmd::DP_ENCODER_SERVICE, &mut ps)
            .map_err(|_| AuxError::Channel)?;
        Ok(ps_bytes(&ps)[4])
    }
}

impl<H: AtomHost> AuxChannel for AtomAux<'_, '_, H> {
    fn transfer(
        &mut self,
        msg: &AuxMsg,
        data: &[u8],
        buf: &mut [u8],
    ) -> Result<AuxReply, AuxError> {
        let tx = encode(msg, data)?;
        let scratch = self.interp.scratch_mut();
        if scratch.len() * 4 < SCRATCH_NEEDED {
            return Err(AuxError::Channel);
        }
        write_bytes(scratch, usize::from(REQUEST_OFFSET), &tx);
        let args = aux_args(self.channel_id, self.hpd, 0);
        let mut ps = pack(&args);
        self.interp
            .execute_table(self.host, cmd::PROCESS_AUX_CHANNEL_TRANSACTION, &mut ps)
            .map_err(|_| AuxError::Channel)?;
        let (reply, len) = aux_result(&ps_bytes(&ps)).inspect_err(|&e| self.record(e))?;
        if msg.is_write() {
            return Ok(AuxReply {
                reply,
                len: msg.size,
            });
        }
        let len = len.min(msg.size).min(buf.len());
        let out = buf.get_mut(..len).ok_or(AuxError::BadRequest)?;
        read_bytes(self.interp.scratch(), usize::from(REPLY_OFFSET), out);
        Ok(AuxReply { reply, len })
    }

    fn delay_us(&mut self, us: u32) {
        self.host.udelay(us);
    }
}
