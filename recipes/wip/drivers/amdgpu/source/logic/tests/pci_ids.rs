//! PCI ID matching for Southern Islands (GFX6) parts (M0).
use amdgpu_logic::pci_ids::{lookup, AsicFamily, Chip, SI_DEVICE_IDS};

#[test]
fn mac_pro_d300_is_pitcairn() {
    let info = lookup(0x1002, 0x6810).expect("FirePro D300");
    assert_eq!(info.chip, Chip::Pitcairn);
    assert_eq!(info.chip.family(), AsicFamily::SouthernIslands);
    assert!(!info.mobility);
    assert_eq!(info.chip.firmware_name(), "pitcairn");
}

#[test]
fn matches_each_si_chip() {
    assert_eq!(lookup(0x1002, 0x6780).unwrap().chip, Chip::Tahiti);
    assert_eq!(lookup(0x1002, 0x683F).unwrap().chip, Chip::Verde);
    assert_eq!(lookup(0x1002, 0x6631).unwrap().chip, Chip::Oland);
    assert_eq!(lookup(0x1002, 0x6660).unwrap().chip, Chip::Hainan);
}

#[test]
fn mobility_flag() {
    assert!(lookup(0x1002, 0x6800).unwrap().mobility);
    assert!(!lookup(0x1002, 0x6808).unwrap().mobility);
}

#[test]
fn rejects_other_vendors_and_unknown_devices() {
    assert!(lookup(0x8086, 0x6810).is_none());
    assert!(lookup(0x1002, 0x67DF).is_none(), "Polaris is not SI");
    assert!(lookup(0x1002, 0xaab0).is_none(), "HDMI audio function");
}

#[test]
fn table_matches_linux_si_list() {
    // amdgpu_drv.c pciidlist: 13 Tahiti, 12 Pitcairn, 24 Verde, 17 Oland, 6 Hainan.
    assert_eq!(SI_DEVICE_IDS.len(), 72);
    let count = |c| SI_DEVICE_IDS.iter().filter(|e| e.1 == c).count();
    assert_eq!(count(Chip::Tahiti), 13);
    assert_eq!(count(Chip::Pitcairn), 12);
    assert_eq!(count(Chip::Verde), 24);
    assert_eq!(count(Chip::Oland), 17);
    assert_eq!(count(Chip::Hainan), 6);
}

#[test]
fn table_has_no_duplicate_ids() {
    let mut ids: Vec<u16> = SI_DEVICE_IDS.iter().map(|e| e.0).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), SI_DEVICE_IDS.len());
}

#[test]
fn hainan_has_no_display() {
    assert!(Chip::Pitcairn.has_display());
    assert!(!Chip::Hainan.has_display());
    assert_eq!(Chip::Hainan.firmware_name(), "hainan");
}
