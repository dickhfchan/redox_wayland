//! The register-step executor the daemon runs pure sequences with: writes,
//! read-modify-writes, posting reads and polls with timeouts.
#![allow(clippy::indexing_slicing)]
use std::collections::{HashMap, VecDeque};

use amdgpu_logic::step::{run_steps, OnTimeout, Poll, PollTimeout, RegIo, RegStep};
use amdgpu_logic::RegWrite;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Op {
    R(u32),
    W(u32, u32),
    Delay(u32),
}

#[derive(Default)]
struct Regs {
    values: HashMap<u32, u32>,
    script: HashMap<u32, VecDeque<u32>>,
    log: Vec<Op>,
}

impl RegIo for Regs {
    fn rreg(&mut self, reg: u32) -> u32 {
        self.log.push(Op::R(reg));
        if let Some(v) = self.script.get_mut(&reg).and_then(VecDeque::pop_front) {
            return v;
        }
        self.values.get(&reg).copied().unwrap_or(0)
    }

    fn wreg(&mut self, reg: u32, value: u32) {
        self.log.push(Op::W(reg, value));
        self.values.insert(reg, value);
    }

    fn udelay(&mut self, us: u32) {
        self.log.push(Op::Delay(us));
    }
}

fn poll(reg: u32, mask: u32, value: u32, timeout_us: u32, on_timeout: OnTimeout) -> RegStep {
    RegStep::Poll(Poll {
        reg,
        mask,
        value,
        timeout_us,
        on_timeout,
    })
}

#[test]
fn writes_and_reads_run_in_order() {
    let mut io = Regs::default();
    let steps = [
        RegStep::Write(RegWrite::new(1, 10)),
        RegStep::Read(2),
        RegStep::Write(RegWrite::new(3, 30)),
    ];
    assert_eq!(run_steps(&mut io, &steps), Ok(vec![]));
    assert_eq!(io.log, [Op::W(1, 10), Op::R(2), Op::W(3, 30)]);
}

#[test]
fn modify_keeps_masked_bits_and_sets_others() {
    let mut io = Regs::default();
    io.values.insert(0xCA, 0xFFFF_0003);
    io.values.insert(0xC0, 0x0003_1234);
    let steps = [
        RegStep::Modify {
            reg: 0xCA,
            keep: u32::MAX,
            set: 0x10,
        },
        RegStep::Modify {
            reg: 0xC0,
            keep: 0x0003_0000,
            set: 0,
        },
    ];
    run_steps(&mut io, &steps).unwrap();
    assert_eq!(
        io.log,
        [
            Op::R(0xCA),
            Op::W(0xCA, 0xFFFF_0013),
            Op::R(0xC0),
            Op::W(0xC0, 0x0003_0000)
        ]
    );
}

#[test]
fn poll_stops_as_soon_as_the_condition_holds() {
    let mut io = Regs::default();
    io.script
        .insert(5, VecDeque::from([0x1F00, 0x0100, 0x0000]));
    let steps = [poll(5, 0x1F00, 0, 100, OnTimeout::Fail)];
    assert_eq!(run_steps(&mut io, &steps), Ok(vec![]));
    assert_eq!(
        io.log,
        [Op::R(5), Op::Delay(1), Op::R(5), Op::Delay(1), Op::R(5)]
    );
}

#[test]
fn failing_poll_stops_the_sequence_and_reports_the_last_value() {
    let mut io = Regs::default();
    io.values.insert(5, 0x0200);
    let p = Poll {
        reg: 5,
        mask: 0x1F00,
        value: 0,
        timeout_us: 3,
        on_timeout: OnTimeout::Fail,
    };
    let steps = [RegStep::Poll(p), RegStep::Write(RegWrite::new(9, 9))];
    let err = run_steps(&mut io, &steps).unwrap_err();
    assert_eq!(
        err,
        PollTimeout {
            index: 0,
            poll: p,
            last: 0x0200
        }
    );
    // timeout_us reads, one 1 us delay between them, nothing after.
    let reads = io.log.iter().filter(|o| matches!(o, Op::R(5))).count();
    assert_eq!(reads, 3);
    assert!(!io.log.contains(&Op::W(9, 9)));
}

#[test]
fn warning_poll_is_reported_but_the_sequence_goes_on() {
    let mut io = Regs::default();
    let steps = [
        poll(7, 0x4000_0000, 0x4000_0000, 2, OnTimeout::Warn),
        RegStep::Write(RegWrite::new(9, 9)),
    ];
    let warnings = run_steps(&mut io, &steps).unwrap();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].index, 0);
    assert_eq!(warnings[0].last, 0);
    assert_eq!(io.log.last(), Some(&Op::W(9, 9)));
}

#[test]
fn zero_timeout_still_reads_once() {
    let mut io = Regs::default();
    io.values.insert(7, 1);
    let steps = [poll(7, 1, 1, 0, OnTimeout::Fail)];
    assert_eq!(run_steps(&mut io, &steps), Ok(vec![]));
    assert_eq!(io.log, [Op::R(7)]);
}
