//! si.c `si_init_golden_registers` for Pitcairn: the three tables and how
//! amdgpu_device.c `amdgpu_device_program_register_sequence` applies them.
//! Register numbers checked against gfx_6_0_d.h, gmc_6_0_d.h, dce_6_0_d.h,
//! oss_1_0_d.h and bif_3_0_d.h (all dword indices).
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gfx::golden::{
    apply, golden_steps, golden_tables, GoldenReg, PITCAIRN_GOLDEN_REGISTERS,
    PITCAIRN_GOLDEN_RLC_REGISTERS, PITCAIRN_MGCG_CGCG_INIT,
};
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::step::{run_steps, RegIo, RegStep};
use amdgpu_logic::RegWrite;

#[test]
fn table_lengths_match_linux() {
    // Rows in si.c v6.12: pitcairn_golden_registers 32,
    // pitcairn_golden_rlc_registers 6, pitcairn_mgcg_cgcg_init 94.
    assert_eq!(PITCAIRN_GOLDEN_REGISTERS.len(), 32);
    assert_eq!(PITCAIRN_GOLDEN_RLC_REGISTERS.len(), 6);
    assert_eq!(PITCAIRN_MGCG_CGCG_INIT.len(), 94);
}

#[test]
fn spot_check_entries() {
    let g = PITCAIRN_GOLDEN_REGISTERS;
    // mmAZALIA_SCLK_CONTROL (dce_6_0_d.h 0x17BC), first row.
    assert_eq!(g[0], GoldenReg::new(0x17BC, 0x0000_0030, 0x0000_0011));
    // mmPA_SC_RASTER_CONFIG (gfx_6_0_d.h 0xA0D4).
    assert_eq!(g[17], GoldenReg::new(0xA0D4, 0x3f3f_3fff, 0x2a00_126a));
    // Raw 0x000c / 0x000d rows stay as Linux has them.
    assert_eq!(g[18], GoldenReg::new(0x000c, 0xffff_ffff, 0x0040));
    // mmVM_PRT_APERTURE3_LOW_ADDR (gmc_6_0_d.h 0x052F), last row.
    assert_eq!(g[31], GoldenReg::new(0x052F, 0x0fff_ffff, 0x0fff_ffff));

    let r = PITCAIRN_GOLDEN_RLC_REGISTERS;
    // mmGB_ADDR_CONFIG = TAHITI_GB_ADDR_CONFIG_GOLDEN.
    assert_eq!(r[0], GoldenReg::new(0x263E, 0xffff_ffff, 0x1201_1003));
    // mmRLC_LB_CNTL (gfx_6_0_d.h 0x30C3).
    assert_eq!(r[5], GoldenReg::new(0x30C3, 0xffff_ffff, 0x8000_00a4));

    let m = PITCAIRN_MGCG_CGCG_INIT;
    // mmRLC_CGTT_MGCG_OVERRIDE 0x3100, then GRBM_GFX_INDEX broadcast.
    assert_eq!(m[0], GoldenReg::new(0x3100, 0xffff_ffff, 0xffff_fffc));
    assert_eq!(m[1], GoldenReg::new(0x200B, 0xffff_ffff, 0xe000_0000));
    assert_eq!(m[26], GoldenReg::new(0x200B, 0xffff_ffff, 0xe000_0000));
    // 0x2458..0x2470 (25 rows) and 0x2480..0x2498 (25 rows).
    assert_eq!(m[27], GoldenReg::new(0x2458, 0xffff_ffff, 0x0001_0000));
    assert_eq!(m[51], GoldenReg::new(0x2470, 0xffff_ffff, 0x000d_000c));
    assert_eq!(m[52], GoldenReg::new(0x2480, 0xffff_ffff, 0x0009_0008));
    assert_eq!(m[76], GoldenReg::new(0x2498, 0xffff_ffff, 0x0015_0014));
    // mmCGTS_SM_CTRL_REG 0x2454.
    assert_eq!(m[77], GoldenReg::new(0x2454, 0xffff_ffff, 0x9694_0200));
    // Last row: 0x3630 (DMA1 copy of 0x3430).
    assert_eq!(m[93], GoldenReg::new(0x3630, 0xffff_fff0, 0x0000_0100));
}

#[test]
fn full_and_mask_writes_or_mask_without_reading() {
    let e = GoldenReg::new(0x260C, 0xffff_ffff, 0x1234_5678);
    assert_eq!(apply(&e, 0xdead_beef), 0x1234_5678);
    assert_eq!(e.step(), RegStep::Write(RegWrite::new(0x260C, 0x1234_5678)));
}

#[test]
fn partial_mask_is_read_modify_write_with_unmasked_or() {
    // SI (family < AMDGPU_FAMILY_AI): tmp = (old & ~and) | or, the or_mask
    // is NOT masked by and_mask. mmCB_HW_CONTROL: and 0x10000, or 0x18208.
    let e = PITCAIRN_GOLDEN_REGISTERS[1];
    assert_eq!(e, GoldenReg::new(0x2684, 0x0001_0000, 0x0001_8208));
    // old 0xffff_ffff: (0xffff_ffff & ~0x10000) | 0x18208 = 0xffff_ffff.
    assert_eq!(apply(&e, 0xffff_ffff), 0xffff_ffff);
    // old 0: 0 | 0x18208 (bits 0x8208 outside and_mask still set).
    assert_eq!(apply(&e, 0), 0x0001_8208);
    // old 0x0001_0001: bit 16 cleared then set again -> 0x18209.
    assert_eq!(apply(&e, 0x0001_0001), 0x0001_8209);
    assert_eq!(
        e.step(),
        RegStep::Modify {
            reg: 0x2684,
            keep: !0x0001_0000,
            set: 0x0001_8208
        }
    );
}

#[test]
fn pa_sc_mode_cntl_1_sets_bits_outside_and_mask() {
    // mmPA_SC_MODE_CNTL_1 0xA293: and 0x07ffffff, or 0x4e000000.
    // (0xffff_ffff & ~0x07ff_ffff) | 0x4e00_0000 = 0xf800_0000 | 0x4e00_0000.
    let e = PITCAIRN_GOLDEN_REGISTERS[16];
    assert_eq!(e.reg, 0xA293);
    assert_eq!(apply(&e, 0xffff_ffff), 0xfe00_0000);
    assert_eq!(apply(&e, 0), 0x4e00_0000);
}

#[test]
fn golden_tables_order_and_chip() {
    let t = golden_tables(Chip::Pitcairn).unwrap();
    assert_eq!(t.len(), 3);
    assert_eq!(t[0].len(), 32);
    assert_eq!(t[1].len(), 6);
    assert_eq!(t[2].len(), 94);
    assert!(golden_tables(Chip::Tahiti).is_err());
    assert!(golden_tables(Chip::Verde).is_err());
    assert!(golden_steps(Chip::Hainan).is_err());
}

#[test]
fn golden_steps_mix_writes_and_modifies() {
    let steps = golden_steps(Chip::Pitcairn).unwrap();
    assert_eq!(steps.len(), 32 + 6 + 94);
    let modifies = steps
        .iter()
        .filter(|s| matches!(s, RegStep::Modify { .. }))
        .count();
    // Rows with and_mask != 0xffffffff: 27 in pitcairn_golden_registers,
    // 0 in the RLC table, 9 in pitcairn_mgcg_cgcg_init.
    assert_eq!(modifies, 27 + 9);
    assert_eq!(
        steps[32],
        RegStep::Write(RegWrite::new(0x263E, 0x1201_1003))
    );
}

/// A register file that records writes.
struct Fake {
    regs: [u32; 0x10000],
    writes: Vec<(u32, u32)>,
}

impl RegIo for Fake {
    fn rreg(&mut self, reg: u32) -> u32 {
        self.regs[reg as usize]
    }
    fn wreg(&mut self, reg: u32, value: u32) {
        self.regs[reg as usize] = value;
        self.writes.push((reg, value));
    }
    fn udelay(&mut self, _us: u32) {}
}

#[test]
fn steps_through_executor_match_apply() {
    let mut io = Fake {
        regs: [0x5a5a_5a5a; 0x10000],
        writes: Vec::new(),
    };
    let steps = golden_steps(Chip::Pitcairn).unwrap();
    run_steps(&mut io, &steps).unwrap();
    let rows: Vec<GoldenReg> = golden_tables(Chip::Pitcairn)
        .unwrap()
        .iter()
        .flat_map(|t| t.iter().copied())
        .collect();
    assert_eq!(io.writes.len(), rows.len());
    // Some registers are written more than once (GRBM_GFX_INDEX, 0x000c,
    // 0x000d), so replay `apply` in order on a shadow register file.
    let mut shadow = [0x5a5a_5a5a_u32; 0x10000];
    for (row, &(reg, value)) in rows.iter().zip(&io.writes) {
        assert_eq!(reg, row.reg);
        let expect = apply(row, shadow[reg as usize]);
        shadow[reg as usize] = expect;
        assert_eq!(value, expect);
    }
}
