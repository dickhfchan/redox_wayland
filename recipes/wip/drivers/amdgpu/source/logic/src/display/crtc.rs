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
//! CRTC enable/blank and interrupt-mask register writes.
//!
//! Ported from Linux dce_v6_0.c (MIT, notice above): `dce_v6_0_disable_dce`
//! (per CRTC), `dce_v6_0_set_vga_render_state(false)`,
//! `dce_v6_0_grph_enable`, `dce_v6_0_set_crtc_vblank_interrupt_state` and
//! `dce_v6_0_set_pageflip_irq_state`. Register-level blanking
//! sets CRTC_BLANK_DATA_EN (dce_6_0_sh_mask.h), as radeon does on DCE6;
//! modesetting itself blanks and enables through the BlankCRTC /
//! EnableCRTC tables ([`super::atom_args`]), as Linux does.
use alloc::vec;
use alloc::vec::Vec;

use super::regs::{self, crtc as f, grph, CRTC_OFFSETS};
use crate::RegWrite;

/// CRTCn_REGISTER_OFFSET.
pub fn crtc_offset(crtc: usize) -> Option<u32> {
    CRTC_OFFSETS.get(crtc).copied()
}

/// Turn off a running CRTC: lock, clear CRTC_MASTER_EN, unlock. Empty if
/// `crtc_control` (the value read) shows it already off.
pub fn disable_crtc_writes(crtc: usize, crtc_control: u32) -> Option<Vec<RegWrite>> {
    let off = crtc_offset(crtc)?;
    if crtc_control & f::MASTER_EN == 0 {
        return Some(Vec::new());
    }
    Some(vec![
        RegWrite::new(regs::CRTC_UPDATE_LOCK + off, f::UPDATE_LOCK),
        RegWrite::new(regs::CRTC_CONTROL + off, crtc_control & !f::MASTER_EN),
        RegWrite::new(regs::CRTC_UPDATE_LOCK + off, 0),
    ])
}

fn set_bit(value: u32, bit: u32, on: bool) -> u32 {
    if on {
        value | bit
    } else {
        value & !bit
    }
}

/// Blank (black) or unblank the CRTC output via CRTC_BLANK_CONTROL.
pub fn blank_write(crtc: usize, blank: bool, blank_control: u32) -> Option<RegWrite> {
    let off = crtc_offset(crtc)?;
    Some(RegWrite::new(
        regs::CRTC_BLANK_CONTROL + off,
        set_bit(blank_control, f::BLANK_DATA_EN, blank),
    ))
}

/// `dce_v6_0_grph_enable`.
pub fn grph_enable_write(crtc: usize, enable: bool) -> Option<RegWrite> {
    Some(RegWrite::new(
        regs::GRPH_ENABLE + crtc_offset(crtc)?,
        u32::from(enable),
    ))
}

/// `dce_v6_0_set_vga_render_state(false)`: stop the VGA renderer.
pub fn vga_render_disable_write(vga_render_control: u32) -> RegWrite {
    RegWrite::new(
        regs::VGA_RENDER_CONTROL,
        vga_render_control & !regs::VGA_VSTATUS_CNTL_MASK,
    )
}

/// `dce_v6_0_set_crtc_vblank_interrupt_state`.
pub fn vblank_irq_write(crtc: usize, enable: bool, int_mask: u32) -> Option<RegWrite> {
    let off = crtc_offset(crtc)?;
    Some(RegWrite::new(
        regs::INT_MASK + off,
        set_bit(int_mask, f::VBLANK_INT_MASK, enable),
    ))
}

/// `dce_v6_0_set_pageflip_irq_state`.
pub fn pflip_irq_write(crtc: usize, enable: bool, grph_int_control: u32) -> Option<RegWrite> {
    let off = crtc_offset(crtc)?;
    let v = set_bit(grph_int_control, grph::PFLIP_INT_MASK, enable);
    Some(RegWrite::new(regs::GRPH_INTERRUPT_CONTROL + off, v))
}
