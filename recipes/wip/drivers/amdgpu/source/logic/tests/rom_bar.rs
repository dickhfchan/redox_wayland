//! Whether the firmware left a usable address in a PCI expansion ROM BAR.
use amdgpu_logic::rom_bar::{assigned, Unassigned};

const K64: u32 = 64 * 1024;

#[test]
fn accepts_an_address_in_the_mmio32_window() {
    assert_eq!(assigned(0xC000_0000, K64), Ok(()));
    assert_eq!(assigned(0x9000_0000, 128 * 1024), Ok(()));
}

#[test]
fn rejects_zero() {
    assert_eq!(assigned(0, K64), Err(Unassigned::Zero));
}

#[test]
fn rejects_the_size_mask_edk2_leaves_after_disabling_the_rom() {
    // OVMF writes 0xFFFFFFFE to turn the ROM off: the BAR reads back its mask
    assert_eq!(assigned(0xFFFF_0000, K64), Err(Unassigned::SizeMask));
    assert_eq!(assigned(0xFFFE_0000, 128 * 1024), Err(Unassigned::SizeMask));
}

#[test]
fn rejects_the_system_region_below_4g() {
    // IOAPIC, HPET, LAPIC and the firmware flash live above 0xFEC00000
    assert_eq!(assigned(0xFEC0_0000, K64), Err(Unassigned::SystemRegion));
    assert_eq!(assigned(0xFEBF_0000, K64), Ok(()));
    assert_eq!(assigned(0xFEBE_0000, 128 * 1024), Ok(()));
    assert_eq!(
        assigned(0xFEC2_0000, 128 * 1024),
        Err(Unassigned::SystemRegion)
    );
    assert_eq!(assigned(0xFFF0_0000, K64), Err(Unassigned::SystemRegion));
}

#[test]
fn rejects_a_bad_size_or_misalignment() {
    assert_eq!(assigned(0xC000_0000, 0), Err(Unassigned::BadSize));
    assert_eq!(assigned(0xC000_0000, 3000), Err(Unassigned::BadSize));
    assert_eq!(assigned(0xC000_8000, K64), Err(Unassigned::Misaligned));
}
