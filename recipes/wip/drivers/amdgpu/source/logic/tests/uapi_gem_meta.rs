//! DRM_AMDGPU_GEM_METADATA (`struct drm_amdgpu_gem_metadata`, 288 bytes:
//! handle, op u32; data: flags u64, tiling_info u64, data_size_bytes u32,
//! data[64] u32, 4 bytes of tail padding) and DRM_AMDGPU_GEM_OP (16 bytes:
//! handle, op u32, value u64; GET_GEM_CREATE_INFO's answer, the 32-byte
//! `drm_amdgpu_gem_create_in`, follows inline in the Redox format).
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::gem::GemCreateIn;
use amdgpu_logic::uapi::errno;
use amdgpu_logic::uapi::gem_meta::{
    decode_gem_op, decode_metadata, encode_create_info, encode_metadata, gem_op, set_metadata,
    BoMeta, GemOp, MetaError, MetaOp, GEM_METADATA_BYTES, GEM_OP_BYTES,
};

fn meta_payload(op: u32, flags: u64, tiling: u64, size: u32, data: &[u32]) -> Vec<u8> {
    let mut p = vec![0u8; 288];
    p[0..4].copy_from_slice(&9u32.to_le_bytes());
    p[4..8].copy_from_slice(&op.to_le_bytes());
    p[8..16].copy_from_slice(&flags.to_le_bytes());
    p[16..24].copy_from_slice(&tiling.to_le_bytes());
    p[24..28].copy_from_slice(&size.to_le_bytes());
    for (i, d) in data.iter().enumerate() {
        p[28 + 4 * i..32 + 4 * i].copy_from_slice(&d.to_le_bytes());
    }
    p
}

#[test]
fn sizes() {
    assert_eq!(GEM_METADATA_BYTES, 288);
    assert_eq!(GEM_OP_BYTES, 16);
}

#[test]
fn set_then_get() {
    let p = meta_payload(1, 0x5, 0x1234, 8, &[0xAAAA, 0xBBBB]);
    // amdgpu_drm.h: SET_METADATA 1, GET_METADATA 2.
    let req = decode_metadata(&p).unwrap();
    assert_eq!(req.handle, 9);
    assert_eq!(req.op, MetaOp::Set);
    let mut bo = BoMeta::default();
    set_metadata(&mut bo, &req).unwrap();
    assert_eq!(bo.tiling_info, 0x1234);
    assert_eq!(bo.flags, 0x5);
    assert_eq!(bo.data, vec![0xAA, 0xAA, 0, 0, 0xBB, 0xBB, 0, 0]);
    let mut out = meta_payload(2, 0, 0, 0, &[]);
    encode_metadata(&mut out, &bo).unwrap();
    assert_eq!(&out[0..4], &9u32.to_le_bytes()); // handle and op stay
    assert_eq!(&out[4..8], &2u32.to_le_bytes());
    assert_eq!(&out[8..16], &5u64.to_le_bytes());
    assert_eq!(&out[16..24], &0x1234u64.to_le_bytes());
    assert_eq!(&out[24..28], &8u32.to_le_bytes());
    assert_eq!(&out[28..32], &0xAAAAu32.to_le_bytes());
    assert_eq!(&out[32..36], &0xBBBBu32.to_le_bytes());
}

#[test]
fn set_of_nothing_clears() {
    let mut bo = BoMeta {
        flags: 1,
        tiling_info: 2,
        data: vec![1, 2, 3, 4],
    };
    let req = decode_metadata(&meta_payload(1, 7, 3, 0, &[])).unwrap();
    set_metadata(&mut bo, &req).unwrap();
    // amdgpu_bo_set_metadata(.., 0, ..) frees the blob; flags are not kept.
    assert!(bo.data.is_empty());
    assert_eq!(bo.tiling_info, 3);
}

#[test]
fn refusals() {
    let mut bo = BoMeta::default();
    let big = decode_metadata(&meta_payload(1, 0, 0, 257, &[])).unwrap();
    assert_eq!(set_metadata(&mut bo, &big), Err(MetaError::Invalid));
    // TILE_SPLIT (bits 11:9) above 6 on SI.
    let split = decode_metadata(&meta_payload(1, 0, 7 << 9, 0, &[])).unwrap();
    assert_eq!(set_metadata(&mut bo, &split), Err(MetaError::Invalid));
    let six = decode_metadata(&meta_payload(1, 0, 6 << 9, 0, &[])).unwrap();
    assert!(set_metadata(&mut bo, &six).is_ok());
    let odd = decode_metadata(&meta_payload(3, 0, 0, 0, &[])).unwrap();
    assert_eq!(odd.op, MetaOp::Other(3));
    assert!(decode_metadata(&[0u8; 100]).is_err());
    assert_eq!(MetaError::Invalid.errno(), errno::EINVAL);
}

#[test]
fn gem_op_decoding() {
    let mut p = [0u8; 16];
    p[0..4].copy_from_slice(&4u32.to_le_bytes());
    p[4..8].copy_from_slice(&1u32.to_le_bytes());
    p[8..16].copy_from_slice(&0x6u64.to_le_bytes());
    assert_eq!(decode_gem_op(&p), Ok((4, GemOp::SetPlacement(6))));
    let mut q = vec![0u8; 48];
    q[0..4].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(decode_gem_op(&q), Ok((4, GemOp::GetCreateInfo)));
    // GET_GEM_CREATE_INFO needs room for the answer; others take 16 bytes.
    assert!(decode_gem_op(&q[..16]).is_err());
    p[4..8].copy_from_slice(&9u32.to_le_bytes());
    assert_eq!(decode_gem_op(&p), Ok((4, GemOp::Other(9))));
    assert!(decode_gem_op(&q[..20]).is_err());
}

#[test]
fn create_info_and_placement() {
    let info = GemCreateIn {
        bo_size: 0x1_0000,
        alignment: 0x1000,
        domains: 4,
        domain_flags: 1,
    };
    let mut q = vec![0u8; 48];
    encode_create_info(&mut q, &info).unwrap();
    assert_eq!(&q[16..24], &0x1_0000u64.to_le_bytes());
    assert_eq!(&q[24..32], &0x1000u64.to_le_bytes());
    assert_eq!(&q[32..40], &4u64.to_le_bytes());
    assert_eq!(&q[40..48], &1u64.to_le_bytes());
    // SET_PLACEMENT keeps VRAM | GTT | CPU of the value.
    assert_eq!(gem_op(GemOp::SetPlacement(0xFF)), Ok(Some(0x7)));
    assert_eq!(gem_op(GemOp::GetCreateInfo), Ok(None));
    assert_eq!(gem_op(GemOp::Other(5)), Err(MetaError::Invalid));
}
