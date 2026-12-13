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
//! GB_TILE_MODE0..31: the surface tiling modes the GFX block, the DMA
//! engines and userspace agree on.
//!
//! Ported from Linux amdgpu (MIT, notice above): gfx_v6_0.c
//! `gfx_v6_0_tiling_mode_table_init`, the Tahiti/Pitcairn branch (the
//! two chips share it), with the field macros at the top of gfx_v6_0.c
//! (`MICRO_TILE_MODE`, `ARRAY_MODE`, ...; shifts from gfx_6_0_sh_mask.h
//! GB_TILE_MODE0__*) and the enum values of gca/gfx_7_2_enum.h, which
//! gfx_v6_0.c includes. Mode 31 is not set and stays 0 (Linux memsets
//! the array). Modes 3, 17, 19 and 20 use a tile split equal to the DRAM
//! row size (`mem_row_size_in_kb`, see `config::mem_row_size_kb`).
use alloc::vec::Vec;

use super::config::UnsupportedChip;
use super::regs::GB_TILE_MODE0;
use crate::pci_ids::Chip;
use crate::RegWrite;

/// Number of GB_TILE_MODE registers (`ARRAY_SIZE(tile_mode_array)`).
pub const NUM_TILE_MODE_STATES: usize = 32;

/// ADDR_SURF_DISPLAY_MICRO_TILING.
pub const ADDR_SURF_DISPLAY_MICRO_TILING: u32 = 0;
/// ADDR_SURF_THIN_MICRO_TILING.
pub const ADDR_SURF_THIN_MICRO_TILING: u32 = 1;
/// ADDR_SURF_DEPTH_MICRO_TILING.
pub const ADDR_SURF_DEPTH_MICRO_TILING: u32 = 2;
/// ARRAY_LINEAR_ALIGNED.
pub const ARRAY_LINEAR_ALIGNED: u32 = 1;
/// ARRAY_1D_TILED_THIN1.
pub const ARRAY_1D_TILED_THIN1: u32 = 2;
/// ARRAY_1D_TILED_THICK.
pub const ARRAY_1D_TILED_THICK: u32 = 3;
/// ARRAY_2D_TILED_THIN1.
pub const ARRAY_2D_TILED_THIN1: u32 = 4;
/// ARRAY_2D_TILED_THICK.
pub const ARRAY_2D_TILED_THICK: u32 = 7;
/// ARRAY_2D_TILED_XTHICK.
pub const ARRAY_2D_TILED_XTHICK: u32 = 8;
/// ADDR_SURF_P4_8x16.
#[allow(non_upper_case_globals)]
pub const ADDR_SURF_P4_8x16: u32 = 4;
/// ADDR_SURF_P8_32x32_8x16.
#[allow(non_upper_case_globals)]
pub const ADDR_SURF_P8_32x32_8x16: u32 = 10;
/// ADDR_SURF_TILE_SPLIT_64B.
pub const ADDR_SURF_TILE_SPLIT_64B: u32 = 0;
/// ADDR_SURF_TILE_SPLIT_128B.
pub const ADDR_SURF_TILE_SPLIT_128B: u32 = 1;
/// ADDR_SURF_TILE_SPLIT_256B.
pub const ADDR_SURF_TILE_SPLIT_256B: u32 = 2;
/// ADDR_SURF_TILE_SPLIT_512B.
pub const ADDR_SURF_TILE_SPLIT_512B: u32 = 3;
/// ADDR_SURF_TILE_SPLIT_1KB.
pub const ADDR_SURF_TILE_SPLIT_1KB: u32 = 4;
/// ADDR_SURF_TILE_SPLIT_2KB.
pub const ADDR_SURF_TILE_SPLIT_2KB: u32 = 5;
/// ADDR_SURF_TILE_SPLIT_4KB.
pub const ADDR_SURF_TILE_SPLIT_4KB: u32 = 6;
/// ADDR_SURF_BANK_WIDTH_1.
pub const ADDR_SURF_BANK_WIDTH_1: u32 = 0;
/// ADDR_SURF_BANK_HEIGHT_1.
pub const ADDR_SURF_BANK_HEIGHT_1: u32 = 0;
/// ADDR_SURF_BANK_HEIGHT_2.
pub const ADDR_SURF_BANK_HEIGHT_2: u32 = 1;
/// ADDR_SURF_BANK_HEIGHT_4.
pub const ADDR_SURF_BANK_HEIGHT_4: u32 = 2;
/// ADDR_SURF_BANK_HEIGHT_8.
pub const ADDR_SURF_BANK_HEIGHT_8: u32 = 3;
/// ADDR_SURF_MACRO_ASPECT_1.
pub const ADDR_SURF_MACRO_ASPECT_1: u32 = 0;
/// ADDR_SURF_MACRO_ASPECT_2.
pub const ADDR_SURF_MACRO_ASPECT_2: u32 = 1;
/// ADDR_SURF_2_BANK.
pub const ADDR_SURF_2_BANK: u32 = 0;
/// ADDR_SURF_4_BANK.
pub const ADDR_SURF_4_BANK: u32 = 1;
/// ADDR_SURF_16_BANK.
pub const ADDR_SURF_16_BANK: u32 = 3;

/// `MICRO_TILE_MODE(x)`: `x << 0`.
pub const fn micro_tile_mode(x: u32) -> u32 {
    x
}
/// `ARRAY_MODE(x)`: `x << GB_TILE_MODE0__ARRAY_MODE__SHIFT` (2).
pub const fn array_mode(x: u32) -> u32 {
    x << 2
}
/// `PIPE_CONFIG(x)`: `x << GB_TILE_MODE0__PIPE_CONFIG__SHIFT` (6).
pub const fn pipe_config(x: u32) -> u32 {
    x << 6
}
/// `TILE_SPLIT(x)`: `x << GB_TILE_MODE0__TILE_SPLIT__SHIFT` (11).
pub const fn tile_split(x: u32) -> u32 {
    x << 11
}
/// `BANK_WIDTH(x)`: `x << 14`.
pub const fn bank_width(x: u32) -> u32 {
    x << 14
}
/// `BANK_HEIGHT(x)`: `x << 16`.
pub const fn bank_height(x: u32) -> u32 {
    x << 16
}
/// `MACRO_TILE_ASPECT(x)`: `x << 18`.
pub const fn macro_tile_aspect(x: u32) -> u32 {
    x << 18
}
/// `NUM_BANKS(x)`: `x << 20`.
pub const fn num_banks(x: u32) -> u32 {
    x << 20
}

/// `split_equal_to_row_size`: 1 KiB rows -> 1KB, 4 KiB -> 4KB, anything
/// else (2 KiB and Linux's `default`) -> 2KB.
pub const fn tile_split_for_row_size(mem_row_size_kb: u32) -> u32 {
    match mem_row_size_kb {
        1 => ADDR_SURF_TILE_SPLIT_1KB,
        4 => ADDR_SURF_TILE_SPLIT_4KB,
        _ => ADDR_SURF_TILE_SPLIT_2KB,
    }
}

/// A 2D tiled mode: micro mode, array mode, pipe config, tile split, bank
/// height, macro aspect and bank count (bank width is always 1 here).
const fn tiled(
    micro: u32,
    array: u32,
    pipe: u32,
    split: u32,
    height: u32,
    aspect: u32,
    banks: u32,
) -> u32 {
    micro_tile_mode(micro)
        | array_mode(array)
        | pipe_config(pipe)
        | tile_split(split)
        | bank_width(ADDR_SURF_BANK_WIDTH_1)
        | bank_height(height)
        | macro_tile_aspect(aspect)
        | num_banks(banks)
}

/// A 1D or linear mode: micro mode, array mode and pipe config only.
const fn simple(micro: u32, array: u32, pipe: u32) -> u32 {
    micro_tile_mode(micro) | array_mode(array) | pipe_config(pipe)
}

/// The Tahiti/Pitcairn table for a row size of `row` (a TILE_SPLIT value).
fn tahiti_pitcairn(row: u32) -> [u32; NUM_TILE_MODE_STATES] {
    const DEPTH: u32 = ADDR_SURF_DEPTH_MICRO_TILING;
    const DISP: u32 = ADDR_SURF_DISPLAY_MICRO_TILING;
    const THIN: u32 = ADDR_SURF_THIN_MICRO_TILING;
    const T2D: u32 = ARRAY_2D_TILED_THIN1;
    const P8: u32 = ADDR_SURF_P8_32x32_8x16;
    const P4: u32 = ADDR_SURF_P4_8x16;
    const S64: u32 = ADDR_SURF_TILE_SPLIT_64B;
    const S128: u32 = ADDR_SURF_TILE_SPLIT_128B;
    const S256: u32 = ADDR_SURF_TILE_SPLIT_256B;
    const S512: u32 = ADDR_SURF_TILE_SPLIT_512B;
    const S1K: u32 = ADDR_SURF_TILE_SPLIT_1KB;
    const S2K: u32 = ADDR_SURF_TILE_SPLIT_2KB;
    const H1: u32 = ADDR_SURF_BANK_HEIGHT_1;
    const H2: u32 = ADDR_SURF_BANK_HEIGHT_2;
    const H4: u32 = ADDR_SURF_BANK_HEIGHT_4;
    const H8: u32 = ADDR_SURF_BANK_HEIGHT_8;
    const A1: u32 = ADDR_SURF_MACRO_ASPECT_1;
    const A2: u32 = ADDR_SURF_MACRO_ASPECT_2;
    const B2: u32 = ADDR_SURF_2_BANK;
    const B4: u32 = ADDR_SURF_4_BANK;
    const B16: u32 = ADDR_SURF_16_BANK;
    // Modes 25..29 are identical in Linux.
    let p4_1k = tiled(THIN, T2D, P4, S1K, H4, A1, B2);
    [
        tiled(DEPTH, T2D, P8, S64, H4, A2, B16),
        tiled(DEPTH, T2D, P8, S128, H4, A2, B16),
        tiled(DEPTH, T2D, P8, S256, H4, A2, B16),
        tiled(DEPTH, T2D, P8, row, H4, A1, B4),
        simple(DEPTH, ARRAY_1D_TILED_THIN1, P8),
        tiled(DEPTH, T2D, P8, S512, H4, A1, B2),
        tiled(DEPTH, T2D, P8, S256, H8, A1, B2),
        tiled(DEPTH, T2D, P4, S1K, H4, A1, B2),
        array_mode(ARRAY_LINEAR_ALIGNED),
        simple(DISP, ARRAY_1D_TILED_THIN1, P8),
        tiled(DISP, T2D, P8, S256, H4, A2, B16),
        tiled(DISP, T2D, P8, S256, H2, A2, B16),
        tiled(DISP, T2D, P8, S512, H1, A1, B16),
        simple(THIN, ARRAY_1D_TILED_THIN1, P8),
        tiled(THIN, T2D, P8, S256, H4, A1, B16),
        tiled(THIN, T2D, P8, S256, H2, A1, B16),
        tiled(THIN, T2D, P8, S512, H1, A1, B16),
        tiled(THIN, T2D, P8, row, H1, A1, B16),
        simple(THIN, ARRAY_1D_TILED_THICK, P8),
        tiled(THIN, ARRAY_2D_TILED_XTHICK, P8, row, H1, A1, B16),
        tiled(THIN, ARRAY_2D_TILED_THICK, P8, row, H1, A1, B16),
        tiled(THIN, T2D, P8, S256, H8, A1, B4),
        tiled(THIN, T2D, P8, S256, H4, A1, B4),
        tiled(THIN, T2D, P8, S256, H8, A1, B2),
        tiled(THIN, T2D, P8, S512, H4, A1, B2),
        p4_1k,
        p4_1k,
        p4_1k,
        p4_1k,
        p4_1k,
        tiled(THIN, T2D, P4, S2K, H2, A1, B2),
        0,
    ]
}

/// The 32 GB_TILE_MODE values for `chip` with DRAM rows of
/// `mem_row_size_kb` KiB. Tahiti and Pitcairn only.
pub fn tile_mode_table(
    chip: Chip,
    mem_row_size_kb: u32,
) -> Result<[u32; NUM_TILE_MODE_STATES], UnsupportedChip> {
    match chip {
        Chip::Tahiti | Chip::Pitcairn => {
            Ok(tahiti_pitcairn(tile_split_for_row_size(mem_row_size_kb)))
        }
        other => Err(UnsupportedChip(other)),
    }
}

/// `WREG32(mmGB_TILE_MODE0 + i, tilemode[i])` for i in 0..32.
pub fn tile_mode_writes(
    chip: Chip,
    mem_row_size_kb: u32,
) -> Result<Vec<RegWrite>, UnsupportedChip> {
    let table = tile_mode_table(chip, mem_row_size_kb)?;
    Ok((GB_TILE_MODE0..)
        .zip(table)
        .map(|(reg, value)| RegWrite::new(reg, value))
        .collect())
}
