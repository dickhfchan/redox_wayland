//! The GEM ioctls of M5b1 in their Redox wire format: the payload is the
//! ioctl's union exactly as in include/uapi/drm/amdgpu_drm.h, read as the
//! `in` half and overwritten with the `out` half (Linux zeroes the union
//! first). Sizes: `union drm_amdgpu_gem_create` 32 (in: bo_size,
//! alignment, domains, domain_flags, all u64), `union drm_amdgpu_gem_mmap`
//! 8 (in: handle u32 + pad; out: addr_ptr u64), `union
//! drm_amdgpu_gem_wait_idle` 16 (in: handle u32, flags u32, timeout u64;
//! out: status u32, domain u32).
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::gem::GemCreateIn;
use amdgpu_logic::uapi::gem::{
    decode_gem_create, decode_gem_mmap, decode_gem_wait_idle, encode_gem_create_out,
    encode_gem_mmap_out, encode_gem_wait_idle_out, GemWaitIdleIn, GEM_CREATE_BYTES, GEM_MMAP_BYTES,
    GEM_WAIT_IDLE_BYTES,
};
use amdgpu_logic::uapi::{errno, UapiError};

fn le64(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

#[test]
fn union_sizes() {
    assert_eq!(GEM_CREATE_BYTES, 32);
    assert_eq!(GEM_MMAP_BYTES, 8);
    assert_eq!(GEM_WAIT_IDLE_BYTES, 16);
}

#[test]
fn gem_create_in_fields() {
    let mut p = [0u8; 32];
    p[0..8].copy_from_slice(&le64(0x1_0000));
    p[8..16].copy_from_slice(&le64(0x1000));
    p[16..24].copy_from_slice(&le64(0x4)); // VRAM
    p[24..32].copy_from_slice(&le64(1)); // CPU_ACCESS_REQUIRED
    assert_eq!(
        decode_gem_create(&p),
        Ok(GemCreateIn {
            bo_size: 0x1_0000,
            alignment: 0x1000,
            domains: 4,
            domain_flags: 1,
        })
    );
}

#[test]
fn gem_create_out_zeroes_the_union() {
    let mut p = [0xAAu8; 32];
    encode_gem_create_out(&mut p, 7).unwrap();
    assert_eq!(&p[0..4], &7u32.to_le_bytes());
    assert!(p[4..].iter().all(|&b| b == 0));
}

#[test]
fn gem_mmap_round_trip() {
    let mut p = [0u8; 8];
    p[0..4].copy_from_slice(&9u32.to_le_bytes());
    p[4..8].copy_from_slice(&[0xFF; 4]); // pad is ignored
    assert_eq!(decode_gem_mmap(&p), Ok(9));
    encode_gem_mmap_out(&mut p, 0x9000_0000).unwrap();
    assert_eq!(p, le64(0x9000_0000));
}

#[test]
fn gem_wait_idle_round_trip() {
    let mut p = [0u8; 16];
    p[0..4].copy_from_slice(&3u32.to_le_bytes());
    p[4..8].copy_from_slice(&0u32.to_le_bytes());
    p[8..16].copy_from_slice(&le64(u64::MAX));
    assert_eq!(
        decode_gem_wait_idle(&p),
        Ok(GemWaitIdleIn {
            handle: 3,
            flags: 0,
            timeout: u64::MAX,
        })
    );
    encode_gem_wait_idle_out(&mut p, 0, 2).unwrap();
    assert_eq!(&p[0..4], &0u32.to_le_bytes());
    assert_eq!(&p[4..8], &2u32.to_le_bytes());
    assert!(p[8..].iter().all(|&b| b == 0));
}

#[test]
fn wrong_lengths_fault() {
    for len in [0, 7, 31, 33, 64] {
        let p = vec![0u8; len];
        let e = decode_gem_create(&p).unwrap_err();
        assert_eq!(
            e,
            UapiError::LengthMismatch {
                expected: 32,
                got: len
            }
        );
        assert_eq!(e.errno(), errno::EFAULT);
    }
    assert!(decode_gem_mmap(&[0u8; 4]).is_err());
    assert!(decode_gem_mmap(&[0u8; 16]).is_err());
    assert!(decode_gem_wait_idle(&[0u8; 8]).is_err());
    assert!(encode_gem_create_out(&mut [0u8; 8], 1).is_err());
    assert!(encode_gem_mmap_out(&mut [0u8; 4], 1).is_err());
    assert!(encode_gem_wait_idle_out(&mut [0u8; 15], 0, 0).is_err());
}

#[test]
fn wait_idle_flags_are_reserved() {
    // Linux ignores in.flags for GEM_WAIT_IDLE; decode keeps them for logs.
    let mut p = [0u8; 16];
    p[4..8].copy_from_slice(&0xDEADu32.to_le_bytes());
    assert_eq!(decode_gem_wait_idle(&p).unwrap().flags, 0xDEAD);
}
