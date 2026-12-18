//! The ring frame of a user job on the gfx ring (`amdgpu_ib_schedule`
//! with gfx_v6_0's ring functions): pipeline sync, VM flush, HDP flush,
//! context control, the IBs, HDP invalidate, the fence.
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::gfx::job::{job_frame, pipeline_sync_packets, vm_flush_packets, Job, JobIb};
use amdgpu_logic::gfx::pm4::{
    cntxcntl_packets, fence_packets, hdp_flush_packets, hdp_invalidate_packets, ib_packets,
    packet3, wreg_packets, GfxError, Ib,
};

const WAIT_REG_MEM: u32 = 0x3C;
const PFP_SYNC_ME: u32 = 0x42;
const SWITCH_BUFFER: u32 = 0x8B;
const VM_INVALIDATE_REQUEST: u32 = 0x051E;

#[test]
fn pipeline_sync_waits_for_the_last_fence() {
    let d = pipeline_sync_packets(0xF4_0000_1100, 7).unwrap();
    assert_eq!(
        d,
        [
            packet3(WAIT_REG_MEM, 5),
            (1 << 4) | 3 | (1 << 8), // memory, equal, PFP
            0x0000_1100,
            0xF4,
            7,
            0xFFFF_FFFF,
            4,
            packet3(SWITCH_BUFFER, 0),
            0,
            packet3(SWITCH_BUFFER, 0),
            0,
        ]
    );
    assert_eq!(pipeline_sync_packets(0x1102, 1), Err(GfxError::Misaligned));
}

#[test]
fn vm_flush_sets_the_base_and_invalidates() {
    let d = vm_flush_packets(3, 0xF4_0020_0000).unwrap();
    let mut want = Vec::new();
    want.extend(wreg_packets(0x054F + 3, (0xF4_0020_0000u64 >> 12) as u32));
    want.extend(wreg_packets(VM_INVALIDATE_REQUEST, 1 << 3));
    want.extend([
        packet3(WAIT_REG_MEM, 5),
        0,
        VM_INVALIDATE_REQUEST,
        0,
        0,
        0,
        0x20,
        packet3(PFP_SYNC_ME, 0),
        0,
        packet3(SWITCH_BUFFER, 0),
        0,
        packet3(SWITCH_BUFFER, 0),
        0,
    ]);
    assert_eq!(d, want);
    // VMIDs 8..15 use the second register bank.
    let d = vm_flush_packets(9, 0x1000).unwrap();
    assert_eq!(&d[..5], &wreg_packets(0x050E + 1, 1));
}

#[test]
fn vm_flush_refusals() {
    assert_eq!(vm_flush_packets(16, 0x1000), Err(GfxError::BadVmid));
    assert_eq!(vm_flush_packets(1, 0x1800), Err(GfxError::Misaligned));
    assert_eq!(vm_flush_packets(1, 1 << 40), Err(GfxError::AddressTooHigh));
}

/// `_preamble`: AMDGPU_IB_FLAG_PREAMBLE, which v6.12 no longer acts on.
fn ib(addr: u64, len_dw: u32, ce: bool, _preamble: bool) -> JobIb {
    JobIb { addr, len_dw, ce }
}

#[test]
fn frame_in_linux_order() {
    let ibs = [
        ib(0x10_0000, 16, true, true),
        ib(0x20_0000, 32, false, false),
    ];
    let job = Job {
        vmid: 2,
        pd_addr: 0xF4_0040_0000,
        ibs: &ibs,
        fence_addr: 0xF4_0000_1500,
        seq: 11,
        prev_seq: 10,
        ctx_switch: true,
        user_fence: None,
    };
    let d = job_frame(&job).unwrap();
    let mut want = Vec::new();
    want.extend(pipeline_sync_packets(0xF4_0000_1500, 10).unwrap());
    want.extend(vm_flush_packets(2, 0xF4_0040_0000).unwrap());
    want.extend(hdp_flush_packets());
    want.extend(cntxcntl_packets(true));
    let first = Ib {
        addr: 0x10_0000,
        len_dw: 16,
        vmid: 2,
        ce: true,
    };
    want.extend(ib_packets(&first, true).unwrap());
    let second = Ib {
        addr: 0x20_0000,
        len_dw: 32,
        vmid: 2,
        ce: false,
    };
    want.extend(ib_packets(&second, false).unwrap());
    want.extend(hdp_invalidate_packets());
    want.extend(fence_packets(0xF4_0000_1500, 11, false, true).unwrap());
    assert_eq!(d, want);
}

#[test]
fn preamble_runs_without_a_context_switch() {
    let ibs = [
        ib(0x10_0000, 16, true, true),
        ib(0x20_0000, 32, false, false),
    ];
    let job = Job {
        vmid: 2,
        pd_addr: 0x40_0000,
        ibs: &ibs,
        fence_addr: 0x1500,
        seq: 11,
        prev_seq: 10,
        ctx_switch: false,
        user_fence: None,
    };
    let d = job_frame(&job).unwrap();
    let preamble_ib = ib_packets(
        &Ib {
            addr: 0x10_0000,
            len_dw: 16,
            vmid: 2,
            ce: true,
        },
        false,
    )
    .unwrap();
    assert!(d
        .windows(preamble_ib.len())
        .any(|w| w == preamble_ib.as_slice()));
    let main_ib = ib_packets(
        &Ib {
            addr: 0x20_0000,
            len_dw: 32,
            vmid: 2,
            ce: false,
        },
        false,
    )
    .unwrap();
    assert!(d.windows(main_ib.len()).any(|w| w == main_ib.as_slice()));
}

#[test]
fn bad_ibs_are_refused() {
    let job = |ibs: &[JobIb]| {
        job_frame(&Job {
            vmid: 1,
            pd_addr: 0x1000,
            ibs,
            fence_addr: 0x1500,
            seq: 2,
            prev_seq: 1,
            ctx_switch: true,
            user_fence: None,
        })
    };
    assert_eq!(job(&[]), Err(GfxError::Empty));
    assert_eq!(job(&[ib(0x10_0000, 0, false, false)]), Err(GfxError::Empty));
    assert_eq!(
        job(&[ib(0x10_0002, 4, false, false)]),
        Err(GfxError::Misaligned)
    );
    assert_eq!(
        job(&[ib(1 << 40, 4, false, false)]),
        Err(GfxError::AddressTooHigh)
    );
}

#[test]
fn user_fence_comes_before_the_ring_fence() {
    let ibs = [ib(0x10_0000, 16, false, false)];
    let job = Job {
        vmid: 1,
        pd_addr: 0x40_0000,
        ibs: &ibs,
        fence_addr: 0x1500,
        seq: 9,
        prev_seq: 8,
        ctx_switch: false,
        user_fence: Some((0x30_0040, 5)),
    };
    let d = job_frame(&job).unwrap();
    let user = fence_packets(0x30_0040, 5, true, false).unwrap();
    let ring = fence_packets(0x1500, 9, false, true).unwrap();
    assert!(d.ends_with(&[&user[..], &ring[..]].concat()));
    let odd = Job {
        user_fence: Some((0x30_0044, 5)),
        ..job
    };
    assert_eq!(job_frame(&odd), Err(GfxError::Misaligned));
}
