//! The SI RLC (gfx_v6_0.c rlc_stop / reset / start / resume / init, the
//! clear-state buffer of get_csb_size / get_csb_buffer) and the step
//! runner that adds udelay/mdelay to register steps.
#![allow(clippy::indexing_slicing)]
use std::collections::{HashMap, VecDeque};

use amdgpu_logic::gfx::clearstate::{csb_buffer, csb_size, SAVE_RESTORE_LIST, SI_CS_CONTEXT};
use amdgpu_logic::gfx::cp;
use amdgpu_logic::gfx::pm4::{op, packet3, GfxError, SET_CONTEXT_REG_END, SET_CONTEXT_REG_START};
use amdgpu_logic::gfx::rlc::{
    self, clear_state_buffer, enable_lbpw, halt, init_pg, lbpw_supported, regs, resume, run,
    save_restore_buffer, update, wait_for_serdes, RlcBuffers, Step, CLEAR_STATE_HEADER_DWORDS,
};
use amdgpu_logic::step::{OnTimeout, Poll, RegIo, RegStep, USEC_TIMEOUT};
use amdgpu_logic::ucode::{RlcFirmware, RLC_HEADER_V1_0_BYTES};
use amdgpu_logic::RegWrite;

const UCODE_OFF: usize = 256;

fn put(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// An rlc_firmware_header_v1_0 image with `words` as its ucode.
fn rlc_image(words: &[u32]) -> Vec<u8> {
    let total = UCODE_OFF + words.len() * 4;
    let mut img = vec![0u8; total];
    put(&mut img, 0, total as u32);
    put(&mut img, 4, RLC_HEADER_V1_0_BYTES as u32);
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

fn poll_zero(reg: u32) -> Step {
    Step::Reg(RegStep::Poll(Poll {
        reg,
        mask: 0xFFFF_FFFF,
        value: 0,
        timeout_us: USEC_TIMEOUT,
        on_timeout: OnTimeout::Warn,
    }))
}

const BUFS: RlcBuffers = RlcBuffers {
    save_restore_addr: 0x1_0000_1000,
    clear_state_addr: 0x1_0000_2000,
};

#[test]
fn register_numbers_from_gfx_6_0_d_h() {
    assert_eq!(regs::RLC_CNTL, 0x30C0);
    assert_eq!(regs::RLC_UCODE_ADDR, 0x30CB);
    assert_eq!(regs::RLC_UCODE_DATA, 0x30CC);
    assert_eq!(regs::RLC_SERDES_MASTER_BUSY_0, 0x3119);
    assert_eq!(regs::RLC_SERDES_MASTER_BUSY_1, 0x311A);
    assert_eq!(regs::GRBM_SOFT_RESET, 0x2008);
    assert_eq!(regs::RLC_CLEAR_STATE_RESTORE_BASE, 0x30C8);
    assert_eq!(regs::RLC_SAVE_AND_RESTORE_BASE, 0x30C4);
}

#[test]
fn serdes_wait_is_two_warning_polls() {
    assert_eq!(wait_for_serdes(), [poll_zero(0x3119), poll_zero(0x311A)]);
}

#[test]
fn stop_disables_rlc_and_gui_idle_then_waits() {
    let mut want = vec![w(0x30C0, 0)];
    want.extend(cp::gui_idle_interrupt(false));
    want.extend(wait_for_serdes());
    assert_eq!(rlc::stop(), want);
}

#[test]
fn reset_pulses_grbm_soft_reset_rlc() {
    // WREG32_FIELD(GRBM_SOFT_RESET, SOFT_RESET_RLC (bit 2), 1 then 0)
    let m = |set| {
        Step::Reg(RegStep::Modify {
            reg: 0x2008,
            keep: !4,
            set,
        })
    };
    assert_eq!(
        rlc::reset(),
        [m(4), Step::DelayUs(50), m(0), Step::DelayUs(50)]
    );
}

#[test]
fn start_enables_f32_then_gui_idle() {
    let mut want = vec![w(0x30C0, 1)];
    want.extend(cp::gui_idle_interrupt(true));
    want.push(Step::DelayUs(50));
    assert_eq!(rlc::start(), want);
}

#[test]
fn halt_only_when_running() {
    let mut want = vec![w(0x30C0, 0x10)];
    want.extend(wait_for_serdes());
    assert_eq!(halt(0x11), want);
    assert!(halt(0x10).is_empty());
    assert_eq!(update(5, 5), None);
    assert_eq!(update(5, 1), Some(RegWrite::new(0x30C0, 1)));
}

#[test]
fn lbpw_only_for_ddr3() {
    assert!(lbpw_supported(0xB000_0000));
    assert!(lbpw_supported(0xB123_4567));
    // GDDR5 (the FirePro D300) is 0x5.
    assert!(!lbpw_supported(0x5000_0000));
    let field = |set| {
        Step::Reg(RegStep::Modify {
            reg: 0x30C3,
            keep: !1,
            set,
        })
    };
    assert_eq!(enable_lbpw(true), [field(1)]);
    // select_se_sh(all broadcast) = SE | SH | INSTANCE broadcast bits 31,29,30
    assert_eq!(
        enable_lbpw(false),
        [field(0), w(0x200B, 0xE000_0000), w(0x24D5, 0xFF)]
    );
}

#[test]
fn init_pg_for_pitcairn_writes_the_two_bases() {
    // pg_flags == 0: SAVE_AND_RESTORE_BASE, CLEAR_STATE_RESTORE_BASE (>> 8)
    assert_eq!(
        init_pg(&BUFS).unwrap(),
        [
            RegWrite::new(0x30C4, 0x0100_0010),
            RegWrite::new(0x30C8, 0x0100_0020)
        ]
    );
    let bad = RlcBuffers {
        clear_state_addr: 0x2080,
        ..BUFS
    };
    assert_eq!(init_pg(&bad), Err(GfxError::Misaligned));
    let high = RlcBuffers {
        save_restore_addr: 1 << 40,
        ..BUFS
    };
    assert_eq!(init_pg(&high), Err(GfxError::AddressTooHigh));
}

#[test]
fn clear_state_data_matches_clearstate_si_h() {
    let counts: Vec<usize> = SI_CS_CONTEXT.iter().map(|e| e.values.len()).collect();
    assert_eq!(counts, [212, 272, 6, 157, 1, 1, 233]);
    let starts: Vec<u32> = SI_CS_CONTEXT.iter().map(|e| e.reg_index).collect();
    assert_eq!(
        starts,
        [0xA000, 0xA0D8, 0xA1F5, 0xA200, 0xA2A1, 0xA2A3, 0xA2A5]
    );
    for e in &SI_CS_CONTEXT {
        assert!(e.reg_index >= SET_CONTEXT_REG_START);
        assert!(e.reg_index + e.values.len() as u32 <= SET_CONTEXT_REG_END);
    }
    // PA_SC_SCREEN_SCISSOR_BR (0xA00D) = 0x40004000
    assert_eq!(SI_CS_CONTEXT[0].values[0xD], 0x4000_4000);
}

#[test]
fn csb_size_is_linux_get_csb_size_for_si() {
    // 2 (begin) + 3 (context control) + sum(2 + n) over 7 extents
    // (14 + 882) + 3 (raster config) + 2 (end) + 2 (clear state) = 908
    assert_eq!(csb_size(), 908);
    assert_eq!(csb_buffer(0x1234).len(), 908);
}

#[test]
fn csb_buffer_as_get_csb_buffer() {
    let b = csb_buffer(0x2A00_1212);
    assert_eq!(
        &b[..7],
        [
            0xC000_4A00, // PREAMBLE_CNTL
            0x2000_0000, // PREAMBLE_BEGIN_CLEAR_STATE (2 << 28)
            0xC001_2800, // CONTEXT_CONTROL, 1
            0x8000_0000,
            0x8000_0000,
            packet3(op::SET_CONTEXT_REG, 212),
            0, // 0xA000 - 0xA000
        ]
    );
    assert_eq!(b[7..7 + 212], *SI_CS_CONTEXT[0].values);
    assert_eq!(
        &b[908 - 7..],
        [
            0xC001_6900, // SET_CONTEXT_REG, 1
            0xD4,        // mmPA_SC_RASTER_CONFIG - 0xA000
            0x2A00_1212,
            0xC000_4A00,
            0x3000_0000, // PREAMBLE_END_CLEAR_STATE (3 << 28)
            0xC000_1200, // CLEAR_STATE, 0
            0,
        ]
    );
}

#[test]
fn clear_state_buffer_has_the_rlc_header() {
    let b = clear_state_buffer(0x12_3456_7000, 7).unwrap();
    assert_eq!(CLEAR_STATE_HEADER_DWORDS, 64);
    assert_eq!(b.len(), 908 + 64);
    // reg_list_mc_addr = gpu_addr + 256: upper, lower, clear_state_size
    assert_eq!(&b[..3], [0x12, 0x3456_7100, 908]);
    assert!(b[3..64].iter().all(|&d| d == 0));
    assert_eq!(b[64..], csb_buffer(7)[..]);
    assert_eq!(clear_state_buffer(0x1004, 7), Err(GfxError::Misaligned));
}

#[test]
fn save_restore_list_is_the_verde_list() {
    let sr = save_restore_buffer();
    assert_eq!(sr.len(), 218);
    assert_eq!(sr, &SAVE_RESTORE_LIST[..]);
    // (0x8000 << 16) | (0x98f4 >> 2)
    assert_eq!(sr[0], 0x8000_263D);
    assert_eq!(sr[1], 0);
    assert_eq!(sr[217], 0);
    assert_eq!(sr.iter().filter(|&&d| d == 3).count(), 1);
}

#[test]
fn resume_follows_gfx_v6_0_rlc_resume() {
    let img = rlc_image(&[0xA0, 0xA1, 0xA2]);
    let fw = RlcFirmware::parse(&img).unwrap();
    let got = resume(&fw, &BUFS, 0x5000_0000).unwrap();

    let mut want = rlc::stop();
    want.extend(rlc::reset());
    want.extend(
        init_pg(&BUFS)
            .unwrap()
            .map(|x| Step::Reg(RegStep::Write(x))),
    );
    want.extend([
        w(0x30C1, 0),           // RLC_RL_BASE
        w(0x30C2, 0),           // RLC_RL_SIZE
        w(0x30C3, 0),           // RLC_LB_CNTL
        w(0x30C5, 0xFFFF_FFFF), // RLC_LB_CNTR_MAX
        w(0x30C6, 0),           // RLC_LB_CNTR_INIT
        w(0x3107, 0xFFFF_FFFF), // RLC_LB_INIT_CU_MASK
        w(0x30D1, 0),           // RLC_MC_CNTL
        w(0x30D2, 0),           // RLC_UCODE_CNTL
    ]);
    // ADDR i / DATA pairs, then ADDR 0.
    for (i, v) in [0xA0, 0xA1, 0xA2].into_iter().enumerate() {
        want.push(w(0x30CB, i as u32));
        want.push(w(0x30CC, v));
    }
    want.push(w(0x30CB, 0));
    want.extend(enable_lbpw(false));
    want.extend(rlc::start());
    assert_eq!(got, want);

    // DDR3 enables load balancing instead.
    let ddr3 = resume(&fw, &BUFS, 0xB000_0000).unwrap();
    assert!(ddr3.contains(&enable_lbpw(true)[0]));
}

/// Register file with scripted reads and a log of writes and delays.
#[derive(Default)]
struct Fake {
    regs: HashMap<u32, u32>,
    script: HashMap<u32, VecDeque<u32>>,
    writes: Vec<(u32, u32)>,
    delays: Vec<u32>,
}

impl RegIo for Fake {
    fn rreg(&mut self, reg: u32) -> u32 {
        if let Some(v) = self.script.get_mut(&reg).and_then(VecDeque::pop_front) {
            return v;
        }
        self.regs.get(&reg).copied().unwrap_or(0)
    }
    fn wreg(&mut self, reg: u32, value: u32) {
        self.writes.push((reg, value));
        self.regs.insert(reg, value);
    }
    fn udelay(&mut self, us: u32) {
        self.delays.push(us);
    }
}

#[test]
fn run_executes_writes_modifies_and_delays() {
    let mut io = Fake::default();
    io.regs.insert(0x2008, 0x41);
    let warnings = run(&mut io, &rlc::reset()).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(io.writes, [(0x2008, 0x45), (0x2008, 0x41)]);
    assert_eq!(io.delays, [50, 50]);
}

#[test]
fn run_reports_poll_positions_in_the_step_list() {
    let mut io = Fake::default();
    io.regs.insert(0x311A, 1); // SERDES_MASTER_BUSY_1 never clears
    io.script.insert(0x3119, VecDeque::from([1, 1, 0]));
    let steps = [Step::DelayUs(3), wait_for_serdes()[0], wait_for_serdes()[1]];
    let warnings = run(&mut io, &steps).unwrap();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].index, 2);
    assert_eq!(warnings[0].poll.reg, 0x311A);

    let fail = Step::Reg(RegStep::Poll(Poll {
        reg: 0x10,
        mask: 1,
        value: 1,
        timeout_us: 2,
        on_timeout: OnTimeout::Fail,
    }));
    let err = run(&mut io, &[Step::DelayUs(1), fail, w(0x20, 1)]).unwrap_err();
    assert_eq!(err.index, 1);
    assert!(!io.writes.contains(&(0x20, 1)));
}
