//! Table execution: frames, the fetch/dispatch loop and the limits that
//! keep untrusted bytecode bounded (atom.c `amdgpu_atom_execute_table_locked`
//! and `opcode_table`).
//! Copyright 2008 Advanced Micro Devices, Inc.; MIT, see `mod.rs`.
use alloc::vec;
use alloc::vec::Vec;

use super::operand::{arg, GARBAGE};
use super::{AtomHost, ExecError, Interpreter, MAX_CALL_DEPTH};

/// atom.h ATOM_CT_*: command table header layout.
const CT_WS: usize = 4;
const CT_PS: usize = 5;
const CT_PS_MASK: u8 = 0x7F;
const CT_CODE: usize = 6;

/// One running command table (atom.c `atom_exec_context`).
pub(super) struct Frame<'p> {
    /// Parameter space, shared with the caller.
    pub(super) ps: &'p mut [u32],
    /// Workspace, private to this table.
    pub(super) ws: Vec<u32>,
    /// Table start; jump targets are relative to it.
    pub(super) start: usize,
    /// Dwords of `ps` this table owns; callees see the rest.
    pub(super) ps_shift: usize,
}

impl Frame<'_> {
    pub(super) fn ps_read(&self, idx: u8) -> u32 {
        self.ps.get(usize::from(idx)).copied().unwrap_or(GARBAGE)
    }

    pub(super) fn ps_write(&mut self, idx: u8, val: u32) {
        if let Some(slot) = self.ps.get_mut(usize::from(idx)) {
            *slot = val;
        }
    }
}

/// Whether the table goes on after an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flow {
    Continue,
    End,
}

/// The interpreter plus the host, for the duration of one execution.
pub(super) struct Exec<'r, 'a, H: AtomHost> {
    pub(super) vm: &'r mut Interpreter<'a>,
    pub(super) host: &'r mut H,
}

/// The six destination spaces of the per-destination opcode families.
const DST: [u8; 6] = [arg::REG, arg::PS, arg::WS, arg::FB, arg::PLL, arg::MC];

/// Families with one opcode per destination space: (first opcode, family).
#[derive(Debug, Clone, Copy)]
enum Family {
    Move,
    And,
    Or,
    ShiftLeft,
    ShiftRight,
    Mul,
    Div,
    Add,
    Sub,
    Compare,
    Test,
    Clear,
    Mask,
    Xor,
    Shl,
    Shr,
}

const FAMILIES: [(u8, Family); 16] = [
    (1, Family::Move),
    (7, Family::And),
    (13, Family::Or),
    (19, Family::ShiftLeft),
    (25, Family::ShiftRight),
    (31, Family::Mul),
    (37, Family::Div),
    (43, Family::Add),
    (49, Family::Sub),
    (60, Family::Compare),
    (74, Family::Test),
    (84, Family::Clear),
    (92, Family::Mask),
    (103, Family::Xor),
    (109, Family::Shl),
    (115, Family::Shr),
];

/// The family and destination space of `op`, if it belongs to a family.
fn family(op: u8) -> Option<(Family, u8)> {
    FAMILIES.iter().find_map(|&(first, fam)| {
        let slot = op.checked_sub(first)?;
        DST.get(usize::from(slot)).map(|&dst| (fam, dst))
    })
}

impl<H: AtomHost> Exec<'_, '_, H> {
    /// Run command table `index` on `ps`, checking the nesting limit.
    pub(super) fn run_table(&mut self, index: usize, ps: &mut [u32]) -> Result<(), ExecError> {
        let base = self.vm.command_table_offset(index)?;
        if base == 0 {
            return Err(ExecError::MissingTable { index });
        }
        if self.vm.depth >= MAX_CALL_DEPTH {
            return Err(ExecError::TooDeep);
        }
        self.vm.depth += 1;
        let result = self.run_frame(base, ps);
        self.vm.depth -= 1;
        result
    }

    fn run_frame(&mut self, base: usize, ps: &mut [u32]) -> Result<(), ExecError> {
        let ws = usize::from(self.vm.u8_at(base + CT_WS)?);
        let ps_bytes = self.vm.u8_at(base + CT_PS)? & CT_PS_MASK;
        let mut frame = Frame {
            ps,
            ws: vec![0; ws],
            start: base,
            ps_shift: usize::from(ps_bytes / 4),
        };
        let mut ptr = base + CT_CODE;
        loop {
            let op = self.next_u8(&mut ptr)?;
            self.vm.remaining = self
                .vm
                .remaining
                .checked_sub(1)
                .ok_or(ExecError::BudgetExhausted)?;
            if self.step(&mut frame, &mut ptr, op)? == Flow::End {
                return Ok(());
            }
        }
    }

    /// Decode and run one instruction (atom.c `opcode_table`).
    fn step(&mut self, f: &mut Frame<'_>, ptr: &mut usize, op: u8) -> Result<Flow, ExecError> {
        if let Some((fam, dst)) = family(op) {
            self.family_op(f, ptr, fam, dst)?;
            return Ok(Flow::Continue);
        }
        match op {
            55..=57 => self.op_setport(ptr, op - 55)?,
            58 => self.vm.state.reg_block = self.next_u16(ptr)?,
            59 => self.op_setfbbase(f, ptr)?,
            66 => self.op_switch(f, ptr)?,
            67..=73 => self.op_jump(f, ptr, op)?,
            80 => self.op_delay(ptr, 1000)?,
            81 => self.op_delay(ptr, 1)?,
            82 => self.op_calltable(f, ptr)?,
            // REPEAT, NOP, BEEP, SAVE_REG, RESTORE_REG: no operands
            // (repeat/savereg/restorereg are unimplemented in atom.c too).
            83 | 90 | 99..=101 => {}
            91 => return Ok(Flow::End),
            98 | 121 => *ptr += 1, // POST_CARD, DEBUG: one ignored byte
            102 => self.op_setdatablock(f, ptr)?,
            122 => {
                let len = usize::from(self.next_u16(ptr)?);
                *ptr += len;
            }
            123 => self.op_mul32(f, ptr, arg::PS)?,
            124 => self.op_mul32(f, ptr, arg::WS)?,
            125 => self.op_div32(f, ptr, arg::PS)?,
            126 => self.op_div32(f, ptr, arg::WS)?,
            // 0 and >= 127: atom.c stops the table without an error.
            _ => return Ok(Flow::End),
        }
        Ok(Flow::Continue)
    }

    fn family_op(
        &mut self,
        f: &mut Frame<'_>,
        ptr: &mut usize,
        fam: Family,
        dst: u8,
    ) -> Result<(), ExecError> {
        match fam {
            Family::Move => self.op_move(f, ptr, dst),
            Family::And => self.op_alu(f, ptr, dst, |d, s| d & s),
            Family::Or => self.op_alu(f, ptr, dst, |d, s| d | s),
            Family::Xor => self.op_alu(f, ptr, dst, |d, s| d ^ s),
            Family::Add => self.op_alu(f, ptr, dst, u32::wrapping_add),
            Family::Sub => self.op_alu(f, ptr, dst, u32::wrapping_sub),
            Family::ShiftLeft => self.op_shift(f, ptr, dst, true),
            Family::ShiftRight => self.op_shift(f, ptr, dst, false),
            Family::Shl => self.op_shl(f, ptr, dst, true),
            Family::Shr => self.op_shl(f, ptr, dst, false),
            Family::Mul => self.op_mul(f, ptr, dst),
            Family::Div => self.op_div(f, ptr, dst),
            Family::Compare => self.op_compare(f, ptr, dst),
            Family::Test => self.op_test(f, ptr, dst),
            Family::Clear => self.op_clear(f, ptr, dst),
            Family::Mask => self.op_mask(f, ptr, dst),
        }
    }
}
