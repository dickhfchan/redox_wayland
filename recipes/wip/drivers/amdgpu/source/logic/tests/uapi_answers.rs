//! Answers of `amdgpu_info_ioctl` (amdgpu_kms.c, Linux v6.12) other than
//! DEV_INFO and READ_MMR_REG: struct layouts from amdgpu_drm.h, the
//! `min(size, sizeof)` truncation, and the errno Linux returns.
#![allow(clippy::indexing_slicing)]

mod uapi_common;

use amdgpu_logic::uapi::abi::*;
use amdgpu_logic::uapi::{answer, errno, DeviceFacts, InfoError, InfoQuery, InfoRequest};
use uapi_common::{live, pitcairn, u32_at, u64_at, FakeHw};

fn ask_with(facts: &DeviceFacts, query: InfoQuery, return_size: u32) -> Result<Vec<u8>, InfoError> {
    let req = InfoRequest { return_size, query };
    answer(&req, facts, &live(), &mut FakeHw::default())
}

fn ask(query: InfoQuery, return_size: u32) -> Result<Vec<u8>, InfoError> {
    ask_with(&pitcairn(), query, return_size)
}

const MIB: u64 = 1 << 20;

#[test]
fn accel_working() {
    assert_eq!(ask(InfoQuery::AccelWorking, 4).unwrap(), [1, 0, 0, 0]);
    assert_eq!(ask(InfoQuery::AccelWorking, 64).unwrap(), [1, 0, 0, 0]);
    assert_eq!(ask(InfoQuery::AccelWorking, 1).unwrap(), [1]);
    let mut f = pitcairn();
    f.accel_working = false;
    assert_eq!(ask_with(&f, InfoQuery::AccelWorking, 4).unwrap(), [0; 4]);
}

fn hw_ip(ip_type: u32) -> Vec<u8> {
    let b = ask(
        InfoQuery::HwIpInfo {
            ip_type,
            ip_instance: 0,
        },
        64,
    )
    .unwrap();
    // struct drm_amdgpu_info_hw_ip: 0 major, 4 minor, 8 capabilities_flags
    // (u64), 16 ib_start_alignment, 20 ib_size_alignment,
    // 24 available_rings, 28 ip_discovery_version = 32 bytes.
    assert_eq!(b.len(), 32);
    b
}

#[test]
fn hw_ip_info_gfx() {
    let b = hw_ip(AMDGPU_HW_IP_GFX);
    assert_eq!(
        (u32_at(&b, 0), u32_at(&b, 4)),
        (6, 0),
        "gfx_v6_0_ip_block 6.0"
    );
    assert_eq!(u64_at(&b, 8), 0);
    assert_eq!((u32_at(&b, 16), u32_at(&b, 20)), (32, 32));
    assert_eq!(u32_at(&b, 24), 0b1);
    assert_eq!(u32_at(&b, 28), 0, "no ip_discovery_version before Vega10");
}

#[test]
fn hw_ip_info_compute_without_rings() {
    let b = hw_ip(AMDGPU_HW_IP_COMPUTE);
    assert_eq!((u32_at(&b, 0), u32_at(&b, 4)), (6, 0));
    assert_eq!((u32_at(&b, 16), u32_at(&b, 20)), (32, 32));
    assert_eq!(u32_at(&b, 24), 0);
}

#[test]
fn hw_ip_info_dma() {
    let b = hw_ip(AMDGPU_HW_IP_DMA);
    assert_eq!(
        (u32_at(&b, 0), u32_at(&b, 4)),
        (1, 0),
        "si_dma_ip_block 1.0"
    );
    assert_eq!((u32_at(&b, 16), u32_at(&b, 20)), (256, 4));
    assert_eq!(u32_at(&b, 24), 0b11);
}

#[test]
fn hw_ip_info_ring_count_is_capped_by_ctx_entities() {
    // amdgpu_ctx_num_entities: GFX 1, COMPUTE 4, DMA 2.
    let mut f = pitcairn();
    f.rings_ready.gfx = 5;
    f.rings_ready.compute = 9;
    f.rings_ready.dma = 7;
    let ring_mask = |t| {
        let b = ask_with(
            &f,
            InfoQuery::HwIpInfo {
                ip_type: t,
                ip_instance: 0,
            },
            32,
        )
        .unwrap();
        u32_at(&b, 24)
    };
    assert_eq!(ring_mask(AMDGPU_HW_IP_GFX), 0b1);
    assert_eq!(ring_mask(AMDGPU_HW_IP_COMPUTE), 0b1111);
    assert_eq!(ring_mask(AMDGPU_HW_IP_DMA), 0b11);
}

#[test]
fn hw_ip_info_absent_blocks_answer_zeros() {
    // No UVD/VCE/VCN/JPEG/VPE block: Linux returns 0 with a zeroed struct.
    for t in 3..AMDGPU_HW_IP_NUM {
        assert_eq!(hw_ip(t), [0u8; 32], "ip type {t}");
    }
}

#[test]
fn hw_ip_info_errors() {
    let bad_type = ask(
        InfoQuery::HwIpInfo {
            ip_type: 10,
            ip_instance: 0,
        },
        32,
    );
    assert_eq!(bad_type, Err(InfoError::Invalid));
    // AMDGPU_HW_IP_INSTANCE_MAX_COUNT is 1.
    let bad_inst = ask(
        InfoQuery::HwIpInfo {
            ip_type: 0,
            ip_instance: 1,
        },
        32,
    );
    assert_eq!(bad_inst, Err(InfoError::Invalid));
    assert_eq!(InfoError::Invalid.errno(), errno::EINVAL);
}

#[test]
fn hw_ip_info_truncates() {
    let b = ask(
        InfoQuery::HwIpInfo {
            ip_type: 2,
            ip_instance: 0,
        },
        5,
    )
    .unwrap();
    assert_eq!(b, [1, 0, 0, 0, 0]);
}

#[test]
fn hw_ip_count() {
    let count = |t| ask(InfoQuery::HwIpCount { ip_type: t }, 4);
    assert_eq!(count(AMDGPU_HW_IP_GFX).unwrap(), 1u32.to_le_bytes());
    assert_eq!(count(AMDGPU_HW_IP_COMPUTE).unwrap(), 1u32.to_le_bytes());
    // si_dma_early_init: sdma.num_instances = 2.
    assert_eq!(count(AMDGPU_HW_IP_DMA).unwrap(), 2u32.to_le_bytes());
    for t in [3, 4, 5, 6, 7, 8, 9, 10, 0xffff_ffff] {
        assert_eq!(count(t), Err(InfoError::Invalid), "ip type {t:#x}");
    }
    assert_eq!(ask(InfoQuery::HwIpCount { ip_type: 2 }, 2).unwrap(), [2, 0]);
}

fn fw(fw_type: u32, index: u32) -> Result<(u32, u32), InfoError> {
    let q = InfoQuery::FwVersion {
        fw_type,
        ip_instance: 0,
        index,
    };
    let b = ask(q, 8)?;
    // struct drm_amdgpu_info_firmware: ver at 0, feature at 4 = 8 bytes.
    assert_eq!(b.len(), 8);
    Ok((u32_at(&b, 0), u32_at(&b, 4)))
}

#[test]
fn fw_version_gfx_and_gmc() {
    assert_eq!(fw(AMDGPU_INFO_FW_GFX_ME, 0), Ok((0x8c, 0x1d)));
    assert_eq!(fw(AMDGPU_INFO_FW_GFX_PFP, 0), Ok((0x81, 0x1e)));
    assert_eq!(fw(AMDGPU_INFO_FW_GFX_CE, 0), Ok((0x86, 0x1f)));
    assert_eq!(fw(AMDGPU_INFO_FW_GFX_RLC, 0), Ok((0x101, 0x2)));
    // GMC reports the MC ucode version and feature 0.
    assert_eq!(fw(AMDGPU_INFO_FW_GMC, 0), Ok((0x4242, 0)));
}

#[test]
fn fw_version_absent_firmware_is_zero() {
    let zero = [
        0x01, 0x02, 0x0a, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x14, 0x15, 0x16, 0x17, 0x18,
        0x19, 0x1a, 0x1b, 0x1c,
    ];
    for t in zero {
        assert_eq!(fw(t, 0), Ok((0, 0)), "fw type {t:#x}");
    }
    // MEC index 0/1, SDMA index < num_instances (2), TA XGMI..SECUREDISPLAY.
    for i in [0, 1] {
        assert_eq!(fw(AMDGPU_INFO_FW_GFX_MEC, i), Ok((0, 0)));
        assert_eq!(fw(AMDGPU_INFO_FW_SDMA, i), Ok((0, 0)));
    }
    for i in 2..=7 {
        assert_eq!(fw(AMDGPU_INFO_FW_TA, i), Ok((0, 0)), "ta {i}");
    }
}

#[test]
fn fw_version_errors() {
    assert_eq!(fw(AMDGPU_INFO_FW_GFX_MEC, 2), Err(InfoError::Invalid));
    assert_eq!(fw(AMDGPU_INFO_FW_SDMA, 2), Err(InfoError::Invalid));
    for i in [0, 1, 8] {
        assert_eq!(fw(AMDGPU_INFO_FW_TA, i), Err(InfoError::Invalid), "ta {i}");
    }
    for t in [0, 0x09, 0x1d, 0xffff_ffff] {
        assert_eq!(fw(t, 0), Err(InfoError::Invalid), "fw type {t:#x}");
    }
    let q = InfoQuery::FwVersion {
        fw_type: AMDGPU_INFO_FW_GFX_ME,
        ip_instance: 1,
        index: 0,
    };
    assert_eq!(ask(q, 8), Err(InfoError::Invalid));
    let q = InfoQuery::FwVersion {
        fw_type: AMDGPU_INFO_FW_GFX_ME,
        ip_instance: 0,
        index: 0,
    };
    assert_eq!(ask(q, 3).unwrap(), [0x8c, 0, 0]);
}

#[test]
fn vram_gtt() {
    let b = ask(InfoQuery::VramGtt, 24).unwrap();
    // struct drm_amdgpu_info_vram_gtt: three u64 = 24 bytes.
    assert_eq!(b.len(), 24);
    // real_vram_size - vram_pin_size - AMDGPU_VM_RESERVED_VRAM (8 MiB).
    let vram = 2048 * MIB - 16 * MIB - 8 * MIB;
    assert_eq!(u64_at(&b, 0), vram);
    // min(visible - visible_pin_size, vram_size).
    assert_eq!(u64_at(&b, 8), 256 * MIB - 8 * MIB);
    assert_eq!(u64_at(&b, 16), 3072 * MIB - 4 * MIB);
    assert_eq!(ask(InfoQuery::VramGtt, 1000).unwrap().len(), 24);
}

#[test]
fn memory_info() {
    let b = ask(InfoQuery::Memory, 4096).unwrap();
    // struct drm_amdgpu_memory_info: three drm_amdgpu_heap_info of four u64
    // (total_heap_size, usable_heap_size, heap_usage, max_allocation):
    // 3 * 32 = 96 bytes; vram at 0, cpu_accessible_vram at 32, gtt at 64.
    assert_eq!(b.len(), 96);
    let l = live();
    let usable = 2048 * MIB - 16 * MIB - 8 * MIB;
    assert_eq!(u64_at(&b, 0), 2048 * MIB);
    assert_eq!(u64_at(&b, 8), usable);
    assert_eq!(u64_at(&b, 16), l.vram_usage);
    assert_eq!(u64_at(&b, 24), usable * 3 / 4);
    let vis = 248 * MIB;
    assert_eq!(u64_at(&b, 32), 256 * MIB);
    assert_eq!(u64_at(&b, 40), vis);
    assert_eq!(u64_at(&b, 48), l.vis_vram_usage);
    assert_eq!(u64_at(&b, 56), vis * 3 / 4);
    let gtt = 3072 * MIB - 4 * MIB;
    assert_eq!(u64_at(&b, 64), 3072 * MIB);
    assert_eq!(u64_at(&b, 72), gtt);
    assert_eq!(u64_at(&b, 80), l.gtt_usage);
    assert_eq!(u64_at(&b, 88), gtt * 3 / 4);
}

#[test]
fn pins_larger_than_heaps_do_not_wrap() {
    let mut f = pitcairn();
    f.real_vram_size = 4 * MIB;
    f.visible_vram_size = 2 * MIB;
    f.gtt_size = MIB;
    let b = ask_with(&f, InfoQuery::Memory, 96).unwrap();
    assert_eq!(u64_at(&b, 8), 0);
    assert_eq!(u64_at(&b, 40), 0);
    assert_eq!(u64_at(&b, 72), 0);
}

#[test]
fn counters() {
    let l = live();
    let u64_answer = |q| ask(q, 8).unwrap();
    assert_eq!(u64_answer(InfoQuery::VramUsage), l.vram_usage.to_le_bytes());
    assert_eq!(
        u64_answer(InfoQuery::VisVramUsage),
        l.vis_vram_usage.to_le_bytes()
    );
    assert_eq!(u64_answer(InfoQuery::GttUsage), l.gtt_usage.to_le_bytes());
    assert_eq!(u64_answer(InfoQuery::NumBytesMoved), 7u64.to_le_bytes());
    assert_eq!(u64_answer(InfoQuery::NumEvictions), 3u64.to_le_bytes());
    assert_eq!(
        u64_answer(InfoQuery::NumVramCpuPageFaults),
        5u64.to_le_bytes()
    );
    assert_eq!(
        ask(InfoQuery::VramLostCounter, 8).unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(ask(InfoQuery::VramUsage, 3).unwrap(), [0, 0, 0x11]);
}

#[test]
fn timestamp_reads_the_gpu_clock() {
    let mut hw = FakeHw::default();
    let req = InfoRequest {
        return_size: 8,
        query: InfoQuery::Timestamp,
    };
    let b = answer(&req, &pitcairn(), &live(), &mut hw).unwrap();
    assert_eq!(b, 0x0123_4567_89ab_cdefu64.to_le_bytes());
    assert_eq!(hw.clock_reads, 1);
}

#[test]
fn zeroed_tables() {
    // drm_amdgpu_info_gds: 8 u32 = 32 bytes; SI sets no GDS sizes.
    assert_eq!(ask(InfoQuery::GdsConfig, 64).unwrap(), [0u8; 32]);
    // drm_amdgpu_info_vce_clock_table: 6 entries of 4 u32 + 2 u32 = 104;
    // no DPM, so no VCE states.
    assert_eq!(ask(InfoQuery::VceClockTable, 200).unwrap(), [0u8; 104]);
    // drm_amdgpu_info_video_caps: 8 codecs of 6 u32 = 192; no UVD block.
    for cap_type in [0, 1] {
        let b = ask(InfoQuery::VideoCaps { cap_type }, 256).unwrap();
        assert_eq!(b, [0u8; 192]);
    }
    assert_eq!(
        ask(InfoQuery::VideoCaps { cap_type: 2 }, 192),
        Err(InfoError::Invalid)
    );
}

#[test]
fn max_ibs() {
    let b = ask(InfoQuery::MaxIbs, 64).unwrap();
    // u32 max_ibs[AMDGPU_HW_IP_NUM] from amdgpu_ring_max_ibs.
    assert_eq!(b.len(), 40);
    let got: Vec<u32> = (0..10).map(|i| u32_at(&b, 4 * i)).collect();
    assert_eq!(got, [192, 125, 49, 49, 49, 49, 49, 49, 16, 49]);
}

#[test]
fn sensor_is_enoent_without_dpm() {
    for t in [0, 1, 3, 0xc, 0xff] {
        let e = ask(InfoQuery::Sensor { sensor_type: t }, 4).unwrap_err();
        assert_eq!(e, InfoError::NoEntry);
        assert_eq!(e.errno(), errno::ENOENT);
    }
}

#[test]
fn ras_is_einval_on_si() {
    assert_eq!(
        ask(InfoQuery::RasEnabledFeatures, 8),
        Err(InfoError::Invalid)
    );
}

#[test]
fn unsupported_queries_are_distinct_and_einval() {
    let cases = [
        (InfoQuery::CrtcFromId { id: 1 }, AMDGPU_INFO_CRTC_FROM_ID),
        (
            InfoQuery::Vbios {
                vbios_type: 1,
                offset: 0,
            },
            AMDGPU_INFO_VBIOS,
        ),
        (
            InfoQuery::NumHandles { ip_type: 3 },
            AMDGPU_INFO_NUM_HANDLES,
        ),
    ];
    for (q, id) in cases {
        let e = ask(q, 16).unwrap_err();
        assert_eq!(e, InfoError::Unsupported(id));
        assert_eq!(e.errno(), errno::EINVAL);
    }
}

#[test]
fn gpuvm_fault_is_the_clients_last() {
    // struct drm_amdgpu_info_gpuvm_fault: addr u64, status u32, vmhub u32.
    let b = ask(InfoQuery::GpuvmFault, 16).unwrap();
    assert_eq!(b.len(), 16);
    assert_eq!(u64_at(&b, 0), 0x80_0000);
    assert_eq!(u32_at(&b, 8), 0x0300_0010);
    assert_eq!(u32_at(&b, 12), 0);
}
