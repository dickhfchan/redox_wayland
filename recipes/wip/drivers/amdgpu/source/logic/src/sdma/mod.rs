/*
 * Copyright 2015 Advanced Micro Devices, Inc.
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
//! The SI async DMA engines: packets, start/stop and the fence + trap
//! that M3 uses as its test interrupt (the engine needs no firmware).
//!
//! Ported from Linux amdgpu (MIT, notice above): si_dma.c
//! `si_dma_start`, `si_dma_stop`, `si_dma_ring_emit_fence`,
//! `si_dma_ring_test_ring`, `si_dma_set_trap_irq_state`,
//! `si_dma_process_trap_irq`, amdgpu_ring.c `amdgpu_ring_commit`
//! (NOP padding), and the IB / copy / fill packets of `si_dma_ring_emit_ib`
//! and `si_dma_buffer_funcs`. Register numbers, fields and packets from sid.h.
mod ib;
mod ring;

pub use ib::{copy_packet, fill_packet, ib_packets, pad_ib, MAX_COPY_BYTES, MAX_FILL_BYTES};
pub use ring::{SdmaInit, SdmaRing, Submission};

use crate::ih::{classify, IrqSource, IvEntry};
use crate::reg::{fits_40_bits, RegWrite};

/// Register numbers and fields (sid.h), for instance 0.
pub mod regs {
    /// DMA_RB_CNTL.
    pub const DMA_RB_CNTL: u32 = 0x3400;
    /// DMA_RB_BASE (ring address >> 8).
    pub const DMA_RB_BASE: u32 = 0x3401;
    /// DMA_RB_RPTR (bytes).
    pub const DMA_RB_RPTR: u32 = 0x3402;
    /// DMA_RB_WPTR (bytes).
    pub const DMA_RB_WPTR: u32 = 0x3403;
    /// DMA_RB_RPTR_ADDR_HI (bits 39:32 of the rptr writeback).
    pub const DMA_RB_RPTR_ADDR_HI: u32 = 0x3407;
    /// DMA_RB_RPTR_ADDR_LO.
    pub const DMA_RB_RPTR_ADDR_LO: u32 = 0x3408;
    /// DMA_IB_CNTL.
    pub const DMA_IB_CNTL: u32 = 0x3409;
    /// DMA_CNTL.
    pub const DMA_CNTL: u32 = 0x340B;
    /// DMA_STATUS_REG.
    pub const DMA_STATUS_REG: u32 = 0x340D;
    /// DMA_SEM_INCOMPLETE_TIMER_CNTL.
    pub const DMA_SEM_INCOMPLETE_TIMER_CNTL: u32 = 0x3411;
    /// DMA_SEM_WAIT_FAIL_TIMER_CNTL.
    pub const DMA_SEM_WAIT_FAIL_TIMER_CNTL: u32 = 0x3412;

    /// DMA_RB_CNTL.DMA_RB_ENABLE.
    pub const RB_ENABLE: u32 = 1 << 0;
    /// DMA_RB_CNTL.DMA_RPTR_WRITEBACK_ENABLE.
    pub const RPTR_WRITEBACK_ENABLE: u32 = 1 << 12;
    /// DMA_IB_CNTL.DMA_IB_ENABLE.
    pub const IB_ENABLE: u32 = 1 << 0;
    /// DMA_IB_CNTL.CMD_VMID_FORCE.
    pub const CMD_VMID_FORCE: u32 = 1 << 31;
    /// DMA_CNTL.TRAP_ENABLE.
    pub const TRAP_ENABLE: u32 = 1 << 0;
    /// DMA_CNTL.CTXEMPTY_INT_ENABLE.
    pub const CTXEMPTY_INT_ENABLE: u32 = 1 << 28;
    /// DMA_STATUS_REG.DMA_IDLE.
    pub const DMA_IDLE: u32 = 1 << 0;
}

/// Async DMA packets (sid.h).
pub mod packet {
    /// DMA_PACKET_WRITE.
    pub const WRITE: u32 = 0x2;
    /// DMA_PACKET_COPY.
    pub const COPY: u32 = 0x3;
    /// DMA_PACKET_INDIRECT_BUFFER.
    pub const INDIRECT_BUFFER: u32 = 0x4;
    /// DMA_PACKET_CONSTANT_FILL.
    pub const CONSTANT_FILL: u32 = 0xD;
    /// DMA_PACKET_FENCE.
    pub const FENCE: u32 = 0x6;
    /// DMA_PACKET_TRAP.
    pub const TRAP: u32 = 0x7;
    /// DMA_PACKET_NOP.
    pub const NOP: u32 = 0xF;
    /// `DMA_PACKET(NOP, 0, 0, 0, 0)`, the ring's padding.
    pub const NOP_DWORD: u32 = header(NOP, 0);

    /// `DMA_PACKET(cmd, 0, 0, 0, n)`.
    pub const fn header(cmd: u32, n: u32) -> u32 {
        ((cmd & 0xF) << 28) | (n & 0xF_FFFF)
    }

    /// `DMA_PACKET(cmd, 1, 0, 0, n)`: b set (COPY: byte copy).
    pub const fn header_b(cmd: u32, n: u32) -> u32 {
        header(cmd, n) | (1 << 26)
    }
}

/// Register offset of each engine (si_enums.h DMAn_REGISTER_OFFSET).
pub const INSTANCE_OFFSETS: [u32; 2] = [0x000, 0x200];
/// Submissions are padded to this many dwords (`align_mask` 0xf).
pub const ALIGN_DWORDS: u32 = 16;

/// Why a DMA ring operation was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdmaError {
    /// Not engine 0 or 1.
    BadInstance,
    /// Ring size is not a power of two from 1 KiB to 256 KiB.
    BadRingSize,
    /// An address is not aligned as its field needs.
    Misaligned,
    /// An address does not fit in 40 bits.
    AddressTooHigh,
    /// Nothing to submit, copy or fill.
    Empty,
    /// More than one packet or IB can carry.
    TooLong,
    /// Not enough free space between wptr and rptr.
    RingFull,
}

/// `reg` of engine `instance`.
pub(crate) fn instance_reg(instance: usize, reg: u32) -> Option<u32> {
    INSTANCE_OFFSETS.get(instance).map(|o| reg + o)
}

/// Low dword (4-byte aligned) and bits 39:32 of a packet address.
fn split_addr(addr: u64) -> Result<[u32; 2], SdmaError> {
    if !fits_40_bits(addr) {
        return Err(SdmaError::AddressTooHigh);
    }
    if addr & 3 != 0 {
        return Err(SdmaError::Misaligned);
    }
    Ok([addr as u32, ((addr >> 32) & 0xFF) as u32])
}

/// `si_dma_ring_emit_fence` (32-bit seq) followed by its TRAP.
pub fn fence_trap(addr: u64, seq: u32) -> Result<[u32; 5], SdmaError> {
    let [lo, hi] = split_addr(addr)?;
    Ok([
        packet::header(packet::FENCE, 0),
        lo,
        hi,
        seq,
        packet::header(packet::TRAP, 0),
    ])
}

/// One-dword WRITE, as `si_dma_ring_test_ring` uses.
pub fn write_packet(addr: u64, value: u32) -> Result<[u32; 4], SdmaError> {
    let [lo, hi] = split_addr(addr)?;
    Ok([packet::header(packet::WRITE, 1), lo, hi, value])
}

/// `si_dma_stop` plus the trap disable, from the current register values.
pub fn stop_writes(instance: usize, rb_cntl: u32, dma_cntl: u32) -> Option<[RegWrite; 2]> {
    Some([
        RegWrite::new(
            instance_reg(instance, regs::DMA_RB_CNTL)?,
            rb_cntl & !regs::RB_ENABLE,
        ),
        RegWrite::new(
            instance_reg(instance, regs::DMA_CNTL)?,
            dma_cntl & !regs::TRAP_ENABLE,
        ),
    ])
}

/// How many of `entries` are traps of engine `instance` (src 224 / 244).
pub fn count_traps(entries: &[IvEntry], instance: u8) -> usize {
    entries
        .iter()
        .filter(|e| classify(e) == IrqSource::DmaTrap { instance })
        .count()
}
