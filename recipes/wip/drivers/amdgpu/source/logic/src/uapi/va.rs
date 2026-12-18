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

//! DRM_AMDGPU_GEM_VA (M5b2): the 40-byte `struct drm_amdgpu_gem_va` of
//! Linux v6.12 and the argument checks of `amdgpu_gem_va_ioctl` and
//! `amdgpu_vm_verify_parameters` (amdgpu_gem.c, amdgpu_vm.c), in their
//! order. What needs the BO (its size, the handle lookup) or the VM's
//! mappings (overlap, unmap by start) is the caller's, with
//! [`crate::vm::space`]. Deviation: PRT mappings are refused (EINVAL);
//! SI PRT support (`gmc_v6_0_set_prt`) is not implemented.
use super::{errno, UapiError};

/// `sizeof(struct drm_amdgpu_gem_va)`.
pub const GEM_VA_BYTES: usize = 40;

/// AMDGPU_VA_OP_*.
pub mod op {
    /// Map a BO range.
    pub const MAP: u32 = 1;
    /// Unmap the BO's mapping starting at the address.
    pub const UNMAP: u32 = 2;
    /// Unmap whatever is in the range.
    pub const CLEAR: u32 = 3;
    /// CLEAR, then MAP.
    pub const REPLACE: u32 = 4;
}

/// AMDGPU_VM_DELAY_UPDATE.
const DELAY_UPDATE: u32 = 1 << 0;
/// READABLE | WRITEABLE | EXECUTABLE.
const PAGE_RWX: u32 = (1 << 1) | (1 << 2) | (1 << 3);
/// AMDGPU_VM_PAGE_PRT.
const PAGE_PRT: u32 = 1 << 4;
/// AMDGPU_VM_MTYPE_MASK.
const MTYPE_MASK: u32 = 0xF << 5;
/// AMDGPU_VM_PAGE_NOALLOC.
const PAGE_NOALLOC: u32 = 1 << 9;
const VALID_FLAGS: u32 = DELAY_UPDATE | PAGE_RWX | MTYPE_MASK | PAGE_NOALLOC;
const PRT_FLAGS: u32 = DELAY_UPDATE | PAGE_PRT;

/// AMDGPU_VA_RESERVED_BOTTOM.
pub const VA_RESERVED_BOTTOM: u64 = 1 << 16;
/// AMDGPU_VA_RESERVED_TOP: TRAP (8 KiB) + SEQ64 (2 MiB) + CSA (2 MiB).
pub const VA_RESERVED_TOP: u64 = (2 << 12) + (2 << 20) + (2 << 20);
const GMC_HOLE_START: u64 = 0x0000_8000_0000_0000;
const GMC_HOLE_END: u64 = 0xffff_8000_0000_0000;
const GMC_HOLE_MASK: u64 = 0x0000_ffff_ffff_ffff;
const PAGE: u64 = 4096;

/// `struct drm_amdgpu_gem_va`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GemVaIn {
    /// GEM handle (unused by CLEAR).
    pub handle: u32,
    /// AMDGPU_VA_OP_*.
    pub operation: u32,
    /// AMDGPU_VM_* flags.
    pub flags: u32,
    /// GPU virtual address.
    pub va_address: u64,
    /// Offset into the BO.
    pub offset_in_bo: u64,
    /// Bytes.
    pub map_size: u64,
}

/// The VM's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaLimits {
    /// `adev->vm_manager.max_pfn`.
    pub max_pfn: u64,
}

/// A BO range to map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaRange {
    /// GEM handle.
    pub handle: u32,
    /// GPU virtual address.
    pub va: u64,
    /// Offset into the BO.
    pub offset: u64,
    /// Bytes.
    pub size: u64,
    /// AMDGPU_VM_PAGE_* flags.
    pub flags: u32,
}

/// A checked GEM_VA request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaOp {
    /// MAP.
    Map(VaRange),
    /// UNMAP of the BO's mapping at `va`.
    Unmap {
        /// GEM handle.
        handle: u32,
        /// Start of the mapping.
        va: u64,
    },
    /// CLEAR of `va .. va + size`.
    Clear {
        /// Start.
        va: u64,
        /// Bytes.
        size: u64,
    },
    /// REPLACE.
    Replace(VaRange),
}

/// Why GEM_VA was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaError {
    /// Linux: -EINVAL (bad argument, overlap, past the BO's end).
    Invalid,
    /// Linux: -ENOENT (no such handle, or no mapping of it at `va`).
    NoEntry,
    /// No VMID or page-table memory left.
    NoSpace,
}

impl VaError {
    /// The errno to return.
    pub const fn errno(self) -> i32 {
        match self {
            Self::Invalid => errno::EINVAL,
            Self::NoEntry => errno::ENOENT,
            Self::NoSpace => errno::ENOSPC,
        }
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

/// `struct drm_amdgpu_gem_va` (the payload is only read: GEM_VA has no
/// out half).
pub fn decode_gem_va(payload: &[u8]) -> Result<GemVaIn, UapiError> {
    if payload.len() != GEM_VA_BYTES {
        return Err(UapiError::LengthMismatch {
            expected: GEM_VA_BYTES,
            got: payload.len(),
        });
    }
    Ok(GemVaIn {
        handle: u32_at(payload, 0),
        operation: u32_at(payload, 8),
        flags: u32_at(payload, 12),
        va_address: u64_at(payload, 16),
        offset_in_bo: u64_at(payload, 24),
        map_size: u64_at(payload, 32),
    })
}

/// `amdgpu_vm_verify_parameters` without the BO-size check.
fn verify(va: u64, offset: u64, size: u64, limits: &VaLimits) -> Result<(), VaError> {
    let aligned = [va, offset, size].iter().all(|v| v.is_multiple_of(PAGE));
    if !aligned || size == 0 {
        return Err(VaError::Invalid);
    }
    let end = va.checked_add(size).ok_or(VaError::Invalid)?;
    offset.checked_add(size).ok_or(VaError::Invalid)?;
    if (end - 1) / PAGE >= limits.max_pfn {
        return Err(VaError::Invalid);
    }
    Ok(())
}

/// The checks of `amdgpu_gem_va_ioctl` up to the handle lookup, and
/// `amdgpu_vm_verify_parameters` for MAP, REPLACE and CLEAR.
pub fn check_gem_va(a: &GemVaIn, limits: &VaLimits) -> Result<VaOp, VaError> {
    if a.va_address < VA_RESERVED_BOTTOM {
        return Err(VaError::Invalid);
    }
    if (GMC_HOLE_START..GMC_HOLE_END).contains(&a.va_address) {
        return Err(VaError::Invalid);
    }
    let va = a.va_address & GMC_HOLE_MASK;
    let vm_size = limits
        .max_pfn
        .saturating_mul(PAGE)
        .saturating_sub(VA_RESERVED_TOP);
    if va.checked_add(a.map_size).is_none_or(|end| end > vm_size) {
        return Err(VaError::Invalid);
    }
    if a.flags & !VALID_FLAGS != 0 && a.flags & !PRT_FLAGS != 0 {
        return Err(VaError::Invalid);
    }
    if a.flags & PAGE_PRT != 0 {
        return Err(VaError::Invalid);
    }
    let range = VaRange {
        handle: a.handle,
        va,
        offset: a.offset_in_bo,
        size: a.map_size,
        flags: a.flags,
    };
    match a.operation {
        op::MAP | op::REPLACE => {
            verify(va, a.offset_in_bo, a.map_size, limits)?;
            Ok(if a.operation == op::MAP {
                VaOp::Map(range)
            } else {
                VaOp::Replace(range)
            })
        }
        op::UNMAP => Ok(VaOp::Unmap {
            handle: a.handle,
            va,
        }),
        op::CLEAR => {
            verify(va, 0, a.map_size, limits)?;
            Ok(VaOp::Clear {
                va,
                size: a.map_size,
            })
        }
        _ => Err(VaError::Invalid),
    }
}

/// `amdgpu_vm_verify_parameters`' BO check: the range fits the BO.
pub fn fits_bo(r: &VaRange, bo_size: u64) -> Result<(), VaError> {
    match r.offset.checked_add(r.size) {
        Some(end) if end <= bo_size => Ok(()),
        _ => Err(VaError::Invalid),
    }
}
