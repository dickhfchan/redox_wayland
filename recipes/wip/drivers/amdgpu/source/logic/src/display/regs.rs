/*
 * Copyright (C) 2016 Advanced Micro Devices, Inc.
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
//! DCE 6.0 register numbers (dword indices) and fields used by M1, from
//! asic_reg/dce/dce_6_0_d.h, dce_6_0_sh_mask.h, sid.h and si_enums.h, plus
//! the per-instance offset tables of dce_v6_0.c (MIT, notice above).
#![allow(missing_docs)]

use super::{MAX_CRTCS, MAX_HPD};

/// CRTCn_REGISTER_OFFSET (sid.h): added to every per-CRTC register.
pub const CRTC_OFFSETS: [u32; MAX_CRTCS] = [0x0000, 0x0300, 0x2600, 0x2900, 0x2C00, 0x2F00];
/// HPDn_REGISTER_OFFSET (sid.h).
pub const HPD_OFFSETS: [u32; MAX_HPD] = [0x0, 0x3, 0x6, 0x9, 0xC, 0xF];
/// D1VGA_CONTROL .. D6VGA_CONTROL (dce_v6_0.c vga_control_regs).
pub const VGA_CONTROL: [u32; MAX_CRTCS] = [0x00CC, 0x00CE, 0x00F8, 0x00F9, 0x00FA, 0x00FB];
/// DISP_INTERRUPT_STATUS, _CONTINUE .. _CONTINUE5.
pub const DISP_INTERRUPT_STATUS: [u32; MAX_CRTCS] =
    [0x183D, 0x183E, 0x183F, 0x1840, 0x1853, 0x1854];

pub const VGA_RENDER_CONTROL: u32 = 0x00C0;
pub const VGA_VSTATUS_CNTL_MASK: u32 = 0x0003_0000;

// Graphics surface (per CRTC).
pub const GRPH_ENABLE: u32 = 0x1A00;
pub const GRPH_CONTROL: u32 = 0x1A01;
pub const GRPH_LUT_10BIT_BYPASS: u32 = 0x1A02;
pub const GRPH_SWAP_CNTL: u32 = 0x1A03;
pub const GRPH_PRIMARY_SURFACE_ADDRESS: u32 = 0x1A04;
pub const GRPH_SECONDARY_SURFACE_ADDRESS: u32 = 0x1A05;
pub const GRPH_PITCH: u32 = 0x1A06;
pub const GRPH_PRIMARY_SURFACE_ADDRESS_HIGH: u32 = 0x1A07;
pub const GRPH_SECONDARY_SURFACE_ADDRESS_HIGH: u32 = 0x1A08;
pub const GRPH_SURFACE_OFFSET_X: u32 = 0x1A09;
pub const GRPH_SURFACE_OFFSET_Y: u32 = 0x1A0A;
pub const GRPH_X_START: u32 = 0x1A0B;
pub const GRPH_Y_START: u32 = 0x1A0C;
pub const GRPH_X_END: u32 = 0x1A0D;
pub const GRPH_Y_END: u32 = 0x1A0E;
pub const GRPH_FLIP_CONTROL: u32 = 0x1A12;
pub const GRPH_INTERRUPT_STATUS: u32 = 0x1A16;
pub const GRPH_INTERRUPT_CONTROL: u32 = 0x1A17;
pub const DATA_FORMAT: u32 = 0x1AC0;
pub const DESKTOP_HEIGHT: u32 = 0x1AC1;
pub const DC_LB_MEMORY_SPLIT: u32 = 0x1AC3;
pub const PRIORITY_A_CNT: u32 = 0x1AC6;
pub const PRIORITY_B_CNT: u32 = 0x1AC7;
pub const INT_MASK: u32 = 0x1AD0;
pub const VLINE_STATUS: u32 = 0x1AEE;
pub const VBLANK_STATUS: u32 = 0x1AEF;
pub const DPG_PIPE_ARBITRATION_CONTROL3: u32 = 0x1B32;
pub const DPG_PIPE_URGENCY_CONTROL: u32 = 0x1B33;
pub const VIEWPORT_START: u32 = 0x1B5C;
pub const VIEWPORT_SIZE: u32 = 0x1B5D;
pub const CRTC_CONTROL: u32 = 0x1B9C;
pub const CRTC_BLANK_CONTROL: u32 = 0x1B9D;
pub const CRTC_UPDATE_LOCK: u32 = 0x1BB5;
pub const MASTER_UPDATE_MODE: u32 = 0x1BBE;

/// PIPE0_DMIF_BUFFER_CONTROL; pipe n is at `+ 8 * n`.
pub const PIPE0_DMIF_BUFFER_CONTROL: u32 = 0x0328;
pub const DMIF_BUFFERS_ALLOCATION_COMPLETED: u32 = 0x10;

// HPD block (per HPD pin).
pub const DC_HPD1_INT_STATUS: u32 = 0x1807;
pub const DC_HPD1_INT_CONTROL: u32 = 0x1808;
pub const DC_HPD1_CONTROL: u32 = 0x1809;
/// The GPIO register the VBIOS's HPD pins live in (dce_v6_0_hpd_get_gpio_reg).
pub const DC_GPIO_HPD_A: u32 = 0x196D;

/// MC_SHARED_CHMAP (gmc_6_0_d.h) and its NOOFCHAN field.
pub const MC_SHARED_CHMAP: u32 = 0x0801;
pub const NOOFCHAN_MASK: u32 = 0xF000;
pub const NOOFCHAN_SHIFT: u32 = 12;

/// GRPH_CONTROL fields and values.
pub mod grph {
    pub const DEPTH_SHIFT: u32 = 0;
    pub const FORMAT_SHIFT: u32 = 8;
    pub const ARRAY_MODE_SHIFT: u32 = 20;
    pub const ARRAY_MODE_MASK: u32 = 0xF << ARRAY_MODE_SHIFT;
    /// Tiling fields (2D tiled surfaces) and the pipe config.
    pub const NUM_BANKS_SHIFT: u32 = 2;
    pub const BANK_WIDTH_SHIFT: u32 = 6;
    pub const BANK_HEIGHT_SHIFT: u32 = 11;
    pub const TILE_SPLIT_SHIFT: u32 = 13;
    pub const MACRO_TILE_ASPECT_SHIFT: u32 = 18;
    pub const PIPE_CONFIG_SHIFT: u32 = 24;
    pub const DEPTH_8BPP: u32 = 0;
    pub const DEPTH_16BPP: u32 = 1;
    pub const DEPTH_32BPP: u32 = 2;
    /// 8 bpp.
    pub const FORMAT_INDEXED: u32 = 0;
    /// 16 bpp.
    pub const FORMAT_ARGB1555: u32 = 0;
    pub const FORMAT_ARGB565: u32 = 1;
    pub const FORMAT_ARGB4444: u32 = 2;
    pub const FORMAT_BGRA5551: u32 = 5;
    /// 32 bpp.
    pub const FORMAT_ARGB8888: u32 = 0;
    pub const FORMAT_ARGB2101010: u32 = 1;
    pub const FORMAT_BGRA1010102: u32 = 4;
    pub const ARRAY_LINEAR_GENERAL: u32 = 0;
    pub const ARRAY_1D_TILED_THIN1: u32 = 2;
    pub const ARRAY_2D_TILED_THIN1: u32 = 4;
    /// GRPH_SWAP_CNTL crossbars.
    pub const RED_CROSSBAR_SHIFT: u32 = 4;
    pub const BLUE_CROSSBAR_SHIFT: u32 = 8;
    pub const RED_SEL_B: u32 = 2;
    pub const BLUE_SEL_R: u32 = 2;
    pub const LUT_10BIT_BYPASS_EN: u32 = 0x100;
    /// GRPH_PRIMARY_SURFACE_ADDRESS keeps bits 31:8.
    pub const SURFACE_ADDRESS_MASK: u32 = 0xFFFF_FF00;
    pub const SURFACE_UPDATE_H_RETRACE_EN: u32 = 0x1;
    pub const PFLIP_INT_MASK: u32 = 0x1;
    pub const PFLIP_INT_OCCURRED: u32 = 0x1;
    pub const PFLIP_INT_CLEAR: u32 = 0x100;
}

/// CRTC control, interrupt and status fields.
pub mod crtc {
    pub const MASTER_EN: u32 = 0x1;
    pub const BLANK_DATA_EN: u32 = 0x100;
    pub const UPDATE_LOCK: u32 = 0x1;
    pub const VBLANK_INT_MASK: u32 = 0x1;
    pub const VLINE_INT_MASK: u32 = 0x10;
    pub const VBLANK_ACK: u32 = 0x10;
    pub const VLINE_ACK: u32 = 0x10;
    pub const LB_MEMORY_CONFIG_SHIFT: u32 = 20;
    pub const URGENCY_WATERMARK_MASK_SHIFT: u32 = 16;
    pub const URGENCY_HIGH_WATERMARK_SHIFT: u32 = 16;
    pub const PRIORITY_MARK_MASK: u32 = 0x7FFF;
    pub const PRIORITY_OFF: u32 = 1 << 16;
    pub const PRIORITY_ALWAYS_ON: u32 = 1 << 20;
    /// DISP_INTERRUPT_STATUS*: LB_Dn_VBLANK / LB_Dn_VLINE / DC_HPDn.
    pub const DISP_VBLANK: u32 = 0x8;
    pub const DISP_VLINE: u32 = 0x4;
    pub const DISP_HPD: u32 = 0x2_0000;
}

/// DC_HPDn_* fields.
pub mod hpd {
    pub const INT_STATUS_SENSE: u32 = 0x2;
    pub const INT_ACK: u32 = 0x1;
    pub const INT_POLARITY: u32 = 0x100;
    pub const INT_EN: u32 = 0x1_0000;
    pub const EN: u32 = 0x1000_0000;
}
