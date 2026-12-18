//! `decode_info`: the Redox wire format of DRM_AMDGPU_INFO (the 32-byte
//! `struct drm_amdgpu_info` of include/uapi/drm/amdgpu_drm.h followed by
//! `return_size` answer bytes), the typed union arguments, and hostile
//! lengths. Also the ioctl numbers, query ids and driver version.
#![allow(clippy::indexing_slicing)]

mod uapi_common;

use amdgpu_logic::uapi::abi::*;
use amdgpu_logic::uapi::{
    decode_info, driver_version, errno, write_answer, InfoQuery, ReadMmrReg, UapiError,
    INFO_HEADER_BYTES, MAX_RETURN_SIZE,
};
use uapi_common::info_payload;

#[test]
fn header_is_32_bytes() {
    // u64 return_pointer (8) + u32 return_size (4) + u32 query (4) +
    // union of at most four u32 (16) = 32, alignment 8.
    assert_eq!(INFO_HEADER_BYTES, 32);
}

#[test]
fn ioctl_numbers() {
    let nrs = [
        DRM_AMDGPU_GEM_CREATE,
        DRM_AMDGPU_GEM_MMAP,
        DRM_AMDGPU_CTX,
        DRM_AMDGPU_BO_LIST,
        DRM_AMDGPU_CS,
        DRM_AMDGPU_INFO,
        DRM_AMDGPU_GEM_METADATA,
        DRM_AMDGPU_GEM_WAIT_IDLE,
        DRM_AMDGPU_GEM_VA,
        DRM_AMDGPU_WAIT_CS,
    ];
    assert_eq!(nrs, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    let nrs = [
        DRM_AMDGPU_GEM_OP,
        DRM_AMDGPU_GEM_USERPTR,
        DRM_AMDGPU_WAIT_FENCES,
        DRM_AMDGPU_VM,
        DRM_AMDGPU_FENCE_TO_HANDLE,
        DRM_AMDGPU_SCHED,
    ];
    assert_eq!(nrs, [0x10, 0x11, 0x12, 0x13, 0x14, 0x15]);
}

#[test]
fn query_ids_and_constants() {
    assert_eq!(AMDGPU_INFO_ACCEL_WORKING, 0x00);
    assert_eq!(AMDGPU_INFO_HW_IP_INFO, 0x02);
    assert_eq!(AMDGPU_INFO_HW_IP_COUNT, 0x03);
    assert_eq!(AMDGPU_INFO_TIMESTAMP, 0x05);
    assert_eq!(AMDGPU_INFO_FW_VERSION, 0x0e);
    assert_eq!(AMDGPU_INFO_NUM_BYTES_MOVED, 0x0f);
    assert_eq!(AMDGPU_INFO_VRAM_USAGE, 0x10);
    assert_eq!(AMDGPU_INFO_GTT_USAGE, 0x11);
    assert_eq!(AMDGPU_INFO_GDS_CONFIG, 0x13);
    assert_eq!(AMDGPU_INFO_VRAM_GTT, 0x14);
    assert_eq!(AMDGPU_INFO_READ_MMR_REG, 0x15);
    assert_eq!(AMDGPU_INFO_DEV_INFO, 0x16);
    assert_eq!(AMDGPU_INFO_VIS_VRAM_USAGE, 0x17);
    assert_eq!(AMDGPU_INFO_NUM_EVICTIONS, 0x18);
    assert_eq!(AMDGPU_INFO_MEMORY, 0x19);
    assert_eq!(AMDGPU_INFO_SENSOR, 0x1d);
    assert_eq!(AMDGPU_INFO_VRAM_LOST_COUNTER, 0x1f);
    assert_eq!(AMDGPU_INFO_MAX_IBS, 0x22);
    assert_eq!(AMDGPU_INFO_GPUVM_FAULT, 0x23);
    assert_eq!(AMDGPU_FAMILY_SI, 110);
    assert_eq!(
        (AMDGPU_HW_IP_GFX, AMDGPU_HW_IP_DMA, AMDGPU_HW_IP_NUM),
        (0, 2, 10)
    );
    assert_eq!(AMDGPU_VRAM_TYPE_GDDR5, 5);
    assert_eq!(AMDGPU_INFO_FW_GFX_RLC, 7);
}

#[test]
fn driver_version_is_linux_6_12() {
    let v = driver_version();
    assert_eq!((v.major, v.minor, v.patchlevel), (3, 59, 0));
}

#[test]
fn decodes_every_union_shape() {
    let cases: [(u32, [u32; 4], InfoQuery); 9] = [
        (0x00, [9; 4], InfoQuery::AccelWorking),
        (0x01, [7, 0, 0, 0], InfoQuery::CrtcFromId { id: 7 }),
        (
            0x02,
            [2, 0, 0xee, 0xee],
            InfoQuery::HwIpInfo {
                ip_type: 2,
                ip_instance: 0,
            },
        ),
        (0x03, [0, 5, 0, 0], InfoQuery::HwIpCount { ip_type: 0 }),
        (
            0x0e,
            [4, 0, 1, 0xff],
            InfoQuery::FwVersion {
                fw_type: 4,
                ip_instance: 0,
                index: 1,
            },
        ),
        (
            0x15,
            [0x263e, 1, 0xffff_ffff, 3],
            InfoQuery::ReadMmrReg(ReadMmrReg {
                dword_offset: 0x263e,
                count: 1,
                instance: 0xffff_ffff,
                flags: 3,
            }),
        ),
        (
            0x1b,
            [3, 0x40, 0, 0],
            InfoQuery::Vbios {
                vbios_type: 3,
                offset: 0x40,
            },
        ),
        (0x1d, [2, 9, 9, 9], InfoQuery::Sensor { sensor_type: 2 }),
        (0x21, [1, 9, 9, 9], InfoQuery::VideoCaps { cap_type: 1 }),
    ];
    for (query, union, want) in cases {
        let p = info_payload(query, 8, union);
        let req = decode_info(&p).unwrap();
        assert_eq!(req.return_size, 8);
        assert_eq!(req.query, want);
        assert_eq!(req.query.id(), query);
    }
}

#[test]
fn decodes_argumentless_queries() {
    let plain = [
        (0x05, InfoQuery::Timestamp),
        (0x0f, InfoQuery::NumBytesMoved),
        (0x10, InfoQuery::VramUsage),
        (0x11, InfoQuery::GttUsage),
        (0x13, InfoQuery::GdsConfig),
        (0x14, InfoQuery::VramGtt),
        (0x16, InfoQuery::DevInfo),
        (0x17, InfoQuery::VisVramUsage),
        (0x18, InfoQuery::NumEvictions),
        (0x19, InfoQuery::Memory),
        (0x1a, InfoQuery::VceClockTable),
        (0x1e, InfoQuery::NumVramCpuPageFaults),
        (0x1f, InfoQuery::VramLostCounter),
        (0x20, InfoQuery::RasEnabledFeatures),
        (0x22, InfoQuery::MaxIbs),
        (0x23, InfoQuery::GpuvmFault),
    ];
    for (id, want) in plain {
        let req = decode_info(&info_payload(id, 4, [0xffff_ffff; 4])).unwrap();
        assert_eq!(req.query, want, "query {id:#x}");
        assert_eq!(req.query.id(), id);
    }
    let req = decode_info(&info_payload(0x1c, 4, [3, 0, 0, 0])).unwrap();
    assert_eq!(req.query, InfoQuery::NumHandles { ip_type: 3 });
}

#[test]
fn return_pointer_is_ignored() {
    let mut a = info_payload(0x16, 16, [0; 4]);
    let b = a.clone();
    a[..8].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(decode_info(&a), decode_info(&b));
}

#[test]
fn unknown_queries_are_rejected() {
    for q in [0x04, 0x06, 0x0d, 0x12, 0x24, 0xffff_ffff] {
        let err = decode_info(&info_payload(q, 4, [0; 4])).unwrap_err();
        assert_eq!(err, UapiError::UnknownQuery(q));
        assert_eq!(err.errno(), errno::EINVAL);
    }
}

#[test]
fn zero_return_size_is_einval() {
    // amdgpu_info_ioctl: `if (!info->return_size || ...) return -EINVAL`.
    let err = decode_info(&info_payload(0x00, 0, [0; 4])).unwrap_err();
    assert_eq!(err, UapiError::ZeroReturnSize);
    assert_eq!(err.errno(), errno::EINVAL);
}

#[test]
fn truncated_headers_are_rejected() {
    let full = info_payload(0x00, 4, [0; 4]);
    for len in 0..INFO_HEADER_BYTES {
        let err = decode_info(&full[..len]).unwrap_err();
        assert_eq!(err, UapiError::Truncated { len });
        assert_eq!(err.errno(), errno::EFAULT);
    }
}

#[test]
fn length_must_match_return_size_exactly() {
    let mut p = info_payload(0x16, 440, [0; 4]);
    p.pop();
    assert_eq!(
        decode_info(&p),
        Err(UapiError::LengthMismatch {
            expected: 472,
            got: 471
        })
    );
    p.extend_from_slice(&[0, 0]);
    let err = decode_info(&p).unwrap_err();
    assert_eq!(
        err,
        UapiError::LengthMismatch {
            expected: 472,
            got: 473
        }
    );
    assert_eq!(err.errno(), errno::EFAULT);
}

#[test]
fn oversized_return_size_is_capped() {
    let max = MAX_RETURN_SIZE;
    assert_eq!(max, 64 * 1024);
    assert!(decode_info(&info_payload(0x16, max, [0; 4])).is_ok());
    // A header claiming more than the cap, whatever the payload length.
    let mut p = info_payload(0x16, 4, [0; 4]);
    for claim in [max + 1, u32::MAX] {
        p[8..12].copy_from_slice(&claim.to_le_bytes());
        let err = decode_info(&p).unwrap_err();
        assert_eq!(err, UapiError::ReturnSizeTooLarge(claim));
        assert_eq!(err.errno(), errno::EINVAL);
    }
}

#[test]
fn write_answer_fills_the_tail_only() {
    let mut p = info_payload(0x00, 8, [0; 4]);
    let header = p[..32].to_vec();
    write_answer(&mut p, &[1, 2, 3, 4]).unwrap();
    assert_eq!(&p[..32], &header[..]);
    assert_eq!(&p[32..], &[1, 2, 3, 4, 0, 0, 0, 0]);
    // More bytes than return_size, or a payload that is not a request.
    assert!(write_answer(&mut p, &[0; 9]).is_err());
    assert!(write_answer(&mut [0u8; 8], &[1]).is_err());
}

/// Deterministic xorshift, no dependencies.
fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn random_payloads_never_panic() {
    let mut s = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..20_000 {
        let len = (xorshift(&mut s) % 96) as usize;
        let mut p: Vec<u8> = (0..len).map(|_| xorshift(&mut s) as u8).collect();
        // Half the time make the length consistent so deeper paths run.
        if len >= 32 && xorshift(&mut s).is_multiple_of(2) {
            let rs = (len - 32) as u32;
            p[8..12].copy_from_slice(&rs.to_le_bytes());
            let q = (xorshift(&mut s) % 0x26) as u32;
            p[12..16].copy_from_slice(&q.to_le_bytes());
        }
        if let Ok(req) = decode_info(&p) {
            assert_eq!(32 + req.return_size as usize, p.len());
            assert!(req.return_size >= 1);
        }
    }
}
