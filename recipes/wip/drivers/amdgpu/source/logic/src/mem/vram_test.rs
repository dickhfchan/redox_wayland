//! A bounded VRAM test through the CPU-visible aperture (BAR0), run once
//! after the MC is programmed: probe pages spread across the window, only
//! where the allocator has nothing (pre-OS framebuffer, scratch page), four
//! patterns per page. Not from Linux (its `amdgpu_gmc_vram_checking` is an
//! emulation-mode check through the GPU); the daemon writes every probe of
//! a pass before reading any back, so the address pattern also catches
//! pages that alias each other (stuck or crossed address lines).
use alloc::vec::Vec;

use super::request::Extent;

/// Dwords in a 4 KiB page.
pub const WORDS_PER_PAGE: usize = 1024;
/// Number of patterns ([`pattern_word`] passes).
pub const PATTERNS: usize = 4;
/// Mixed into the address pattern so it differs from plain offsets.
const ADDRESS_SALT: u32 = 0xC3A5_5A3C;

/// Up to `points` distinct free pages below `visible_pages`, aimed at
/// evenly spaced targets from page 0 to the last visible page; a target
/// inside used space moves up to the next free page. `free` must be in
/// address order (as [`super::RangeAllocator::free_extents`] returns it).
pub fn probe_pages(free: &[Extent], visible_pages: u64, points: u64) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    if visible_pages == 0 || points == 0 {
        return out;
    }
    let last = visible_pages - 1;
    for i in 0..points {
        let target = if points == 1 {
            0
        } else {
            // i <= points - 1, so this stays <= last; u128 avoids overflow.
            u64::try_from(u128::from(i) * u128::from(last) / u128::from(points - 1)).unwrap_or(last)
        };
        let page = free
            .iter()
            .find(|e| e.end() > target)
            .map(|e| e.start.max(target))
            .filter(|&p| p < visible_pages);
        if let Some(p) = page {
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Dword `word` of page `page` in pass `pass` (taken modulo [`PATTERNS`]):
/// 0x5555_5555, 0xAAAA_AAAA, walking ones, and an address pattern unique
/// to every dword of the window.
pub fn pattern_word(pass: usize, page: u64, word: usize) -> u32 {
    let bit = u32::try_from(word % 32).unwrap_or(0);
    match pass % PATTERNS {
        0 => 0x5555_5555,
        1 => 0xAAAA_AAAA,
        2 => 1 << bit,
        _ => {
            // The low 32 bits of the byte address are unique below 4 GiB.
            let byte = page
                .wrapping_mul(4096)
                .wrapping_add(u64::try_from(word).unwrap_or(0).wrapping_mul(4));
            (byte as u32) ^ ADDRESS_SALT
        }
    }
}

/// The first dword of `words` (read back from `page`) that differs from
/// what pass `pass` wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mismatch {
    /// The page.
    pub page: u64,
    /// Dword index in the page.
    pub word: usize,
    /// What was written.
    pub expected: u32,
    /// What was read.
    pub found: u32,
}

/// Compare a page read back after pass `pass`.
pub fn first_mismatch(pass: usize, page: u64, words: &[u32]) -> Option<Mismatch> {
    words.iter().enumerate().find_map(|(word, &found)| {
        let expected = pattern_word(pass, page, word);
        (found != expected).then_some(Mismatch {
            page,
            word,
            expected,
            found,
        })
    })
}
