//! Opcode handlers (atom.c `atom_op_*`).
//! Copyright 2008 Advanced Micro Devices, Inc.; MIT, see `mod.rs`.
use super::exec::{Exec, Frame};
use super::io_mode;
use super::operand::{
    arg, default_dst_attr, dst_align, extract, src_align, ALIGN_BYTE0, ALIGN_DWORD, GARBAGE,
};
use super::{AtomHost, ExecError};

/// atom.h ATOM_CASE_MAGIC / ATOM_CASE_END.
const CASE_MAGIC: u8 = 0x63;
const CASE_END: u16 = 0x5A5A;
/// SET_DATA_BLOCK index meaning "this command table".
const DATA_BLOCK_SELF: u8 = 255;

type Res = Result<(), ExecError>;

impl<H: AtomHost> Exec<'_, '_, H> {
    /// Read the attribute byte, then (dst field, dst whole, src field).
    fn operands(
        &mut self,
        f: &Frame<'_>,
        ptr: &mut usize,
        dst: u8,
    ) -> Result<(u8, u32, u32, u32), ExecError> {
        let attr = self.next_u8(ptr)?;
        let (d, saved) = self.dst(f, dst, attr, ptr)?;
        let (s, _) = self.src(f, attr, ptr)?;
        Ok((attr, d, saved, s))
    }

    /// AND / OR / XOR / ADD / SUB: dst = op(dst, src).
    pub(super) fn op_alu(
        &mut self,
        f: &mut Frame<'_>,
        ptr: &mut usize,
        dst: u8,
        op: fn(u32, u32) -> u32,
    ) -> Res {
        let mut dptr = *ptr + 1;
        let (attr, d, saved, s) = self.operands(f, ptr, dst)?;
        self.put(f, (dst, attr), &mut dptr, op(d, s), saved)
    }

    pub(super) fn op_move(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let attr = self.next_u8(ptr)?;
        let mut dptr = *ptr;
        // A full-dword move does not need the old value: no register read.
        let saved = if src_align(attr) != ALIGN_DWORD {
            self.dst(f, dst, attr, ptr)?.1
        } else {
            self.skip_dst(dst, ptr);
            GARBAGE
        };
        let (s, _) = self.src(f, attr, ptr)?;
        self.put(f, (dst, attr), &mut dptr, s, saved)
    }

    pub(super) fn op_mask(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let attr = self.next_u8(ptr)?;
        let mut dptr = *ptr;
        let (d, saved) = self.dst(f, dst, attr, ptr)?;
        let mask = self.imm(src_align(attr), ptr)?;
        let (s, _) = self.src(f, attr, ptr)?;
        self.put(f, (dst, attr), &mut dptr, (d & mask) | s, saved)
    }

    pub(super) fn op_clear(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let attr = default_dst_attr(self.next_u8(ptr)?);
        let mut dptr = *ptr;
        let (_, saved) = self.dst(f, dst, attr, ptr)?;
        self.put(f, (dst, attr), &mut dptr, 0, saved)
    }

    /// SHIFT_LEFT / SHIFT_RIGHT: shift the selected field by an immediate byte.
    pub(super) fn op_shift(
        &mut self,
        f: &mut Frame<'_>,
        ptr: &mut usize,
        dst: u8,
        left: bool,
    ) -> Res {
        let attr = default_dst_attr(self.next_u8(ptr)?);
        let mut dptr = *ptr;
        let (d, saved) = self.dst(f, dst, attr, ptr)?;
        let by = self.imm(ALIGN_BYTE0, ptr)?;
        let v = if left {
            d.checked_shl(by)
        } else {
            d.checked_shr(by)
        };
        self.put(f, (dst, attr), &mut dptr, v.unwrap_or(0), saved)
    }

    /// SHL / SHR: shift the whole destination, then select its field.
    pub(super) fn op_shl(
        &mut self,
        f: &mut Frame<'_>,
        ptr: &mut usize,
        dst: u8,
        left: bool,
    ) -> Res {
        let attr = self.next_u8(ptr)?;
        let mut dptr = *ptr;
        let (_, saved) = self.dst(f, dst, attr, ptr)?;
        // atom.c keeps the shift count in a uint8_t.
        let by = u32::from(self.src(f, attr, ptr)?.0 as u8);
        let v = if left {
            saved.checked_shl(by)
        } else {
            saved.checked_shr(by)
        };
        let v = extract(v.unwrap_or(0), dst_align(attr));
        self.put(f, (dst, attr), &mut dptr, v, saved)
    }

    pub(super) fn op_mul(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let (_, d, _, s) = self.operands(f, ptr, dst)?;
        self.vm.state.divmul[0] = d.wrapping_mul(s);
        Ok(())
    }

    pub(super) fn op_div(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let (_, d, _, s) = self.operands(f, ptr, dst)?;
        self.vm.state.divmul = match (d.checked_div(s), d.checked_rem(s)) {
            (Some(q), Some(r)) => [q, r],
            _ => [0, 0],
        };
        Ok(())
    }

    /// The truncating casts split a u64 into the two 32-bit halves.
    pub(super) fn op_mul32(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let (_, d, _, s) = self.operands(f, ptr, dst)?;
        let v = u64::from(d) * u64::from(s);
        self.vm.state.divmul = [v as u32, (v >> 32) as u32];
        Ok(())
    }

    /// 64-bit dividend: REMAINDER (high) : dst (low).
    pub(super) fn op_div32(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let (_, d, _, s) = self.operands(f, ptr, dst)?;
        let dividend = u64::from(d) | u64::from(self.vm.state.divmul[1]) << 32;
        self.vm.state.divmul = match dividend.checked_div(u64::from(s)) {
            Some(q) => [q as u32, (q >> 32) as u32],
            None => [0, 0],
        };
        Ok(())
    }

    pub(super) fn op_compare(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let (_, d, _, s) = self.operands(f, ptr, dst)?;
        self.vm.state.cs_equal = d == s;
        self.vm.state.cs_above = d > s;
        Ok(())
    }

    pub(super) fn op_test(&mut self, f: &mut Frame<'_>, ptr: &mut usize, dst: u8) -> Res {
        let (_, d, _, s) = self.operands(f, ptr, dst)?;
        self.vm.state.cs_equal = d & s == 0;
        Ok(())
    }

    /// SET_PORT: 0 = ATI (MM, or an IIO method), 1 = PCI, 2 = SYSIO.
    pub(super) fn op_setport(&mut self, ptr: &mut usize, port_kind: u8) -> Res {
        self.vm.state.io_mode = match port_kind {
            0 => match self.next_u16(ptr)? {
                0 => io_mode::MM,
                port => io_mode::IIO | u32::from(port),
            },
            1 => {
                *ptr += 1;
                io_mode::PCI
            }
            _ => {
                *ptr += 1;
                io_mode::SYSIO
            }
        };
        Ok(())
    }

    pub(super) fn op_setfbbase(&mut self, f: &mut Frame<'_>, ptr: &mut usize) -> Res {
        let attr = self.next_u8(ptr)?;
        self.vm.state.fb_base = self.src(f, attr, ptr)?.0;
        Ok(())
    }

    /// The truncation to u16 mirrors atom.c's `uint16_t data_block`.
    pub(super) fn op_setdatablock(&mut self, f: &mut Frame<'_>, ptr: &mut usize) -> Res {
        self.vm.state.data_block = match self.next_u8(ptr)? {
            0 => 0,
            DATA_BLOCK_SELF => f.start as u16,
            idx => self
                .vm
                .u16_at(self.vm.data_table + 4 + 2 * usize::from(idx))?,
        };
        Ok(())
    }

    pub(super) fn op_switch(&mut self, f: &mut Frame<'_>, ptr: &mut usize) -> Res {
        let attr = self.next_u8(ptr)?;
        let (value, _) = self.src(f, attr, ptr)?;
        while self.vm.u16_at(*ptr)? != CASE_END {
            if self.vm.u8_at(*ptr)? != CASE_MAGIC {
                // atom.c: "Bad case", carry on at this byte.
                return Ok(());
            }
            *ptr += 1;
            let (case, _) = self.src(f, (attr & 0x38) | arg::IMM, ptr)?;
            let target = usize::from(self.vm.u16_at(*ptr)?);
            if case == value {
                *ptr = f.start + target;
                return Ok(());
            }
            *ptr += 2;
        }
        *ptr += 2;
        Ok(())
    }

    /// JUMP (67) and its conditional forms (68..=73).
    pub(super) fn op_jump(&mut self, f: &Frame<'_>, ptr: &mut usize, op: u8) -> Res {
        let target = usize::from(self.next_u16(ptr)?);
        let st = &self.vm.state;
        let taken = match op {
            68 => st.cs_equal,
            69 => !(st.cs_above || st.cs_equal),
            70 => st.cs_above,
            71 => !st.cs_above,
            72 => st.cs_above || st.cs_equal,
            73 => !st.cs_equal,
            _ => true,
        };
        if taken {
            *ptr = f.start + target;
        }
        Ok(())
    }

    pub(super) fn op_delay(&mut self, ptr: &mut usize, unit_us: u32) -> Res {
        let count = u32::from(self.next_u8(ptr)?);
        self.host.udelay(count * unit_us);
        Ok(())
    }

    /// CALL_TABLE: the callee sees the caller's parameter space past the
    /// caller's own dwords. Absent tables are skipped; failures propagate.
    pub(super) fn op_calltable(&mut self, f: &mut Frame<'_>, ptr: &mut usize) -> Res {
        let index = usize::from(self.next_u8(ptr)?);
        if self.vm.command_table_offset(index)? == 0 {
            return Ok(());
        }
        let shift = f.ps_shift.min(f.ps.len());
        let ps = f.ps.get_mut(shift..).unwrap_or_default();
        self.run_table(index, ps)
    }
}
