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
//! The colour pipe and output format registers of one CRTC, as
//! dce_v6_0.c (MIT, notice above) programs them around a modeset:
//! `dce_v6_0_crtc_load_lut` with the identity ramp DRM starts with (every
//! stage bypassed except the input LUT), `_hide_cursor`, `_program_fmt`
//! (8 bpc truncation, no dithering), and `_set_interleave`.
use alloc::vec::Vec;

use super::regs::{CRTC_OFFSETS, DATA_FORMAT};
use crate::RegWrite;

/// Register offsets (CRTC 0; add the CRTC offset).
pub mod reg {
    #![allow(missing_docs)]
    pub const INPUT_GAMMA_CONTROL: u32 = 0x1A10;
    pub const PRESCALE_GRPH_CONTROL: u32 = 0x1A2D;
    pub const PRESCALE_OVL_CONTROL: u32 = 0x1A31;
    pub const INPUT_CSC_CONTROL: u32 = 0x1A35;
    pub const OUTPUT_CSC_CONTROL: u32 = 0x1A3C;
    /// Written 0 by Linux ("match this to the depth of the crtc fmt block").
    pub const DENORM_CONTROL: u32 = 0x1A50;
    pub const DEGAMMA_CONTROL: u32 = 0x1A58;
    pub const GAMUT_REMAP_CONTROL: u32 = 0x1A59;
    pub const CUR_CONTROL: u32 = 0x1A66;
    pub const DC_LUT_RW_MODE: u32 = 0x1A78;
    pub const DC_LUT_RW_INDEX: u32 = 0x1A79;
    pub const DC_LUT_30_COLOR: u32 = 0x1A7C;
    pub const DC_LUT_WRITE_EN_MASK: u32 = 0x1A7E;
    pub const DC_LUT_CONTROL: u32 = 0x1A80;
    pub const DC_LUT_BLACK_OFFSET_BLUE: u32 = 0x1A81;
    pub const DC_LUT_BLACK_OFFSET_GREEN: u32 = 0x1A82;
    pub const DC_LUT_BLACK_OFFSET_RED: u32 = 0x1A83;
    pub const DC_LUT_WHITE_OFFSET_BLUE: u32 = 0x1A84;
    pub const DC_LUT_WHITE_OFFSET_GREEN: u32 = 0x1A85;
    pub const DC_LUT_WHITE_OFFSET_RED: u32 = 0x1A86;
    pub const REGAMMA_CONTROL: u32 = 0x1AA0;
    pub const FMT_BIT_DEPTH_CONTROL: u32 = 0x1BF2;
}

/// PRESCALE_*_CONTROL: bypass.
const PRESCALE_BYPASS: u32 = 0x10;
/// CUR_CONTROL: 24.8 pre-multiplied mode, urgent at 1/2, cursor off.
const CURSOR_HIDDEN: u32 = 2 << 8 | 4 << 24;
/// FMT_BIT_DEPTH_CONTROL: truncate to 8 bits.
const FMT_TRUNCATE_8: u32 = 0x01 | 0x10;
/// DATA_FORMAT: interleave (interlaced modes).
const INTERLEAVE_EN: u32 = 0x1;

/// One DC_LUT_30_COLOR entry of the identity ramp (DRM's `i << 8`
/// gamma, cut to 10 bits per channel as `dce_v6_0_crtc_load_lut` does).
pub fn identity_lut_entry(i: u8) -> u32 {
    let v = (u32::from(i) << 8 & 0xFFC0) >> 6;
    v << 20 | v << 10 | v
}

/// A DC_LUT_30_COLOR entry from 16-bit red, green and blue (10 bits each).
pub fn lut_entry([r, g, b]: [u16; 3]) -> u32 {
    let c = |v: u16| u32::from(v >> 6);
    c(r) << 20 | c(g) << 10 | c(b)
}

/// `dce_v6_0_crtc_load_lut` with `colours` as the 256 ramp entries.
fn lut_writes(crtc: usize, colours: impl Iterator<Item = u32>) -> Option<Vec<RegWrite>> {
    use reg::*;
    let off = *CRTC_OFFSETS.get(crtc)?;
    let w = |r: u32, v: u32| RegWrite::new(r + off, v);
    let mut v = Vec::with_capacity(256 + 20);
    v.extend([
        w(INPUT_CSC_CONTROL, 0),
        w(PRESCALE_GRPH_CONTROL, PRESCALE_BYPASS),
        w(PRESCALE_OVL_CONTROL, PRESCALE_BYPASS),
        w(INPUT_GAMMA_CONTROL, 0),
        w(DC_LUT_CONTROL, 0),
        w(DC_LUT_BLACK_OFFSET_BLUE, 0),
        w(DC_LUT_BLACK_OFFSET_GREEN, 0),
        w(DC_LUT_BLACK_OFFSET_RED, 0),
        w(DC_LUT_WHITE_OFFSET_BLUE, 0xFFFF),
        w(DC_LUT_WHITE_OFFSET_GREEN, 0xFFFF),
        w(DC_LUT_WHITE_OFFSET_RED, 0xFFFF),
        w(DC_LUT_RW_MODE, 0),
        w(DC_LUT_WRITE_EN_MASK, 0x7),
        w(DC_LUT_RW_INDEX, 0),
    ]);
    v.extend(colours.map(|c| w(DC_LUT_30_COLOR, c)));
    v.extend([
        w(DEGAMMA_CONTROL, 0),
        w(GAMUT_REMAP_CONTROL, 0),
        w(REGAMMA_CONTROL, 0),
        w(OUTPUT_CSC_CONTROL, 0),
        w(DENORM_CONTROL, 0),
    ]);
    Some(v)
}

/// `dce_v6_0_crtc_load_lut` with the identity ramp.
pub fn load_lut_writes(crtc: usize) -> Option<Vec<RegWrite>> {
    lut_writes(crtc, (0..=255u8).map(identity_lut_entry))
}

/// `dce_v6_0_crtc_load_lut` with a client's gamma ramp: 256 entries of
/// 16-bit red, green and blue (`crtc->gamma_store`).
pub fn gamma_lut_writes(crtc: usize, lut: &[[u16; 3]]) -> Option<Vec<RegWrite>> {
    if lut.len() != 256 {
        return None;
    }
    lut_writes(crtc, lut.iter().map(|&e| lut_entry(e)))
}

/// `dce_v6_0_hide_cursor`.
pub fn hide_cursor_write(crtc: usize) -> Option<RegWrite> {
    Some(RegWrite::new(
        reg::CUR_CONTROL + *CRTC_OFFSETS.get(crtc)?,
        CURSOR_HIDDEN,
    ))
}

/// `dce_v6_0_program_fmt` without dithering: nothing for unknown (0) or
/// 10+ bpc, truncation for 6 and 8.
pub fn fmt_write(crtc: usize, bpc: u8) -> Option<Option<RegWrite>> {
    let off = *CRTC_OFFSETS.get(crtc)?;
    let v = match bpc {
        0 => return Some(None),
        6 => 0x01,
        8 => FMT_TRUNCATE_8,
        _ => 0,
    };
    Some(Some(RegWrite::new(reg::FMT_BIT_DEPTH_CONTROL + off, v)))
}

/// `dce_v6_0_set_interleave`.
pub fn interleave_write(crtc: usize, interlaced: bool) -> Option<RegWrite> {
    let v = if interlaced { INTERLEAVE_EN } else { 0 };
    Some(RegWrite::new(DATA_FORMAT + *CRTC_OFFSETS.get(crtc)?, v))
}
