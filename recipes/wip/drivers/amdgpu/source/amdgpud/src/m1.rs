//! Milestone M1a: the display probe. Read-only towards the monitor: list
//! the VBIOS display paths (Object_Header), then for each DisplayPort
//! connector sense its HPD pin and, if a sink is there, read its DPCD
//! capabilities and EDID over the AUX channel (the VBIOS
//! ProcessAuxChannelTransaction table) and pick a mode and link config.
//! No CRTC, encoder or PLL is touched. Ends with one line
//! `amdgpud: M1a RESULT: PASS|FAIL|NONE (...)`.
//!
//! A probe, not a gate: whatever the result, amdgpud carries on with M2
//! unless `/etc/amdgpud/stop-after` reads `M1a` (the display test image),
//! so a test on the host's display GPU does not reprogram its memory
//! controller.
use std::time::Duration;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::display::dp::atom_aux::{AtomAux, HPD_NONE};
use amdgpu_logic::display::dp::aux::{request, AuxChannel, AuxMsg};
use amdgpu_logic::display::dp::dpcd::{link_config, LinkConfig, ReceiverCaps};
use amdgpu_logic::display::dp::probe::{probe_sink, SinkProbe};
use amdgpu_logic::display::edid::Edid;
use amdgpu_logic::display::hpd::{hpd_enable_write, hpd_regs, hpd_sense};
use amdgpu_logic::display::limits::ModeLimits;
use amdgpu_logic::display::mode::Mode;
use amdgpu_logic::display::vbios::{display_clocks, display_paths, ConnectorType, DisplayPath};

use crate::mmio::Mmio;

/// The file that makes amdgpud stop after a milestone.
pub const STOP_AFTER: &str = "/etc/amdgpud/stop-after";
/// HPD connection timer is 2.5 ms by default: give the pin time to settle.
const HPD_SETTLE: Duration = Duration::from_millis(20);

/// A DP sink M1a read, with what M1b needs to light it.
pub struct Found {
    /// Its VBIOS display path.
    pub path: DisplayPath,
    /// Its receiver capabilities.
    pub caps: ReceiverCaps,
    /// The mode chosen from its EDID.
    pub mode: Mode,
    /// The link that carries the mode.
    pub link: LinkConfig,
}

/// What happened on one DP connector.
enum Outcome {
    /// HPD says nothing is plugged in.
    Empty,
    /// DPCD and EDID read (and the mode fits a link, if `Some`).
    Read(Option<Box<Found>>),
    /// A sink is there but the probe failed.
    Failed,
}

/// Whether `/etc/amdgpud/stop-after` asks to stop after `milestone`.
pub fn stop_after(milestone: &str) -> bool {
    std::fs::read_to_string(STOP_AFTER).is_ok_and(|s| s.trim() == milestone)
}

/// Run the probe and log the result line; the first sink read whose mode
/// fits its link.
pub fn probe(mmio: &mut Mmio, image: VbiosImage<'_>) -> Option<Found> {
    let paths = match display_paths(&image) {
        Ok(p) => p,
        Err(e) => {
            log::error!("amdgpud: M1a RESULT: FAIL (Object_Header: {e})");
            return None;
        }
    };
    log::info!("amdgpud: M1a connectors: {} display path(s)", paths.len());
    for (i, p) in paths.iter().enumerate() {
        log_path(i, p);
    }
    let max_clock = display_clocks(&image).map_or(0, |c| c.max_pixel_clock);
    let mut interp = Interpreter::new(image);
    let (mut read, mut failed, mut dp) = (0, 0, 0);
    let mut found = None;
    for (i, p) in paths.iter().enumerate() {
        if !matches!(
            p.connector_type,
            ConnectorType::DisplayPort | ConnectorType::Edp
        ) {
            continue;
        }
        dp += 1;
        match probe_dp(mmio, &mut interp, i, p, max_clock) {
            Outcome::Empty => {}
            Outcome::Read(f) => {
                read += 1;
                found = found.or(f);
            }
            Outcome::Failed => failed += 1,
        }
    }
    if failed > 0 {
        log::error!(
            "amdgpud: M1a RESULT: FAIL ({failed} connected DP sink(s) not readable, {read} read, {dp} DP connector(s))"
        );
    } else if read > 0 {
        log::info!(
            "amdgpud: M1a RESULT: PASS ({read} DP sink(s): DPCD and EDID read over AUX, {dp} DP connector(s))"
        );
    } else {
        log::info!("amdgpud: M1a RESULT: NONE (no DP sink connected, {dp} DP connector(s))");
    }
    found.map(|f| *f)
}

fn log_path(i: usize, p: &DisplayPath) {
    let encoders: Vec<String> = p
        .encoders
        .iter()
        .map(|e| format!("{:#06x}(caps {:#x})", e.object_id, e.caps))
        .collect();
    log::info!(
        "amdgpud: M1a path {i}: {:?} connector {:#06x}, device tag {:#06x}, encoders [{}], ddc {}, hpd {}, router {}",
        p.connector_type,
        p.connector_id,
        p.device_tag,
        encoders.join(" "),
        p.ddc.map_or("none".into(), |d| format!(
            "{:#04x}{}",
            d.i2c_id,
            if d.hw_capable { " hw" } else { "" }
        )),
        p.hpd.map_or("none".into(), |h| format!("{}", h.pin + 1)),
        if p.router.is_some() { "yes" } else { "no" },
    );
}

/// Sense the pin, enabling it for the read if it was off; restore it.
fn sense(mmio: &mut Mmio, pin: u8) -> Option<bool> {
    let r = hpd_regs(usize::from(pin))?;
    let control = mmio.rreg(r.control);
    let enabled = hpd_enable_write(usize::from(pin), control, true)?;
    if enabled.value != control {
        mmio.wreg(enabled.reg, enabled.value);
        std::thread::sleep(HPD_SETTLE);
    }
    let status = mmio.rreg(r.int_status);
    log::info!(
        "amdgpud: M1a hpd {}: CONTROL {control:#x}{}, INT_STATUS {status:#x}",
        pin + 1,
        if enabled.value != control {
            " (enabled for the probe)"
        } else {
            ""
        }
    );
    if enabled.value != control {
        mmio.wreg(r.control, control);
    }
    Some(hpd_sense(status))
}

fn probe_dp(
    mmio: &mut Mmio,
    interp: &mut Interpreter<'_>,
    i: usize,
    p: &DisplayPath,
    max_clock_10khz: u32,
) -> Outcome {
    let Some(ddc) = p.ddc else {
        log::warn!("amdgpud: M1a path {i}: DP connector without a DDC/AUX line");
        return Outcome::Failed;
    };
    let pin = p.hpd.map(|h| h.pin);
    let sensed = pin.and_then(|n| sense(mmio, n));
    let mut aux = AtomAux::new(interp, mmio, ddc.i2c_id, pin.unwrap_or(HPD_NONE));
    if sensed == Some(false) {
        // One bare transaction, no retries, to see what AUX says.
        let msg = AuxMsg {
            request: request::NATIVE_READ,
            address: 0,
            size: 1,
        };
        let r = aux.transfer(&msg, &[], &mut [0u8]);
        log::info!("amdgpud: M1a path {i}: no sink (HPD); one AUX read gives {r:?}");
        return Outcome::Empty;
    }
    match aux.sink_type() {
        Ok(t) => log::info!("amdgpud: M1a path {i}: DPEncoderService sink type {t}"),
        Err(e) => log::warn!("amdgpud: M1a path {i}: sink type: {e}"),
    }
    let probe = match probe_sink(&mut aux) {
        Ok(pr) => pr,
        Err(e) => {
            log::error!("amdgpud: M1a path {i}: DPCD read failed: {e}");
            return if sensed == Some(true) {
                Outcome::Failed
            } else {
                Outcome::Empty
            };
        }
    };
    report(i, p, &probe, max_clock_10khz)
}

fn report(i: usize, path: &DisplayPath, pr: &SinkProbe, max_clock_10khz: u32) -> Outcome {
    let c = &pr.caps;
    if !c.present() {
        log::error!("amdgpud: M1a path {i}: DPCD rev 0 (no receiver caps)");
        return Outcome::Failed;
    }
    log::info!(
        "amdgpud: M1a path {i}: DPCD rev {}.{}, max {} kHz x{} lanes, enhanced framing {}, TPS3 {}, down-spread {}, sink count {:?}, OUI {:02x?}, caps {:02x?}",
        c.rev() >> 4,
        c.rev() & 0xF,
        c.max_link_rate_khz(),
        c.max_lanes(),
        c.enhanced_frame(),
        c.tps3(),
        c.downspread(),
        pr.sink_count,
        pr.oui,
        c.raw,
    );
    let block = match &pr.edid {
        Ok(b) => b,
        Err(e) => {
            log::error!("amdgpud: M1a path {i}: EDID over AUX failed: {e}");
            return Outcome::Failed;
        }
    };
    let edid = match Edid::parse(block) {
        Ok(e) => e,
        Err(e) => {
            log::error!("amdgpud: M1a path {i}: EDID does not parse: {e:?}; block {block:02x?}");
            return Outcome::Failed;
        }
    };
    log::info!(
        "amdgpud: M1a path {i}: EDID {} {:04x} \"{}\" v{}.{}, {} extension(s), preferred {:?}",
        String::from_utf8_lossy(&edid.vendor),
        edid.product,
        edid.name.as_deref().unwrap_or("?"),
        edid.version,
        edid.revision,
        edid.extension_count,
        edid.preferred,
    );
    let limits = ModeLimits::dce6(max_clock_10khz, None, false);
    let mode = edid.choose_mode(&limits);
    let Some(link) = link_config(c, mode.clock, 8) else {
        log::warn!(
            "amdgpud: M1a path {i}: mode {}x{} ({} kHz) does not fit the sink's link",
            mode.hdisplay,
            mode.vdisplay,
            mode.clock
        );
        return Outcome::Read(None);
    };
    log::info!(
        "amdgpud: M1a path {i}: mode {}x{}@{} ({} kHz) -> link {} kHz x{} lanes",
        mode.hdisplay,
        mode.vdisplay,
        mode.refresh_hz(),
        mode.clock,
        link.rate_khz,
        link.lanes
    );
    Outcome::Read(Some(Box::new(Found {
        path: path.clone(),
        caps: *c,
        mode,
        link,
    })))
}
