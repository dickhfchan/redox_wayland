//! SI interrupt handler ring (M3): si_ih_decode_iv, si_ih_get_wptr overflow
//! handling, rptr/wptr wrap, si_ih_irq_init register writes and the source
//! IDs registered by gfx_v6_0, si_dma, gmc_v6_0 and dce_v6_0.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::ih::{
    classify, decode_iv, irq_init_writes, CrtcEvent, EopRing, IhError, IhInit, IhRing, IrqSource,
    IvEntry, IV_ENTRY_BYTES,
};
use amdgpu_logic::RegWrite;

fn iv(src_id: u32, src_data: u32, ring_id: u32, vmid: u32) -> [u32; 4] {
    [src_id, src_data, ring_id | (vmid << 8), 0]
}

fn ring_with(size: usize, entries: &[(usize, [u32; 4])]) -> Vec<u8> {
    let mut mem = vec![0u8; size];
    for (at, dw) in entries {
        for (i, d) in dw.iter().enumerate() {
            mem[at + i * 4..at + i * 4 + 4].copy_from_slice(&d.to_le_bytes());
        }
    }
    mem
}

fn entry(src_id: u32, src_data: u32, ring_id: u8) -> IvEntry {
    IvEntry {
        client_id: 0,
        src_id,
        src_data,
        ring_id,
        vmid: 0,
        pasid: 0,
    }
}

#[test]
fn decode_masks_fields_like_si_ih_decode_iv() {
    let e = decode_iv([0xFFFF_FFB5, 0xFFFF_FFFF, 0xFFFF_0302, 0xFFFF_FFFF]);
    assert_eq!(IV_ENTRY_BYTES, 16);
    assert_eq!(e.client_id, 0, "AMDGPU_IRQ_CLIENTID_LEGACY");
    assert_eq!(e.src_id, 0xB5);
    assert_eq!(e.src_data, 0x0FFF_FFFF);
    assert_eq!(e.ring_id, 0x02);
    assert_eq!(e.vmid, 0x03);
    assert_eq!(e.pasid, 0, "SI IVs carry no PASID");
}

#[test]
fn ring_size_must_be_a_sane_power_of_two() {
    assert!(IhRing::new(64 * 1024).is_ok());
    for bad in [0, 16, 48, 3000, 1 << 21, u32::MAX] {
        assert_eq!(IhRing::new(bad).err(), Some(IhError::BadRingSize), "{bad}");
    }
}

#[test]
fn rb_cntl_encodes_the_size() {
    // order_base_2(65536 / 4) = 14: overflow enable + clear + size + writeback.
    assert_eq!(IhRing::new(64 * 1024).unwrap().rb_cntl(), 0x8001_011C);
    assert_eq!(IhRing::new(256).unwrap().rb_cntl(), 0x8001_010C);
}

#[test]
fn entries_are_read_until_wptr_and_rptr_wraps() {
    let mut ring = IhRing::new(64).unwrap();
    let mem = ring_with(64, &[(48, iv(181, 0, 0, 0)), (0, iv(224, 0, 0, 0))]);
    // Move rptr to the last slot first.
    let skip = ring_with(64, &[]);
    for _ in 0..3 {
        ring.next(&skip, 48).unwrap().unwrap();
    }
    assert_eq!(ring.rptr(), 48);
    assert_eq!(ring.pending_entries(16), 2);
    assert_eq!(ring.next(&mem, 16).unwrap().unwrap(), entry(181, 0, 0));
    assert_eq!(ring.rptr(), 0, "wrapped");
    assert_eq!(ring.next(&mem, 16).unwrap().unwrap(), entry(224, 0, 0));
    assert!(ring.next(&mem, 16).is_none());
    assert_eq!(
        ring.rptr_write(),
        RegWrite {
            reg: 0xF82,
            value: 16
        }
    );
}

#[test]
fn overflow_moves_rptr_past_the_oldest_overwritten_entry() {
    let mut ring = IhRing::new(256).unwrap();
    let r = ring.read_wptr(0x41);
    assert!(r.overflow);
    assert_eq!(r.wptr, 0x40);
    assert_eq!(ring.rptr(), 0x50, "(wptr + 16) & mask");
    // Wrapping case: wptr at the last slot.
    let r = ring.read_wptr(0xF1);
    assert_eq!((r.wptr, ring.rptr()), (0xF0, 0x00));
    let r = ring.read_wptr(0x20);
    assert!(!r.overflow);
    assert_eq!(ring.rptr(), 0x00);
}

#[test]
fn overflow_clear_toggles_the_clear_bit() {
    let w = IhRing::overflow_clear_writes(0x0001_011D);
    assert_eq!(
        w,
        [
            RegWrite {
                reg: 0xF80,
                value: 0x8001_011D
            },
            RegWrite {
                reg: 0xF80,
                value: 0x0001_011D
            },
        ]
    );
}

#[test]
fn garbage_wptr_is_masked_to_an_entry_boundary() {
    let mut ring = IhRing::new(256).unwrap();
    let r = ring.read_wptr(0xFFFF_FF2C);
    assert_eq!(r.wptr, 0x20, "masked to the ring and to 16 bytes");
    assert_eq!(ring.pending_entries(r.wptr), 2);
}

#[test]
fn ring_memory_must_match_the_ring_size() {
    let mut ring = IhRing::new(256).unwrap();
    let short = vec![0u8; 128];
    assert_eq!(ring.next(&short, 0x20), Some(Err(IhError::BadRingBuffer)));
    assert_eq!(ring.rptr(), 0, "no progress on error");
}

#[test]
fn drain_stops_after_the_per_pass_limit() {
    let mut ring = IhRing::new(1024).unwrap();
    let mem = ring_with(1024, &[]);
    let got = ring.drain(&mem, 0x3F0, 32).unwrap();
    assert_eq!(got.len(), 32);
    assert_eq!(ring.rptr(), 32 * 16);
}

#[test]
fn classify_m3_and_m4_sources() {
    let c = |s, d, r| classify(&entry(s, d, r));
    assert_eq!(c(181, 0, 0), IrqSource::CpEndOfPipe(EopRing::Gfx));
    assert_eq!(c(181, 0, 2), IrqSource::CpEndOfPipe(EopRing::Compute(1)));
    assert_eq!(c(181, 0, 9), IrqSource::CpEndOfPipe(EopRing::Other(9)));
    assert_eq!(c(184, 0, 0), IrqSource::CpPrivilegedReg { ring_id: 0 });
    assert_eq!(c(185, 0, 1), IrqSource::CpPrivilegedInst { ring_id: 1 });
    assert_eq!(c(224, 0, 0), IrqSource::DmaTrap { instance: 0 });
    assert_eq!(c(244, 0, 0), IrqSource::DmaTrap { instance: 1 });
    assert_eq!(
        c(146, 7, 0),
        IrqSource::VmFault {
            src_id: 146,
            data: 7
        }
    );
    assert_eq!(
        c(147, 0, 0),
        IrqSource::VmFault {
            src_id: 147,
            data: 0
        }
    );
}

#[test]
fn classify_display_sources() {
    let c = |s, d| classify(&entry(s, d, 0));
    let crtc = |crtc, event| IrqSource::Crtc { crtc, event };
    assert_eq!(c(1, 0), crtc(0, CrtcEvent::Vblank));
    assert_eq!(c(6, 1), crtc(5, CrtcEvent::Vline));
    assert_eq!(c(3, 9), crtc(2, CrtcEvent::Other(9)));
    assert_eq!(c(8, 0), IrqSource::PageFlip { crtc: 0 });
    assert_eq!(c(18, 0), IrqSource::PageFlip { crtc: 5 });
    assert_eq!(c(42, 3), IrqSource::Hotplug { hpd: 3 });
    assert_eq!(
        c(42, 6),
        IrqSource::Unknown {
            src_id: 42,
            data: 6
        }
    );
    assert_eq!(c(9, 0), IrqSource::Unknown { src_id: 9, data: 0 });
    assert_eq!(c(7, 0), IrqSource::Unknown { src_id: 7, data: 0 });
    assert_eq!(c(0, 0), IrqSource::Unknown { src_id: 0, data: 0 });
}

fn init() -> IhInit {
    IhInit {
        ring_addr: 0xF4_0020_0000,
        wptr_addr: 0x12_3456_7890,
        dummy_page_addr: 0x8765_4000,
        interrupt_cntl: 0xFFFF_FFFF,
        ih_rb_cntl: 0x8001_011D,
        ih_cntl: 0x0108_0011,
        msi: true,
    }
}

#[test]
fn irq_init_matches_si_ih_irq_init() {
    let ring = IhRing::new(64 * 1024).unwrap();
    let w = |reg, value| RegWrite { reg, value };
    assert_eq!(
        irq_init_writes(&ring, &init()).unwrap(),
        vec![
            w(0xF80, 0x8001_011C), // disable: IH_RB_CNTL &= ~IH_RB_ENABLE
            w(0xF86, 0x0108_0010), // IH_CNTL &= ~ENABLE_INTR
            w(0xF82, 0),
            w(0xF83, 0),
            w(0x151B, 0x0087_6540), // INTERRUPT_CNTL2 = dummy >> 8
            w(0x151A, 0xFFFF_FFF6), // INTERRUPT_CNTL without bits 0 and 3
            w(0xF81, 0xF400_2000),  // IH_RB_BASE = ring >> 8
            w(0xF85, 0x3456_7890),  // WPTR_ADDR_LO
            w(0xF84, 0x12),         // WPTR_ADDR_HI & 0xff
            w(0xF80, 0x8001_011C),  // IH_RB_CNTL
            w(0xF82, 0),
            w(0xF83, 0),
            w(0xF86, 0x0108_0010), // credits 0x10, clean 0x10, vmid 0, RPTR_REARM
            w(0xF86, 0x0108_0011), // enable: ENABLE_INTR
            w(0xF80, 0x8001_011D), // IH_RB_ENABLE
        ]
    );
}

#[test]
fn irq_init_without_msi_and_bad_addresses() {
    let ring = IhRing::new(64 * 1024).unwrap();
    let no_msi = IhInit {
        msi: false,
        ..init()
    };
    let w = irq_init_writes(&ring, &no_msi).unwrap();
    assert_eq!(
        w[12],
        RegWrite {
            reg: 0xF86,
            value: 0x0108_0000
        }
    );
    for bad in [
        IhInit {
            ring_addr: 0xF4_0020_0080,
            ..init()
        },
        IhInit {
            wptr_addr: 0x12_3456_7892,
            ..init()
        },
        IhInit {
            dummy_page_addr: 0x8765_4010,
            ..init()
        },
    ] {
        assert_eq!(
            irq_init_writes(&ring, &bad).err(),
            Some(IhError::Misaligned)
        );
    }
    let high = IhInit {
        ring_addr: 1 << 40,
        ..init()
    };
    assert_eq!(
        irq_init_writes(&ring, &high).err(),
        Some(IhError::AddressTooHigh)
    );
}
