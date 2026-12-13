//! Is the address in a PCI expansion ROM BAR one the firmware assigned?
//!
//! Firmware need not leave the ROM BAR usable after boot. EDK2 (OVMF, and
//! so every QEMU VM) turns an option ROM off by writing 0xFFFFFFFE to the
//! BAR, which then reads back as its size mask: at 64 KiB that is
//! 0xFFFF0000, the top of the firmware flash. Turning decoding on there
//! reads firmware code, not the GPU ROM. Linux catches this when the ROM
//! resource fails to claim; we have no resource tree, so reject addresses
//! that cannot be an assignment.

/// Start of the x86 system region below 4 GiB (IOAPIC, HPET, LAPIC,
/// firmware flash). The PCI MMIO32 window ends below it.
pub const SYSTEM_REGION: u32 = 0xFEC0_0000;

/// Why a ROM BAR address is not usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unassigned {
    /// The BAR holds no address.
    Zero,
    /// The BAR holds its own size mask (EDK2's "ROM off" pattern).
    SizeMask,
    /// The window reaches into the system region.
    SystemRegion,
    /// The size is not a power of two of at least 2 KiB.
    BadSize,
    /// The address is not aligned to the size.
    Misaligned,
}

/// Check the ROM BAR address `addr` (enable bit cleared) of a `size`-byte ROM.
pub fn assigned(addr: u32, size: u32) -> Result<(), Unassigned> {
    if !size.is_power_of_two() || size < 0x800 {
        return Err(Unassigned::BadSize);
    }
    if addr == 0 {
        return Err(Unassigned::Zero);
    }
    if addr == !(size - 1) {
        return Err(Unassigned::SizeMask);
    }
    if addr & (size - 1) != 0 {
        return Err(Unassigned::Misaligned);
    }
    if u64::from(addr) + u64::from(size) > u64::from(SYSTEM_REGION) {
        return Err(Unassigned::SystemRegion);
    }
    Ok(())
}
