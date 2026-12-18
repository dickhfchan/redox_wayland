//! Deferred waits (M5c2b1): what a fence wait does when it runs, and when
//! the daemon's timer must be armed again.
use amdgpu_logic::uapi::defer::{rearm, step, Step};

const S: u64 = 1_000_000_000;

#[test]
fn a_signaled_fence_is_done_whatever_the_time() {
    assert_eq!(step(true, 50 * S, Some(0), 0), Step::Done);
}

#[test]
fn an_unsignaled_fence_parks_until_the_nearer_deadline() {
    // Client deadline at 3 s, hang limit at 10 s.
    assert_eq!(step(false, S, Some(3 * S), 10 * S), Step::Park(3 * S));
    // Forever (None): only the hang limit.
    assert_eq!(step(false, S, None, 10 * S), Step::Park(10 * S));
    assert_eq!(step(false, S, Some(20 * S), 10 * S), Step::Park(10 * S));
}

#[test]
fn the_clients_deadline_passing_answers_busy() {
    assert_eq!(step(false, 3 * S, Some(3 * S), 10 * S), Step::Busy);
    // A zero timeout polls.
    assert_eq!(step(false, S, Some(0), 10 * S), Step::Busy);
}

#[test]
fn the_hang_limit_passing_first_is_a_hang() {
    assert_eq!(step(false, 10 * S, Some(20 * S), 10 * S), Step::Hang);
    assert_eq!(step(false, 11 * S, None, 10 * S), Step::Hang);
    // Both passed: the client asked for no longer, so it is not a hang.
    assert_eq!(step(false, 11 * S, Some(10 * S), 10 * S), Step::Busy);
}

#[test]
fn the_timer_is_written_only_for_an_earlier_wake() {
    // Nothing armed: arm.
    assert_eq!(rearm(None, Some(5 * S), S), Some(5 * S));
    // Nothing wanted: nothing to write.
    assert_eq!(rearm(None, None, S), None);
    assert_eq!(rearm(Some(5 * S), None, S), None);
    // Armed for 5 s: a wake at 7 s comes after it (it re-arms then).
    assert_eq!(rearm(Some(5 * S), Some(7 * S), S), None);
    assert_eq!(rearm(Some(5 * S), Some(5 * S), S), None);
    // Earlier than the armed one: write it.
    assert_eq!(rearm(Some(5 * S), Some(2 * S), S), Some(2 * S));
    // The armed one has fired (now >= it): arm again.
    assert_eq!(rearm(Some(5 * S), Some(7 * S), 5 * S), Some(7 * S));
}
