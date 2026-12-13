//! Indirect buffers and the copy / fill packets: si_dma.c
//! `si_dma_ring_emit_ib`, `si_dma_ring_pad_ib`, `si_dma_emit_copy_buffer`,
//! `si_dma_emit_fill_buffer` and `si_dma_buffer_funcs`. MIT, see `super`.
use alloc::vec::Vec;

use super::{packet, split_addr, SdmaError};
use crate::reg::fits_40_bits;

/// Largest COPY (`copy_max_bytes`).
pub const MAX_COPY_BYTES: u32 = 0xF_FFF8;
/// Largest CONSTANT_FILL (`fill_max_bytes`).
pub const MAX_FILL_BYTES: u32 = 0xF_FFF8;
/// Largest IB: the length field is 20 bits.
const MAX_IB_DWORDS: u32 = 0xF_FFFF;

/// `DMA_IB_PACKET(cmd, vmid, n)`.
const fn ib_header(cmd: u32, vmid: u32, n: u32) -> u32 {
    ((cmd & 0xF) << 28) | ((vmid & 0xF) << 20) | (n & 0xF_FFFF)
}

/// Five NOPs, then INDIRECT_BUFFER for `len_dw` dwords at `addr` (VMID 0).
///
/// The packet must end on an 8-dword boundary of the ring: placed at an
/// 8-aligned ring position, as every [`super::SdmaRing::submit`] starts,
/// these eight dwords end on one (Linux pads until `wptr & 7 == 5`).
pub fn ib_packets(addr: u64, len_dw: u32) -> Result<[u32; 8], SdmaError> {
    if !fits_40_bits(addr) {
        return Err(SdmaError::AddressTooHigh);
    }
    if addr & 0x1F != 0 {
        return Err(SdmaError::Misaligned);
    }
    if len_dw == 0 {
        return Err(SdmaError::Empty);
    }
    if len_dw > MAX_IB_DWORDS {
        return Err(SdmaError::TooLong);
    }
    let nop = packet::NOP_DWORD;
    Ok([
        nop,
        nop,
        nop,
        nop,
        nop,
        ib_header(packet::INDIRECT_BUFFER, 0, 0),
        addr as u32,
        (len_dw << 12) | ((addr >> 32) & 0xFF) as u32,
    ])
}

/// Pad an IB with NOPs to a multiple of 8 dwords.
pub fn pad_ib(ib: &mut Vec<u32>) {
    while !ib.len().is_multiple_of(8) {
        ib.push(packet::NOP_DWORD);
    }
}

/// Byte COPY of `bytes` from `src` to `dst`.
pub fn copy_packet(src: u64, dst: u64, bytes: u32) -> Result<[u32; 5], SdmaError> {
    if !fits_40_bits(src) || !fits_40_bits(dst) {
        return Err(SdmaError::AddressTooHigh);
    }
    if bytes == 0 {
        return Err(SdmaError::Empty);
    }
    if bytes > MAX_COPY_BYTES {
        return Err(SdmaError::TooLong);
    }
    Ok([
        packet::header_b(packet::COPY, bytes),
        dst as u32,
        src as u32,
        ((dst >> 32) & 0xFF) as u32,
        ((src >> 32) & 0xFF) as u32,
    ])
}

/// CONSTANT_FILL of `bytes` (whole dwords) at `dst` with `value`.
pub fn fill_packet(dst: u64, value: u32, bytes: u32) -> Result<[u32; 4], SdmaError> {
    let [lo, hi] = split_addr(dst)?;
    if !bytes.is_multiple_of(4) {
        return Err(SdmaError::Misaligned);
    }
    if bytes == 0 {
        return Err(SdmaError::Empty);
    }
    if bytes > MAX_FILL_BYTES {
        return Err(SdmaError::TooLong);
    }
    Ok([
        packet::header(packet::CONSTANT_FILL, bytes / 4),
        lo,
        value,
        hi << 16,
    ])
}
