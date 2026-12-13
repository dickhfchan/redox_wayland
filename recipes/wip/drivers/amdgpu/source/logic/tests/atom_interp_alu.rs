//! ATOM interpreter: data movement and arithmetic opcodes, operand
//! alignments and the attribute byte (M0c). Expected values are worked out
//! by hand from Linux atom.c.
#![allow(clippy::indexing_slicing)]
mod common;

use common::asm::{op, ws, Align, Asm, Opd};
use common::host::{run_code, Access, FakeHost};

const PS0: [u32; 16] = [0; 16];

fn ps_with(vals: &[u32]) -> [u32; 16] {
    let mut ps = PS0;
    ps[..vals.len()].copy_from_slice(vals);
    ps
}

#[test]
fn move_dword_immediate_to_register_does_not_read_it() {
    let code = Asm::new()
        .mov(Opd::Reg(0x1234), Opd::Imm(0xdead_beef))
        .eot()
        .finish();
    let (host, _) = run_code(&code, FakeHost::new(), PS0);
    assert_eq!(host.log, vec![Access::RegWrite(0x1234, 0xdead_beef)]);
}

#[test]
fn move_word_into_middle_keeps_other_bits() {
    let code = Asm::new()
        .op2(
            op::MOVE,
            Opd::Reg(0x10),
            Align::Word8,
            Opd::Imm(0x1234),
            Align::Word0,
        )
        .eot()
        .finish();
    let (host, _) = run_code(&code, FakeHost::new().with_reg(0x10, 0xAABB_CCDD), PS0);
    assert_eq!(
        host.log,
        vec![Access::RegRead(0x10), Access::RegWrite(0x10, 0xAA12_34DD)]
    );
}

#[test]
fn move_selects_source_byte_and_destination_byte() {
    let code = Asm::new()
        .op2(
            op::MOVE,
            Opd::Reg(0x21),
            Align::Byte0,
            Opd::Reg(0x20),
            Align::Byte16,
        )
        .op2(
            op::MOVE,
            Opd::Ps(0),
            Align::Word16,
            Opd::Imm(0xBEEF),
            Align::Word0,
        )
        .op2(
            op::MOVE,
            Opd::Ps(1),
            Align::Byte24,
            Opd::Imm(0x5A),
            Align::Byte0,
        )
        .eot()
        .finish();
    let host = FakeHost::new()
        .with_reg(0x20, 0x1122_3344)
        .with_reg(0x21, 0xFFFF_FFFF);
    let (host, ps) = run_code(&code, host, ps_with(&[0x1111_2222, 0x00FF_FFFF]));
    assert_eq!(host.reg(0x21), 0xFFFF_FF22);
    assert_eq!(ps[0], 0xBEEF_2222);
    assert_eq!(ps[1], 0x5AFF_FFFF);
}

#[test]
fn and_or_xor_add_sub_on_parameter_space() {
    let code = Asm::new()
        .op(op::AND, Opd::Ps(0), Opd::Imm(0xFF00))
        .op(op::OR, Opd::Ps(1), Opd::Imm(0x10))
        .op(op::XOR, Opd::Ps(2), Opd::Imm(0x0F))
        .op(op::ADD, Opd::Ps(3), Opd::Imm(2))
        .op(op::SUB, Opd::Ps(4), Opd::Imm(2))
        .eot()
        .finish();
    let (_, ps) = run_code(
        &code,
        FakeHost::new(),
        ps_with(&[0xF0F0, 1, 0xFF, u32::MAX, 1]),
    );
    assert_eq!(&ps[..5], &[0xF000, 0x11, 0xF0, 1, u32::MAX], "add/sub wrap");
}

#[test]
fn add_reads_upper_word_of_register_source() {
    let code = Asm::new()
        .op2(
            op::ADD,
            Opd::Ps(0),
            Align::Word0,
            Opd::Reg(0x10),
            Align::Word16,
        )
        .eot()
        .finish();
    let host = FakeHost::new().with_reg(0x10, 0x0003_9999);
    let (_, ps) = run_code(&code, host, ps_with(&[0xAAAA_0001]));
    assert_eq!(ps[0], 0xAAAA_0004);
}

#[test]
fn mul_and_div_leave_results_in_quotient_and_remainder() {
    let code = Asm::new()
        .mov(Opd::Ws(0), Opd::Imm(7))
        .op(op::MUL, Opd::Ws(0), Opd::Imm(6))
        .mov(Opd::Ps(0), Opd::Ws(ws::QUOTIENT))
        .op(op::DIV, Opd::Ps(1), Opd::Imm(7))
        .mov(Opd::Ps(2), Opd::Ws(ws::QUOTIENT))
        .mov(Opd::Ps(3), Opd::Ws(ws::REMAINDER))
        .op(op::DIV, Opd::Ps(1), Opd::Imm(0))
        .mov(Opd::Ps(4), Opd::Ws(ws::QUOTIENT))
        .mov(Opd::Ps(5), Opd::Ws(ws::REMAINDER))
        .eot()
        .finish();
    let (_, ps) = run_code(&code, FakeHost::new(), ps_with(&[0, 100, 0, 0, 9, 9]));
    assert_eq!(
        &ps[..6],
        &[42, 100, 14, 2, 0, 0],
        "MUL/DIV do not write dst"
    );
}

#[test]
fn mul32_and_div32_use_both_halves() {
    let code = Asm::new()
        .exact(op::MUL32_PS, Opd::Ps(0), Opd::Imm(0x1_0000))
        .mov(Opd::Ps(1), Opd::Ws(ws::QUOTIENT))
        .mov(Opd::Ps(2), Opd::Ws(ws::REMAINDER))
        // 64-bit dividend = REMAINDER:dst = 1:0
        .exact(op::DIV32_PS, Opd::Ps(3), Opd::Imm(0x10))
        .mov(Opd::Ps(4), Opd::Ws(ws::QUOTIENT))
        .mov(Opd::Ps(5), Opd::Ws(ws::REMAINDER))
        .mov(Opd::Ws(1), Opd::Imm(3))
        .exact(op::MUL32_WS, Opd::Ws(1), Opd::Imm(5))
        .mov(Opd::Ps(6), Opd::Ws(ws::QUOTIENT))
        .exact(op::DIV32_WS, Opd::Ws(1), Opd::Imm(0))
        .mov(Opd::Ps(7), Opd::Ws(ws::QUOTIENT))
        .eot()
        .finish();
    let (_, ps) = run_code(&code, FakeHost::new(), ps_with(&[0x1_0000]));
    assert_eq!(&ps[1..8], &[0, 1, 0, 0x1000_0000, 0, 15, 0]);
}

#[test]
fn mask_keeps_masked_bits_then_ors_source() {
    let code = Asm::new()
        .mask(
            Opd::Reg(0x30),
            Align::Dword,
            0xFFFF_0000,
            Opd::Imm(0xABCD),
            Align::Dword,
        )
        .mask(
            Opd::Reg(0x31),
            Align::Byte8,
            0x0F,
            Opd::Imm(0x50),
            Align::Byte0,
        )
        .eot()
        .finish();
    let host = FakeHost::new()
        .with_reg(0x30, 0x1234_5678)
        .with_reg(0x31, 0x0000_A5FF);
    let (host, _) = run_code(&code, host, PS0);
    assert_eq!(host.reg(0x30), 0x1234_ABCD);
    assert_eq!(host.reg(0x31), 0x0000_55FF);
}

#[test]
fn clear_zeroes_only_the_selected_field() {
    let code = Asm::new()
        .clear(Opd::Reg(0x40), Align::Word16)
        .clear(Opd::Ps(0), Align::Dword)
        .clear(Opd::Ps(1), Align::Byte8)
        .eot()
        .finish();
    let host = FakeHost::new().with_reg(0x40, 0xFFFF_FFFF);
    let (host, ps) = run_code(&code, host, ps_with(&[5, 0x1234_5678]));
    assert_eq!(host.reg(0x40), 0x0000_FFFF);
    assert_eq!(&ps[..2], &[0, 0x1234_0078]);
}

#[test]
fn shift_left_and_right_work_within_the_field() {
    let code = Asm::new()
        .shift(op::SHIFT_LEFT, Opd::Ps(0), Align::Dword, 4)
        .shift(op::SHIFT_RIGHT, Opd::Ps(1), Align::Byte8, 4)
        .shift(op::SHIFT_LEFT, Opd::Ps(2), Align::Dword, 40)
        .shift(op::SHIFT_LEFT, Opd::Ps(3), Align::Byte0, 4)
        .eot()
        .finish();
    let (_, ps) = run_code(&code, FakeHost::new(), ps_with(&[1, 0xF000, 7, 0x1F]));
    assert_eq!(ps[0], 0x10);
    assert_eq!(ps[1], 0x0F00);
    assert_eq!(ps[2], 0, "shift >= 32 gives 0, not C UB");
    assert_eq!(ps[3], 0xF0, "byte field truncates");
}

#[test]
fn shl_and_shr_shift_the_whole_register_then_select() {
    let code = Asm::new()
        .op2(op::SHL, Opd::Ps(0), Align::Byte8, Opd::Imm(4), Align::Byte0)
        .op2(op::SHR, Opd::Ps(1), Align::Byte0, Opd::Imm(8), Align::Byte0)
        .op(op::SHL, Opd::Ps(2), Opd::Imm(33))
        .eot()
        .finish();
    let (_, ps) = run_code(&code, FakeHost::new(), ps_with(&[0x12F0, 0xAB00, 1]));
    assert_eq!(ps[0], 0x2FF0, "byte0 bits shift into byte8");
    assert_eq!(ps[1], 0xABAB);
    assert_eq!(ps[2], 0);
}

#[test]
fn pll_and_mc_destinations_go_through_the_host() {
    // AND on PLL and MC: read-modify-write through the host.
    let code = Asm::new()
        .op(op::OR, Opd::Mc(4), Opd::Imm(1))
        .op(op::AND, Opd::Pll(3), Opd::Imm(0xF0))
        .eot()
        .finish();
    let mut host = FakeHost::new();
    host.mc.insert(4, 0x10);
    host.pll.insert(3, 0xFF);
    let (host, _) = run_code(&code, host, PS0);
    assert_eq!(
        host.log,
        vec![
            Access::McRead(4),
            Access::McWrite(4, 0x11),
            Access::PllRead(3),
            Access::PllWrite(3, 0xF0),
        ]
    );
}
