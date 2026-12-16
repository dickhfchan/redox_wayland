//! DRM_AMDGPU_FENCE_TO_HANDLE's 32-byte union and the 64-bit fence values
//! of syncobjs (M5c2b2).
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::uapi::fence_handle::{
    decode_fence_to_handle, encode_fence_to_handle_out, extend_seq, what, FenceToHandleIn,
    FENCE_TO_HANDLE_BYTES,
};
use amdgpu_logic::uapi::UapiError;

fn request(ctx: u32, seq: u64, w: u32) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [ctx, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    b.extend(seq.to_le_bytes());
    b.extend(w.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b
}

#[test]
fn decodes_the_in_half() {
    let p = request(3, 0x1_0000_0007, what::GET_SYNC_FILE_FD);
    assert_eq!(p.len(), FENCE_TO_HANDLE_BYTES);
    assert_eq!(
        decode_fence_to_handle(&p),
        Ok(FenceToHandleIn {
            ctx_id: 3,
            ip_type: 0,
            ip_instance: 0,
            ring: 0,
            seq_no: 0x1_0000_0007,
            what: 2,
        })
    );
}

#[test]
fn refuses_other_sizes() {
    for len in [0, 28, 36] {
        assert!(matches!(
            decode_fence_to_handle(&vec![0; len]),
            Err(UapiError::LengthMismatch { expected: 32, .. })
        ));
    }
    assert!(encode_fence_to_handle_out(&mut [0; 8], 1).is_err());
}

#[test]
fn the_answer_zeroes_the_union() {
    let mut p = request(3, 9, 0);
    encode_fence_to_handle_out(&mut p, 0x55).unwrap();
    assert_eq!(&p[..4], &0x55u32.to_le_bytes());
    assert!(p[4..].iter().all(|&b| b == 0));
}

#[test]
fn extends_ring_fences_to_64_bits() {
    // No wrap yet.
    assert_eq!(extend_seq(5, 9), 5);
    assert_eq!(extend_seq(9, 9), 9);
    // Across a wrap: the low word restarted.
    let latest = 0x1_0000_0003;
    assert_eq!(extend_seq(0xFFFF_FFFE, latest), 0xFFFF_FFFE);
    assert_eq!(extend_seq(2, latest), 0x1_0000_0002);
    // A value "ahead" of the latest is read as one 2^32 back, never above.
    assert_eq!(extend_seq(4, latest), 4);
    // Near zero nothing underflows.
    assert_eq!(extend_seq(7, 3), 0);
}
