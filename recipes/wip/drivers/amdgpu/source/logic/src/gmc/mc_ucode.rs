/*
 * Copyright 2014 Advanced Micro Devices, Inc.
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
 */
//! MC sequencer microcode: which file, and the upload as register steps.
//!
//! Ported from Linux amdgpu gmc_v6_0.c (MIT, notice above):
//! `gmc_v6_0_init_microcode` (file choice) and `gmc_v6_0_mc_load_microcode`
//! (upload). Register numbers and fields from gmc_6_0_d.h / gmc_6_0_sh_mask.h.
use alloc::vec::Vec;

use crate::pci_ids::Chip;
use crate::step::{OnTimeout, Poll, RegStep, USEC_TIMEOUT};
use crate::ucode::McFirmware;
use crate::RegWrite;

/// mmMC_SEQ_SUP_CNTL.
pub const MC_SEQ_SUP_CNTL: u32 = 0x0A32;
/// mmMC_SEQ_SUP_PGM.
pub const MC_SEQ_SUP_PGM: u32 = 0x0A33;
/// mmMC_SEQ_TRAIN_WAKEUP_CNTL.
pub const MC_SEQ_TRAIN_WAKEUP_CNTL: u32 = 0x0A3A;
/// mmMC_SEQ_MISC0 (memory type in 31:28, configuration id in 31:24).
pub const MC_SEQ_MISC0: u32 = 0x0A80;
/// mmMC_SEQ_IO_DEBUG_INDEX.
pub const MC_SEQ_IO_DEBUG_INDEX: u32 = 0x0A91;
/// mmMC_SEQ_IO_DEBUG_DATA.
pub const MC_SEQ_IO_DEBUG_DATA: u32 = 0x0A92;
/// MC_SEQ_SUP_CNTL__RUN_MASK.
pub const SUP_CNTL_RUN: u32 = 0x1;
/// MC_SEQ_TRAIN_WAKEUP_CNTL__TRAIN_DONE_D0_MASK.
pub const TRAIN_DONE_D0: u32 = 0x4000_0000;
/// MC_SEQ_TRAIN_WAKEUP_CNTL__TRAIN_DONE_D1_MASK.
pub const TRAIN_DONE_D1: u32 = 0x8000_0000;
/// MC_SEQ_MISC0[31:24] of the memory configuration needing `si58_mc.bin`.
const SI58_CONFIG: u32 = 0x58;

/// MC_SEQ_SUP_CNTL values of the upload (sid.h has no names for them).
const SUP_RESET: u32 = 0x8;
const SUP_WRITABLE: u32 = 0x10;
const SUP_ACTIVE: u32 = 0x4;

/// File name under `amdgpu/` (`gmc_v6_0_init_microcode`): `<chip>_mc.bin`,
/// or `si58_mc.bin` for the memory configuration with MC_SEQ_MISC0[31:24]
/// == 0x58, whatever the chip.
pub fn mc_firmware_name(chip: Chip, mc_seq_misc0: u32) -> &'static str {
    if mc_seq_misc0 >> 24 == SI58_CONFIG {
        return "si58_mc.bin";
    }
    match chip {
        Chip::Tahiti => "tahiti_mc.bin",
        Chip::Pitcairn => "pitcairn_mc.bin",
        Chip::Verde => "verde_mc.bin",
        Chip::Oland => "oland_mc.bin",
        Chip::Hainan => "hainan_mc.bin",
    }
}

/// Whether the MC sequencer runs (MC_SEQ_SUP_CNTL.RUN), e.g. because the
/// VBIOS loaded its own copy at POST.
pub const fn mc_is_running(mc_seq_sup_cntl: u32) -> bool {
    mc_seq_sup_cntl & SUP_CNTL_RUN != 0
}

fn write(reg: u32, value: u32) -> RegStep {
    RegStep::Write(RegWrite::new(reg, value))
}

fn train_done(mask: u32) -> RegStep {
    RegStep::Poll(Poll {
        reg: MC_SEQ_TRAIN_WAKEUP_CNTL,
        mask,
        value: mask,
        timeout_us: USEC_TIMEOUT,
        on_timeout: OnTimeout::Warn,
    })
}

/// `gmc_v6_0_mc_load_microcode` given the current MC_SEQ_SUP_CNTL: `None`
/// when the sequencer already runs (Linux then does nothing), otherwise
/// reset, io_debug pairs, ucode, start, and the TRAIN_DONE D0/D1 waits
/// (warnings only: Linux ignores their timeouts).
pub fn mc_load_steps(fw: &McFirmware<'_>, mc_seq_sup_cntl: u32) -> Option<Vec<RegStep>> {
    if mc_is_running(mc_seq_sup_cntl) {
        return None;
    }
    let mut out = Vec::new();
    out.push(write(MC_SEQ_SUP_CNTL, SUP_RESET));
    out.push(write(MC_SEQ_SUP_CNTL, SUP_WRITABLE));
    for (index, data) in fw.io_debug_pairs() {
        out.push(write(MC_SEQ_IO_DEBUG_INDEX, index));
        out.push(write(MC_SEQ_IO_DEBUG_DATA, data));
    }
    out.extend(fw.ucode_words().map(|w| write(MC_SEQ_SUP_PGM, w)));
    out.extend([
        write(MC_SEQ_SUP_CNTL, SUP_RESET),
        write(MC_SEQ_SUP_CNTL, SUP_ACTIVE),
        write(MC_SEQ_SUP_CNTL, SUP_CNTL_RUN),
        train_done(TRAIN_DONE_D0),
        train_done(TRAIN_DONE_D1),
    ]);
    Some(out)
}
