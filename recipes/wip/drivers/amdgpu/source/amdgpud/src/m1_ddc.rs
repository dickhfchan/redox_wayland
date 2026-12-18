//! M1a for a sink that is not DisplayPort: an HDMI or DVI monitor on a
//! DP++ connector through a passive adapter. The VBIOS names the sink
//! type; AUX would only answer NON_AUX_MODE, so the EDID is read over the
//! connector's DDC lines, bit-banged through their GPIO registers.
use amdgpu_logic::display::cea::{detailed_modes, hdmi_info};
use amdgpu_logic::display::ddc::{read_edid, GpioLines};
use amdgpu_logic::display::edid::Edid;
use amdgpu_logic::display::kms::sink_modes;
use amdgpu_logic::display::limits::{ModeLimits, MAX_DVI_SINGLE_LINK_KHZ, MAX_HDMI_KHZ};
use amdgpu_logic::display::mode::Mode;
use amdgpu_logic::display::vbios::I2cBus;

use crate::mmio::Mmio;

/// CONNECTOR_OBJECT_ID_DISPLAYPORT and _eDP: sinks read over AUX.
const DISPLAYPORT: u8 = 19;
const EDP: u8 = 20;
/// Extension blocks read: the CEA block is the first.
const MAX_EXTENSIONS: u8 = 3;

/// Whether DPEncoderService's sink type is one AUX talks to.
pub fn is_dp_sink(sink_type: u8) -> bool {
    matches!(sink_type, DISPLAYPORT | EDP)
}

/// The CONNECTOR_OBJECT_ID_* of an adapter's far end.
fn sink_name(sink_type: u8) -> &'static str {
    match sink_type {
        1..=4 => "DVI",
        5 => "VGA",
        12 | 13 => "HDMI",
        _ => "unknown",
    }
}

/// What the EDID read over DDC says about a sink.
pub struct DdcSink {
    /// The modes it can be driven with, the default first.
    pub modes: Vec<Mode>,
    /// Drive it in HDMI mode (else DVI signalling).
    pub hdmi: bool,
    /// The EDID, every block (empty if some could not be read).
    pub edid: Vec<u8>,
}

/// Read and report the sink's EDID over DDC; `None` if it could not be
/// read.
pub fn probe(
    mmio: &mut Mmio,
    i: usize,
    ddc: &I2cBus,
    sink_type: u8,
    max_clock_10khz: u32,
) -> Option<DdcSink> {
    log::info!(
        "amdgpud: M1a path {i}: not a DisplayPort sink ({} adapter, type {sink_type}): reading EDID over DDC (clock {:#06x} bit {:#x}, data {:#06x} bit {:#x})",
        sink_name(sink_type),
        ddc.y_clk_reg,
        ddc.y_clk_mask,
        ddc.y_data_reg,
        ddc.y_data_mask
    );
    let blocks = {
        let mut lines = GpioLines::acquire(mmio, ddc);
        read_edid(&mut lines, MAX_EXTENSIONS)
    };
    let blocks = match blocks {
        Ok(b) => b,
        Err(e) => {
            log::error!("amdgpud: M1a path {i}: EDID over DDC failed: {e}");
            return None;
        }
    };
    let base = blocks.first()?;
    let edid = match Edid::parse(base) {
        Ok(e) => e,
        Err(e) => {
            log::error!("amdgpud: M1a path {i}: EDID does not parse: {e:?}; block {base:02x?}");
            return None;
        }
    };
    log::info!(
        "amdgpud: M1a path {i}: EDID {} {:04x} \"{}\" v{}.{}, {} of {} extension(s) read, preferred {:?}",
        String::from_utf8_lossy(&edid.vendor),
        edid.product,
        edid.name.as_deref().unwrap_or("?"),
        edid.version,
        edid.revision,
        blocks.len() - 1,
        edid.extension_count,
        edid.preferred,
    );
    let hdmi = blocks.iter().skip(1).find_map(|b| hdmi_info(b));
    let limit = match hdmi {
        Some(h) => h.max_tmds_khz.map_or(MAX_HDMI_KHZ, |m| m.min(MAX_HDMI_KHZ)),
        None => MAX_DVI_SINGLE_LINK_KHZ,
    };
    log::info!(
        "amdgpud: M1a path {i}: {} sink{}, TMDS limit {limit} kHz",
        if hdmi.is_some() { "HDMI" } else { "DVI" },
        hdmi.and_then(|h| h.max_tmds_khz)
            .map_or(String::new(), |m| format!(" (its maximum {m} kHz)")),
    );
    // An HDMI sink is driven in HDMI mode, a DVI sink with DVI signalling.
    let limits = ModeLimits::dce6(max_clock_10khz, Some(limit), false);
    let cea: Vec<Mode> = blocks
        .iter()
        .skip(1)
        .flat_map(|b| detailed_modes(b))
        .collect();
    let modes = sink_modes(&edid, &cea, &limits);
    let mode = *modes.first()?;
    log::info!(
        "amdgpud: M1a path {i}: mode {}x{}@{} ({} kHz) over single-link TMDS, {} mode",
        mode.hdisplay,
        mode.vdisplay,
        mode.refresh_hz(),
        mode.clock,
        if hdmi.is_some() { "HDMI" } else { "DVI" }
    );
    // An EDID that says more blocks follow than were read is no use to a
    // client that parses it.
    let complete = blocks.len() == usize::from(edid.extension_count) + 1;
    Some(DdcSink {
        modes,
        hdmi: hdmi.is_some(),
        edid: if complete {
            blocks.concat()
        } else {
            Vec::new()
        },
    })
}
