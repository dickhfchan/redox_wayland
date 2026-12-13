//! SI GPUVM (M2): PTE/PDE encoding, the two-level page-table geometry, a
//! builder for the entry writes of a mapping, and a decoding walk.
mod layout;
mod pt;
pub mod pte;
pub mod space;

pub use layout::{walk, Translation, VmLayout, WalkError};
pub use pt::{Backing, Mapping, PageTables, TableWrite};

/// Why a mapping, entry or geometry was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmError {
    /// An address or size is not 4 KiB aligned.
    Misaligned,
    /// A target address does not fit in 40 bits.
    AddressTooHigh,
    /// Flags outside the SI PTE format (or fragment bits from the caller).
    BadFlags,
    /// Zero-sized range.
    ZeroSize,
    /// The VA range (or PDE index) is outside the VM.
    OutOfRange,
    /// A page list's length does not match the mapping size.
    BadPageList,
    /// The page table for this PDE index has not been added.
    MissingPageTable(u64),
    /// A page table for this PDE index already exists.
    PageTableExists,
    /// Unsupported VM geometry.
    BadLayout,
}
