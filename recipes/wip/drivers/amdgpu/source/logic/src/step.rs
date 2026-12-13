//! Register steps: what the pure programming sequences hand the daemon when
//! a plain write list is not enough (read-modify-writes, posting reads and
//! Linux's `for (i = 0; i < adev->usec_timeout; i++) { if (..) break;
//! udelay(1); }` polls), and the one executor that runs them, so the
//! daemon only supplies register access and delays.
use alloc::vec::Vec;

use crate::reg::RegWrite;

/// `adev->usec_timeout` (AMDGPU_MAX_USEC_TIMEOUT): 100 ms of 1 us polls.
pub const USEC_TIMEOUT: u32 = 100_000;

/// What a poll that times out means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnTimeout {
    /// Report it and go on (Linux ignores the timeout or only warns).
    Warn,
    /// Stop the sequence: the step failed.
    Fail,
}

/// Read `reg` until `(value & mask) == self.value`, at most `timeout_us`
/// times with 1 us between reads (at least one read).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Poll {
    /// Register (dword index).
    pub reg: u32,
    /// Bits compared.
    pub mask: u32,
    /// Expected value of those bits.
    pub value: u32,
    /// Number of reads (1 us apart).
    pub timeout_us: u32,
    /// Failure or warning on timeout.
    pub on_timeout: OnTimeout,
}

impl Poll {
    /// Whether `read` satisfies the poll.
    pub const fn done(&self, read: u32) -> bool {
        read & self.mask == self.value
    }
}

/// One register operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegStep {
    /// `WREG32(reg, value)`.
    Write(RegWrite),
    /// `WREG32(reg, (RREG32(reg) & keep) | set)`.
    Modify {
        /// Register (dword index).
        reg: u32,
        /// Bits of the old value kept.
        keep: u32,
        /// Bits then set.
        set: u32,
    },
    /// `RREG32(reg)`, value discarded (posting read).
    Read(u32),
    /// Wait for a register condition.
    Poll(Poll),
}

/// Register access and delays, as the daemon's MMIO provides them.
pub trait RegIo {
    /// `RREG32`.
    fn rreg(&mut self, reg: u32) -> u32;
    /// `WREG32`.
    fn wreg(&mut self, reg: u32, value: u32);
    /// `udelay`.
    fn udelay(&mut self, us: u32);
}

/// A poll that did not see its condition in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollTimeout {
    /// Position of the poll in the step list.
    pub index: usize,
    /// The poll.
    pub poll: Poll,
    /// The last value read.
    pub last: u32,
}

/// Run `poll`; `Err(last read)` on timeout.
fn run_poll<R: RegIo + ?Sized>(io: &mut R, poll: &Poll) -> Result<(), u32> {
    let tries = poll.timeout_us.max(1);
    let mut last = 0;
    for i in 0..tries {
        last = io.rreg(poll.reg);
        if poll.done(last) {
            return Ok(());
        }
        if i + 1 < tries {
            io.udelay(1);
        }
    }
    Err(last)
}

/// Run `steps` in order. Returns the polls that timed out with
/// [`OnTimeout::Warn`]; stops at the first [`OnTimeout::Fail`] timeout.
pub fn run_steps<R: RegIo + ?Sized>(
    io: &mut R,
    steps: &[RegStep],
) -> Result<Vec<PollTimeout>, PollTimeout> {
    let mut warnings = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        match *step {
            RegStep::Write(w) => io.wreg(w.reg, w.value),
            RegStep::Modify { reg, keep, set } => {
                let old = io.rreg(reg);
                io.wreg(reg, (old & keep) | set);
            }
            RegStep::Read(reg) => {
                let _ = io.rreg(reg);
            }
            RegStep::Poll(poll) => {
                if let Err(last) = run_poll(io, &poll) {
                    let t = PollTimeout { index, poll, last };
                    match poll.on_timeout {
                        OnTimeout::Warn => warnings.push(t),
                        OnTimeout::Fail => return Err(t),
                    }
                }
            }
        }
    }
    Ok(warnings)
}
