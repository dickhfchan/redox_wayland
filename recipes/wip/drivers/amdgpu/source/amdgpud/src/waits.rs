//! Deferred fence waits (M5c2b1): WAIT_CS and GEM_WAIT_IDLE do not hold up
//! the daemon. A wait that is not done returns EWOULDBLOCK, which
//! driver-graphics parks and runs again on [`crate::serve`]'s wakes (the
//! IRQ thread's pipe after each interrupt, and a timer armed for
//! [`Device::wake_at`]).
use amdgpu_logic::uapi::defer::{step, Step};
use syscall::{Error, EWOULDBLOCK};

use crate::info::Device;
use crate::jobs::{now_ns, JOB_TIMEOUT};

impl Device {
    /// When the job of fence `seq` counts as hung: [`JOB_TIMEOUT`] after it
    /// was submitted or the ring last made progress, whichever is later (a
    /// job queued behind long but healthy ones is not hung). A fence not
    /// signaled is of a job still in flight; one that is not (nothing else
    /// uses the ring once it serves) is a hang `now`.
    pub(crate) fn hang_at(&self, seq: u32, now: u64) -> u64 {
        let progress = self.progress.1;
        self.users
            .inflight
            .iter()
            .find(|j| j.seq == seq)
            .map_or(now, |j| {
                j.at.max(progress)
                    .saturating_add(JOB_TIMEOUT.as_nanos() as u64)
            })
    }

    /// Fence `seq`'s wait until the client's absolute `timeout_ns` (the
    /// uapi's; negative as an i64 is forever), and at most until the job's
    /// timeout: Ok(true) signaled, Ok(false) busy (a hang is logged as
    /// `what`), or EWOULDBLOCK to be run again.
    pub(crate) fn fence_wait(
        &mut self,
        seq: u32,
        timeout_ns: u64,
        what: impl FnOnce() -> String,
    ) -> syscall::Result<bool> {
        self.service();
        let now = now_ns();
        let deadline = ((timeout_ns as i64) >= 0).then_some(timeout_ns);
        let hang = self.hang_at(seq, now);
        match step(self.signaled(seq), now, deadline, hang) {
            Step::Done => Ok(true),
            Step::Busy => Ok(false),
            Step::Hang => {
                if self.hang_logged != Some(seq) {
                    self.hang_logged = Some(seq);
                    self.log_hang(&what());
                }
                Ok(false)
            }
            Step::Park(at) => {
                self.wake_at = Some(self.wake_at.map_or(at, |w| w.min(at)));
                Err(Error::new(EWOULDBLOCK))
            }
        }
    }
}
