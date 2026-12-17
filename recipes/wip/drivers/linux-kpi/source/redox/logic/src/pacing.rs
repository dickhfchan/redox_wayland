//! Waiting without trusting the kernel's timer for the last stretch.
//!
//! Redox woke timed sleepers hundreds of ms late, or never, while their
//! CPU was idle (VFIO run 2026-12-17: the daemon's main thread never woke
//! from a 250 us sleep between transmit retries, so it stopped reading
//! received frames). Short waits therefore yield the CPU until their
//! deadline instead of sleeping; long ones sleep for all but the last
//! PRECISE stretch. The same rule as linux-kpi's platform/posix.c.
use std::time::{Duration, Instant};

/// The final stretch of every wait that is polled, not slept
pub const PRECISE: Duration = Duration::from_millis(20);

/// Sleeps for `d`: in the kernel for all but the last PRECISE, then
/// yielding the CPU until the time is up
pub fn sleep(d: Duration) {
    let deadline = Instant::now() + d;
    if let Some(coarse) = d.checked_sub(PRECISE).filter(|c| !c.is_zero()) {
        std::thread::sleep(coarse);
    }
    while Instant::now() < deadline {
        std::thread::yield_now();
    }
}

/// Calls `attempt` until it gives an answer or `budget` has passed since
/// the first call (which is always made), with `pause` between calls;
/// None if the budget ran out
pub fn retry_for<T>(budget: Duration, mut attempt: impl FnMut() -> Option<T>, mut pause: impl FnMut()) -> Option<T> {
    let start = Instant::now();
    loop {
        if let Some(answer) = attempt() {
            return Some(answer);
        }
        if start.elapsed() >= budget {
            return None;
        }
        pause();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_sleep_lasts_at_least_its_time() {
        let t0 = Instant::now();
        sleep(Duration::from_millis(3));
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(3));
        assert!(took < Duration::from_millis(500));
    }

    #[test]
    fn long_sleep_lasts_at_least_its_time() {
        let t0 = Instant::now();
        sleep(Duration::from_millis(45));
        assert!(t0.elapsed() >= Duration::from_millis(45));
    }

    #[test]
    fn zero_sleep_returns() {
        sleep(Duration::ZERO);
    }

    #[test]
    fn retry_stops_at_the_first_answer() {
        let mut calls = 0;
        let mut pauses = 0;
        let got = retry_for(
            Duration::from_secs(5),
            || {
                calls += 1;
                (calls == 3).then_some("sent")
            },
            || pauses += 1,
        );
        assert_eq!(got, Some("sent"));
        assert_eq!(calls, 3);
        assert_eq!(pauses, 2);
    }

    #[test]
    fn retry_gives_up_after_the_budget() {
        let t0 = Instant::now();
        let got: Option<()> = retry_for(Duration::from_millis(10), || None, std::thread::yield_now);
        let took = t0.elapsed();
        assert_eq!(got, None);
        assert!(took >= Duration::from_millis(10));
        assert!(took < Duration::from_millis(500));
    }

    #[test]
    fn zero_budget_still_tries_once() {
        let mut calls = 0;
        let got: Option<()> = retry_for(Duration::ZERO, || { calls += 1; None }, || {});
        assert_eq!(got, None);
        assert_eq!(calls, 1);
    }
}
