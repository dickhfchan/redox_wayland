//! SI async DMA ring (si_dma.c): start/stop register sequences, the
//! fence + trap packets, NOP padding to the fetch size and pointer math.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::ih::{src, IvEntry};
use amdgpu_logic::sdma::{
    count_traps, fence_trap, packet, regs, stop_writes, write_packet, SdmaError, SdmaInit,
    SdmaRing, ALIGN_DWORDS,
};
use amdgpu_logic::RegWrite;

const DMA1: u32 = 0x200;

fn init(instance: usize) -> SdmaInit {
    SdmaInit {
        instance,
        ring_addr: 0x11000,
        rptr_addr: 0x10100,
        dma_cntl: regs::CTXEMPTY_INT_ENABLE | 0x40,
    }
}

#[test]
fn header_matches_dma_packet_macro() {
    // DMA_PACKET(DMA_PACKET_FENCE, 0, 0, 0, 0) and (WRITE, 0, 0, 0, 1)
    assert_eq!(packet::header(packet::FENCE, 0), 0x6000_0000);
    assert_eq!(packet::header(packet::WRITE, 1), 0x2000_0001);
    assert_eq!(packet::header(packet::TRAP, 0), 0x7000_0000);
    assert_eq!(packet::NOP_DWORD, 0xF000_0000);
}

#[test]
fn fence_then_trap_as_si_dma_ring_emit_fence() {
    let d = fence_trap(0x12_3456_7894, 0xCAFE_0001).unwrap();
    assert_eq!(
        d,
        [0x6000_0000, 0x3456_7894, 0x12, 0xCAFE_0001, 0x7000_0000]
    );
}

#[test]
fn fence_and_write_reject_bad_addresses() {
    assert_eq!(fence_trap(0x1002, 1), Err(SdmaError::Misaligned));
    assert_eq!(fence_trap(1 << 40, 1), Err(SdmaError::AddressTooHigh));
    assert_eq!(write_packet(0x1001, 1), Err(SdmaError::Misaligned));
}

#[test]
fn write_packet_as_si_dma_ring_test_ring() {
    let d = write_packet(0x10200, 0xDEAD_BEEF).unwrap();
    assert_eq!(d, [0x2000_0001, 0x10200, 0, 0xDEAD_BEEF]);
}

#[test]
fn start_follows_si_dma_start_with_the_trap_enabled() {
    let mut ring = SdmaRing::new(0, 4096).unwrap();
    let w = ring.start_writes(&init(0)).unwrap();
    let size = 10 << 1; // 1024 dwords
    assert_eq!(
        w,
        vec![
            RegWrite::new(regs::DMA_SEM_INCOMPLETE_TIMER_CNTL, 0),
            RegWrite::new(regs::DMA_SEM_WAIT_FAIL_TIMER_CNTL, 0),
            RegWrite::new(regs::DMA_RB_CNTL, size),
            RegWrite::new(regs::DMA_RB_RPTR, 0),
            RegWrite::new(regs::DMA_RB_WPTR, 0),
            RegWrite::new(regs::DMA_RB_RPTR_ADDR_LO, 0x10100),
            RegWrite::new(regs::DMA_RB_RPTR_ADDR_HI, 0),
            RegWrite::new(regs::DMA_RB_BASE, 0x110),
            RegWrite::new(regs::DMA_IB_CNTL, regs::IB_ENABLE | regs::CMD_VMID_FORCE),
            RegWrite::new(regs::DMA_CNTL, 0x40 | regs::TRAP_ENABLE),
            RegWrite::new(regs::DMA_RB_WPTR, 0),
            RegWrite::new(
                regs::DMA_RB_CNTL,
                size | regs::RPTR_WRITEBACK_ENABLE | regs::RB_ENABLE
            ),
        ]
    );
}

#[test]
fn instance_one_uses_its_register_offset() {
    let mut ring = SdmaRing::new(1, 4096).unwrap();
    let w = ring.start_writes(&init(1)).unwrap();
    assert!(w.iter().all(|w| w.reg >= regs::DMA_RB_CNTL + DMA1));
    assert_eq!(
        stop_writes(1, 0x15, 0x41).unwrap(),
        [
            RegWrite::new(regs::DMA_RB_CNTL + DMA1, 0x14),
            RegWrite::new(regs::DMA_CNTL + DMA1, 0x40),
        ]
    );
    assert!(SdmaRing::new(2, 4096).is_err());
    assert!(stop_writes(2, 0, 0).is_none());
}

#[test]
fn start_rejects_bad_addresses_and_sizes() {
    assert_eq!(SdmaRing::new(0, 3000).unwrap_err(), SdmaError::BadRingSize);
    assert_eq!(SdmaRing::new(0, 512).unwrap_err(), SdmaError::BadRingSize);
    assert_eq!(
        SdmaRing::new(0, 1 << 19).unwrap_err(),
        SdmaError::BadRingSize
    );
    let mut ring = SdmaRing::new(0, 4096).unwrap();
    let mut bad = init(0);
    bad.ring_addr = 0x11080;
    assert_eq!(ring.start_writes(&bad), Err(SdmaError::Misaligned));
    let mut bad = init(0);
    bad.rptr_addr = 0x10102;
    assert_eq!(ring.start_writes(&bad), Err(SdmaError::Misaligned));
    let mut bad = init(0);
    bad.ring_addr = 1 << 40;
    assert_eq!(ring.start_writes(&bad), Err(SdmaError::AddressTooHigh));
}

#[test]
fn submit_pads_with_nops_to_the_fetch_size() {
    let mut ring = SdmaRing::new(0, 4096).unwrap();
    let s = ring.submit(&[1, 2, 3, 4, 5], 0).unwrap();
    assert_eq!(s.entries.len(), ALIGN_DWORDS as usize);
    assert_eq!(&s.entries[..5], &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]);
    assert!(s.entries[5..].iter().all(|&(_, d)| d == packet::NOP_DWORD));
    assert_eq!(s.wptr, RegWrite::new(regs::DMA_RB_WPTR, 64));
    assert_eq!(ring.wptr_bytes(), 64);
    // An already aligned submission gets no padding.
    let s = ring.submit(&[7; 16], 64).unwrap();
    assert_eq!(s.entries.len(), 16);
    assert_eq!(s.entries[0], (16, 7));
    assert_eq!(s.wptr.value, 128);
}

#[test]
fn submit_wraps_and_respects_the_read_pointer() {
    let mut ring = SdmaRing::new(0, 1024).unwrap(); // 256 dwords
    for i in 0..15 {
        ring.submit(&[0; 16], i * 64).unwrap();
    }
    // 240 dwords used, rptr still at 0: 15 free, one 16-dword block won't fit.
    assert_eq!(ring.submit(&[0; 3], 0).unwrap_err(), SdmaError::RingFull);
    // Once the engine has read everything, the next block fills the end.
    let s = ring.submit(&[9; 3], 960).unwrap();
    assert_eq!(s.entries[0], (240, 9));
    assert_eq!(s.wptr.value, 0, "wptr wraps to the start");
    let s = ring.submit(&[8], 0).unwrap();
    assert_eq!(s.entries[0], (0, 8));
}

#[test]
fn rejects_an_empty_or_oversized_submission() {
    let mut ring = SdmaRing::new(0, 1024).unwrap();
    assert_eq!(ring.submit(&[], 0).unwrap_err(), SdmaError::Empty);
    assert_eq!(ring.submit(&[0; 256], 0).unwrap_err(), SdmaError::RingFull);
}

#[test]
fn read_pointer_comes_in_bytes() {
    let mut ring = SdmaRing::new(0, 4096).unwrap();
    assert!(ring.is_idle(0));
    ring.submit(&[1], 0).unwrap();
    assert!(!ring.is_idle(0));
    assert!(ring.is_idle(64));
    // The writeback has the ring offset in bits 17:2 only.
    assert_eq!(SdmaRing::rptr_bytes(0xFFFC_0043), 0x40);
}

#[test]
fn counts_only_its_instances_traps() {
    let iv = |id| IvEntry {
        client_id: 0,
        src_id: id,
        src_data: 0,
        ring_id: 0,
        vmid: 0,
        pasid: 0,
    };
    let ivs = [
        iv(src::DMA0_TRAP),
        iv(src::HPD),
        iv(src::DMA1_TRAP),
        iv(src::DMA0_TRAP),
    ];
    assert_eq!(count_traps(&ivs, 0), 2);
    assert_eq!(count_traps(&ivs, 1), 1);
}
