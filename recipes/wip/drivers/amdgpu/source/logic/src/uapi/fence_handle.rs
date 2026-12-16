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

//! DRM_AMDGPU_FENCE_TO_HANDLE (M5c2b2): a job's fence as a syncobj, and
//! the 64-bit fence values amdgpud gives driver-graphics' syncobjs.
//!
//! `union drm_amdgpu_fence_to_handle` is 32 bytes: in = `drm_amdgpu_fence`
//! (ctx_id, ip_type, ip_instance, ring u32; seq_no u64), what u32, pad u32;
//! out = handle u32. `amdgpu_cs_fence_to_handle_ioctl` turns the job into
//! a syncobj, a syncobj fd or a sync_file fd. A scheme call cannot hand
//! back a new fd from a driver ioctl, so relibc asks for the syncobj
//! (GET_SYNCOBJ) and makes the fd itself with SYNCOBJ_HANDLE_TO_FD; the
//! driver refuses the fd kinds (EINVAL).
use super::UapiError;

/// `sizeof(union drm_amdgpu_fence_to_handle)`.
pub const FENCE_TO_HANDLE_BYTES: usize = 32;

/// AMDGPU_FENCE_TO_HANDLE_GET_*.
pub mod what {
    /// A syncobj handle.
    pub const GET_SYNCOBJ: u32 = 0;
    /// A syncobj fd (made by relibc).
    pub const GET_SYNCOBJ_FD: u32 = 1;
    /// A sync_file fd (made by relibc).
    pub const GET_SYNC_FILE_FD: u32 = 2;
}

/// The `in` half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FenceToHandleIn {
    /// Context of the job.
    pub ctx_id: u32,
    /// AMDGPU_HW_IP_*.
    pub ip_type: u32,
    /// Instance.
    pub ip_instance: u32,
    /// Ring.
    pub ring: u32,
    /// The job's handle (as CS returned it).
    pub seq_no: u64,
    /// AMDGPU_FENCE_TO_HANDLE_GET_*.
    pub what: u32,
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    let mut w = [0u8; 4];
    if let Some(s) = b.get(off..off + 4) {
        w.copy_from_slice(s);
    }
    u32::from_le_bytes(w)
}

fn exact(payload: &[u8]) -> Result<(), UapiError> {
    if payload.len() == FENCE_TO_HANDLE_BYTES {
        Ok(())
    } else {
        Err(UapiError::LengthMismatch {
            expected: FENCE_TO_HANDLE_BYTES,
            got: payload.len(),
        })
    }
}

/// Decode the request.
pub fn decode_fence_to_handle(payload: &[u8]) -> Result<FenceToHandleIn, UapiError> {
    exact(payload)?;
    Ok(FenceToHandleIn {
        ctx_id: u32_at(payload, 0),
        ip_type: u32_at(payload, 4),
        ip_instance: u32_at(payload, 8),
        ring: u32_at(payload, 12),
        seq_no: u64::from(u32_at(payload, 16)) | (u64::from(u32_at(payload, 20)) << 32),
        what: u32_at(payload, 24),
    })
}

/// The answer: Linux zeroes the union, then sets `out.handle`.
pub fn encode_fence_to_handle_out(payload: &mut [u8], handle: u32) -> Result<(), UapiError> {
    exact(payload)?;
    payload.fill(0);
    if let Some(d) = payload.get_mut(..4) {
        d.copy_from_slice(&handle.to_le_bytes());
    }
    Ok(())
}

/// The 64-bit value of ring fence `low`, given `latest`, the 64-bit value
/// of the last fence emitted: the largest value not above `latest` whose
/// low 32 bits are `low`. The ring's fences are 32-bit and wrap; a syncobj
/// may keep a fence for longer than 2^31 jobs, so it keeps the 64-bit
/// value and compares it with [`extend_seq`] of what the GPU wrote.
pub fn extend_seq(low: u32, latest: u64) -> u64 {
    let back = u64::from((latest as u32).wrapping_sub(low));
    latest.saturating_sub(back)
}
