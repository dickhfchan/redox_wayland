//! DP link training (M1a) against the fake sink's link model: the DPCD
//! programming order, clock recovery raising swing, equalisation raising
//! pre-emphasis, the give-up rules, and the always-run finish.
#![allow(clippy::indexing_slicing)]
#[path = "common/dp_sink.rs"]
mod sink;

use amdgpu_logic::display::dp::aux::AuxError;
use amdgpu_logic::display::dp::dpcd::{LinkConfig, ReceiverCaps};
use amdgpu_logic::display::dp::train::{link_train, pattern, DpSource, TrainError};
use sink::{Fault, Sink};

/// What the source tables were asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Start,
    Pattern(u8),
    Drive(u8),
    Complete,
}

#[derive(Default)]
struct Source {
    ops: Vec<Op>,
    fail_start: bool,
}

impl DpSource for Source {
    fn start(&mut self) -> Result<(), TrainError> {
        self.ops.push(Op::Start);
        if self.fail_start {
            return Err(TrainError::Source);
        }
        Ok(())
    }
    fn set_pattern(&mut self, tp: u8) -> Result<(), TrainError> {
        self.ops.push(Op::Pattern(tp));
        Ok(())
    }
    fn set_drive(&mut self, t: u8) -> Result<(), TrainError> {
        self.ops.push(Op::Drive(t));
        Ok(())
    }
    fn complete(&mut self) -> Result<(), TrainError> {
        self.ops.push(Op::Complete);
        Ok(())
    }
}

fn caps(s: &Sink) -> ReceiverCaps {
    let mut raw = [0u8; 15];
    for (i, b) in raw.iter_mut().enumerate() {
        *b = s.reg(i as u32);
    }
    ReceiverCaps::new(raw)
}

const HBR_X4: LinkConfig = LinkConfig {
    lanes: 4,
    rate_khz: 270_000,
};

#[test]
fn trains_first_time() {
    let mut s = Sink::dp12();
    let c = caps(&s);
    let mut src = Source::default();
    let t = link_train(&mut s, &mut src, &c, HBR_X4, false).unwrap();
    assert_eq!((t.drive, t.cr_reads, t.eq_reads), (0, 1, 1));
    // init: power, down-spread, lanes + enhanced framing, rate
    let w = s.native_writes();
    assert_eq!(
        w[..6],
        [
            (0x600, vec![1]),
            (0x107, vec![0x10]),
            (0x101, vec![0x84]),
            (0x100, vec![0x0A]),
            (0x102, vec![0]),
            (0x102, vec![1]),
        ]
    );
    assert_eq!(w[6], (0x103, vec![0; 4]));
    // TPS3 (the sink has it), then off
    assert_eq!(s.patterns, [0, 1, 3, 0]);
    assert_eq!(
        src.ops,
        [
            Op::Start,
            Op::Pattern(1),
            Op::Drive(0),
            Op::Pattern(3),
            Op::Complete
        ]
    );
    // power-up wait, settle, CR wait 100 us, EQ wait 400 us, settle
    assert_eq!(s.delays, [1000, 400, 100, 400, 400]);
}

#[test]
fn raises_swing_and_pre_emphasis() {
    let mut s = Sink::dp12();
    s.need_swing = 2;
    s.need_pre = 1;
    let c = caps(&s);
    let mut src = Source::default();
    let cfg = LinkConfig {
        lanes: 2,
        rate_khz: 162_000,
    };
    let t = link_train(&mut s, &mut src, &c, cfg, false).unwrap();
    assert_eq!(t.drive, 2 | 1 << 3);
    assert_eq!((t.cr_reads, t.eq_reads), (2, 2));
    assert!(src.ops.contains(&Op::Drive(2)));
    assert!(src.ops.contains(&Op::Drive(2 | 1 << 3)));
    // only the active lanes' TRAINING_LANEx_SET are written
    assert!(s.native_writes().contains(&(0x103, vec![2, 2])));
    assert_eq!(s.reg(0x101), 0x82);
    assert_eq!(s.reg(0x100), 0x06);
}

#[test]
fn level_three_sets_max_reached() {
    let mut s = Sink::dp12();
    s.need_swing = 3;
    s.need_pre = 3;
    let c = caps(&s);
    let mut src = Source::default();
    let t = link_train(&mut s, &mut src, &c, HBR_X4, false).unwrap();
    assert_eq!(t.drive, 3 | 0x04 | 3 << 3 | 0x20);
}

#[test]
fn clock_recovery_gives_up_at_max_swing() {
    let mut s = Sink::dp12();
    // the sink wants a swing the source cannot give
    s.need_swing = 4;
    let c = caps(&s);
    let mut src = Source::default();
    let e = link_train(&mut s, &mut src, &c, HBR_X4, false).unwrap_err();
    assert!(matches!(e, TrainError::ClockRecovery(_, d) if d & 0x04 != 0));
    // patterns off on both sides anyway
    assert_eq!(*s.patterns.last().unwrap(), pattern::DISABLE);
    assert_eq!(*src.ops.last().unwrap(), Op::Complete);
}

#[test]
fn clock_recovery_gives_up_after_five_same_voltage() {
    struct Stuck(Sink);
    // a sink that never reports CR and never asks for more swing
    impl amdgpu_logic::display::dp::aux::AuxChannel for Stuck {
        fn transfer(
            &mut self,
            m: &amdgpu_logic::display::dp::aux::AuxMsg,
            d: &[u8],
            b: &mut [u8],
        ) -> Result<amdgpu_logic::display::dp::aux::AuxReply, AuxError> {
            let r = self.0.transfer(m, d, b);
            if m.request == 0x9 && m.address == 0x202 {
                b.fill(0);
            }
            r
        }
        fn delay_us(&mut self, us: u32) {
            self.0.delay_us(us);
        }
    }
    let mut s = Stuck(Sink::dp12());
    let c = caps(&s.0);
    let mut src = Source::default();
    let e = link_train(&mut s, &mut src, &c, HBR_X4, false).unwrap_err();
    assert!(matches!(e, TrainError::ClockRecovery(_, 0)));
    let reads = s.0.log.iter().filter(|(m, _)| m.address == 0x202).count();
    assert_eq!(reads, 6);
}

#[test]
fn channel_eq_gives_up() {
    let mut s = Sink::dp12();
    s.never_align = true;
    let c = caps(&s);
    let mut src = Source::default();
    let e = link_train(&mut s, &mut src, &c, HBR_X4, false).unwrap_err();
    assert!(matches!(e, TrainError::ChannelEq(..)));
    let reads = s.log.iter().filter(|(m, _)| m.address == 0x202).count();
    // 1 CR read, then 7 EQ reads (tries 0..=5 adjust, the 7th gives up)
    assert_eq!(reads, 1 + 7);
    assert_eq!(*src.ops.last().unwrap(), Op::Complete);
}

#[test]
fn dp11_sink_tps2_no_power_no_spread() {
    let mut s = Sink::dp12();
    s.dpcd.insert(0, 0x10);
    s.dpcd.insert(2, 0x02);
    s.dpcd.insert(3, 0);
    let c = caps(&s);
    let mut src = Source::default();
    let cfg = LinkConfig {
        lanes: 2,
        rate_khz: 270_000,
    };
    link_train(&mut s, &mut src, &c, cfg, true).unwrap();
    let w = s.native_writes();
    assert!(!w.iter().any(|(a, _)| *a == 0x600));
    assert_eq!(w[0], (0x107, vec![0]));
    assert_eq!(w[1], (0x10A, vec![1]));
    assert_eq!(s.reg(0x101), 0x02);
    assert!(src.ops.contains(&Op::Pattern(2)));
}

#[test]
fn bad_configs_and_failures() {
    let mut s = Sink::dp12();
    let c = caps(&s);
    let mut src = Source::default();
    for lanes in [0, 3, 8] {
        let cfg = LinkConfig {
            lanes,
            rate_khz: 270_000,
        };
        assert_eq!(
            link_train(&mut s, &mut src, &c, cfg, false),
            Err(TrainError::BadConfig)
        );
    }
    assert!(s.log.is_empty() && src.ops.is_empty());
    // source fails to start: finish still runs
    let mut src = Source {
        fail_start: true,
        ..Source::default()
    };
    assert_eq!(
        link_train(&mut s, &mut src, &c, HBR_X4, false),
        Err(TrainError::Source)
    );
    assert_eq!(src.ops, [Op::Start, Op::Complete]);
    // AUX dies mid-way
    let mut s = Sink::dp12();
    s.faults.extend(std::iter::repeat_n(Fault::NativeNack, 64));
    let mut src = Source::default();
    assert_eq!(
        link_train(&mut s, &mut src, &c, HBR_X4, false),
        Err(TrainError::Aux(AuxError::Nack))
    );
}
