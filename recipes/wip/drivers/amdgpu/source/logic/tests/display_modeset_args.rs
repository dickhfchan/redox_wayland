//! M1b building blocks: the output-path ATOM arguments, the colour pipe
//! register lists, and `AtomDisplayHw` over the interpreter.
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::display::atom_args::{
    adjust_pll, adjust_pll_result, dig_encoder_asic_id, disp_eng_pll, encoder_mode, overscan_off,
    scaler_off, select_crtc_source, AdjustPll, AdjustedPll, ArgsError,
};
use amdgpu_logic::display::modeset::atom_hw::AtomDisplayHw;
use amdgpu_logic::display::modeset::DisplayHw;
use amdgpu_logic::display::pipe::{
    fmt_write, hide_cursor_write, identity_lut_entry, interleave_write, load_lut_writes, reg,
};
use amdgpu_logic::RegWrite;
use common::asm::{op, Align, Asm, Image, Opd};
use common::host::FakeHost;

fn adj(mode: u8) -> AdjustPll {
    AdjustPll {
        clock_khz: 148_500,
        dp_clock_khz: 270_000,
        encoder_id: 0x20,
        encoder_mode: mode,
        dfp: true,
        coherent: true,
        dual_link: true,
    }
}

#[test]
fn adjust_pll_inputs() {
    assert_eq!(
        adjust_pll(1, &adj(encoder_mode::DP)).unwrap(),
        [0x02, 0x3A, 0x20, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        adjust_pll(3, &adj(encoder_mode::DP)).unwrap()[..5],
        [0x78, 0x69, 0x20, 0, 0x20]
    );
    // TMDS: mode clock, coherent + dual link
    assert_eq!(
        adjust_pll(3, &adj(encoder_mode::DVI)).unwrap()[..5],
        [0x02, 0x3A, 0x20, 2, 0x60]
    );
    let mut a = adj(encoder_mode::HDMI);
    a.dfp = false;
    assert_eq!(adjust_pll(3, &a).unwrap()[4], 0);
    assert_eq!(adjust_pll(4, &a), Err(ArgsError::UnsupportedRevision(4)));
    a.clock_khz = 1_000_000;
    assert_eq!(adjust_pll(1, &a), Err(ArgsError::OutOfRange));
}

#[test]
fn adjust_pll_outputs() {
    assert_eq!(
        adjust_pll_result(2, &[0x02, 0x3A]).unwrap(),
        AdjustedPll {
            clock_khz: 148_500,
            ref_div: None,
            post_div: None
        }
    );
    let r = adjust_pll_result(3, &[0x78, 0x69, 0, 0, 3, 0]).unwrap();
    assert_eq!(
        (r.clock_khz, r.ref_div, r.post_div),
        (270_000, Some(3), None)
    );
    assert_eq!(adjust_pll_result(3, &[0; 4]), Err(ArgsError::OutOfRange));
    assert_eq!(
        adjust_pll_result(3, &[0xFF, 0xFF, 0xFF, 0xFF, 0, 0]),
        Err(ArgsError::OutOfRange)
    );
    assert_eq!(
        adjust_pll_result(7, &[0; 8]),
        Err(ArgsError::UnsupportedRevision(7))
    );
}

#[test]
fn crtc_source_scaler_overscan_dispclk() {
    assert_eq!(dig_encoder_asic_id(0), Some(3));
    assert_eq!(dig_encoder_asic_id(1), Some(9));
    assert_eq!(dig_encoder_asic_id(2), Some(0x0A));
    assert_eq!(dig_encoder_asic_id(6), Some(0x0E));
    assert_eq!(dig_encoder_asic_id(7), None);
    assert_eq!(select_crtc_source(2, 1, 4, 0, 2), Ok([1, 0x0C, 0, 0]));
    assert_eq!(select_crtc_source(3, 1, 4, 0, 2), Ok([1, 0x0C, 0, 2]));
    assert_eq!(
        select_crtc_source(1, 1, 4, 0, 2),
        Err(ArgsError::UnsupportedRevision(1))
    );
    assert_eq!(
        select_crtc_source(2, 1, 9, 0, 2),
        Err(ArgsError::OutOfRange)
    );
    assert_eq!(overscan_off(3), [0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0]);
    assert_eq!(scaler_off(2), [2, 0, 0, 0]);
    let v5 = disp_eng_pll(5, 60_000).unwrap();
    assert_eq!(
        (v5[0], v5[2..4].to_vec(), v5[8]),
        (0xFF, vec![0x60, 0xEA], 2)
    );
    let v6 = disp_eng_pll(6, 62_500).unwrap();
    assert_eq!(
        (v6[..4].to_vec(), v6[8]),
        (62_500u32.to_le_bytes().to_vec(), 2)
    );
    assert_eq!(disp_eng_pll(6, 1 << 24), Err(ArgsError::OutOfRange));
    assert_eq!(disp_eng_pll(5, 70_000), Err(ArgsError::OutOfRange));
    assert_eq!(disp_eng_pll(4, 1), Err(ArgsError::UnsupportedRevision(4)));
}

#[test]
fn lut_cursor_fmt_interleave() {
    assert_eq!(identity_lut_entry(0), 0);
    assert_eq!(identity_lut_entry(1), 4 << 20 | 4 << 10 | 4);
    assert_eq!(identity_lut_entry(255), 0x3FC << 20 | 0x3FC << 10 | 0x3FC);
    let w = load_lut_writes(1).unwrap();
    assert_eq!(w.len(), 14 + 256 + 5);
    assert_eq!(w[0], RegWrite::new(reg::INPUT_CSC_CONTROL + 0x300, 0));
    assert_eq!(
        w[1],
        RegWrite::new(reg::PRESCALE_GRPH_CONTROL + 0x300, 0x10)
    );
    assert_eq!(w[13], RegWrite::new(reg::DC_LUT_RW_INDEX + 0x300, 0));
    assert_eq!(w[14 + 128].value, identity_lut_entry(128));
    assert_eq!(w.last(), Some(&RegWrite::new(0x1A50 + 0x300, 0)));
    assert_eq!(load_lut_writes(6), None);
    assert_eq!(
        hide_cursor_write(0),
        Some(RegWrite::new(reg::CUR_CONTROL, 0x0400_0200))
    );
    assert_eq!(fmt_write(0, 0), Some(None));
    assert_eq!(
        fmt_write(0, 8),
        Some(Some(RegWrite::new(reg::FMT_BIT_DEPTH_CONTROL, 0x11)))
    );
    assert_eq!(fmt_write(0, 6).unwrap().unwrap().value, 0x01);
    assert_eq!(fmt_write(0, 10).unwrap().unwrap().value, 0);
    assert_eq!(fmt_write(7, 8), None);
    assert_eq!(
        interleave_write(2, true),
        Some(RegWrite::new(0x1AC0 + 0x2600, 1))
    );
    assert_eq!(interleave_write(2, false).unwrap().value, 0);
}

#[test]
fn atom_display_hw_runs_tables_and_registers() {
    // table 13: PS dword 1 := PS dword 0 + 1, REG 0x10 := PS dword 0
    let code = Asm::new()
        .mov(Opd::Ps(1), Opd::Ps(0))
        .op(op::ADD, Opd::Ps(1), Opd::Imm(1))
        .op2(
            op::MOVE,
            Opd::Reg(0x10),
            Align::Dword,
            Opd::Ps(0),
            Align::Dword,
        )
        .eot()
        .finish();
    let mut img = Image::new();
    img.command_table(13, 0, 8, &code);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new().with_reg(0x20, 0xABCD);
    let mut hw = AtomDisplayHw::new(vb, &mut vm, &mut host, 0x90, 0);
    assert_eq!(hw.table_rev(13), Some((1, 1)));
    assert_eq!(hw.table_rev(14), None);
    let ps = hw.run_table(13, &[5, 0, 0, 0]).unwrap();
    assert_eq!(ps.len(), 64);
    assert_eq!(ps[4], 6);
    assert_eq!(hw.rreg(0x10), 5);
    assert_eq!(hw.rreg(0x20), 0xABCD);
    hw.wreg(0x30, 7);
    assert!(hw.run_table(14, &[]).is_err());
    assert_eq!(host.reg(0x30), 7);
}
