//! Milestone M1c2: the cursor plane of the CRTC. MODE_CURSOR(2) puts a
//! dumb buffer (in VRAM once the display is up) on it and moves it; the
//! image must be premultiplied ARGB8888 of at most 64x64 with a pitch of
//! its width, which is what a 64-pixel-wide dumb buffer has.
use amdgpu_logic::display::cursor::{hide_writes, reg, show_writes, CursorImage};
use amdgpu_logic::display::regs::CRTC_OFFSETS;
use driver_graphics::kms::plane::KmsPlaneState;
use syscall::{Error, EINVAL};

use crate::adapter::AmdgpuAdapter;
use crate::m1b::CRTC;
use crate::mmio::Mmio;

/// What the cursor plane shows: the image and its top-left corner.
pub type Shown = (CursorImage, (i32, i32));

/// The cursor a plane state asks for (`None`: hidden).
pub fn wanted(state: &KmsPlaneState<AmdgpuAdapter>) -> syscall::Result<Option<Shown>> {
    let Some(fb) = state.fb.as_deref() else {
        return Ok(None);
    };
    let Some(address) = fb.buffer.vram_mc_addr() else {
        log::warn!("amdgpud: M1c: cursor refused: its buffer is not in VRAM");
        return Err(Error::new(EINVAL));
    };
    let image = CursorImage {
        address,
        width: fb.width,
        height: fb.height,
    };
    Ok(Some((image, (state.crtc_rect.x, state.crtc_rect.y))))
}

/// Program the cursor registers for `shown`.
pub fn apply(mmio: &mut Mmio, shown: Option<&Shown>) -> syscall::Result<()> {
    let crtc = usize::from(CRTC);
    let writes = match shown {
        None => hide_writes(crtc).ok_or(Error::new(EINVAL))?,
        Some((image, pos)) => {
            let off = CRTC_OFFSETS.get(crtc).copied().unwrap_or(0);
            let update = mmio.rreg(reg::UPDATE + off);
            show_writes(crtc, update, image, *pos).map_err(|e| {
                log::warn!("amdgpud: M1c: cursor {image:?} refused: {e:?}");
                Error::new(EINVAL)
            })?
        }
    };
    for w in writes {
        mmio.wreg(w.reg, w.value);
    }
    Ok(())
}
