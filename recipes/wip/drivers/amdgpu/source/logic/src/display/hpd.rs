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
//! Hot-plug detect and display interrupts.
//!
//! Ported from Linux dce_v6_0.c (MIT, notice above): `dce_v6_0_hpd_sense`,
//! `_hpd_set_polarity`, `_hpd_int_ack`, `_hpd_init` / `_hpd_fini` (the
//! enable bits), `_set_hpd_irq_state`, `interrupt_status_offsets`, and the
//! acks of `dce_v6_0_crtc_irq`, `_pageflip_irq` and `_hpd_irq`. Source IDs
//! are the ones `dce_v6_0_sw_init` registers and [`crate::ih`] classifies.
use alloc::vec::Vec;

use super::regs::{
    self, crtc as f, grph, hpd as h, CRTC_OFFSETS, DISP_INTERRUPT_STATUS, HPD_OFFSETS,
};
use crate::ih::{src, CrtcEvent, IrqSource};
use crate::RegWrite;

/// IV source ID of hot-plug interrupts (src_data is the HPD pin).
pub const HPD_SRC_ID: u32 = src::HPD;

/// The registers of HPD pin `n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HpdRegs {
    /// DC_HPDn_INT_STATUS.
    pub int_status: u32,
    /// DC_HPDn_INT_CONTROL.
    pub int_control: u32,
    /// DC_HPDn_CONTROL.
    pub control: u32,
}

/// Registers of HPD pin `hpd` (0-based).
pub fn hpd_regs(hpd: usize) -> Option<HpdRegs> {
    let o = *HPD_OFFSETS.get(hpd)?;
    Some(HpdRegs {
        int_status: regs::DC_HPD1_INT_STATUS + o,
        int_control: regs::DC_HPD1_INT_CONTROL + o,
        control: regs::DC_HPD1_CONTROL + o,
    })
}

/// Whether a sink is connected, from DC_HPDn_INT_STATUS.
pub fn hpd_sense(int_status: u32) -> bool {
    int_status & h::INT_STATUS_SENSE != 0
}

fn set_bit(value: u32, bit: u32, on: bool) -> u32 {
    if on {
        value | bit
    } else {
        value & !bit
    }
}

/// Acknowledge the HPD interrupt (`dce_v6_0_hpd_int_ack`).
pub fn hpd_ack_write(hpd: usize, int_control: u32) -> Option<RegWrite> {
    Some(RegWrite::new(
        hpd_regs(hpd)?.int_control,
        int_control | h::INT_ACK,
    ))
}

/// Arm the HPD interrupt for the next change (`dce_v6_0_hpd_set_polarity`).
pub fn hpd_polarity_write(hpd: usize, int_control: u32, connected: bool) -> Option<RegWrite> {
    let v = set_bit(int_control, h::INT_POLARITY, !connected);
    Some(RegWrite::new(hpd_regs(hpd)?.int_control, v))
}

/// Enable or disable the HPD pin (`dce_v6_0_hpd_init` / `_fini`).
pub fn hpd_enable_write(hpd: usize, control: u32, enable: bool) -> Option<RegWrite> {
    Some(RegWrite::new(
        hpd_regs(hpd)?.control,
        set_bit(control, h::EN, enable),
    ))
}

/// Set up a pin as `dce_v6_0_hpd_init` does, from DC_HPDn_CONTROL and
/// DC_HPDn_INT_CONTROL as read: enable it, arm it for the next change of
/// `connected`, ack what it latched, enable its interrupt. The polarity
/// goes before the ack: while it matches the sense, a level-sensitive
/// pin would latch again.
pub fn hpd_arm_writes(
    hpd: usize,
    control: u32,
    int_control: u32,
    connected: bool,
) -> Option<Vec<RegWrite>> {
    let enable = hpd_enable_write(hpd, control, true)?;
    let polarity = hpd_polarity_write(hpd, int_control & !h::INT_ACK, connected)?;
    let ack = hpd_ack_write(hpd, polarity.value)?;
    let int_en = hpd_int_enable_write(hpd, polarity.value, true)?;
    Some(alloc::vec![enable, polarity, ack, int_en])
}

/// Enable or disable the HPD interrupt (`dce_v6_0_set_hpd_irq_state`).
pub fn hpd_int_enable_write(hpd: usize, int_control: u32, enable: bool) -> Option<RegWrite> {
    Some(RegWrite::new(
        hpd_regs(hpd)?.int_control,
        set_bit(int_control, h::INT_EN, enable),
    ))
}

/// One entry of `interrupt_status_offsets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispIntStatus {
    /// The DISP_INTERRUPT_STATUS* register.
    pub reg: u32,
    /// LB_Dn_VBLANK_INTERRUPT.
    pub vblank: u32,
    /// LB_Dn_VLINE_INTERRUPT.
    pub vline: u32,
    /// DC_HPDn_INTERRUPT.
    pub hpd: u32,
}

/// Status register and bits for CRTC / HPD pin `n`.
pub fn disp_int_status(n: usize) -> Option<DispIntStatus> {
    Some(DispIntStatus {
        reg: *DISP_INTERRUPT_STATUS.get(n)?,
        vblank: f::DISP_VBLANK,
        vline: f::DISP_VLINE,
        hpd: f::DISP_HPD,
    })
}

/// The vblank/vline source ID of CRTC `crtc`.
pub fn vblank_src_id(crtc: u8) -> Option<u32> {
    (usize::from(crtc) < CRTC_OFFSETS.len()).then(|| src::CRTC0 + u32::from(crtc))
}

/// The page-flip source ID of CRTC `crtc`.
pub fn pflip_src_id(crtc: u8) -> Option<u32> {
    (usize::from(crtc) < CRTC_OFFSETS.len()).then(|| src::PFLIP0 + 2 * u32::from(crtc))
}

/// The register a handler reads before acking `source`.
pub fn status_reg_for(source: &IrqSource) -> Option<u32> {
    match *source {
        IrqSource::Crtc { crtc, .. } => Some(disp_int_status(usize::from(crtc))?.reg),
        IrqSource::Hotplug { hpd } => Some(disp_int_status(usize::from(hpd))?.reg),
        IrqSource::PageFlip { crtc } => {
            Some(regs::GRPH_INTERRUPT_STATUS + *CRTC_OFFSETS.get(usize::from(crtc))?)
        }
        _ => None,
    }
}

/// `dce_v6_0_crtc_irq`'s ack, given the DISP_INTERRUPT_STATUS value.
pub fn crtc_irq_ack(crtc: usize, event: CrtcEvent, disp_int: u32) -> Option<RegWrite> {
    let off = *CRTC_OFFSETS.get(crtc)?;
    let (mask, reg, ack) = match event {
        CrtcEvent::Vblank => (f::DISP_VBLANK, regs::VBLANK_STATUS, f::VBLANK_ACK),
        CrtcEvent::Vline => (f::DISP_VLINE, regs::VLINE_STATUS, f::VLINE_ACK),
        CrtcEvent::Other(_) => return None,
    };
    (disp_int & mask != 0).then(|| RegWrite::new(reg + off, ack))
}

/// Whether `dce_v6_0_hpd_irq` would act (then ack with [`hpd_ack_write`]
/// and re-probe the connector).
pub fn hpd_irq_pending(hpd: usize, disp_int: u32) -> bool {
    disp_int_status(hpd).is_some_and(|s| disp_int & s.hpd != 0)
}

/// `dce_v6_0_pageflip_irq`'s ack, given GRPH_INTERRUPT_STATUS.
pub fn pflip_ack(crtc: usize, grph_int_status: u32) -> Option<RegWrite> {
    let off = *CRTC_OFFSETS.get(crtc)?;
    (grph_int_status & grph::PFLIP_INT_OCCURRED != 0)
        .then(|| RegWrite::new(regs::GRPH_INTERRUPT_STATUS + off, grph::PFLIP_INT_CLEAR))
}
