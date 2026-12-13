//! Southern Islands facts the daemon needs before any IP block runs.
//!
//! From Linux amdgpu (MIT): `amdgpu_device_init` (register BAR: 2 before
//! Bonaire, 5 after), `amdgpu_device_need_post` + `si_get_config_memsize`
//! (POST detection on pre-CIK parts), `amdgpu_device_rreg`/`si_pcie_rreg`
//! (registers past the BAR), `gmc_v6_0_mc_init` (VRAM size), with register
//! numbers from sid.h and asic_reg/bif/bif_3_0_d.h.

/// PCI BAR holding the register aperture on SI.
pub const MMIO_BAR: u8 = 2;
/// PCI BAR holding the CPU-visible VRAM aperture.
pub const VRAM_BAR: u8 = 0;

/// Register numbers (dword indices, as `RREG32` takes them).
pub mod reg {
    /// mmMM_INDEX.
    pub const MM_INDEX: u32 = 0x0;
    /// mmMM_DATA.
    pub const MM_DATA: u32 = 0x1;
    /// AMDGPU_PCIE_INDEX (sid.h).
    pub const PCIE_INDEX: u32 = 0xC;
    /// AMDGPU_PCIE_DATA (sid.h).
    pub const PCIE_DATA: u32 = 0xD;
    /// mmCONFIG_MEMSIZE: VRAM size in MiB, written by the VBIOS at POST.
    pub const CONFIG_MEMSIZE: u32 = 0x150A;
}

/// Whether the GPU still needs ASIC_Init: on SI (no BIOS scratch check,
/// that is CIK+), Linux posts when CONFIG_MEMSIZE reads 0 or all ones.
pub fn needs_post(config_memsize: u32) -> bool {
    config_memsize == 0 || config_memsize == u32::MAX
}

/// VRAM size from CONFIG_MEMSIZE.
pub fn vram_bytes(config_memsize: u32) -> u64 {
    u64::from(config_memsize) << 20
}

/// How to reach a register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegAccess {
    /// Inside the MMIO BAR, at this byte offset.
    Direct {
        /// Byte offset into the BAR.
        offset: usize,
    },
    /// Past the BAR: write `address` to PCIE_INDEX, then use PCIE_DATA.
    PcieIndirect {
        /// Byte address (register * 4, truncated to 32 bits like Linux).
        address: u32,
    },
}

/// The access path for register `reg` with an MMIO BAR of `mmio_len` bytes.
pub fn reg_access(reg: u32, mmio_len: usize) -> RegAccess {
    let byte = u64::from(reg) * 4;
    match usize::try_from(byte) {
        Ok(offset) if offset.checked_add(4).is_some_and(|end| end <= mmio_len) => {
            RegAccess::Direct { offset }
        }
        _ => RegAccess::PcieIndirect {
            address: reg.wrapping_shl(2),
        },
    }
}
