//! SI DMA indirect buffers and the copy / fill packets (si_dma.c
//! si_dma_ring_emit_ib, si_dma_ring_pad_ib, si_dma_emit_copy_buffer,
//! si_dma_emit_fill_buffer).
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::sdma::{
    copy_packet, fill_packet, ib_packets, packet, pad_ib, SdmaError, SdmaRing, MAX_COPY_BYTES,
    MAX_FILL_BYTES,
};

#[test]
fn ib_packet_ends_on_an_8_dword_boundary() {
    // DMA_IB_PACKET(INDIRECT_BUFFER, 0, 0) after five NOPs
    let d = ib_packets(0xF4_0000_1020, 8).unwrap();
    assert_eq!(&d[..5], &[packet::NOP_DWORD; 5]);
    assert_eq!(d[5], 0x4000_0000);
    assert_eq!(d[6], 0x0000_1020);
    assert_eq!(d[7], (8 << 12) | 0xF4);
}

#[test]
fn ib_rejects_bad_buffers() {
    assert_eq!(ib_packets(0x1010, 8), Err(SdmaError::Misaligned));
    assert_eq!(ib_packets(0x1000, 0), Err(SdmaError::Empty));
    assert_eq!(ib_packets(0x1000, 1 << 20), Err(SdmaError::TooLong));
    assert_eq!(ib_packets(1 << 40, 8), Err(SdmaError::AddressTooHigh));
}

#[test]
fn ib_in_a_submission_lands_where_the_engine_expects_it() {
    // Every submission starts 16-aligned, so the IB packet ends at dword 8.
    let mut ring = SdmaRing::new(0, 4096).unwrap();
    ring.submit(&[1, 2, 3], 0).unwrap();
    let ib = ib_packets(0x2000, 8).unwrap();
    let s = ring.submit(&ib, 64).unwrap();
    assert_eq!(s.entries[0].0, 16);
    assert_eq!(s.entries[7], (23, (8 << 12)));
    assert_eq!((s.entries[7].0 + 1) % 8, 0);
}

#[test]
fn pad_ib_fills_to_a_multiple_of_8_dwords() {
    let mut ib = vec![1, 2, 3];
    pad_ib(&mut ib);
    assert_eq!(ib.len(), 8);
    assert!(ib[3..].iter().all(|&d| d == packet::NOP_DWORD));
    let mut full = vec![0; 16];
    pad_ib(&mut full);
    assert_eq!(full.len(), 16);
}

#[test]
fn copy_is_a_byte_copy_with_both_high_bytes() {
    // DMA_PACKET(COPY, 1, 0, 0, bytes): b = byte copy
    let d = copy_packet(0x12_0000_1000, 0xF4_0040_0000, 0x10000).unwrap();
    assert_eq!(d, [0x3401_0000, 0x0040_0000, 0x0000_1000, 0xF4, 0x12]);
}

#[test]
fn fill_counts_dwords_and_shifts_the_high_byte() {
    // DMA_PACKET(CONSTANT_FILL, 0, 0, 0, bytes / 4); hi << 16
    let d = fill_packet(0xF4_0040_0000, 0x5A5A_0001, 0x10000).unwrap();
    assert_eq!(d, [0xD000_4000, 0x0040_0000, 0x5A5A_0001, 0xF4 << 16]);
}

#[test]
fn copy_and_fill_refuse_what_the_engine_cannot_do() {
    assert_eq!(copy_packet(0, 0x1000, 0), Err(SdmaError::Empty));
    assert_eq!(
        copy_packet(0, 0x1000, MAX_COPY_BYTES + 1),
        Err(SdmaError::TooLong)
    );
    assert!(copy_packet(0, 0x1000, MAX_COPY_BYTES).is_ok());
    assert_eq!(copy_packet(1 << 40, 0, 4), Err(SdmaError::AddressTooHigh));
    assert_eq!(fill_packet(0x1002, 0, 4), Err(SdmaError::Misaligned));
    assert_eq!(fill_packet(0x1000, 0, 6), Err(SdmaError::Misaligned));
    assert_eq!(fill_packet(0x1000, 0, 0), Err(SdmaError::Empty));
    assert_eq!(
        fill_packet(0x1000, 0, MAX_FILL_BYTES + 4),
        Err(SdmaError::TooLong)
    );
}
