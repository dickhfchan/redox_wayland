//! Milestones M5a/M5b: the render node. After the self-tests (M2-M4c) the GPU
//! stays up and amdgpud serves `display.amdgpu` through driver-graphics,
//! with a CRTC and connectors if the probe found a monitor (M1c, `kms`). Generic DRM ioctls
//! (VERSION, GET_CAP, GEM_CLOSE, PRIME) are driver-graphics'; the amdgpu
//! ones (`DRM_COMMAND_BASE` + nr) come to [`GraphicsAdapter::driver_ioctl`].
//!
//! Wire format until relibc marshals amdgpu ioctls (M5c): metadata[0] is
//! the ioctl nr (as relibc sends it), the payload the request followed by
//! room for the answer (see `amdgpu_logic::uapi`).
use amdgpu_logic::display::kms::{dumb_layout, gamma_from_blob};
use amdgpu_logic::display::mode::Mode;
use amdgpu_logic::uapi::{abi, size};
use driver_graphics::kms::crtc::{KmsCrtc, KmsCrtcState};
use driver_graphics::kms::objects::{KmsObjectId, KmsObjects};
use driver_graphics::kms::plane::{KmsPlane, KmsPlaneState, KmsPlaneType};
use std::sync::atomic::Ordering;

use driver_graphics::{Damage, DriverClient, DumbBufferConfig, GraphicsAdapter, SyncFence};
use syscall::{Error, EINVAL, PAGE_SIZE};

use crate::gem::{self, GemBo};
use crate::info::{self, Device};
use crate::kms::Connector;
use crate::{gem_meta, jobs, syncobj, vmm};

/// `DRM_COMMAND_BASE`: driver ioctl numbers start here.
const DRM_COMMAND_BASE: u64 = 0x40;

/// The DRM device amdgpud presents.
#[derive(Debug)]
pub struct AmdgpuAdapter {
    pub(crate) dev: Device,
}

impl GraphicsAdapter for AmdgpuAdapter {
    type Connector = Connector;
    type Crtc = ();
    type Plane = ();

    type Buffer = GemBo;
    type Framebuffer = ();

    fn name(&self) -> &'static [u8] {
        b"amdgpu"
    }

    fn desc(&self) -> &'static [u8] {
        b"AMD GPU"
    }

    fn driver_version(&self) -> (i32, i32, i32) {
        info::driver_version()
    }

    fn render_only(&self) -> bool {
        // Without a monitor: keep VTs and the console on vesad.
        self.dev.display.is_none()
    }

    fn init(&mut self, objects: &mut KmsObjects<Self>) {
        let dev = &mut self.dev;
        if let Some(d) = &mut dev.display {
            d.init(objects);
            d.arm_hotplug(&mut dev.mmio);
        }
    }

    fn get_unique(&self) -> String {
        self.dev.unique.clone()
    }

    fn min_max_fb_size(&self) -> (u32, u32, u32, u32) {
        (0, 16384, 0, 16384)
    }

    fn dumb_buffer_config(&self) -> Option<DumbBufferConfig> {
        // Dumb buffers sit in VRAM, which is slow to read back.
        self.dev.display.as_ref().map(|_| DumbBufferConfig {
            preferred_depth: 24,
            prefer_shadow: true,
        })
    }

    fn cursor_size(&self) -> Option<(u64, u64)> {
        let max = u64::from(amdgpu_logic::display::cursor::MAX_SIZE);
        self.dev.display.as_ref().map(|_| (max, max))
    }

    fn probe_connector(
        &mut self,
        _objects: &mut KmsObjects<Self>,
        _id: KmsObjectId,
    ) -> syscall::Result<()> {
        Ok(())
    }

    fn create_dumb_buffer(&mut self, width: u32, height: u32) -> (Self::Buffer, u32) {
        // driver-graphics asks even though dumb_buffer_config() is None, and
        // cannot be told no: past the advertised limits, hand back one
        // page and a zero pitch rather than allocate what the client named.
        let (_, max_w, _, max_h) = self.min_max_fb_size();
        if width > max_w || height > max_h {
            log::warn!("amdgpud: dumb buffer {width}x{height} over {max_w}x{max_h}: refused");
            return (GemBo::host(PAGE_SIZE), 0);
        }
        // With a display: in VRAM, where a CRTC can scan it out.
        if self.dev.display.is_some() {
            let acct = self.dev.accounting();
            let placed = dumb_layout(width, height)
                .and_then(|(pitch, size)| Some((pitch, self.dev.alloc_vram(size)?)));
            if let Some((pitch, (bo, ptr))) = placed {
                return (GemBo::scanout(bo, ptr, acct), pitch);
            }
            log::warn!("amdgpud: dumb buffer {width}x{height}: no VRAM; it cannot be shown");
        }
        let pitch = width * 4;
        (GemBo::host(pitch as usize * height as usize), pitch)
    }

    fn map_dumb_buffer(&mut self, buffer: &Self::Buffer) -> *mut u8 {
        buffer.ptr()
    }

    fn create_framebuffer(&mut self, _buffer: &Self::Buffer) -> Self::Framebuffer {}

    fn set_crtc(
        &mut self,
        objects: &KmsObjects<Self>,
        crtc: &KmsCrtc<Self>,
        new_state: KmsCrtcState<Self>,
        connector_ids: &[KmsObjectId],
    ) -> syscall::Result<()> {
        let dev = &mut self.dev;
        let d = dev.display.as_mut().ok_or(Error::new(EINVAL))?;
        match &new_state.mode {
            Some(i) => {
                let sink = connector_ids
                    .iter()
                    .filter_map(|&id| objects.get_connector(id).ok())
                    .find_map(|c| c.lock().ok()?.driver_data.sink)
                    .ok_or(Error::new(EINVAL))?;
                let mode = Mode {
                    clock: i.clock,
                    hdisplay: i.hdisplay.into(),
                    hsync_start: i.hsync_start.into(),
                    hsync_end: i.hsync_end.into(),
                    htotal: i.htotal.into(),
                    vdisplay: i.vdisplay.into(),
                    vsync_start: i.vsync_start.into(),
                    vsync_end: i.vsync_end.into(),
                    vtotal: i.vtotal.into(),
                    flags: i.flags,
                };
                d.set_mode(sink, &mode)?;
            }
            None => d.clear_mode(&mut dev.mmio),
        }
        let lut = new_state
            .gamma_lut
            .as_deref()
            .and_then(|b| gamma_from_blob(b.data()));
        d.set_gamma(&mut dev.mmio, lut);
        *crtc.state.lock().unwrap_or_else(|p| p.into_inner()) = new_state;
        Ok(())
    }

    fn set_plane(
        &mut self,
        _objects: &KmsObjects<Self>,
        plane: &KmsPlane<Self>,
        new_plane_state: KmsPlaneState<Self>,
        _damage: Option<Damage>,
    ) -> syscall::Result<()> {
        let dev = &mut self.dev;
        let d = dev.display.as_mut().ok_or(Error::new(EINVAL))?;
        if plane.plane_type == KmsPlaneType::Cursor {
            d.set_cursor(&mut dev.mmio, &new_plane_state)?;
        } else if let Some(fb) = new_plane_state.fb.as_deref() {
            d.show(&mut dev.mmio, fb)?;
        } else {
            // nothing on the primary plane: black, not the last frame
            d.blank(&mut dev.mmio);
        }
        *plane.state.lock().unwrap_or_else(|p| p.into_inner()) = new_plane_state;
        Ok(())
    }

    fn buffer_closed(&mut self, client_id: u64, buffer: &std::sync::Arc<GemBo>) {
        self.dev.buffer_closed(client_id, buffer);
    }

    fn client_closed(&mut self, client_id: u64) {
        self.dev.client_closed(client_id);
    }

    /// WAIT_CS and GEM_WAIT_IDLE park instead of blocking (M5c2b1).
    fn deferred_waits(&self) -> bool {
        true
    }

    /// Binary syncobjs and sync_files (M5c2b2, M5c2b3).
    fn syncobjs(&self) -> bool {
        true
    }

    fn fence_signaled(&mut self, fence: u64) -> bool {
        self.dev.signaled64(fence)
    }

    fn wake_at(&mut self, at_ns: u64) {
        let w = &mut self.dev.wake_at;
        *w = Some(w.map_or(at_ns, |w| w.min(at_ns)));
    }

    /// A dmabuf poll waits for the last job that used the BO.
    fn buffer_fence(&mut self, buffer: &GemBo) -> Option<SyncFence> {
        match buffer.last_use.load(Ordering::Relaxed) {
            gem::NOT_USED => None,
            f => Some(SyncFence::Driver(f)),
        }
    }

    /// libdrm_amdgpu finds an imported BO by its handle.
    fn prime_import_reuses_handle(&self) -> bool {
        true
    }

    fn driver_ioctl(
        &mut self,
        client: DriverClient<'_, Self>,
        cmd: u64,
        payload: &mut [u8],
    ) -> syscall::Result<usize> {
        self.dev.reap();
        let nr = cmd.wrapping_sub(DRM_COMMAND_BASE);
        let Ok(nr) = u32::try_from(nr) else {
            return Err(Error::new(EINVAL));
        };
        let id = client.id;
        // drm_ioctl: a struct of another uapi's size is zero-filled or cut
        // to ours, and only the caller's size goes back.
        let res = match size::kernel_size(nr) {
            Some(k) if k != payload.len() => {
                let mut kernel = size::to_kernel(payload, k);
                let res = self.dispatch(client, nr, &mut kernel);
                size::back_to_user(payload, &kernel);
                res
            }
            _ => self.dispatch(client, nr, payload),
        };
        // Bring-up: say which call a client was refused (WAIT_CS's ETIME,
        // INFO's ENOENT and a parked wait are normal answers, not worth a
        // line).
        if let Err(e) = &res {
            let quiet = (nr == abi::DRM_AMDGPU_INFO && e.errno == syscall::ENOENT)
                || e.errno == syscall::ETIME
                || e.errno == syscall::EWOULDBLOCK;
            if !quiet {
                log::info!("amdgpud: client {id}: amdgpu ioctl {nr:#x} refused: {e}");
            }
        }
        res
    }
}

impl AmdgpuAdapter {
    fn dispatch(
        &mut self,
        client: DriverClient<'_, Self>,
        nr: u32,
        payload: &mut [u8],
    ) -> syscall::Result<usize> {
        match nr {
            abi::DRM_AMDGPU_INFO => self.dev.info(client.id, payload),
            abi::DRM_AMDGPU_CTX => jobs::ctx(&mut self.dev, client.id, payload),
            abi::DRM_AMDGPU_CS => jobs::cs(self, &client, payload),
            abi::DRM_AMDGPU_WAIT_CS => jobs::wait_cs(&mut self.dev, client.id, payload),
            abi::DRM_AMDGPU_GEM_VA => vmm::gem_va(self, &client, payload),
            abi::DRM_AMDGPU_GEM_CREATE => gem::create(self, client, payload),
            abi::DRM_AMDGPU_GEM_MMAP => gem::mmap(client, payload),
            abi::DRM_AMDGPU_GEM_WAIT_IDLE => gem::wait_idle(self, client, payload),
            abi::DRM_AMDGPU_GEM_METADATA => gem_meta::metadata(client, payload),
            abi::DRM_AMDGPU_GEM_OP => gem_meta::op(client, payload),
            abi::DRM_AMDGPU_FENCE_TO_HANDLE => syncobj::fence_to_handle(self, client, payload),
            _ => {
                log::warn!(
                    "amdgpud: client {}: amdgpu ioctl {nr:#x} not supported yet",
                    client.id
                );
                Err(Error::new(EINVAL))
            }
        }
    }
}
