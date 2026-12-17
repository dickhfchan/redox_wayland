//! The CEA-861 extension block, as far as M1a needs it: is the sink HDMI
//! (it has the HDMI vendor block, as `drm_detect_hdmi_monitor` checks),
//! and how fast a TMDS clock it takes, and the detailed timings it lists. Written from the CEA-861 layout.
use alloc::vec::Vec;

use super::edid_timing::detailed;
use super::mode::Mode;

/// Extension tag of a CEA-861 block.
const CEA_TAG: u8 = 0x02;
/// Data blocks exist from this revision on.
const MIN_REVISION: u8 = 3;
/// Data block tag: vendor specific.
const VENDOR_BLOCK: u8 = 3;
/// The HDMI Licensing OUI 00-0C-03, as stored (little-endian).
const HDMI_OUI: [u8; 3] = [0x03, 0x0C, 0x00];
/// Where the data blocks start.
const DATA_START: usize = 4;
/// Vendor block payload index of Max_TMDS_Clock (5 MHz units).
const MAX_TMDS_INDEX: usize = 6;

/// sizeof a detailed timing descriptor.
const DTD_LEN: usize = 18;

/// The detailed timings after the data blocks of extension block `ext`
/// (none if it is not a CEA block).
pub fn detailed_modes(ext: &[u8]) -> Vec<Mode> {
    let cea = ext.first() == Some(&CEA_TAG);
    let start = ext.get(2).map_or(0, |&d| usize::from(d));
    // The last byte is the checksum.
    let Some(area) = ext.get(start..ext.len().saturating_sub(1)) else {
        return Vec::new();
    };
    if !cea || start < DATA_START {
        return Vec::new();
    }
    area.chunks_exact(DTD_LEN)
        .take_while(|d| d.get(..2) != Some(&[0, 0][..]))
        .filter_map(detailed)
        .collect()
}

/// What the HDMI vendor block says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HdmiInfo {
    /// Highest TMDS clock (kHz), if the block gives one.
    pub max_tmds_khz: Option<u32>,
}

/// The HDMI vendor block of extension block `ext`; `None` if `ext` is not
/// a CEA block or has none (a DVI sink).
pub fn hdmi_info(ext: &[u8]) -> Option<HdmiInfo> {
    if *ext.first()? != CEA_TAG || *ext.get(1)? < MIN_REVISION {
        return None;
    }
    let end = usize::from(*ext.get(2)?).min(ext.len());
    let mut at = DATA_START;
    while at < end {
        let head = *ext.get(at)?;
        let len = usize::from(head & 0x1F);
        let payload = ext.get(at + 1..at + 1 + len)?;
        if head >> 5 == VENDOR_BLOCK && payload.get(..3) == Some(&HDMI_OUI[..]) {
            let clock = payload.get(MAX_TMDS_INDEX).copied().filter(|&c| c != 0);
            return Some(HdmiInfo {
                max_tmds_khz: clock.map(|c| u32::from(c) * 5000),
            });
        }
        at += 1 + len;
    }
    None
}
