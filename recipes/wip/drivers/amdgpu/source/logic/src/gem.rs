/*
 * Copyright 2000 Precision Insight, Inc., Cedar Park, Texas.
 * Copyright 2000 VA Linux Systems, Inc., Fremont, California.
 * Copyright 2002 Tungsten Graphics, Inc., Cedar Park, Texas.
 * Copyright 2008-2018 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 * Copyright 2009 Jerome Glisse.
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
//! DRM_AMDGPU_GEM_CREATE argument validation (M2), without the transport.
//!
//! Ported from Linux amdgpu (MIT, notice above): `amdgpu_gem_create_ioctl`
//! and `amdgpu_gem_are_domains_valid` (amdgpu_gem.c),
//! AMDGPU_GEM_CREATE_SETTABLE_MASK (amdgpu_gem.h), `amdgpu_gem_object_create`,
//! and the size/alignment handling of `amdgpu_bo_create` +
//! `amdgpu_bo_validate_size` (amdgpu_object.c); constants from
//! include/uapi/drm/amdgpu_drm.h. Deviations (all reject input Linux would
//! accept or mishandle): a zero size, an alignment that is not a power of
//! two or exceeds 1 GiB (Linux truncates it to `int`; drm_buddy rejects
//! non-powers of two), and sizes whose rounding overflows 64 bits.

/// AMDGPU_GEM_DOMAIN_* (amdgpu_drm.h).
pub mod domain {
    /// System memory the GPU cannot access.
    pub const CPU: u64 = 0x1;
    /// System memory through the GART.
    pub const GTT: u64 = 0x2;
    /// Local video memory.
    pub const VRAM: u64 = 0x4;
    /// Global data share (on-chip).
    pub const GDS: u64 = 0x8;
    /// Global wave sync resources.
    pub const GWS: u64 = 0x10;
    /// Ordered append resources.
    pub const OA: u64 = 0x20;
    /// Doorbell aperture.
    pub const DOORBELL: u64 = 0x40;
    /// AMDGPU_GEM_DOMAIN_MASK: what userspace may ask for.
    pub const MASK: u64 = CPU | GTT | VRAM | GDS | GWS | OA | DOORBELL;
    /// CPU, GTT and VRAM; everything else in MASK is "special".
    pub(super) const NORMAL: u64 = CPU | GTT | VRAM;
}

/// AMDGPU_GEM_CREATE_* (amdgpu_drm.h).
pub mod create {
    /// CPU access will be needed (prefer visible VRAM).
    pub const CPU_ACCESS_REQUIRED: u64 = 1 << 0;
    /// The CPU will never access it.
    pub const NO_CPU_ACCESS: u64 = 1 << 1;
    /// Write-combined CPU mapping of GTT.
    pub const CPU_GTT_USWC: u64 = 1 << 2;
    /// Clear VRAM on allocation.
    pub const VRAM_CLEARED: u64 = 1 << 3;
    /// Physically contiguous VRAM (kernel only).
    pub const VRAM_CONTIGUOUS: u64 = 1 << 5;
    /// Always valid in the creating VM.
    pub const VM_ALWAYS_VALID: u64 = 1 << 6;
    /// Explicit synchronisation only.
    pub const EXPLICIT_SYNC: u64 = 1 << 7;
    /// GFX9 MQD (kernel only).
    pub const CP_MQD_GFX9: u64 = 1 << 8;
    /// Wipe VRAM when released.
    pub const VRAM_WIPE_ON_RELEASE: u64 = 1 << 9;
    /// TMZ-protected.
    pub const ENCRYPTED: u64 = 1 << 10;
    /// Preemptible (kernel only).
    pub const PREEMPTIBLE: u64 = 1 << 11;
    /// May be discarded under pressure.
    pub const DISCARDABLE: u64 = 1 << 12;
    /// Coherent.
    pub const COHERENT: u64 = 1 << 13;
    /// Uncached.
    pub const UNCACHED: u64 = 1 << 14;
    /// Extended coherence.
    pub const EXT_COHERENT: u64 = 1 << 15;
    /// GFX12 DCC.
    pub const GFX12_DCC: u64 = 1 << 16;
    /// AMDGPU_GEM_CREATE_SETTABLE_MASK: what userspace may set.
    pub const SETTABLE_MASK: u64 = CPU_ACCESS_REQUIRED
        | NO_CPU_ACCESS
        | CPU_GTT_USWC
        | VRAM_CLEARED
        | VM_ALWAYS_VALID
        | EXPLICIT_SYNC
        | VRAM_WIPE_ON_RELEASE
        | ENCRYPTED
        | GFX12_DCC
        | DISCARDABLE
        | COHERENT
        | UNCACHED
        | EXT_COHERENT;
}

const PAGE_SIZE: u64 = 4096;
const PAGE_SHIFT: u32 = 12;
const MAX_ALIGNMENT: u64 = 1 << 30;
const EINVAL: i32 = 22;
const ENOMEM: i32 = 12;

/// `struct drm_amdgpu_gem_create_in`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GemCreateIn {
    /// Requested size (bytes; GWS/OA: resources; GDS: bytes).
    pub bo_size: u64,
    /// Physical alignment in bytes (0: none).
    pub alignment: u64,
    /// AMDGPU_GEM_DOMAIN_* mask.
    pub domains: u64,
    /// AMDGPU_GEM_CREATE_* flags.
    pub domain_flags: u64,
}

/// Device facts the validation depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GemLimits {
    /// VRAM manager size in bytes.
    pub vram_size: u64,
    /// GTT manager size in bytes.
    pub gtt_size: u64,
    /// Trusted memory zone available (never on SI).
    pub tmz: bool,
    /// GDS bytes (0 on SI: gfx_v6_0 sets none up).
    pub gds_size: u64,
    /// GWS resources (0 on SI).
    pub gws_size: u64,
    /// OA resources (0 on SI).
    pub oa_size: u64,
}

impl GemLimits {
    /// SI: no TMZ, no GDS/GWS/OA managers.
    pub const fn si(vram_size: u64, gtt_size: u64) -> Self {
        Self {
            vram_size,
            gtt_size,
            tmz: false,
            gds_size: 0,
            gws_size: 0,
            oa_size: 0,
        }
    }
}

/// A validated request, ready for the allocator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GemCreatePlan {
    /// Size after rounding, in bytes (GDS/GWS/OA: units << PAGE_SHIFT, as
    /// amdgpu_bo_create stores them).
    pub size: u64,
    /// Alignment in pages (GDS/GWS/OA: in units); at least 1.
    pub page_align: u64,
    /// Preferred domains.
    pub domains: u64,
    /// Domains the BO may move to (VRAM-only BOs may fall back to GTT).
    pub allowed_domains: u64,
    /// Flags after the kernel's additions (VRAM_CLEARED,
    /// VRAM_WIPE_ON_RELEASE, NO_CPU_ACCESS for on-chip domains).
    pub flags: u64,
}

/// Why GEM_CREATE was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GemError {
    /// A flag outside AMDGPU_GEM_CREATE_SETTABLE_MASK.
    InvalidFlags,
    /// Unknown domain bits or an invalid domain combination.
    InvalidDomains,
    /// ENCRYPTED without TMZ.
    TmzUnavailable,
    /// GDS/GWS/OA BOs cannot be VM_ALWAYS_VALID.
    GdsAlwaysValid,
    /// Zero size.
    ZeroSize,
    /// Alignment not a power of two, or above 1 GiB.
    BadAlignment,
    /// Size rounding overflows.
    Overflow,
    /// Larger than the domain's manager (Linux: -ENOMEM).
    TooLarge,
}

impl GemError {
    /// The Linux errno the ioctl returns (positive).
    pub const fn errno(self) -> i32 {
        match self {
            Self::TooLarge => ENOMEM,
            _ => EINVAL,
        }
    }
}

/// `amdgpu_gem_are_domains_valid`: special domains only alone.
fn domains_valid(domains: u64) -> bool {
    let special = domains & domain::MASK & !domain::NORMAL;
    special == 0 || (domains & domain::NORMAL == 0 && special.is_power_of_two())
}

fn check_args(args: &GemCreateIn, limits: &GemLimits) -> Result<u64, GemError> {
    let mut flags = args.domain_flags;
    if flags & !create::SETTABLE_MASK != 0 {
        return Err(GemError::InvalidFlags);
    }
    if args.domains & !domain::MASK != 0 || !domains_valid(args.domains) {
        return Err(GemError::InvalidDomains);
    }
    if !limits.tmz && flags & create::ENCRYPTED != 0 {
        return Err(GemError::TmzUnavailable);
    }
    flags |= create::VRAM_CLEARED | create::VRAM_WIPE_ON_RELEASE;
    if args.domains & (domain::GDS | domain::GWS | domain::OA) != 0 {
        if flags & create::VM_ALWAYS_VALID != 0 {
            return Err(GemError::GdsAlwaysValid);
        }
        flags |= create::NO_CPU_ACCESS;
    }
    if args.bo_size == 0 {
        return Err(GemError::ZeroSize);
    }
    if args.alignment > MAX_ALIGNMENT || (args.alignment != 0 && !args.alignment.is_power_of_two())
    {
        return Err(GemError::BadAlignment);
    }
    Ok(flags)
}

/// (size in bytes, alignment, units checked against the limit, limit).
fn sizes(args: &GemCreateIn, limits: &GemLimits) -> Result<(u64, u64, u64, Option<u64>), GemError> {
    let (size, align, d) = (args.bo_size, args.alignment, args.domains);
    let shifted = |units: u64| {
        units
            .checked_shl(PAGE_SHIFT)
            .filter(|s| s >> PAGE_SHIFT == units)
    };
    if d & (domain::GWS | domain::OA) != 0 {
        let limit = if d & domain::GWS != 0 {
            limits.gws_size
        } else {
            limits.oa_size
        };
        let bytes = shifted(size).ok_or(GemError::Overflow)?;
        return Ok((bytes, align, size, Some(limit)));
    }
    if d & domain::GDS != 0 {
        let units = size.checked_next_multiple_of(4).ok_or(GemError::Overflow)?;
        let bytes = shifted(units).ok_or(GemError::Overflow)?;
        return Ok((
            bytes,
            align.next_multiple_of(4),
            units,
            Some(limits.gds_size),
        ));
    }
    let bytes = size
        .checked_next_multiple_of(PAGE_SIZE)
        .ok_or(GemError::Overflow)?;
    let limit = if d & domain::GTT != 0 {
        Some(limits.gtt_size)
    } else if d & domain::VRAM != 0 {
        Some(limits.vram_size)
    } else {
        None
    };
    // amdgpu_bo_validate_size: the BO must be strictly smaller.
    let checked = limit.map(|l| l.saturating_sub(1));
    Ok((bytes, align.div_ceil(PAGE_SIZE), bytes, checked))
}

/// Validate a GEM_CREATE request like Linux and compute the BO parameters.
pub fn validate_create(args: &GemCreateIn, limits: &GemLimits) -> Result<GemCreatePlan, GemError> {
    let flags = check_args(args, limits)?;
    let (size, page_align, units, limit) = sizes(args, limits)?;
    if limit.is_some_and(|l| units > l) {
        return Err(GemError::TooLarge);
    }
    let mut allowed = args.domains;
    if flags & create::DISCARDABLE == 0 && allowed == domain::VRAM {
        allowed |= domain::GTT;
    }
    Ok(GemCreatePlan {
        size,
        page_align: page_align.max(1),
        domains: args.domains,
        allowed_domains: allowed,
        flags,
    })
}

/// The largest VRAM BO whose contents amdgpud logs a digest of when it is
/// released (M5b1's check that a client's BAR0 mapping reaches VRAM; the
/// test BOs are 64 KiB). A digest reads every dword through BAR0, which is
/// uncached: about 250 ms for Mesa's 4 MiB BOs, paid at each release.
pub const RELEASE_DIGEST_MAX: usize = 64 << 10;

/// Whether to log a released VRAM BO's digest.
pub fn wants_release_digest(bytes: usize) -> bool {
    bytes <= RELEASE_DIGEST_MAX
}
