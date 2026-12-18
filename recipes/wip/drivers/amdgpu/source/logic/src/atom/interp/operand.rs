//! Operand decoding: the attribute byte, source/destination alignment and
//! the eight operand spaces (atom.c `atom_get_src_int`, `atom_skip_src_int`,
//! `atom_get_src_direct`, `atom_get_dst`, `atom_put_dst`).
//! Copyright 2008 Advanced Micro Devices, Inc.; MIT, see `mod.rs`.
use super::exec::{Exec, Frame};
use super::{iio, io_mode, AtomHost, ExecError};

/// atom.h ATOM_ARG_*: operand space, the low 3 bits of the attribute byte.
pub(super) mod arg {
    pub const REG: u8 = 0;
    pub const PS: u8 = 1;
    pub const WS: u8 = 2;
    pub const FB: u8 = 3;
    pub const ID: u8 = 4;
    pub const IMM: u8 = 5;
    pub const PLL: u8 = 6;
    pub const MC: u8 = 7;
}

/// atom.h ATOM_SRC_DWORD / ATOM_SRC_BYTE0.
pub(super) const ALIGN_DWORD: u8 = 0;
pub(super) const ALIGN_BYTE0: u8 = 4;

/// atom.h ATOM_WS_* special workspace indices.
mod ws {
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

/// What atom.c leaves in a value it could not read.
pub(super) const GARBAGE: u32 = 0xCDCD_CDCD;

const ARG_MASK: [u32; 8] = [
    0xFFFF_FFFF,
    0xFFFF,
    0xFF_FF00,
    0xFFFF_0000,
    0xFF,
    0xFF00,
    0xFF_0000,
    0xFF00_0000,
];
const ARG_SHIFT: [u32; 8] = [0, 0, 8, 16, 0, 8, 16, 24];
/// atom.c atom_dst_to_src: [source alignment][destination select] -> alignment.
const DST_TO_SRC: [[u8; 4]; 8] = [
    [0, 0, 0, 0],
    [1, 2, 3, 0],
    [1, 2, 3, 0],
    [1, 2, 3, 0],
    [4, 5, 6, 7],
    [4, 5, 6, 7],
    [4, 5, 6, 7],
    [4, 5, 6, 7],
];
/// atom.c atom_def_dst: destination select implied by an alignment.
const DEF_DST: [u8; 8] = [0, 0, 1, 2, 0, 1, 2, 3];

fn mask(align: u8) -> u32 {
    ARG_MASK
        .get(usize::from(align & 7))
        .copied()
        .unwrap_or(u32::MAX)
}

fn shift(align: u8) -> u32 {
    ARG_SHIFT.get(usize::from(align & 7)).copied().unwrap_or(0)
}

/// The source alignment field of an attribute byte.
pub(super) fn src_align(attr: u8) -> u8 {
    (attr >> 3) & 7
}

/// The destination alignment an attribute byte selects.
pub(super) fn dst_align(attr: u8) -> u8 {
    let row = DST_TO_SRC
        .get(usize::from(src_align(attr)))
        .copied()
        .unwrap_or_default();
    row.get(usize::from((attr >> 6) & 3)).copied().unwrap_or(0)
}

/// CLEAR / SHIFT_LEFT / SHIFT_RIGHT rewrite the attribute so the alignment
/// field also selects the destination.
pub(super) fn default_dst_attr(attr: u8) -> u8 {
    let attr = attr & 0x38;
    attr | DEF_DST.get(usize::from(attr >> 3)).copied().unwrap_or(0) << 6
}

/// Select the field `align` of `raw` (shift down).
pub(super) fn extract(raw: u32, align: u8) -> u32 {
    (raw & mask(align)) >> shift(align)
}

/// Shift `val` up into field `align` of `saved`.
fn insert(val: u32, saved: u32, align: u8) -> u32 {
    ((val << shift(align)) & mask(align)) | (saved & !mask(align))
}

/// Length in bytes of an immediate of alignment `align`.
fn imm_len(align: u8) -> usize {
    match align {
        ALIGN_DWORD => 4,
        1..=3 => 2,
        _ => 1,
    }
}

impl<H: AtomHost> Exec<'_, '_, H> {
    pub(super) fn next_u8(&self, ptr: &mut usize) -> Result<u8, ExecError> {
        let v = self.vm.u8_at(*ptr)?;
        *ptr += 1;
        Ok(v)
    }

    pub(super) fn next_u16(&self, ptr: &mut usize) -> Result<u16, ExecError> {
        let v = self.vm.u16_at(*ptr)?;
        *ptr += 2;
        Ok(v)
    }

    /// atom_get_src_direct: an immediate sized by `align`.
    pub(super) fn imm(&self, align: u8, ptr: &mut usize) -> Result<u32, ExecError> {
        let at = *ptr;
        let v = match imm_len(align) {
            4 => self.vm.u32_at(at)?,
            2 => u32::from(self.vm.u16_at(at)?),
            _ => u32::from(self.vm.u8_at(at)?),
        };
        *ptr += imm_len(align);
        Ok(v)
    }

    /// atom_get_src_int: returns (selected field, whole value).
    pub(super) fn src(
        &mut self,
        f: &Frame<'_>,
        attr: u8,
        ptr: &mut usize,
    ) -> Result<(u32, u32), ExecError> {
        let align = src_align(attr);
        let raw = match attr & 7 {
            arg::REG => {
                let idx = u32::from(self.next_u16(ptr)?) + u32::from(self.vm.state.reg_block);
                match self.reg_read(idx) {
                    Some(v) => v,
                    None => return Ok((0, 0)),
                }
            }
            arg::PS => f.ps_read(self.next_u8(ptr)?),
            arg::WS => self.ws_read(f, self.next_u8(ptr)?),
            arg::FB => self.fb_read(self.next_u8(ptr)?),
            arg::ID => {
                let idx = usize::from(self.next_u16(ptr)?);
                self.vm
                    .u32_at(idx + usize::from(self.vm.state.data_block))?
            }
            arg::IMM => {
                let v = self.imm(align, ptr)?;
                return Ok((v, v));
            }
            arg::PLL => self.host.pll_read(u32::from(self.next_u8(ptr)?)),
            _ => self.host.mc_read(u32::from(self.next_u8(ptr)?)),
        };
        Ok((extract(raw, align), raw))
    }

    /// atom_get_dst: the destination operand `dst` read as a source.
    pub(super) fn dst(
        &mut self,
        f: &Frame<'_>,
        dst: u8,
        attr: u8,
        ptr: &mut usize,
    ) -> Result<(u32, u32), ExecError> {
        self.src(f, dst | dst_align(attr) << 3, ptr)
    }

    /// atom_skip_dst: step over a destination operand without reading it.
    pub(super) fn skip_dst(&self, dst: u8, ptr: &mut usize) {
        *ptr += match dst {
            arg::REG | arg::ID => 2,
            _ => 1,
        };
    }

    /// atom_put_dst: merge `val` into its field of `saved` and store it.
    pub(super) fn put(
        &mut self,
        f: &mut Frame<'_>,
        (dst, attr): (u8, u8),
        ptr: &mut usize,
        val: u32,
        saved: u32,
    ) -> Result<(), ExecError> {
        let val = insert(val, saved, dst_align(attr));
        match dst {
            arg::REG => {
                let idx = u32::from(self.next_u16(ptr)?) + u32::from(self.vm.state.reg_block);
                self.reg_write(idx, val);
            }
            arg::PS => f.ps_write(self.next_u8(ptr)?, val),
            arg::WS => {
                let idx = self.next_u8(ptr)?;
                self.ws_write(f, idx, val);
            }
            arg::FB => {
                let idx = self.next_u8(ptr)?;
                self.fb_write(idx, val);
            }
            arg::PLL => self.host.pll_write(u32::from(self.next_u8(ptr)?), val),
            arg::MC => self.host.mc_write(u32::from(self.next_u8(ptr)?), val),
            _ => {}
        }
        Ok(())
    }

    /// An MM/IIO register read; `None` where atom.c gives up and returns 0.
    fn reg_read(&mut self, idx: u32) -> Option<u32> {
        match self.vm.state.io_mode {
            io_mode::MM => Some(self.host.reg_read(idx)),
            io_mode::PCI | io_mode::SYSIO => None,
            mode if mode & io_mode::IIO == 0 => None,
            mode => {
                let method = self.vm.iio_method(mode & 0x7F)?;
                let attr = self.vm.state.io_attr;
                Some(iio::execute(
                    self.vm.bios,
                    self.host,
                    method,
                    (idx, 0, attr),
                ))
            }
        }
    }

    fn reg_write(&mut self, idx: u32, val: u32) {
        match self.vm.state.io_mode {
            // atom.c: register 0 (MM_INDEX) takes a byte address.
            io_mode::MM => self
                .host
                .reg_write(idx, if idx == 0 { val << 2 } else { val }),
            io_mode::PCI | io_mode::SYSIO => {}
            mode if mode & io_mode::IIO == 0 => {}
            mode => {
                // atom.c looks write methods up with mask 0xFF, reads with 0x7F.
                if let Some(method) = self.vm.iio_method(mode & 0xFF) {
                    let attr = self.vm.state.io_attr;
                    iio::execute(self.vm.bios, self.host, method, (idx, val, attr));
                }
            }
        }
    }

    fn ws_read(&self, f: &Frame<'_>, idx: u8) -> u32 {
        let st = &self.vm.state;
        match idx {
            ws::QUOTIENT => st.divmul[0],
            ws::REMAINDER => st.divmul[1],
            ws::DATAPTR => u32::from(st.data_block),
            ws::SHIFT => u32::from(st.shift),
            ws::OR_MASK => 1u32.checked_shl(u32::from(st.shift)).unwrap_or(0),
            ws::AND_MASK => !1u32.checked_shl(u32::from(st.shift)).unwrap_or(0),
            ws::FB_WINDOW => st.fb_base,
            ws::ATTRIBUTES => u32::from(st.io_attr),
            ws::REGPTR => u32::from(st.reg_block),
            _ => f.ws.get(usize::from(idx)).copied().unwrap_or(GARBAGE),
        }
    }

    /// The truncating casts mirror atom.c's narrower context fields.
    fn ws_write(&mut self, f: &mut Frame<'_>, idx: u8, val: u32) {
        let st = &mut self.vm.state;
        match idx {
            ws::QUOTIENT => st.divmul[0] = val,
            ws::REMAINDER => st.divmul[1] = val,
            ws::DATAPTR => st.data_block = val as u16,
            ws::SHIFT => st.shift = val as u8,
            ws::OR_MASK | ws::AND_MASK => {}
            ws::FB_WINDOW => st.fb_base = val,
            ws::ATTRIBUTES => st.io_attr = val as u16,
            ws::REGPTR => st.reg_block = val as u16,
            _ => {
                if let Some(slot) = f.ws.get_mut(usize::from(idx)) {
                    *slot = val;
                }
            }
        }
    }

    /// Index into scratch for FB operand `idx`, `None` past the end.
    fn fb_index(&self, idx: u8) -> Option<usize> {
        let base = self.vm.state.fb_base;
        let end = u64::from(base) + u64::from(idx) * 4;
        if end >= (self.vm.scratch.len() as u64) * 4 {
            return None;
        }
        usize::try_from(base / 4)
            .ok()?
            .checked_add(usize::from(idx))
    }

    fn fb_read(&self, idx: u8) -> u32 {
        self.fb_index(idx)
            .and_then(|i| self.vm.scratch.get(i).copied())
            .unwrap_or(0)
    }

    fn fb_write(&mut self, idx: u8, val: u32) {
        if let Some(i) = self.fb_index(idx) {
            if let Some(slot) = self.vm.scratch.get_mut(i) {
                *slot = val;
            }
        }
    }
}
