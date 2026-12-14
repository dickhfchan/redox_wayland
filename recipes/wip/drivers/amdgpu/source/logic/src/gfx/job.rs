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
//! The ring frame of a user job on the gfx ring (M5b2).
//!
//! Ported from Linux amdgpu (MIT, notice above): `amdgpu_ib_schedule`
//! (amdgpu_ib.c) and `amdgpu_vm_flush` (amdgpu_vm.c) as they run with
//! gfx_v6_0's ring functions: `gfx_v6_0_ring_emit_pipeline_sync`,
//! `gfx_v6_0_ring_emit_vm_flush` with `gmc_v6_0_emit_flush_gpu_tlb`,
//! `si_flush_hdp`, `gfx_v6_ring_emit_cntxcntl`, `gfx_v6_0_ring_emit_ib`,
//! `si_invalidate_hdp` and `gfx_v6_0_ring_emit_fence`. As in v6.12,
//! preamble IBs always run (older kernels skipped them without a context
//! switch). Every job gets the
//! pipeline sync and the VM flush (Linux skips them when the VMID's page
//! tables and the previous job allow; doing them always is the safe
//! superset).
use alloc::vec::Vec;

use super::pm4::{
    cntxcntl_packets, fence_packets, hdp_flush_packets, hdp_invalidate_packets, ib_packets,
    packet3, wreg_packets, GfxError, Ib,
};
use crate::gmc::program::vm_context_base_reg;
use crate::gmc::regs::VM_INVALIDATE_REQUEST;
use crate::reg::fits_40_bits;

/// PACKET3_WAIT_REG_MEM.
const WAIT_REG_MEM: u32 = 0x3C;
/// PACKET3_PFP_SYNC_ME.
const PFP_SYNC_ME: u32 = 0x42;
/// PACKET3_SWITCH_BUFFER.
const SWITCH_BUFFER: u32 = 0x8B;
/// WAIT_REG_MEM_MEM_SPACE(1): poll memory.
const WAIT_MEM: u32 = 1 << 4;
/// WAIT_REG_MEM_FUNCTION(3): until equal.
const WAIT_EQUAL: u32 = 3;
/// WAIT_REG_MEM_ENGINE(1): the PFP.
const WAIT_PFP: u32 = 1 << 8;

/// One IB of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobIb {
    /// GPU virtual address.
    pub addr: u64,
    /// Dwords.
    pub len_dw: u32,
    /// AMDGPU_IB_FLAG_CE.
    pub ce: bool,
}

/// A job for the gfx ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job<'a> {
    /// The client's VMID.
    pub vmid: u32,
    /// MC address of its page directory.
    pub pd_addr: u64,
    /// The IBs.
    pub ibs: &'a [JobIb],
    /// MC address of the ring's fence.
    pub fence_addr: u64,
    /// This job's fence value.
    pub seq: u32,
    /// The last fence value emitted before (`sync_seq`).
    pub prev_seq: u32,
    /// The previous job was from another context.
    pub ctx_switch: bool,
    /// The user fence: MC address and the 64-bit value (the job's handle)
    /// written there, without an interrupt, before the ring's fence.
    pub user_fence: Option<(u64, u64)>,
}

/// `gfx_v6_0_ring_emit_pipeline_sync`: wait until the ring's fence reads
/// `seq`, then sync the CE.
pub fn pipeline_sync_packets(fence_addr: u64, seq: u32) -> Result<[u32; 11], GfxError> {
    if !fits_40_bits(fence_addr) {
        return Err(GfxError::AddressTooHigh);
    }
    if fence_addr & 3 != 0 {
        return Err(GfxError::Misaligned);
    }
    Ok([
        packet3(WAIT_REG_MEM, 5),
        WAIT_MEM | WAIT_EQUAL | WAIT_PFP,
        fence_addr as u32,
        (fence_addr >> 32) as u32,
        seq,
        0xFFFF_FFFF,
        4,
        packet3(SWITCH_BUFFER, 0),
        0,
        packet3(SWITCH_BUFFER, 0),
        0,
    ])
}

/// `gfx_v6_0_ring_emit_vm_flush`: point `vmid` at the page directory at
/// MC address `pd_addr`, invalidate its TLB, wait, sync the PFP and CE.
pub fn vm_flush_packets(vmid: u32, pd_addr: u64) -> Result<Vec<u32>, GfxError> {
    let base = vm_context_base_reg(vmid).ok_or(GfxError::BadVmid)?;
    if !fits_40_bits(pd_addr) {
        return Err(GfxError::AddressTooHigh);
    }
    if pd_addr & 0xFFF != 0 {
        return Err(GfxError::Misaligned);
    }
    let mut d = Vec::with_capacity(23);
    d.extend(wreg_packets(base, (pd_addr >> 12) as u32));
    d.extend(wreg_packets(VM_INVALIDATE_REQUEST, 1 << vmid));
    d.extend([
        packet3(WAIT_REG_MEM, 5),
        0, // always, ME
        VM_INVALIDATE_REQUEST,
        0,
        0, // ref
        0, // mask
        0x20,
        packet3(PFP_SYNC_ME, 0),
        0,
        packet3(SWITCH_BUFFER, 0),
        0,
        packet3(SWITCH_BUFFER, 0),
        0,
    ]);
    Ok(d)
}

/// `amdgpu_ib_schedule` for `job`: the dwords to put on the gfx ring.
pub fn job_frame(job: &Job<'_>) -> Result<Vec<u32>, GfxError> {
    if job.ibs.is_empty() {
        return Err(GfxError::Empty);
    }
    let mut d = Vec::with_capacity(110 + 6 * job.ibs.len());
    d.extend(pipeline_sync_packets(job.fence_addr, job.prev_seq)?);
    d.extend(vm_flush_packets(job.vmid, job.pd_addr)?);
    d.extend(hdp_flush_packets());
    d.extend(cntxcntl_packets(job.ctx_switch));
    let mut switch = job.ctx_switch;
    for ib in job.ibs {
        let packets = ib_packets(
            &Ib {
                addr: ib.addr,
                len_dw: ib.len_dw,
                vmid: job.vmid,
                ce: ib.ce,
            },
            switch,
        )?;
        d.extend(packets);
        switch = false;
    }
    d.extend(hdp_invalidate_packets());
    if let Some((addr, value)) = job.user_fence {
        d.extend(fence_packets(addr, value, true, false)?);
    }
    d.extend(fence_packets(
        job.fence_addr,
        u64::from(job.seq),
        false,
        true,
    )?);
    Ok(d)
}
