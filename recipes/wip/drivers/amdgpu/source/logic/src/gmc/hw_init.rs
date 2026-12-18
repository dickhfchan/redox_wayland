/*
 * Copyright 2014 Advanced Micro Devices, Inc.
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
//! The parts of `gmc_v6_0_hw_init` the daemon runs around the write lists
//! of [`super::program`]: `gmc_v6_0_mc_program` as steps (HDP init, MC idle
//! waits, VGA lock-out read-modify-writes, apertures), BIF_FB_EN, the HDP
//! flush, and what to read back after `gmc_v6_0_gart_enable`.
//!
//! Ported from Linux amdgpu (MIT, notice above): gmc_v6_0.c
//! (`gmc_v6_0_mc_program`, `gmc_v6_0_is_idle`, `gmc_v6_0_wait_for_idle`,
//! `gmc_v6_0_gart_init` table size, `gmc_v6_0_process_interrupt` fault
//! registers), si.c `si_flush_hdp`, and the BIF_FB_EN write of
//! gfx_v6_0.c `gfx_v6_0_constants_init` (gmc_v7_0_mc_program does it right
//! after the apertures; done here so the CPU can use BAR0 before GFX init).
//! Registers from oss_1_0_d.h, dce_6_0_d.h, bif_3_0_d.h, gmc_6_0_d.h and
//! their _sh_mask.h.
use alloc::vec::Vec;

use super::layout::McLayout;
use super::program::{mc_program_writes, ProgramError};
use super::regs;
use crate::step::{OnTimeout, Poll, RegStep, USEC_TIMEOUT};
use crate::RegWrite;

/// mmSRBM_STATUS.
pub const SRBM_STATUS: u32 = 0x0394;
/// SRBM_STATUS VMC_BUSY | MCB_BUSY | MCB_NON_DISPLAY_BUSY | MCC_BUSY | MCD_BUSY.
pub const MC_BUSY_MASK: u32 = 0x0100 | 0x0200 | 0x0400 | 0x0800 | 0x1000;
/// mmVGA_RENDER_CONTROL.
pub const VGA_RENDER_CONTROL: u32 = 0x00C0;
/// VGA_RENDER_CONTROL__VGA_VSTATUS_CNTL_MASK.
pub const VGA_VSTATUS_CNTL: u32 = 0x0003_0000;
/// mmVGA_HDP_CONTROL.
pub const VGA_HDP_CONTROL: u32 = 0x00CA;
/// VGA_HDP_CONTROL__VGA_MEMORY_DISABLE_MASK.
pub const VGA_MEMORY_DISABLE: u32 = 0x10;
/// mmD1VGA_CONTROL (pre-OS buffer size, see `mem::vram::vbios_fb_size`).
pub const D1VGA_CONTROL: u32 = 0x00CC;
/// mmVIEWPORT_SIZE (CRTC 0).
pub const VIEWPORT_SIZE: u32 = 0x1B5D;
/// mmHDP_NONSURFACE_BASE: MC address >> 8 that BAR0 offset 0 maps to.
pub const HDP_NONSURFACE_BASE: u32 = 0x0B01;
/// mmBIF_FB_EN.
pub const BIF_FB_EN: u32 = 0x1524;
/// BIF_FB_EN__FB_READ_EN_MASK | BIF_FB_EN__FB_WRITE_EN_MASK.
pub const BIF_FB_EN_READ_WRITE: u32 = 0x3;
/// mmHDP_MEM_COHERENCY_FLUSH_CNTL.
pub const HDP_MEM_COHERENCY_FLUSH_CNTL: u32 = 0x1520;
/// HDP_DEBUG0: a write invalidates the HDP read cache (sid.h).
pub const HDP_DEBUG0: u32 = 0xBCC;
/// mmVM_CONTEXT0_PROTECTION_FAULT_STATUS, mmVM_CONTEXT1_PROTECTION_FAULT_STATUS.
pub const FAULT_STATUS_REGS: [u32; 2] = [0x0536, regs::VM_CONTEXT1_PROTECTION_FAULT_STATUS];
/// mmVM_CONTEXT0_PROTECTION_FAULT_ADDR, mmVM_CONTEXT1_PROTECTION_FAULT_ADDR.
pub const FAULT_ADDR_REGS: [u32; 2] = [0x053E, regs::VM_CONTEXT1_PROTECTION_FAULT_ADDR];
/// Bytes of a GART PTE.
const GART_PTE_BYTES: u64 = 8;
/// Writes `mc_program_writes` makes before the aperture writes.
const HDP_INIT_WRITES: usize = 32 * 5 + 1;

/// Registers whose final `gart_enable_writes` value must read back: the
/// TLB/L2 controls and context 0/1 setup. VM_L2_CNTL2 and
/// VM_INVALIDATE_REQUEST are triggers, not state, and are left out.
const READBACK_REGS: [u32; 6] = [
    regs::MC_VM_MX_L1_TLB_CNTL,
    regs::VM_L2_CNTL,
    regs::VM_L2_CNTL3,
    regs::VM_CONTEXT0_PAGE_TABLE_BASE_ADDR,
    regs::VM_CONTEXT0_CNTL,
    regs::VM_CONTEXT1_CNTL,
];

/// `gmc_v6_0_wait_for_idle`: no MC busy bit in SRBM_STATUS.
pub const fn mc_idle_poll(on_timeout: OnTimeout) -> RegStep {
    RegStep::Poll(Poll {
        reg: SRBM_STATUS,
        mask: MC_BUSY_MASK,
        value: 0,
        timeout_us: USEC_TIMEOUT,
        on_timeout,
    })
}

/// `gmc_v6_0_mc_program` as steps, then BIF_FB_EN. The idle waits only warn,
/// as in Linux. `has_display` is Linux's `adev->mode_info.num_crtc != 0`.
pub fn mc_program_steps(
    layout: &McLayout,
    scratch_gpu_addr: u64,
    has_display: bool,
) -> Result<Vec<RegStep>, ProgramError> {
    let writes = mc_program_writes(layout, scratch_gpu_addr)?;
    let (hdp, apertures) = writes.split_at(HDP_INIT_WRITES.min(writes.len()));
    let mut out: Vec<RegStep> = hdp.iter().map(|w| RegStep::Write(*w)).collect();
    out.push(mc_idle_poll(OnTimeout::Warn));
    if has_display {
        out.push(RegStep::Modify {
            reg: VGA_HDP_CONTROL,
            keep: u32::MAX,
            set: VGA_MEMORY_DISABLE,
        });
        out.push(RegStep::Modify {
            reg: VGA_RENDER_CONTROL,
            keep: VGA_VSTATUS_CNTL,
            set: 0,
        });
    }
    out.extend(apertures.iter().map(|w| RegStep::Write(*w)));
    out.push(mc_idle_poll(OnTimeout::Warn));
    out.push(RegStep::Write(RegWrite::new(
        BIF_FB_EN,
        BIF_FB_EN_READ_WRITE,
    )));
    Ok(out)
}

/// `si_flush_hdp` without a ring: make CPU writes through BAR0 visible to
/// the GPU (e.g. a freshly cleared GART table).
pub const fn hdp_flush_steps() -> [RegStep; 2] {
    [
        RegStep::Write(RegWrite::new(HDP_MEM_COHERENCY_FLUSH_CNTL, 1)),
        RegStep::Read(HDP_MEM_COHERENCY_FLUSH_CNTL),
    ]
}

/// `si_invalidate_hdp` (CPU path): drop what the HDP cached of VRAM, so
/// BAR0 reads see what an engine wrote since.
pub const fn hdp_invalidate_steps() -> [RegStep; 2] {
    [
        RegStep::Write(RegWrite::new(HDP_DEBUG0, 1)),
        RegStep::Read(HDP_DEBUG0),
    ]
}

/// GART table size (`gmc_v6_0_gart_init`): one 8-byte PTE per GPU page.
pub const fn gart_table_bytes(gart_size: u64) -> u64 {
    gart_size / crate::mem::PAGE_SIZE * GART_PTE_BYTES
}

/// The register values to read back after `gart_writes` ran: the last
/// write to each of the control registers, in a fixed order.
pub fn readback_checks(gart_writes: &[RegWrite]) -> Vec<RegWrite> {
    READBACK_REGS
        .iter()
        .filter_map(|&reg| gart_writes.iter().rev().find(|w| w.reg == reg).copied())
        .collect()
}
