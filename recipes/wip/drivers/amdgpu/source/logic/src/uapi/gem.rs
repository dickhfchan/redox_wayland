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

//! GEM_CREATE, GEM_MMAP and GEM_WAIT_IDLE in the Redox wire format (M5b1):
//! the payload is the ioctl's union from amdgpu_drm.h, decoded as its `in`
//! half and overwritten with the `out` half after zeroing it, as
//! `amdgpu_gem_create_ioctl`, `amdgpu_gem_mmap_ioctl` and
//! `amdgpu_gem_wait_idle_ioctl` do (`memset(args, 0, sizeof(*args))`).
//! Validation of the arguments themselves is `crate::gem`.
use super::UapiError;
use crate::gem::GemCreateIn;

/// `sizeof(union drm_amdgpu_gem_create)`: in is 4 x u64.
pub const GEM_CREATE_BYTES: usize = 32;
/// `sizeof(union drm_amdgpu_gem_mmap)`: in is u32 + pad, out a u64.
pub const GEM_MMAP_BYTES: usize = 8;
/// `sizeof(union drm_amdgpu_gem_wait_idle)`: in is u32, u32, u64.
pub const GEM_WAIT_IDLE_BYTES: usize = 16;

/// `struct drm_amdgpu_gem_wait_idle_in`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GemWaitIdleIn {
    /// GEM handle.
    pub handle: u32,
    /// Reserved (Linux ignores them).
    pub flags: u32,
    /// Absolute timeout in ns (`amdgpu_gem_timeout`).
    pub timeout: u64,
}

fn exact(payload: &[u8], expected: usize) -> Result<&[u8], UapiError> {
    if payload.len() == expected {
        Ok(payload)
    } else {
        Err(UapiError::LengthMismatch {
            expected,
            got: payload.len(),
        })
    }
}

fn exact_mut(payload: &mut [u8], expected: usize) -> Result<&mut [u8], UapiError> {
    let got = payload.len();
    if got == expected {
        Ok(payload)
    } else {
        Err(UapiError::LengthMismatch { expected, got })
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
    let mut w = [0u8; 8];
    if let Some(s) = b.get(off..off + 8) {
        w.copy_from_slice(s);
    }
    u64::from_le_bytes(w)
}

/// Zero `p` and write `v` at byte `off` (in bounds: callers checked the
/// union size).
fn put(p: &mut [u8], off: usize, v: &[u8]) {
    if let Some(dst) = p.get_mut(off..off + v.len()) {
        dst.copy_from_slice(v);
    }
}

/// `drm_amdgpu_gem_create_in`.
pub fn decode_gem_create(payload: &[u8]) -> Result<GemCreateIn, UapiError> {
    let p = exact(payload, GEM_CREATE_BYTES)?;
    Ok(GemCreateIn {
        bo_size: u64_at(p, 0),
        alignment: u64_at(p, 8),
        domains: u64_at(p, 16),
        domain_flags: u64_at(p, 24),
    })
}

/// `drm_amdgpu_gem_create_out`: the new handle, the rest zero.
pub fn encode_gem_create_out(payload: &mut [u8], handle: u32) -> Result<(), UapiError> {
    let p = exact_mut(payload, GEM_CREATE_BYTES)?;
    p.fill(0);
    put(p, 0, &handle.to_le_bytes());
    Ok(())
}

/// `drm_amdgpu_gem_mmap_in`: the handle (the pad is ignored, as in Linux).
pub fn decode_gem_mmap(payload: &[u8]) -> Result<u32, UapiError> {
    Ok(u32_at(exact(payload, GEM_MMAP_BYTES)?, 0))
}

/// `drm_amdgpu_gem_mmap_out`: the fake offset to pass to mmap.
pub fn encode_gem_mmap_out(payload: &mut [u8], addr_ptr: u64) -> Result<(), UapiError> {
    let p = exact_mut(payload, GEM_MMAP_BYTES)?;
    put(p, 0, &addr_ptr.to_le_bytes());
    Ok(())
}

/// `drm_amdgpu_gem_wait_idle_in`.
pub fn decode_gem_wait_idle(payload: &[u8]) -> Result<GemWaitIdleIn, UapiError> {
    let p = exact(payload, GEM_WAIT_IDLE_BYTES)?;
    Ok(GemWaitIdleIn {
        handle: u32_at(p, 0),
        flags: u32_at(p, 4),
        timeout: u64_at(p, 8),
    })
}

/// `drm_amdgpu_gem_wait_idle_out`: `status` 0 when idle (1 when busy at the
/// timeout), `domain` the BO's current domain.
pub fn encode_gem_wait_idle_out(
    payload: &mut [u8],
    status: u32,
    domain: u32,
) -> Result<(), UapiError> {
    let p = exact_mut(payload, GEM_WAIT_IDLE_BYTES)?;
    p.fill(0);
    put(p, 0, &status.to_le_bytes());
    put(p, 4, &domain.to_le_bytes());
    Ok(())
}
