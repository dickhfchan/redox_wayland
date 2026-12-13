//! Register access over the MMIO BAR, and the [`AtomHost`] the ATOM
//! interpreter runs against, and the [`RegIo`] register steps run on. The
//! register `unsafe` of the daemon lives here (VRAM access: `vram.rs`).
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use amdgpu_logic::atom::AtomHost;
use amdgpu_logic::si::{self, reg, RegAccess};
use amdgpu_logic::step::RegIo;

/// The register aperture (SI: BAR 2).
pub struct Mmio {
    base: NonNull<u8>,
    len: usize,
}

impl Mmio {
    /// # Safety
    /// `base` must map `len` bytes of the GPU's register BAR, uncached, for
    /// as long as this value lives, and nothing else may access it.
    pub unsafe fn new(base: NonNull<u8>, len: usize) -> Self {
        Self { base, len }
    }

    fn read_at(&self, offset: usize) -> u32 {
        debug_assert!(offset.is_multiple_of(4) && offset + 4 <= self.len);
        // SAFETY: `si::reg_access` only yields offsets with offset + 4 <= len,
        // dword aligned; the mapping is valid per `new`'s contract.
        unsafe { self.base.as_ptr().add(offset).cast::<u32>().read_volatile() }
    }

    fn write_at(&mut self, offset: usize, value: u32) {
        debug_assert!(offset.is_multiple_of(4) && offset + 4 <= self.len);
        // SAFETY: as in `read_at`.
        unsafe {
            self.base
                .as_ptr()
                .add(offset)
                .cast::<u32>()
                .write_volatile(value)
        }
    }

    fn direct(reg: u32) -> usize {
        // PCIE_INDEX/DATA are always inside the BAR.
        reg as usize * 4
    }

    /// `RREG32` (amdgpu_device_rreg + si_pcie_rreg).
    pub fn rreg(&mut self, r: u32) -> u32 {
        match si::reg_access(r, self.len) {
            RegAccess::Direct { offset } => self.read_at(offset),
            RegAccess::PcieIndirect { address } => {
                self.write_at(Self::direct(reg::PCIE_INDEX), address);
                let _ = self.read_at(Self::direct(reg::PCIE_INDEX));
                self.read_at(Self::direct(reg::PCIE_DATA))
            }
        }
    }

    /// `WREG32` (amdgpu_device_wreg + si_pcie_wreg).
    pub fn wreg(&mut self, r: u32, value: u32) {
        match si::reg_access(r, self.len) {
            RegAccess::Direct { offset } => self.write_at(offset, value),
            RegAccess::PcieIndirect { address } => {
                self.write_at(Self::direct(reg::PCIE_INDEX), address);
                let _ = self.read_at(Self::direct(reg::PCIE_INDEX));
                self.write_at(Self::direct(reg::PCIE_DATA), value);
                let _ = self.read_at(Self::direct(reg::PCIE_DATA));
            }
        }
    }
}

/// Spin for short delays (ATOM polls with microsecond waits), sleep for long.
fn delay(us: u32) {
    let d = Duration::from_micros(u64::from(us));
    if us >= 1000 {
        std::thread::sleep(d);
    } else {
        let start = Instant::now();
        while start.elapsed() < d {
            std::hint::spin_loop();
        }
    }
}

/// amdgpu's `cail_*` callbacks: MM registers only; PLL/MC stay no-ops.
impl AtomHost for Mmio {
    fn reg_read(&mut self, reg: u32) -> u32 {
        self.rreg(reg)
    }

    fn reg_write(&mut self, reg: u32, value: u32) {
        self.wreg(reg, value);
    }

    fn udelay(&mut self, us: u32) {
        delay(us);
    }
}

/// The executor of amdgpu-logic's register steps.
impl RegIo for Mmio {
    fn rreg(&mut self, reg: u32) -> u32 {
        Mmio::rreg(self, reg)
    }

    fn wreg(&mut self, reg: u32, value: u32) {
        Mmio::wreg(self, reg, value);
    }

    fn udelay(&mut self, us: u32) {
        delay(us);
    }
}
