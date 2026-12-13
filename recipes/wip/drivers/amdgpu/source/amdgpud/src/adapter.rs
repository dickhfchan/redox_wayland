//! Milestone M5a: the render node. After the self-tests (M2-M4c) the GPU
//! stays up and amdgpud serves `display.amdgpu` through driver-graphics,
//! with no CRTCs or connectors yet (M1 adds display). Generic DRM ioctls
//! (VERSION, GET_CAP, GEM_CLOSE, PRIME) are driver-graphics'; the amdgpu
//! ones (`DRM_COMMAND_BASE` + nr) come to [`GraphicsAdapter::driver_ioctl`].
//!
//! Wire format until relibc marshals amdgpu ioctls (M5c): metadata[0] is
//! the ioctl nr (as relibc sends it), the payload the request followed by
//! room for the answer (see `amdgpu_logic::uapi`).
use std::alloc::{self, Layout};
use std::ptr::NonNull;

use driver_graphics::kms::crtc::{KmsCrtc, KmsCrtcState};
use driver_graphics::kms::objects::{KmsObjectId, KmsObjects};
use driver_graphics::kms::plane::{KmsPlane, KmsPlaneState};
use driver_graphics::{Buffer, Damage, DriverClient, DumbBufferConfig, GraphicsAdapter};
use syscall::{Error, EINVAL, PAGE_SIZE};

use crate::info::{self, Device};

/// The DRM device amdgpud presents.
#[derive(Debug)]
pub struct AmdgpuAdapter {
    pub(crate) dev: Device,
}

/// A buffer in system memory (dumb buffers only, until M5b's GEM BOs).
#[derive(Debug)]
pub struct HostBuffer {
    ptr: NonNull<u8>,
    size: usize,
}

impl HostBuffer {
    fn layout(size: usize) -> Layout {
        // PAGE_SIZE is a power of two and sizes are page multiples.
        Layout::from_size_align(size, PAGE_SIZE).expect("buffer layout")
    }

    /// A zeroed buffer of at least `size` bytes. Clients choose the size:
    /// an allocation failure must not reach `handle_alloc_error`, which
    /// aborts past the panic hook (the GPU would then write into freed
    /// memory), so it panics, and the hook parks the daemon.
    fn new(size: usize) -> Self {
        let size = size.max(1).next_multiple_of(PAGE_SIZE);
        // SAFETY: the layout has a non-zero size.
        let ptr = unsafe { alloc::alloc_zeroed(Self::layout(size)) };
        let Some(ptr) = NonNull::new(ptr) else {
            panic!("out of memory for a {size}-byte dumb buffer");
        };
        Self { ptr, size }
    }
}

impl Drop for HostBuffer {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with this layout.
        unsafe { alloc::dealloc(self.ptr.as_ptr(), Self::layout(self.size)) };
    }
}

impl Buffer for HostBuffer {
    fn size(&self) -> usize {
        self.size
    }
}

impl GraphicsAdapter for AmdgpuAdapter {
    type Connector = ();
    type Crtc = ();
    type Plane = ();

    type Buffer = HostBuffer;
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
        // No display until M1: keep VTs and the console on vesad.
        true
    }

    fn init(&mut self, _objects: &mut KmsObjects<Self>) {
        // Render-only until M1: no CRTCs, planes or connectors.
    }

    fn get_unique(&self) -> String {
        self.dev.unique.clone()
    }

    fn min_max_fb_size(&self) -> (u32, u32, u32, u32) {
        (0, 16384, 0, 16384)
    }

    fn dumb_buffer_config(&self) -> Option<DumbBufferConfig> {
        None
    }

    fn cursor_size(&self) -> Option<(u64, u64)> {
        None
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
            return (HostBuffer::new(PAGE_SIZE), 0);
        }
        let pitch = width * 4;
        (HostBuffer::new(pitch as usize * height as usize), pitch)
    }

    fn map_dumb_buffer(&mut self, buffer: &Self::Buffer) -> *mut u8 {
        buffer.ptr.as_ptr()
    }

    fn create_framebuffer(&mut self, _buffer: &Self::Buffer) -> Self::Framebuffer {}

    fn set_crtc(
        &mut self,
        _objects: &KmsObjects<Self>,
        _crtc: &KmsCrtc<Self>,
        _new_state: KmsCrtcState<Self>,
        _connector_ids: &[KmsObjectId],
    ) -> syscall::Result<()> {
        Err(Error::new(EINVAL))
    }

    fn set_plane(
        &mut self,
        _objects: &KmsObjects<Self>,
        _plane: &KmsPlane<Self>,
        _new_plane_state: KmsPlaneState<Self>,
        _damage: Option<Damage>,
    ) -> syscall::Result<()> {
        Err(Error::new(EINVAL))
    }

    fn driver_ioctl(
        &mut self,
        client: DriverClient<'_, Self>,
        cmd: u64,
        payload: &mut [u8],
    ) -> syscall::Result<usize> {
        info::ioctl(&mut self.dev, client.id, cmd, payload)
    }
}
