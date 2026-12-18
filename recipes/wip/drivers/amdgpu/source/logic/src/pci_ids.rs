//! PCI IDs of the GPUs this driver supports.
//!
//! The SI list is the `CHIP_{TAHITI,PITCAIRN,VERDE,OLAND,HAINAN}` part of
//! `pciidlist` in Linux drivers/gpu/drm/amd/amdgpu/amdgpu_drv.c (MIT). PCI IDs
//! are facts, not expression; the table is regenerated, not copied code.

/// AMD's PCI vendor ID.
pub const AMD_VENDOR_ID: u16 = 0x1002;

/// AMD GPU family (one per amdgpu "asic family" the driver implements).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsicFamily {
    /// Southern Islands, GCN 1.0 / GFX6.
    SouthernIslands,
}

/// SI chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    /// Tahiti.
    Tahiti,
    /// Pitcairn (the Mac Pro 2013 FirePro D300).
    Pitcairn,
    /// Cape Verde.
    Verde,
    /// Oland.
    Oland,
    /// Hainan (no display engine).
    Hainan,
}

impl Chip {
    /// The family.
    pub fn family(self) -> AsicFamily {
        AsicFamily::SouthernIslands
    }

    /// Firmware file prefix, e.g. `amdgpu/pitcairn_pfp.bin`.
    pub fn firmware_name(self) -> &'static str {
        match self {
            Self::Tahiti => "tahiti",
            Self::Pitcairn => "pitcairn",
            Self::Verde => "verde",
            Self::Oland => "oland",
            Self::Hainan => "hainan",
        }
    }

    /// Whether the chip has a display engine (DCE 6.x).
    pub fn has_display(self) -> bool {
        self != Self::Hainan
    }
}

/// A matched device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsicInfo {
    /// The chip.
    pub chip: Chip,
    /// AMD_IS_MOBILITY.
    pub mobility: bool,
}

/// Look up a PCI vendor/device pair.
pub fn lookup(vendor: u16, device: u16) -> Option<AsicInfo> {
    if vendor != AMD_VENDOR_ID {
        return None;
    }
    SI_DEVICE_IDS
        .iter()
        .find(|e| e.0 == device)
        .map(|&(_, chip, mobility)| AsicInfo { chip, mobility })
}

/// (device id, chip, mobility), vendor 0x1002.
#[rustfmt::skip]
pub const SI_DEVICE_IDS: &[(u16, Chip, bool)] = &[
    (0x6780, Chip::Tahiti, false),
    (0x6784, Chip::Tahiti, false),
    (0x6788, Chip::Tahiti, false),
    (0x678A, Chip::Tahiti, false),
    (0x6790, Chip::Tahiti, false),
    (0x6791, Chip::Tahiti, false),
    (0x6792, Chip::Tahiti, false),
    (0x6798, Chip::Tahiti, false),
    (0x6799, Chip::Tahiti, false),
    (0x679A, Chip::Tahiti, false),
    (0x679B, Chip::Tahiti, false),
    (0x679E, Chip::Tahiti, false),
    (0x679F, Chip::Tahiti, false),
    (0x6800, Chip::Pitcairn, true),
    (0x6801, Chip::Pitcairn, true),
    (0x6802, Chip::Pitcairn, true),
    (0x6806, Chip::Pitcairn, false),
    (0x6808, Chip::Pitcairn, false),
    (0x6809, Chip::Pitcairn, false),
    (0x6810, Chip::Pitcairn, false),
    (0x6811, Chip::Pitcairn, false),
    (0x6816, Chip::Pitcairn, false),
    (0x6817, Chip::Pitcairn, false),
    (0x6818, Chip::Pitcairn, false),
    (0x6819, Chip::Pitcairn, false),
    (0x6600, Chip::Oland, true),
    (0x6601, Chip::Oland, true),
    (0x6602, Chip::Oland, true),
    (0x6603, Chip::Oland, true),
    (0x6604, Chip::Oland, true),
    (0x6605, Chip::Oland, true),
    (0x6606, Chip::Oland, true),
    (0x6607, Chip::Oland, true),
    (0x6608, Chip::Oland, false),
    (0x6610, Chip::Oland, false),
    (0x6611, Chip::Oland, false),
    (0x6613, Chip::Oland, false),
    (0x6617, Chip::Oland, true),
    (0x6620, Chip::Oland, true),
    (0x6621, Chip::Oland, true),
    (0x6623, Chip::Oland, true),
    (0x6631, Chip::Oland, false),
    (0x6820, Chip::Verde, true),
    (0x6821, Chip::Verde, true),
    (0x6822, Chip::Verde, true),
    (0x6823, Chip::Verde, true),
    (0x6824, Chip::Verde, true),
    (0x6825, Chip::Verde, true),
    (0x6826, Chip::Verde, true),
    (0x6827, Chip::Verde, true),
    (0x6828, Chip::Verde, false),
    (0x6829, Chip::Verde, false),
    (0x682A, Chip::Verde, true),
    (0x682B, Chip::Verde, true),
    (0x682C, Chip::Verde, false),
    (0x682D, Chip::Verde, true),
    (0x682F, Chip::Verde, true),
    (0x6830, Chip::Verde, true),
    (0x6831, Chip::Verde, true),
    (0x6835, Chip::Verde, false),
    (0x6837, Chip::Verde, false),
    (0x6838, Chip::Verde, false),
    (0x6839, Chip::Verde, false),
    (0x683B, Chip::Verde, false),
    (0x683D, Chip::Verde, false),
    (0x683F, Chip::Verde, false),
    (0x6660, Chip::Hainan, true),
    (0x6663, Chip::Hainan, true),
    (0x6664, Chip::Hainan, true),
    (0x6665, Chip::Hainan, true),
    (0x6667, Chip::Hainan, true),
    (0x666F, Chip::Hainan, true),
];
