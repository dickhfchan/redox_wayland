//! Milestone M1b: light the monitor M1a found. Draw a test pattern
//! (`display::test_pattern`) into VRAM through BAR0, then run the modeset
//! (`display::modeset::seq`) on CRTC 0 and the connector's UNIPHY: PLL,
//! CRTC timing, scanout surface, DIG encoder, transmitter, link training,
//! DP video on. Then check the CRTC counts frames and the link is still
//! trained. Ends with `amdgpud: M1b RESULT: PASS|FAIL (...)`; PASS means
//! the hardware says so, the monitor has the final word.
//!
//! Runs on the memory controller as the VBIOS POST left it (no M2): the
//! surface's MC address is what BAR0 offset 0 maps to
//! (HDP_NONSURFACE_BASE) plus the offset written.
use std::time::Duration;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::display::dp::atom_aux::HPD_NONE;
use amdgpu_logic::display::dp::aux::{AuxChannel, AuxError, AuxMsg, AuxReply};
use amdgpu_logic::display::dp::dpcd::{addr, LinkStatus, LINK_STATUS_SIZE};
use amdgpu_logic::display::dp::xfer::dpcd_read;
use amdgpu_logic::display::mode::Mode;
use amdgpu_logic::display::modeset::atom_hw::AtomDisplayHw;
use amdgpu_logic::display::modeset::seq::{modeset, pick_dig, Clocks, ModesetConfig, Output};
use amdgpu_logic::display::modeset::{DisplayHw, ModesetError};
use amdgpu_logic::display::regs::CRTC_OFFSETS;
use amdgpu_logic::display::surface::{PixelFormat, Surface};
use amdgpu_logic::display::test_pattern;
use amdgpu_logic::display::tiling::Tiling;
use amdgpu_logic::display::vbios::{display_clocks, DisplayClocks};
use amdgpu_logic::gmc::hw_init::HDP_NONSURFACE_BASE;
use amdgpu_logic::gmc::regs::MC_VM_FB_LOCATION;
use amdgpu_logic::gmc::vram_base_from_fb_location;
use pcid_interface::PciFunctionHandle;

use crate::info;
use crate::m1::Found;
use crate::mmio::Mmio;
use crate::vram::{self, Vram};

/// Where in VRAM the pattern goes: past what the VBIOS console uses.
const SURFACE_OFFSET: u64 = 16 << 20;
/// Linear surfaces: pitch in pixels a multiple of this.
const PITCH_ALIGN_PX: u32 = 256;
/// The CRTC this drives.
pub(crate) const CRTC: u8 = 0;
/// mmCRTC0_CRTC_STATUS_FRAME_COUNT (add the CRTC offset).
pub(crate) const CRTC_STATUS_FRAME_COUNT: u32 = 0x1BA6;
/// How long to watch the frame counter.
const FRAME_WAIT: Duration = Duration::from_millis(100);

/// AtomDisplayHw, logging each step.
pub(crate) struct Logged<'i, 'a>(pub AtomDisplayHw<'i, 'a, Mmio>, pub &'static str);

impl AuxChannel for Logged<'_, '_> {
    fn transfer(
        &mut self,
        msg: &AuxMsg,
        data: &[u8],
        buf: &mut [u8],
    ) -> Result<AuxReply, AuxError> {
        self.0.transfer(msg, data, buf)
    }

    fn delay_us(&mut self, us: u32) {
        self.0.delay_us(us);
    }
}

impl DisplayHw for Logged<'_, '_> {
    fn table_rev(&mut self, index: usize) -> Option<(u8, u8)> {
        self.0.table_rev(index)
    }

    fn run_table(&mut self, index: usize, args: &[u8]) -> Result<Vec<u8>, ModesetError> {
        self.0.run_table(index, args)
    }

    fn rreg(&mut self, reg: u32) -> u32 {
        self.0.rreg(reg)
    }

    fn wreg(&mut self, reg: u32, value: u32) {
        self.0.wreg(reg, value);
    }

    fn step(&mut self, name: &'static str) {
        log::info!("amdgpud: {} step: {name}", self.1);
    }
}

/// The surface's MC address and BAR0 offset.
fn surface_address(mmio: &mut Mmio) -> u64 {
    let fb = mmio.rreg(MC_VM_FB_LOCATION);
    let hdp = mmio.rreg(HDP_NONSURFACE_BASE);
    let vram_base = vram_base_from_fb_location(fb);
    let bar_base = u64::from(hdp) << 8;
    log::info!(
        "amdgpud: M1b MC_VM_FB_LOCATION {fb:#x} (VRAM at MC {vram_base:#x}), HDP_NONSURFACE_BASE {hdp:#x} (BAR0 at MC {bar_base:#x})"
    );
    if hdp == 0 || bar_base != vram_base {
        log::warn!("amdgpud: M1b BAR0 does not start at VRAM's base; using VRAM's base");
        return vram_base + SURFACE_OFFSET;
    }
    bar_base + SURFACE_OFFSET
}

fn draw(vram: &mut Vram, s: &Surface) -> Result<(), String> {
    let pitch_px = s.pitch / 4;
    let bytes = test_pattern::size_bytes(pitch_px, s.height).ok_or("pattern size overflows")?;
    if SURFACE_OFFSET + bytes > vram.len() as u64 {
        return Err(format!(
            "pattern ({bytes} bytes at {SURFACE_OFFSET:#x}) does not fit BAR0 ({} bytes)",
            vram.len()
        ));
    }
    for y in 0..s.height {
        let line = SURFACE_OFFSET + u64::from(y) * u64::from(s.pitch);
        for x in 0..pitch_px {
            let v = test_pattern::pixel(x, y, s.width, s.height);
            vram.write32(line + u64::from(x) * 4, v)
                .ok_or("write outside BAR0")?;
        }
    }
    vram::wc_flush();
    let probe = (s.width / 2, s.height / 3);
    let at = SURFACE_OFFSET + u64::from(probe.1) * u64::from(s.pitch) + u64::from(probe.0) * 4;
    let want = test_pattern::pixel(probe.0, probe.1, s.width, s.height);
    match vram.read32(at) {
        Some(v) if v == want => Ok(()),
        got => Err(format!("VRAM read back {got:x?}, wrote {want:#x}")),
    }
}

/// Light `found`'s monitor with the test pattern; log the result line.
pub fn run(
    mmio: &mut Mmio,
    pcid: &mut PciFunctionHandle,
    image: VbiosImage<'_>,
    found: Option<&Found>,
    clocks: &info::Clocks,
) {
    match light(mmio, pcid, image, found, clocks) {
        Ok(msg) => log::info!("amdgpud: M1b RESULT: PASS ({msg})"),
        Err(msg) => log::error!("amdgpud: M1b RESULT: FAIL ({msg})"),
    }
}

/// The modeset of `f`'s monitor on CRTC 0 with `mode`, scanning out
/// `surface`.
pub(crate) fn modeset_config(
    f: &Found,
    mode: Mode,
    output: Output,
    surface: Surface,
    dc: &DisplayClocks,
    clocks: &info::Clocks,
) -> Result<ModesetConfig, String> {
    let encoder = f
        .path
        .encoders
        .iter()
        .map(|e| e.object_id)
        .find(|&id| pick_dig(id).is_some())
        .ok_or("the connector has no UNIPHY encoder")?;
    Ok(ModesetConfig {
        crtc: CRTC,
        encoder_object_id: encoder,
        connector_object_id: f.path.connector_object_id(),
        hpd: f.path.hpd.map(|h| h.pin),
        mode,
        output,
        surface,
        pll: dc.ppll,
        dp_extclk: dc.dp_extclk != 0,
        dispclk_10khz: Some(dc.default_dispclk),
        clocks: (clocks.engine != 0 && clocks.memory != 0).then_some(Clocks {
            sclk: clocks.engine,
            mclk: clocks.memory,
        }),
    })
}

pub(crate) fn tmds_name(hdmi: bool) -> &'static str {
    if hdmi {
        "single-link TMDS (HDMI mode, AVI infoframe)"
    } else {
        "single-link TMDS (DVI signalling)"
    }
}

fn light(
    mmio: &mut Mmio,
    pcid: &mut PciFunctionHandle,
    image: VbiosImage<'_>,
    found: Option<&Found>,
    clocks: &info::Clocks,
) -> Result<String, String> {
    let f = found.ok_or("M1a found no sink it can drive")?;
    let dc = display_clocks(&image).map_err(|e| format!("FirmwareInfo: {e}"))?;
    let ddc = f.path.ddc.ok_or("no AUX channel")?;
    let hpd = f.path.hpd.map(|h| h.pin);

    if vram::aperture_bytes(pcid).is_none() {
        return Err("BAR0 is not a memory BAR".into());
    }
    let mut bar = Vram::map(pcid);
    let width = f.mode.hdisplay;
    let pitch_px = width.div_ceil(PITCH_ALIGN_PX) * PITCH_ALIGN_PX;
    let surface = Surface {
        address: surface_address(mmio),
        format: PixelFormat::Xrgb8888,
        width,
        height: f.mode.vdisplay,
        pitch: pitch_px * 4,
        tiling: Tiling::LINEAR,
    };
    log::info!(
        "amdgpud: M1b drawing {}x{} test pattern (pitch {pitch_px} px) at BAR0 {SURFACE_OFFSET:#x}, MC {:#x}",
        surface.width,
        surface.height,
        surface.address
    );
    draw(&mut bar, &surface)?;

    let c = modeset_config(f, f.mode, f.output, surface, &dc, clocks)?;
    let encoder = c.encoder_object_id;
    let how = match c.output {
        Output::Dp { link, .. } => format!("DP link {} kHz x{}", link.rate_khz, link.lanes),
        Output::Tmds { hdmi } => tmds_name(hdmi).into(),
    };
    log::info!(
        "amdgpud: M1b modeset: CRTC {CRTC}, encoder {encoder:#06x}, {}x{} {} kHz, {how}, dispclk {} x10 kHz, DP ext clock {}",
        c.mode.hdisplay,
        c.mode.vdisplay,
        c.mode.clock,
        dc.default_dispclk,
        dc.dp_extclk
    );
    let mut interp = Interpreter::new(image);
    let hpd_id = hpd.unwrap_or(HPD_NONE);
    let mut hw = Logged(
        AtomDisplayHw::new(image, &mut interp, mmio, ddc.i2c_id, hpd_id),
        "M1b",
    );
    let r = modeset(&mut hw, &c).map_err(|e| format!("modeset: {e}"))?;
    log::info!(
        "amdgpud: M1b modeset done: DIG {}, PLL {:#x}, adjusted clock {} kHz (ref {:?}, post {:?}), dividers {:?}, line buffer {}, trained {:?}",
        r.dig,
        r.pll_id,
        r.adjusted.clock_khz,
        r.adjusted.ref_div,
        r.adjusted.post_div,
        r.dividers,
        r.lb_size,
        r.trained
    );

    let off = CRTC_OFFSETS[usize::from(CRTC)];
    let f0 = mmio.rreg(CRTC_STATUS_FRAME_COUNT + off);
    std::thread::sleep(FRAME_WAIT);
    let f1 = mmio.rreg(CRTC_STATUS_FRAME_COUNT + off);
    log::info!("amdgpud: M1b CRTC frame count {f0} -> {f1}");
    let over = match r.trained {
        Some(t) => {
            // Reads the DPCD through `hw`'s AUX channel.
            let mut interp = Interpreter::new(image);
            let mut hw = AtomDisplayHw::new(image, &mut interp, mmio, ddc.i2c_id, hpd_id);
            let mut st = [0u8; LINK_STATUS_SIZE];
            dpcd_read(&mut hw, addr::LANE0_1_STATUS, &mut st)
                .map_err(|e| format!("link status: {e}"))?;
            log::info!("amdgpud: M1b link status {st:02x?}");
            let status = LinkStatus::new(st);
            let lanes = t.config.lanes;
            if !(status.cr_ok(lanes) && status.eq_ok(lanes)) {
                return Err(format!("link lost training after video on: {st:02x?}"));
            }
            format!("{lanes} DP lane(s) at {} kHz", t.config.rate_khz)
        }
        None => tmds_name(c.output == Output::Tmds { hdmi: true }).into(),
    };
    if f1 == f0 {
        return Err(format!("CRTC {CRTC} frame counter stuck at {f0}"));
    }
    Ok(format!(
        "{}x{}@{} on DIG {} over {over}, CRTC counting frames; the monitor should show colour bars over a grey ramp inside a white border",
        c.mode.hdisplay,
        c.mode.vdisplay,
        c.mode.refresh_hz(),
        r.dig
    ))
}
