//! The amdgpu userspace ABI: `DRM_AMDGPU_INFO` answers for SI.
//!
//! The daemon receives an INFO request as one payload (see [`decode_info`]),
//! answers it with [`answer`] from the [`DeviceFacts`] it gathered at init,
//! the [`LiveState`] of its memory managers and an [`InfoHw`] for the few
//! values Linux reads from hardware at query time, then copies the bytes
//! back with [`write_answer`]. Errors carry the errno Linux returns.
//!
//! Ported from Linux v6.12 amdgpu (MIT): amdgpu_kms.c `amdgpu_info_ioctl`,
//! `amdgpu_hw_ip_info`, `amdgpu_firmware_info`; si.c register whitelist and
//! decodes; gfx_v6_0.c CU info. Each file names its sources.
use alloc::vec::Vec;
use core::fmt;

pub mod abi;
mod answer;
pub mod cs;
pub mod ctx;
pub mod defer;
pub mod fence_handle;
mod dev_info;
mod facts;
pub mod gem;
pub mod gem_meta;
mod hw_decode;
mod mmr;
mod request;
pub mod size;
pub mod va;
pub mod wait_cs;
mod wire;

pub use answer::{answer, InfoHw};
pub use dev_info::{DevInfo, DEV_INFO_BYTES};
pub use facts::{
    DeviceFacts, FirmwareVersions, FwVersion, GpuvmFault, LiveState, RbConfig, RingsReady,
};
pub use hw_decode::{
    external_rev_id, rev_id_from_straps, si_xclk, vram_type, vram_width, CC_DRM_ID_STRAPS,
    CG_CLKPIN_CNTL, CG_CLKPIN_CNTL_2, MC_SEQ_MISC0, MC_SHARED_CHMAP,
};
pub use mmr::{
    encode_mmr, plan_mmr_read, MmrRead, MmrSource, MAX_MMR_COUNT, SI_ALLOWED_READ_REGISTERS,
};
pub use request::{
    decode_info, InfoQuery, InfoRequest, ReadMmrReg, INFO_HEADER_BYTES, MAX_RETURN_SIZE,
};

/// errno values the INFO ioctl returns (identical on Linux and Redox).
pub mod errno {
    /// ENOENT.
    pub const ENOENT: i32 = 2;
    /// EFAULT.
    pub const EFAULT: i32 = 14;
    /// ENOMEM.
    pub const ENOMEM: i32 = 12;
    /// EACCES.
    pub const EACCES: i32 = 13;
    /// EBUSY.
    pub const EBUSY: i32 = 16;
    /// EINVAL.
    pub const EINVAL: i32 = 22;
    /// ENOSPC.
    pub const ENOSPC: i32 = 28;
    /// ETIME.
    pub const ETIME: i32 = 62;
}

/// The DRM driver version `DRM_IOCTL_VERSION` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverVersion {
    /// KMS_DRIVER_MAJOR.
    pub major: u32,
    /// KMS_DRIVER_MINOR.
    pub minor: u32,
    /// KMS_DRIVER_PATCHLEVEL.
    pub patchlevel: u32,
}

/// What Linux v6.12 amdgpu_drv.c reports: 3.59.0. Userspace keys features
/// off the minor; see the crate report for what a high minor promises.
pub const fn driver_version() -> DriverVersion {
    DriverVersion {
        major: 3,
        minor: 59,
        patchlevel: 0,
    }
}

/// A malformed INFO payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UapiError {
    /// Shorter than the 32-byte `struct drm_amdgpu_info`.
    Truncated {
        /// Payload length.
        len: usize,
    },
    /// The payload is not exactly header + `return_size` bytes.
    LengthMismatch {
        /// 32 + return_size.
        expected: usize,
        /// Payload length.
        got: usize,
    },
    /// `return_size` is 0 (Linux: EINVAL).
    ZeroReturnSize,
    /// `return_size` is above [`MAX_RETURN_SIZE`].
    ReturnSizeTooLarge(u32),
    /// A query id Linux v6.12 does not define (Linux: EINVAL).
    UnknownQuery(u32),
}

impl UapiError {
    /// The errno to return: EFAULT where Linux would fault copying a
    /// too-short user buffer, EINVAL otherwise.
    pub const fn errno(&self) -> i32 {
        match self {
            Self::Truncated { .. } | Self::LengthMismatch { .. } => errno::EFAULT,
            _ => errno::EINVAL,
        }
    }
}

impl fmt::Display for UapiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { len } => write!(f, "INFO payload of {len} bytes is truncated"),
            Self::LengthMismatch { expected, got } => {
                write!(f, "INFO payload is {got} bytes, header says {expected}")
            }
            Self::ZeroReturnSize => write!(f, "INFO return_size is 0"),
            Self::ReturnSizeTooLarge(n) => write!(f, "INFO return_size {n} is too large"),
            Self::UnknownQuery(q) => write!(f, "unknown INFO query {q:#x}"),
        }
    }
}

/// Why a well-formed query has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoError {
    /// Linux answers EINVAL (bad argument, or the feature is absent on SI).
    Invalid,
    /// Linux answers ENOENT (e.g. SENSOR without DPM).
    NoEntry,
    /// Linux answers EFAULT (READ_MMR_REG outside the whitelist).
    Fault,
    /// A query Linux answers but this driver does not implement yet
    /// (the id is kept for logging); reported as EINVAL.
    Unsupported(u32),
}

impl InfoError {
    /// The errno to return.
    pub const fn errno(&self) -> i32 {
        match self {
            Self::Invalid | Self::Unsupported(_) => errno::EINVAL,
            Self::NoEntry => errno::ENOENT,
            Self::Fault => errno::EFAULT,
        }
    }
}

impl fmt::Display for InfoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => write!(f, "invalid INFO argument"),
            Self::NoEntry => write!(f, "INFO data not available"),
            Self::Fault => write!(f, "register not readable"),
            Self::Unsupported(q) => write!(f, "INFO query {q:#x} not implemented"),
        }
    }
}

/// Copy `answer` into the answer area of `payload` (after the header),
/// leaving the rest untouched as Linux's partial `copy_to_user` does.
pub fn write_answer(payload: &mut [u8], answer: &[u8]) -> Result<(), UapiError> {
    let req = decode_info(payload)?;
    let room = req.return_size as usize;
    let end = INFO_HEADER_BYTES + answer.len();
    match payload.get_mut(INFO_HEADER_BYTES..end) {
        Some(dst) if answer.len() <= room => {
            dst.copy_from_slice(answer);
            Ok(())
        }
        _ => Err(UapiError::LengthMismatch {
            expected: INFO_HEADER_BYTES + room,
            got: end,
        }),
    }
}

/// `bytes` cut to `return_size`: Linux's `min(size, sizeof(answer))` copy.
fn truncated(mut bytes: Vec<u8>, return_size: u32) -> Vec<u8> {
    bytes.truncate(return_size as usize);
    bytes
}
