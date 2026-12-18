//! Serve `display.amdgpu` until the scheme fails; then stop the engines
//! (the CP and RLC, DMA engine 0, the IH) before their memory is freed.
//!
//! One thread serves every client. Fence waits are parked rather than
//! blocking it (M5c2b1, [`crate::waits`]); they run again when the IRQ
//! thread signals an interrupt and when the timer armed for the earliest
//! parked deadline fires.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::process;

use amdgpu_logic::uapi::defer::rearm;
use driver_graphics::GraphicsScheme;
use event::{EventFlags, RawEventQueue};

use crate::adapter::AmdgpuAdapter;
use crate::info::Device;
use crate::jobs::now_ns;

/// The scheme name: libdrm opens `/scheme/display.<driver>/<vt>`.
pub const SCHEME: &str = "display.amdgpu";

/// Event sources of the serving loop.
const SRC_SCHEME: usize = 0;
const SRC_IRQ: usize = 1;
const SRC_TIMER: usize = 2;

pub fn serve(daemon: daemon::Daemon, dev: Device) -> ! {
    // Before GraphicsScheme::new, as virtio-gpud does: initnsmgr blocks
    // on /scheme/event while the display scheme is being opened.
    let mut dev = dev;
    let queue =
        RawEventQueue::new().unwrap_or_else(|e| stop(&mut dev, &format!("event queue: {e}")));
    let mut timer = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(syscall::O_NONBLOCK as i32)
        .open(format!("/scheme/time/{}", syscall::CLOCK_MONOTONIC))
        .unwrap_or_else(|e| stop(&mut dev, &format!("/scheme/time: {e}")));
    let irq = dev.gpu.as_ref().map(|g| g.m3.irq.wake_fd());
    let mut scheme = GraphicsScheme::new(AmdgpuAdapter { dev }, SCHEME.to_owned(), false);
    let fd = scheme.event_handle().raw();
    let subscribed = queue
        .subscribe(fd, SRC_SCHEME, EventFlags::READ)
        .and_then(|()| queue.subscribe(timer.as_raw_fd() as usize, SRC_TIMER, EventFlags::READ))
        .and_then(|()| match irq {
            Some(irq) => queue.subscribe(irq, SRC_IRQ, EventFlags::READ),
            None => Ok(()),
        });
    if let Err(e) = subscribed {
        stop(&mut scheme.adapter_mut().dev, &format!("subscribe: {e}"));
    }
    daemon.ready();
    log::info!("amdgpud: M5a serving /scheme/{SCHEME}");
    let mut armed = None;
    // The first tick handles requests queued before the subscription.
    let mut result =
        handle(&mut scheme, SRC_SCHEME).and_then(|()| arm_for(&scheme, &mut timer, &mut armed));
    for event in queue {
        if result.is_err() {
            break;
        }
        result = match event {
            Ok(event) => {
                if event.user_data == SRC_TIMER {
                    // It fired: whatever the daemon's clock reads (another
                    // CPU's may lag the kernel's), write the next one.
                    armed = None;
                }
                handle(&mut scheme, event.user_data)
                    .and_then(|()| arm_for(&scheme, &mut timer, &mut armed))
            }
            Err(e) => Err(e.into()),
        };
    }
    let why = match result {
        Err(e) => format!("scheme: {e}"),
        Ok(()) => "event queue closed".to_owned(),
    };
    stop(&mut scheme.adapter_mut().dev, &why)
}

/// One wake of the loop: new requests, or something a parked wait may be
/// waiting for. The parked waits each run again and set `wake_at` anew.
fn handle(scheme: &mut GraphicsScheme<AmdgpuAdapter>, source: usize) -> std::io::Result<()> {
    let dev = &mut scheme.adapter_mut().dev;
    dev.wake_at = None;
    match source {
        SRC_IRQ => {
            if let Some(g) = dev.gpu.as_ref() {
                g.m3.irq.clear_wakes();
            }
            // Acks the interrupt even when no wait is parked.
            dev.service();
            if std::mem::take(&mut dev.hpd_events) != 0 {
                hotplug(scheme);
            }
            scheme.poll_pending()
        }
        SRC_TIMER => scheme.poll_pending(),
        _ => scheme.tick(),
    }
}

/// An HPD pin changed: look at the connectors again and tell the clients
/// that asked for hotplug events.
fn hotplug(scheme: &mut GraphicsScheme<AmdgpuAdapter>) {
    let (adapter, objects) = scheme.adapter_and_kms_objects_mut();
    let dev = &mut adapter.dev;
    let Some(d) = dev.display.as_mut() else {
        return;
    };
    for id in d.rescan(&mut dev.mmio, objects) {
        scheme.notify_connector_hotplug(id);
    }
}

/// Arm the timer for the parked waits' `wake_at`, unless the one armed
/// fires first.
fn arm_for(
    scheme: &GraphicsScheme<AmdgpuAdapter>,
    timer: &mut File,
    armed: &mut Option<u64>,
) -> std::io::Result<()> {
    if let Some(at) = rearm(*armed, scheme.adapter().dev.wake_at, now_ns()) {
        arm(timer, at)?;
        *armed = Some(at);
    }
    Ok(())
}

/// Make the timer fire at `at` (CLOCK_MONOTONIC ns).
fn arm(timer: &mut File, at: u64) -> std::io::Result<()> {
    let time = syscall::TimeSpec {
        tv_sec: (at / 1_000_000_000) as i64,
        tv_nsec: (at % 1_000_000_000) as i32,
    };
    timer.write_all(&time)
}

fn stop(dev: &mut Device, why: &str) -> ! {
    log::error!("amdgpud: M5a stops serving: {why}");
    dev.shutdown();
    process::exit(1);
}
