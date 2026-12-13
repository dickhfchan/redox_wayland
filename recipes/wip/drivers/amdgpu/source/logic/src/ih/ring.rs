/*
 * Copyright 2011-2016 Advanced Micro Devices, Inc.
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
//! The SI IH ring: pointer arithmetic, overflow recovery and setup writes.
//!
//! Ported from Linux amdgpu (MIT, notice above):
//! si_ih.c `si_ih_get_wptr`, `si_ih_decode_iv` (rptr advance),
//! `si_ih_set_rptr`, `si_ih_irq_init`, `si_ih_enable_interrupts`,
//! `si_ih_disable_interrupts`; amdgpu_ih.c `amdgpu_ih_process` (rptr
//! masking, per-pass limit). Register numbers and fields from sid.h and
//! oss/oss_1_0_sh_mask.h.
use alloc::vec::Vec;

use super::iv::{decode_iv, IvEntry, IV_ENTRY_BYTES};
use super::IhError;
use crate::bytes;
use crate::reg::{fits_40_bits, RegWrite};

/// Register numbers (sid.h).
pub mod regs {
    /// IH_RB_CNTL.
    pub const IH_RB_CNTL: u32 = 0xF80;
    /// IH_RB_BASE (ring address >> 8).
    pub const IH_RB_BASE: u32 = 0xF81;
    /// IH_RB_RPTR.
    pub const IH_RB_RPTR: u32 = 0xF82;
    /// IH_RB_WPTR.
    pub const IH_RB_WPTR: u32 = 0xF83;
    /// IH_RB_WPTR_ADDR_HI.
    pub const IH_RB_WPTR_ADDR_HI: u32 = 0xF84;
    /// IH_RB_WPTR_ADDR_LO.
    pub const IH_RB_WPTR_ADDR_LO: u32 = 0xF85;
    /// IH_CNTL.
    pub const IH_CNTL: u32 = 0xF86;
    /// INTERRUPT_CNTL.
    pub const INTERRUPT_CNTL: u32 = 0x151A;
    /// INTERRUPT_CNTL2 (dummy read address >> 8).
    pub const INTERRUPT_CNTL2: u32 = 0x151B;
}

const IH_RB_ENABLE: u32 = 1 << 0;
const IH_WPTR_WRITEBACK_ENABLE: u32 = 1 << 8;
const IH_WPTR_OVERFLOW_ENABLE: u32 = 1 << 16;
const IH_WPTR_OVERFLOW_CLEAR: u32 = 1 << 31;
/// IH_RB_WPTR__RB_OVERFLOW_MASK.
const RB_OVERFLOW: u32 = 1 << 0;
const ENABLE_INTR: u32 = 1 << 0;
const RPTR_REARM: u32 = 1 << 4;
const IH_DUMMY_RD_OVERRIDE: u32 = 1 << 0;
const IH_REQ_NONSNOOP_EN: u32 = 1 << 3;
/// MC_WRREQ_CREDIT(0x10) | MC_WR_CLEAN_CNT(0x10) | MC_VMID(0).
const IH_CNTL_BASE: u32 = (0x10 << 15) | (0x10 << 20);

/// Smallest ring accepted (four entries).
pub const MIN_RING_BYTES: u32 = 64;
/// Largest ring accepted (Linux uses 64 KiB).
pub const MAX_RING_BYTES: u32 = 1 << 20;

/// A write-pointer value as read from the writeback slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WptrRead {
    /// Byte offset of the next entry the GPU will write.
    pub wptr: u32,
    /// The ring overflowed; rptr was moved and the caller must write
    /// [`IhRing::overflow_clear_writes`].
    pub overflow: bool,
}

/// Driver-side state of the IH ring (the ring memory itself is passed in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IhRing {
    size: u32,
    rptr: u32,
}

impl IhRing {
    /// A ring of `size` bytes: a power of two in
    /// [`MIN_RING_BYTES`]..=[`MAX_RING_BYTES`].
    pub fn new(size: u32) -> Result<Self, IhError> {
        if !size.is_power_of_two() || !(MIN_RING_BYTES..=MAX_RING_BYTES).contains(&size) {
            return Err(IhError::BadRingSize);
        }
        Ok(Self { size, rptr: 0 })
    }

    /// Ring size in bytes.
    pub const fn size(&self) -> u32 {
        self.size
    }

    /// `ptr_mask`, additionally rounded to whole entries: a hostile wptr
    /// can then never split an entry or reach past the ring.
    const fn entry_mask(&self) -> u32 {
        (self.size - 1) & !(IV_ENTRY_BYTES - 1)
    }

    /// The IH_RB_CNTL value `si_ih_irq_init` programs.
    pub fn rb_cntl(&self) -> u32 {
        let rb_bufsz = (self.size / 4).ilog2();
        IH_WPTR_OVERFLOW_ENABLE
            | IH_WPTR_OVERFLOW_CLEAR
            | (rb_bufsz << 1)
            | IH_WPTR_WRITEBACK_ENABLE
    }

    /// `si_ih_get_wptr`: on overflow, skip to the oldest entry not yet
    /// overwritten.
    pub fn read_wptr(&mut self, raw: u32) -> WptrRead {
        let overflow = raw & RB_OVERFLOW != 0;
        let wptr = raw & !RB_OVERFLOW;
        if overflow {
            self.rptr = wptr.wrapping_add(IV_ENTRY_BYTES) & self.entry_mask();
        }
        WptrRead {
            wptr: wptr & self.entry_mask(),
            overflow,
        }
    }

    /// Set then clear WPTR_OVERFLOW_CLEAR, given IH_RB_CNTL's current value.
    pub fn overflow_clear_writes(rb_cntl: u32) -> [RegWrite; 2] {
        [
            RegWrite::new(regs::IH_RB_CNTL, rb_cntl | IH_WPTR_OVERFLOW_CLEAR),
            RegWrite::new(regs::IH_RB_CNTL, rb_cntl & !IH_WPTR_OVERFLOW_CLEAR),
        ]
    }

    /// Byte offset of the next entry to read.
    pub const fn rptr(&self) -> u32 {
        self.rptr
    }

    /// `si_ih_set_rptr`.
    pub const fn rptr_write(&self) -> RegWrite {
        RegWrite::new(regs::IH_RB_RPTR, self.rptr)
    }

    /// Entries between rptr and `wptr`.
    pub fn pending_entries(&self, wptr: u32) -> u32 {
        let wptr = wptr & self.entry_mask();
        (wptr.wrapping_sub(self.rptr) & (self.size - 1)) / IV_ENTRY_BYTES
    }

    /// Decode the entry at rptr and advance, unless rptr has reached
    /// `wptr`. `ring` must be the whole ring (`size` bytes).
    pub fn next(&mut self, ring: &[u8], wptr: u32) -> Option<Result<IvEntry, IhError>> {
        if self.rptr == wptr & self.entry_mask() {
            return None;
        }
        Some(self.decode_at_rptr(ring))
    }

    fn decode_at_rptr(&mut self, ring: &[u8]) -> Result<IvEntry, IhError> {
        if u32::try_from(ring.len()).ok() != Some(self.size) {
            return Err(IhError::BadRingBuffer);
        }
        let at = usize::try_from(self.rptr).map_err(|_| IhError::BadRingBuffer)?;
        let mut dw = [0u32; 4];
        for (i, d) in dw.iter_mut().enumerate() {
            *d = bytes::u32_at(ring, at + i * 4, "IH ring entry")
                .map_err(|_| IhError::BadRingBuffer)?;
        }
        self.rptr = (self.rptr + IV_ENTRY_BYTES) & (self.size - 1);
        Ok(decode_iv(dw))
    }

    /// Up to `max` entries (Linux: AMDGPU_IH_MAX_NUM_IVS per pass).
    pub fn drain(&mut self, ring: &[u8], wptr: u32, max: usize) -> Result<Vec<IvEntry>, IhError> {
        let mut out = Vec::new();
        while out.len() < max {
            match self.next(ring, wptr) {
                Some(entry) => out.push(entry?),
                None => break,
            }
        }
        Ok(out)
    }
}

/// Inputs to [`irq_init_writes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IhInit {
    /// MC address of the ring (256-byte aligned).
    pub ring_addr: u64,
    /// MC address of the wptr writeback dword (4-byte aligned).
    pub wptr_addr: u64,
    /// Dummy page address (256-byte aligned).
    pub dummy_page_addr: u64,
    /// Current INTERRUPT_CNTL.
    pub interrupt_cntl: u32,
    /// Current IH_RB_CNTL.
    pub ih_rb_cntl: u32,
    /// Current IH_CNTL.
    pub ih_cntl: u32,
    /// MSI is in use (sets RPTR_REARM).
    pub msi: bool,
}

fn check(addr: u64, align: u64) -> Result<(), IhError> {
    if !addr.is_multiple_of(align) {
        return Err(IhError::Misaligned);
    }
    if !fits_40_bits(addr) {
        return Err(IhError::AddressTooHigh);
    }
    Ok(())
}

/// Low 32 bits of `v` (what WREG32 of a wider value writes).
fn low32(v: u64) -> u32 {
    v.to_le_bytes()
        .first_chunk::<4>()
        .map_or(0, |b| u32::from_le_bytes(*b))
}

/// `si_ih_irq_init`: disable, point the ring, write-back and dummy page,
/// reset pointers, then enable.
pub fn irq_init_writes(ring: &IhRing, init: &IhInit) -> Result<Vec<RegWrite>, IhError> {
    check(init.ring_addr, 256)?;
    check(init.wptr_addr, 4)?;
    check(init.dummy_page_addr, 256)?;
    let rb_disabled = init.ih_rb_cntl & !IH_RB_ENABLE;
    let ih_cntl = IH_CNTL_BASE | if init.msi { RPTR_REARM } else { 0 };
    let rb_cntl = ring.rb_cntl();
    let w = RegWrite::new;
    Ok(alloc::vec![
        w(regs::IH_RB_CNTL, rb_disabled),
        w(regs::IH_CNTL, init.ih_cntl & !ENABLE_INTR),
        w(regs::IH_RB_RPTR, 0),
        w(regs::IH_RB_WPTR, 0),
        w(regs::INTERRUPT_CNTL2, low32(init.dummy_page_addr >> 8)),
        w(
            regs::INTERRUPT_CNTL,
            init.interrupt_cntl & !(IH_DUMMY_RD_OVERRIDE | IH_REQ_NONSNOOP_EN),
        ),
        w(regs::IH_RB_BASE, low32(init.ring_addr >> 8)),
        w(regs::IH_RB_WPTR_ADDR_LO, low32(init.wptr_addr)),
        w(regs::IH_RB_WPTR_ADDR_HI, low32(init.wptr_addr >> 32) & 0xFF),
        w(regs::IH_RB_CNTL, rb_cntl),
        w(regs::IH_RB_RPTR, 0),
        w(regs::IH_RB_WPTR, 0),
        w(regs::IH_CNTL, ih_cntl),
        w(regs::IH_CNTL, ih_cntl | ENABLE_INTR),
        w(regs::IH_RB_CNTL, rb_cntl | IH_RB_ENABLE),
    ])
}

/// `si_ih_disable_interrupts`, given IH_RB_CNTL and IH_CNTL as read: stop
/// the ring and interrupts, then reset both pointers.
pub fn disable_writes(ih_rb_cntl: u32, ih_cntl: u32) -> [RegWrite; 4] {
    [
        RegWrite::new(regs::IH_RB_CNTL, ih_rb_cntl & !IH_RB_ENABLE),
        RegWrite::new(regs::IH_CNTL, ih_cntl & !ENABLE_INTR),
        RegWrite::new(regs::IH_RB_RPTR, 0),
        RegWrite::new(regs::IH_RB_WPTR, 0),
    ]
}
