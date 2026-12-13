//! ATOM interpreter: operand spaces (WS specials, FB scratch, data-block IDs,
//! register blocks, ports and indirect IO methods) (M0c).
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{data, Interpreter, VbiosImage};
use common::asm::{op, ws, Asm, Image, Opd};
use common::host::{run_code, run_image, Access, FakeHost, TABLE};
use common::IMAGE_SIZE;

const PS0: [u32; 16] = [0; 16];

#[test]
fn ws_specials_shift_masks_and_truncating_registers() {
    let code = Asm::new()
        .mov(Opd::Ws(ws::SHIFT), Opd::Imm(0x105))
        .mov(Opd::Ps(0), Opd::Ws(ws::OR_MASK))
        .mov(Opd::Ps(1), Opd::Ws(ws::AND_MASK))
        .mov(Opd::Ps(2), Opd::Ws(ws::SHIFT))
        .mov(Opd::Ws(ws::ATTRIBUTES), Opd::Imm(0x1_2345))
        .mov(Opd::Ps(3), Opd::Ws(ws::ATTRIBUTES))
        .mov(Opd::Ws(ws::DATAPTR), Opd::Imm(0x1_0042))
        .mov(Opd::Ps(4), Opd::Ws(ws::DATAPTR))
        .mov(Opd::Ws(ws::FB_WINDOW), Opd::Imm(0x1_0000))
        .mov(Opd::Ps(5), Opd::Ws(ws::FB_WINDOW))
        .mov(Opd::Ws(ws::OR_MASK), Opd::Imm(9)) // read-only: ignored
        .mov(Opd::Ps(6), Opd::Ws(ws::OR_MASK))
        .eot()
        .finish();
    let (_, ps) = run_code(&code, FakeHost::new(), PS0);
    assert_eq!(&ps[..7], &[0x20, !0x20, 5, 0x2345, 0x42, 0x1_0000, 0x20]);
}

#[test]
fn workspace_round_trips_and_out_of_range_reads_garbage() {
    let code = Asm::new()
        .mov(Opd::Ws(7), Opd::Imm(77))
        .mov(Opd::Ps(0), Opd::Ws(7))
        .mov(Opd::Ws(9), Opd::Imm(1)) // table has 8 WS dwords: ignored
        .mov(Opd::Ps(1), Opd::Ws(9))
        .mov(Opd::Ps(200), Opd::Imm(1)) // PS out of range: ignored
        .mov(Opd::Ps(2), Opd::Ps(200))
        .eot()
        .finish();
    let (_, ps) = run_code(&code, FakeHost::new(), PS0);
    assert_eq!(&ps[..3], &[77, 0xCDCD_CDCD, 0xCDCD_CDCD]);
}

#[test]
fn register_block_offsets_register_operands() {
    let code = Asm::new()
        .byte(op::SET_REG_BLOCK)
        .word(0x100)
        .mov(Opd::Reg(0x5), Opd::Imm(1))
        .mov(Opd::Ps(0), Opd::Ws(ws::REGPTR))
        .eot()
        .finish();
    let (host, ps) = run_code(&code, FakeHost::new(), PS0);
    assert_eq!(host.reg_writes(), vec![(0x105, 1)]);
    assert_eq!(ps[0], 0x100);
}

#[test]
fn writes_to_mm_register_zero_are_shifted_like_atom_c() {
    let code = Asm::new().mov(Opd::Reg(0), Opd::Imm(0x40)).eot().finish();
    let (host, _) = run_code(&code, FakeHost::new(), PS0);
    assert_eq!(host.reg_writes(), vec![(0, 0x100)]);
}

#[test]
fn fb_scratch_window_reads_and_writes() {
    let code = Asm::new()
        .byte(op::SET_FB_BASE)
        .byte(5) // IMM, dword
        .bytes(&8u32.to_le_bytes())
        .mov(Opd::Fb(1), Opd::Imm(0xCAFE))
        .mov(Opd::Ps(0), Opd::Fb(1))
        .mov(Opd::Ws(ws::FB_WINDOW), Opd::Imm(0xFFFF_FF00))
        .mov(Opd::Fb(0), Opd::Imm(1)) // beyond scratch: ignored
        .mov(Opd::Ps(1), Opd::Fb(0))
        .eot()
        .finish();
    let mut img = Image::new();
    img.command_table(TABLE, 0, 0, &code);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut ps = PS0;
    vm.execute_table(&mut FakeHost::new(), TABLE, &mut ps)
        .unwrap();
    assert_eq!(vm.scratch()[3], 0xCAFE);
    assert_eq!(&ps[..2], &[0xCAFE, 0]);
}

#[test]
fn pll_and_mc_sources_are_read_through_the_host() {
    let code = Asm::new()
        .mov(Opd::Pll(3), Opd::Imm(0x77))
        .mov(Opd::Ps(0), Opd::Pll(3))
        .mov(Opd::Ps(1), Opd::Mc(9))
        .eot()
        .finish();
    let mut host = FakeHost::new();
    host.mc.insert(9, 0x99);
    let (host, ps) = run_code(&code, host, PS0);
    assert_eq!(&ps[..2], &[0x77, 0x99]);
    assert!(host.log.contains(&Access::PllRead(3)));
}

#[test]
fn data_block_selects_what_id_operands_read() {
    let body = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
    let code = Asm::new()
        .byte(op::SET_DATA_BLOCK)
        .byte(5)
        .mov(Opd::Ps(0), Opd::Id(4))
        .mov(Opd::Ps(1), Opd::Id(6))
        .byte(op::SET_DATA_BLOCK)
        .byte(0)
        .mov(Opd::Ps(2), Opd::Id(0))
        .byte(op::SET_DATA_BLOCK)
        .byte(255)
        .mov(Opd::Ps(3), Opd::Id(4))
        .eot()
        .finish();
    let mut img = Image::new();
    img.data_table(5, 1, 1, &body);
    let at = img.command_table(TABLE, 0, 64, &code);
    let mut ps = PS0;
    run_image(&img, TABLE, &mut FakeHost::new(), &mut ps).unwrap();
    assert_eq!(ps[0], 0x4433_2211);
    assert_eq!(ps[1], 0x6655_4433);
    assert_eq!(ps[2], 0xAA55 | ((IMAGE_SIZE / 512) as u32) << 16);
    assert_eq!(
        ps[3],
        u32::from_le_bytes(img.bytes[at + 4..at + 8].try_into().unwrap())
    );
}

#[test]
fn pci_and_sysio_ports_are_not_implemented_and_ignored() {
    let code = Asm::new()
        .byte(op::SET_PORT_PCI)
        .byte(0)
        .mov(Opd::Reg(0x10), Opd::Imm(1))
        .mov(Opd::Ps(0), Opd::Reg(0x10))
        .byte(op::SET_PORT_SYSIO)
        .byte(0)
        .mov(Opd::Reg(0x11), Opd::Imm(1))
        .byte(op::SET_PORT_ATI)
        .word(0)
        .mov(Opd::Reg(0x12), Opd::Imm(2))
        .eot()
        .finish();
    let (host, ps) = run_code(&code, FakeHost::new(), ps_with_one(9));
    assert_eq!(host.log, vec![Access::RegWrite(0x12, 2)]);
    assert_eq!(ps[0], 0);
}

fn ps_with_one(v: u32) -> [u32; 16] {
    let mut ps = PS0;
    ps[0] = v;
    ps
}

/// IIO programs: index/data register pair at 0x50/0x51. Read methods live at
/// the port number, write methods at 0x80 | port (atom.c masks the IO mode
/// with 0x7F for reads and 0xFF for writes).
fn iio_table() -> Vec<u8> {
    let mut t = Vec::new();
    // read method 1: INDEX -> 0x50, read 0x51
    t.extend_from_slice(&[1, 1, 6, 32, 0, 0, 3, 0x50, 0, 2, 0x51, 0, 9, 0, 0]);
    // write method 0x81: INDEX -> 0x50, DATA -> 0x51
    t.extend_from_slice(&[
        1, 0x81, 6, 32, 0, 0, 3, 0x50, 0, 8, 32, 0, 0, 3, 0x51, 0, 9, 0, 0,
    ]);
    // read method 2: read 0x60, clear byte 0, set bits 4..8, attr[7:0] -> [31:24]
    t.extend_from_slice(&[1, 2, 0, 2, 0x60, 0, 4, 8, 0, 5, 4, 4, 7, 8, 0, 24, 9, 0, 0]);
    t
}

#[test]
fn indirect_io_methods_run_for_register_operands() {
    let code = Asm::new()
        .byte(op::SET_PORT_ATI)
        .word(1)
        .mov(Opd::Reg(0x1234), Opd::Imm(0xBEEF))
        .mov(Opd::Ps(0), Opd::Reg(0x77))
        .mov(Opd::Ws(ws::ATTRIBUTES), Opd::Imm(0xAB))
        .byte(op::SET_PORT_ATI)
        .word(2)
        .mov(Opd::Ps(1), Opd::Reg(0))
        .byte(op::SET_PORT_ATI)
        .word(5) // no such method: ignored
        .mov(Opd::Reg(0x1), Opd::Imm(1))
        .eot()
        .finish();
    let mut img = Image::new();
    img.data_table(data::INDIRECT_IO_ACCESS, 1, 1, &iio_table());
    img.command_table(TABLE, 0, 64, &code);
    let mut host = FakeHost::new().with_reg(0x60, 0x1234_5678);
    let mut ps = PS0;
    run_image(&img, TABLE, &mut host, &mut ps).unwrap();
    assert_eq!(
        host.reg_writes(),
        vec![(0x50, 0x1234), (0x51, 0xBEEF), (0x50, 0x77)]
    );
    assert_eq!(ps[0], 0xBEEF);
    assert_eq!(ps[1], 0xAB34_56F0);
}

#[test]
fn malformed_iio_table_defines_no_methods() {
    let code = Asm::new()
        .byte(op::SET_PORT_ATI)
        .word(1)
        .mov(Opd::Ps(0), Opd::Reg(0x77))
        .eot()
        .finish();
    let mut img = Image::new();
    // method 1 contains unknown IIO opcode 0x42 before its END
    img.data_table(data::INDIRECT_IO_ACCESS, 1, 1, &[1, 1, 0x42, 9, 0, 0]);
    img.command_table(TABLE, 0, 64, &code);
    let mut host = FakeHost::new();
    let mut ps = ps_with_one(5);
    run_image(&img, TABLE, &mut host, &mut ps).unwrap();
    assert!(host.log.is_empty());
    assert_eq!(ps[0], 0);
}
