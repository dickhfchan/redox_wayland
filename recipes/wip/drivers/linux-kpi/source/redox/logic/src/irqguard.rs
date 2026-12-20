//! A guard on the interrupt wait. The IRQ thread sleeps on an event queue;
//! Redox has lost such wake-ups (xhcid's "a waiter slept through its
//! wakeup"), and a Wi-Fi card whose interrupt is not served misses the
//! answers to its auth and association requests (VFIO run 2026-12-19: joins
//! timed out, the AP's answer handled after wl had given up). So a timer on
//! the same queue wakes the thread every GUARD, and the thread reads the IRQ
//! file after every wake-up, whichever source it names.
//!
//! This is the bookkeeping: when to arm the timer and what a wake-up means.
use std::time::{Duration, Instant};

/// The longest an interrupt whose wake-up was lost stays unserved; wl's
/// auth and association timeouts are about 300 ms
pub const GUARD: Duration = Duration::from_millis(20);

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Source {
    /// The IRQ file's event
    Irq,
    /// The guard timer's
    Timer,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    /// An interrupt, announced by its own event: run the handler
    Handle,
    /// An interrupt the timer found: run the handler. Its own event was
    /// lost, or is still queued and will come as `Stale`
    HandleFound,
    /// An IRQ event for an interrupt already handled: wait again
    Stale,
    /// The timer, with no interrupt reported: have the handler look at the
    /// device anyway. With MSI the card has work it never interrupted for
    /// (second VFIO run of 2026-12-19: no wake-up was lost, yet auth
    /// answers were still handled after wl's timeout; Linux's wl uses the
    /// INTx line, not MSI)
    Poll,
}

/// The timer: each deadline armed is delivered, so a new one is armed only
/// when the last has fired, or is a whole GUARD overdue (its event counts as
/// lost; that is noticed at the next wake-up of any kind, not before). An
/// overdue deadline's event may still come, after its replacement was armed:
/// it is told by coming before the current deadline, and does not clear it,
/// or every such late event would leave one more timer running for good.
#[derive(Default)]
pub struct IrqGuard {
    deadline: Option<Instant>,
}

impl IrqGuard {
    /// Whether the timer must be armed before the next wait
    pub fn needs_arming(&self, now: Instant) -> bool {
        match self.deadline {
            None => true,
            Some(deadline) => now >= deadline + GUARD,
        }
    }

    /// The timer was armed at `now`, to fire GUARD later
    pub fn armed(&mut self, now: Instant) {
        self.deadline = Some(now + GUARD);
    }

    /// A wake-up from `source` at `now`; `pending` is whether the IRQ file
    /// then had an interrupt to give
    pub fn on_wake(&mut self, source: Source, pending: bool, now: Instant) -> Outcome {
        let mut late = false;
        if source == Source::Timer {
            late = self.deadline.is_some_and(|deadline| now < deadline);
            if !late {
                self.deadline = None;
            }
        }
        match (source, pending) {
            (Source::Irq, true) => Outcome::Handle,
            (Source::Irq, false) => Outcome::Stale,
            (Source::Timer, true) => Outcome::HandleFound,
            (Source::Timer, false) if late => Outcome::Stale,
            (Source::Timer, false) => Outcome::Poll,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_is_armed_before_the_first_wait_and_once() {
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        assert!(g.needs_arming(t0));
        g.armed(t0);
        assert!(!g.needs_arming(t0));
        assert!(!g.needs_arming(t0 + GUARD));
    }

    #[test]
    fn interrupts_do_not_stack_up_timers() {
        // 1000 interrupts a second must not arm 1000 deadlines
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        for i in 0..5 {
            assert_eq!(g.on_wake(Source::Irq, true, t0), Outcome::Handle);
            assert!(!g.needs_arming(t0 + Duration::from_millis(i)));
        }
    }

    #[test]
    fn the_timer_is_armed_again_after_it_fires() {
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        assert_eq!(g.on_wake(Source::Timer, false, t0 + GUARD), Outcome::Poll);
        assert!(g.needs_arming(t0 + GUARD));
    }

    #[test]
    fn a_timer_whose_own_event_is_lost_is_armed_again() {
        // only interrupts wake the thread, the deadline is long past
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        assert_eq!(g.on_wake(Source::Irq, true, t0), Outcome::Handle);
        assert!(g.needs_arming(t0 + GUARD * 2));
    }

    #[test]
    fn a_late_event_of_a_replaced_timer_does_not_add_a_timer() {
        // the thread was away for two GUARDs: the first timer is replaced,
        // then its event arrives after all
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        let t1 = t0 + GUARD * 2;
        assert!(g.needs_arming(t1));
        g.armed(t1);
        assert_eq!(g.on_wake(Source::Timer, false, t1), Outcome::Stale);
        assert!(!g.needs_arming(t1), "the replacement is still outstanding");
        // the replacement's own event ends it
        assert_eq!(g.on_wake(Source::Timer, false, t1 + GUARD), Outcome::Poll);
        assert!(g.needs_arming(t1 + GUARD));
    }

    #[test]
    fn an_interrupt_whose_event_was_lost_is_found_by_the_timer() {
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        assert_eq!(g.on_wake(Source::Timer, true, t0 + GUARD), Outcome::HandleFound);
    }

    #[test]
    fn a_found_interrupts_own_event_is_stale_when_it_comes() {
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        assert_eq!(g.on_wake(Source::Timer, true, t0 + GUARD), Outcome::HandleFound);
        assert_eq!(g.on_wake(Source::Irq, false, t0 + GUARD), Outcome::Stale);
    }

    #[test]
    fn with_no_interrupt_the_timer_asks_for_a_look_at_the_device() {
        let mut g = IrqGuard::default();
        let t0 = Instant::now();
        g.armed(t0);
        assert_eq!(g.on_wake(Source::Timer, false, t0 + GUARD), Outcome::Poll);
    }

    #[test]
    fn the_guard_is_well_inside_wls_join_timeouts() {
        assert!(GUARD <= Duration::from_millis(50));
    }
}
