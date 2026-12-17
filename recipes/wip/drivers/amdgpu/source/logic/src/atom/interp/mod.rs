/*
 * Copyright 2008 Advanced Micro Devices, Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 *
 * Author: Stanislaw Skowronek
 */
//! The ATOM BIOS bytecode interpreter.
//!
//! A Rust port of Linux drivers/gpu/drm/amd/amdgpu/atom.c (with constants
//! from atom.h, atom-bits.h and atombios.h), which carries the MIT notice
//! above. The opcode semantics, operand encodings and the quirks VBIOSes
//! depend on (e.g. MM register 0 writes shifted left by 2, IIO method lookup)
//! are kept; the differences are about untrusted input:
//!
//! - every bytecode/data fetch is bounds-checked against the image and an
//!   out-of-range fetch aborts the table with [`ExecError::OutOfBounds`]
//!   (atom.c reads past the buffer);
//! - instead of atom.c's 20 s "same jump target" timer, every executed
//!   instruction consumes one unit of an [instruction budget]
//!   (`set_instruction_budget`), so no bytecode can hang the driver;
//! - nested `CALL_TABLE` is limited to [`MAX_CALL_DEPTH`] like atom.c;
//! - shifts by 32 or more give 0 instead of C undefined behaviour;
//! - parameter space is a slice whose length is checked in dwords.
//!
//! The hardware is reached only through [`AtomHost`].
//!
//! [instruction budget]: Interpreter::set_instruction_budget
mod exec;
mod iio;
mod operand;
mod ops;

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::command;
use super::firmware_info::{AsicInitParams, FirmwareVramUsage};
use super::rom::VbiosImage;
use crate::ParseError;

/// atom.c ATOM_EXECUTE_MAX_DEPTH.
pub const MAX_CALL_DEPTH: u32 = 32;
/// Default instruction budget for one top-level table execution.
///
/// Real tables poll registers with short delays; 2^26 instructions is far
/// beyond any legitimate table and still finishes in well under a minute.
pub const DEFAULT_INSTRUCTION_BUDGET: u64 = 1 << 26;

/// Register spaces the bytecode reaches. Implemented by the daemon over the
/// GPU's MMIO BAR, and by recording fakes in tests.
///
/// Register numbers are dword indices, as in amdgpu's `RREG32`/`WREG32`.
/// PLL and MC have no-op defaults because amdgpu's `cail_pll_*` and
/// `cail_mc_*` callbacks are no-ops too.
pub trait AtomHost {
    /// Read MMIO register `reg`.
    fn reg_read(&mut self, reg: u32) -> u32;
    /// Write MMIO register `reg`.
    fn reg_write(&mut self, reg: u32, value: u32);
    /// Read PLL register `reg`.
    fn pll_read(&mut self, _reg: u32) -> u32 {
        0
    }
    /// Write PLL register `reg`.
    fn pll_write(&mut self, _reg: u32, _value: u32) {}
    /// Read MC register `reg`.
    fn mc_read(&mut self, _reg: u32) -> u32 {
        0
    }
    /// Write MC register `reg`.
    fn mc_write(&mut self, _reg: u32, _value: u32) {}
    /// Busy-wait or sleep for `us` microseconds.
    fn udelay(&mut self, us: u32);
}

/// Why a command table did not run to completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecError {
    /// The master command table has no entry `index`.
    MissingTable {
        /// Command table index.
        index: usize,
    },
    /// Bytecode or data was fetched outside the image.
    OutOfBounds {
        /// Offset of the fetch.
        offset: usize,
    },
    /// CALL_TABLE nested deeper than [`MAX_CALL_DEPTH`].
    TooDeep,
    /// The instruction budget ran out (runaway loop).
    BudgetExhausted,
    /// ASIC_Init: the VBIOS has no FirmwareInfo table.
    NoFirmwareInfo,
    /// ASIC_Init: FirmwareInfo has a zero boot engine or memory clock.
    NoBootClocks,
    /// A data table needed to set up the call is malformed.
    Parse(ParseError),
}

impl From<ParseError> for ExecError {
    fn from(e: ParseError) -> Self {
        Self::Parse(e)
    }
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTable { index } => write!(f, "no ATOM command table {index}"),
            Self::OutOfBounds { offset } => write!(f, "ATOM fetch at {offset:#x} outside image"),
            Self::TooDeep => write!(f, "ATOM call nesting exceeds {MAX_CALL_DEPTH}"),
            Self::BudgetExhausted => f.write_str("ATOM instruction budget exhausted"),
            Self::NoFirmwareInfo => f.write_str("no FirmwareInfo table"),
            Self::NoBootClocks => f.write_str("FirmwareInfo has no boot clocks"),
            Self::Parse(e) => write!(f, "{e}"),
        }
    }
}

/// atom.c ATOM_IO_* register access modes.
pub(super) mod io_mode {
    pub const MM: u32 = 0;
    pub const PCI: u32 = 1;
    pub const SYSIO: u32 = 2;
    pub const IIO: u32 = 0x80;
}

/// Interpreter state that persists across tables (atom.c `struct atom_context`).
#[derive(Debug, Default, Clone, Copy)]
struct State {
    data_block: u16,
    reg_block: u16,
    fb_base: u32,
    divmul: [u32; 2],
    io_attr: u16,
    shift: u8,
    cs_equal: bool,
    cs_above: bool,
    io_mode: u32,
}

/// An ATOM interpreter bound to one VBIOS image.
pub struct Interpreter<'a> {
    bios: &'a [u8],
    image: VbiosImage<'a>,
    cmd_table: usize,
    data_table: usize,
    /// IIO method start offsets by method index (0 = undefined).
    iio: [usize; 256],
    /// The "FB" operand space (VRAM scratch in atom.c).
    scratch: Vec<u32>,
    state: State,
    budget: u64,
    remaining: u64,
    depth: u32,
}

impl<'a> Interpreter<'a> {
    /// Prepare an interpreter for `image`: index its IIO methods and size
    /// the scratch area from VRAM_UsageByFirmware.
    pub fn new(image: VbiosImage<'a>) -> Self {
        let bios = image.bytes();
        let header = image.rom_header();
        let data_table = usize::from(header.master_data_table);
        let usage = image.firmware_vram_usage().ok().flatten();
        let scratch_dwords = FirmwareVramUsage::scratch_bytes(usage) / 4;
        Self {
            bios,
            image,
            cmd_table: usize::from(header.master_command_table),
            data_table,
            iio: iio::index_methods(bios, data_table),
            scratch: vec![0; scratch_dwords],
            state: State::default(),
            budget: DEFAULT_INSTRUCTION_BUDGET,
            remaining: 0,
            depth: 0,
        }
    }

    /// Limit the instructions one [`execute_table`](Self::execute_table) may run.
    pub fn set_instruction_budget(&mut self, instructions: u64) {
        self.budget = instructions;
    }

    /// The scratch ("FB") dwords.
    pub fn scratch(&self) -> &[u32] {
        &self.scratch
    }

    /// The scratch dwords, writable: tables such as
    /// ProcessAuxChannelTransaction take their buffers there.
    pub fn scratch_mut(&mut self) -> &mut [u32] {
        &mut self.scratch
    }

    /// Run command table `index` with `params` as its parameter space
    /// (`amdgpu_atom_execute_table`).
    pub fn execute_table<H: AtomHost>(
        &mut self,
        host: &mut H,
        index: usize,
        params: &mut [u32],
    ) -> Result<(), ExecError> {
        self.state.data_block = 0;
        self.state.reg_block = 0;
        self.state.fb_base = 0;
        self.state.io_mode = io_mode::MM;
        self.state.divmul = [0; 2];
        self.remaining = self.budget;
        self.depth = 0;
        exec::Exec { vm: self, host }.run_table(index, params)
    }

    /// POST the GPU: run ASIC_Init with the boot clocks from FirmwareInfo
    /// (`amdgpu_atom_asic_init`).
    pub fn asic_init<H: AtomHost>(&mut self, host: &mut H) -> Result<(), ExecError> {
        let info = self
            .image
            .firmware_info()?
            .ok_or(ExecError::NoFirmwareInfo)?;
        let params = AsicInitParams::from_firmware_info(&info).ok_or(ExecError::NoBootClocks)?;
        if self.command_table_offset(command::ASIC_INIT)? == 0 {
            return Err(ExecError::MissingTable {
                index: command::ASIC_INIT,
            });
        }
        let mut ps = params.parameter_space();
        self.execute_table(host, command::ASIC_INIT, &mut ps)
    }

    /// Offset of command table `index` (0 = absent), read like atom.c does:
    /// straight from the master list, bounded only by the image.
    fn command_table_offset(&self, index: usize) -> Result<usize, ExecError> {
        let at = index
            .checked_mul(2)
            .and_then(|o| o.checked_add(self.cmd_table + 4))
            .ok_or(ExecError::OutOfBounds { offset: usize::MAX })?;
        self.u16_at(at).map(usize::from)
    }

    /// Start of IIO method `index`, if the VBIOS defines it.
    fn iio_method(&self, index: u32) -> Option<usize> {
        let start = *self.iio.get(usize::try_from(index).ok()?)?;
        (start != 0).then_some(start)
    }

    fn u8_at(&self, at: usize) -> Result<u8, ExecError> {
        self.bios
            .get(at)
            .copied()
            .ok_or(ExecError::OutOfBounds { offset: at })
    }

    fn u16_at(&self, at: usize) -> Result<u16, ExecError> {
        Ok(u16::from(self.u8_at(at)?) | u16::from(self.u8_at(at.wrapping_add(1))?) << 8)
    }

    fn u32_at(&self, at: usize) -> Result<u32, ExecError> {
        Ok(u32::from(self.u16_at(at)?) | u32::from(self.u16_at(at.wrapping_add(2))?) << 16)
    }
}
