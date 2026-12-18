//! SI register facts used before any IP block runs: MMIO BAR, POST
//! detection, register access path, VRAM size (M0d).
use amdgpu_logic::si::{self, reg, RegAccess};

#[test]
fn si_uses_bar2_for_registers() {
    assert_eq!(si::MMIO_BAR, 2);
    assert_eq!(si::VRAM_BAR, 0);
}

#[test]
fn needs_post_when_config_memsize_is_empty_or_floating() {
    assert!(si::needs_post(0));
    assert!(si::needs_post(0xFFFF_FFFF));
    assert!(!si::needs_post(2048));
    assert_eq!(reg::CONFIG_MEMSIZE, 0x150A);
}

#[test]
fn vram_size_is_config_memsize_in_mib() {
    assert_eq!(si::vram_bytes(2048), 2 << 30);
    assert_eq!(si::vram_bytes(u32::MAX - 1), u64::from(u32::MAX - 1) << 20);
}

#[test]
fn registers_past_the_bar_go_through_pcie_index_data() {
    let bar = 256 * 1024;
    assert_eq!(
        si::reg_access(reg::CONFIG_MEMSIZE, bar),
        RegAccess::Direct { offset: 0x5428 }
    );
    assert_eq!(
        si::reg_access(0xFFFF, bar),
        RegAccess::Direct { offset: 0x3FFFC }
    );
    assert_eq!(
        si::reg_access(0x1_0000, bar),
        RegAccess::PcieIndirect { address: 0x4_0000 }
    );
    assert_eq!(
        si::reg_access(u32::MAX, bar),
        RegAccess::PcieIndirect {
            address: u32::MAX << 2
        }
    );
    assert_eq!(reg::PCIE_INDEX, 0xC);
    assert_eq!(reg::PCIE_DATA, 0xD);
}
