//! The Redox platform backend of linux-kpi: the `kpi_plat_*` functions of
//! include/kpi/platform.h (PCI, IRQ, network, DMA chunks, logging) on pcid,
//! the IRQ scheme, physically contiguous memory and driver-network.
//! Threads, time and the DMA arena come from the C side (posix.c, arena.c).
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Mutex, OnceLock};

use common::dma::Dma;
use common::MemoryType;
use pcid_interface::{PciBar, PciFunctionHandle};
use wl_kpid_logic::bars::{self, Bar};
use wl_kpid_logic::cfg;
use wl_kpid_logic::irqguard::{self, IrqGuard, Outcome, Source};
use wl_kpid_logic::rxqueue::RxQueue;
use wl_kpid_logic::wpa::eapol;

/// Frames waiting for the network scheme; a NIC ring's worth
const RX_QUEUE_FRAMES: usize = 512;
/// EAPOL frames waiting for the supplicant: a handshake is a few frames
const EAPOL_QUEUE_FRAMES: usize = 16;
/// The IRQ number linux-kpi reports for the device: any value works, as
/// request_irq only uses it to find the device again
const KPI_IRQ: u32 = 1;
const FOUR_GIB: u64 = 1 << 32;

/// include/kpi/platform.h: struct kpi_pci_info
#[repr(C)]
pub struct KpiPciInfo {
    vendor: u16,
    device: u16,
    subvendor: u16,
    subdevice: u16,
    class_code: u32,
    revision: u8,
    bus: u8,
    devfn: u32,
    irq: u32,
    bar_start: [u64; 6],
    bar_len: [u64; 6],
}

/// The pcid handle holds raw pointers to its BAR mappings, so it is not
/// Send; the mappings are process-wide and live as long as the daemon, and
/// every use of the handle goes through the Mutex
struct Pcid(PciFunctionHandle);
// SAFETY: see above
unsafe impl Send for Pcid {}

pub struct Platform {
    pci: Mutex<Pcid>,
    bars: Vec<Bar>,
    irq: File,
    /// /scheme/time: the guard timer of the interrupt wait (irqguard)
    irq_timer: File,
    irq_token: Mutex<[u8; 8]>,
    irq_shutdown: AtomicBool,
    enabled: AtomicBool,
}

static PLATFORM: OnceLock<Platform> = OnceLock::new();
static RX: Mutex<Option<RxQueue>> = Mutex::new(None);
static RX_WAKE: OnceLock<std::io::PipeWriter> = OnceLock::new();
/// A wake byte is in the pipe: no second one is written until the main
/// loop reads it, so the pipe never fills and the writer never blocks (it
/// runs inside wl's DPC, holding wl's lock)
static RX_WAKE_PENDING: AtomicBool = AtomicBool::new(false);
static NETDEV: OnceLock<usize> = OnceLock::new();
/// Where received EAPOL frames go instead of the network stack
static EAPOL: OnceLock<SyncSender<Vec<u8>>> = OnceLock::new();
static MAC: OnceLock<[u8; 6]> = OnceLock::new();

fn platform() -> &'static Platform {
    PLATFORM.get().expect("wl-kpid: platform used before init")
}

fn memory_bars(handle: &PciFunctionHandle) -> Vec<Bar> {
    let mut out = Vec::new();
    for (i, bar) in handle.config().func.bars.iter().enumerate() {
        let (start, size) = match *bar {
            PciBar::Memory32 { addr, size } => (u64::from(addr), u64::from(size)),
            PciBar::Memory64 { addr, size } => (addr, size),
            _ => continue,
        };
        out.push(Bar { index: i as u8, start, size });
    }
    out
}

/// Installs the device and its interrupt; returns the pipe the main loop
/// watches for received frames
pub fn init(handle: PciFunctionHandle, irq: File) -> std::io::PipeReader {
    let irq_timer = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/scheme/time/{}", syscall::CLOCK_MONOTONIC))
        .expect("wl-kpid: /scheme/time");
    let bars = memory_bars(&handle);
    let (reader, writer) = std::io::pipe().expect("wl-kpid: pipe");
    *RX.lock().unwrap() = Some(RxQueue::new(RX_QUEUE_FRAMES));
    let _ = RX_WAKE.set(writer);
    let ok = PLATFORM.set(Platform {
        pci: Mutex::new(Pcid(handle)),
        bars,
        irq,
        irq_timer,
        irq_token: Mutex::new([0; 8]),
        irq_shutdown: AtomicBool::new(false),
        enabled: AtomicBool::new(false),
    });
    assert!(ok.is_ok(), "wl-kpid: platform initialized twice");
    reader
}

/// The registered net_device (after module_init), and its MAC address
pub fn netdev() -> Option<(*mut c_void, [u8; 6])> {
    Some((*NETDEV.get()? as *mut c_void, *MAC.get()?))
}

/// Takes one received frame for the network scheme
pub fn rx_pop(buf: &mut [u8]) -> Option<usize> {
    let mut rx = RX.lock().unwrap();
    let q = rx.as_mut()?;
    let n = q.pop_into(buf)?;
    crate::stats::bump(&crate::stats::RX_POPPED);
    if q.is_empty() {
        crate::stats::queue_drained();
    }
    Some(n)
}

/// The main loop read the wake byte: the next frame may write another
pub fn rx_woken() {
    RX_WAKE_PENDING.store(false, Ordering::Release);
}

/// The received EAPOL frames (key handshakes), from now on: call before
/// the driver starts so none is lost
pub fn eapol_frames() -> Receiver<Vec<u8>> {
    let (tx, rx) = sync_channel(EAPOL_QUEUE_FRAMES);
    assert!(EAPOL.set(tx).is_ok(), "wl-kpid: EAPOL channel taken twice");
    rx
}

pub fn rx_pending() -> usize {
    RX.lock().unwrap().as_ref().map_or(0, RxQueue::len)
}

// ---- logging -------------------------------------------------------------

#[no_mangle]
pub extern "C" fn kpi_plat_log(level: c_int, msg: *const c_char) {
    // SAFETY: linux-kpi passes a NUL-terminated line
    let text = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    let text = text.trim_end();
    match level {
        0..=3 => log::error!("{text}"),
        4 => log::warn!("{text}"),
        5 | 6 => log::info!("{text}"),
        _ => log::debug!("{text}"),
    }
}

#[no_mangle]
pub extern "C" fn kpi_plat_abort(msg: *const c_char) -> ! {
    // SAFETY: as above
    let text = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    log::error!("fatal: {text}");
    std::process::abort();
}

// ---- DMA memory ----------------------------------------------------------

/// A physically contiguous, zeroed chunk for the C DMA arena. Chunks live
/// as long as the daemon, so the mapping is deliberately leaked.
#[no_mangle]
pub extern "C" fn kpi_plat_dma_chunk(size: usize, virt: *mut *mut c_void, bus: *mut u64) -> c_int {
    let chunk = match Dma::<[u8]>::zeroed_slice(size) {
        // SAFETY: zeroed memory is a valid [u8]
        Ok(c) => unsafe { c.assume_init() },
        Err(err) => {
            log::error!("DMA chunk of {size} bytes: {err}");
            return -1;
        }
    };
    let phys = chunk.physical() as u64;
    // wl's DMA engines are 64-bit (dma64), so high memory should work; it is
    // unverified on hardware, so say so when it happens
    if phys + size as u64 > FOUR_GIB {
        log::warn!("DMA chunk at {phys:#x} is above 4 GiB (64-bit DMA in use)");
    }
    // SAFETY: the arena passes valid out-pointers
    unsafe {
        *virt = chunk.virt_addr() as *mut c_void;
        *bus = phys;
    }
    std::mem::forget(chunk);
    0
}

// ---- PCI -----------------------------------------------------------------

fn device_info(p: &Platform) -> KpiPciInfo {
    let mut guard = p.pci.lock().unwrap();
    let pci = &mut guard.0;
    let func = pci.config().func;
    let id = func.full_device_id;
    // SAFETY: reading the subsystem IDs dword of our own device
    let subsys = unsafe { pci.read_config(0x2c) };
    let mut info = KpiPciInfo {
        vendor: id.vendor_id,
        device: id.device_id,
        subvendor: subsys as u16,
        subdevice: (subsys >> 16) as u16,
        class_code: u32::from(id.class) << 16 | u32::from(id.subclass) << 8 | u32::from(id.interface),
        revision: id.revision,
        bus: func.addr.bus(),
        devfn: u32::from(func.addr.device()) << 3 | u32::from(func.addr.function()),
        irq: KPI_IRQ,
        bar_start: [0; 6],
        bar_len: [0; 6],
    };
    for b in &p.bars {
        info.bar_start[usize::from(b.index)] = b.start;
        info.bar_len[usize::from(b.index)] = b.size;
    }
    info
}

/// pcid gives this daemon exactly one device: the token is the platform
#[no_mangle]
pub extern "C" fn kpi_plat_pci_enumerate(devs: *mut *mut c_void, info: *mut KpiPciInfo, max: c_int) -> c_int {
    let p = platform();
    if max >= 1 {
        // SAFETY: linux-kpi passes arrays of at least max entries
        unsafe {
            *devs = p as *const Platform as *mut c_void;
            info.write(device_info(p));
        }
    }
    1
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_cfg_read(_d: *mut c_void, off: c_int, size: c_int, val: *mut u32) -> c_int {
    let Some((dword_off, shift, mask)) = cfg::split(off, size) else { return -1 };
    // SAFETY: config read of our own device at a checked offset
    let dword = unsafe { platform().pci.lock().unwrap().0.read_config(dword_off) };
    // SAFETY: valid out-pointer from linux-kpi
    unsafe { *val = cfg::extract(dword, shift, mask) };
    0
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_cfg_write(_d: *mut c_void, off: c_int, size: c_int, val: u32) -> c_int {
    let Some((dword_off, shift, mask)) = cfg::split(off, size) else { return -1 };
    let mut guard = platform().pci.lock().unwrap();
    let pci = &mut guard.0;
    // SAFETY: config access of our own device at a checked offset
    unsafe {
        let old = if mask == u32::MAX { 0 } else { pci.read_config(dword_off) & cfg::rmw_preserve_mask(dword_off, shift) };
        pci.write_config(dword_off, cfg::merge(old, shift, mask, val));
    }
    0
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_enable(_d: *mut c_void, _bus_master: c_int) -> c_int {
    let p = platform();
    // pcid enables memory decoding and bus mastering together
    if !p.enabled.swap(true, Ordering::AcqRel) {
        p.pci.lock().unwrap().0.enable_device();
    }
    0
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_disable(_d: *mut c_void) {
    log::debug!("pci_disable_device: left enabled (pcid owns the command register)");
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_map(_d: *mut c_void, addr: u64, len: usize) -> *mut c_void {
    let p = platform();
    let Some((index, offset)) = bars::locate(&p.bars, addr, len as u64) else {
        log::error!("ioremap({addr:#x}, {len:#x}): not inside a memory BAR");
        return std::ptr::null_mut();
    };
    let mut guard = p.pci.lock().unwrap();
    let pci = &mut guard.0;
    // SAFETY: maps our own BAR; pcid caches the mapping for the daemon's life
    let base = unsafe { pci.map_bar(index, MemoryType::Uncacheable).ptr.as_ptr() };
    // SAFETY: offset + len lies inside the BAR (bars::locate)
    unsafe { base.add(offset as usize).cast() }
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_unmap(_d: *mut c_void, _va: *mut c_void) {}

/// The IRQ thread's event queue, on the IRQ file and the guard timer
struct IrqWait {
    queue: event::RawEventQueue,
    guard: IrqGuard,
    /// The timer could not be armed (said once)
    timer_failed: bool,
    /// The first wait has looked for an interrupt from before the queue
    primed: bool,
}

/// include/kpi/platform.h: no interrupt, but the handler is to look
const KPI_IRQ_POLL: c_int = 1;

const IRQ_EVENT: usize = 0;
const TIMER_EVENT: usize = 1;

thread_local! {
    /// Created on the IRQ thread's first wait
    static IRQ_WAIT: std::cell::RefCell<Option<IrqWait>> = const { std::cell::RefCell::new(None) };
}

fn irq_wait_new(p: &Platform) -> IrqWait {
    let queue = event::RawEventQueue::new().expect("wl-kpid: IRQ event queue");
    queue
        .subscribe(p.irq.as_raw_fd() as usize, IRQ_EVENT, event::EventFlags::READ)
        .expect("wl-kpid: subscribe to IRQ");
    queue
        .subscribe(p.irq_timer.as_raw_fd() as usize, TIMER_EVENT, event::EventFlags::READ)
        .expect("wl-kpid: subscribe to the IRQ guard timer");
    IrqWait { queue, guard: IrqGuard::default(), timer_failed: false, primed: false }
}

/// Sets the guard timer to fire GUARD from now
fn arm_irq_timer(timer: &File) -> std::io::Result<()> {
    let mut at = syscall::TimeSpec::default();
    if (&*timer).read(&mut at)? < at.len() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "short time read"));
    }
    let nanos = i64::from(at.tv_nsec) + irqguard::GUARD.as_nanos() as i64;
    at.tv_sec += nanos / 1_000_000_000;
    at.tv_nsec = (nanos % 1_000_000_000) as i32;
    (&*timer).write(&at)?;
    Ok(())
}

/// Runs on linux-kpi's IRQ thread. As in every Redox driver, an IRQ file
/// read does not block: it gives the 8-byte token when the interrupt fired
/// and 0 bytes otherwise, so the thread sleeps on an event queue and only a
/// full token counts. The queue also has a timer, so an interrupt whose
/// event never wakes the thread is still served within irqguard::GUARD, and
/// when the timer finds none the handler is asked to look anyway (returns
/// KPI_IRQ_POLL): the card does not interrupt for all its work.
/// Known limit: kpi_plat_pci_irq_shutdown ends the wait only at the next
/// wake-up, which the timer now bounds.
#[no_mangle]
pub extern "C" fn kpi_plat_pci_irq_wait(_d: *mut c_void) -> c_int {
    let p = platform();
    IRQ_WAIT.with(|cell| {
        let mut slot = cell.borrow_mut();
        let wait = slot.get_or_insert_with(|| irq_wait_new(p));
        if !wait.primed {
            // An interrupt from before the queue existed has no event
            wait.primed = true;
            let mut token = [0u8; 8];
            if matches!((&p.irq).read(&mut token), Ok(n) if n == token.len()) {
                crate::stats::bump(&crate::stats::IRQS);
                *p.irq_token.lock().unwrap() = token;
                return 0;
            }
        }
        loop {
            if p.irq_shutdown.load(Ordering::Acquire) {
                return -1;
            }
            let now = std::time::Instant::now();
            if wait.guard.needs_arming(now) {
                match arm_irq_timer(&p.irq_timer) {
                    Ok(()) => wait.guard.armed(now),
                    // Without the timer the wait is as it was: unguarded
                    Err(err) => {
                        if !wait.timer_failed {
                            log::warn!("IRQ guard timer: {err}; interrupts are not guarded");
                        }
                        wait.timer_failed = true;
                    }
                }
            }
            let source = match wait.queue.next_event() {
                Ok(event) if event.user_data == TIMER_EVENT => Source::Timer,
                Ok(_) => Source::Irq,
                Err(err) => {
                    log::error!("IRQ event: {err}");
                    return -1;
                }
            };
            let mut token = [0u8; 8];
            let pending = match (&p.irq).read(&mut token) {
                Ok(n) => n == token.len(),
                Err(err) => {
                    log::error!("IRQ read: {err}");
                    return -1;
                }
            };
            match wait.guard.on_wake(source, pending, std::time::Instant::now()) {
                Outcome::Handle => {}
                Outcome::HandleFound => crate::stats::bump(&crate::stats::IRQS_FOUND),
                Outcome::Stale => {
                    crate::stats::bump(&crate::stats::IRQS_STALE);
                    continue;
                }
                Outcome::Poll => return KPI_IRQ_POLL,
            }
            crate::stats::bump(&crate::stats::IRQS);
            *p.irq_token.lock().unwrap() = token;
            return 0;
        }
    })
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_irq_ack(_d: *mut c_void) {
    let p = platform();
    let token = *p.irq_token.lock().unwrap();
    if let Err(err) = (&p.irq).write(&token) {
        log::error!("IRQ acknowledge: {err}");
    }
}

#[no_mangle]
pub extern "C" fn kpi_plat_pci_irq_shutdown(_d: *mut c_void) {
    platform().irq_shutdown.store(true, Ordering::Release);
}

// ---- network -------------------------------------------------------------

#[no_mangle]
pub extern "C" fn kpi_plat_net_register(name: *const c_char, mac: *const u8, netdev: *mut c_void) -> *mut c_void {
    // SAFETY: NUL-terminated name and a 6-byte MAC from register_netdev
    let (name, mac) = unsafe { (CStr::from_ptr(name).to_string_lossy(), *(mac as *const [u8; 6])) };
    if NETDEV.set(netdev as usize).is_err() {
        log::error!("{name}: wl-kpid serves one interface; ignoring another");
        return std::ptr::null_mut();
    }
    let _ = MAC.set(mac);
    log::info!("{name}: registered, MAC {}", fmt_mac(&mac));
    netdev
}

#[no_mangle]
pub extern "C" fn kpi_plat_net_unregister(_n: *mut c_void) {
    log::info!("interface unregistered");
}

/// Called from the driver's softirq or IRQ thread
#[no_mangle]
pub extern "C" fn kpi_plat_net_rx(_n: *mut c_void, frame: *const u8, len: usize) {
    // SAFETY: linux-kpi passes a frame of len bytes, valid for this call
    let frame = unsafe { std::slice::from_raw_parts(frame, len) };
    if eapol::from_ethernet(frame).is_some() {
        let sent = EAPOL.get().is_some_and(|tx| tx.try_send(frame.to_vec()).is_ok());
        if !sent {
            log::warn!("EAPOL frame dropped: supplicant not keeping up");
        }
        return;
    }
    let was_empty = {
        let mut rx = RX.lock().unwrap();
        let Some(q) = rx.as_mut() else { return };
        let was_empty = q.is_empty();
        crate::stats::bump(&crate::stats::RX_PUSHED);
        crate::stats::rx_frame(frame.len());
        if was_empty {
            crate::stats::queue_filled();
        }
        if !q.push(frame) && q.dropped() % 1000 == 1 {
            log::warn!("receive queue full: {} frames dropped so far", q.dropped());
        }
        was_empty
    };
    // Wake the main loop once per batch; it drains the whole queue
    if was_empty && !RX_WAKE_PENDING.swap(true, Ordering::AcqRel) {
        if let Some(mut w) = RX_WAKE.get() {
            let _ = w.write(&[1]);
            crate::stats::bump(&crate::stats::WAKES);
        }
    }
}

#[no_mangle]
pub extern "C" fn kpi_plat_net_carrier(_n: *mut c_void, up: c_int) {
    log::info!("link {}", if up != 0 { "up" } else { "down" });
}

pub fn fmt_mac(mac: &[u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}
