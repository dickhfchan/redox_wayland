//! Deferred fence waits (M5c2b1). The daemon serves every client from one
//! thread, so WAIT_CS and GEM_WAIT_IDLE do not block it: a wait that is
//! not done is parked (EWOULDBLOCK to driver-graphics) and run again when
//! an interrupt arrives or the timer it asked for fires. Times are
//! CLOCK_MONOTONIC ns, the clock of the uapi's absolute timeouts.

/// What a fence wait does when it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The fence signaled.
    Done,
    /// The client's deadline passed first: answer "busy".
    Busy,
    /// The hang limit passed before the client's deadline: answer "busy"
    /// and report the hang.
    Hang,
    /// Run again by this time at the latest.
    Park(u64),
}

/// A wait at `now` for a fence (`signaled` or not), until the client's
/// absolute `deadline` (`None`: forever), and at most until `hang`, the
/// job's submit time plus the job timeout.
pub fn step(signaled: bool, now: u64, deadline: Option<u64>, hang: u64) -> Step {
    if signaled {
        return Step::Done;
    }
    match deadline {
        Some(d) if now >= d && d <= hang => Step::Busy,
        _ if now >= hang => Step::Hang,
        Some(d) => Step::Park(d.min(hang)),
        None => Step::Park(hang),
    }
}

/// The time to write to the timer (which fires once for each time written)
/// so it fires by `want`, given the earliest time `armed` that is still
/// pending if it is after `now`; `None`: nothing to write.
pub fn rearm(armed: Option<u64>, want: Option<u64>, now: u64) -> Option<u64> {
    let want = want?;
    match armed {
        Some(a) if a > now && a <= want => None,
        _ => Some(want),
    }
}
