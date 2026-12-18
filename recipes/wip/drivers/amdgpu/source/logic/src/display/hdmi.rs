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
//! The HDMI packets of one DIG, as dce_v6_0.c (MIT, notice above) sets
//! them up in `dce_v6_0_afmt_setmode`: AV mute, the null and general
//! control packets, the AVI infoframe, and its send bits.
//!
//! Audio is left out: no ACR, DTO, audio infoframe or sample packets.
//!
//! The AVI infoframe is what `drm_hdmi_avi_infoframe_from_display_mode`
//! builds for a mode it sends no VIC for, which is every mode here:
//! RGB, no VIC. A sink treats that as IT content with full-range RGB,
//! which is what the CRTC puts out; a CEA VIC would have it expect
//! limited range. Linux sends VIC 0 for the HDMI 1.4 4K modes as well
//! (their code belongs in a vendor infoframe this hardware path never
//! sends), so 3840x2160@30 goes out exactly as it does under Linux.
use alloc::vec::Vec;

use super::regs::CRTC_OFFSETS;
use crate::RegWrite;

/// AFMT register offsets of DIG 0; add the DIG's offset (the same
/// spacing as the CRTCs: `dig_offsets` in dce_v6_0.c).
pub mod reg {
    #![allow(missing_docs)]
    pub const HDMI_VBI_PACKET_CONTROL: u32 = 0x1C10;
    pub const HDMI_INFOFRAME_CONTROL0: u32 = 0x1C11;
    pub const HDMI_INFOFRAME_CONTROL1: u32 = 0x1C12;
    pub const HDMI_GC: u32 = 0x1C16;
    /// AFMT_AVI_INFO0; INFO1..3 follow.
    pub const AFMT_AVI_INFO0: u32 = 0x1C21;
}

const GC_AVMUTE: u32 = 1 << 0;
const VBI_NULL_SEND: u32 = 1 << 0;
const VBI_GC_SEND: u32 = 1 << 4;
const VBI_GC_CONT: u32 = 1 << 5;
const AVI_INFO_SEND: u32 = 1 << 0;
const AVI_INFO_CONT: u32 = 1 << 1;
const AVI_INFO_LINE_MASK: u32 = 0x3F;
const AUDIO_INFO_LINE_MASK: u32 = 0x3F00;
/// The line both infoframes go out on ("anything other than 0").
const INFO_LINE: u32 = 2;

/// Header (3 bytes), checksum, 13 payload bytes.
pub const AVI_INFOFRAME_SIZE: usize = 17;

/// The AVI infoframe: version 2, RGB, active format "same as picture",
/// no VIC (see the module docs).
pub fn avi_infoframe() -> [u8; AVI_INFOFRAME_SIZE] {
    let mut f = [0u8; AVI_INFOFRAME_SIZE];
    // type, version, length; [3] is the checksum
    let head = [0x82, 0x02, 0x0D, 0x00, 0x10, 0x08];
    for (d, s) in f.iter_mut().zip(head) {
        *d = s;
    }
    let sum = f.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    if let Some(c) = f.get_mut(3) {
        *c = 0u8.wrapping_sub(sum);
    }
    f
}

/// AFMT_AVI_INFO0..3 for `frame`: the checksum and payload, little
/// endian, with the version in the top byte of INFO3.
pub fn avi_info_words(frame: &[u8; AVI_INFOFRAME_SIZE]) -> [u32; 4] {
    let [_, version, _, body @ ..] = *frame;
    let mut words = [0u32; 4];
    for (w, c) in words.iter_mut().zip(body.chunks(4)) {
        *w = c
            .iter()
            .enumerate()
            .fold(0, |a, (i, &b)| a | u32::from(b) << (8 * i));
    }
    let [a, b, c, d] = words;
    [a, b, c, d | u32::from(version) << 24]
}

/// Current values of the registers the setup modifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AfmtReads {
    /// HDMI_GC.
    pub gc: u32,
    /// HDMI_VBI_PACKET_CONTROL.
    pub vbi: u32,
    /// HDMI_INFOFRAME_CONTROL0.
    pub infoframe0: u32,
    /// HDMI_INFOFRAME_CONTROL1.
    pub infoframe1: u32,
}

/// The register offset of DIG `dig`'s AFMT block.
pub fn afmt_offset(dig: u8) -> Option<u32> {
    CRTC_OFFSETS.get(usize::from(dig)).copied()
}

/// The writes that make DIG `dig` send HDMI packets; `None` if there is
/// no such DIG.
pub fn afmt_writes(dig: u8, r: AfmtReads) -> Option<Vec<RegWrite>> {
    let off = afmt_offset(dig)?;
    let w = |reg: u32, value: u32| RegWrite {
        reg: reg + off,
        value,
    };
    let mut v = alloc::vec![
        w(reg::HDMI_GC, r.gc | GC_AVMUTE),
        w(
            reg::HDMI_VBI_PACKET_CONTROL,
            r.vbi | VBI_NULL_SEND | VBI_GC_SEND | VBI_GC_CONT,
        ),
    ];
    for (i, word) in (0u32..).zip(avi_info_words(&avi_infoframe())) {
        v.push(w(reg::AFMT_AVI_INFO0 + i, word));
    }
    v.push(w(reg::HDMI_GC, r.gc & !GC_AVMUTE));
    v.push(w(
        reg::HDMI_INFOFRAME_CONTROL0,
        r.infoframe0 | AVI_INFO_SEND | AVI_INFO_CONT,
    ));
    let lines = r.infoframe1 & !(AVI_INFO_LINE_MASK | AUDIO_INFO_LINE_MASK);
    v.push(w(
        reg::HDMI_INFOFRAME_CONTROL1,
        lines | INFO_LINE | INFO_LINE << 8,
    ));
    Some(v)
}
