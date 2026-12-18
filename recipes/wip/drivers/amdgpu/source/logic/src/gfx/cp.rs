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
//! The SI graphics command processor (ME / PFP / CE) and its ring 0.
//!
//! Ported from Linux amdgpu (MIT, notice above): gfx_v6_0.c
//! `gfx_v6_0_cp_gfx_enable`, `gfx_v6_0_cp_gfx_load_microcode`,
//! `gfx_v6_0_cp_gfx_resume` (register part), `gfx_v6_0_ring_set_wptr_gfx`,
//! `gfx_v6_0_ring_get_rptr`, `gfx_v6_0_enable_gui_idle_interrupt`,
//! `gfx_v6_0_set_gfx_eop_interrupt_state`, `gfx_v6_0_ring_test_ring`
//! (register part), `gfx_v6_0_sw_init` (ring size); amdgpu_ring.c
//! `amdgpu_ring_init` (size), `amdgpu_ring_commit` (padding). Register
//! numbers from gfx_6_0_d.h, fields from gfx_6_0_sh_mask.h and sid.h.
//! Compute rings 1 and 2 (`gfx_v6_0_cp_compute_resume`) are not ported.
use alloc::vec;
use alloc::vec::Vec;

use super::pm4::{scratch_write_packets, GfxError, GFX_ALIGN_DWORDS, GFX_NOP};
use super::rlc::{regs::RLC_STAT, Step};
use crate::reg::{fits_40_bits, RegWrite};
use crate::step::{OnTimeout, Poll, RegStep, USEC_TIMEOUT};
use crate::ucode::GfxFirmware;

/// Register numbers and fields.
pub mod regs {
    /// mmSCRATCH_REG0.
    pub const SCRATCH_REG0: u32 = 0x2140;
    /// mmSCRATCH_UMSK.
    pub const SCRATCH_UMSK: u32 = 0x2150;
    /// mmSCRATCH_ADDR.
    pub const SCRATCH_ADDR: u32 = 0x2151;
    /// mmCP_SEM_WAIT_TIMER.
    pub const CP_SEM_WAIT_TIMER: u32 = 0x216F;
    /// mmCP_SEM_INCOMPLETE_TIMER_CNTL.
    pub const CP_SEM_INCOMPLETE_TIMER_CNTL: u32 = 0x2172;
    /// mmCP_ME_CNTL.
    pub const CP_ME_CNTL: u32 = 0x21B6;
    /// mmCP_RB0_RPTR (dwords).
    pub const CP_RB0_RPTR: u32 = 0x21C0;
    /// mmCP_RB_WPTR_DELAY.
    pub const CP_RB_WPTR_DELAY: u32 = 0x21C1;
    /// mmCP_RB0_BASE (ring address >> 8).
    pub const CP_RB0_BASE: u32 = 0x3040;
    /// mmCP_RB0_CNTL.
    pub const CP_RB0_CNTL: u32 = 0x3041;
    /// mmCP_RB0_RPTR_ADDR (low 32 bits of the rptr writeback).
    pub const CP_RB0_RPTR_ADDR: u32 = 0x3043;
    /// mmCP_RB0_RPTR_ADDR_HI (bits 39:32).
    pub const CP_RB0_RPTR_ADDR_HI: u32 = 0x3044;
    /// mmCP_RB0_WPTR (dwords).
    pub const CP_RB0_WPTR: u32 = 0x3045;
    /// mmCP_PFP_UCODE_ADDR.
    pub const CP_PFP_UCODE_ADDR: u32 = 0x3054;
    /// mmCP_PFP_UCODE_DATA.
    pub const CP_PFP_UCODE_DATA: u32 = 0x3055;
    /// mmCP_ME_RAM_RADDR.
    pub const CP_ME_RAM_RADDR: u32 = 0x3056;
    /// mmCP_ME_RAM_WADDR.
    pub const CP_ME_RAM_WADDR: u32 = 0x3057;
    /// mmCP_ME_RAM_DATA.
    pub const CP_ME_RAM_DATA: u32 = 0x3058;
    /// mmCP_CE_UCODE_ADDR.
    pub const CP_CE_UCODE_ADDR: u32 = 0x305A;
    /// mmCP_CE_UCODE_DATA.
    pub const CP_CE_UCODE_DATA: u32 = 0x305B;
    /// mmCP_INT_CNTL_RING0.
    pub const CP_INT_CNTL_RING0: u32 = 0x306A;
    /// mmCP_DEBUG.
    pub const CP_DEBUG: u32 = 0x307F;
    /// mmDB_DEPTH_INFO (read to wake the gfx block).
    pub const DB_DEPTH_INFO: u32 = 0xA00F;

    /// CP_ME_CNTL ME_HALT | PFP_HALT | CE_HALT.
    pub const CP_HALT_ALL: u32 = (1 << 28) | (1 << 26) | (1 << 24);
    /// CP_RB0_CNTL.RB_RPTR_WR_ENA.
    pub const RB_RPTR_WR_ENA: u32 = 1 << 31;
    /// CP_RB0_CNTL.RB_BLKSZ shift.
    pub const RB_BLKSZ_SHIFT: u32 = 8;
    /// CP_INT_CNTL_RING0 CNTX_BUSY_INT_ENABLE | CNTX_EMPTY_INT_ENABLE.
    pub const CNTX_BUSY_EMPTY_INT_ENABLE: u32 = (1 << 19) | (1 << 20);
    /// CP_INT_CNTL_RING0.TIME_STAMP_INT_ENABLE (EOP interrupt).
    pub const TIME_STAMP_INT_ENABLE: u32 = 1 << 26;
}

/// Linux's gfx ring: `amdgpu_ring_init(.., 2048 dw, ..)` times
/// `amdgpu_sched_hw_submission` (2), rounded to a power of two.
pub const GFX_RING_BYTES: u32 = 2048 * 4 * 2;
/// `max_hw_contexts` for Pitcairn (`gfx_v6_0_constants_init`).
pub const PITCAIRN_MAX_HW_CONTEXTS: u32 = 8;
/// `AMDGPU_GPU_PAGE_SIZE`, the RB_BLKSZ unit.
pub const GPU_PAGE_SIZE: u32 = 4096;
/// Smallest and largest ring accepted.
const MIN_RING_BYTES: u32 = 4 << 10;
const MAX_RING_BYTES: u32 = 1 << 20;

/// `gfx_v6_0_cp_gfx_enable`: unhalt, or halt ME/PFP/CE and clear
/// SCRATCH_UMSK; then `udelay(50)`.
pub fn gfx_enable(enable: bool) -> Vec<Step> {
    if enable {
        vec![Step::write(regs::CP_ME_CNTL, 0), Step::DelayUs(50)]
    } else {
        vec![
            Step::write(regs::CP_ME_CNTL, regs::CP_HALT_ALL),
            Step::write(regs::SCRATCH_UMSK, 0),
            Step::DelayUs(50),
        ]
    }
}

/// `gfx_v6_0_enable_gui_idle_interrupt`; disabling also waits (warning
/// only) for RLC_STAT to show the gfx block clocked and powered, idle.
pub fn gui_idle_interrupt(enable: bool) -> Vec<Step> {
    let bits = regs::CNTX_BUSY_EMPTY_INT_ENABLE;
    if enable {
        return vec![Step::Reg(RegStep::Modify {
            reg: regs::CP_INT_CNTL_RING0,
            keep: 0xFFFF_FFFF,
            set: bits,
        })];
    }
    use super::rlc::regs::{GFX_CLOCK_STATUS, GFX_LS_STATUS, GFX_POWER_STATUS, RLC_BUSY_STATUS};
    vec![
        Step::field(regs::CP_INT_CNTL_RING0, bits, false),
        Step::Reg(RegStep::Read(regs::DB_DEPTH_INFO)),
        Step::Reg(RegStep::Poll(Poll {
            reg: RLC_STAT,
            mask: RLC_BUSY_STATUS | GFX_POWER_STATUS | GFX_CLOCK_STATUS | GFX_LS_STATUS,
            value: GFX_CLOCK_STATUS | GFX_POWER_STATUS,
            timeout_us: USEC_TIMEOUT,
            on_timeout: OnTimeout::Warn,
        })),
    ]
}

/// `gfx_v6_0_set_gfx_eop_interrupt_state`: the EOP (src 181, ring 0)
/// interrupt the fences raise.
pub const fn eop_interrupt(enable: bool) -> RegStep {
    let bit = regs::TIME_STAMP_INT_ENABLE;
    if enable {
        RegStep::Modify {
            reg: regs::CP_INT_CNTL_RING0,
            keep: 0xFFFF_FFFF,
            set: bit,
        }
    } else {
        RegStep::Modify {
            reg: regs::CP_INT_CNTL_RING0,
            keep: !bit,
            set: 0,
        }
    }
}

/// `addr_reg = 0`, every word to `data_reg`, `addr_reg = 0`.
fn upload(s: &mut Vec<Step>, addr_reg: u32, data_reg: u32, fw: &GfxFirmware<'_>) {
    s.push(Step::write(addr_reg, 0));
    s.extend(fw.ucode_words().map(|w| Step::write(data_reg, w)));
    s.push(Step::write(addr_reg, 0));
}

/// `gfx_v6_0_cp_gfx_load_microcode`: halt the CP, upload PFP, CE and ME.
pub fn load_microcode(
    pfp: &GfxFirmware<'_>,
    ce: &GfxFirmware<'_>,
    me: &GfxFirmware<'_>,
) -> Vec<Step> {
    let words = pfp.ucode_dwords() + ce.ucode_dwords() + me.ucode_dwords();
    let mut s = Vec::with_capacity(words + 16);
    s.extend(gfx_enable(false));
    upload(
        &mut s,
        regs::CP_PFP_UCODE_ADDR,
        regs::CP_PFP_UCODE_DATA,
        pfp,
    );
    upload(&mut s, regs::CP_CE_UCODE_ADDR, regs::CP_CE_UCODE_DATA, ce);
    upload(&mut s, regs::CP_ME_RAM_WADDR, regs::CP_ME_RAM_DATA, me);
    s.extend([
        Step::write(regs::CP_PFP_UCODE_ADDR, 0),
        Step::write(regs::CP_CE_UCODE_ADDR, 0),
        Step::write(regs::CP_ME_RAM_WADDR, 0),
        Step::write(regs::CP_ME_RAM_RADDR, 0),
    ]);
    s
}

/// CP_RB0_CNTL for a ring of `ring_bytes` (a power of two):
/// `(order_base_2(GPU_PAGE_SIZE / 8) << 8) | order_base_2(ring_bytes / 8)`.
pub const fn rb_cntl(ring_bytes: u32) -> u32 {
    ((GPU_PAGE_SIZE / 8).trailing_zeros() << regs::RB_BLKSZ_SHIFT)
        | (ring_bytes / 8).trailing_zeros()
}

/// The scratch-register check of `gfx_v6_0_ring_test_ring`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScratchTest {
    /// SCRATCH_REG0 = 0xCAFEDEAD, written first.
    pub init: RegWrite,
    /// Ring packets setting SCRATCH_REG0 = 0xDEADBEEF.
    pub packets: [u32; 3],
    /// Wait for 0xDEADBEEF (`usec_timeout`); timing out fails the test.
    pub poll: Poll,
}

/// The ring test: write [`ScratchTest::init`], submit the packets, poll.
/// The IB test reuses `init` and puts the packets in an IB (see
/// [`super::pm4::ib_test_frame`]); after its fence SCRATCH_REG0 must read
/// 0xDEADBEEF.
pub const fn scratch_test() -> ScratchTest {
    ScratchTest {
        init: RegWrite::new(regs::SCRATCH_REG0, 0xCAFE_DEAD),
        packets: scratch_write_packets(),
        poll: Poll {
            reg: regs::SCRATCH_REG0,
            mask: 0xFFFF_FFFF,
            value: 0xDEAD_BEEF,
            timeout_us: USEC_TIMEOUT,
            on_timeout: OnTimeout::Fail,
        },
    }
}

/// Where gfx ring 0 and its rptr writeback are, as the GPU sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GfxRingInit {
    /// Ring MC address, 256-byte aligned (Linux: GTT, page aligned).
    pub ring_addr: u64,
    /// rptr writeback MC address, 4-byte aligned (a writeback slot).
    pub rptr_addr: u64,
}

/// Dwords to write into the ring and the WPTR update that hands them over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    /// (dword index in the ring, value), in order, already wrapped.
    pub entries: Vec<(u32, u32)>,
    /// `gfx_v6_0_ring_set_wptr_gfx`: CP_RB0_WPTR = wptr (dwords), then a
    /// posting read; run after the entries are visible to the GPU.
    pub wptr: [RegStep; 2],
}

/// The driver's view of gfx ring 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GfxRing {
    dwords: u32,
    /// Next dword to write, wrapped.
    wptr: u32,
}

impl GfxRing {
    /// A ring of `bytes`: a power of two from 4 KiB to 1 MiB (Linux uses
    /// [`GFX_RING_BYTES`]).
    pub fn new(bytes: u32) -> Result<Self, GfxError> {
        if !bytes.is_power_of_two() || !(MIN_RING_BYTES..=MAX_RING_BYTES).contains(&bytes) {
            return Err(GfxError::BadRingSize);
        }
        Ok(Self {
            dwords: bytes / 4,
            wptr: 0,
        })
    }

    /// `gfx_v6_0_cp_gfx_resume` up to `gfx_v6_0_cp_gfx_start`: program
    /// ring 0 and reset the driver's wptr. Leaves the CP halted.
    pub fn resume_steps(&mut self, init: &GfxRingInit) -> Result<Vec<Step>, GfxError> {
        for addr in [init.ring_addr, init.rptr_addr] {
            if !fits_40_bits(addr) {
                return Err(GfxError::AddressTooHigh);
            }
        }
        if init.ring_addr & 0xFF != 0 || init.rptr_addr & 3 != 0 {
            return Err(GfxError::Misaligned);
        }
        self.wptr = 0;
        let cntl = rb_cntl(self.dwords * 4);
        Ok(vec![
            Step::write(regs::CP_SEM_WAIT_TIMER, 0),
            Step::write(regs::CP_SEM_INCOMPLETE_TIMER_CNTL, 0),
            Step::write(regs::CP_RB_WPTR_DELAY, 0),
            Step::write(regs::CP_DEBUG, 0),
            Step::write(regs::SCRATCH_ADDR, 0),
            Step::write(regs::CP_RB0_CNTL, cntl),
            Step::write(regs::CP_RB0_CNTL, cntl | regs::RB_RPTR_WR_ENA),
            Step::write(regs::CP_RB0_WPTR, 0),
            Step::write(regs::CP_RB0_RPTR_ADDR, init.rptr_addr as u32),
            Step::write(
                regs::CP_RB0_RPTR_ADDR_HI,
                ((init.rptr_addr >> 32) & 0xFF) as u32,
            ),
            Step::write(regs::SCRATCH_UMSK, 0),
            Step::DelayUs(1000),
            Step::write(regs::CP_RB0_CNTL, cntl),
            Step::write(regs::CP_RB0_BASE, (init.ring_addr >> 8) as u32),
        ])
    }

    /// The driver's wptr in dwords, as CP_RB0_WPTR holds it.
    pub fn wptr(&self) -> u32 {
        self.wptr
    }

    /// Whether the CP has read everything submitted; `rptr` is the
    /// writeback value (dwords, `gfx_v6_0_ring_get_rptr`).
    pub fn is_idle(&self, rptr: u32) -> bool {
        rptr & (self.dwords - 1) == self.wptr
    }

    /// Place `dwords` at wptr, pad with [`GFX_NOP`] to a multiple of
    /// [`GFX_ALIGN_DWORDS`] (`amdgpu_ring_commit`) and advance; `rptr` is
    /// where the CP is reading (dwords). One dword is kept free.
    pub fn submit(&mut self, dwords: &[u32], rptr: u32) -> Result<Submission, GfxError> {
        let len = u32::try_from(dwords.len()).map_err(|_| GfxError::RingFull)?;
        if len == 0 {
            return Err(GfxError::Empty);
        }
        let mask = self.dwords - 1;
        let padded = len.div_ceil(GFX_ALIGN_DWORDS) * GFX_ALIGN_DWORDS;
        let free = (rptr & mask).wrapping_sub(self.wptr).wrapping_sub(1) & mask;
        if padded > free {
            return Err(GfxError::RingFull);
        }
        let values = dwords.iter().copied().chain(core::iter::repeat(GFX_NOP));
        let entries: Vec<(u32, u32)> = (0..padded)
            .zip(values)
            .map(|(i, v)| ((self.wptr + i) & mask, v))
            .collect();
        self.wptr = (self.wptr + padded) & mask;
        Ok(Submission {
            entries,
            wptr: [
                RegStep::Write(RegWrite::new(regs::CP_RB0_WPTR, self.wptr)),
                RegStep::Read(regs::CP_RB0_WPTR),
            ],
        })
    }
}
