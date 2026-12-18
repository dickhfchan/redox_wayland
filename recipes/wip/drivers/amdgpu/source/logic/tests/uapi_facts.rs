//! The register decodes the daemon uses to fill `DeviceFacts`: si.c
//! `si_get_rev_id`, `si_common_early_init` (external_rev_id), `si_get_xclk`;
//! gmc_v6_0.c `gmc_v6_0_mc_init` (vram_width) and
//! `gmc_v6_0_convert_vram_type`. Fields from oss_1_0_sh_mask.h, sid.h and
//! gmc_6_0_sh_mask.h.
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::uapi::{external_rev_id, rev_id_from_straps, si_xclk, vram_type, vram_width};

#[test]
fn rev_id_is_cc_drm_id_straps_31_28() {
    assert_eq!(rev_id_from_straps(0x0000_0000), 0);
    assert_eq!(rev_id_from_straps(0x1fff_ffff), 1);
    assert_eq!(rev_id_from_straps(0xf000_0000), 0xf);
}

#[test]
fn external_rev_per_chip() {
    assert_eq!(external_rev_id(Chip::Tahiti, 0), 1);
    assert_eq!(external_rev_id(Chip::Tahiti, 1), 5);
    assert_eq!(external_rev_id(Chip::Tahiti, 2), 6);
    assert_eq!(external_rev_id(Chip::Pitcairn, 0), 20);
    assert_eq!(external_rev_id(Chip::Pitcairn, 3), 23);
    assert_eq!(external_rev_id(Chip::Verde, 1), 41);
    assert_eq!(external_rev_id(Chip::Oland, 7), 60);
    assert_eq!(external_rev_id(Chip::Hainan, 7), 70);
}

#[test]
fn xclk() {
    // CG_CLKPIN_CNTL_2.MUX_TCLK_TO_XCLK (bit 8): TCLK = PCIE_BUS_CLK / 10.
    assert_eq!(si_xclk(0, 1 << 8, 2700), 1000);
    // CG_CLKPIN_CNTL.XTALIN_DIVIDE (bit 1): reference / 4.
    assert_eq!(si_xclk(1 << 1, 0, 10_000), 2500);
    assert_eq!(si_xclk(0, 0, 2700), 2700);
    // Every other bit set changes nothing.
    assert_eq!(si_xclk(!(1 << 1), !(1 << 8), 2700), 2700);
}

#[test]
fn vram_width_from_ramcfg_and_chmap() {
    // CHANSIZE (bit 8) set: 64-bit channels; bit 11: 16-bit; else 32.
    // MC_SHARED_CHMAP.NOOFCHAN at [15:12].
    assert_eq!(vram_width(1 << 8, 2 << 12), 4 * 64);
    assert_eq!(vram_width(0, 3 << 12), 8 * 32);
    assert_eq!(vram_width(1 << 11 | 1 << 8, 0), 16);
    let chans = [1, 2, 4, 8, 3, 6, 10, 12, 16, 1, 1, 1, 1, 1, 1, 1];
    for (n, want) in chans.iter().enumerate() {
        assert_eq!(vram_width(0, (n as u32) << 12), want * 32, "NOOFCHAN {n}");
    }
}

#[test]
fn vram_type_from_mc_seq_misc0() {
    let mt = |t: u32| vram_type(t << 28 | 0x0123_4567);
    assert_eq!(mt(0x1), 1, "GDDR1");
    assert_eq!(mt(0x2), 2, "DDR2");
    assert_eq!(mt(0x3), 3, "GDDR3");
    assert_eq!(mt(0x4), 4, "GDDR4");
    assert_eq!(mt(0x5), 5, "GDDR5");
    assert_eq!(mt(0xb), 7, "DDR3");
    // HBM (0x6) is not in gmc_v6_0_convert_vram_type: UNKNOWN.
    assert_eq!(mt(0x6), 0);
    assert_eq!(mt(0x0), 0);
}
