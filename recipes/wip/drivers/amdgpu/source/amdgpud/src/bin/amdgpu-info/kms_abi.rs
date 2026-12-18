//! The KMS ioctls `kms.rs` uses, as Linux's drm.h and drm_mode.h define
//! them on 64-bit (relibc marshals them to the display scheme).

/// `_IOWR('d', nr, T)`.
const fn iowr(nr: u64, size: usize) -> libc::c_ulong {
    (0xC000_0000 | (size as u64) << 16 | 0x6400 | nr) as libc::c_ulong
}

pub const MODE_GETRESOURCES: libc::c_ulong = iowr(0xA0, core::mem::size_of::<CardRes>());
pub const MODE_SETCRTC: libc::c_ulong = iowr(0xA2, core::mem::size_of::<Crtc>());
pub const MODE_SETGAMMA: libc::c_ulong = iowr(0xA5, core::mem::size_of::<CrtcLut>());
pub const MODE_GETCONNECTOR: libc::c_ulong = iowr(0xA7, core::mem::size_of::<GetConnector>());
pub const MODE_ADDFB: libc::c_ulong = iowr(0xAE, core::mem::size_of::<FbCmd>());
/// DRM_IOCTL_MODE_RMFB takes the framebuffer id (an `unsigned int`).
pub const MODE_RMFB: libc::c_ulong = iowr(0xAF, 4);
pub const MODE_CREATE_DUMB: libc::c_ulong = iowr(0xB2, core::mem::size_of::<CreateDumb>());
pub const MODE_MAP_DUMB: libc::c_ulong = iowr(0xB3, core::mem::size_of::<MapDumb>());
pub const MODE_CURSOR2: libc::c_ulong = iowr(0xBB, core::mem::size_of::<Cursor2>());
/// DRM_MODE_CURSOR_BO, DRM_MODE_CURSOR_MOVE.
pub const CURSOR_BO: u32 = 1;
pub const CURSOR_MOVE: u32 = 2;

/// `struct drm_mode_card_res`.
#[repr(C)]
#[derive(Default)]
pub struct CardRes {
    pub fb_id_ptr: u64,
    pub crtc_id_ptr: u64,
    pub connector_id_ptr: u64,
    pub encoder_id_ptr: u64,
    pub count_fbs: u32,
    pub count_crtcs: u32,
    pub count_connectors: u32,
    pub count_encoders: u32,
    pub min_width: u32,
    pub max_width: u32,
    pub min_height: u32,
    pub max_height: u32,
}

/// `struct drm_mode_modeinfo`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct ModeInfo {
    pub clock: u32,
    pub hdisplay: u16,
    pub hsync_start: u16,
    pub hsync_end: u16,
    pub htotal: u16,
    pub hskew: u16,
    pub vdisplay: u16,
    pub vsync_start: u16,
    pub vsync_end: u16,
    pub vtotal: u16,
    pub vscan: u16,
    pub vrefresh: u32,
    pub flags: u32,
    pub type_: u32,
    pub name: [u8; 32],
}

/// `struct drm_mode_get_connector`.
#[repr(C)]
#[derive(Default)]
pub struct GetConnector {
    pub encoders_ptr: u64,
    pub modes_ptr: u64,
    pub props_ptr: u64,
    pub prop_values_ptr: u64,
    pub count_modes: u32,
    pub count_props: u32,
    pub count_encoders: u32,
    pub encoder_id: u32,
    pub connector_id: u32,
    pub connector_type: u32,
    pub connector_type_id: u32,
    pub connection: u32,
    pub mm_width: u32,
    pub mm_height: u32,
    pub subpixel: u32,
    pub pad: u32,
}

/// `struct drm_mode_crtc`.
#[repr(C)]
#[derive(Default)]
pub struct Crtc {
    pub set_connectors_ptr: u64,
    pub count_connectors: u32,
    pub crtc_id: u32,
    pub fb_id: u32,
    pub x: u32,
    pub y: u32,
    pub gamma_size: u32,
    pub mode_valid: u32,
    pub mode: ModeInfo,
}

/// `struct drm_mode_crtc_lut`.
#[repr(C)]
#[derive(Default)]
pub struct CrtcLut {
    pub crtc_id: u32,
    pub gamma_size: u32,
    pub red: u64,
    pub green: u64,
    pub blue: u64,
}

/// `struct drm_mode_fb_cmd`.
#[repr(C)]
#[derive(Default)]
pub struct FbCmd {
    pub fb_id: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bpp: u32,
    pub depth: u32,
    pub handle: u32,
}

/// `struct drm_mode_create_dumb`.
#[repr(C)]
#[derive(Default)]
pub struct CreateDumb {
    pub height: u32,
    pub width: u32,
    pub bpp: u32,
    pub flags: u32,
    pub handle: u32,
    pub pitch: u32,
    pub size: u64,
}

/// `struct drm_mode_map_dumb`.
#[repr(C)]
#[derive(Default)]
pub struct MapDumb {
    pub handle: u32,
    pub pad: u32,
    pub offset: u64,
}

/// `struct drm_mode_cursor2`.
#[repr(C)]
#[derive(Default)]
pub struct Cursor2 {
    pub flags: u32,
    pub crtc_id: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub handle: u32,
    pub hot_x: i32,
    pub hot_y: i32,
}

const _: () = {
    assert!(core::mem::size_of::<CardRes>() == 64);
    assert!(core::mem::size_of::<ModeInfo>() == 68);
    assert!(core::mem::size_of::<GetConnector>() == 80);
    assert!(core::mem::size_of::<Crtc>() == 104);
    assert!(core::mem::size_of::<FbCmd>() == 28);
    assert!(core::mem::size_of::<CrtcLut>() == 32);
    assert!(core::mem::size_of::<CreateDumb>() == 32);
    assert!(core::mem::size_of::<MapDumb>() == 16);
    assert!(core::mem::size_of::<Cursor2>() == 36);
};
