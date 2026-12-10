//! A Redox network driver daemon that runs a Linux network driver through
//! linuxkpi (the C runtime in runtime/lkpi.c).
//!
//! pcid-spawner starts it for a PCI function the driver supports. It probes
//! the Linux driver, opens its network device and serves it as
//! `network.<pci name>_<driver>` (driver-network), the same way Redox's own
//! network drivers do. Everything runs on this thread: IRQs, the driver's
//! timers and work, and socket operations, one at a time.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void, CStr};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::ptr;

use common::dma::Dma;
use common::MemoryType;
use driver_network::{NetworkAdapter, NetworkScheme};
use event::{user_data, EventQueue};
use pcid_interface::{PciBar, PciFunctionHandle};
use syscall::TimeSpec;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct LkpiPciBar {
    start: u64,
    size: u64,
    is_io: u32,
    is_64: u32,
}

#[repr(C)]
#[derive(Default)]
struct LkpiPciInfo {
    vendor: u16,
    device: u16,
    subsystem_vendor: u16,
    subsystem_device: u16,
    revision: u8,
    bus: u8,
    slot: u8,
    func: u8,
    class: u32,
    irq: u32,
    bars: [LkpiPciBar; 6],
}

extern "C" {
    fn lkpi_pci_probe(info: *const LkpiPciInfo) -> i32;
    fn lkpi_net_open() -> i32;
    fn lkpi_net_mac(mac: *mut u8);
    fn lkpi_net_xmit(frame: *const u8, len: usize) -> i32;
    fn lkpi_irq() -> bool;
    fn lkpi_run();
    fn lkpi_next_deadline_ns() -> u64;
}

/// What the C side calls back into
struct Host {
    pcid: PciFunctionHandle,
    dma: HashMap<usize, Dma<[u8]>>,
    rx: VecDeque<Vec<u8>>,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> R {
    HOST.with(|h| f(h.borrow_mut().as_mut().expect("lkpi: host not set up")))
}

#[no_mangle]
extern "C" fn lkpi_host_dma_alloc(size: usize, phys: *mut u64) -> *mut c_void {
    let dma = match Dma::<[u8]>::zeroed_slice(size) {
        Ok(d) => unsafe { d.assume_init() },
        Err(err) => {
            log::error!("DMA allocation of {size} bytes failed: {err}");
            return ptr::null_mut();
        }
    };
    let virt = dma.as_ptr() as *mut c_void;
    unsafe { *phys = dma.physical() as u64 };
    with_host(|h| h.dma.insert(virt as usize, dma));
    virt
}

#[no_mangle]
extern "C" fn lkpi_host_dma_free(virt: *mut c_void, _size: usize) {
    if with_host(|h| h.dma.remove(&(virt as usize))).is_none() {
        log::error!("freeing unknown DMA memory {virt:p}");
    }
}

#[no_mangle]
extern "C" fn lkpi_host_map_bar(bar: i32) -> *mut c_void {
    with_host(|h| {
        let Some(PciBar::Memory32 { .. } | PciBar::Memory64 { .. }) =
            h.pcid.config().func.bars.get(bar as usize).copied()
        else {
            return ptr::null_mut();
        };
        unsafe { h.pcid.map_bar(bar as u8, MemoryType::Uncacheable) }
            .ptr
            .as_ptr()
            .cast()
    })
}

#[no_mangle]
extern "C" fn lkpi_host_config_read(offset: u16) -> u32 {
    with_host(|h| unsafe { h.pcid.read_config(offset) })
}

#[no_mangle]
extern "C" fn lkpi_host_config_write(offset: u16, value: u32) {
    with_host(|h| unsafe { h.pcid.write_config(offset, value) })
}

/// Monotonic time, the clock /scheme/time/CLOCK_MONOTONIC alarms use
#[no_mangle]
extern "C" fn lkpi_host_now_ns() -> u64 {
    let ts = libredox::call::clock_gettime(libredox::flag::CLOCK_MONOTONIC)
        .expect("lkpi: clock_gettime");
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[no_mangle]
extern "C" fn lkpi_host_sleep_ns(ns: u64) {
    std::thread::sleep(std::time::Duration::from_nanos(ns));
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
}

/// A whole file in a malloc'd buffer (the C side frees it), for firmware
#[no_mangle]
extern "C" fn lkpi_host_read_file(path: *const c_char, len: *mut usize) -> *mut c_void {
    let path = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    let data = match std::fs::read(&*path) {
        Ok(data) => data,
        Err(err) => {
            log::debug!("{path}: {err}");
            return ptr::null_mut();
        }
    };
    let buf = unsafe { malloc(data.len().max(1)) };
    if buf.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        ptr::copy_nonoverlapping(data.as_ptr(), buf.cast::<u8>(), data.len());
        *len = data.len();
    }
    log::info!("loaded {path} ({} bytes)", data.len());
    buf
}

#[no_mangle]
extern "C" fn lkpi_host_log(level: i32, msg: *const c_char) {
    let msg = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    match level {
        0..=3 => log::error!("{msg}"),
        4 => log::warn!("{msg}"),
        5 | 6 => log::info!("{msg}"),
        _ => log::debug!("{msg}"),
    }
}

#[no_mangle]
extern "C" fn lkpi_host_abort(msg: *const c_char) -> ! {
    let msg = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    log::error!("{msg}");
    std::process::abort();
}

#[no_mangle]
extern "C" fn lkpi_host_rx(frame: *const u8, len: usize) {
    let frame = unsafe { std::slice::from_raw_parts(frame, len) }.to_vec();
    with_host(|h| {
        // Drop the oldest frames if nobody reads them
        if h.rx.len() >= 1024 {
            h.rx.pop_front();
        }
        h.rx.push_back(frame);
    });
}

/// The Linux network device, as driver-network sees it
struct LinuxNetDevice {
    mac: [u8; 6],
}

impl NetworkAdapter for LinuxNetDevice {
    fn mac_address(&mut self) -> [u8; 6] {
        self.mac
    }

    fn available_for_read(&mut self) -> usize {
        with_host(|h| h.rx.len())
    }

    fn read_packet(&mut self, buf: &mut [u8]) -> syscall::Result<Option<usize>> {
        Ok(with_host(|h| h.rx.pop_front()).map(|frame| {
            let n = frame.len().min(buf.len());
            buf[..n].copy_from_slice(&frame[..n]);
            n
        }))
    }

    fn write_packet(&mut self, buf: &[u8]) -> syscall::Result<usize> {
        let err = unsafe { lkpi_net_xmit(buf.as_ptr(), buf.len()) };
        if err < 0 {
            log::debug!("transmit of {} bytes dropped: {err}", buf.len());
        }
        // No back pressure in driver-network: a dropped frame is still "written"
        Ok(buf.len())
    }
}

fn pci_info(pcid: &mut PciFunctionHandle) -> LkpiPciInfo {
    let config = pcid.config();
    let func = &config.func;
    let id = &func.full_device_id;
    let subsys = unsafe { pcid.read_config(0x2c) };
    let mut info = LkpiPciInfo {
        vendor: id.vendor_id,
        device: id.device_id,
        subsystem_vendor: subsys as u16,
        subsystem_device: (subsys >> 16) as u16,
        revision: id.revision,
        bus: func.addr.bus(),
        slot: func.addr.device(),
        func: func.addr.function(),
        class: (id.class as u32) << 16 | (id.subclass as u32) << 8 | id.interface as u32,
        irq: func
            .legacy_interrupt_line
            .map(|l| l.irq as u32)
            .unwrap_or(0),
        ..Default::default()
    };
    for (i, bar) in func.bars.iter().enumerate() {
        info.bars[i] = match *bar {
            PciBar::None => LkpiPciBar::default(),
            PciBar::Memory32 { addr, size } => LkpiPciBar {
                start: addr as u64,
                size: size as u64,
                ..Default::default()
            },
            PciBar::Memory64 { addr, size } => LkpiPciBar {
                start: addr,
                size,
                is_64: 1,
                ..Default::default()
            },
            PciBar::Port(port) => LkpiPciBar {
                start: port as u64,
                // pcid does not report port BAR sizes; drivers use a few registers
                size: 0x40,
                is_io: 1,
                ..Default::default()
            },
        };
    }
    info
}

/// Arm the timer for when lkpi_run is next due. Every write to the time file
/// adds a timeout (it does not replace the last), so write only when the
/// deadline is earlier than the one already armed: `armed` is that one.
fn arm_timer(time_file: &mut File, armed: &mut Option<u64>) {
    let deadline = unsafe { lkpi_next_deadline_ns() };
    if deadline == 0 || armed.is_some_and(|a| a <= deadline) {
        return;
    }
    let ts = TimeSpec {
        tv_sec: (deadline / 1_000_000_000) as i64,
        tv_nsec: (deadline % 1_000_000_000) as i32,
    };
    match time_file.write(&ts) {
        Ok(_) => *armed = Some(deadline),
        Err(err) => log::error!("failed to arm timer: {err}"),
    }
}

fn main() {
    pcid_interface::pci_daemon(daemon);
}

fn daemon(daemon: daemon::Daemon, mut pcid: PciFunctionHandle) -> ! {
    let driver = env!("LKPI_DRIVER");
    let mut name = pcid.config().func.name();
    name.push('_');
    name.push_str(driver);

    common::setup_logging(
        "net",
        "pci",
        &name,
        common::output_level(),
        common::file_level(),
    );
    log::info!("Linux {driver} (linuxkpi) on {}", pcid.config().func.display());

    let info = pci_info(&mut pcid);
    if info.bars.iter().any(|b| b.is_io != 0) {
        common::acquire_port_io_rights().expect("failed to get I/O port rights");
    }
    let irq = pcid
        .config()
        .func
        .legacy_interrupt_line
        .expect("no legacy interrupt line");
    let mut irq_file = irq.irq_handle(&name);

    HOST.with(|h| {
        *h.borrow_mut() = Some(Host {
            pcid,
            dma: HashMap::new(),
            rx: VecDeque::new(),
        })
    });

    let err = unsafe { lkpi_pci_probe(&info) };
    if err != 0 {
        log::error!("probe failed: {err}");
        std::process::exit(1);
    }
    let err = unsafe { lkpi_net_open() };
    if err != 0 {
        log::error!("open failed: {err}");
        std::process::exit(1);
    }
    let mut mac = [0u8; 6];
    unsafe { lkpi_net_mac(mac.as_mut_ptr()) };
    log::info!(
        "MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    );

    let mut scheme = NetworkScheme::new(
        move || LinuxNetDevice { mac },
        daemon,
        format!("network.{name}"),
    );

    let mut time_file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/scheme/time/{}", syscall::CLOCK_MONOTONIC))
        .expect("failed to open /scheme/time");

    user_data! {
        enum Source {
            Irq,
            Scheme,
            Timer,
        }
    }

    let event_queue = EventQueue::<Source>::new().expect("failed to create event queue");
    event_queue
        .subscribe(irq_file.as_raw_fd() as usize, Source::Irq, event::EventFlags::READ)
        .expect("failed to subscribe to the IRQ");
    event_queue
        .subscribe(scheme.event_handle().raw(), Source::Scheme, event::EventFlags::READ)
        .expect("failed to subscribe to the scheme");
    event_queue
        .subscribe(time_file.as_raw_fd() as usize, Source::Timer, event::EventFlags::READ)
        .expect("failed to subscribe to the timer");

    // DMA memory is allocated through a memory scheme fd opened during the
    // probe (common::dma keeps it), so it still works in the null namespace.
    libredox::call::setrens(0, 0).expect("failed to enter the null namespace");

    let mut armed = None;
    unsafe { lkpi_run() };
    scheme.tick().expect("failed to handle scheme ops");
    arm_timer(&mut time_file, &mut armed);

    for event in event_queue.map(|e| e.expect("failed to get event")) {
        match event.user_data {
            Source::Irq => {
                let mut irq = [0; 8];
                irq_file.read(&mut irq).unwrap();
                // Acknowledge whether or not the driver claimed it, as Linux
                // ends every interrupt: unacknowledged, the line stays masked
                // and the device never interrupts again
                let handled = unsafe { lkpi_irq() };
                irq_file.write(&irq).unwrap();
                unsafe { lkpi_run() };
                if !handled {
                    log::trace!("IRQ not claimed by the driver");
                }
            }
            Source::Timer => {
                let mut ts = TimeSpec::default();
                let _ = time_file.read(&mut ts);
                let now = ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64;
                // The armed timeout has passed (later ones armed before it still fire,
                // harmlessly): the next deadline must be armed again
                if armed.is_some_and(|a| a <= now) {
                    armed = None;
                }
                unsafe { lkpi_run() };
            }
            Source::Scheme => {}
        }
        // Frames received or sent may have changed what sockets can do
        scheme.tick().expect("failed to handle scheme ops");
        unsafe { lkpi_run() };
        arm_timer(&mut time_file, &mut armed);
    }
    unreachable!()
}
