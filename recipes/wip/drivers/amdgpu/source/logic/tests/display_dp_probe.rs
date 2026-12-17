//! `probe_sink` waits for a monitor that is still waking up.
#[path = "common/dp_sink.rs"]
mod sink;

use amdgpu_logic::display::dp::aux::{AuxChannel, AuxError, AuxMsg, AuxReply};
use amdgpu_logic::display::dp::probe::{probe_sink, WAKE_INTERVAL_US, WAKE_ROUNDS};
use amdgpu_logic::display::dp::xfer::NATIVE_TRIES;
use sink::{Fault, Sink};

fn wakes(s: &Sink) -> usize {
    s.delays.iter().filter(|&&d| d == WAKE_INTERVAL_US).count()
}

#[test]
fn awake_sink_needs_no_wait() {
    let mut s = Sink::dp12();
    assert_eq!(probe_sink(&mut s).unwrap().wake_rounds, 0);
    assert_eq!(wakes(&s), 0);
}

#[test]
fn slow_sink_is_read_once_awake() {
    let mut s = Sink::dp12();
    let asleep = 3 * NATIVE_TRIES as usize;
    s.faults.extend(std::iter::repeat_n(Fault::Timeout, asleep));
    let p = probe_sink(&mut s).unwrap();
    assert!(p.caps.present());
    assert_eq!(p.wake_rounds, 3);
    assert_eq!(wakes(&s), 3);
}

#[test]
fn dead_sink_gives_up() {
    let mut s = Sink::dp12();
    s.faults.extend(std::iter::repeat_n(Fault::Timeout, 10_000));
    assert_eq!(probe_sink(&mut s).err(), Some(AuxError::Timeout));
    assert_eq!(wakes(&s), WAKE_ROUNDS as usize - 1);
    assert_eq!(s.log.len(), (WAKE_ROUNDS * NATIVE_TRIES) as usize);
}

struct Broken(u32);
impl AuxChannel for Broken {
    fn transfer(&mut self, _: &AuxMsg, _: &[u8], _: &mut [u8]) -> Result<AuxReply, AuxError> {
        Err(AuxError::Channel)
    }
    fn delay_us(&mut self, us: u32) {
        self.0 += u32::from(us == WAKE_INTERVAL_US);
    }
}

#[test]
fn unusable_channel_is_not_waited_for() {
    let mut b = Broken(0);
    assert_eq!(probe_sink(&mut b).err(), Some(AuxError::Channel));
    assert_eq!(b.0, 0);
}
