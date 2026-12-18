// Copyright 2014 Advanced Micro Devices, Inc. (include/uapi/drm/amdgpu_drm.h)
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the "Software"),
// to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense,
// and/or sell copies of the Software, and to permit persons to whom the
// Software is furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
// THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
// OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
// ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
// OTHER DEALINGS IN THE SOFTWARE.

//! DRM_AMDGPU_GEM_METADATA and DRM_AMDGPU_GEM_OP (M5c1):
//! `amdgpu_gem_metadata_ioctl` and `amdgpu_gem_op_ioctl` (amdgpu_gem.c)
//! with `amdgpu_bo_set_tiling_flags` / `_set_metadata` / `_get_metadata`
//! (amdgpu_object.c). The BO lookup (ENOENT) is the caller's. GEM_OP's
//! GET_GEM_CREATE_INFO answers through a pointer in Linux; in the Redox
//! format the 32-byte `drm_amdgpu_gem_create_in` follows the 16-byte
//! struct and relibc copies it back.
use alloc::vec::Vec;

use super::{errno, UapiError};
use crate::gem::{domain, GemCreateIn};

/// `sizeof(struct drm_amdgpu_gem_metadata)`.
pub const GEM_METADATA_BYTES: usize = 288;
/// `sizeof(struct drm_amdgpu_gem_op)`.
pub const GEM_OP_BYTES: usize = 16;
/// `sizeof(drm_amdgpu_gem_metadata.data.data)`.
const META_DATA_BYTES: usize = 256;
/// Offset of `data.data`.
const META_DATA_AT: usize = 28;
/// AMDGPU_TILING_TILE_SPLIT: bits 11:9.
const TILE_SPLIT_SHIFT: u32 = 9;

/// A BO's tiling flags and UMD metadata blob.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoMeta {
    /// `bo->metadata_flags`.
    pub flags: u64,
    /// `bo->tiling_flags`.
    pub tiling_info: u64,
    /// `bo->metadata` (at most 256 bytes).
    pub data: Vec<u8>,
}

/// AMDGPU_GEM_METADATA_OP_*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaOp {
    /// GET_METADATA (2).
    Get,
    /// SET_METADATA (1).
    Set,
    /// Anything else.
    Other(u32),
}

/// A decoded GEM_METADATA request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaRequest {
    /// GEM handle.
    pub handle: u32,
    /// What to do.
    pub op: MetaOp,
    /// SET: flags.
    pub flags: u64,
    /// SET: tiling flags.
    pub tiling_info: u64,
    /// SET: blob size.
    pub data_size_bytes: u32,
    /// SET: the 256-byte blob area.
    pub data: Vec<u8>,
}

/// GEM_OP operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GemOp {
    /// AMDGPU_GEM_OP_GET_GEM_CREATE_INFO.
    GetCreateInfo,
    /// AMDGPU_GEM_OP_SET_PLACEMENT with the domains.
    SetPlacement(u64),
    /// Anything else.
    Other(u32),
}

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaError {
    /// -EINVAL.
    Invalid,
}

impl MetaError {
    /// The errno to return.
    pub const fn errno(self) -> i32 {
        errno::EINVAL
    }
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    let mut w = [0u8; 4];
    if let Some(s) = b.get(off..off + 4) {
        w.copy_from_slice(s);
    }
    u32::from_le_bytes(w)
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from(u32_at(b, off)) | (u64::from(u32_at(b, off + 4)) << 32)
}

fn put(p: &mut [u8], off: usize, v: &[u8]) {
    if let Some(d) = p.get_mut(off..off + v.len()) {
        d.copy_from_slice(v);
    }
}

fn mismatch(expected: usize, got: usize) -> UapiError {
    UapiError::LengthMismatch { expected, got }
}

/// `struct drm_amdgpu_gem_metadata`.
pub fn decode_metadata(p: &[u8]) -> Result<MetaRequest, UapiError> {
    if p.len() != GEM_METADATA_BYTES {
        return Err(mismatch(GEM_METADATA_BYTES, p.len()));
    }
    let op = match u32_at(p, 4) {
        1 => MetaOp::Set,
        2 => MetaOp::Get,
        o => MetaOp::Other(o),
    };
    Ok(MetaRequest {
        handle: u32_at(p, 0),
        op,
        flags: u64_at(p, 8),
        tiling_info: u64_at(p, 16),
        data_size_bytes: u32_at(p, 24),
        data: p
            .get(META_DATA_AT..META_DATA_AT + META_DATA_BYTES)
            .map(<[u8]>::to_vec)
            .unwrap_or_default(),
    })
}

/// SET_METADATA: `amdgpu_bo_set_tiling_flags`, then `_set_metadata`.
pub fn set_metadata(bo: &mut BoMeta, r: &MetaRequest) -> Result<(), MetaError> {
    let size = r.data_size_bytes as usize;
    if size > META_DATA_BYTES {
        return Err(MetaError::Invalid);
    }
    // family <= AMDGPU_FAMILY_CZ: TILE_SPLIT above 6 is invalid.
    if (r.tiling_info >> TILE_SPLIT_SHIFT) & 0x7 > 6 {
        return Err(MetaError::Invalid);
    }
    bo.tiling_info = r.tiling_info;
    if size == 0 {
        bo.data.clear();
        return Ok(());
    }
    bo.data = r.data.get(..size).map(<[u8]>::to_vec).unwrap_or_default();
    bo.flags = r.flags;
    Ok(())
}

/// GET_METADATA's answer over the request (handle, op and the rest of
/// the blob area stay as sent).
pub fn encode_metadata(p: &mut [u8], bo: &BoMeta) -> Result<(), UapiError> {
    if p.len() != GEM_METADATA_BYTES {
        return Err(mismatch(GEM_METADATA_BYTES, p.len()));
    }
    put(p, 8, &bo.flags.to_le_bytes());
    put(p, 16, &bo.tiling_info.to_le_bytes());
    put(p, 24, &(bo.data.len() as u32).to_le_bytes());
    put(p, META_DATA_AT, &bo.data);
    Ok(())
}

/// `struct drm_amdgpu_gem_op` (+ room for GET_GEM_CREATE_INFO's answer).
pub fn decode_gem_op(p: &[u8]) -> Result<(u32, GemOp), UapiError> {
    let op = match u32_at(p, 4) {
        0 => GemOp::GetCreateInfo,
        1 => GemOp::SetPlacement(u64_at(p, 8)),
        o => GemOp::Other(o),
    };
    let want = match op {
        GemOp::GetCreateInfo => GEM_OP_BYTES + 32,
        _ => GEM_OP_BYTES,
    };
    if p.len() != want {
        return Err(mismatch(want, p.len()));
    }
    Ok((u32_at(p, 0), op))
}

/// GET_GEM_CREATE_INFO's answer after the struct.
pub fn encode_create_info(p: &mut [u8], info: &GemCreateIn) -> Result<(), UapiError> {
    if p.len() != GEM_OP_BYTES + 32 {
        return Err(mismatch(GEM_OP_BYTES + 32, p.len()));
    }
    put(p, 16, &info.bo_size.to_le_bytes());
    put(p, 24, &info.alignment.to_le_bytes());
    put(p, 32, &info.domains.to_le_bytes());
    put(p, 40, &info.domain_flags.to_le_bytes());
    Ok(())
}

/// What a GEM_OP does: `Some(domains)` for SET_PLACEMENT's new preferred
/// domains, `None` for GET_GEM_CREATE_INFO.
pub fn gem_op(op: GemOp) -> Result<Option<u64>, MetaError> {
    match op {
        GemOp::GetCreateInfo => Ok(None),
        GemOp::SetPlacement(v) => Ok(Some(v & (domain::VRAM | domain::GTT | domain::CPU))),
        GemOp::Other(_) => Err(MetaError::Invalid),
    }
}
