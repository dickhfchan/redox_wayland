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
//! The SI RLC: stop / reset / start, the ucode upload of `rlc_resume`, and
//! the two buffers `rlc_init` hands it. Also [`Step`], register steps plus
//! the `udelay` / `mdelay` the gfx sequences need, and its runner.
//!
//! Ported from Linux amdgpu (MIT, notice above): gfx_v6_0.c
//! `gfx_v6_0_rlc_init` (buffer contents), `gfx_v6_0_enable_lbpw`,
//! `gfx_v6_0_wait_for_rlc_serdes`, `gfx_v6_0_update_rlc`,
//! `gfx_v6_0_halt_rlc`, `gfx_v6_0_rlc_stop`, `gfx_v6_0_rlc_start`,
//! `gfx_v6_0_rlc_reset`, `gfx_v6_0_lbpw_supported`, `gfx_v6_0_init_cg`
//! (empty), `gfx_v6_0_init_pg` (the `pg_flags == 0` branch: Pitcairn has
//! no power gating, si.c `si_common_early_init`), `gfx_v6_0_rlc_resume`;
//! amdgpu_rlc.c `amdgpu_gfx_rlc_init_sr` (buffer contents). Register
//! numbers from gfx_6_0_d.h / gmc_6_0_d.h, fields from gfx_6_0_sh_mask.h
//! and sid.h.
use alloc::vec;
use alloc::vec::Vec;

use super::clearstate::{csb_buffer, csb_size, SAVE_RESTORE_LIST};
use super::cp::gui_idle_interrupt;
use super::pm4::GfxError;
use crate::reg::{fits_40_bits, RegWrite};
use crate::step::{run_steps, OnTimeout, Poll, PollTimeout, RegIo, RegStep, USEC_TIMEOUT};
use crate::ucode::RlcFirmware;

/// Register numbers and fields.
pub mod regs {
    /// mmGRBM_SOFT_RESET.
    pub const GRBM_SOFT_RESET: u32 = 0x2008;
    /// mmGRBM_GFX_INDEX.
    pub const GRBM_GFX_INDEX: u32 = 0x200B;
    /// mmSPI_LB_CU_MASK.
    pub const SPI_LB_CU_MASK: u32 = 0x24D5;
    /// mmRLC_CNTL.
    pub const RLC_CNTL: u32 = 0x30C0;
    /// mmRLC_RL_BASE.
    pub const RLC_RL_BASE: u32 = 0x30C1;
    /// mmRLC_RL_SIZE.
    pub const RLC_RL_SIZE: u32 = 0x30C2;
    /// mmRLC_LB_CNTL.
    pub const RLC_LB_CNTL: u32 = 0x30C3;
    /// mmRLC_SAVE_AND_RESTORE_BASE (address >> 8).
    pub const RLC_SAVE_AND_RESTORE_BASE: u32 = 0x30C4;
    /// mmRLC_LB_CNTR_MAX.
    pub const RLC_LB_CNTR_MAX: u32 = 0x30C5;
    /// mmRLC_LB_CNTR_INIT.
    pub const RLC_LB_CNTR_INIT: u32 = 0x30C6;
    /// mmRLC_CLEAR_STATE_RESTORE_BASE (address >> 8).
    pub const RLC_CLEAR_STATE_RESTORE_BASE: u32 = 0x30C8;
    /// mmRLC_UCODE_ADDR.
    pub const RLC_UCODE_ADDR: u32 = 0x30CB;
    /// mmRLC_UCODE_DATA.
    pub const RLC_UCODE_DATA: u32 = 0x30CC;
    /// mmRLC_MC_CNTL.
    pub const RLC_MC_CNTL: u32 = 0x30D1;
    /// mmRLC_UCODE_CNTL.
    pub const RLC_UCODE_CNTL: u32 = 0x30D2;
    /// mmRLC_STAT.
    pub const RLC_STAT: u32 = 0x30D3;
    /// mmRLC_LB_INIT_CU_MASK.
    pub const RLC_LB_INIT_CU_MASK: u32 = 0x3107;
    /// mmRLC_SERDES_MASTER_BUSY_0.
    pub const RLC_SERDES_MASTER_BUSY_0: u32 = 0x3119;
    /// mmRLC_SERDES_MASTER_BUSY_1.
    pub const RLC_SERDES_MASTER_BUSY_1: u32 = 0x311A;

    /// RLC_CNTL.RLC_ENABLE_F32.
    pub const RLC_ENABLE_F32: u32 = 1 << 0;
    /// GRBM_SOFT_RESET.SOFT_RESET_RLC.
    pub const SOFT_RESET_RLC: u32 = 1 << 2;
    /// RLC_LB_CNTL.LOAD_BALANCE_ENABLE.
    pub const LOAD_BALANCE_ENABLE: u32 = 1 << 0;
    /// GRBM_GFX_INDEX SH / INSTANCE / SE broadcast writes.
    pub const GFX_INDEX_BROADCAST_ALL: u32 = (1 << 29) | (1 << 30) | (1 << 31);
    /// RLC_STAT RLC_BUSY_STATUS (sid.h).
    pub const RLC_BUSY_STATUS: u32 = 1 << 0;
    /// RLC_STAT GFX_POWER_STATUS.
    pub const GFX_POWER_STATUS: u32 = 1 << 1;
    /// RLC_STAT GFX_CLOCK_STATUS.
    pub const GFX_CLOCK_STATUS: u32 = 1 << 2;
    /// RLC_STAT GFX_LS_STATUS.
    pub const GFX_LS_STATUS: u32 = 1 << 3;
}

/// One step of a gfx sequence: a register step or a delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// A register step, as [`run_steps`] runs it.
    Reg(RegStep),
    /// `udelay(us)` (`mdelay(n)` is `n * 1000`).
    DelayUs(u32),
}

impl Step {
    /// `WREG32(reg, value)`.
    pub const fn write(reg: u32, value: u32) -> Self {
        Self::Reg(RegStep::Write(RegWrite::new(reg, value)))
    }

    /// `WREG32_FIELD`-style single-bit-field update of `mask`.
    pub const fn field(reg: u32, mask: u32, on: bool) -> Self {
        Self::Reg(RegStep::Modify {
            reg,
            keep: !mask,
            set: if on { mask } else { 0 },
        })
    }
}

/// Run `steps` in order. Returns the polls that timed out with
/// [`OnTimeout::Warn`] (indices into `steps`); stops at the first
/// [`OnTimeout::Fail`] timeout.
pub fn run<R: RegIo + ?Sized>(io: &mut R, steps: &[Step]) -> Result<Vec<PollTimeout>, PollTimeout> {
    let mut warnings = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        match step {
            Step::DelayUs(us) => io.udelay(*us),
            Step::Reg(r) => {
                let at = |t: PollTimeout| PollTimeout { index, ..t };
                let w = run_steps(io, core::slice::from_ref(r)).map_err(at)?;
                warnings.extend(w.into_iter().map(at));
            }
        }
    }
    Ok(warnings)
}

/// A poll for `reg == 0` that only warns, as Linux ignores the timeout.
const fn poll_zero(reg: u32) -> Step {
    Step::Reg(RegStep::Poll(Poll {
        reg,
        mask: 0xFFFF_FFFF,
        value: 0,
        timeout_us: USEC_TIMEOUT,
        on_timeout: OnTimeout::Warn,
    }))
}

/// `gfx_v6_0_wait_for_rlc_serdes`.
pub const fn wait_for_serdes() -> [Step; 2] {
    [
        poll_zero(regs::RLC_SERDES_MASTER_BUSY_0),
        poll_zero(regs::RLC_SERDES_MASTER_BUSY_1),
    ]
}

/// `gfx_v6_0_rlc_stop`.
pub fn stop() -> Vec<Step> {
    let mut s = vec![Step::write(regs::RLC_CNTL, 0)];
    s.extend(gui_idle_interrupt(false));
    s.extend(wait_for_serdes());
    s
}

/// `gfx_v6_0_rlc_reset`: pulse GRBM_SOFT_RESET.SOFT_RESET_RLC.
pub fn reset() -> [Step; 4] {
    [
        Step::field(regs::GRBM_SOFT_RESET, regs::SOFT_RESET_RLC, true),
        Step::DelayUs(50),
        Step::field(regs::GRBM_SOFT_RESET, regs::SOFT_RESET_RLC, false),
        Step::DelayUs(50),
    ]
}

/// `gfx_v6_0_rlc_start`.
pub fn start() -> Vec<Step> {
    let mut s = vec![Step::write(regs::RLC_CNTL, regs::RLC_ENABLE_F32)];
    s.extend(gui_idle_interrupt(true));
    s.push(Step::DelayUs(50));
    s
}

/// `gfx_v6_0_halt_rlc` given RLC_CNTL as read; the caller keeps that value
/// to restore later with [`update`].
pub fn halt(rlc_cntl: u32) -> Vec<Step> {
    if rlc_cntl & regs::RLC_ENABLE_F32 == 0 {
        return Vec::new();
    }
    let mut s = vec![Step::write(
        regs::RLC_CNTL,
        rlc_cntl & !regs::RLC_ENABLE_F32,
    )];
    s.extend(wait_for_serdes());
    s
}

/// `gfx_v6_0_update_rlc`: write `rlc` to RLC_CNTL if it reads otherwise.
pub fn update(current: u32, rlc: u32) -> Option<RegWrite> {
    (current != rlc).then_some(RegWrite::new(regs::RLC_CNTL, rlc))
}

/// `gfx_v6_0_lbpw_supported`: only with DDR3 (MC_SEQ_MISC0 bits 31:28 = 0xB).
pub fn lbpw_supported(mc_seq_misc0: u32) -> bool {
    mc_seq_misc0 & 0xF000_0000 == 0xB000_0000
}

/// `gfx_v6_0_enable_lbpw`.
pub fn enable_lbpw(enable: bool) -> Vec<Step> {
    let mut s = vec![Step::field(
        regs::RLC_LB_CNTL,
        regs::LOAD_BALANCE_ENABLE,
        enable,
    )];
    if !enable {
        s.extend([
            Step::write(regs::GRBM_GFX_INDEX, regs::GFX_INDEX_BROADCAST_ALL),
            Step::write(regs::SPI_LB_CU_MASK, 0x00FF),
        ]);
    }
    s
}

/// GPU addresses of the two buffers `gfx_v6_0_rlc_init` allocates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RlcBuffers {
    /// Save/restore block ([`save_restore_buffer`]), 256-byte aligned.
    pub save_restore_addr: u64,
    /// Clear-state block ([`clear_state_buffer`]), 256-byte aligned.
    pub clear_state_addr: u64,
}

/// Dwords before the clear-state IB in [`clear_state_buffer`] (256 bytes).
pub const CLEAR_STATE_HEADER_DWORDS: usize = 64;

/// `addr >> 8` for a *_BASE register.
fn base_256(addr: u64) -> Result<u32, GfxError> {
    if !fits_40_bits(addr) {
        return Err(GfxError::AddressTooHigh);
    }
    if addr & 0xFF != 0 {
        return Err(GfxError::Misaligned);
    }
    Ok((addr >> 8) as u32)
}

/// `gfx_v6_0_init_pg` for Pitcairn (`pg_flags == 0`).
pub fn init_pg(bufs: &RlcBuffers) -> Result<[RegWrite; 2], GfxError> {
    Ok([
        RegWrite::new(
            regs::RLC_SAVE_AND_RESTORE_BASE,
            base_256(bufs.save_restore_addr)?,
        ),
        RegWrite::new(
            regs::RLC_CLEAR_STATE_RESTORE_BASE,
            base_256(bufs.clear_state_addr)?,
        ),
    ])
}

/// Contents of the save/restore block (`amdgpu_gfx_rlc_init_sr`): the
/// register list, 218 dwords. Linux sets this list for every SI chip.
pub fn save_restore_buffer() -> &'static [u32] {
    &SAVE_RESTORE_LIST
}

/// Contents of the clear-state block at `addr` (`gfx_v6_0_rlc_init`):
/// upper and lower half of `addr + 256`, the IB size, zeros up to 256
/// bytes, then [`csb_buffer`]`(raster_config)`.
pub fn clear_state_buffer(addr: u64, raster_config: u32) -> Result<Vec<u32>, GfxError> {
    base_256(addr)?;
    let ib = addr + 256;
    let mut d = vec![0; CLEAR_STATE_HEADER_DWORDS];
    if let Some(h) = d.get_mut(..3) {
        h.copy_from_slice(&[(ib >> 32) as u32, ib as u32, csb_size()]);
    }
    d.extend(csb_buffer(raster_config));
    Ok(d)
}

/// `gfx_v6_0_rlc_resume`: stop, reset, point the RLC at its buffers, clear
/// load balancing, upload the ucode (RLC_UCODE_ADDR i / DATA pairs), set
/// LBPW from `mc_seq_misc0` (MC_SEQ_MISC0 as read) and start.
pub fn resume(
    fw: &RlcFirmware<'_>,
    bufs: &RlcBuffers,
    mc_seq_misc0: u32,
) -> Result<Vec<Step>, GfxError> {
    let pg = init_pg(bufs)?;
    let mut s = Vec::with_capacity(64 + 2 * fw.ucode_dwords());
    s.extend(stop());
    s.extend(reset());
    s.extend(pg.map(|w| Step::Reg(RegStep::Write(w))));
    // gfx_v6_0_init_cg is empty.
    s.extend([
        Step::write(regs::RLC_RL_BASE, 0),
        Step::write(regs::RLC_RL_SIZE, 0),
        Step::write(regs::RLC_LB_CNTL, 0),
        Step::write(regs::RLC_LB_CNTR_MAX, 0xFFFF_FFFF),
        Step::write(regs::RLC_LB_CNTR_INIT, 0),
        Step::write(regs::RLC_LB_INIT_CU_MASK, 0xFFFF_FFFF),
        Step::write(regs::RLC_MC_CNTL, 0),
        Step::write(regs::RLC_UCODE_CNTL, 0),
    ]);
    for (i, word) in (0u32..).zip(fw.ucode_words()) {
        s.push(Step::write(regs::RLC_UCODE_ADDR, i));
        s.push(Step::write(regs::RLC_UCODE_DATA, word));
    }
    s.push(Step::write(regs::RLC_UCODE_ADDR, 0));
    s.extend(enable_lbpw(lbpw_supported(mc_seq_misc0)));
    s.extend(start());
    Ok(s)
}
