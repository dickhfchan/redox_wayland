//! Receive-path counters, logged once a second while they change: which
//! stage (interrupt, wl's receive processing, the main loop, the network
//! stack's reads) holds frames back when replies arrive seconds late.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Interrupts the IRQ thread took
pub static IRQS: AtomicU64 = AtomicU64::new(0);
/// Interrupts the guard timer found, not their own event (irqguard), and
/// IRQ events that came with nothing to read. A found interrupt whose event
/// was only late is followed by a stale event; found well above stale means
/// events were lost
pub static IRQS_FOUND: AtomicU64 = AtomicU64::new(0);
pub static IRQS_STALE: AtomicU64 = AtomicU64::new(0);
/// Frames wl handed up (EAPOL excluded)
pub static RX_PUSHED: AtomicU64 = AtomicU64::new(0);
/// Frames the network stack read
pub static RX_POPPED: AtomicU64 = AtomicU64::new(0);
/// Wake bytes written to the main loop
pub static WAKES: AtomicU64 = AtomicU64::new(0);
/// Main-loop passes woken for received frames
pub static RX_EVENTS: AtomicU64 = AtomicU64::new(0);
/// Frames sent
pub static TX: AtomicU64 = AtomicU64::new(0);
/// Frames over BIG bytes received / sent, and the largest of each
pub static RX_BIG: AtomicU64 = AtomicU64::new(0);
pub static TX_BIG: AtomicU64 = AtomicU64::new(0);
static RX_MAX: AtomicU64 = AtomicU64::new(0);
static TX_MAX: AtomicU64 = AtomicU64::new(0);
const BIG: usize = 1000;

pub fn rx_frame(len: usize) {
    if len > BIG {
        bump(&RX_BIG);
    }
    RX_MAX.fetch_max(len as u64, Ordering::Relaxed);
}

pub fn tx_frame(len: usize) {
    if len > BIG {
        bump(&TX_BIG);
    }
    TX_MAX.fetch_max(len as u64, Ordering::Relaxed);
}
/// Longest time, in µs since the last report, a frame waited in the queue
static MAX_WAIT_US: AtomicU64 = AtomicU64::new(0);
/// When the queue last went from empty to non-empty (µs since START)
static FILLED_AT_US: AtomicU64 = AtomicU64::new(0);

static START: OnceLock<Instant> = OnceLock::new();
const REPORTS_MAX: u32 = 300;

fn now_us() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

pub fn bump(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

/// A frame went into an empty queue
pub fn queue_filled() {
    FILLED_AT_US.store(now_us(), Ordering::Relaxed);
}

/// The network stack read the last queued frame
pub fn queue_drained() {
    let waited = now_us().saturating_sub(FILLED_AT_US.load(Ordering::Relaxed));
    MAX_WAIT_US.fetch_max(waited, Ordering::Relaxed);
}

pub fn spawn() {
    START.get_or_init(Instant::now);
    std::thread::spawn(|| {
        let counters =
            [&IRQS, &RX_PUSHED, &RX_POPPED, &WAKES, &RX_EVENTS, &TX, &RX_BIG, &TX_BIG, &IRQS_FOUND, &IRQS_STALE];
        let mut last = [0u64; 10];
        let mut reports = 0;
        while reports < REPORTS_MAX {
            std::thread::sleep(Duration::from_secs(1));
            let now: Vec<u64> = counters.iter().map(|c| c.load(Ordering::Relaxed)).collect();
            if now[..] == last[..] {
                continue;
            }
            let d: Vec<u64> = now.iter().zip(last).map(|(n, l)| n - l).collect();
            let wait_ms = MAX_WAIT_US.swap(0, Ordering::Relaxed) / 1000;
            // SAFETY: takes linux-kpi's own lock; callable from any thread
            let softirq_us = unsafe { crate::ffi::kpi_softirq_take_max_delay_ns() } / 1000;
            // Polls that found work the card had not interrupted for
            let polled = unsafe { crate::ffi::kpi_pci_take_polled_irqs() };
            log::info!(
                "rxstats t={:.1}s irq +{} (by guard +{}, stale +{}, by poll +{}) max-softirq-delay {} us rx +{} read +{} wakes +{} rx-events +{} tx +{} max-queue-wait {} ms; >1000 B: rx +{} tx +{}; largest rx {} tx {}",
                now_us() as f64 / 1e6,
                d[0], d[8], d[9], polled, softirq_us, d[1], d[2], d[3], d[4], d[5], wait_ms, d[6], d[7],
                RX_MAX.load(Ordering::Relaxed),
                TX_MAX.load(Ordering::Relaxed)
            );
            last.copy_from_slice(&now);
            reports += 1;
        }
    });
}
