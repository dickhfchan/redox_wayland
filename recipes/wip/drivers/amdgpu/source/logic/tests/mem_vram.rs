//! VRAM reservations made before the allocator is used (M2):
//! gmc_v6_0_get_vbios_fb_size, amdgpu_gmc_init_vga_resv_regions and the
//! SR-IOV-only firmware reservation of amdgpu_atombios_allocate_fb_scratch.
use amdgpu_logic::mem::vram::{
    firmware_vram_reservation, stolen_vga_reservations, vbios_fb_size, Reservation,
    VBIOS_VGA_ALLOCATION,
};

const MIB: u64 = 1 << 20;

#[test]
fn vga_mode_reserves_the_fixed_vga_allocation() {
    assert_eq!(VBIOS_VGA_ALLOCATION, 9 * MIB);
    assert_eq!(vbios_fb_size(0x1, 0), 9 * MIB);
}

#[test]
fn otherwise_the_pre_os_viewport_is_reserved() {
    // VIEWPORT_SIZE: height in bits 13:0, width in bits 29:16.
    let viewport = (2560 << 16) | 1440;
    assert_eq!(vbios_fb_size(0, viewport), 2560 * 1440 * 4);
    // Bits outside the fields are ignored.
    assert_eq!(vbios_fb_size(0xFFFF_FFFE, 0xC000_C000 | (8 << 16) | 2), 64);
}

#[test]
fn small_pre_os_buffer_is_one_reservation_at_zero() {
    let r = stolen_vga_reservations(2048 * MIB, 3 * MIB, false, true);
    assert_eq!(
        r,
        vec![Reservation {
            offset: 0,
            size: 3 * MIB
        }]
    );
}

#[test]
fn large_pre_os_buffer_is_split_like_linux() {
    let fb = 2560 * 1440 * 4;
    let r = stolen_vga_reservations(2048 * MIB, fb, false, true);
    assert_eq!(
        r,
        vec![
            Reservation {
                offset: 0,
                size: 9 * MIB
            },
            Reservation {
                offset: 9 * MIB,
                size: fb - 9 * MIB
            },
        ]
    );
}

#[test]
fn keep_stolen_raises_the_reservation_to_the_vga_allocation() {
    let r = stolen_vga_reservations(2048 * MIB, MIB, true, true);
    assert_eq!(
        r,
        vec![Reservation {
            offset: 0,
            size: 9 * MIB
        }]
    );
}

#[test]
fn nothing_is_reserved_without_display_or_when_it_would_eat_vram() {
    assert!(stolen_vga_reservations(2048 * MIB, 3 * MIB, false, false).is_empty());
    assert!(stolen_vga_reservations(16 * MIB, 9 * MIB, false, true).is_empty());
    // A bogus size larger than VRAM must not wrap around.
    assert!(stolen_vga_reservations(16 * MIB, u64::MAX, false, true).is_empty());
    assert!(stolen_vga_reservations(2048 * MIB, 0, false, true).is_empty());
}

#[test]
fn firmware_reservation_only_for_the_sriov_flag() {
    // Plain usage: just sizes the ATOM scratch buffer, no VRAM reservation.
    assert_eq!(firmware_vram_reservation(0x0001_0000, 20, 256 * MIB), None);
    // Flag 2 in bits 31:30: reserve (start & ~flags) KiB.
    let r = firmware_vram_reservation(0x8000_0400, 64, 256 * MIB);
    assert_eq!(
        r,
        Some(Reservation {
            offset: 0x400 << 10,
            size: 64 << 10
        })
    );
    // Dropped when larger than visible VRAM (amdgpu_ttm_init_vram_resv_regions).
    assert_eq!(firmware_vram_reservation(0x8000_0000, 0xFFFF, MIB), None);
    assert_eq!(firmware_vram_reservation(0x8000_0000, 0, MIB), None);
}
