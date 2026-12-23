//! wl-kpid: the Broadcom wl Wi-Fi driver (BCM4360 and relatives) as a Redox
//! driver daemon. wl's Linux glue and Broadcom's binary core run unchanged
//! on linux-kpi, a small Linux kernel-API layer (C); this crate supplies
//! linux-kpi's Redox backend (plat.rs) and serves the network.* scheme.
use std::io::Read;
use std::os::fd::AsRawFd;

use driver_network::NetworkScheme;
use event::{user_data, EventQueue};
use pcid_interface::irq_helpers::{pci_try_allocate_interrupt_vector, InterruptMethod};
use pcid_interface::PciFunctionHandle;

mod adapter;
mod ctl;
mod ffi;
mod plat;
mod stats;
mod supplicant;
mod wifi;

fn main() {
    pcid_interface::pci_daemon(daemon);
}

fn read_wifi_conf() -> Option<wl_kpid_logic::wificonf::WifiConf> {
    let text = std::fs::read_to_string(wifi::CONF_PATH).ok()?;
    match wl_kpid_logic::wificonf::parse(&text) {
        Ok(conf) => Some(conf),
        Err(err) => {
            log::error!("{}: {err:?}", wifi::CONF_PATH);
            None
        }
    }
}

fn daemon(daemon: daemon::Daemon, mut pcid_handle: PciFunctionHandle) -> ! {
    let mut name = pcid_handle.config().func.name();
    name.push_str("_wl");
    common::setup_logging("net", "pci", &name, common::output_level(), common::file_level());
    log::info!(" + Broadcom wl {}", pcid_handle.config().func.display());

    // pcid takes MSI-X, then MSI, then the INTx pin (the "IRQ" in the line
    // above is the pin's line, printed either way): say which one it was
    let Some((vector, method)) = pci_try_allocate_interrupt_vector(&mut pcid_handle, "wl-kpid") else {
        log::error!("no interrupt: the device has neither MSI nor an INTx line");
        std::process::exit(1);
    };
    match method {
        InterruptMethod::Msi => log::info!("interrupts: MSI"),
        InterruptMethod::Intx => log::info!("interrupts: INTx (no MSI capability); the line may be shared"),
    }
    let irq = vector.irq_handle().try_clone().expect("wl-kpid: IRQ handle");
    let mut rx_wake = plat::init(pcid_handle, irq);
    let conf = read_wifi_conf();
    let off = std::path::Path::new(wifi::OFF_PATH).exists();
    let eapol = plat::eapol_frames();
    let rand = std::fs::File::open("/scheme/rand")
        .map_err(|err| log::error!("/scheme/rand: {err}"))
        .ok();

    // module_init: wl probes the device and registers its interface
    // SAFETY: called once, before any other linux-kpi entry point
    let ret = unsafe { ffi::kpi_driver_start() };
    let Some((netdev, mac)) = plat::netdev().filter(|_| ret == 0) else {
        log::error!("wl did not attach (module_init returned {ret})");
        std::process::exit(1);
    };

    let mut scheme = NetworkScheme::new(
        move || adapter::WlAdapter::new(netdev, mac),
        daemon,
        format!("network.{name}"),
    );
    // SAFETY: netdev is the interface wl registered
    if unsafe { ffi::kpi_net_open(netdev) } != 0 {
        log::error!("opening the interface failed");
    }
    stats::spawn();
    // The `wifi` scheme for settings programs; its commands go to the wifi thread
    let shared = ctl::SharedRef::default();
    let (commands_tx, commands) = std::sync::mpsc::channel();
    ctl::spawn(shared.clone(), commands_tx);
    wifi::spawn(wifi::Setup { netdev, mac, conf, off, eapol, rand, commands, shared });

    user_data! {
        enum Source {
            Rx,
            Scheme,
        }
    }
    let events = EventQueue::<Source>::new().expect("wl-kpid: event queue");
    events
        .subscribe(rx_wake.as_raw_fd() as usize, Source::Rx, event::EventFlags::READ)
        .expect("wl-kpid: subscribe to RX");
    events
        .subscribe(scheme.event_handle().raw(), Source::Scheme, event::EventFlags::READ)
        .expect("wl-kpid: subscribe to scheme");

    libredox::call::setrens(0, 0).expect("wl-kpid: failed to enter null namespace");
    scheme.tick().expect("wl-kpid: scheme");

    for event in events.map(|e| e.expect("wl-kpid: event")) {
        if let Source::Rx = event.user_data {
            let mut drain = [0u8; 64];
            let _ = rx_wake.read(&mut drain);
            stats::bump(&stats::RX_EVENTS);
            plat::rx_woken();
        }
        scheme.tick().expect("wl-kpid: scheme");
    }
    // The IRQ vector stays allocated for the daemon's life
    drop(vector);
    unreachable!()
}
