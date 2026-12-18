//! A register write, as produced by the pure programming sequences
//! (`gmc::program`, `ih`) for the daemon to replay through MMIO.

/// `WREG32(reg, value)`: `reg` is a dword index, as Linux register macros are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegWrite {
    /// Register (dword index).
    pub reg: u32,
    /// Value to write.
    pub value: u32,
}

impl RegWrite {
    /// Shorthand constructor.
    pub const fn new(reg: u32, value: u32) -> Self {
        Self { reg, value }
    }
}

/// Bits of a GPU (MC or DMA) address SI can use: 40.
pub const ADDR_BITS: u32 = 40;

/// Whether `addr` fits in the 40-bit address space.
pub(crate) fn fits_40_bits(addr: u64) -> bool {
    addr >> ADDR_BITS == 0
}

/// `addr >> shift` as a register value, if it fits in 32 bits.
pub(crate) fn shifted_u32(addr: u64, shift: u32) -> Option<u32> {
    u32::try_from(addr.checked_shr(shift)?).ok()
}
