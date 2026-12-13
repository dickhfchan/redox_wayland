//! Per-ring fence sequence tracking (M3): amdgpu_fence_emit /
//! amdgpu_fence_process / amdgpu_fence_driver_force_completion with 32-bit
//! wraparound, a sanity check on the value read back, and tick-based timeouts.
mod common;

use amdgpu_logic::fence::{FenceError, FenceRing, FenceState, Signaled};
use common::rng::{iterations, Rng};

fn ring() -> FenceRing {
    FenceRing::new(8, 3).unwrap()
}

#[test]
fn capacity_must_be_a_power_of_two() {
    assert_eq!(FenceRing::new(0, 1).err(), Some(FenceError::BadCapacity));
    assert_eq!(FenceRing::new(6, 1).err(), Some(FenceError::BadCapacity));
    assert_eq!(
        FenceRing::new(1 << 31, 1).err(),
        Some(FenceError::BadCapacity)
    );
    assert!(FenceRing::new(1, 1).is_ok());
}

#[test]
fn emit_then_process_signals_in_order() {
    let mut r = ring();
    assert_eq!([r.emit(), r.emit(), r.emit()], [Ok(1), Ok(2), Ok(3)]);
    assert_eq!(r.outstanding(), 3);
    let s = r.process(2).unwrap();
    assert_eq!(
        s,
        Signaled {
            first: 1,
            last: 2,
            count: 2
        }
    );
    assert!(r.is_signaled(1) && r.is_signaled(2));
    assert!(!r.is_signaled(3));
    assert_eq!((r.last_signaled(), r.last_emitted()), (2, 3));
    assert_eq!(r.process(2).unwrap().count, 0, "no new progress");
}

#[test]
fn ring_full_when_every_slot_is_in_flight() {
    let mut r = ring();
    for _ in 0..8 {
        r.emit().unwrap();
    }
    assert_eq!(r.emit(), Err(FenceError::RingFull));
    r.process(1).unwrap();
    assert_eq!(r.emit(), Ok(9));
}

#[test]
fn sequence_numbers_wrap_at_32_bits() {
    let mut r = FenceRing::with_start(8, 3, 0xFFFF_FFFE).unwrap();
    assert_eq!(
        [r.emit(), r.emit(), r.emit()],
        [Ok(0xFFFF_FFFF), Ok(0), Ok(1)]
    );
    let s = r.process(0).unwrap();
    assert_eq!(
        s,
        Signaled {
            first: 0xFFFF_FFFF,
            last: 0,
            count: 2
        }
    );
    assert!(r.is_signaled(0xFFFF_FFFF) && r.is_signaled(0));
    assert!(r.is_signaled(0xFFFF_FF00), "long ago");
    assert!(!r.is_signaled(1) && !r.is_signaled(2));
    assert_eq!(r.outstanding(), 1);
}

#[test]
fn values_outside_the_emitted_window_are_rejected() {
    let mut r = ring();
    r.emit().unwrap();
    r.emit().unwrap();
    r.process(1).unwrap();
    // Ahead of anything emitted (garbage in the writeback slot).
    assert_eq!(r.process(7), Err(FenceError::InvalidSeq { seq: 7 }));
    // Behind what was already seen (stale value).
    assert_eq!(
        r.process(0xFFFF_FFF0),
        Err(FenceError::InvalidSeq { seq: 0xFFFF_FFF0 })
    );
    assert_eq!(r.last_signaled(), 1, "state unchanged by a bad value");
    assert_eq!(r.process(2).unwrap().count, 1);
}

#[test]
fn timeouts_are_counted_in_ticks_without_progress() {
    let mut r = ring();
    assert_eq!(r.tick(), FenceState::Idle);
    r.emit().unwrap();
    r.emit().unwrap();
    assert_eq!(r.tick(), FenceState::Waiting { stalled_ticks: 1 });
    assert_eq!(r.tick(), FenceState::Waiting { stalled_ticks: 2 });
    r.process(1).unwrap();
    assert_eq!(
        r.tick(),
        FenceState::Waiting { stalled_ticks: 1 },
        "progress resets"
    );
    assert_eq!(r.tick(), FenceState::Waiting { stalled_ticks: 2 });
    assert_eq!(r.tick(), FenceState::TimedOut);
    assert_eq!(r.tick(), FenceState::TimedOut, "stays timed out");
    r.process(2).unwrap();
    assert_eq!(r.tick(), FenceState::Idle);
}

#[test]
fn force_completion_signals_everything() {
    let mut r = ring();
    for _ in 0..5 {
        r.emit().unwrap();
    }
    r.process(2).unwrap();
    let s = r.force_completion();
    assert_eq!(
        s,
        Signaled {
            first: 3,
            last: 5,
            count: 3
        }
    );
    assert_eq!(r.outstanding(), 0);
    assert_eq!(r.force_completion().count, 0);
}

#[test]
fn random_sequences_keep_invariants() {
    let mut rng = Rng(0xFE7CE);
    for _ in 0..iterations(300) {
        let cap = 1u32 << rng.below(6);
        let start = rng.u32();
        let mut r = FenceRing::with_start(cap, 4, start).unwrap();
        for _ in 0..200 {
            match rng.below(4) {
                0 | 1 => {
                    let _ = r.emit();
                }
                2 => {
                    let back = rng.below(u64::from(r.outstanding()) + 1) as u32;
                    let seq = r.last_emitted().wrapping_sub(back);
                    let before = r.last_signaled();
                    let s = r.process(seq).unwrap();
                    assert_eq!(s.count, seq.wrapping_sub(before));
                }
                _ => {
                    let _ = r.process(rng.u32());
                    let _ = r.tick();
                }
            }
            assert!(r.outstanding() <= cap);
            assert!(r.is_signaled(r.last_signaled()));
            if r.outstanding() > 0 {
                assert!(!r.is_signaled(r.last_emitted()));
            }
        }
    }
}
