//! DRM_AMDGPU_GEM_VA: the 40-byte `struct drm_amdgpu_gem_va` of Linux
//! v6.12 (handle, _pad, operation, flags: u32; va_address, offset_in_bo,
//! map_size: u64) and the checks of `amdgpu_gem_va_ioctl` +
//! `amdgpu_vm_verify_parameters`, in Linux's order.
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::uapi::errno;
use amdgpu_logic::uapi::va::{
    check_gem_va, decode_gem_va, op, GemVaIn, VaError, VaLimits, VaOp, VaRange, GEM_VA_BYTES,
};

const RW: u32 = (1 << 1) | (1 << 2);
/// 64 GiB VM (Pitcairn's default `vm_config(0)`).
const LIMITS: VaLimits = VaLimits { max_pfn: 1 << 24 };

fn va(operation: u32, flags: u32, va_address: u64, offset_in_bo: u64, map_size: u64) -> GemVaIn {
    GemVaIn {
        handle: 5,
        operation,
        flags,
        va_address,
        offset_in_bo,
        map_size,
    }
}

#[test]
fn decodes_the_struct() {
    assert_eq!(GEM_VA_BYTES, 40);
    let mut p = [0u8; 40];
    p[0..4].copy_from_slice(&5u32.to_le_bytes());
    p[4..8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // _pad ignored
    p[8..12].copy_from_slice(&op::MAP.to_le_bytes());
    p[12..16].copy_from_slice(&RW.to_le_bytes());
    p[16..24].copy_from_slice(&0x10_0000u64.to_le_bytes());
    p[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
    p[32..40].copy_from_slice(&0x2000u64.to_le_bytes());
    assert_eq!(
        decode_gem_va(&p),
        Ok(va(op::MAP, RW, 0x10_0000, 0x1000, 0x2000))
    );
    assert!(decode_gem_va(&p[..39]).is_err());
    assert!(decode_gem_va(&[0u8; 64]).is_err());
}

#[test]
fn map_is_checked_and_typed() {
    let r = check_gem_va(&va(op::MAP, RW, 0x10_0000, 0x1000, 0x2000), &LIMITS);
    assert_eq!(
        r,
        Ok(VaOp::Map(VaRange {
            handle: 5,
            va: 0x10_0000,
            offset: 0x1000,
            size: 0x2000,
            flags: RW,
        }))
    );
}

#[test]
fn reserved_bottom_and_hole_are_refused() {
    for addr in [
        0,
        0x1000,
        0xF000,
        0x0000_8000_0000_0000,
        0xFFFF_7FFF_FFFF_F000,
    ] {
        assert_eq!(
            check_gem_va(&va(op::MAP, RW, addr, 0, 0x1000), &LIMITS),
            Err(VaError::Invalid),
            "{addr:#x}"
        );
    }
    assert!(check_gem_va(&va(op::MAP, RW, 0x1_0000, 0, 0x1000), &LIMITS).is_ok());
}

#[test]
fn the_top_reservation_and_overflow_are_refused() {
    let vm_size = (1u64 << 24) * 4096;
    let top = vm_size - ((2 << 12) + (2 << 20) + (2 << 20));
    assert!(check_gem_va(&va(op::MAP, RW, top - 0x1000, 0, 0x1000), &LIMITS).is_ok());
    assert_eq!(
        check_gem_va(&va(op::MAP, RW, top - 0x1000, 0, 0x2000), &LIMITS),
        Err(VaError::Invalid)
    );
    assert_eq!(
        check_gem_va(&va(op::MAP, RW, 0x10_0000, 0, u64::MAX - 0xFFF), &LIMITS),
        Err(VaError::Invalid)
    );
}

#[test]
fn flags_outside_the_valid_set_are_refused() {
    // DELAY_UPDATE, READABLE, WRITEABLE, EXECUTABLE, MTYPE, NOALLOC.
    let ok = 1 | RW | (1 << 3) | (0xF << 5) | (1 << 9);
    assert!(check_gem_va(&va(op::MAP, ok, 0x10_0000, 0, 0x1000), &LIMITS).is_ok());
    assert_eq!(
        check_gem_va(&va(op::MAP, 1 << 10, 0x10_0000, 0, 0x1000), &LIMITS),
        Err(VaError::Invalid)
    );
    // PRT passes Linux's flag check, but SI PRT is not implemented here.
    assert_eq!(
        check_gem_va(&va(op::MAP, 1 << 4, 0x10_0000, 0, 0x1000), &LIMITS),
        Err(VaError::Invalid)
    );
}

#[test]
fn unknown_operations_are_refused() {
    for o in [0, 5, 0xFFFF] {
        assert_eq!(
            check_gem_va(&va(o, RW, 0x10_0000, 0, 0x1000), &LIMITS),
            Err(VaError::Invalid)
        );
    }
}

#[test]
fn verify_parameters() {
    for (addr, off, size) in [
        (0x10_0800, 0, 0x1000),
        (0x10_0000, 0x800, 0x1000),
        (0x10_0000, 0, 0x800),
        (0x10_0000, 0, 0),
        (0x10_0000, !0xFFF, 0x1000),
    ] {
        for o in [op::MAP, op::REPLACE] {
            assert_eq!(
                check_gem_va(&va(o, RW, addr, off, size), &LIMITS),
                Err(VaError::Invalid),
                "{o} {addr:#x} {off:#x} {size:#x}"
            );
        }
    }
    // CLEAR verifies the range only (offset is not used).
    assert!(check_gem_va(&va(op::CLEAR, 0, 0x10_0000, 0x800, 0x1000), &LIMITS).is_ok());
    assert_eq!(
        check_gem_va(&va(op::CLEAR, 0, 0x10_0000, 0, 0), &LIMITS),
        Err(VaError::Invalid)
    );
}

#[test]
fn unmap_and_clear_are_typed() {
    assert_eq!(
        check_gem_va(&va(op::UNMAP, 0, 0x10_0000, 0, 0x1000), &LIMITS),
        Ok(VaOp::Unmap {
            handle: 5,
            va: 0x10_0000
        })
    );
    assert_eq!(
        check_gem_va(&va(op::CLEAR, 0, 0x10_0000, 0, 0x3000), &LIMITS),
        Ok(VaOp::Clear {
            va: 0x10_0000,
            size: 0x3000
        })
    );
    assert!(matches!(
        check_gem_va(&va(op::REPLACE, RW, 0x10_0000, 0, 0x1000), &LIMITS),
        Ok(VaOp::Replace(_))
    ));
}

#[test]
fn errnos() {
    assert_eq!(VaError::Invalid.errno(), errno::EINVAL);
    assert_eq!(VaError::NoEntry.errno(), errno::ENOENT);
    assert_eq!(VaError::NoSpace.errno(), errno::ENOSPC);
}
