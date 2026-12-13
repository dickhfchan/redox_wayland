//! GMC v6 MC address-space layout and VM sizing (M2), checked against values
//! worked out by hand from gmc_v6_0_vram_gtt_location, amdgpu_gmc_vram_location,
//! amdgpu_gmc_gart_location(LOW), amdgpu_gmc_set_agp_default and
//! amdgpu_vm_adjust_size(64, 9, 1, 40), and against what Linux logs on the
//! Mac Pro (VRAM at MC 0xF400000000, GART 1 GiB at 0, VM 256 GB, 2 levels).
use amdgpu_logic::gmc::{
    fb_location_value, mc_layout, vm_config, vram_base_from_fb_location, LayoutError, McInputs,
    GART_SIZE_DEFAULT, GART_SIZE_PITCAIRN, MC_MASK,
};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

fn mac_pro() -> McInputs {
    McInputs {
        fb_location: 0xF47F_F400,
        vram_bytes: 2048 * MIB,
        aperture_bytes: 256 * MIB,
        gart_bytes: GART_SIZE_PITCAIRN,
    }
}

#[test]
fn vram_base_comes_from_fb_location_low_half() {
    assert_eq!(vram_base_from_fb_location(0xF47F_F400), 0xF4_0000_0000);
    assert_eq!(vram_base_from_fb_location(0x003F_0000), 0);
    assert_eq!(MC_MASK, 0xFF_FFFF_FFFF);
    assert_eq!(GART_SIZE_PITCAIRN, GIB);
    assert_eq!(GART_SIZE_DEFAULT, 256 * MIB);
}

#[test]
fn mac_pro_layout_matches_linux() {
    let l = mc_layout(&mac_pro()).unwrap();
    assert_eq!(l.vram_start, 0xF4_0000_0000);
    assert_eq!(l.vram_end, 0xF4_7FFF_FFFF);
    assert_eq!(l.real_vram_size, 2048 * MIB);
    assert_eq!(l.visible_vram_size, 256 * MIB);
    assert_eq!((l.gart_start, l.gart_end, l.gart_size), (0, GIB - 1, GIB));
    // AGP disabled: start above end.
    assert_eq!(
        (l.agp_start, l.agp_end, l.agp_size),
        (0xFFFF_FFFF_FFFF, 0, 0)
    );
}

#[test]
fn fb_location_round_trips() {
    let l = mc_layout(&mac_pro()).unwrap();
    assert_eq!(fb_location_value(&l), 0xF47F_F400);
}

#[test]
fn vram_at_zero_pushes_gart_to_the_next_4g() {
    let mut i = mac_pro();
    i.fb_location = 0;
    let l = mc_layout(&i).unwrap();
    assert_eq!((l.vram_start, l.vram_end), (0, 0x7FFF_FFFF));
    assert_eq!(l.gart_start, 0x1_0000_0000);
    assert_eq!(l.gart_end, 0x1_3FFF_FFFF);
}

#[test]
fn visible_vram_is_capped_by_real_vram() {
    let mut i = mac_pro();
    i.vram_bytes = 128 * MIB;
    let l = mc_layout(&i).unwrap();
    assert_eq!(l.visible_vram_size, 128 * MIB);
}

#[test]
fn gart_is_limited_to_the_largest_hole() {
    let i = McInputs {
        fb_location: 0x0001,
        vram_bytes: 1020 * GIB,
        aperture_bytes: 256 * MIB,
        gart_bytes: GIB,
    };
    let l = mc_layout(&i).unwrap();
    assert_eq!((l.gart_start, l.gart_size), (0, 16 * MIB));
    assert_eq!(l.gart_end, 16 * MIB - 1);
}

#[test]
fn bad_inputs_are_errors_not_wraparound() {
    let mut i = mac_pro();
    i.vram_bytes = 0;
    assert_eq!(mc_layout(&i).err(), Some(LayoutError::ZeroVram));
    let mut i = mac_pro();
    i.fb_location = 0xFFFF;
    assert_eq!(mc_layout(&i).err(), Some(LayoutError::VramOutsideMc));
    let mut i = mac_pro();
    i.vram_bytes = u64::MAX;
    assert_eq!(mc_layout(&i).err(), Some(LayoutError::VramOutsideMc));
    let mut i = mac_pro();
    i.gart_bytes = 0;
    assert_eq!(mc_layout(&i).err(), Some(LayoutError::BadGartSize));
    let mut i = mac_pro();
    i.gart_bytes = GIB + 1;
    assert_eq!(mc_layout(&i).err(), Some(LayoutError::BadGartSize));
    let i = McInputs {
        fb_location: 0,
        vram_bytes: 1024 * GIB,
        aperture_bytes: 256 * MIB,
        gart_bytes: GIB,
    };
    assert_eq!(mc_layout(&i).err(), Some(LayoutError::GartDoesNotFit));
}

#[test]
fn vm_size_follows_system_ram_times_three() {
    // 64 GiB RAM: 192 -> 256 GB, which is what Linux logs on the Mac Pro.
    let c = vm_config(64 * GIB);
    assert_eq!(c.vm_size_gb, 256);
    assert_eq!(c.max_pfn, 256 << 18);
    assert_eq!(c.num_level, 1, "PD + PT = 2 levels");
    assert_eq!(c.block_size, 10);
    assert_eq!(c.fragment_size, 9);
}

#[test]
fn vm_size_is_clamped_to_64gb_and_1tb() {
    assert_eq!(vm_config(0).vm_size_gb, 64);
    assert_eq!(vm_config(8 * GIB).vm_size_gb, 64);
    assert_eq!(vm_config(22 * GIB).vm_size_gb, 128, "66 rounds up to 128");
    let big = vm_config(1 << 40);
    assert_eq!((big.vm_size_gb, big.max_pfn), (1024, 1 << 28));
    assert_eq!(big.block_size, 10);
    assert_eq!(vm_config(u64::MAX).vm_size_gb, 1024);
}
