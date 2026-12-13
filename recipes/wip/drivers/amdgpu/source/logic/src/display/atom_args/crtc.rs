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
//! CRTC tables: SetCRTC_Timing, SetCRTC_UsingDTDTiming, EnableCRTC,
//! BlankCRTC, UpdateCRTC_DoubleBufferRegisters, EnableDispPowerGating.
//!
//! Ported from atombios_crtc.c (MIT, notice above):
//! `amdgpu_atombios_crtc_set_dtd_timing`, `_enable`, `_blank`, `_lock`,
//! `_powergate`; SetCRTC_Timing filled as radeon's
//! `atombios_crtc_set_timing` (amdgpu's DCE6 path uses the DTD table).
//! Borders / overscan are 0 (no scaling).
use super::{le16, ArgsError};
use crate::display::mode::{flags, Mode};

/// ATOM_MODE_MISC_INFO bits.
const ATOM_HSYNC_POLARITY: u16 = 0x02;
const ATOM_VSYNC_POLARITY: u16 = 0x04;
const ATOM_COMPOSITESYNC: u16 = 0x40;
const ATOM_INTERLACE: u16 = 0x80;
const ATOM_DOUBLE_CLOCK_MODE: u16 = 0x100;

fn misc(mode: &Mode) -> [u8; 2] {
    let map = [
        (flags::NVSYNC, ATOM_VSYNC_POLARITY),
        (flags::NHSYNC, ATOM_HSYNC_POLARITY),
        (flags::CSYNC, ATOM_COMPOSITESYNC),
        (flags::INTERLACE, ATOM_INTERLACE),
        (flags::DBLSCAN, ATOM_DOUBLE_CLOCK_MODE),
    ];
    let m = map
        .iter()
        .filter(|(f, _)| mode.flags & f != 0)
        .fold(0, |a, (_, b)| a | b);
    m.to_le_bytes()
}

fn put16s(out: &mut [u8; 24], values: [u32; 8]) -> Result<(), ArgsError> {
    for (i, v) in values.into_iter().enumerate() {
        let b = le16(v)?;
        if let Some(dst) = out.get_mut(2 * i..2 * i + 2) {
            dst.copy_from_slice(&b);
        }
    }
    Ok(())
}

fn sub(a: u32, b: u32) -> Result<u32, ArgsError> {
    a.checked_sub(b).ok_or(ArgsError::OutOfRange)
}

/// SET_CRTC_TIMING_PARAMETERS (24 bytes).
pub fn set_crtc_timing(crtc: u8, m: &Mode) -> Result<[u8; 24], ArgsError> {
    let mut b = [0u8; 24];
    put16s(
        &mut b,
        [
            m.htotal,
            m.hdisplay,
            m.hsync_start,
            sub(m.hsync_end, m.hsync_start)?,
            m.vtotal,
            m.vdisplay,
            m.vsync_start,
            sub(m.vsync_end, m.vsync_start)?,
        ],
    )?;
    let [m0, m1] = misc(m);
    b[16] = m0;
    b[17] = m1;
    b[18] = crtc;
    Ok(b)
}

/// SET_CRTC_USING_DTD_TIMING_PARAMETERS (24 bytes).
pub fn dtd_timing(crtc: u8, m: &Mode) -> Result<[u8; 24], ArgsError> {
    let mut b = [0u8; 24];
    put16s(
        &mut b,
        [
            m.hdisplay,
            sub(m.htotal, m.hdisplay)?,
            m.vdisplay,
            sub(m.vtotal, m.vdisplay)?,
            sub(m.hsync_start, m.hdisplay)?,
            sub(m.hsync_end, m.hsync_start)?,
            sub(m.vsync_start, m.vdisplay)?,
            sub(m.vsync_end, m.vsync_start)?,
        ],
    )?;
    let [m0, m1] = misc(m);
    b[16] = m0;
    b[17] = m1;
    b[20] = crtc;
    Ok(b)
}

/// ENABLE_CRTC_PARAMETERS.
pub fn enable_crtc(crtc: u8, enable: bool) -> [u8; 4] {
    [crtc, u8::from(enable), 0, 0]
}

/// BLANK_CRTC_PARAMETERS (black = 0).
pub fn blank_crtc(crtc: u8, blank: bool) -> [u8; 8] {
    [crtc, u8::from(blank), 0, 0, 0, 0, 0, 0]
}

/// UpdateCRTC_DoubleBufferRegisters takes ENABLE_CRTC_PARAMETERS.
pub fn crtc_lock(crtc: u8, lock: bool) -> [u8; 4] {
    enable_crtc(crtc, lock)
}

/// ENABLE_DISP_POWER_GATING_PARAMETERS_V2_1 (ucDispPipeId, ucEnable).
pub fn powergate(crtc: u8, enable: bool) -> [u8; 4] {
    enable_crtc(crtc, enable)
}
