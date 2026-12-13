//! The GPU's interrupt vector from pcid (MSI, else INTx), with a thread
//! that waits for it and passes each interrupt to the main thread, which
//! can then wait with a timeout.
//!
//! A read of a `/scheme/irq` handle does not block: it returns 0 bytes
//! while nothing is pending. The thread waits on an event queue and reads
//! after each event, as virtio-core does.
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use event::{EventFlags, RawEventQueue};
use pcid_interface::irq_helpers::{
    pci_try_allocate_interrupt_vector, InterruptMethod, InterruptVector,
};
use pcid_interface::PciFunctionHandle;

/// One delivered interrupt, as read from the IRQ handle (written back to
/// acknowledge it).
pub type Token = [u8; 8];

pub struct Irq {
    vector: Arc<InterruptVector>,
    rx: Receiver<Token>,
    /// MSI (edge) rather than INTx (level).
    pub msi: bool,
}

impl Irq {
    /// Allocate the vector and start the reader thread.
    pub fn start(pcid: &mut PciFunctionHandle) -> Result<Self, String> {
        let (vector, method) = pci_try_allocate_interrupt_vector(pcid, "amdgpud")
            .ok_or("the GPU has no MSI, MSI-X or INTx interrupt")?;
        let vector = Arc::new(vector);
        let (tx, rx) = mpsc::channel();
        let queue = RawEventQueue::new().map_err(|e| format!("event queue: {e}"))?;
        let fd = vector.irq_handle().as_raw_fd();
        let fd = usize::try_from(fd).map_err(|_| format!("bad IRQ fd {fd}"))?;
        queue
            .subscribe(fd, 0, EventFlags::READ)
            .map_err(|e| format!("subscribe to the IRQ handle: {e}"))?;
        let reader = Arc::clone(&vector);
        thread::Builder::new()
            .name("amdgpud-irq".into())
            .spawn(move || {
                for event in queue {
                    if let Err(e) = event {
                        log::warn!("amdgpud: IRQ event queue: {e}; reader stops");
                        break;
                    }
                    let mut token = [0u8; 8];
                    let mut handle: &File = reader.irq_handle();
                    match handle.read(&mut token) {
                        Ok(8) if tx.send(token).is_ok() => {}
                        Ok(8) => break,
                        // Nothing pending (already acknowledged)
                        Ok(0) => {}
                        Ok(n) => log::warn!("amdgpud: IRQ handle read {n} bytes"),
                        Err(e) => {
                            log::warn!("amdgpud: IRQ handle read failed: {e}; reader stops");
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("IRQ thread: {e}"))?;
        Ok(Self {
            vector,
            rx,
            msi: matches!(method, InterruptMethod::Msi),
        })
    }

    /// The vector number (MSI-X table entry; 0 for MSI and INTx).
    pub fn vector(&self) -> u16 {
        self.vector.vector()
    }

    /// The next interrupt within `timeout`, and how long it took.
    pub fn wait(&self, timeout: Duration) -> Option<(Token, Duration)> {
        let start = Instant::now();
        self.rx
            .recv_timeout(timeout)
            .ok()
            .map(|t| (t, start.elapsed()))
    }

    /// Acknowledge an interrupt to the kernel (EOI / unmask).
    ///
    /// The kernel takes 0 bytes for a token a newer interrupt has
    /// superseded: that newer one is already queued (the reader thread
    /// reads it after its event) and is acknowledged when it is handled, so
    /// this is not an error. Seen on hardware when the RLC's GUI idle
    /// interrupt fired several times before one was handled.
    pub fn ack(&self, token: Token) -> Result<(), String> {
        let mut handle: &File = self.vector.irq_handle();
        match handle.write(&token) {
            Ok(8) => Ok(()),
            Ok(0) => {
                log::debug!("amdgpud: IRQ token {token:?} superseded by a newer interrupt");
                Ok(())
            }
            Ok(n) => Err(format!("IRQ ack took {n} bytes")),
            Err(e) => Err(format!("IRQ ack: {e}")),
        }
    }

    /// Acknowledge interrupts already delivered and not yet handled, so a
    /// stale one is not taken for the next; how many there were.
    pub fn flush(&self) -> Result<usize, String> {
        let mut n = 0;
        while let Ok(token) = self.rx.try_recv() {
            self.ack(token)?;
            n += 1;
        }
        Ok(n)
    }

    /// Interrupts that arrive within `window`, each acknowledged.
    pub fn count(&self, window: Duration) -> Result<usize, String> {
        let end = Instant::now() + window;
        let mut n = 0;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some((token, _)) = self.wait(left) else {
                break;
            };
            self.ack(token)?;
            n += 1;
        }
        Ok(n)
    }
}
