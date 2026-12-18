//! gfx_v6_0.c `gfx_v6_0_constants_init` and the per-SE/SH helpers it calls
//! (`gfx_v6_0_select_se_sh`, `gfx_v6_0_setup_rb` with
//! `gfx_v6_0_raster_config` and `gfx_v6_0_write_harvested_raster_configs`,
//! `gfx_v6_0_setup_spi`). Register numbers from gfx_6_0_d.h, oss_1_0_d.h,
//! bif_3_0_d.h, dce_6_0_d.h and gmc_6_0_d.h; fields from the _sh_mask.h
//! files; constants from si_enums.h and gfx_7_2_enum.h.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gfx::config::{
    active_rbs, addr_config_writes, constants_head_writes, constants_tail_steps, cu_enabled,
    gb_addr_config, grbm_gfx_index, harvested_raster_configs, mem_row_size_kb, raster_config,
    se_sh_list, setup_rb_writes, setup_spi_writes, spi_cu_mask, GfxConfig, RbRead,
    ReadCountMismatch, SpiRead, UnsupportedChip, GRBM_GFX_INDEX_BROADCAST,
};
use amdgpu_logic::gfx::regs;
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::step::RegStep;
use amdgpu_logic::RegWrite;

fn pitcairn() -> GfxConfig {
    GfxConfig::for_chip(Chip::Pitcairn).unwrap()
}

/// GRBM_GFX_INDEX for (se, sh broadcast, instance broadcast).
fn se_only(se: u32) -> u32 {
    // SH_BROADCAST_WRITES 1 << 29 | INSTANCE_BROADCAST_WRITES 1 << 30.
    0x6000_0000 | se << 16
}

#[test]
fn pitcairn_config() {
    let c = pitcairn();
    assert_eq!(c.max_shader_engines, 2);
    assert_eq!(c.max_tile_pipes, 8);
    assert_eq!(c.max_cu_per_sh, 5);
    assert_eq!(c.max_sh_per_se, 2);
    assert_eq!(c.max_backends_per_se, 4);
    assert_eq!(c.max_texture_channel_caches, 8);
    assert_eq!(c.max_gprs, 256);
    assert_eq!(c.max_gs_threads, 32);
    assert_eq!(c.max_hw_contexts, 8);
    assert_eq!(c.sc_prim_fifo_size_frontend, 0x20);
    assert_eq!(c.sc_prim_fifo_size_backend, 0x100);
    assert_eq!(c.sc_hiz_tile_fifo_size, 0x30);
    assert_eq!(c.sc_earlyz_tile_fifo_size, 0x130);
    // TAHITI_GB_ADDR_CONFIG_GOLDEN (si_enums.h).
    assert_eq!(c.gb_addr_config_golden, 0x1201_1003);
    // gfx_v6_0_raster_config: RB_XSEL2 2 << 4 | RB_XSEL 1 << 6 | PKR_MAP
    // 2 << 8 | PKR_YSEL 1 << 12 | SE_MAP 2 << 24 | SE_XSEL 2 << 26 |
    // SE_YSEL 2 << 28 = 0x20 + 0x40 + 0x200 + 0x1000 + 0x0200_0000 +
    // 0x0800_0000 + 0x2000_0000. Not the golden 0x2a00126a: Linux leaves
    // RB_MAP_PKR0/1 at 0 here and overwrites the golden value.
    assert_eq!(c.raster_config, 0x2a00_1260);
}

#[test]
fn tahiti_config_differs_in_size() {
    let c = GfxConfig::for_chip(Chip::Tahiti).unwrap();
    assert_eq!(c.max_tile_pipes, 12);
    assert_eq!(c.max_cu_per_sh, 8);
    assert_eq!(c.max_texture_channel_caches, 12);
    assert_eq!(c.raster_config, 0x2a00_1260);
}

#[test]
fn unported_chips() {
    for chip in [Chip::Verde, Chip::Oland, Chip::Hainan] {
        assert_eq!(GfxConfig::for_chip(chip), Err(UnsupportedChip(chip)));
        assert_eq!(gb_addr_config(chip, 0), Err(UnsupportedChip(chip)));
        assert_eq!(raster_config(chip), Err(UnsupportedChip(chip)));
    }
}

#[test]
fn row_size_from_noofcols() {
    // NOOFCOLS = MC_ARB_RAMCFG[7:6]; row = 4 * (1 << (8 + n)) / 1024 KiB,
    // clamped to 4: n=0 -> 1, 1 -> 2, 2 -> 4, 3 -> 8 -> 4.
    assert_eq!(mem_row_size_kb(0 << 6), 1);
    assert_eq!(mem_row_size_kb(1 << 6), 2);
    assert_eq!(mem_row_size_kb(2 << 6), 4);
    assert_eq!(mem_row_size_kb(3 << 6), 4);
    // Other bits ignored.
    assert_eq!(mem_row_size_kb(0xffff_ff3f), 1);
}

#[test]
fn gb_addr_config_per_noofcols() {
    // 0x12011003 & ~ROW_SIZE (0x30000000) = 0x02011003; ROW_SIZE (bits
    // 29:28) = 0, 1, 2 for 1, 2, 4 KiB; NUM_SHADER_ENGINES (13:12) cleared
    // then 1 for 2 SEs, which leaves 0x...1003 as it was.
    let p = Chip::Pitcairn;
    assert_eq!(gb_addr_config(p, 0 << 6), Ok(0x0201_1003));
    assert_eq!(gb_addr_config(p, 1 << 6), Ok(0x1201_1003));
    assert_eq!(gb_addr_config(p, 2 << 6), Ok(0x2201_1003));
    assert_eq!(gb_addr_config(p, 3 << 6), Ok(0x2201_1003));
}

#[test]
fn head_writes_in_linux_order() {
    let w = constants_head_writes();
    assert_eq!(
        w,
        [
            // mmGRBM_CNTL 0x2000: READ_TIMEOUT 0xff << 0.
            RegWrite::new(0x2000, 0xff),
            // mmSRBM_INT_CNTL 0x03A8, mmSRBM_INT_ACK 0x03AA (oss_1_0_d.h).
            RegWrite::new(0x03A8, 1),
            RegWrite::new(0x03AA, 1),
            // mmBIF_FB_EN 0x1524: FB_READ_EN | FB_WRITE_EN.
            RegWrite::new(0x1524, 3),
        ]
    );
    // The daemon reads mmMC_ARB_RAMCFG next.
    assert_eq!(regs::MC_ARB_RAMCFG, 0x09D8);
}

#[test]
fn addr_config_fans_out() {
    let v = 0x1201_1003;
    assert_eq!(
        addr_config_writes(v),
        [
            RegWrite::new(0x263E, v), // mmGB_ADDR_CONFIG
            RegWrite::new(0x02F5, v), // mmDMIF_ADDR_CONFIG
            RegWrite::new(0x0300, v), // mmDMIF_ADDR_CALC
            RegWrite::new(0x0BD2, v), // mmHDP_ADDR_CONFIG
            RegWrite::new(0x342E, v), // mmDMA_TILING_CONFIG + DMA0 (0)
            RegWrite::new(0x362E, v), // mmDMA_TILING_CONFIG + DMA1 (0x200)
        ]
    );
}

#[test]
fn tail_steps_in_linux_order() {
    let s = constants_tail_steps(&pitcairn());
    let w = |reg, value| RegStep::Write(RegWrite::new(reg, value));
    let rb = |reg| RegStep::Modify {
        reg,
        keep: u32::MAX,
        set: 0,
    };
    let expect = [
        // ROQ_IB1_START 0x16 << 0 | ROQ_IB2_START 0x2b << 8.
        w(0x21D8, 0x2b16),
        // MEQ1_START 0x30 << 0 | MEQ2_START 0x60 << 8.
        w(0x21D9, 0x6030),
        rb(0x2418),   // SX_DEBUG_1 read, written back
        w(0x244F, 4), // SPI_CONFIG_CNTL_1: VTX_DONE_DELAY 4
        // PA_SC_FIFO_SIZE: 0x20 | 0x100 << 6 | 0x30 << 15 | 0x130 << 23
        // = 0x20 + 0x4000 + 0x18_0000 + 0x9800_0000.
        w(0x22F3, 0x9818_4020),
        w(0x225D, 1), // VGT_NUM_INSTANCES
        w(0x21FF, 0), // CP_PERFMON_CNTL
        w(0x2300, 0), // SQ_CONFIG
        // FORCE_EOV_MAX_CLK_CNT 4095 | FORCE_EOV_MAX_REZ_CNT 255 << 16.
        w(0x22C9, 0x00ff_0fff),
        // CACHE_INVALIDATION VC_AND_TC (2) | AUTO_INVLD_EN ES_AND_GS_AUTO
        // (3) << 6.
        w(0x2231, 0xc2),
        w(0x2235, 16), // VGT_GS_VERTEX_REUSE
        w(0x22C4, 0),  // PA_SC_LINE_STIPPLE_STATE
        w(0x2688, 0),  // CB_PERFCOUNTER0_SELECT0
        w(0x2689, 0),
        w(0x268A, 0),
        w(0x268B, 0),
        w(0x268C, 0),
        w(0x268D, 0),
        w(0x268E, 0),
        w(0x268F, 0), // CB_PERFCOUNTER3_SELECT1
        rb(0x0B00),   // HDP_HOST_PATH_CNTL read, written back
        // CLIP_VTX_REORDER_ENA | NUM_CLIP_SEQ 3 << 1.
        w(0x2285, 7),
    ];
    assert_eq!(s, expect);
}

#[test]
fn grbm_gfx_index_encoding() {
    // All broadcast: SE | SH | INSTANCE broadcast bits 31, 29, 30.
    assert_eq!(grbm_gfx_index(None, None, None), 0xe000_0000);
    assert_eq!(GRBM_GFX_INDEX_BROADCAST, 0xe000_0000);
    // se 1, sh 0, instance broadcast: SE_INDEX << 16, SH_INDEX << 8.
    assert_eq!(grbm_gfx_index(Some(1), Some(0), None), 0x4001_0000);
    assert_eq!(grbm_gfx_index(Some(1), Some(1), None), 0x4001_0100);
    // se only: SH broadcast.
    assert_eq!(grbm_gfx_index(Some(1), None, None), se_only(1));
    // sh only: SE broadcast.
    assert_eq!(grbm_gfx_index(None, Some(1), None), 0xc000_0100);
    // explicit instance: INSTANCE_INDEX in bits 7:0, no broadcast bit.
    assert_eq!(grbm_gfx_index(Some(0), Some(1), Some(3)), 0x0000_0103);
}

#[test]
fn se_sh_order() {
    let l = se_sh_list(&pitcairn());
    let got: Vec<(u8, u8, u32)> = l.iter().map(|s| (s.se, s.sh, s.gfx_index)).collect();
    assert_eq!(
        got,
        [
            (0, 0, 0x4000_0000),
            (0, 1, 0x4000_0100),
            (1, 0, 0x4001_0000),
            (1, 1, 0x4001_0100)
        ]
    );
}

fn rb(disabled: u32) -> RbRead {
    // BACKEND_DISABLE is bits 23:16 of either register.
    RbRead {
        cc_rb_backend_disable: disabled << 16,
        gc_user_rb_backend_disable: 0,
    }
}

#[test]
fn active_rb_bitmap() {
    let c = pitcairn();
    // 2 RBs per SH (4 per SE / 2 SH): masks at bits 0-1, 2-3, 4-5, 6-7.
    assert_eq!(active_rbs(&c, &[rb(0); 4]), Ok(0xff));
    assert_eq!(active_rbs(&c, &[rb(1), rb(0), rb(0), rb(2)]), Ok(0x7e));
    // The user register is OR'ed in; bits above the per-SH mask ignored.
    let r = RbRead {
        cc_rb_backend_disable: 0,
        gc_user_rb_backend_disable: 0x00fd_0000,
    };
    assert_eq!(active_rbs(&c, &[r, rb(0), rb(0), rb(0)]), Ok(0xfe));
    assert_eq!(
        active_rbs(&c, &[rb(0); 3]),
        Err(ReadCountMismatch {
            expected: 4,
            got: 3
        })
    );
}

#[test]
fn setup_rb_all_present_is_one_write() {
    let w = setup_rb_writes(&pitcairn(), &[rb(0); 4]).unwrap();
    assert_eq!(w, [RegWrite::new(0xA0D4, 0x2a00_1260)]);
}

#[test]
fn setup_rb_none_reported_is_one_write() {
    // backend_enable_mask == 0 also takes the single-write path.
    let w = setup_rb_writes(&pitcairn(), &[rb(3); 4]).unwrap();
    assert_eq!(w, [RegWrite::new(0xA0D4, 0x2a00_1260)]);
}

#[test]
fn setup_rb_one_rb_missing() {
    // RB0 off: rb_mask 0xfe. SE0's PKR0 has RB0 missing -> RB_MAP_PKR0 = 3
    // (bits 1:0): 0x2a001260 | 3 = 0x2a001263. SE1 untouched.
    let w = setup_rb_writes(&pitcairn(), &[rb(1), rb(0), rb(0), rb(0)]).unwrap();
    assert_eq!(
        w,
        [
            RegWrite::new(0x200B, se_only(0)),
            RegWrite::new(0xA0D4, 0x2a00_1263),
            RegWrite::new(0x200B, se_only(1)),
            RegWrite::new(0xA0D4, 0x2a00_1260),
            RegWrite::new(0x200B, 0xe000_0000),
        ]
    );
}

#[test]
fn setup_rb_whole_se_missing() {
    // SE1 off: rb_mask 0x0f. se_mask[1] = 0 -> SE_MAP (25:24) = 0 for both
    // SEs: 0x2a001260 & ~0x0300_0000 = 0x28001260. SE1 then has both
    // packers empty -> PKR_MAP (9:8) = 3, and RB_MAP_PKR0/PKR1 = 3:
    // 0x28001260 | 0x300 | 0x3 | 0xc = 0x2800136f.
    let c = pitcairn();
    assert_eq!(
        harvested_raster_configs(&c, c.raster_config, 0x0f, 8),
        [0x2800_1260, 0x2800_136f]
    );
    let w = setup_rb_writes(&c, &[rb(0), rb(0), rb(3), rb(3)]).unwrap();
    assert_eq!(
        w,
        [
            RegWrite::new(0x200B, se_only(0)),
            RegWrite::new(0xA0D4, 0x2800_1260),
            RegWrite::new(0x200B, se_only(1)),
            RegWrite::new(0xA0D4, 0x2800_136f),
            RegWrite::new(0x200B, 0xe000_0000),
        ]
    );
}

#[test]
fn setup_rb_one_packer_missing() {
    // SE0 SH1 off (bits 2-3): rb_mask 0xf3. SE0: pkr1_mask = 0xc & 0xf3 = 0
    // -> PKR_MAP = 0 (pkr0 present): 0x2a001260 & ~0x300 = 0x2a001060;
    // second RB pair (bits 2,3) empty -> RB_MAP_PKR1 = 3 << 2:
    // 0x2a00106c. SE1 unchanged.
    let c = pitcairn();
    assert_eq!(
        harvested_raster_configs(&c, c.raster_config, 0xf3, 8),
        [0x2a00_106c, 0x2a00_1260]
    );
}

fn spi(mgmt3: u32, inactive: u32) -> SpiRead {
    SpiRead {
        spi_static_thread_mgmt_3: mgmt3,
        cc_gc_shader_array_config: inactive << 16,
        gc_user_shader_array_config: 0,
    }
}

#[test]
fn cu_enabled_masks_to_max_cu() {
    let c = pitcairn();
    // 5 CUs per SH: mask 0x1f.
    assert_eq!(cu_enabled(&c, &spi(0, 0)), 0x1f);
    assert_eq!(cu_enabled(&c, &spi(0, 0b00011)), 0x1c);
    let r = SpiRead {
        spi_static_thread_mgmt_3: 0,
        cc_gc_shader_array_config: 0x0001_0000,
        gc_user_shader_array_config: 0x0010_0000,
    };
    assert_eq!(cu_enabled(&c, &r), 0x0e);
}

#[test]
fn spi_mask_choice_follows_linux_loop() {
    // `mask = 1; for k in 0..16 { mask <<= k; ... }` tests bits 0, 1, 3, 6,
    // 10, 15, 21, 28 (then 0): the first of those that is an active CU.
    assert_eq!(spi_cu_mask(0x1f), Some(1));
    assert_eq!(spi_cu_mask(0x1e), Some(2));
    assert_eq!(spi_cu_mask(0x1c), Some(8)); // bit 2 is never tested
    assert_eq!(spi_cu_mask(0x04), None);
    assert_eq!(spi_cu_mask(0x14), None);
    assert_eq!(spi_cu_mask(1 << 6), Some(1 << 6));
    assert_eq!(spi_cu_mask(1 << 28), Some(1 << 28));
    assert_eq!(spi_cu_mask(0), None);
}

#[test]
fn setup_spi_writes_per_sh() {
    let c = pitcairn();
    let reads = [
        spi(0xffff_ffff, 0),       // CU0 active -> clear bit 0
        spi(0x0000_00ff, 0b00011), // CU3 first tested -> clear bit 3
        spi(0x1234_5678, 0b01011), // only CU2, CU4 -> no write
        spi(0x0000_0002, 0b00001), // CU1 -> clear bit 1
    ];
    let w = setup_spi_writes(&c, &reads).unwrap();
    // mmSPI_STATIC_THREAD_MGMT_3 = 0x243A.
    assert_eq!(
        w,
        [
            RegWrite::new(0x200B, 0x4000_0000),
            RegWrite::new(0x243A, 0xffff_fffe),
            RegWrite::new(0x200B, 0x4000_0100),
            RegWrite::new(0x243A, 0x0000_00f7),
            RegWrite::new(0x200B, 0x4001_0000),
            RegWrite::new(0x200B, 0x4001_0100),
            RegWrite::new(0x243A, 0x0000_0000),
            RegWrite::new(0x200B, 0xe000_0000),
        ]
    );
    assert!(setup_spi_writes(&c, &reads[..2]).is_err());
}
