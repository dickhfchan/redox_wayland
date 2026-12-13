//! ATOM interpreter: compare/test, jumps, switch, calls, delays, no-op
//! opcodes, termination and the untrusted-input limits (M0c).
#![allow(clippy::indexing_slicing)]
mod common;

use std::collections::VecDeque;

use amdgpu_logic::atom::interp::MAX_CALL_DEPTH;
use amdgpu_logic::atom::{ExecError, Interpreter, VbiosImage};
use common::asm::{op, Align, Asm, Image, Opd};
use common::host::{run_code, run_image, Access, FakeHost, TABLE};

const PS0: [u32; 16] = [0; 16];

/// Compare ps0 with ps1, take `jump`, report 2 in ps2 if taken, else 1.
fn taken(jump: u8, a: u32, b: u32) -> bool {
    let code = Asm::new()
        .op(op::COMPARE, Opd::Ps(0), Opd::Ps(1))
        .jump(jump, "t")
        .mov(Opd::Ps(2), Opd::Imm(1))
        .eot()
        .label("t")
        .mov(Opd::Ps(2), Opd::Imm(2))
        .eot()
        .finish();
    let mut ps = PS0;
    ps[0] = a;
    ps[1] = b;
    run_code(&code, FakeHost::new(), ps).1[2] == 2
}

#[test]
fn conditional_jumps_follow_compare_flags() {
    // (jump, taken for below, equal, above)
    let cases = [
        (op::JUMP, [true, true, true]),
        (op::JUMP_EQUAL, [false, true, false]),
        (op::JUMP_NOT_EQUAL, [true, false, true]),
        (op::JUMP_BELOW, [true, false, false]),
        (op::JUMP_BELOW_OR_EQUAL, [true, true, false]),
        (op::JUMP_ABOVE, [false, false, true]),
        (op::JUMP_ABOVE_OR_EQUAL, [false, true, true]),
    ];
    for (jump, want) in cases {
        let got = [taken(jump, 1, 2), taken(jump, 2, 2), taken(jump, 3, 2)];
        assert_eq!(got, want, "opcode {jump}");
    }
}

#[test]
fn compare_is_unsigned() {
    assert!(taken(op::JUMP_ABOVE, u32::MAX, 1));
}

#[test]
fn test_sets_equal_when_no_bits_in_common() {
    let run = |v: u32| {
        let code = Asm::new()
            .op(op::TEST, Opd::Ps(0), Opd::Imm(0x4))
            .jump(op::JUMP_EQUAL, "clear")
            .mov(Opd::Ps(1), Opd::Imm(1))
            .eot()
            .label("clear")
            .mov(Opd::Ps(1), Opd::Imm(2))
            .eot()
            .finish();
        let mut ps = PS0;
        ps[0] = v;
        run_code(&code, FakeHost::new(), ps).1[1]
    };
    assert_eq!(run(0x3), 2);
    assert_eq!(run(0x4), 1);
}

#[test]
fn switch_jumps_to_matching_case_or_falls_through() {
    let run = |v: u32, align: Align| {
        let code = Asm::new()
            .switch(Opd::Ps(0), align, &[(1, "one"), (2, "two")])
            .mov(Opd::Ps(1), Opd::Imm(99))
            .eot()
            .label("one")
            .mov(Opd::Ps(1), Opd::Imm(10))
            .eot()
            .label("two")
            .mov(Opd::Ps(1), Opd::Imm(20))
            .eot()
            .finish();
        let mut ps = PS0;
        ps[0] = v;
        run_code(&code, FakeHost::new(), ps).1[1]
    };
    assert_eq!(run(1, Align::Dword), 10);
    assert_eq!(run(2, Align::Dword), 20);
    assert_eq!(run(3, Align::Dword), 99);
    assert_eq!(run(0x0200, Align::Byte8), 20, "byte-wide switch");
}

#[test]
fn switch_with_bad_case_marker_continues_after_it() {
    let code = Asm::new()
        .byte(op::SWITCH)
        .byte(1) // PS, dword
        .byte(0)
        .byte(op::NOP) // not 0x63 and not the end marker: atom.c stops here
        .mov(Opd::Ps(1), Opd::Imm(7))
        .eot()
        .finish();
    assert_eq!(run_code(&code, FakeHost::new(), PS0).1[1], 7);
}

#[test]
fn counted_loop_runs_to_completion() {
    let code = Asm::new()
        .label("loop")
        .op(op::ADD, Opd::Ps(0), Opd::Imm(1))
        .op(op::COMPARE, Opd::Ps(0), Opd::Imm(10))
        .jump(op::JUMP_BELOW, "loop")
        .eot()
        .finish();
    assert_eq!(run_code(&code, FakeHost::new(), PS0).1[0], 10);
}

#[test]
fn polling_loop_ends_when_register_changes() {
    let code = Asm::new()
        .label("poll")
        .mov(Opd::Ps(0), Opd::Reg(0x10))
        .op(op::COMPARE, Opd::Ps(0), Opd::Imm(1))
        .jump(op::JUMP_NOT_EQUAL, "poll")
        .eot()
        .finish();
    let mut host = FakeHost::new();
    host.script.insert(0x10, VecDeque::from([0, 0, 0, 1]));
    let (host, _) = run_code(&code, host, PS0);
    let reads = host
        .log
        .iter()
        .filter(|a| **a == Access::RegRead(0x10))
        .count();
    assert_eq!(reads, 4);
}

fn vm_with(code: &[u8]) -> (Image, usize) {
    let mut img = Image::new();
    img.command_table(TABLE, 0, 0, code);
    (img, TABLE)
}

#[test]
fn infinite_loop_is_stopped_by_the_instruction_budget() {
    let (img, t) = vm_with(&Asm::new().label("l").jump(op::JUMP, "l").finish());
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    vm.set_instruction_budget(1000);
    let mut host = FakeHost::new();
    assert_eq!(
        vm.execute_table(&mut host, t, &mut []),
        Err(ExecError::BudgetExhausted)
    );
    // The budget is per call: a finite table still runs afterwards.
    let mut img2 = img;
    img2.command_table(2, 0, 0, &Asm::new().eot().finish());
    let vb = VbiosImage::parse(&img2.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    vm.set_instruction_budget(1000);
    assert!(vm.execute_table(&mut host, t, &mut []).is_err());
    assert_eq!(vm.execute_table(&mut host, 2, &mut []), Ok(()));
}

#[test]
fn call_table_passes_parameter_space_past_callers_own() {
    let mut img = Image::new();
    img.command_table(
        2,
        0,
        0,
        &Asm::new()
            .op(op::ADD, Opd::Ps(0), Opd::Imm(5))
            .eot()
            .finish(),
    );
    let call = Asm::new().byte(op::CALL_TABLE).byte(2).eot().finish();
    img.command_table(TABLE, 0, 4, &call); // caller has 1 PS dword
    img.command_table(3, 0, 0, &call); // caller has none
    let mut ps = PS0;
    ps[0] = 10;
    ps[1] = 20;
    run_image(&img, TABLE, &mut FakeHost::new(), &mut ps).unwrap();
    assert_eq!(&ps[..2], &[10, 25]);
    run_image(&img, 3, &mut FakeHost::new(), &mut ps).unwrap();
    assert_eq!(&ps[..2], &[15, 25]);
}

#[test]
fn call_to_absent_table_is_skipped() {
    let code = Asm::new()
        .byte(op::CALL_TABLE)
        .byte(60)
        .mov(Opd::Ps(0), Opd::Imm(1))
        .eot()
        .finish();
    assert_eq!(run_code(&code, FakeHost::new(), PS0).1[0], 1);
}

#[test]
fn recursive_calls_hit_the_depth_limit() {
    let mut img = Image::new();
    img.command_table(
        TABLE,
        0,
        0,
        &Asm::new().byte(op::CALL_TABLE).byte(1).eot().finish(),
    );
    let err = run_image(&img, TABLE, &mut FakeHost::new(), &mut []).unwrap_err();
    assert_eq!(err, ExecError::TooDeep);
    assert_eq!(MAX_CALL_DEPTH, 32);
}

#[test]
fn callee_failure_aborts_the_caller() {
    let mut img = Image::new();
    img.command_table(2, 0, 0, &Asm::new().byte(op::JUMP).word(0x7FFF).finish());
    let code = Asm::new()
        .byte(op::CALL_TABLE)
        .byte(2)
        .mov(Opd::Reg(1), Opd::Imm(1))
        .eot()
        .finish();
    img.command_table(TABLE, 0, 0, &code);
    let mut host = FakeHost::new();
    let err = run_image(&img, TABLE, &mut host, &mut []).unwrap_err();
    assert!(matches!(err, ExecError::OutOfBounds { .. }), "{err:?}");
    assert!(host.log.is_empty(), "caller stopped");
}

#[test]
fn delays_go_to_the_host_in_microseconds() {
    let code = Asm::new()
        .byte(op::DELAY_MS)
        .byte(3)
        .byte(op::DELAY_US)
        .byte(7)
        .eot()
        .finish();
    let (host, _) = run_code(&code, FakeHost::new(), PS0);
    assert_eq!(host.log, vec![Access::Delay(3000), Access::Delay(7)]);
}

#[test]
fn no_op_opcodes_consume_their_operands_only() {
    let code = Asm::new()
        .byte(op::NOP)
        .byte(op::BEEP)
        .byte(op::POST_CARD)
        .byte(0x12)
        .byte(op::DEBUG)
        .byte(0x34)
        .byte(op::REPEAT)
        .byte(op::SAVE_REG)
        .byte(op::RESTORE_REG)
        .byte(op::PROCESS_DS)
        .word(3)
        .bytes(&[0xFF, 0xFF, 0xFF])
        .mov(Opd::Ps(0), Opd::Imm(9))
        .eot()
        .finish();
    let (host, ps) = run_code(&code, FakeHost::new(), PS0);
    assert!(host.log.is_empty());
    assert_eq!(ps[0], 9);
}

#[test]
fn eot_and_unknown_opcodes_end_the_table() {
    for end in [op::EOT, 0, 127, 0xFF] {
        let code = Asm::new()
            .mov(Opd::Ps(0), Opd::Imm(1))
            .byte(end)
            .mov(Opd::Ps(0), Opd::Imm(2))
            .eot()
            .finish();
        assert_eq!(
            run_code(&code, FakeHost::new(), PS0).1[0],
            1,
            "opcode {end}"
        );
    }
}

#[test]
fn running_off_the_image_is_an_error() {
    let mut img = Image::new();
    let n = img.bytes.len();
    img.command_table(
        TABLE,
        0,
        0,
        &Asm::new().byte(op::JUMP).word(0x7FFF).finish(),
    );
    let err = run_image(&img, TABLE, &mut FakeHost::new(), &mut []).unwrap_err();
    assert!(
        matches!(err, ExecError::OutOfBounds { offset } if offset >= n),
        "{err:?}"
    );
    // A truncated operand at the very end of the image.
    img.bytes.truncate(n);
    let at = img.command_table(4, 0, 0, &[op::MOVE + 1, 0x05]);
    img.bytes.truncate(at + 8);
    let err = run_image(&img, 4, &mut FakeHost::new(), &mut [0u32; 16]).unwrap_err();
    assert!(matches!(err, ExecError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn missing_table_is_an_error() {
    let img = Image::new();
    let err = run_image(&img, 50, &mut FakeHost::new(), &mut []).unwrap_err();
    assert_eq!(err, ExecError::MissingTable { index: 50 });
    let err = run_image(&img, 100_000, &mut FakeHost::new(), &mut []).unwrap_err();
    assert!(matches!(err, ExecError::OutOfBounds { .. }), "{err:?}");
}

#[test]
fn each_execution_resets_register_block_and_io_mode() {
    let mut img = Image::new();
    let setup = Asm::new()
        .byte(op::SET_REG_BLOCK)
        .word(0x100)
        .byte(op::SET_PORT_PCI)
        .byte(0)
        .eot()
        .finish();
    img.command_table(2, 0, 0, &setup);
    img.command_table(
        TABLE,
        0,
        0,
        &Asm::new().mov(Opd::Reg(1), Opd::Imm(5)).eot().finish(),
    );
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new();
    vm.execute_table(&mut host, 2, &mut []).unwrap();
    vm.execute_table(&mut host, TABLE, &mut []).unwrap();
    assert_eq!(host.reg_writes(), vec![(1, 5)]);
}
