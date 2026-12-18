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
//! How a scanout buffer is laid out in memory: the tiling fields of
//! GRPH_CONTROL, from the tiling flags userspace set on the BO.
//!
//! Ported from Linux dce_v6_0.c (MIT, notice above): the tiling part of
//! `dce_v6_0_crtc_do_set_base`, with `AMDGPU_TILING_*` of amdgpu_drm.h.
//! Linux scans out every array mode it does not know as linear; here
//! those are refused.
use super::regs::grph;

/// `AMDGPU_TILING_GET(flags, field)`.
fn field(flags: u64, shift: u32, mask: u64) -> u32 {
    // the masks are at most 5 bits
    ((flags >> shift) & mask) as u32
}

/// AMDGPU_TILING_ARRAY_MODE values (ARRAY_* of the GFX block).
const ARRAY_LINEAR_GENERAL: u32 = 0;
const ARRAY_LINEAR_ALIGNED: u32 = 1;
const ARRAY_1D_TILED_THIN1: u32 = 2;
const ARRAY_2D_TILED_THIN1: u32 = 4;

/// The tiling of a scanout surface, as GRPH_CONTROL bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tiling(u32);

impl Tiling {
    /// A linear surface with pipe config 0 (dumb buffers).
    pub const LINEAR: Self = Self(0);

    /// The tiling `flags` (a BO's `tiling_flags`) describe, if a CRTC
    /// can scan it out: linear, 1D thin or 2D thin.
    pub fn from_flags(flags: u64) -> Option<Self> {
        let pipe = field(flags, 4, 0x1F) << grph::PIPE_CONFIG_SHIFT;
        let array = match field(flags, 0, 0xF) {
            ARRAY_LINEAR_GENERAL | ARRAY_LINEAR_ALIGNED => 0,
            ARRAY_1D_TILED_THIN1 => grph::ARRAY_1D_TILED_THIN1 << grph::ARRAY_MODE_SHIFT,
            ARRAY_2D_TILED_THIN1 => {
                field(flags, 21, 0x3) << grph::NUM_BANKS_SHIFT
                    | grph::ARRAY_2D_TILED_THIN1 << grph::ARRAY_MODE_SHIFT
                    | field(flags, 9, 0x7) << grph::TILE_SPLIT_SHIFT
                    | field(flags, 15, 0x3) << grph::BANK_WIDTH_SHIFT
                    | field(flags, 17, 0x3) << grph::BANK_HEIGHT_SHIFT
                    | field(flags, 19, 0x3) << grph::MACRO_TILE_ASPECT_SHIFT
            }
            _ => return None,
        };
        Some(Self(array | pipe))
    }

    /// The bits to OR into GRPH_CONTROL.
    pub fn grph_control(self) -> u32 {
        self.0
    }

    /// Whether the pixels are in raster order.
    pub fn is_linear(self) -> bool {
        self.0 & grph::ARRAY_MODE_MASK == 0
    }
}
