//! A tiny test-only ATOM bytecode assembler and image builder.
//!
//! Opcode numbers and operand encodings are written down here independently
//! of the crate, from the order of `opcode_table[]` and the argument tables
//! in Linux atom.c / atom.h (MIT), so the tests check the interpreter against
//! the reference rather than against itself.
use std::collections::HashMap;

use super::{put_u16, vbios, MASTER_CMD_OFFSET, MASTER_DATA_OFFSET};

/// Opcode numbers (index into atom.c `opcode_table`). Families that take a
/// destination add 0..=5 for REG, PS, WS, FB, PLL, MC.
pub mod op {
    pub const MOVE: u8 = 1;
    pub const AND: u8 = 7;
    pub const OR: u8 = 13;
    pub const SHIFT_LEFT: u8 = 19;
    pub const SHIFT_RIGHT: u8 = 25;
    pub const MUL: u8 = 31;
    pub const DIV: u8 = 37;
    pub const ADD: u8 = 43;
    pub const SUB: u8 = 49;
    pub const SET_PORT_ATI: u8 = 55;
    pub const SET_PORT_PCI: u8 = 56;
    pub const SET_PORT_SYSIO: u8 = 57;
    pub const SET_REG_BLOCK: u8 = 58;
    pub const SET_FB_BASE: u8 = 59;
    pub const COMPARE: u8 = 60;
    pub const SWITCH: u8 = 66;
    pub const JUMP: u8 = 67;
    pub const JUMP_EQUAL: u8 = 68;
    pub const JUMP_BELOW: u8 = 69;
    pub const JUMP_ABOVE: u8 = 70;
    pub const JUMP_BELOW_OR_EQUAL: u8 = 71;
    pub const JUMP_ABOVE_OR_EQUAL: u8 = 72;
    pub const JUMP_NOT_EQUAL: u8 = 73;
    pub const TEST: u8 = 74;
    pub const DELAY_MS: u8 = 80;
    pub const DELAY_US: u8 = 81;
    pub const CALL_TABLE: u8 = 82;
    pub const REPEAT: u8 = 83;
    pub const CLEAR: u8 = 84;
    pub const NOP: u8 = 90;
    pub const EOT: u8 = 91;
    pub const MASK: u8 = 92;
    pub const POST_CARD: u8 = 98;
    pub const BEEP: u8 = 99;
    pub const SAVE_REG: u8 = 100;
    pub const RESTORE_REG: u8 = 101;
    pub const SET_DATA_BLOCK: u8 = 102;
    pub const XOR: u8 = 103;
    pub const SHL: u8 = 109;
    pub const SHR: u8 = 115;
    pub const DEBUG: u8 = 121;
    pub const PROCESS_DS: u8 = 122;
    pub const MUL32_PS: u8 = 123;
    pub const MUL32_WS: u8 = 124;
    pub const DIV32_PS: u8 = 125;
    pub const DIV32_WS: u8 = 126;
}

/// WS special indices (atom.h ATOM_WS_*).
pub mod ws {
    pub const QUOTIENT: u8 = 0x40;
    pub const REMAINDER: u8 = 0x41;
    pub const DATAPTR: u8 = 0x42;
    pub const SHIFT: u8 = 0x43;
    pub const OR_MASK: u8 = 0x44;
    pub const AND_MASK: u8 = 0x45;
    pub const FB_WINDOW: u8 = 0x46;
    pub const ATTRIBUTES: u8 = 0x47;
    pub const REGPTR: u8 = 0x48;
}

/// Operand alignment (atom.h ATOM_SRC_*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Dword = 0,
    Word0 = 1,
    Word8 = 2,
    Word16 = 3,
    Byte0 = 4,
    Byte8 = 5,
    Byte16 = 6,
    Byte24 = 7,
}

/// An operand (atom.h ATOM_ARG_*).
#[derive(Debug, Clone, Copy)]
pub enum Opd {
    Reg(u16),
    Ps(u8),
    Ws(u8),
    Fb(u8),
    Id(u16),
    Imm(u32),
    Pll(u8),
    Mc(u8),
}

impl Opd {
    fn arg(self) -> u8 {
        match self {
            Opd::Reg(_) => 0,
            Opd::Ps(_) => 1,
            Opd::Ws(_) => 2,
            Opd::Fb(_) => 3,
            Opd::Id(_) => 4,
            Opd::Imm(_) => 5,
            Opd::Pll(_) => 6,
            Opd::Mc(_) => 7,
        }
    }

    /// Offset added to a family's base opcode for this destination.
    fn slot(self) -> u8 {
        match self {
            Opd::Reg(_) => 0,
            Opd::Ps(_) => 1,
            Opd::Ws(_) => 2,
            Opd::Fb(_) => 3,
            Opd::Pll(_) => 4,
            Opd::Mc(_) => 5,
            other => panic!("{other:?} cannot be a destination"),
        }
    }

    fn encode(self, align: Align, out: &mut Vec<u8>) {
        match self {
            Opd::Reg(v) | Opd::Id(v) => out.extend_from_slice(&v.to_le_bytes()),
            Opd::Ps(v) | Opd::Ws(v) | Opd::Fb(v) | Opd::Pll(v) | Opd::Mc(v) => out.push(v),
            Opd::Imm(v) => imm(v, align, out),
        }
    }
}

fn imm(v: u32, align: Align, out: &mut Vec<u8>) {
    match align {
        Align::Dword => out.extend_from_slice(&v.to_le_bytes()),
        Align::Word0 | Align::Word8 | Align::Word16 => {
            out.extend_from_slice(&(v as u16).to_le_bytes())
        }
        _ => out.push(v as u8),
    }
}

/// atom.c atom_dst_to_src: the destination-select bits that give `dst`
/// alignment for a given source alignment.
fn dst_select(src: Align, dst: Align) -> u8 {
    use Align::*;
    let row: [Align; 4] = match src {
        Dword => [Dword; 4],
        Word0 | Word8 | Word16 => [Word0, Word8, Word16, Dword],
        _ => [Byte0, Byte8, Byte16, Byte24],
    };
    row.iter()
        .position(|&a| a == dst)
        .unwrap_or_else(|| panic!("dst {dst:?} not encodable with src {src:?}")) as u8
}

/// Bytecode under construction. Jump targets are labels, resolved to
/// table-relative offsets (code starts 6 bytes into the table).
#[derive(Default)]
pub struct Asm {
    code: Vec<u8>,
    labels: HashMap<&'static str, usize>,
    fixups: Vec<(usize, &'static str)>,
}

impl Asm {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn byte(&mut self, b: u8) -> &mut Self {
        self.code.push(b);
        self
    }

    pub fn word(&mut self, w: u16) -> &mut Self {
        self.code.extend_from_slice(&w.to_le_bytes());
        self
    }

    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.code.extend_from_slice(b);
        self
    }

    /// `family dst, src` with explicit alignments.
    pub fn op2(&mut self, family: u8, dst: Opd, da: Align, src: Opd, sa: Align) -> &mut Self {
        self.emit(family + dst.slot(), dst, da, src, sa)
    }

    /// Like [`op`](Self::op) but with an exact opcode (MUL32/DIV32 have no
    /// per-destination family).
    pub fn exact(&mut self, opcode: u8, dst: Opd, src: Opd) -> &mut Self {
        self.emit(opcode, dst, Align::Dword, src, Align::Dword)
    }

    fn emit(&mut self, opcode: u8, dst: Opd, da: Align, src: Opd, sa: Align) -> &mut Self {
        let attr = src.arg() | (sa as u8) << 3 | dst_select(sa, da) << 6;
        self.byte(opcode).byte(attr);
        dst.encode(Align::Dword, &mut self.code);
        src.encode(sa, &mut self.code);
        self
    }

    /// Full-dword `family dst, src`.
    pub fn op(&mut self, family: u8, dst: Opd, src: Opd) -> &mut Self {
        self.op2(family, dst, Align::Dword, src, Align::Dword)
    }

    /// `MOVE dst, src` (dwords).
    pub fn mov(&mut self, dst: Opd, src: Opd) -> &mut Self {
        self.op(op::MOVE, dst, src)
    }

    /// `MASK dst, mask, src`: dst = (dst & mask) | src.
    pub fn mask(&mut self, dst: Opd, da: Align, mask: u32, src: Opd, sa: Align) -> &mut Self {
        let attr = src.arg() | (sa as u8) << 3 | dst_select(sa, da) << 6;
        self.byte(op::MASK + dst.slot()).byte(attr);
        dst.encode(Align::Dword, &mut self.code);
        imm(mask, sa, &mut self.code);
        src.encode(sa, &mut self.code);
        self
    }

    /// CLEAR / SHIFT_LEFT / SHIFT_RIGHT take the alignment field as the
    /// destination alignment (atom.c rewrites the attribute byte).
    pub fn clear(&mut self, dst: Opd, align: Align) -> &mut Self {
        self.byte(op::CLEAR + dst.slot()).byte((align as u8) << 3);
        dst.encode(Align::Dword, &mut self.code);
        self
    }

    pub fn shift(&mut self, family: u8, dst: Opd, align: Align, by: u8) -> &mut Self {
        self.byte(family + dst.slot()).byte((align as u8) << 3);
        dst.encode(Align::Dword, &mut self.code);
        self.byte(by)
    }

    pub fn label(&mut self, name: &'static str) -> &mut Self {
        self.labels.insert(name, self.code.len());
        self
    }

    fn target(&mut self, name: &'static str) -> &mut Self {
        self.fixups.push((self.code.len(), name));
        self.word(0)
    }

    pub fn jump(&mut self, opcode: u8, name: &'static str) -> &mut Self {
        self.byte(opcode).target(name)
    }

    /// `SWITCH src` with `(value, label)` cases, then the end marker.
    pub fn switch(&mut self, src: Opd, sa: Align, cases: &[(u32, &'static str)]) -> &mut Self {
        self.byte(op::SWITCH).byte(src.arg() | (sa as u8) << 3);
        src.encode(sa, &mut self.code);
        for &(value, name) in cases {
            self.byte(0x63);
            imm(value, sa, &mut self.code);
            self.target(name);
        }
        self.word(0x5A5A)
    }

    pub fn eot(&mut self) -> &mut Self {
        self.byte(op::EOT)
    }

    pub fn finish(&self) -> Vec<u8> {
        let mut code = self.code.clone();
        for &(at, name) in &self.fixups {
            let pos = self.labels[name] + 6;
            code[at..at + 2].copy_from_slice(&(pos as u16).to_le_bytes());
        }
        code
    }
}

/// Size of the images [`Image`] builds; tables are placed from 0x1000 up.
pub const BUILD_SIZE: usize = 0x8000;
const FIRST_FREE: usize = 0x1000;

/// A synthetic VBIOS (from [`vbios`]) with extra command/data tables.
pub struct Image {
    pub bytes: Vec<u8>,
    next: usize,
}

impl Default for Image {
    fn default() -> Self {
        Self::new()
    }
}

impl Image {
    pub fn new() -> Self {
        let mut bytes = vbios();
        bytes.resize(BUILD_SIZE, 0);
        Self {
            bytes,
            next: FIRST_FREE,
        }
    }

    /// Append raw bytes, returning their offset.
    pub fn blob(&mut self, data: &[u8]) -> usize {
        let at = self.next;
        self.bytes[at..at + data.len()].copy_from_slice(data);
        self.next = (at + data.len() + 15) & !15;
        at
    }

    /// Add command table `index` (WS dwords, PS bytes) and list it in the master table.
    pub fn command_table(&mut self, index: usize, ws: u8, ps: u8, code: &[u8]) -> usize {
        let mut t = vec![0u8; 6];
        put_u16(&mut t, 0, (6 + code.len()) as u16);
        t[2] = 1;
        t[3] = 1;
        t[4] = ws;
        t[5] = ps;
        t.extend_from_slice(code);
        let at = self.blob(&t);
        put_u16(
            &mut self.bytes,
            MASTER_CMD_OFFSET + 4 + 2 * index,
            at as u16,
        );
        at
    }

    /// Add data table `index` (`body` follows a 4-byte common header).
    pub fn data_table(&mut self, index: usize, frev: u8, crev: u8, body: &[u8]) -> usize {
        let mut t = vec![0u8; 4];
        put_u16(&mut t, 0, (4 + body.len()) as u16);
        t[2] = frev;
        t[3] = crev;
        t.extend_from_slice(body);
        let at = self.blob(&t);
        put_u16(
            &mut self.bytes,
            MASTER_DATA_OFFSET + 4 + 2 * index,
            at as u16,
        );
        at
    }
}
