//! What the KMS side of the daemon decides without hardware: which modes
//! a sink is offered, how a dumb buffer is laid out, and what showing a
//! framebuffer on the primary plane takes.
use alloc::vec::Vec;

use super::edid::Edid;
use super::limits::{validate, ModeLimits};
use super::mode::{dmt_640x480_60, flags, Mode};
use super::surface::Surface;

/// GRPH_PITCH and GRPH_X_END / Y_END are 15 bits.
const MAX_DIM: u32 = 0x7FFF;
/// `amdgpu_gem_align_pitch` for 4 bytes a pixel: 64 pixels.
const PITCH_ALIGN_PX: u32 = 64;
const PAGE: u64 = 4096;

/// The modes to offer for a sink, the one to use by default first: every
/// progressive timing of the EDID (`cea`: the detailed timings of its
/// CEA extensions) that passes `limits`, then its standard timings as
/// CVT reduced-blanking modes; the largest first, the faster refresh
/// first among equals, each size and refresh once. Never empty: a sink
/// with nothing usable gets 640x480@60.
pub fn sink_modes(edid: &Edid, cea: &[Mode], limits: &ModeLimits) -> Vec<Mode> {
    let listed = edid.preferred.iter().chain(&edid.detailed).chain(cea);
    let made = edid.standard_modes();
    let mut modes: Vec<Mode> = Vec::new();
    for m in listed.chain(&made) {
        let key = |m: &Mode| (m.hdisplay, m.vdisplay, m.refresh_hz());
        let usable = m.flags & flags::INTERLACE == 0 && validate(m, limits).is_ok();
        if usable && !modes.iter().any(|have| key(have) == key(m)) {
            modes.push(*m);
        }
    }
    // stable: a timing the EDID spells out stays ahead of a made-up one
    modes.sort_by_key(|m| {
        core::cmp::Reverse((
            u64::from(m.hdisplay) * u64::from(m.vdisplay),
            m.refresh_hz(),
        ))
    });
    if modes.is_empty() {
        modes.push(dmt_640x480_60());
    }
    modes
}

/// `amdgpu_mode_dumb_create` for a 32-bit buffer: `(pitch in bytes, size
/// in bytes)`, `None` for a size the CRTC cannot scan out.
pub fn dumb_layout(width: u32, height: u32) -> Option<(u32, u64)> {
    if width == 0 || height == 0 || height > MAX_DIM {
        return None;
    }
    let pitch_px = width.checked_next_multiple_of(PITCH_ALIGN_PX)?;
    if pitch_px > MAX_DIM {
        return None;
    }
    let pitch = pitch_px * 4;
    let size = (u64::from(pitch) * u64::from(height)).next_multiple_of(PAGE);
    Some((pitch, size))
}

/// What a primary plane update takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaneAction {
    /// The whole modeset sequence, scanning out the new surface.
    Modeset,
    /// `page_flip_writes`: the new address, taken at the next vblank.
    Flip,
    /// `set_base_writes`: the surface registers again.
    SetBase,
    /// Already scanned out (a DIRTYFB: scanout reads VRAM directly).
    Nothing,
}

/// The action that shows `new` on a CRTC scanning out `active`
/// (`None`: the CRTC is off); `mode_pending`: a SETCRTC asked for a mode
/// the CRTC does not run yet.
pub fn plane_action(mode_pending: bool, active: Option<&Surface>, new: &Surface) -> PlaneAction {
    let Some(a) = active.filter(|_| !mode_pending) else {
        return PlaneAction::Modeset;
    };
    if a == new {
        PlaneAction::Nothing
    } else if (a.width, a.height, a.pitch, a.format, a.tiling)
        == (new.width, new.height, new.pitch, new.format, new.tiling)
    {
        PlaneAction::Flip
    } else {
        PlaneAction::SetBase
    }
}

/// Entries of a CRTC's gamma ramp.
pub const GAMMA_SIZE: usize = 256;

/// A gamma ramp from a GAMMA_LUT blob: [`GAMMA_SIZE`] `struct
/// drm_color_lut` (red, green, blue, reserved; 16 bits each).
pub fn gamma_from_blob(blob: &[u8]) -> Option<Vec<[u16; 3]>> {
    if blob.len() != GAMMA_SIZE * 8 {
        return None;
    }
    let lut = blob
        .chunks_exact(8)
        .map(|c| match *c {
            [r0, r1, g0, g1, b0, b1, _, _] => [
                u16::from_le_bytes([r0, r1]),
                u16::from_le_bytes([g0, g1]),
                u16::from_le_bytes([b0, b1]),
            ],
            _ => [0; 3],
        })
        .collect();
    Some(lut)
}
