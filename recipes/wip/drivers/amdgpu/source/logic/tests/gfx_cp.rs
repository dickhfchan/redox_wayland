//! The SI graphics CP (gfx_v6_0.c): halt/unhalt, PFP/CE/ME ucode upload,
//! ring 0 resume, the cp_gfx_start ring contents, ring submission padded
//! as amdgpu_ring_commit pads the gfx ring, and the interrupt enables.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gfx::clearstate::{gfx_start_preamble, SI_CS_CONTEXT};
use amdgpu_logic::gfx::cp::{
    eop_interrupt, gfx_enable, gui_idle_interrupt, load_microcode, rb_cntl, regs, scratch_test,
    GfxRing, GfxRingInit, GFX_RING_BYTES, PITCAIRN_MAX_HW_CONTEXTS,
};
use amdgpu_logic::gfx::pm4::{op, packet3, scratch_write_packets, GfxError, GFX_NOP};
use amdgpu_logic::gfx::rlc::Step;
use amdgpu_logic::step::{OnTimeout, Poll, RegStep, USEC_TIMEOUT};
use amdgpu_logic::ucode::{GfxFirmware, GFX_HEADER_V1_0_BYTES};
use amdgpu_logic::RegWrite;

const UCODE_OFF: usize = 256;

fn put(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// A gfx_firmware_header_v1_0 image with `words` as its ucode.
fn gfx_image(words: &[u32]) -> Vec<u8> {
    let total = UCODE_OFF + words.len() * 4;
    let mut img = vec![0u8; total];
    put(&mut img, 0, total as u32);
    put(&mut img, 4, GFX_HEADER_V1_0_BYTES as u32);
    put(&mut img, 8, 1);
    put(&mut img, 12, 6);
    put(&mut img, 16, 0x54);
    put(&mut img, 20, (words.len() * 4) as u32);
    put(&mut img, 24, UCODE_OFF as u32);
    for (i, &w) in words.iter().enumerate() {
        put(&mut img, UCODE_OFF + 4 * i, w);
    }
    img
}

fn w(reg: u32, value: u32) -> Step {
    Step::Reg(RegStep::Write(RegWrite::new(reg, value)))
}

#[test]
fn register_numbers_from_gfx_6_0_d_h() {
    assert_eq!(regs::CP_ME_CNTL, 0x21B6);
    assert_eq!(regs::CP_RB0_BASE, 0x3040);
    assert_eq!(regs::CP_RB0_CNTL, 0x3041);
    assert_eq!(regs::CP_RB0_RPTR_ADDR, 0x3043);
    assert_eq!(regs::CP_RB0_RPTR_ADDR_HI, 0x3044);
    assert_eq!(regs::CP_RB0_WPTR, 0x3045);
    assert_eq!(regs::CP_INT_CNTL_RING0, 0x306A);
    assert_eq!(regs::SCRATCH_REG0, 0x2140);
    assert_eq!(regs::CP_PFP_UCODE_ADDR, 0x3054);
    assert_eq!(regs::CP_ME_RAM_WADDR, 0x3057);
    assert_eq!(regs::CP_CE_UCODE_ADDR, 0x305A);
}

#[test]
fn gfx_enable_halts_and_unhalts_me_pfp_ce() {
    assert_eq!(gfx_enable(true), [w(0x21B6, 0), Step::DelayUs(50)]);
    // ME_HALT (28) | PFP_HALT (26) | CE_HALT (24), then SCRATCH_UMSK = 0
    assert_eq!(
        gfx_enable(false),
        [w(0x21B6, 0x1500_0000), w(0x2150, 0), Step::DelayUs(50)]
    );
}

#[test]
fn gui_idle_interrupt_enable_and_disable() {
    // CNTX_BUSY (19) | CNTX_EMPTY (20)
    assert_eq!(
        gui_idle_interrupt(true),
        [Step::Reg(RegStep::Modify {
            reg: 0x306A,
            keep: 0xFFFF_FFFF,
            set: 0x18_0000
        })]
    );
    assert_eq!(
        gui_idle_interrupt(false),
        [
            Step::Reg(RegStep::Modify {
                reg: 0x306A,
                keep: !0x18_0000,
                set: 0
            }),
            Step::Reg(RegStep::Read(0xA00F)), // mmDB_DEPTH_INFO
            // RLC_STAT & (BUSY|POWER|CLOCK|LS) == CLOCK|POWER
            Step::Reg(RegStep::Poll(Poll {
                reg: 0x30D3,
                mask: 0xF,
                value: 0x6,
                timeout_us: USEC_TIMEOUT,
                on_timeout: OnTimeout::Warn,
            })),
        ]
    );
}

#[test]
fn eop_interrupt_toggles_time_stamp_int_enable() {
    assert_eq!(
        eop_interrupt(true),
        RegStep::Modify {
            reg: 0x306A,
            keep: 0xFFFF_FFFF,
            set: 1 << 26
        }
    );
    assert_eq!(
        eop_interrupt(false),
        RegStep::Modify {
            reg: 0x306A,
            keep: !(1 << 26),
            set: 0
        }
    );
}

#[test]
fn microcode_upload_as_cp_gfx_load_microcode() {
    let (p, c, m) = (
        gfx_image(&[0x10, 0x11]),
        gfx_image(&[0x20]),
        gfx_image(&[0x30, 0x31, 0x32]),
    );
    let pfp = GfxFirmware::parse(&p).unwrap();
    let ce = GfxFirmware::parse(&c).unwrap();
    let me = GfxFirmware::parse(&m).unwrap();
    let mut want = gfx_enable(false);
    want.extend([
        w(0x3054, 0), // PFP: ADDR 0, DATA..., ADDR 0
        w(0x3055, 0x10),
        w(0x3055, 0x11),
        w(0x3054, 0),
        w(0x305A, 0), // CE
        w(0x305B, 0x20),
        w(0x305A, 0),
        w(0x3057, 0), // ME: RAM_WADDR / RAM_DATA
        w(0x3058, 0x30),
        w(0x3058, 0x31),
        w(0x3058, 0x32),
        w(0x3057, 0),
        w(0x3054, 0), // final address resets
        w(0x305A, 0),
        w(0x3057, 0),
        w(0x3056, 0), // CP_ME_RAM_RADDR
    ]);
    assert_eq!(load_microcode(&pfp, &ce, &me), want);
}

#[test]
fn rb_cntl_from_ring_size_and_gpu_page() {
    // (order_base_2(4096 / 8) << 8) | order_base_2(size / 8)
    // 64 KiB: (9 << 8) | 13
    assert_eq!(rb_cntl(64 * 1024), 0x90D);
    // 16 KiB (Linux's default gfx ring: 2048 dw * 4 * 2): (9 << 8) | 11
    assert_eq!(GFX_RING_BYTES, 16 * 1024);
    assert_eq!(rb_cntl(GFX_RING_BYTES), 0x90B);
    assert_eq!(rb_cntl(4096), 0x909);
}

#[test]
fn ring_size_is_checked() {
    assert!(GfxRing::new(4096).is_ok());
    assert!(GfxRing::new(1 << 20).is_ok());
    assert_eq!(GfxRing::new(2048), Err(GfxError::BadRingSize));
    assert_eq!(GfxRing::new(3 * 4096), Err(GfxError::BadRingSize));
    assert_eq!(GfxRing::new(2 << 20), Err(GfxError::BadRingSize));
}

#[test]
fn resume_follows_cp_gfx_resume() {
    let mut ring = GfxRing::new(64 * 1024).unwrap();
    let init = GfxRingInit {
        ring_addr: 0xAB_1234_5600,
        rptr_addr: 0xCD_0000_0104,
    };
    assert_eq!(
        ring.resume_steps(&init).unwrap(),
        [
            w(0x216F, 0), // CP_SEM_WAIT_TIMER
            w(0x2172, 0), // CP_SEM_INCOMPLETE_TIMER_CNTL
            w(0x21C1, 0), // CP_RB_WPTR_DELAY
            w(0x307F, 0), // CP_DEBUG
            w(0x2151, 0), // SCRATCH_ADDR
            w(0x3041, 0x90D),
            w(0x3041, 0x8000_090D), // | RB_RPTR_WR_ENA
            w(0x3045, 0),           // CP_RB0_WPTR
            w(0x3043, 0x0000_0104), // CP_RB0_RPTR_ADDR
            w(0x3044, 0xCD),        // CP_RB0_RPTR_ADDR_HI
            w(0x2150, 0),           // SCRATCH_UMSK
            Step::DelayUs(1000),    // mdelay(1)
            w(0x3041, 0x90D),
            w(0x3040, 0xAB12_3456), // CP_RB0_BASE = addr >> 8
        ]
    );
    let bad = |ring_addr, rptr_addr| {
        GfxRing::new(4096)
            .unwrap()
            .resume_steps(&GfxRingInit {
                ring_addr,
                rptr_addr,
            })
            .unwrap_err()
    };
    assert_eq!(bad(0x1080, 0x100), GfxError::Misaligned);
    assert_eq!(bad(0x1000, 0x102), GfxError::Misaligned);
    assert_eq!(bad(1 << 40, 0x100), GfxError::AddressTooHigh);
    assert_eq!(bad(0x1000, 1 << 40), GfxError::AddressTooHigh);
}

#[test]
fn submit_pads_to_256_dwords_with_packet2() {
    let mut ring = GfxRing::new(GFX_RING_BYTES).unwrap();
    let s = ring.submit(&scratch_write_packets(), 0).unwrap();
    assert_eq!(s.entries.len(), 256);
    assert_eq!(s.entries[0], (0, 0xC001_6800));
    assert_eq!(s.entries[2], (2, 0xDEAD_BEEF));
    assert!(s.entries[3..].iter().all(|&(_, v)| v == GFX_NOP));
    assert_eq!(s.entries[255].0, 255);
    // gfx_v6_0_ring_set_wptr_gfx: WREG32(CP_RB0_WPTR, wptr dwords) + posting read
    assert_eq!(
        s.wptr,
        [
            RegStep::Write(RegWrite::new(0x3045, 256)),
            RegStep::Read(0x3045)
        ]
    );
    assert_eq!(ring.wptr(), 256);
    assert!(!ring.is_idle(0));
    assert!(ring.is_idle(256));
    // A whole 256-dword block takes no padding.
    let s = ring.submit(&[GFX_NOP; 256], 256).unwrap();
    assert_eq!(s.entries.len(), 256);
    assert_eq!(ring.wptr(), 512);
}

#[test]
fn submit_wraps_and_refuses_overrun() {
    let mut ring = GfxRing::new(4096).unwrap(); // 1024 dwords
    for _ in 0..3 {
        ring.submit(&[1], ring.wptr()).unwrap();
    }
    assert_eq!(ring.wptr(), 768);
    let s = ring.submit(&[7, 8], 768).unwrap();
    assert_eq!(s.entries[0], (768, 7));
    assert_eq!(s.entries[255].0, 1023);
    assert_eq!(ring.wptr(), 0);
    assert_eq!(s.wptr[0], RegStep::Write(RegWrite::new(0x3045, 0)));
    // The CP is still at 768... ring now holds 256 free slots minus one.
    ring.submit(&[1], 768).unwrap();
    ring.submit(&[1], 768).unwrap();
    assert_eq!(ring.wptr(), 512);
    assert_eq!(ring.submit(&[1], 768), Err(GfxError::RingFull));
    assert_eq!(ring.submit(&[], 0), Err(GfxError::Empty));
}

#[test]
fn scratch_test_as_ring_test_ring() {
    let t = scratch_test();
    assert_eq!(t.init, RegWrite::new(0x2140, 0xCAFE_DEAD));
    assert_eq!(t.packets, scratch_write_packets());
    assert_eq!(
        t.poll,
        Poll {
            reg: 0x2140,
            mask: 0xFFFF_FFFF,
            value: 0xDEAD_BEEF,
            timeout_us: USEC_TIMEOUT,
            on_timeout: OnTimeout::Fail,
        }
    );
    assert_eq!(PITCAIRN_MAX_HW_CONTEXTS, 8);
}

#[test]
fn start_preamble_as_cp_gfx_start() {
    let p = gfx_start_preamble();
    // 2 + sum(2 + n) (896) + 2 + 2 + 4: no CONTEXT_CONTROL, no raster config.
    assert_eq!(p.len(), 906);
    assert_eq!(
        &p[..4],
        [
            0xC000_4A00,
            0x2000_0000,
            packet3(op::SET_CONTEXT_REG, 212),
            0
        ]
    );
    let mut at = 2;
    for e in &SI_CS_CONTEXT {
        let n = e.values.len();
        assert_eq!(p[at], packet3(op::SET_CONTEXT_REG, n as u32));
        assert_eq!(p[at + 1], e.reg_index - 0xA000);
        assert_eq!(p[at + 2..at + 2 + n], *e.values);
        at += 2 + n;
    }
    assert_eq!(
        &p[at..],
        [
            0xC000_4A00,
            0x3000_0000,
            0xC000_1200,
            0,
            0xC002_6900, // SET_CONTEXT_REG, 2
            0x316,       // VGT_VERTEX_REUSE_BLOCK_CNTL - 0xA000
            0xE,
            0x10, // VGT_OUT_DEALLOC_CNTL
        ]
    );
    // It fits a 16 KiB ring: 906 dwords padded to 1024.
    let mut ring = GfxRing::new(GFX_RING_BYTES).unwrap();
    ring.submit(&[0; 11], 0).unwrap();
    let s = ring.submit(&p, 0).unwrap();
    assert_eq!(s.entries.len(), 1024);
    assert_eq!(ring.wptr(), 1280);
}
