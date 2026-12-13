//! SI interrupt handler (M3): IV decoding, source classification and the
//! IH ring's pointer handling.
mod iv;
mod ring;
pub mod selftest;

pub use iv::{classify, decode_iv, src, CrtcEvent, EopRing, IrqSource, IvEntry, IV_ENTRY_BYTES};
pub use ring::{
    disable_writes, irq_init_writes, regs, IhInit, IhRing, WptrRead, MAX_RING_BYTES, MIN_RING_BYTES,
};

/// AMDGPU_IH_MAX_NUM_IVS: entries handled per pass before re-reading wptr.
pub const MAX_IVS_PER_PASS: usize = 32;

/// Why the IH ring rejected something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IhError {
    /// Ring size is not a power of two in the supported range.
    BadRingSize,
    /// The ring memory slice does not match the ring size.
    BadRingBuffer,
    /// An address is not aligned as its register needs.
    Misaligned,
    /// An address does not fit in 40 bits.
    AddressTooHigh,
}
