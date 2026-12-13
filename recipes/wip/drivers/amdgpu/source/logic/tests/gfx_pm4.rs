//! SI PM4 (sid.h PACKET3 / PACKET2) and the gfx ring packets of gfx_v6_0.c:
//! ring/IB test, emit_ib, emit_fence, emit_wreg (HDP flush), vgt flush,
//! cntxcntl, ME_INITIALIZE. Expected dwords are derived from the macros in
//! the comments.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gfx::pm4::{
    cntxcntl_packets, config_reg_offset, context_reg_offset, fence_packets, hdp_flush_packets,
    hdp_invalidate_packets, header, ib_packets, ib_test_frame, me_initialize_packets, op, packet2,
    packet3, scratch_write_packets, set_config_reg, set_context_reg, vgt_flush_packets,
    wreg_packets, GfxError, Ib, CP_PACKET2, GFX_ALIGN_DWORDS, GFX_NOP, SET_CONFIG_REG_END,
    SET_CONFIG_REG_START, SET_CONTEXT_REG_END, SET_CONTEXT_REG_START,
};

#[test]
fn packet3_matches_the_sid_h_macro() {
    // PACKET3(op, n) = (3 << 30) | ((op & 0xFF) << 8) | ((n & 0x3FFF) << 16)
    // PACKET3(SET_CONFIG_REG = 0x68, 1) = 0xC000_0000 | 0x6800 | 0x1_0000
    assert_eq!(packet3(op::SET_CONFIG_REG, 1), 0xC001_6800);
    // PACKET3(INDIRECT_BUFFER = 0x3F, 2)
    assert_eq!(packet3(op::INDIRECT_BUFFER, 2), 0xC002_3F00);
    // PACKET3(EVENT_WRITE_EOP = 0x47, 4)
    assert_eq!(packet3(op::EVENT_WRITE_EOP, 4), 0xC004_4700);
    // PACKET3(ME_INITIALIZE = 0x44, 5)
    assert_eq!(packet3(op::ME_INITIALIZE, 5), 0xC005_4400);
    // PACKET3(PREAMBLE_CNTL = 0x4A, 0), PACKET3(CLEAR_STATE = 0x12, 0)
    assert_eq!(packet3(op::PREAMBLE_CNTL, 0), 0xC000_4A00);
    assert_eq!(packet3(op::CLEAR_STATE, 0), 0xC000_1200);
    // The macro masks: op to 8 bits, n to 14 bits.
    assert_eq!(packet3(0x1FF, 0x7FFF), 0xFFFF_FF00);
}

#[test]
fn header_counts_body_dwords_minus_one() {
    // Three body dwords after the header: n = 2.
    assert_eq!(header(op::INDIRECT_BUFFER, 3), Ok(0xC002_3F00));
    assert_eq!(header(op::NOP, 0x4000), Ok(packet3(op::NOP, 0x3FFF)));
    assert_eq!(header(op::NOP, 0), Err(GfxError::Empty));
    assert_eq!(header(op::NOP, 0x4001), Err(GfxError::TooLong));
}

#[test]
fn packet2_is_the_gfx_ring_nop() {
    // gfx_v6_0_ring_funcs_gfx: .nop = 0x80000000 (CP_PACKET2), align 0xff.
    assert_eq!(CP_PACKET2, 0x8000_0000);
    assert_eq!(GFX_NOP, 0x8000_0000);
    assert_eq!(packet2(0), GFX_NOP);
    assert_eq!(packet2(0xFFFF_FFFF), 0xBFFF_FFFF);
    assert_eq!(GFX_ALIGN_DWORDS, 256);
}

#[test]
fn register_offsets_are_relative_to_the_range_start() {
    assert_eq!(SET_CONFIG_REG_START, 0x2000);
    assert_eq!(SET_CONFIG_REG_END, 0x2C00);
    assert_eq!(SET_CONTEXT_REG_START, 0xA000);
    assert_eq!(SET_CONTEXT_REG_END, 0xA400);
    // mmSCRATCH_REG0 0x2140 - 0x2000
    assert_eq!(config_reg_offset(0x2140), Ok(0x140));
    assert_eq!(config_reg_offset(0x2BFF), Ok(0xBFF));
    assert_eq!(
        config_reg_offset(0x1FFF),
        Err(GfxError::RegOutOfRange { reg: 0x1FFF })
    );
    assert_eq!(
        config_reg_offset(0x2C00),
        Err(GfxError::RegOutOfRange { reg: 0x2C00 })
    );
    // mmPA_SC_RASTER_CONFIG 0xA0D4 - 0xA000
    assert_eq!(context_reg_offset(0xA0D4), Ok(0xD4));
    assert_eq!(
        context_reg_offset(0x2140),
        Err(GfxError::RegOutOfRange { reg: 0x2140 })
    );
    assert_eq!(
        context_reg_offset(0xA400),
        Err(GfxError::RegOutOfRange { reg: 0xA400 })
    );
}

#[test]
fn set_reg_packets_check_the_whole_run() {
    assert_eq!(
        set_config_reg(0x2140, &[0xDEAD_BEEF]),
        Ok(vec![0xC001_6800, 0x140, 0xDEAD_BEEF])
    );
    // PACKET3(SET_CONTEXT_REG = 0x69, 2), 0x316, 0xe, 0x10 (cp_gfx_start).
    assert_eq!(
        set_context_reg(0xA316, &[0xE, 0x10]),
        Ok(vec![0xC002_6900, 0x316, 0xE, 0x10])
    );
    // Last register of a run must still be in range.
    assert!(set_context_reg(0xA3FF, &[1]).is_ok());
    assert_eq!(
        set_context_reg(0xA3FF, &[1, 2]),
        Err(GfxError::RegOutOfRange { reg: 0xA400 })
    );
    assert_eq!(set_config_reg(0x2140, &[]), Err(GfxError::Empty));
}

#[test]
fn scratch_write_is_the_ring_and_ib_test_content() {
    // PACKET3(SET_CONFIG_REG, 1), mmSCRATCH_REG0 - START, 0xDEADBEEF
    assert_eq!(scratch_write_packets(), [0xC001_6800, 0x140, 0xDEAD_BEEF]);
}

#[test]
fn ib_packet_as_gfx_v6_0_ring_emit_ib() {
    let ib = Ib {
        addr: 0x12_3456_7800,
        len_dw: 3,
        vmid: 0,
        ce: false,
    };
    // PACKET3(INDIRECT_BUFFER, 2), addr & ~3, upper & 0xFFFF, len | vmid << 24
    assert_eq!(
        ib_packets(&ib, false).unwrap(),
        [0xC002_3F00, 0x3456_7800, 0x12, 3]
    );
    // CE IB with a context switch: SWITCH_BUFFER (0x8B) first.
    let ce = Ib {
        vmid: 5,
        ce: true,
        ..ib
    };
    assert_eq!(
        ib_packets(&ce, true).unwrap(),
        [
            0xC000_8B00, // PACKET3(SWITCH_BUFFER, 0)
            0,
            0xC002_3100, // PACKET3(INDIRECT_BUFFER_CONST, 2)
            0x3456_7800,
            0x12,
            0x0500_0003,
        ]
    );
}

#[test]
fn ib_packet_rejects_bad_input() {
    let ok = Ib {
        addr: 0x1000,
        len_dw: 3,
        vmid: 0,
        ce: false,
    };
    let bad = |ib: Ib| ib_packets(&ib, false).unwrap_err();
    assert_eq!(bad(Ib { addr: 0x1002, ..ok }), GfxError::Misaligned);
    assert_eq!(
        bad(Ib {
            addr: 1 << 40,
            ..ok
        }),
        GfxError::AddressTooHigh
    );
    assert_eq!(bad(Ib { len_dw: 0, ..ok }), GfxError::Empty);
    assert_eq!(
        bad(Ib {
            len_dw: 1 << 20,
            ..ok
        }),
        GfxError::TooLong
    );
    assert_eq!(bad(Ib { vmid: 16, ..ok }), GfxError::BadVmid);
}

#[test]
fn fence_as_gfx_v6_0_ring_emit_fence() {
    let addr = 0xAB_1234_5670;
    let d = fence_packets(addr, 0x1_0000_0007, false, true).unwrap();
    assert_eq!(
        d,
        [
            // SET_CONFIG_REG CP_COHER_CNTL2 (0x217A - 0x2000) = 0
            0xC001_6800,
            0x17A,
            0,
            // PACKET3(SURFACE_SYNC = 0x43, 3); TCL1 (22) | TC (23) |
            // SH_KCACHE (27) | SH_ICACHE (29); size; base; poll interval 10
            0xC003_4300,
            0x28C0_0000,
            0xFFFF_FFFF,
            0,
            10,
            // PACKET3(EVENT_WRITE_EOP, 4);
            // EVENT_TYPE(CACHE_FLUSH_AND_INV_TS_EVENT = 20) | EVENT_INDEX(5)
            0xC004_4700,
            0x514,
            0x1234_5670,
            // upper & 0xFFFF | DATA_SEL 1 << 29 | INT_SEL 2 << 24
            0xAB | (1 << 29) | (2 << 24),
            7,
            1,
        ]
    );
    // 64-bit write without interrupt: DATA_SEL 2, INT_SEL 0.
    let d = fence_packets(0x1000, 5, true, false).unwrap();
    assert_eq!(d[11], 2 << 29);
}

#[test]
fn fence_rejects_bad_addresses() {
    assert_eq!(
        fence_packets(0x1002, 1, false, true),
        Err(GfxError::Misaligned)
    );
    assert_eq!(
        fence_packets(0x1004, 1, true, true),
        Err(GfxError::Misaligned)
    );
    assert_eq!(
        fence_packets(1 << 40, 1, false, true),
        Err(GfxError::AddressTooHigh)
    );
}

#[test]
fn wreg_and_hdp_packets() {
    // PACKET3(WRITE_DATA = 0x37, 3); ENGINE_SEL(1 = pfp, gfx ring) | DST_SEL(0)
    assert_eq!(
        wreg_packets(0x1234, 9),
        [0xC003_3700, 0x4000_0000, 0x1234, 0, 9]
    );
    // si_flush_hdp: mmHDP_MEM_COHERENCY_FLUSH_CNTL (0x1520) = 1
    assert_eq!(hdp_flush_packets(), wreg_packets(0x1520, 1));
    // si_invalidate_hdp: mmHDP_DEBUG0 (0xBCC) = 1
    assert_eq!(hdp_invalidate_packets(), wreg_packets(0xBCC, 1));
}

#[test]
fn vgt_flush_and_context_control() {
    // PACKET3(EVENT_WRITE = 0x46, 0), EVENT_TYPE(VGT_FLUSH = 36) | EVENT_INDEX(0)
    assert_eq!(vgt_flush_packets(), [0xC000_4600, 36]);
    // PACKET3(CONTEXT_CONTROL = 0x28, 1), 0x80000000, 0
    assert_eq!(cntxcntl_packets(false), [0xC001_2800, 0x8000_0000, 0]);
    assert_eq!(
        cntxcntl_packets(true),
        [0xC000_4600, 36, 0xC001_2800, 0x8000_0000, 0]
    );
}

#[test]
fn me_initialize_as_cp_gfx_start() {
    // Pitcairn max_hw_contexts = 8 -> 7. SET_BASE(0x11, 2) with
    // BASE_INDEX(CE_PARTITION_BASE = 3), 0xc000, 0xe000.
    assert_eq!(
        me_initialize_packets(8).unwrap(),
        [
            0xC005_4400,
            1,
            0,
            7,
            1 << 16, // ME_INITIALIZE_DEVICE_ID(1)
            0,
            0,
            0xC002_1100,
            3,
            0xC000,
            0xE000,
        ]
    );
    assert_eq!(me_initialize_packets(0), Err(GfxError::Empty));
}

#[test]
fn ib_test_frame_as_amdgpu_ib_schedule_without_a_job() {
    let f = ib_test_frame(0x4000, 0x2000, 1).unwrap();
    let mut want = Vec::new();
    want.extend(hdp_flush_packets());
    want.extend(
        ib_packets(
            &Ib {
                addr: 0x4000,
                len_dw: 3,
                vmid: 0,
                ce: false,
            },
            false,
        )
        .unwrap(),
    );
    want.extend(hdp_invalidate_packets());
    want.extend(fence_packets(0x2000, 1, false, true).unwrap());
    assert_eq!(f, want);
    assert_eq!(f.len(), 5 + 4 + 5 + 14);
}
