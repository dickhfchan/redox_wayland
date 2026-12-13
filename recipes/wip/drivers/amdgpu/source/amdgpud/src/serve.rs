//! Serve `display.amdgpu` until the scheme fails; then stop the engines
//! (the CP and RLC, DMA engine 0, the IH) before their memory is freed.
use std::process;

use driver_graphics::GraphicsScheme;
use event::{EventFlags, RawEventQueue};

use crate::adapter::AmdgpuAdapter;
use crate::info::Device;

/// The scheme name: libdrm opens `/scheme/display.<driver>/<vt>`.
pub const SCHEME: &str = "display.amdgpu";

pub fn serve(daemon: daemon::Daemon, dev: Device) -> ! {
    // Before GraphicsScheme::new, as virtio-gpud does: initnsmgr blocks
    // on /scheme/event while the display scheme is being opened.
    let mut dev = dev;
    let queue =
        RawEventQueue::new().unwrap_or_else(|e| stop(&mut dev, &format!("event queue: {e}")));
    let mut scheme = GraphicsScheme::new(AmdgpuAdapter { dev }, SCHEME.to_owned(), false);
    let fd = scheme.event_handle().raw();
    if let Err(e) = queue.subscribe(fd, 0, EventFlags::READ) {
        stop(
            &mut scheme.adapter_mut().dev,
            &format!("subscribe to the scheme: {e}"),
        );
    }
    daemon.ready();
    log::info!("amdgpud: M5a serving /scheme/{SCHEME}");
    // The first tick handles requests queued before the subscription.
    let mut result = scheme.tick();
    for event in queue {
        if result.is_err() {
            break;
        }
        if let Err(e) = event {
            result = Err(e.into());
            break;
        }
        result = scheme.tick();
    }
    let why = match result {
        Err(e) => format!("scheme: {e}"),
        Ok(()) => "event queue closed".to_owned(),
    };
    stop(&mut scheme.adapter_mut().dev, &why)
}

fn stop(dev: &mut Device, why: &str) -> ! {
    log::error!("amdgpud: M5a stops serving: {why}");
    dev.shutdown();
    process::exit(1);
}
