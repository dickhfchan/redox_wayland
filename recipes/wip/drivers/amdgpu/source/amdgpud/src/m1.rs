//! Milestone M1a: the display probe. Read-only towards the monitor: list
//! the VBIOS display paths (Object_Header), then for each DisplayPort
//! connector sense its HPD pin and, if a sink is there, read its DPCD
//! capabilities and EDID over the AUX channel (the VBIOS
//! ProcessAuxChannelTransaction table) and pick a mode and link config.
//! First come the `dce_v6_0_hw_init` pieces Linux runs before any AUX:
//! VGA renderer off, transmitter INIT, display engine clock, unless the
//! firmware lit the card (then they are done, and a screen may be on).
//! A sink the VBIOS says is not DisplayPort (HDMI or DVI through an
//! adapter) is read over DDC instead (`m1_ddc`).
//! No CRTC is touched. Ends with one line
//! `amdgpud: M1a RESULT: PASS|FAIL|NONE (...)`.
//!
//! A probe, not a gate: whatever the result, amdgpud carries on with M2
//! unless `/etc/amdgpud/stop-after` reads `M1a` (the display test image),
//! so a test on the host's display GPU does not reprogram its memory
//! controller.
use std::time::Duration;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::display::dp::atom_aux::{status_names, AtomAux, HPD_NONE};
use amdgpu_logic::display::dp::aux::{request, AuxChannel, AuxMsg};
use amdgpu_logic::display::dp::dpcd::link_config;
use amdgpu_logic::display::dp::probe::{probe_sink, SinkProbe};
use amdgpu_logic::display::edid::Edid;
use amdgpu_logic::display::hpd::{hpd_enable_write, hpd_regs, hpd_sense};
use amdgpu_logic::display::kms::sink_modes;
use amdgpu_logic::display::limits::ModeLimits;
use amdgpu_logic::display::mode::Mode;
use amdgpu_logic::display::modeset::atom_hw::AtomDisplayHw;
use amdgpu_logic::display::modeset::init::{
    set_display_clock, transmitter_init, vga_render_off, InitOutput,
};
use amdgpu_logic::display::modeset::seq::{pick_dig, Output};
use amdgpu_logic::display::vbios::{
    display_clocks, display_paths, ConnectorType, DisplayClocks, DisplayPath,
};

use crate::m1_ddc;
use crate::mmio::Mmio;

/// The file that makes amdgpud stop after a milestone.
pub const STOP_AFTER: &str = "/etc/amdgpud/stop-after";
/// HPD connection timer is 2.5 ms by default: give the pin time to settle.
const HPD_SETTLE: Duration = Duration::from_millis(20);

/// A sink M1a read, with what M1b needs to light it.
pub struct Found {
    /// Its VBIOS display path and that path's index.
    pub path: DisplayPath,
    pub index: usize,
    /// The mode chosen from its EDID.
    pub mode: Mode,
    /// Every mode it can be driven with, `mode` first.
    pub modes: Vec<Mode>,
    /// Its EDID, every block (empty if not all were read).
    pub edid: Vec<u8>,
    /// DisplayPort (receiver capabilities and the link that carries the
    /// mode) or TMDS.
    pub output: Output,
}

/// What happened on one DP connector.
enum Outcome {
    /// HPD says nothing is plugged in.
    Empty,
    /// DPCD and EDID read (and the mode fits a link, if `Some`).
    Read(Option<Box<Found>>),
    /// An HDMI/DVI sink's EDID read over DDC.
    ReadDdc(Box<Found>),
    /// A sink is there but the probe failed.
    Failed,
}

/// Whether `/etc/amdgpud/stop-after` asks to stop after `milestone`.
pub fn stop_after(milestone: &str) -> bool {
    std::fs::read_to_string(STOP_AFTER).is_ok_and(|s| s.trim() == milestone)
}

/// Run the probe and log the result line; the sinks read whose mode fits
/// their link, in path order. `init`: run the display hardware init first.
pub fn probe(mmio: &mut Mmio, image: VbiosImage<'_>, init: bool) -> Vec<Found> {
    let paths = match display_paths(&image) {
        Ok(p) => p,
        Err(e) => {
            log::error!("amdgpud: M1a RESULT: FAIL (Object_Header: {e})");
            return Vec::new();
        }
    };
    log::info!("amdgpud: M1a connectors: {} display path(s)", paths.len());
    for (i, p) in paths.iter().enumerate() {
        log_path(i, p);
    }
    let clocks = display_clocks(&image)
        .map_err(|e| log::warn!("amdgpud: M1a FirmwareInfo: {e}"))
        .ok();
    let max_clock = clocks.as_ref().map_or(0, |c| c.max_pixel_clock);
    let mut interp = Interpreter::new(image);
    if init {
        init_display(mmio, image, &mut interp, &paths, clocks.as_ref());
    } else {
        log::info!("amdgpud: M1a display init skipped: the firmware posted this card");
    }
    let (mut read, mut ddc, mut failed, mut dp) = (0, 0, 0, 0);
    let mut found = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        if !is_dp(p) {
            continue;
        }
        dp += 1;
        match probe_dp(mmio, &mut interp, i, p, max_clock) {
            Outcome::Empty => {}
            Outcome::Read(f) => {
                read += 1;
                found.extend(f.map(|f| *f));
            }
            Outcome::ReadDdc(f) => {
                ddc += 1;
                found.push(*f);
            }
            Outcome::Failed => failed += 1,
        }
    }
    if failed > 0 {
        log::error!(
            "amdgpud: M1a RESULT: FAIL ({failed} connected sink(s) not readable, {read} read over AUX, {ddc} over DDC, {dp} DP connector(s))"
        );
    } else if read + ddc > 0 {
        log::info!(
            "amdgpud: M1a RESULT: PASS ({read} DP sink(s) read over AUX (DPCD and EDID), {ddc} HDMI/DVI sink(s) read over DDC (EDID), {dp} DP connector(s))"
        );
    } else {
        log::info!("amdgpud: M1a RESULT: NONE (no sink connected, {dp} DP connector(s))");
    }
    found
}

/// Probe display path `index` again (a monitor plugged in while serving).
pub fn probe_one(mmio: &mut Mmio, image: VbiosImage<'_>, index: usize) -> Option<Found> {
    let paths = display_paths(&image).ok()?;
    let path = paths.get(index)?;
    let max_clock = display_clocks(&image).map_or(0, |c| c.max_pixel_clock);
    let mut interp = Interpreter::new(image);
    match probe_dp(mmio, &mut interp, index, path, max_clock) {
        Outcome::Read(f) => f.map(|f| *f),
        Outcome::ReadDdc(f) => Some(*f),
        Outcome::Empty | Outcome::Failed => None,
    }
}

pub(crate) fn is_dp(p: &DisplayPath) -> bool {
    matches!(
        p.connector_type,
        ConnectorType::DisplayPort | ConnectorType::Edp
    )
}

/// VGA renderer off, INIT for every DP output's transmitter, display
/// engine clock. A failed step is logged and the probe goes on.
fn init_display<'a>(
    mmio: &mut Mmio,
    image: VbiosImage<'a>,
    interp: &mut Interpreter<'a>,
    paths: &[DisplayPath],
    clocks: Option<&DisplayClocks>,
) {
    // No AUX here, so no channel or HPD pin.
    let mut hw = AtomDisplayHw::new(image, interp, mmio, 0, HPD_NONE);
    vga_render_off(&mut hw);
    for (i, p) in paths.iter().enumerate().filter(|(_, p)| is_dp(p)) {
        let ids = p.encoders.iter().map(|e| e.object_id);
        for id in ids.filter(|&id| pick_dig(id).is_some()) {
            let out = InitOutput {
                encoder_object_id: id,
                connector_object_id: p.connector_object_id(),
                hpd: p.hpd.map(|h| h.pin),
                dp_extclk: clocks.is_some_and(|c| c.dp_extclk != 0),
            };
            match transmitter_init(&mut hw, &out) {
                Ok(()) => log::info!("amdgpud: M1a path {i}: transmitter {id:#06x} INIT done"),
                Err(e) => log::error!("amdgpud: M1a path {i}: transmitter {id:#06x} INIT: {e}"),
            }
        }
    }
    let Some(clk) = clocks.map(|c| c.default_dispclk) else {
        log::error!("amdgpud: M1a display clock not set: no FirmwareInfo");
        return;
    };
    match set_display_clock(&mut hw, clk) {
        Ok(()) => log::info!("amdgpud: M1a display clock set to {} MHz", clk / 100),
        Err(e) => log::error!("amdgpud: M1a display clock: {e}"),
    }
}

/// The raw registers of each distinct AUX failure.
fn log_failures(i: usize, aux: &AtomAux<'_, '_, Mmio>) {
    for f in aux.failures() {
        log::warn!(
            "amdgpud: M1a path {i}: {}x {}: SW_STATUS {:#010x} [{}], CONTROL {:#x}, SW_CONTROL {:#x}, pad {:#x}",
            f.count,
            f.error,
            f.sw_status,
            status_names(f.sw_status).join(" "),
            f.control,
            f.sw_control,
            f.pad
        );
    }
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
        log_failures(i, &aux);
        return Outcome::Empty;
    }
    match aux.sink_type() {
        Ok(t) if !m1_ddc::is_dp_sink(t) => {
            return match m1_ddc::probe(mmio, i, &ddc, t, max_clock_10khz) {
                Some(s) => match s.modes.first() {
                    Some(&mode) => Outcome::ReadDdc(Box::new(Found {
                        path: p.clone(),
                        index: i,
                        mode,
                        output: Output::Tmds { hdmi: s.hdmi },
                        modes: s.modes,
                        edid: s.edid,
                    })),
                    None => Outcome::Failed,
                },
                None => Outcome::Failed,
            };
        }
        Ok(t) => log::info!("amdgpud: M1a path {i}: DPEncoderService sink type {t}"),
        Err(e) => log::warn!("amdgpud: M1a path {i}: sink type: {e}"),
    }
    let probe = probe_sink(&mut aux);
    log_failures(i, &aux);
    let probe = match probe {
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
    if probe.wake_rounds > 0 {
        log::info!(
            "amdgpud: M1a path {i}: the sink answered after {} failed round(s)",
            probe.wake_rounds
        );
    }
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
    // only the base block is read over AUX: no CEA timings yet
    let mut modes: Vec<Mode> = sink_modes(&edid, &[], &limits)
        .into_iter()
        .filter(|m| *m != mode && link_config(c, m.clock, 8).is_some())
        .collect();
    modes.insert(0, mode);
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
        index: i,
        mode,
        output: Output::Dp { caps: *c, link },
        modes,
        edid: if edid.extension_count == 0 {
            block.to_vec()
        } else {
            Vec::new()
        },
    })))
}
