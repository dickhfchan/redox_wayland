//! A system-memory BO made of scattered chunks: the address of each of its
//! 4 KiB pages, for the VM's page-table entries.
//!
//! The kernel hands out at most 4 MiB of physically contiguous memory, and a
//! window's buffer is larger (33 MiB at 4K). Such BOs used to be placed in
//! CPU-visible VRAM, of which there is 256 MiB: five app windows filled it
//! (VFIO run of 2026-12-20: 255 MiB of it in use, 1058 of 2048 MiB VRAM in
//! all, and every further context failed). Linux builds them from single
//! pages; here from chunks, each contiguous in itself.

use alloc::vec::Vec;

/// The GPU page.
pub const PAGE: u64 = 4096;

/// A BO at or under this size is one contiguous allocation; a larger one
/// is made of chunks.
pub const CONTIGUOUS_MAX: u64 = 4 << 20;

/// One physically contiguous piece of a BO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    /// Offset of the piece in the BO.
    pub offset: u64,
    /// Its physical (bus) address.
    pub phys: u64,
    /// Its bytes.
    pub len: u64,
}

/// Why chunks do not describe a BO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkError {
    /// The BO size, a chunk's offset, address or length is not page-aligned,
    /// or a length is zero.
    Unaligned,
    /// A chunk does not begin where the one before it ended (a gap or an
    /// overlap), or the first is not at offset 0.
    NotInOrder,
    /// The chunks end before the BO does.
    Short,
    /// An address does not fit the 40 bits a PTE holds.
    AddressTooHigh,
}

/// Whether a system-memory BO of `size` bytes is made of chunks.
pub fn is_scattered(size: u64) -> bool {
    size > CONTIGUOUS_MAX
}

/// The address of each page of a BO of `size` bytes made of `chunks`. The
/// last chunk may reach past the BO's end (allocations are rounded up); the
/// pages past it are left out.
pub fn page_addresses(chunks: &[Chunk], size: u64) -> Result<Vec<u64>, ChunkError> {
    if size == 0 || size % PAGE != 0 {
        return Err(ChunkError::Unaligned);
    }
    let mut pages = Vec::with_capacity((size / PAGE) as usize);
    let mut next = 0u64;
    for c in chunks {
        if c.len == 0 || c.len % PAGE != 0 || c.offset % PAGE != 0 || c.phys % PAGE != 0 {
            return Err(ChunkError::Unaligned);
        }
        if c.offset != next {
            return Err(ChunkError::NotInOrder);
        }
        let end = c.phys.checked_add(c.len).ok_or(ChunkError::AddressTooHigh)?;
        if end > 1 << 40 {
            return Err(ChunkError::AddressTooHigh);
        }
        let take = c.len.min(size - next.min(size));
        pages.extend((0..take / PAGE).map(|i| c.phys + i * PAGE));
        next += c.len;
        if next >= size {
            break;
        }
    }
    if next < size {
        return Err(ChunkError::Short);
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const MIB: u64 = 1 << 20;

    #[test]
    fn only_bos_over_the_kernels_contiguous_limit_are_scattered() {
        assert!(!is_scattered(4096));
        assert!(!is_scattered(4 * MIB));
        assert!(is_scattered(4 * MIB + 4096));
        assert!(is_scattered(33_177_600)); // a 4K window's buffer
    }

    #[test]
    fn each_page_gets_its_own_chunks_address() {
        let chunks = [
            Chunk { offset: 0, phys: 0x10_0000, len: 2 * PAGE },
            Chunk { offset: 2 * PAGE, phys: 0x80_0000, len: PAGE },
        ];
        assert_eq!(
            page_addresses(&chunks, 3 * PAGE),
            Ok(vec![0x10_0000, 0x10_1000, 0x80_0000])
        );
    }

    #[test]
    fn a_4k_window_buffer_is_eight_chunks_and_8100_pages() {
        // 33177600 bytes: seven 4 MiB chunks and one rounded up past the end
        let size = 33_177_600u64;
        let chunks: Vec<Chunk> = (0..8)
            .map(|i| Chunk { offset: i * 4 * MIB, phys: 0x1_0000_0000 + i * 64 * MIB, len: 4 * MIB })
            .collect();
        let pages = page_addresses(&chunks, size).unwrap();
        assert_eq!(pages.len() as u64, size / PAGE);
        assert_eq!(pages[0], 0x1_0000_0000);
        assert_eq!(pages[1024], 0x1_0000_0000 + 64 * MIB); // first page of the second chunk
        // the last page is inside the last chunk, not past the BO
        let last = *pages.last().unwrap();
        assert_eq!(last, 0x1_0000_0000 + 7 * 64 * MIB + (size - 7 * 4 * MIB) - PAGE);
    }

    #[test]
    fn the_layout_the_allocator_gives_a_4k_buffer() {
        // Sgl never rounds up: 33177600 = 7 x 4M + 2M + 1M + 512K + 128K + 16K
        let lens = [4 * MIB, 4 * MIB, 4 * MIB, 4 * MIB, 4 * MIB, 4 * MIB, 4 * MIB,
            2 * MIB, MIB, 512 << 10, 128 << 10, 16 << 10];
        let size: u64 = lens.iter().sum();
        assert_eq!(size, 33_177_600);
        let mut offset = 0;
        let chunks: Vec<Chunk> = lens
            .iter()
            .enumerate()
            .map(|(i, &len)| {
                let c = Chunk { offset, phys: 0x2_0000_0000 + i as u64 * 16 * MIB, len };
                offset += len;
                c
            })
            .collect();
        let pages = page_addresses(&chunks, size).unwrap();
        assert_eq!(pages.len() as u64, size / PAGE);
        // each chunk's first page, and the page before it, are where they belong
        for c in &chunks {
            let i = (c.offset / PAGE) as usize;
            assert_eq!(pages[i], c.phys);
            assert_eq!(pages[i + (c.len / PAGE) as usize - 1], c.phys + c.len - PAGE);
        }
    }

    #[test]
    fn chunks_after_the_bos_end_add_no_pages() {
        let chunks = [
            Chunk { offset: 0, phys: 0x10_0000, len: PAGE },
            Chunk { offset: PAGE, phys: 0x20_0000, len: PAGE },
        ];
        assert_eq!(page_addresses(&chunks, PAGE), Ok(vec![0x10_0000]));
    }

    #[test]
    fn a_gap_or_an_overlap_between_chunks_is_refused() {
        let gap = [
            Chunk { offset: 0, phys: 0x10_0000, len: PAGE },
            Chunk { offset: 2 * PAGE, phys: 0x20_0000, len: PAGE },
        ];
        assert_eq!(page_addresses(&gap, 2 * PAGE), Err(ChunkError::NotInOrder));
        let overlap = [
            Chunk { offset: 0, phys: 0x10_0000, len: 2 * PAGE },
            Chunk { offset: PAGE, phys: 0x20_0000, len: PAGE },
        ];
        assert_eq!(page_addresses(&overlap, 3 * PAGE), Err(ChunkError::NotInOrder));
        let late = [Chunk { offset: PAGE, phys: 0x10_0000, len: PAGE }];
        assert_eq!(page_addresses(&late, PAGE), Err(ChunkError::NotInOrder));
    }

    #[test]
    fn chunks_that_end_before_the_bo_are_refused() {
        let chunks = [Chunk { offset: 0, phys: 0x10_0000, len: PAGE }];
        assert_eq!(page_addresses(&chunks, 2 * PAGE), Err(ChunkError::Short));
        assert_eq!(page_addresses(&[], PAGE), Err(ChunkError::Short));
    }

    #[test]
    fn unaligned_pieces_are_refused() {
        let ok = Chunk { offset: 0, phys: 0x10_0000, len: PAGE };
        assert_eq!(page_addresses(&[ok], PAGE + 1), Err(ChunkError::Unaligned));
        assert_eq!(page_addresses(&[ok], 0), Err(ChunkError::Unaligned));
        for bad in [
            Chunk { phys: 0x10_0800, ..ok },
            Chunk { len: PAGE / 2, ..ok },
            Chunk { len: 0, ..ok },
        ] {
            assert_eq!(page_addresses(&[bad], PAGE), Err(ChunkError::Unaligned));
        }
    }

    #[test]
    fn an_address_a_pte_cannot_hold_is_refused() {
        let high = [Chunk { offset: 0, phys: (1 << 40) - PAGE, len: 2 * PAGE }];
        assert_eq!(page_addresses(&high, 2 * PAGE), Err(ChunkError::AddressTooHigh));
        let top = [Chunk { offset: 0, phys: (1 << 40) - PAGE, len: PAGE }];
        assert_eq!(page_addresses(&top, PAGE), Ok(vec![(1 << 40) - PAGE]));
    }
}
