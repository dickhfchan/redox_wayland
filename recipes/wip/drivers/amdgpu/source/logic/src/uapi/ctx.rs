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

//! DRM_AMDGPU_CTX (M5b2): the 16-byte `union drm_amdgpu_ctx` and
//! `amdgpu_ctx_ioctl` (amdgpu_ctx.c), plus the per-context job handles
//! of `amdgpu_ctx_add_fence` / `amdgpu_ctx_get_fence` ([`FenceWindow`]).
//! Contexts never hang or see a reset yet, so the state queries answer
//! zeros. Deviations: priorities above NORMAL are always EACCES (Redox
//! has no CAP_SYS_NICE or DRM master to grant them), and
//! SET_STABLE_PSTATE is EINVAL (no DPM). One window per context: only
//! the gfx ring takes jobs (Linux: one per entity).
use alloc::collections::{BTreeMap, VecDeque};

use super::{errno, UapiError};

/// `sizeof(union drm_amdgpu_ctx)`.
pub const CTX_BYTES: usize = 16;
/// `amdgpu_sched_jobs`: job handles remembered per context.
pub const SCHED_JOBS: u64 = 32;
/// AMDGPU_VM_MAX_NUM_CTX: context ids are 1..this.
const MAX_NUM_CTX: u32 = 4096;

/// AMDGPU_CTX_OP_*.
pub mod op {
    /// Allocate a context.
    pub const ALLOC: u32 = 1;
    /// Free one.
    pub const FREE: u32 = 2;
    /// Hang / reset state.
    pub const QUERY_STATE: u32 = 3;
    /// Reset flags.
    pub const QUERY_STATE2: u32 = 4;
    /// The stable power state.
    pub const GET_STABLE_PSTATE: u32 = 5;
    /// Set it.
    pub const SET_STABLE_PSTATE: u32 = 6;
}

/// AMDGPU_CTX_PRIORITY_* values; anything else counts as NORMAL.
const PRIORITIES: [i32; 6] = [-2048, -1023, -512, 0, 512, 1023];
const PRIORITY_NORMAL: i32 = 0;

/// `drm_amdgpu_ctx_in`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtxIn {
    /// AMDGPU_CTX_OP_*.
    pub op: u32,
    /// Must be 0 except for SET_STABLE_PSTATE.
    pub flags: u32,
    /// Context (not for ALLOC).
    pub ctx_id: u32,
    /// AMDGPU_CTX_PRIORITY_* (ALLOC).
    pub priority: i32,
}

/// `union drm_amdgpu_ctx_out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtxOut {
    /// Nothing (FREE): the union is zeroed.
    None,
    /// ALLOC.
    Alloc {
        /// The new context.
        ctx_id: u32,
    },
    /// QUERY_STATE / QUERY_STATE2.
    State {
        /// AMDGPU_CTX_QUERY2_FLAGS_*.
        flags: u64,
        /// Hangs (unused by Linux).
        hangs: u32,
        /// AMDGPU_CTX_*_RESET.
        reset_status: u32,
    },
    /// GET_STABLE_PSTATE.
    Pstate {
        /// AMDGPU_CTX_STABLE_PSTATE_*.
        flags: u32,
    },
}

/// Why CTX (or a handle lookup) was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtxError {
    /// -EINVAL.
    Invalid,
    /// -EACCES: a priority above NORMAL.
    Access,
    /// -ENOSPC: no context id left.
    NoSpace,
}

impl CtxError {
    /// The errno to return.
    pub const fn errno(self) -> i32 {
        match self {
            Self::Invalid => errno::EINVAL,
            Self::Access => errno::EACCES,
            Self::NoSpace => errno::ENOSPC,
        }
    }
}

/// The job handles of one context: 1, 2, ...; the ring fence of each of
/// the last [`SCHED_JOBS`].
#[derive(Debug, Clone)]
pub struct FenceWindow {
    /// The next handle (Linux: `centity->sequence`).
    next: u64,
    recent: VecDeque<(u64, u32)>,
}

impl Default for FenceWindow {
    fn default() -> Self {
        Self {
            next: 1,
            recent: VecDeque::new(),
        }
    }
}

impl FenceWindow {
    /// No jobs yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The handle the next [`Self::push`] returns (the user fence's value).
    pub fn next_handle(&self) -> u64 {
        self.next
    }

    /// Record a job fenced by `ring_seq`; returns its handle.
    pub fn push(&mut self, ring_seq: u32) -> u64 {
        let handle = self.next;
        self.next += 1;
        if self.recent.len() as u64 >= SCHED_JOBS {
            self.recent.pop_front();
        }
        self.recent.push_back((handle, ring_seq));
        handle
    }

    /// `amdgpu_ctx_get_fence`: the ring fence of `handle` (`u64::MAX`: the
    /// latest); `None` for one too old to remember (it has signaled), or
    /// for 0; EINVAL for one not issued yet.
    pub fn lookup(&self, handle: u64) -> Result<Option<u32>, CtxError> {
        let h = if handle == u64::MAX {
            self.next - 1
        } else {
            handle
        };
        if h >= self.next {
            return Err(CtxError::Invalid);
        }
        if h.saturating_add(SCHED_JOBS) < self.next {
            return Ok(None);
        }
        Ok(self
            .recent
            .iter()
            .find(|&&(k, _)| k == h)
            .map(|&(_, seq)| seq))
    }
}

/// A client's contexts.
#[derive(Debug, Clone, Default)]
pub struct CtxTable {
    ctxs: BTreeMap<u32, FenceWindow>,
}

impl CtxTable {
    /// No contexts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Context `id`'s job handles.
    pub fn get(&self, id: u32) -> Option<&FenceWindow> {
        self.ctxs.get(&id)
    }

    /// Mutable [`Self::get`].
    pub fn get_mut(&mut self, id: u32) -> Option<&mut FenceWindow> {
        self.ctxs.get_mut(&id)
    }

    /// Every context's job handles.
    pub fn windows(&self) -> impl Iterator<Item = &FenceWindow> {
        self.ctxs.values()
    }

    /// `idr_alloc(.., 1, AMDGPU_VM_MAX_NUM_CTX)`: the lowest free id.
    fn alloc(&mut self) -> Result<u32, CtxError> {
        // Keys are sorted: the first id that differs from its position.
        let mut id = 1;
        for &k in self.ctxs.keys() {
            if k != id {
                break;
            }
            id += 1;
        }
        if id >= MAX_NUM_CTX {
            return Err(CtxError::NoSpace);
        }
        self.ctxs.insert(id, FenceWindow::new());
        Ok(id)
    }
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    let mut w = [0u8; 4];
    if let Some(s) = b.get(off..off + 4) {
        w.copy_from_slice(s);
    }
    u32::from_le_bytes(w)
}

/// `drm_amdgpu_ctx_in`.
pub fn decode_ctx(payload: &[u8]) -> Result<CtxIn, UapiError> {
    if payload.len() != CTX_BYTES {
        return Err(UapiError::LengthMismatch {
            expected: CTX_BYTES,
            got: payload.len(),
        });
    }
    Ok(CtxIn {
        op: u32_at(payload, 0),
        flags: u32_at(payload, 4),
        ctx_id: u32_at(payload, 8),
        priority: u32_at(payload, 12) as i32,
    })
}

/// Zero the union and write `out`.
pub fn encode_ctx_out(payload: &mut [u8], out: &CtxOut) -> Result<(), UapiError> {
    let got = payload.len();
    if got != CTX_BYTES {
        return Err(UapiError::LengthMismatch {
            expected: CTX_BYTES,
            got,
        });
    }
    let p = payload;
    p.fill(0);
    let mut put = |off: usize, v: &[u8]| {
        if let Some(d) = p.get_mut(off..off + v.len()) {
            d.copy_from_slice(v);
        }
    };
    match *out {
        CtxOut::None => {}
        CtxOut::Alloc { ctx_id } => put(0, &ctx_id.to_le_bytes()),
        CtxOut::State {
            flags,
            hangs,
            reset_status,
        } => {
            put(0, &flags.to_le_bytes());
            put(8, &hangs.to_le_bytes());
            put(12, &reset_status.to_le_bytes());
        }
        CtxOut::Pstate { flags } => put(0, &flags.to_le_bytes()),
    }
    Ok(())
}

/// `amdgpu_ctx_ioctl`.
pub fn ctx_ioctl(t: &mut CtxTable, a: &CtxIn) -> Result<CtxOut, CtxError> {
    let priority = if PRIORITIES.contains(&a.priority) {
        a.priority
    } else {
        PRIORITY_NORMAL
    };
    let exists = || t.ctxs.contains_key(&a.ctx_id);
    match a.op {
        op::ALLOC | op::FREE | op::QUERY_STATE | op::QUERY_STATE2 | op::GET_STABLE_PSTATE
            if a.flags != 0 =>
        {
            Err(CtxError::Invalid)
        }
        op::ALLOC => {
            if priority > PRIORITY_NORMAL {
                return Err(CtxError::Access);
            }
            Ok(CtxOut::Alloc { ctx_id: t.alloc()? })
        }
        op::FREE => t
            .ctxs
            .remove(&a.ctx_id)
            .map(|_| CtxOut::None)
            .ok_or(CtxError::Invalid),
        op::QUERY_STATE | op::QUERY_STATE2 if exists() => Ok(CtxOut::State {
            flags: 0,
            hangs: 0,
            reset_status: 0,
        }),
        op::GET_STABLE_PSTATE if exists() => Ok(CtxOut::Pstate { flags: 0 }),
        _ => Err(CtxError::Invalid),
    }
}
