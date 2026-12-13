//! gfx_v6_0.c `gfx_v6_0_tiling_mode_table_init`, Tahiti/Pitcairn branch.
//! Expected words computed from the field macros at the top of gfx_v6_0.c
//! (MICRO_TILE_MODE << 0, ARRAY_MODE << 2, PIPE_CONFIG << 6,
//! TILE_SPLIT << 11, BANK_WIDTH << 14, BANK_HEIGHT << 16,
//! MACRO_TILE_ASPECT << 18, NUM_BANKS << 20) and gfx_7_2_enum.h values.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gfx::config::UnsupportedChip;
use amdgpu_logic::gfx::regs::GB_TILE_MODE0;
use amdgpu_logic::gfx::tiling::{
    array_mode, bank_height, bank_width, macro_tile_aspect, micro_tile_mode, num_banks,
    pipe_config, tile_mode_table, tile_mode_writes, tile_split, tile_split_for_row_size,
    ADDR_SURF_P4_8x16, ADDR_SURF_P8_32x32_8x16, ADDR_SURF_16_BANK, ADDR_SURF_2_BANK,
    ADDR_SURF_BANK_HEIGHT_1, ADDR_SURF_BANK_HEIGHT_4, ADDR_SURF_BANK_WIDTH_1,
    ADDR_SURF_DEPTH_MICRO_TILING, ADDR_SURF_MACRO_ASPECT_1, ADDR_SURF_MACRO_ASPECT_2,
    ADDR_SURF_THIN_MICRO_TILING, ADDR_SURF_TILE_SPLIT_1KB, ADDR_SURF_TILE_SPLIT_2KB,
    ADDR_SURF_TILE_SPLIT_4KB, ADDR_SURF_TILE_SPLIT_64B, ARRAY_2D_TILED_THIN1,
    ARRAY_2D_TILED_XTHICK, ARRAY_LINEAR_ALIGNED, NUM_TILE_MODE_STATES,
};
use amdgpu_logic::pci_ids::Chip;

/// The whole table with a 2 KiB row (split_equal_to_row_size = 5),
/// computed from the macros by hand/script from the Linux source.
const PITCAIRN_2KB: [u32; 32] = [
    0x0036_0292,
    0x0036_0a92,
    0x0036_1292,
    0x0012_2a92,
    0x0000_028a,
    0x0002_1a92,
    0x0003_1292,
    0x0002_2112,
    0x0000_0004,
    0x0000_0288,
    0x0036_1290,
    0x0035_1290,
    0x0030_1a90,
    0x0000_0289,
    0x0032_1291,
    0x0031_1291,
    0x0030_1a91,
    0x0030_2a91,
    0x0000_028d,
    0x0030_2aa1,
    0x0030_2a9d,
    0x0013_1291,
    0x0012_1291,
    0x0003_1291,
    0x0002_1a91,
    0x0002_2111,
    0x0002_2111,
    0x0002_2111,
    0x0002_2111,
    0x0002_2111,
    0x0001_2911,
    0x0000_0000,
];

#[test]
fn count_is_32() {
    assert_eq!(NUM_TILE_MODE_STATES, 32);
    let w = tile_mode_writes(Chip::Pitcairn, 2).unwrap();
    assert_eq!(w.len(), 32);
    // mmGB_TILE_MODE0 = 0x2644 (gfx_6_0_d.h); mmGB_TILE_MODE31 = 0x2663.
    assert_eq!(GB_TILE_MODE0, 0x2644);
    assert_eq!(w[0].reg, 0x2644);
    assert_eq!(w[31].reg, 0x2663);
    assert_eq!(w[31].value, 0, "mode 31 is left zero by the memset");
}

#[test]
fn pitcairn_table_2kb_rows() {
    assert_eq!(tile_mode_table(Chip::Pitcairn, 2).unwrap(), PITCAIRN_2KB);
    let w = tile_mode_writes(Chip::Pitcairn, 2).unwrap();
    for (i, wr) in w.iter().enumerate() {
        assert_eq!(wr.reg, 0x2644 + i as u32);
        assert_eq!(wr.value, PITCAIRN_2KB[i]);
    }
}

#[test]
fn tahiti_shares_the_table() {
    assert_eq!(
        tile_mode_table(Chip::Tahiti, 2).unwrap(),
        tile_mode_table(Chip::Pitcairn, 2).unwrap()
    );
}

#[test]
fn other_chips_not_ported() {
    for chip in [Chip::Verde, Chip::Oland, Chip::Hainan] {
        assert_eq!(tile_mode_table(chip, 2), Err(UnsupportedChip(chip)));
        assert!(tile_mode_writes(chip, 2).is_err());
    }
}

#[test]
fn split_follows_mem_row_size() {
    // switch (mem_row_size_in_kb): 1 -> 1KB (4), 4 -> 4KB (6), 2 and
    // anything else -> 2KB (5).
    assert_eq!(tile_split_for_row_size(1), ADDR_SURF_TILE_SPLIT_1KB);
    assert_eq!(tile_split_for_row_size(2), ADDR_SURF_TILE_SPLIT_2KB);
    assert_eq!(tile_split_for_row_size(4), ADDR_SURF_TILE_SPLIT_4KB);
    assert_eq!(tile_split_for_row_size(0), ADDR_SURF_TILE_SPLIT_2KB);
    assert_eq!(tile_split_for_row_size(8), ADDR_SURF_TILE_SPLIT_2KB);
    assert_eq!(ADDR_SURF_TILE_SPLIT_1KB, 4);
    assert_eq!(ADDR_SURF_TILE_SPLIT_4KB, 6);
}

#[test]
fn only_row_size_modes_change_with_row_size() {
    // Modes 3, 17, 19, 20 use TILE_SPLIT(split_equal_to_row_size).
    let t1 = tile_mode_table(Chip::Pitcairn, 1).unwrap();
    let t2 = tile_mode_table(Chip::Pitcairn, 2).unwrap();
    let t4 = tile_mode_table(Chip::Pitcairn, 4).unwrap();
    for i in 0..32 {
        let varies = matches!(i, 3 | 17 | 19 | 20);
        assert_eq!(t1[i] != t2[i], varies, "mode {i}");
        assert_eq!(t4[i] != t2[i], varies, "mode {i}");
    }
    // Mode 3 with 1 KiB rows: 0x122a92 with TILE_SPLIT 5 -> 4:
    // 0x122a92 - (5 << 11) + (4 << 11) = 0x122292.
    assert_eq!(t1[3], 0x0012_2292);
    // With 4 KiB rows: TILE_SPLIT 6 -> 0x123292.
    assert_eq!(t4[3], 0x0012_3292);
    assert_eq!(t1[19], 0x0030_22a1);
    assert_eq!(t4[20], 0x0030_329d);
}

#[test]
fn recompute_from_field_macros() {
    // tilemode[0]: DEPTH | 2D_THIN1 | P8_32x32_8x16 | SPLIT_64B | BW_1 |
    // BH_4 | ASPECT_2 | 16_BANK = 2 | 4<<2 | 10<<6 | 0 | 0 | 2<<16 | 1<<18
    // | 3<<20 = 0x2 + 0x10 + 0x280 + 0x20000 + 0x40000 + 0x300000.
    let m0 = micro_tile_mode(ADDR_SURF_DEPTH_MICRO_TILING)
        | array_mode(ARRAY_2D_TILED_THIN1)
        | pipe_config(ADDR_SURF_P8_32x32_8x16)
        | tile_split(ADDR_SURF_TILE_SPLIT_64B)
        | bank_width(ADDR_SURF_BANK_WIDTH_1)
        | bank_height(ADDR_SURF_BANK_HEIGHT_4)
        | macro_tile_aspect(ADDR_SURF_MACRO_ASPECT_2)
        | num_banks(ADDR_SURF_16_BANK);
    assert_eq!(m0, 0x0036_0292);
    assert_eq!(m0, PITCAIRN_2KB[0]);

    // tilemode[8]: ARRAY_MODE(ARRAY_LINEAR_ALIGNED) = 1 << 2.
    assert_eq!(array_mode(ARRAY_LINEAR_ALIGNED), PITCAIRN_2KB[8]);

    // tilemode[19]: THIN | 2D_XTHICK (8) | P8_32x32_8x16 | BW_1 | BH_1 |
    // ASPECT_1 | 16_BANK | split 2KB = 1 + 0x20 + 0x280 + 0x2800 + 0x300000.
    let m19 = micro_tile_mode(ADDR_SURF_THIN_MICRO_TILING)
        | array_mode(ARRAY_2D_TILED_XTHICK)
        | pipe_config(ADDR_SURF_P8_32x32_8x16)
        | bank_width(ADDR_SURF_BANK_WIDTH_1)
        | bank_height(ADDR_SURF_BANK_HEIGHT_1)
        | macro_tile_aspect(ADDR_SURF_MACRO_ASPECT_1)
        | num_banks(ADDR_SURF_16_BANK)
        | tile_split(ADDR_SURF_TILE_SPLIT_2KB);
    assert_eq!(m19, 0x0030_2aa1);
    assert_eq!(m19, PITCAIRN_2KB[19]);

    // tilemode[25]: THIN | 2D_THIN1 | P4_8x16 (4) | SPLIT_1KB | BW_1 |
    // BH_4 | ASPECT_1 | 2_BANK = 1 + 0x10 + 0x100 + 0x2000 + 0x20000.
    let m25 = micro_tile_mode(ADDR_SURF_THIN_MICRO_TILING)
        | array_mode(ARRAY_2D_TILED_THIN1)
        | pipe_config(ADDR_SURF_P4_8x16)
        | tile_split(ADDR_SURF_TILE_SPLIT_1KB)
        | bank_width(ADDR_SURF_BANK_WIDTH_1)
        | bank_height(ADDR_SURF_BANK_HEIGHT_4)
        | macro_tile_aspect(ADDR_SURF_MACRO_ASPECT_1)
        | num_banks(ADDR_SURF_2_BANK);
    assert_eq!(m25, 0x0002_2111);
    assert_eq!(m25, PITCAIRN_2KB[25]);
}
