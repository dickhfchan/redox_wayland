//! The CPU-visible VRAM aperture (BAR0): mapping, bounds-checked dword
//! access, and the M2 VRAM test and GART-table clear. Where to probe and
//! what to expect comes from amdgpu-logic (`mem::vram_test`).
use std::ptr::NonNull;
use std::sync::atomic::{fence, Ordering};

use amdgpu_logic::mem::vram_test::{first_mismatch, pattern_word, PATTERNS, WORDS_PER_PAGE};
use amdgpu_logic::mem::PAGE_SIZE;
use amdgpu_logic::si;
use common::MemoryType;
use pcid_interface::{PciBar, PciFunctionHandle};

/// BAR0, mapped.
pub struct Vram {
    base: NonNull<u8>,
    len: usize,
}

/// BAR0's size in bytes, if it is a memory BAR.
pub fn aperture_bytes(pcid: &PciFunctionHandle) -> Option<u64> {
    match pcid.config().func.bars[usize::from(si::VRAM_BAR)] {
        PciBar::Memory32 { size, .. } => Some(u64::from(size)),
        PciBar::Memory64 { size, .. } => Some(size),
        _ => None,
    }
}

impl Vram {
    /// Map BAR0 write-combined (pcid passes the memory type to physmap).
    /// Callers check [`aperture_bytes`] first: pcid panics on a non-memory BAR.
    pub fn map(pcid: &mut PciFunctionHandle) -> Self {
        // SAFETY: BAR0 of an SI GPU is the VRAM aperture: plain memory
        // behind the HDP, no side effects on access, so write-combining is
        // fine. It is mapped once and only used through this value.
        let mapped = unsafe { pcid.map_bar(si::VRAM_BAR, MemoryType::WriteCombining) };
        Self {
            base: mapped.ptr,
            len: mapped.bar_size,
        }
    }

    /// Aperture size in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// The mapping of `len` bytes at `offset`, if inside the aperture (for
    /// handing a VRAM BO to a client's mmap).
    pub fn range_ptr(&self, offset: u64, len: u64) -> Option<NonNull<u8>> {
        let o = usize::try_from(offset).ok()?;
        let end = o.checked_add(usize::try_from(len).ok()?)?;
        if end > self.len {
            return None;
        }
        // SAFETY: `o <= len` (checked), inside the mapping from `map`.
        NonNull::new(unsafe { self.base.as_ptr().add(o) })
    }

    fn offset_ok(&self, offset: u64) -> Option<usize> {
        let o = usize::try_from(offset).ok()?;
        (o.is_multiple_of(4) && o.checked_add(4)? <= self.len).then_some(o)
    }

    /// Write a dword at byte `offset`; `None` if outside the aperture.
    pub fn write32(&mut self, offset: u64, value: u32) -> Option<()> {
        let o = self.offset_ok(offset)?;
        // SAFETY: `o + 4 <= len` and aligned (checked above); the mapping
        // from `map` lives as long as pcid's handle, i.e. the process.
        unsafe {
            self.base
                .as_ptr()
                .add(o)
                .cast::<u32>()
                .write_volatile(value)
        };
        Some(())
    }

    /// Read a dword at byte `offset`; `None` if outside the aperture.
    pub fn read32(&self, offset: u64) -> Option<u32> {
        let o = self.offset_ok(offset)?;
        // SAFETY: as in `write32`.
        Some(unsafe { self.base.as_ptr().add(o).cast::<u32>().read_volatile() })
    }
}

/// Drain write-combining buffers before reading back or handing memory to
/// the GPU (`mfence` on x86).
pub fn wc_flush() {
    fence(Ordering::SeqCst);
}

fn page_base(page: u64) -> u64 {
    page * PAGE_SIZE
}

fn write_pass(vram: &mut Vram, pass: usize, pages: &[u64]) -> Result<(), String> {
    for &page in pages {
        for word in 0..WORDS_PER_PAGE {
            let off = page_base(page) + (word as u64) * 4;
            vram.write32(off, pattern_word(pass, page, word))
                .ok_or_else(|| format!("page {page:#x} outside BAR0"))?;
        }
    }
    Ok(())
}

fn check_pass(vram: &Vram, pass: usize, pages: &[u64]) -> Result<(), String> {
    let mut words = vec![0u32; WORDS_PER_PAGE];
    for &page in pages {
        for (word, slot) in words.iter_mut().enumerate() {
            let off = page_base(page) + (word as u64) * 4;
            *slot = vram
                .read32(off)
                .ok_or_else(|| format!("page {page:#x} outside BAR0"))?;
        }
        if let Some(m) = first_mismatch(pass, page, &words) {
            return Err(format!(
                "pattern {pass}: VRAM offset {:#x} wrote {:#010x}, read {:#010x}",
                page_base(m.page) + (m.word as u64) * 4,
                m.expected,
                m.found
            ));
        }
    }
    Ok(())
}

/// Every pattern over every probe page: write all, flush, read all back.
pub fn test(vram: &mut Vram, pages: &[u64]) -> Result<(), String> {
    if pages.is_empty() {
        return Err("no free VRAM page to test".into());
    }
    for pass in 0..PATTERNS {
        write_pass(vram, pass, pages)?;
        wc_flush();
        check_pass(vram, pass, pages)?;
    }
    Ok(())
}

/// Zero `bytes` at `offset`, then check the first dword of every page.
pub fn clear(vram: &mut Vram, offset: u64, bytes: u64) -> Result<(), String> {
    let outside = || format!("{offset:#x}+{bytes:#x} is outside BAR0");
    let end = offset.checked_add(bytes).ok_or_else(outside)?;
    for off in (offset..end).step_by(4) {
        vram.write32(off, 0).ok_or_else(outside)?;
    }
    wc_flush();
    for off in (offset..end).step_by(PAGE_SIZE as usize) {
        match vram.read32(off) {
            Some(0) => {}
            Some(v) => return Err(format!("offset {off:#x} reads {v:#010x} after clearing")),
            None => return Err(outside()),
        }
    }
    Ok(())
}
