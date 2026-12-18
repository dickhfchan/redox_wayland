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

//! DRM_AMDGPU_CS (M5b2) in the Redox flattened format: Linux passes a
//! pointer to an array of pointers to chunks (and a BO_HANDLES chunk
//! points at its entries); a scheme call carries one buffer, so relibc
//! (M5c) lays them out inline: the 24-byte `drm_amdgpu_cs_in` (its
//! `chunks` pointer ignored), then per chunk `chunk_id`, `length_dw` and
//! `length_dw` dwords; BO_HANDLES data is `drm_amdgpu_bo_list_in` then
//! `bo_number` entries of `bo_info_size` bytes. `out.handle` overwrites
//! the first 8 bytes. Bytes that do not parse are EFAULT (Linux:
//! `copy_from_user`); the checks of `amdgpu_cs_pass1`, `amdgpu_cs_p1_ib`
//! and `amdgpu_bo_create_list_entry_array` are EINVAL as there. Only gfx
//! ring 0 takes jobs. SYNCOBJ_IN and SYNCOBJ_OUT list binary syncobj
//! handles (M5c2b2); the timeline chunks wait for M5c2b4. A FENCE chunk
//! names the user fence (`amdgpu_cs_p1_user_fence`); its BO is the
//! caller's.
use alloc::vec::Vec;

use super::abi::{AMDGPU_HW_IP_GFX, AMDGPU_HW_IP_NUM};
use super::{errno, UapiError};

/// `sizeof(struct drm_amdgpu_cs_in)`.
pub const CS_IN_BYTES: usize = 24;
/// `amdgpu_ring_max_ibs(AMDGPU_RING_TYPE_GFX)`.
const MAX_GFX_IBS: usize = 192;
/// `sizeof(struct drm_amdgpu_cs_chunk_ib)` in dwords.
const IB_CHUNK_DW: usize = 8;
/// `sizeof(struct drm_amdgpu_bo_list_in)`.
const BO_LIST_IN_BYTES: usize = 24;
/// `sizeof(struct drm_amdgpu_cs_chunk_dep)`.
const DEP_BYTES: usize = 24;

/// AMDGPU_CHUNK_ID_*.
pub mod chunk {
    /// An IB.
    pub const IB: u32 = 0x01;
    /// A user fence.
    pub const FENCE: u32 = 0x02;
    /// Jobs to wait for.
    pub const DEPENDENCIES: u32 = 0x03;
    /// Syncobjs to wait for.
    pub const SYNCOBJ_IN: u32 = 0x04;
    /// Syncobjs to signal.
    pub const SYNCOBJ_OUT: u32 = 0x05;
    /// The BOs the job uses.
    pub const BO_HANDLES: u32 = 0x06;
    /// Jobs to wait to be scheduled.
    pub const SCHEDULED_DEPENDENCIES: u32 = 0x07;
    /// Timeline syncobj points to wait for.
    pub const SYNCOBJ_TIMELINE_WAIT: u32 = 0x08;
    /// Timeline syncobj points to signal.
    pub const SYNCOBJ_TIMELINE_SIGNAL: u32 = 0x09;
    /// GFX11 shadow buffers.
    pub const CP_GFX_SHADOW: u32 = 0x0a;
}

/// AMDGPU_IB_FLAG_CE: a constant-engine IB.
pub const IB_FLAG_CE: u32 = 1 << 0;
/// AMDGPU_IB_FLAG_PREAMBLE: skipped when the context did not change.
pub const IB_FLAG_PREAMBLE: u32 = 1 << 1;

/// `struct drm_amdgpu_cs_chunk_ib`, checked to be gfx ring 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IbChunk {
    /// AMDGPU_IB_FLAG_*.
    pub flags: u32,
    /// GPU virtual address.
    pub va_start: u64,
    /// Bytes.
    pub ib_bytes: u32,
}

/// `struct drm_amdgpu_cs_chunk_dep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dep {
    /// AMDGPU_HW_IP_*.
    pub ip_type: u32,
    /// Instance.
    pub ip_instance: u32,
    /// Ring.
    pub ring: u32,
    /// Context of the job.
    pub ctx_id: u32,
    /// Its handle.
    pub handle: u64,
}

/// A decoded submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsRequest {
    /// Context.
    pub ctx_id: u32,
    /// The IBs, in order.
    pub ibs: Vec<IbChunk>,
    /// GEM handles from the BO_HANDLES chunk.
    pub bo_handles: Vec<u32>,
    /// DEPENDENCIES and SCHEDULED_DEPENDENCIES.
    pub deps: Vec<Dep>,
    /// The FENCE chunk.
    pub user_fence: Option<UserFence>,
    /// SYNCOBJ_IN: syncobjs whose fences the job waits for.
    pub syncobj_in: Vec<u32>,
    /// SYNCOBJ_OUT: syncobjs that get the job's fence.
    pub syncobj_out: Vec<u32>,
}

/// `struct drm_amdgpu_cs_chunk_fence`: where the job's handle is written
/// (64 bits) once it completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserFence {
    /// GEM handle of the fence BO.
    pub handle: u32,
    /// Byte offset in it.
    pub offset: u32,
}

/// `amdgpu_cs_p1_user_fence`'s check of the BO: exactly one page, the
/// 8-byte write inside it. Also 8-byte aligned, which Linux leaves to the
/// UMD (EVENT_WRITE_EOP drops the low address bits; Mesa and libdrm use
/// multiples of 8).
pub fn check_user_fence(bo_size: u64, offset: u32) -> Result<(), CsError> {
    if bo_size != 4096 || u64::from(offset) > bo_size - 8 || !offset.is_multiple_of(8) {
        return Err(CsError::Invalid);
    }
    Ok(())
}

/// Why CS was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsError {
    /// Bytes that do not parse (Linux: a faulting copy).
    Fault,
    /// -EINVAL.
    Invalid,
    /// -ENOENT: an unknown BO list (no BO_LIST ioctl here) or handle.
    NoEntry,
    /// A chunk not implemented yet (EINVAL); the id is kept for logs.
    Unsupported(u32),
}

impl CsError {
    /// The errno to return.
    pub const fn errno(self) -> i32 {
        match self {
            Self::Fault => errno::EFAULT,
            Self::Invalid | Self::Unsupported(_) => errno::EINVAL,
            Self::NoEntry => errno::ENOENT,
        }
    }
}

fn u32_at(b: &[u8], off: usize) -> Result<u32, CsError> {
    let s = b.get(off..off + 4).ok_or(CsError::Fault)?;
    let mut w = [0u8; 4];
    w.copy_from_slice(s);
    Ok(u32::from_le_bytes(w))
}

fn u64_at(b: &[u8], off: usize) -> Result<u64, CsError> {
    Ok(u64::from(u32_at(b, off)?) | (u64::from(u32_at(b, off + 4)?) << 32))
}

/// `amdgpu_ctx_get_entity` for the rings that take jobs: gfx 0 only.
pub fn check_ring(ip_type: u32, ip_instance: u32, ring: u32) -> Result<(), CsError> {
    if ip_type >= AMDGPU_HW_IP_NUM || ip_instance != 0 || ip_type != AMDGPU_HW_IP_GFX || ring != 0 {
        return Err(CsError::Invalid);
    }
    Ok(())
}

fn ib_chunk(d: &[u8]) -> Result<IbChunk, CsError> {
    if d.len() < IB_CHUNK_DW * 4 {
        return Err(CsError::Invalid);
    }
    check_ring(u32_at(d, 20)?, u32_at(d, 24)?, u32_at(d, 28)?)?;
    Ok(IbChunk {
        flags: u32_at(d, 4)?,
        va_start: u64_at(d, 8)?,
        ib_bytes: u32_at(d, 16)?,
    })
}

/// `amdgpu_bo_create_list_entry_array` on the inline entries.
fn bo_handles(d: &[u8]) -> Result<Vec<u32>, CsError> {
    if d.len() < BO_LIST_IN_BYTES {
        return Err(CsError::Invalid);
    }
    let number = u32_at(d, 8)? as usize;
    let size = u32_at(d, 12)? as usize;
    if number > 0 && size < 4 {
        return Err(CsError::Invalid);
    }
    let entries = d.get(BO_LIST_IN_BYTES..).ok_or(CsError::Fault)?;
    if number.checked_mul(size) != Some(entries.len()) {
        return Err(CsError::Fault);
    }
    (0..number).map(|i| u32_at(entries, i * size)).collect()
}

fn deps(d: &[u8], out: &mut Vec<Dep>) -> Result<(), CsError> {
    for e in d.chunks_exact(DEP_BYTES) {
        out.push(Dep {
            ip_type: u32_at(e, 0)?,
            ip_instance: u32_at(e, 4)?,
            ring: u32_at(e, 8)?,
            ctx_id: u32_at(e, 12)?,
            handle: u64_at(e, 16)?,
        });
    }
    Ok(())
}

fn sems(d: &[u8], out: &mut Vec<u32>) -> Result<(), CsError> {
    for e in d.chunks_exact(4) {
        out.push(u32_at(e, 0)?);
    }
    Ok(())
}

/// Decode and check a flattened CS payload. The context, the BO handles
/// and the dependencies' jobs are looked up by the caller.
pub fn decode_cs(payload: &[u8]) -> Result<CsRequest, CsError> {
    if payload.len() < CS_IN_BYTES {
        return Err(CsError::Fault);
    }
    let ctx_id = u32_at(payload, 0)?;
    let bo_list_handle = u32_at(payload, 4)?;
    let num_chunks = u32_at(payload, 8)?;
    if num_chunks == 0 {
        return Err(CsError::Invalid);
    }
    let mut req = CsRequest {
        ctx_id,
        ibs: Vec::new(),
        bo_handles: Vec::new(),
        deps: Vec::new(),
        user_fence: None,
        syncobj_in: Vec::new(),
        syncobj_out: Vec::new(),
    };
    let mut have_bo_chunk = false;
    let mut at = CS_IN_BYTES;
    for _ in 0..num_chunks {
        let id = u32_at(payload, at)?;
        let len = (u32_at(payload, at + 4)? as usize)
            .checked_mul(4)
            .ok_or(CsError::Fault)?;
        let start = at + 8;
        let end = start.checked_add(len).ok_or(CsError::Fault)?;
        let data = payload.get(start..end).ok_or(CsError::Fault)?;
        match id {
            chunk::IB => {
                req.ibs.push(ib_chunk(data)?);
                if req.ibs.len() > MAX_GFX_IBS {
                    return Err(CsError::Invalid);
                }
            }
            chunk::BO_HANDLES => {
                if have_bo_chunk {
                    return Err(CsError::Invalid);
                }
                req.bo_handles = bo_handles(data)?;
                have_bo_chunk = true;
            }
            chunk::DEPENDENCIES | chunk::SCHEDULED_DEPENDENCIES => deps(data, &mut req.deps)?,
            chunk::CP_GFX_SHADOW => {}
            chunk::FENCE => {
                if req.user_fence.is_some() || data.len() < 8 {
                    return Err(CsError::Invalid);
                }
                req.user_fence = Some(UserFence {
                    handle: u32_at(data, 0)?,
                    offset: u32_at(data, 4)?,
                });
            }
            // drm_amdgpu_cs_chunk_sem: a u32 handle each; a partial
            // entry is ignored, as Linux's division drops it.
            chunk::SYNCOBJ_IN => sems(data, &mut req.syncobj_in)?,
            chunk::SYNCOBJ_OUT => sems(data, &mut req.syncobj_out)?,
            chunk::SYNCOBJ_TIMELINE_WAIT | chunk::SYNCOBJ_TIMELINE_SIGNAL => {
                return Err(CsError::Unsupported(id))
            }
            _ => return Err(CsError::Invalid),
        }
        at = end;
    }
    if at != payload.len() {
        return Err(CsError::Fault);
    }
    if req.ibs.is_empty() || (bo_list_handle != 0 && have_bo_chunk) {
        return Err(CsError::Invalid);
    }
    if bo_list_handle != 0 {
        return Err(CsError::NoEntry);
    }
    Ok(req)
}

/// `drm_amdgpu_cs_out`: the job's handle over the first 8 bytes.
pub fn encode_cs_out(payload: &mut [u8], handle: u64) -> Result<(), UapiError> {
    let got = payload.len();
    match payload.get_mut(..8) {
        Some(d) if got >= CS_IN_BYTES => {
            d.copy_from_slice(&handle.to_le_bytes());
            Ok(())
        }
        _ => Err(UapiError::LengthMismatch {
            expected: CS_IN_BYTES,
            got,
        }),
    }
}
