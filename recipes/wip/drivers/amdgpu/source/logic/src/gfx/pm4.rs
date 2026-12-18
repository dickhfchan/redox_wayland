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
//! SI PM4 packets for the graphics ring.
//!
//! Ported from Linux amdgpu (MIT, notice above): sid.h `PACKET3`,
//! `PACKET2`, the packet 3 opcodes and fields and the SET_*_REG ranges;
//! gfx_v6_0.c `gfx_v6_0_ring_test_ring` / `_test_ib` (packet content),
//! `gfx_v6_0_ring_emit_ib`, `gfx_v6_0_ring_emit_fence`,
//! `gfx_v6_0_ring_emit_vgt_flush`, `gfx_v6_ring_emit_cntxcntl`,
//! `gfx_v6_0_ring_emit_wreg`, `gfx_v6_0_emit_mem_sync`, the ME_INITIALIZE
//! part of `gfx_v6_0_cp_gfx_start`; si.c `si_flush_hdp` /
//! `si_invalidate_hdp` (ring form); amdgpu_ib.c `amdgpu_ib_schedule` (the
//! frame a job-less IB test emits). Big-endian swap bits are not ported.
use alloc::vec::Vec;

use crate::reg::fits_40_bits;

/// Why a graphics packet or ring operation was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GfxError {
    /// Register outside the SET_*_REG range of the packet.
    RegOutOfRange {
        /// The first register that is out of range.
        reg: u32,
    },
    /// No body, no dwords, or a zero count.
    Empty,
    /// More than a packet or IB can carry.
    TooLong,
    /// An address is not aligned as its field needs.
    Misaligned,
    /// An address does not fit in 40 bits.
    AddressTooHigh,
    /// VMID above 15.
    BadVmid,
    /// Ring size not a power of two from 4 KiB to 1 MiB.
    BadRingSize,
    /// Not enough free space between wptr and rptr.
    RingFull,
}

/// `CP_PACKET2`: a type-2 filler packet, the gfx ring's NOP.
pub const CP_PACKET2: u32 = 0x8000_0000;
/// `gfx_v6_0_ring_funcs_gfx.nop`.
pub const GFX_NOP: u32 = CP_PACKET2;
/// Gfx ring submissions are padded to this many dwords (`align_mask` 0xff).
pub const GFX_ALIGN_DWORDS: u32 = 256;

/// First register of SET_CONFIG_REG.
pub const SET_CONFIG_REG_START: u32 = 0x2000;
/// End (exclusive) of SET_CONFIG_REG.
pub const SET_CONFIG_REG_END: u32 = 0x2C00;
/// First register of SET_CONTEXT_REG.
pub const SET_CONTEXT_REG_START: u32 = 0xA000;
/// End (exclusive) of SET_CONTEXT_REG.
pub const SET_CONTEXT_REG_END: u32 = 0xA400;

/// Largest `n` of a PACKET3 header (14 bits).
const MAX_COUNT: u32 = 0x3FFF;
/// Largest IB, in dwords (IB_SIZE is 20 bits).
const MAX_IB_DWORDS: u32 = 0xF_FFFF;

/// Packet 3 opcodes (sid.h).
pub mod op {
    /// PACKET3_NOP.
    pub const NOP: u32 = 0x10;
    /// PACKET3_SET_BASE.
    pub const SET_BASE: u32 = 0x11;
    /// PACKET3_CLEAR_STATE.
    pub const CLEAR_STATE: u32 = 0x12;
    /// PACKET3_CONTEXT_CONTROL.
    pub const CONTEXT_CONTROL: u32 = 0x28;
    /// PACKET3_INDIRECT_BUFFER_CONST (CE IB).
    pub const INDIRECT_BUFFER_CONST: u32 = 0x31;
    /// PACKET3_WRITE_DATA.
    pub const WRITE_DATA: u32 = 0x37;
    /// PACKET3_INDIRECT_BUFFER.
    pub const INDIRECT_BUFFER: u32 = 0x3F;
    /// PACKET3_SURFACE_SYNC.
    pub const SURFACE_SYNC: u32 = 0x43;
    /// PACKET3_ME_INITIALIZE.
    pub const ME_INITIALIZE: u32 = 0x44;
    /// PACKET3_EVENT_WRITE.
    pub const EVENT_WRITE: u32 = 0x46;
    /// PACKET3_EVENT_WRITE_EOP.
    pub const EVENT_WRITE_EOP: u32 = 0x47;
    /// PACKET3_PREAMBLE_CNTL.
    pub const PREAMBLE_CNTL: u32 = 0x4A;
    /// PACKET3_SET_CONFIG_REG.
    pub const SET_CONFIG_REG: u32 = 0x68;
    /// PACKET3_SET_CONTEXT_REG.
    pub const SET_CONTEXT_REG: u32 = 0x69;
    /// PACKET3_SWITCH_BUFFER.
    pub const SWITCH_BUFFER: u32 = 0x8B;
}

/// Packet fields (sid.h, gfx_6_0_sh_mask.h).
pub mod field {
    /// PACKET3_PREAMBLE_BEGIN_CLEAR_STATE.
    pub const PREAMBLE_BEGIN_CLEAR_STATE: u32 = 2 << 28;
    /// PACKET3_PREAMBLE_END_CLEAR_STATE.
    pub const PREAMBLE_END_CLEAR_STATE: u32 = 3 << 28;
    /// SET_BASE index CE_PARTITION_BASE (`PACKET3_BASE_INDEX(3)`).
    pub const CE_PARTITION_BASE: u32 = 3;
    /// `PACKET3_ME_INITIALIZE_DEVICE_ID(1)`.
    pub const ME_INITIALIZE_DEVICE_ID_1: u32 = 1 << 16;
    /// Event VGT_FLUSH.
    pub const VGT_FLUSH: u32 = 36;
    /// Event CACHE_FLUSH_AND_INV_TS_EVENT.
    pub const CACHE_FLUSH_AND_INV_TS_EVENT: u32 = 20;
    /// `EVENT_INDEX(x)`.
    pub const fn event_index(x: u32) -> u32 {
        x << 8
    }
    /// SURFACE_SYNC: TCL1 | TC | SH_KCACHE | SH_ICACHE action enables.
    pub const SURFACE_SYNC_ACTIONS: u32 = (1 << 22) | (1 << 23) | (1 << 27) | (1 << 29);
    /// CP_EOP_DONE_DATA_CNTL.DATA_SEL shift.
    pub const EOP_DATA_SEL_SHIFT: u32 = 29;
    /// CP_EOP_DONE_DATA_CNTL.INT_SEL shift.
    pub const EOP_INT_SEL_SHIFT: u32 = 24;
    /// WRITE_DATA_ENGINE_SEL(1) (PFP, used on the gfx ring) | DST_SEL(0).
    pub const WRITE_DATA_PFP_TO_REG: u32 = 1 << 30;
}

/// Registers the ring packets target (bif_3_0_d.h, oss_1_0_d.h, gfx_6_0_d.h).
mod regs {
    pub const SCRATCH_REG0: u32 = 0x2140;
    pub const CP_COHER_CNTL2: u32 = 0x217A;
    pub const HDP_MEM_COHERENCY_FLUSH_CNTL: u32 = 0x1520;
    pub const HDP_DEBUG0: u32 = 0xBCC;
}

/// `PACKET3(op, n)`: a type-3 header whose body is `n + 1` dwords.
pub const fn packet3(op: u32, n: u32) -> u32 {
    (3 << 30) | ((op & 0xFF) << 8) | ((n & MAX_COUNT) << 16)
}

/// `PACKET2(v)`.
pub const fn packet2(v: u32) -> u32 {
    CP_PACKET2 | (v & 0x3FFF_FFFF)
}

/// A PACKET3 header for a body of `body_dwords` (1 to 0x4000).
pub fn header(op: u32, body_dwords: usize) -> Result<u32, GfxError> {
    let n = u32::try_from(body_dwords)
        .map_err(|_| GfxError::TooLong)?
        .checked_sub(1)
        .ok_or(GfxError::Empty)?;
    if n > MAX_COUNT {
        return Err(GfxError::TooLong);
    }
    Ok(packet3(op, n))
}

fn range_offset(reg: u32, start: u32, end: u32) -> Result<u32, GfxError> {
    if (start..end).contains(&reg) {
        Ok(reg - start)
    } else {
        Err(GfxError::RegOutOfRange { reg })
    }
}

/// `reg - PACKET3_SET_CONFIG_REG_START`, if `reg` is a config register.
pub fn config_reg_offset(reg: u32) -> Result<u32, GfxError> {
    range_offset(reg, SET_CONFIG_REG_START, SET_CONFIG_REG_END)
}

/// `reg - PACKET3_SET_CONTEXT_REG_START`, if `reg` is a context register.
pub fn context_reg_offset(reg: u32) -> Result<u32, GfxError> {
    range_offset(reg, SET_CONTEXT_REG_START, SET_CONTEXT_REG_END)
}

/// `[PACKET3(op, len), offset, values..]` if the run ends before `end`.
fn set_reg(op: u32, offset: u32, end: u32, reg: u32, values: &[u32]) -> Result<Vec<u32>, GfxError> {
    let len = u32::try_from(values.len()).map_err(|_| GfxError::TooLong)?;
    if len == 0 {
        return Err(GfxError::Empty);
    }
    let last = reg.saturating_add(len - 1);
    if last >= end {
        return Err(GfxError::RegOutOfRange { reg: end });
    }
    let mut d = Vec::with_capacity(values.len() + 2);
    d.push(header(op, values.len() + 1)?);
    d.push(offset);
    d.extend_from_slice(values);
    Ok(d)
}

/// SET_CONFIG_REG writing `values` to `reg` and the registers after it.
pub fn set_config_reg(reg: u32, values: &[u32]) -> Result<Vec<u32>, GfxError> {
    let offset = config_reg_offset(reg)?;
    set_reg(op::SET_CONFIG_REG, offset, SET_CONFIG_REG_END, reg, values)
}

/// SET_CONTEXT_REG writing `values` to `reg` and the registers after it.
pub fn set_context_reg(reg: u32, values: &[u32]) -> Result<Vec<u32>, GfxError> {
    let offset = context_reg_offset(reg)?;
    set_reg(
        op::SET_CONTEXT_REG,
        offset,
        SET_CONTEXT_REG_END,
        reg,
        values,
    )
}

/// SCRATCH_REG0 = 0xDEADBEEF: the ring test and the IB test content.
pub const fn scratch_write_packets() -> [u32; 3] {
    [
        packet3(op::SET_CONFIG_REG, 1),
        regs::SCRATCH_REG0 - SET_CONFIG_REG_START,
        0xDEAD_BEEF,
    ]
}

/// `gfx_v6_0_ring_emit_wreg` on the gfx ring (WRITE_DATA through the PFP).
pub const fn wreg_packets(reg: u32, value: u32) -> [u32; 5] {
    [
        packet3(op::WRITE_DATA, 3),
        field::WRITE_DATA_PFP_TO_REG,
        reg,
        0,
        value,
    ]
}

/// `si_flush_hdp` as ring packets.
pub const fn hdp_flush_packets() -> [u32; 5] {
    wreg_packets(regs::HDP_MEM_COHERENCY_FLUSH_CNTL, 1)
}

/// `si_invalidate_hdp` as ring packets.
pub const fn hdp_invalidate_packets() -> [u32; 5] {
    wreg_packets(regs::HDP_DEBUG0, 1)
}

/// `gfx_v6_0_ring_emit_vgt_flush`.
pub const fn vgt_flush_packets() -> [u32; 2] {
    [
        packet3(op::EVENT_WRITE, 0),
        field::VGT_FLUSH | field::event_index(0),
    ]
}

/// `gfx_v6_ring_emit_cntxcntl` (jobs only; the ring tests skip it).
pub fn cntxcntl_packets(ctx_switch: bool) -> Vec<u32> {
    let mut d = Vec::with_capacity(5);
    if ctx_switch {
        d.extend(vgt_flush_packets());
    }
    d.extend([packet3(op::CONTEXT_CONTROL, 1), 0x8000_0000, 0]);
    d
}

/// `gfx_v6_0_emit_mem_sync`: SURFACE_SYNC of the shader and texture caches.
pub const fn surface_sync_packets() -> [u32; 5] {
    [
        packet3(op::SURFACE_SYNC, 3),
        field::SURFACE_SYNC_ACTIONS,
        0xFFFF_FFFF, // CP_COHER_SIZE
        0,           // CP_COHER_BASE
        10,          // poll interval
    ]
}

/// An indirect buffer to run from the gfx ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ib {
    /// GPU address, 4-byte aligned (Linux's IB pool hands out 256).
    pub addr: u64,
    /// Length in dwords.
    pub len_dw: u32,
    /// VMID (0 for kernel IBs).
    pub vmid: u32,
    /// A constant-engine IB (`AMDGPU_IB_FLAG_CE`).
    pub ce: bool,
}

/// `gfx_v6_0_ring_emit_ib`, with SWITCH_BUFFER first on a context switch.
pub fn ib_packets(ib: &Ib, ctx_switch: bool) -> Result<Vec<u32>, GfxError> {
    if !fits_40_bits(ib.addr) {
        return Err(GfxError::AddressTooHigh);
    }
    if ib.addr & 3 != 0 {
        return Err(GfxError::Misaligned);
    }
    if ib.len_dw == 0 {
        return Err(GfxError::Empty);
    }
    if ib.len_dw > MAX_IB_DWORDS {
        return Err(GfxError::TooLong);
    }
    if ib.vmid > 15 {
        return Err(GfxError::BadVmid);
    }
    let mut d = Vec::with_capacity(6);
    if ctx_switch {
        d.extend([packet3(op::SWITCH_BUFFER, 0), 0]);
    }
    let opc = if ib.ce {
        op::INDIRECT_BUFFER_CONST
    } else {
        op::INDIRECT_BUFFER
    };
    d.extend([
        packet3(opc, 2),
        ib.addr as u32 & 0xFFFF_FFFC,
        (ib.addr >> 32) as u32 & 0xFFFF,
        ib.len_dw | (ib.vmid << 24),
    ]);
    Ok(d)
}

/// `gfx_v6_0_ring_emit_fence`: cache flush, then EVENT_WRITE_EOP writing
/// `seq` (low 32 bits, or 64 with `write64`) to `addr` and, with `int`,
/// raising the CP EOP interrupt (src 181) once the write lands.
pub fn fence_packets(addr: u64, seq: u64, write64: bool, int: bool) -> Result<[u32; 14], GfxError> {
    if !fits_40_bits(addr) {
        return Err(GfxError::AddressTooHigh);
    }
    if addr & if write64 { 7 } else { 3 } != 0 {
        return Err(GfxError::Misaligned);
    }
    let data_sel: u32 = if write64 { 2 } else { 1 };
    let int_sel: u32 = if int { 2 } else { 0 };
    let [s0, s1, s2, s3, s4] = surface_sync_packets();
    Ok([
        packet3(op::SET_CONFIG_REG, 1),
        regs::CP_COHER_CNTL2 - SET_CONFIG_REG_START,
        0,
        s0,
        s1,
        s2,
        s3,
        s4,
        packet3(op::EVENT_WRITE_EOP, 4),
        field::CACHE_FLUSH_AND_INV_TS_EVENT | field::event_index(5),
        addr as u32 & 0xFFFF_FFFC,
        ((addr >> 32) as u32 & 0xFFFF)
            | (data_sel << field::EOP_DATA_SEL_SHIFT)
            | (int_sel << field::EOP_INT_SEL_SHIFT),
        seq as u32,
        (seq >> 32) as u32,
    ])
}

/// The first ring contents of `gfx_v6_0_cp_gfx_start`: ME_INITIALIZE and
/// the CE partition SET_BASE. Pitcairn has 8 hardware contexts.
pub fn me_initialize_packets(max_hw_contexts: u32) -> Result<[u32; 11], GfxError> {
    let last_ctx = max_hw_contexts.checked_sub(1).ok_or(GfxError::Empty)?;
    Ok([
        packet3(op::ME_INITIALIZE, 5),
        1,
        0,
        last_ctx,
        field::ME_INITIALIZE_DEVICE_ID_1,
        0,
        0,
        packet3(op::SET_BASE, 2),
        field::CE_PARTITION_BASE,
        0xC000,
        0xE000,
    ])
}

/// The ring frame `amdgpu_ib_schedule` emits for `gfx_v6_0_ring_test_ib`
/// (no job, so no context control or VM flush): HDP flush, the 3-dword
/// [`scratch_write_packets`] IB at `ib_addr`, HDP invalidate, then a
/// 32-bit interrupting fence of `seq` at `fence_addr`.
pub fn ib_test_frame(ib_addr: u64, fence_addr: u64, seq: u32) -> Result<Vec<u32>, GfxError> {
    let ib = Ib {
        addr: ib_addr,
        len_dw: 3,
        vmid: 0,
        ce: false,
    };
    let mut d = Vec::with_capacity(28);
    d.extend(hdp_flush_packets());
    d.extend(ib_packets(&ib, false)?);
    d.extend(hdp_invalidate_packets());
    d.extend(fence_packets(fence_addr, u64::from(seq), false, true)?);
    Ok(d)
}
