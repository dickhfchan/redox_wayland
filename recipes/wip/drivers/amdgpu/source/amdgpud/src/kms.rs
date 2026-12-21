//! Milestone M1c: the display side of the DRM device. One CRTC with a
//! primary plane, and a connector for each DisplayPort output with what
//! the M1a probe read from it. SETCRTC picks a mode; the modeset itself
//! runs when the first framebuffer arrives on the plane (the sequence
//! needs a surface to scan out). Later framebuffers of the same layout
//! are page flips, which the CRTC takes at vblank.
//!
//! Framebuffers must be BOs in VRAM, linear (dumb buffers) or tiled as
//! radeonsi lays out a scanout surface (M1c2); the cursor plane is in
//! `cursor`, blanking and gamma in `kms_output`, hotplug in `kms_hotplug`.
use std::time::Duration;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::display::dp::atom_aux::HPD_NONE;
use amdgpu_logic::display::dp::dpcd::link_config;
use amdgpu_logic::display::kms::{plane_action, PlaneAction};
use amdgpu_logic::display::mode::Mode;
use amdgpu_logic::display::modeset::atom_hw::AtomDisplayHw;
use amdgpu_logic::display::modeset::seq::{modeset, Output};
use amdgpu_logic::display::regs::{self, CRTC_OFFSETS, VGA_CONTROL};
use amdgpu_logic::display::surface::{
    page_flip_writes, set_base_writes, PixelFormat, SetBaseReads, Surface,
};
use amdgpu_logic::display::tiling::Tiling;
use amdgpu_logic::display::vbios::{display_clocks, display_paths, DisplayClocks};
use amdgpu_logic::uapi::gem_meta::BoMeta;
use driver_graphics::kms::connector::{
    modeinfo_for_size, KmsConnector, KmsConnectorDriver, KmsConnectorStatus,
};
use driver_graphics::kms::framebuffer::KmsFramebuffer;
use driver_graphics::kms::objects::KmsObjectId;
use driver_graphics::kms::objects::KmsObjects;
use driver_graphics::kms::plane::KmsPlaneState;
use driver_graphics::kms::properties::KmsBlob;
use driver_graphics::kms::rc_object::KmsRcObjectRef;
use syscall::{Error, EINVAL, EIO};

use crate::adapter::AmdgpuAdapter;
use crate::cursor;
use crate::info;
use crate::m1::{self, Found};
use crate::m1b::{self, Logged, CRTC, CRTC_STATUS_FRAME_COUNT};
use crate::mmio::Mmio;

/// DRM_MODE_CONNECTOR_DisplayPort.
const CONNECTOR_DISPLAYPORT: u32 = 10;
/// DRM_MODE_TYPE_PREFERRED, DRM_MODE_TYPE_DRIVER.
const TYPE_PREFERRED: u32 = 1 << 3;
const TYPE_DRIVER: u32 = 1 << 6;
/// DRM_FORMAT_XRGB8888 / ARGB8888 (alpha is ignored on the primary plane).
const FOURCC_XR24: u32 = 0x3432_5258;
const FOURCC_AR24: u32 = 0x3432_5241;
/// How long to watch the frame counter after the first modeset.
const FRAME_WAIT: Duration = Duration::from_millis(100);

/// A connector's driver data: its sink in [`Display::sinks`], if any.
#[derive(Debug)]
pub struct Connector {
    pub sink: Option<usize>,
}

impl KmsConnectorDriver for Connector {
    type State = ();
}

/// The display state of the device.
pub struct Display {
    pub(crate) image: VbiosImage<'static>,
    dc: DisplayClocks,
    clocks: info::Clocks,
    /// VBIOS path index of each DisplayPort connector, in connector order.
    pub(crate) ports: Vec<usize>,
    /// The HPD pin of each connector.
    pub(crate) pins: Vec<Option<u8>>,
    /// The KMS object of each connector (set by `init`).
    pub(crate) connectors: Vec<KmsObjectId>,
    /// What the probes read: a monitor keeps its entry when unplugged.
    pub(crate) sinks: Vec<Found>,
    /// The mode SETCRTC asked for and its sink, until a framebuffer comes.
    pending: Option<(Mode, usize)>,
    /// The mode the CRTC runs and its sink.
    pub(crate) running: Option<(Mode, usize)>,
    /// The surface scanned out.
    pub(crate) active: Option<Surface>,
    /// What the cursor plane shows.
    cursor: Option<cursor::Shown>,
    /// Whether a tiled framebuffer was logged yet.
    said_tiled: bool,
    /// Whether the running CRTC is blanked, and how often that was logged.
    pub(crate) blanked: bool,
    pub(crate) blank_logs: u8,
    /// MODE_SETGAMMA's ramp (`None`: identity).
    pub(crate) gamma: Option<Vec<[u16; 3]>>,
}

impl Display {
    /// The display of a card whose probe found `sinks`; `None` (render
    /// only) without a sink or without the VBIOS tables the modeset needs.
    pub fn new(
        image: VbiosImage<'static>,
        sinks: Vec<Found>,
        clocks: info::Clocks,
    ) -> Option<Self> {
        if sinks.is_empty() {
            log::info!("amdgpud: M1c: no monitor found: render only");
            return None;
        }
        let dc = display_clocks(&image)
            .map_err(|e| log::error!("amdgpud: M1c: FirmwareInfo: {e}"))
            .ok()?;
        let paths = display_paths(&image)
            .map_err(|e| log::error!("amdgpud: M1c: Object_Header: {e}"))
            .ok()?;
        let dp = || paths.iter().enumerate().filter(|(_, p)| m1::is_dp(p));
        let ports = dp().map(|(i, _)| i).collect();
        let pins = dp().map(|(_, p)| p.hpd.map(|h| h.pin)).collect();
        Some(Self {
            image,
            dc,
            clocks,
            ports,
            pins,
            connectors: Vec::new(),
            sinks,
            pending: None,
            running: None,
            active: None,
            cursor: None,
            said_tiled: false,
            blanked: false,
            blank_logs: 0,
            gamma: None,
        })
    }

    /// The CRTC, its planes and the connectors.
    pub fn init(&mut self, objects: &mut KmsObjects<AmdgpuAdapter>) {
        let (crtc, _plane) = objects.add_crtc((), (), (), (), Some(((), ())));
        for (n, &path) in self.ports.iter().enumerate() {
            let sink = self.sinks.iter().position(|s| s.index == path);
            let id = objects.add_connector(Connector { sink }, (), &[crtc]);
            self.connectors.push(id);
            let found = sink.and_then(|s| self.sinks.get(s));
            let blob = found
                .filter(|f| !f.edid.is_empty())
                .map(|f| objects.add_blob(f.edid.clone()));
            let Ok(c) = objects.get_connector(id) else {
                continue;
            };
            let mut c = c.lock().unwrap_or_else(|p| p.into_inner());
            c.connector_type = CONNECTOR_DISPLAYPORT;
            c.connector_type_id = n as u32 + 1;
            let Some(f) = found else {
                c.connection = KmsConnectorStatus::Disconnected;
                continue;
            };
            fill_connector(&mut c, f, blob);
            log::info!(
                "amdgpud: M1c connector DP-{}: connected, {} mode(s), preferred {}x{}@{}",
                n + 1,
                f.modes.len(),
                f.mode.hdisplay,
                f.mode.vdisplay,
                f.mode.refresh_hz()
            );
        }
    }

    /// SETCRTC with a mode: remember it for the next framebuffer. The
    /// mode must be one the connector lists.
    pub fn set_mode(&mut self, sink: usize, wanted: &Mode) -> syscall::Result<()> {
        let listed = self
            .sinks
            .get(sink)
            .is_some_and(|f| f.modes.contains(wanted));
        if !listed {
            log::warn!(
                "amdgpud: M1c: mode {}x{} ({} kHz) is not one the connector lists",
                wanted.hdisplay,
                wanted.vdisplay,
                wanted.clock
            );
            return Err(Error::new(EINVAL));
        }
        if self.running != Some((*wanted, sink)) {
            self.pending = Some((*wanted, sink));
        }
        Ok(())
    }

    /// SETCRTC without a mode (a VT with nothing to show, a client
    /// leaving): the output is blanked. `running` keeps saying what the
    /// CRTC does, so the same mode again costs an unblank, not a modeset.
    pub fn clear_mode(&mut self, mmio: &mut Mmio) {
        self.pending = None;
        self.blank(mmio);
    }

    /// Show `fb` on the primary plane.
    pub fn show(
        &mut self,
        mmio: &mut Mmio,
        fb: &KmsFramebuffer<AmdgpuAdapter>,
    ) -> syscall::Result<()> {
        let surface = surface_of(fb)?;
        let crtc = usize::from(CRTC);
        let action = plane_action(self.pending.is_some(), self.active.as_ref(), &surface);
        let writes = match action {
            PlaneAction::Nothing => {
                self.unblank(mmio);
                return Ok(());
            }
            PlaneAction::Modeset => return self.modeset(mmio, surface),
            PlaneAction::Flip => page_flip_writes(crtc, &surface, false),
            PlaneAction::SetBase => {
                let Some((mode, _)) = self.running else {
                    return Err(Error::new(EINVAL));
                };
                let off = CRTC_OFFSETS.get(crtc).copied().unwrap_or(0);
                let reads = SetBaseReads {
                    vga_control: VGA_CONTROL.get(crtc).map_or(0, |&r| mmio.rreg(r)),
                    lut_10bit_bypass: mmio.rreg(regs::GRPH_LUT_10BIT_BYPASS + off),
                };
                let size = (mode.hdisplay, mode.vdisplay);
                set_base_writes(crtc, &surface, (0, 0), size, reads)
            }
        };
        let writes = writes.map_err(|e| {
            log::warn!("amdgpud: M1c: framebuffer {surface:?} refused: {e:?}");
            Error::new(EINVAL)
        })?;
        for w in writes {
            mmio.wreg(w.reg, w.value);
        }
        if !surface.tiling.is_linear() && !self.said_tiled {
            self.said_tiled = true;
            log::info!(
                "amdgpud: M1c2 scanout: tiled framebuffer {}x{} pitch {} at MC {:#x}, GRPH_CONTROL tiling bits {:#010x} ({action:?})",
                surface.width,
                surface.height,
                surface.pitch,
                surface.address,
                surface.tiling.grph_control()
            );
        }
        self.active = Some(surface);
        self.unblank(mmio);
        Ok(())
    }

    /// Put the cursor plane in `state`: an image at a position, or off.
    pub fn set_cursor(
        &mut self,
        mmio: &mut Mmio,
        state: &KmsPlaneState<AmdgpuAdapter>,
    ) -> syscall::Result<()> {
        let wanted = cursor::wanted(state)?;
        if wanted == self.cursor {
            return Ok(());
        }
        cursor::apply(mmio, wanted.as_ref())?;
        if self.cursor.is_none() {
            if let Some((image, pos)) = &wanted {
                log::info!(
                    "amdgpud: M1c2 cursor: {}x{} at MC {:#x} shown at {pos:?}",
                    image.width,
                    image.height,
                    image.address
                );
            }
        }
        self.cursor = wanted;
        Ok(())
    }

    pub(crate) fn modeset(&mut self, mmio: &mut Mmio, surface: Surface) -> syscall::Result<()> {
        let Some((mode, sink)) = self.pending.or(self.running) else {
            log::warn!("amdgpud: M1c: a framebuffer before any mode was set");
            return Err(Error::new(EINVAL));
        };
        let f = self.sinks.get(sink).ok_or(Error::new(EINVAL))?;
        match light(mmio, self.image, f, mode, surface, &self.dc, &self.clocks) {
            Ok(msg) => {
                log::info!("amdgpud: M1c RESULT: PASS ({msg})");
                self.pending = None;
                self.running = Some((mode, sink));
                self.active = Some(surface);
                // the sequence ends unblanked, with the identity ramp
                self.blanked = false;
                if self.gamma.is_some() {
                    self.load_gamma(mmio);
                }
                // dce_v6_0_cursor_reset: the tables leave the cursor off
                if self.cursor.is_some() {
                    cursor::apply(mmio, self.cursor.as_ref())?;
                }
                Ok(())
            }
            Err(msg) => {
                log::error!("amdgpud: M1c RESULT: FAIL ({msg})");
                // The CRTC stopped half-way. The next framebuffer tries again,
                // and setting the mode from before is a full modeset too.
                self.pending = Some((mode, sink));
                self.running = None;
                Err(Error::new(EIO))
            }
        }
    }
}

/// Run the modeset of `f`'s monitor and check that the CRTC counts frames.
fn light(
    mmio: &mut Mmio,
    image: VbiosImage<'static>,
    f: &Found,
    mode: Mode,
    surface: Surface,
    dc: &DisplayClocks,
    clocks: &info::Clocks,
) -> Result<String, String> {
    let output = match f.output {
        Output::Dp { caps, .. } => Output::Dp {
            caps,
            link: link_config(&caps, mode.clock, 8).ok_or("the mode does not fit the DP link")?,
        },
        tmds => tmds,
    };
    let c = m1b::modeset_config(f, mode, output, surface, dc, clocks)?;
    let ddc = f.path.ddc.ok_or("no DDC/AUX line")?;
    log::info!(
        "amdgpud: M1c modeset: {}x{}@{} ({} kHz), framebuffer {}x{} pitch {} at MC {:#x}",
        mode.hdisplay,
        mode.vdisplay,
        mode.refresh_hz(),
        mode.clock,
        surface.width,
        surface.height,
        surface.pitch,
        surface.address
    );
    let mut interp = Interpreter::new(image);
    let hpd = c.hpd.unwrap_or(HPD_NONE);
    let mut hw = Logged(
        AtomDisplayHw::new(image, &mut interp, mmio, ddc.i2c_id, hpd),
        "M1c",
    );
    let r = modeset(&mut hw, &c).map_err(|e| format!("modeset: {e}"))?;
    let reg = CRTC_STATUS_FRAME_COUNT + CRTC_OFFSETS.get(usize::from(CRTC)).copied().unwrap_or(0);
    let f0 = mmio.rreg(reg);
    std::thread::sleep(FRAME_WAIT);
    let f1 = mmio.rreg(reg);
    if f1 == f0 {
        return Err(format!("CRTC {CRTC} frame counter stuck at {f0}"));
    }
    let how = match output {
        Output::Dp { link, .. } => format!("{} DP lane(s) at {} kHz", link.lanes, link.rate_khz),
        Output::Tmds { hdmi } => m1b::tmds_name(hdmi).into(),
    };
    Ok(format!(
        "{}x{}@{} on DIG {} over {how}, frame count {f0} -> {f1}, scanning out a client framebuffer",
        mode.hdisplay,
        mode.vdisplay,
        mode.refresh_hz(),
        r.dig
    ))
}

/// The scanout surface of a framebuffer: a 32-bit BO in VRAM.
fn surface_of(fb: &KmsFramebuffer<AmdgpuAdapter>) -> syscall::Result<Surface> {
    let refuse = |why: &str| {
        log::warn!(
            "amdgpud: M1c: framebuffer {}x{} {:?} refused: {why}",
            fb.width,
            fb.height,
            fb.pixel_format
        );
        Error::new(EINVAL)
    };
    let fourcc = fb.pixel_format as u32;
    if fourcc != FOURCC_XR24 && fourcc != FOURCC_AR24 {
        return Err(refuse("not XRGB8888 or ARGB8888"));
    }
    let address = fb
        .buffer
        .vram_mc_addr()
        .ok_or_else(|| refuse("its buffer is not in VRAM"))?;
    let tiling = fb
        .buffer
        .meta
        .lock()
        .map_or(0, |m: std::sync::MutexGuard<'_, BoMeta>| m.tiling_info);
    let tiling = Tiling::from_flags(tiling)
        .ok_or_else(|| refuse("its tiling is not one a CRTC scans out"))?;
    Ok(Surface {
        address,
        format: PixelFormat::Xrgb8888,
        width: fb.width,
        height: fb.height,
        pitch: fb.pitch,
        tiling,
    })
}

/// What a connected connector reports: the monitor's size, EDID and
/// modes, the first one preferred.
pub(crate) fn fill_connector(
    c: &mut KmsConnector<AmdgpuAdapter>,
    f: &Found,
    edid: Option<KmsRcObjectRef<KmsBlob>>,
) {
    c.connection = KmsConnectorStatus::Connected;
    // EDID bytes 21, 22: the screen size in cm
    c.mm_width = f.edid.get(21).map_or(0, |&cm| u32::from(cm) * 10);
    c.mm_height = f.edid.get(22).map_or(0, |&cm| u32::from(cm) * 10);
    c.edid = edid;
    c.modes = f
        .modes
        .iter()
        .enumerate()
        .map(|(k, m)| {
            let mut i = modeinfo_for_size(m.hdisplay, m.vdisplay);
            i.clock = m.clock;
            i.hsync_start = m.hsync_start as u16;
            i.hsync_end = m.hsync_end as u16;
            i.htotal = m.htotal as u16;
            i.vsync_start = m.vsync_start as u16;
            i.vsync_end = m.vsync_end as u16;
            i.vtotal = m.vtotal as u16;
            i.vrefresh = m.refresh_hz();
            i.flags = m.flags;
            i.type_ = TYPE_DRIVER | if k == 0 { TYPE_PREFERRED } else { 0 };
            i
        })
        .collect();
}
