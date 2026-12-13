//! GART entries for DMA memory: `amdgpu_gart_map` for one physically
//! contiguous run (amdgpu_gart.c, MIT). The GART is VM context 0's flat
//! page table in VRAM: entry `n` maps MC address `gart_start + n * 4 KiB`.
use alloc::vec::Vec;

use crate::reg::fits_40_bits;
use crate::vm::pte::{self, bo_pte_flags, Domain};
use crate::vm::VmError;

/// Bytes per GART page.
pub const GART_PAGE: u64 = 4096;
/// Bytes per GART entry.
pub const PTE_BYTES: u64 = 8;

/// The GART aperture and its table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GartWindow {
    /// First MC address of the aperture.
    pub gart_start: u64,
    /// Size of the table in bytes (8 per page).
    pub table_bytes: u64,
}

/// One table entry to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GartEntry {
    /// Byte offset in the table.
    pub table_offset: u64,
    /// The PTE.
    pub pte: u64,
}

/// A mapped run: where the GPU sees it and the entries to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GartRun {
    /// MC address of the first page.
    pub mc_addr: u64,
    /// One entry per page.
    pub entries: Vec<GartEntry>,
}

/// Why a run cannot be mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GartError {
    /// No pages.
    Empty,
    /// The pages do not fit in the table.
    OutOfRange,
    /// The DMA address is not page aligned.
    Misaligned,
    /// A page lies above 40 bits.
    AddressTooHigh,
    /// Flags outside the PTE flag bits.
    BadFlags,
}

impl From<VmError> for GartError {
    fn from(e: VmError) -> Self {
        match e {
            VmError::Misaligned => Self::Misaligned,
            VmError::AddressTooHigh => Self::AddressTooHigh,
            VmError::BadFlags => Self::BadFlags,
            _ => Self::OutOfRange,
        }
    }
}

/// Flags of driver memory the GPU reads and writes through the GART:
/// cached (snooped) system pages, `amdgpu_ttm_tt_pte_flags` for GTT.
pub fn system_flags() -> u64 {
    bo_pte_flags(Domain::Gtt { cached: true }, false)
}

/// A PTE as the two dwords written to the table (low first).
pub fn pte_dwords(pte: u64) -> [u32; 2] {
    let b = pte.to_le_bytes();
    [
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
    ]
}

/// Map `pages` pages of DMA memory starting at `dma_addr` to GART pages
/// `first_page..`.
pub fn map_contiguous(
    w: GartWindow,
    first_page: u64,
    dma_addr: u64,
    pages: u64,
    flags: u64,
) -> Result<GartRun, GartError> {
    if pages == 0 {
        return Err(GartError::Empty);
    }
    let end = first_page.checked_add(pages).ok_or(GartError::OutOfRange)?;
    if end > w.table_bytes / PTE_BYTES {
        return Err(GartError::OutOfRange);
    }
    let last = (pages - 1)
        .checked_mul(GART_PAGE)
        .and_then(|o| dma_addr.checked_add(o))
        .ok_or(GartError::AddressTooHigh)?;
    if !fits_40_bits(last) {
        return Err(GartError::AddressTooHigh);
    }
    let entries = (0..pages)
        .map(|i| {
            Ok(GartEntry {
                table_offset: (first_page + i) * PTE_BYTES,
                pte: pte::encode_pte(dma_addr + i * GART_PAGE, flags)?,
            })
        })
        .collect::<Result<Vec<_>, VmError>>()?;
    Ok(GartRun {
        mc_addr: w.gart_start + first_page * GART_PAGE,
        entries,
    })
}
