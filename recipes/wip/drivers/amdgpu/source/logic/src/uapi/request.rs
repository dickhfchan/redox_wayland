/*
 * Copyright 2000 Precision Insight, Inc., Cedar Park, Texas.
 * Copyright 2000 VA Linux Systems, Inc., Fremont, California.
 * Copyright 2002 Tungsten Graphics, Inc., Cedar Park, Texas.
 * Copyright 2014 Advanced Micro Devices, Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! Decoding the INFO request.
//!
//! Wire format (Redox, until a libc marshaller exists): the 32-byte
//! `struct drm_amdgpu_info` of amdgpu_drm.h (MIT, notice above) —
//! `return_pointer` u64 at 0 (ignored), `return_size` u32 at 8, `query`
//! u32 at 12, the 16-byte union at 16 — immediately followed by
//! `return_size` bytes for the answer.
use super::abi::*;
use super::UapiError;

/// sizeof(struct drm_amdgpu_info): 8 + 4 + 4 + 16.
pub const INFO_HEADER_BYTES: usize = 32;

/// Largest `return_size` accepted (64 KiB; the biggest answer the driver
/// gives is DEV_INFO's 440 bytes, READ_MMR_REG's 512).
pub const MAX_RETURN_SIZE: u32 = 64 * 1024;

/// `read_mmr_reg` of the union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadMmrReg {
    /// First register (dword index).
    pub dword_offset: u32,
    /// Number of consecutive registers.
    pub count: u32,
    /// SE index in bits 7:0, SH index in bits 15:8; 0xff means all.
    pub instance: u32,
    /// Unused by Linux.
    pub flags: u32,
}

/// A decoded query with its union arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoQuery {
    /// AMDGPU_INFO_ACCEL_WORKING.
    AccelWorking,
    /// AMDGPU_INFO_CRTC_FROM_ID (`mode_crtc.id`).
    CrtcFromId {
        /// DRM CRTC object id.
        id: u32,
    },
    /// AMDGPU_INFO_HW_IP_INFO (`query_hw_ip`).
    HwIpInfo {
        /// AMDGPU_HW_IP_*.
        ip_type: u32,
        /// IP instance.
        ip_instance: u32,
    },
    /// AMDGPU_INFO_HW_IP_COUNT (`query_hw_ip.type`).
    HwIpCount {
        /// AMDGPU_HW_IP_*.
        ip_type: u32,
    },
    /// AMDGPU_INFO_TIMESTAMP.
    Timestamp,
    /// AMDGPU_INFO_FW_VERSION (`query_fw`).
    FwVersion {
        /// AMDGPU_INFO_FW_*.
        fw_type: u32,
        /// IP instance.
        ip_instance: u32,
        /// Engine index (MEC, SDMA, TA).
        index: u32,
    },
    /// AMDGPU_INFO_NUM_BYTES_MOVED.
    NumBytesMoved,
    /// AMDGPU_INFO_VRAM_USAGE.
    VramUsage,
    /// AMDGPU_INFO_GTT_USAGE.
    GttUsage,
    /// AMDGPU_INFO_GDS_CONFIG.
    GdsConfig,
    /// AMDGPU_INFO_VRAM_GTT.
    VramGtt,
    /// AMDGPU_INFO_READ_MMR_REG.
    ReadMmrReg(ReadMmrReg),
    /// AMDGPU_INFO_DEV_INFO.
    DevInfo,
    /// AMDGPU_INFO_VIS_VRAM_USAGE.
    VisVramUsage,
    /// AMDGPU_INFO_NUM_EVICTIONS.
    NumEvictions,
    /// AMDGPU_INFO_MEMORY.
    Memory,
    /// AMDGPU_INFO_VCE_CLOCK_TABLE.
    VceClockTable,
    /// AMDGPU_INFO_VBIOS (`vbios_info`).
    Vbios {
        /// AMDGPU_INFO_VBIOS_*.
        vbios_type: u32,
        /// Offset for VBIOS_IMAGE.
        offset: u32,
    },
    /// AMDGPU_INFO_NUM_HANDLES (`query_hw_ip.type`).
    NumHandles {
        /// AMDGPU_HW_IP_*.
        ip_type: u32,
    },
    /// AMDGPU_INFO_SENSOR (`sensor_info.type`).
    Sensor {
        /// AMDGPU_INFO_SENSOR_*.
        sensor_type: u32,
    },
    /// AMDGPU_INFO_NUM_VRAM_CPU_PAGE_FAULTS.
    NumVramCpuPageFaults,
    /// AMDGPU_INFO_VRAM_LOST_COUNTER.
    VramLostCounter,
    /// AMDGPU_INFO_RAS_ENABLED_FEATURES.
    RasEnabledFeatures,
    /// AMDGPU_INFO_VIDEO_CAPS (`video_cap.type`).
    VideoCaps {
        /// AMDGPU_INFO_VIDEO_CAPS_DECODE or _ENCODE.
        cap_type: u32,
    },
    /// AMDGPU_INFO_MAX_IBS.
    MaxIbs,
    /// AMDGPU_INFO_GPUVM_FAULT.
    GpuvmFault,
}

impl InfoQuery {
    /// The AMDGPU_INFO_* id.
    pub const fn id(&self) -> u32 {
        match self {
            Self::AccelWorking => AMDGPU_INFO_ACCEL_WORKING,
            Self::CrtcFromId { .. } => AMDGPU_INFO_CRTC_FROM_ID,
            Self::HwIpInfo { .. } => AMDGPU_INFO_HW_IP_INFO,
            Self::HwIpCount { .. } => AMDGPU_INFO_HW_IP_COUNT,
            Self::Timestamp => AMDGPU_INFO_TIMESTAMP,
            Self::FwVersion { .. } => AMDGPU_INFO_FW_VERSION,
            Self::NumBytesMoved => AMDGPU_INFO_NUM_BYTES_MOVED,
            Self::VramUsage => AMDGPU_INFO_VRAM_USAGE,
            Self::GttUsage => AMDGPU_INFO_GTT_USAGE,
            Self::GdsConfig => AMDGPU_INFO_GDS_CONFIG,
            Self::VramGtt => AMDGPU_INFO_VRAM_GTT,
            Self::ReadMmrReg(_) => AMDGPU_INFO_READ_MMR_REG,
            Self::DevInfo => AMDGPU_INFO_DEV_INFO,
            Self::VisVramUsage => AMDGPU_INFO_VIS_VRAM_USAGE,
            Self::NumEvictions => AMDGPU_INFO_NUM_EVICTIONS,
            Self::Memory => AMDGPU_INFO_MEMORY,
            Self::VceClockTable => AMDGPU_INFO_VCE_CLOCK_TABLE,
            Self::Vbios { .. } => AMDGPU_INFO_VBIOS,
            Self::NumHandles { .. } => AMDGPU_INFO_NUM_HANDLES,
            Self::Sensor { .. } => AMDGPU_INFO_SENSOR,
            Self::NumVramCpuPageFaults => AMDGPU_INFO_NUM_VRAM_CPU_PAGE_FAULTS,
            Self::VramLostCounter => AMDGPU_INFO_VRAM_LOST_COUNTER,
            Self::RasEnabledFeatures => AMDGPU_INFO_RAS_ENABLED_FEATURES,
            Self::VideoCaps { .. } => AMDGPU_INFO_VIDEO_CAPS,
            Self::MaxIbs => AMDGPU_INFO_MAX_IBS,
            Self::GpuvmFault => AMDGPU_INFO_GPUVM_FAULT,
        }
    }
}

/// A validated INFO request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InfoRequest {
    /// Bytes the caller has room for (1..=[`MAX_RETURN_SIZE`]).
    pub return_size: u32,
    /// The query.
    pub query: InfoQuery,
}

fn le32(payload: &[u8], offset: usize) -> u32 {
    let mut b = [0u8; 4];
    if let Some(src) = payload.get(offset..offset + 4) {
        b.copy_from_slice(src);
    }
    u32::from_le_bytes(b)
}

/// Decode an INFO payload. Every length is untrusted: the payload must be
/// exactly the header plus `return_size` bytes, and `return_size` must be
/// 1..=[`MAX_RETURN_SIZE`].
pub fn decode_info(payload: &[u8]) -> Result<InfoRequest, UapiError> {
    if payload.len() < INFO_HEADER_BYTES {
        return Err(UapiError::Truncated { len: payload.len() });
    }
    let return_size = le32(payload, 8);
    let query = le32(payload, 12);
    if return_size == 0 {
        return Err(UapiError::ZeroReturnSize);
    }
    if return_size > MAX_RETURN_SIZE {
        return Err(UapiError::ReturnSizeTooLarge(return_size));
    }
    let expected = INFO_HEADER_BYTES + return_size as usize;
    if payload.len() != expected {
        return Err(UapiError::LengthMismatch {
            expected,
            got: payload.len(),
        });
    }
    let u = [
        le32(payload, 16),
        le32(payload, 20),
        le32(payload, 24),
        le32(payload, 28),
    ];
    let query = decode_query(query, u)?;
    Ok(InfoRequest { return_size, query })
}

fn decode_query(query: u32, [a, b, c, d]: [u32; 4]) -> Result<InfoQuery, UapiError> {
    use InfoQuery as Q;
    Ok(match query {
        AMDGPU_INFO_ACCEL_WORKING => Q::AccelWorking,
        AMDGPU_INFO_CRTC_FROM_ID => Q::CrtcFromId { id: a },
        AMDGPU_INFO_HW_IP_INFO => Q::HwIpInfo {
            ip_type: a,
            ip_instance: b,
        },
        AMDGPU_INFO_HW_IP_COUNT => Q::HwIpCount { ip_type: a },
        AMDGPU_INFO_TIMESTAMP => Q::Timestamp,
        AMDGPU_INFO_FW_VERSION => Q::FwVersion {
            fw_type: a,
            ip_instance: b,
            index: c,
        },
        AMDGPU_INFO_NUM_BYTES_MOVED => Q::NumBytesMoved,
        AMDGPU_INFO_VRAM_USAGE => Q::VramUsage,
        AMDGPU_INFO_GTT_USAGE => Q::GttUsage,
        AMDGPU_INFO_GDS_CONFIG => Q::GdsConfig,
        AMDGPU_INFO_VRAM_GTT => Q::VramGtt,
        AMDGPU_INFO_READ_MMR_REG => Q::ReadMmrReg(ReadMmrReg {
            dword_offset: a,
            count: b,
            instance: c,
            flags: d,
        }),
        AMDGPU_INFO_DEV_INFO => Q::DevInfo,
        AMDGPU_INFO_VIS_VRAM_USAGE => Q::VisVramUsage,
        AMDGPU_INFO_NUM_EVICTIONS => Q::NumEvictions,
        AMDGPU_INFO_MEMORY => Q::Memory,
        AMDGPU_INFO_VCE_CLOCK_TABLE => Q::VceClockTable,
        AMDGPU_INFO_VBIOS => Q::Vbios {
            vbios_type: a,
            offset: b,
        },
        AMDGPU_INFO_NUM_HANDLES => Q::NumHandles { ip_type: a },
        AMDGPU_INFO_SENSOR => Q::Sensor { sensor_type: a },
        AMDGPU_INFO_NUM_VRAM_CPU_PAGE_FAULTS => Q::NumVramCpuPageFaults,
        AMDGPU_INFO_VRAM_LOST_COUNTER => Q::VramLostCounter,
        AMDGPU_INFO_RAS_ENABLED_FEATURES => Q::RasEnabledFeatures,
        AMDGPU_INFO_VIDEO_CAPS => Q::VideoCaps { cap_type: a },
        AMDGPU_INFO_MAX_IBS => Q::MaxIbs,
        AMDGPU_INFO_GPUVM_FAULT => Q::GpuvmFault,
        other => return Err(UapiError::UnknownQuery(other)),
    })
}
