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

//! DRM_AMDGPU_WAIT_CS (M5b2): the 32-byte `union drm_amdgpu_wait_cs` and
//! `amdgpu_gem_timeout` (amdgpu_gem.c), which turns the absolute
//! CLOCK_MONOTONIC timeout into what is left of it.
use super::UapiError;

/// `sizeof(union drm_amdgpu_wait_cs)`.
pub const WAIT_CS_BYTES: usize = 32;

/// `struct drm_amdgpu_wait_cs_in`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitCsIn {
    /// The job's handle (from CS).
    pub handle: u64,
    /// Absolute CLOCK_MONOTONIC deadline in ns.
    pub timeout: u64,
    /// AMDGPU_HW_IP_*.
    pub ip_type: u32,
    /// Instance.
    pub ip_instance: u32,
    /// Ring.
    pub ring: u32,
    /// Context.
    pub ctx_id: u32,
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    let mut w = [0u8; 4];
    if let Some(s) = b.get(off..off + 4) {
        w.copy_from_slice(s);
    }
    u32::from_le_bytes(w)
}

/// `struct drm_amdgpu_wait_cs_in`.
pub fn decode_wait_cs(payload: &[u8]) -> Result<WaitCsIn, UapiError> {
    if payload.len() != WAIT_CS_BYTES {
        return Err(UapiError::LengthMismatch {
            expected: WAIT_CS_BYTES,
            got: payload.len(),
        });
    }
    let u64_at =
        |off| u64::from(u32_at(payload, off)) | (u64::from(u32_at(payload, off + 4)) << 32);
    Ok(WaitCsIn {
        handle: u64_at(0),
        timeout: u64_at(8),
        ip_type: u32_at(payload, 16),
        ip_instance: u32_at(payload, 20),
        ring: u32_at(payload, 24),
        ctx_id: u32_at(payload, 28),
    })
}

/// `drm_amdgpu_wait_cs_out`: status 1 if the job was still busy at the
/// timeout, 0 if it is done; the rest of the union zeroed.
pub fn encode_wait_cs_out(payload: &mut [u8], busy: bool) -> Result<(), UapiError> {
    let got = payload.len();
    if got != WAIT_CS_BYTES {
        return Err(UapiError::LengthMismatch {
            expected: WAIT_CS_BYTES,
            got,
        });
    }
    payload.fill(0);
    if let Some(d) = payload.get_mut(..8) {
        d.copy_from_slice(&u64::from(busy).to_le_bytes());
    }
    Ok(())
}

/// `amdgpu_gem_timeout`: ns left until the absolute `timeout_ns` at
/// `now_ns`; `None` (forever) when it is negative as an i64.
pub fn remaining_ns(timeout_ns: u64, now_ns: u64) -> Option<u64> {
    if (timeout_ns as i64) < 0 {
        return None;
    }
    Some(timeout_ns.saturating_sub(now_ns))
}
