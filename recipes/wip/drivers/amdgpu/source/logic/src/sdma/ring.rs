//! One DMA engine's ring: `si_dma_start` and submissions padded as
//! `amdgpu_ring_commit` pads them. MIT, see `super`.
use alloc::vec;
use alloc::vec::Vec;

use super::{instance_reg, packet, regs, SdmaError, ALIGN_DWORDS, INSTANCE_OFFSETS};
use crate::reg::{fits_40_bits, RegWrite};

/// Smallest ring accepted.
const MIN_RING_BYTES: u32 = 1 << 10;
/// Largest ring: the pointers are bits 17:2 (`& 0x3fffc`).
const MAX_RING_BYTES: u32 = 1 << 18;
/// Bits of DMA_RB_RPTR / WPTR and of the rptr writeback.
const PTR_MASK: u32 = 0x3_FFFC;

/// Where the ring and its rptr writeback are, as the GPU sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdmaInit {
    /// Engine 0 or 1.
    pub instance: usize,
    /// Ring MC address, 256-byte aligned.
    pub ring_addr: u64,
    /// rptr writeback MC address, 4-byte aligned.
    pub rptr_addr: u64,
    /// DMA_CNTL as read before the start.
    pub dma_cntl: u32,
}

/// Dwords to write into the ring and the WPTR write that hands them over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    /// (dword index in the ring, value), in order, already wrapped.
    pub entries: Vec<(u32, u32)>,
    /// DMA_RB_WPTR, to write after the entries are visible.
    pub wptr: RegWrite,
}

/// The driver's view of one DMA ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdmaRing {
    instance: usize,
    dwords: u32,
    /// Next dword to write, wrapped.
    wptr: u32,
}

impl SdmaRing {
    /// A ring of `bytes` on engine `instance`.
    pub fn new(instance: usize, bytes: u32) -> Result<Self, SdmaError> {
        if instance >= INSTANCE_OFFSETS.len() {
            return Err(SdmaError::BadInstance);
        }
        if !bytes.is_power_of_two() || !(MIN_RING_BYTES..=MAX_RING_BYTES).contains(&bytes) {
            return Err(SdmaError::BadRingSize);
        }
        Ok(Self {
            instance,
            dwords: bytes / 4,
            wptr: 0,
        })
    }

    fn reg(&self, reg: u32) -> u32 {
        // `new` checked the instance.
        instance_reg(self.instance, reg).unwrap_or(reg)
    }

    /// `si_dma_start` for this engine, with the trap enabled
    /// (`si_dma_set_trap_irq_state`). Resets the driver's wptr.
    pub fn start_writes(&mut self, init: &SdmaInit) -> Result<Vec<RegWrite>, SdmaError> {
        if init.instance != self.instance {
            return Err(SdmaError::BadInstance);
        }
        for addr in [init.ring_addr, init.rptr_addr] {
            if !fits_40_bits(addr) {
                return Err(SdmaError::AddressTooHigh);
            }
        }
        if init.ring_addr & 0xFF != 0 || init.rptr_addr & 3 != 0 {
            return Err(SdmaError::Misaligned);
        }
        self.wptr = 0;
        let size = self.dwords.trailing_zeros() << 1;
        let r = |reg, value| RegWrite::new(self.reg(reg), value);
        Ok(vec![
            r(regs::DMA_SEM_INCOMPLETE_TIMER_CNTL, 0),
            r(regs::DMA_SEM_WAIT_FAIL_TIMER_CNTL, 0),
            r(regs::DMA_RB_CNTL, size),
            r(regs::DMA_RB_RPTR, 0),
            r(regs::DMA_RB_WPTR, 0),
            r(regs::DMA_RB_RPTR_ADDR_LO, init.rptr_addr as u32),
            r(
                regs::DMA_RB_RPTR_ADDR_HI,
                ((init.rptr_addr >> 32) & 0xFF) as u32,
            ),
            r(regs::DMA_RB_BASE, (init.ring_addr >> 8) as u32),
            r(regs::DMA_IB_CNTL, regs::IB_ENABLE | regs::CMD_VMID_FORCE),
            r(
                regs::DMA_CNTL,
                (init.dma_cntl & !regs::CTXEMPTY_INT_ENABLE) | regs::TRAP_ENABLE,
            ),
            r(regs::DMA_RB_WPTR, 0),
            r(
                regs::DMA_RB_CNTL,
                size | regs::RPTR_WRITEBACK_ENABLE | regs::RB_ENABLE,
            ),
        ])
    }

    /// The driver's wptr in bytes, as DMA_RB_WPTR holds it.
    pub fn wptr_bytes(&self) -> u32 {
        self.wptr * 4
    }

    /// The engine's read offset from the rptr writeback or DMA_RB_RPTR.
    pub fn rptr_bytes(raw: u32) -> u32 {
        raw & PTR_MASK
    }

    /// Whether the engine has read everything submitted.
    pub fn is_idle(&self, rptr_bytes: u32) -> bool {
        Self::rptr_bytes(rptr_bytes) / 4 % self.dwords == self.wptr
    }

    /// Place `dwords` at wptr, pad with NOPs to [`ALIGN_DWORDS`] and
    /// advance; `rptr_bytes` is where the engine is reading.
    pub fn submit(&mut self, dwords: &[u32], rptr_bytes: u32) -> Result<Submission, SdmaError> {
        let len = u32::try_from(dwords.len()).map_err(|_| SdmaError::RingFull)?;
        if len == 0 {
            return Err(SdmaError::Empty);
        }
        let padded = len.div_ceil(ALIGN_DWORDS) * ALIGN_DWORDS;
        let rptr = Self::rptr_bytes(rptr_bytes) / 4 % self.dwords;
        // One dword stays free so a full ring is not mistaken for an empty one.
        let free = rptr.wrapping_sub(self.wptr).wrapping_sub(1) & (self.dwords - 1);
        if padded > free {
            return Err(SdmaError::RingFull);
        }
        let values = dwords
            .iter()
            .copied()
            .chain(core::iter::repeat(packet::NOP_DWORD));
        let entries: Vec<(u32, u32)> = (0..padded)
            .zip(values)
            .map(|(i, v)| ((self.wptr + i) & (self.dwords - 1), v))
            .collect();
        self.wptr = (self.wptr + padded) & (self.dwords - 1);
        Ok(Submission {
            entries,
            wptr: RegWrite::new(self.reg(regs::DMA_RB_WPTR), self.wptr_bytes()),
        })
    }
}
