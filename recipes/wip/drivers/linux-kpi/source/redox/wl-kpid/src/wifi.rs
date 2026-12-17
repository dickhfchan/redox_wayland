//! Wi-Fi bring-up on its own thread (the main thread serves the network
//! scheme): scan and log what is in range, then join the configured
//! network and keep it joined. For WPA2-PSK networks this thread also runs
//! the key handshakes (supplicant.rs), during association and after.
use std::ffi::{c_void, CString};
use std::fs::File;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use wl_kpid_logic::wificonf::WifiConf;
use wl_kpid_logic::wpa::crypto;

use crate::ffi::{self, KpiWlBss, KpiWlStatus};
use crate::plat::fmt_mac;
use crate::supplicant::Session;

pub const CONF_PATH: &str = "/etc/wl-kpid/wifi.conf";
const SCAN_WAIT: Duration = Duration::from_secs(4);
const MAX_BSS: usize = 64;
const ASSOC_POLL: Duration = Duration::from_secs(1);
const ASSOC_TIMEOUT_POLLS: u32 = 30;
const MONITOR_INTERVAL: Duration = Duration::from_secs(10);

/// What the bring-up thread needs, gathered on the main thread before it
/// enters the null namespace
pub struct Setup {
    pub netdev: *mut c_void,
    pub mac: [u8; 6],
    pub conf: Option<WifiConf>,
    /// Received EAPOL frames (plat::eapol_frames)
    pub eapol: Receiver<Vec<u8>>,
    /// /scheme/rand for handshake nonces; None if it could not be opened
    pub rand: Option<File>,
}

// SAFETY: netdev is wl's registered net_device; wl serializes its ioctls
// and transmits with its own lock, so another thread may use it
unsafe impl Send for Setup {}

pub fn spawn(setup: Setup) {
    std::thread::Builder::new()
        .name("wifi".into())
        .spawn(move || run(setup))
        .expect("wl-kpid: wifi thread");
}

/// The network to keep joined, and its handshake state if it has a passphrase
struct Link {
    netdev: *mut c_void,
    ssid: CString,
    session: Option<Session>,
    eapol: Receiver<Vec<u8>>,
}

fn run(setup: Setup) {
    // SAFETY (all ffi calls in this file): netdev is wl's registered net_device
    if unsafe { ffi::kpi_wl_up(setup.netdev) } != 0 {
        log::error!("wl up failed");
    }
    scan(setup.netdev);
    let Some(conf) = setup.conf else {
        log::info!("no {CONF_PATH}: not joining a network");
        return;
    };
    let Ok(ssid) = CString::new(conf.ssid.as_bytes()) else { return };
    let session = match (&conf.psk, setup.rand) {
        (None, _) => None,
        (Some(psk), Some(rand)) => {
            let pmk = crypto::pmk(psk, conf.ssid.as_bytes());
            Some(Session::new(setup.netdev, setup.mac, pmk, rand))
        }
        (Some(_), None) => {
            log::error!("no random source: cannot join a WPA2 network");
            return;
        }
    };
    let mut link = Link { netdev: setup.netdev, ssid, session, eapol: setup.eapol };
    loop {
        if join(&mut link, &conf.ssid) {
            monitor(&mut link);
        }
        pump(&mut link, MONITOR_INTERVAL);
    }
}

fn scan(netdev: *mut c_void) {
    if unsafe { ffi::kpi_wl_scan(netdev) } != 0 {
        log::warn!("scan request failed");
        return;
    }
    wl_kpid_logic::pacing::sleep(SCAN_WAIT);
    let mut found = vec![KpiWlBss::default(); MAX_BSS];
    let n = unsafe { ffi::kpi_wl_scan_results(netdev, found.as_mut_ptr(), MAX_BSS as i32) };
    if n < 0 {
        log::warn!("scan results: error {n}");
        return;
    }
    log::info!("scan: {n} networks");
    for b in &found[..n as usize] {
        log::info!(
            "  {} ch {:3} {:4} dBm {} \"{}\"",
            fmt_mac(&b.bssid),
            b.channel,
            b.rssi,
            if b.secure != 0 { "secured" } else { "open   " },
            ffi::ssid_str(&b.ssid)
        );
    }
}

/// Starts association and waits until the link is up (and keyed, for
/// WPA2); true on success
fn join(link: &mut Link, name: &str) -> bool {
    while link.eapol.try_recv().is_ok() {} // frames of an earlier association
    let ret = match link.session.as_mut() {
        Some(session) => {
            session.reset();
            unsafe { ffi::kpi_wl_connect_wpa2_psk(link.netdev, link.ssid.as_ptr()) }
        }
        None => unsafe { ffi::kpi_wl_connect_open(link.netdev, link.ssid.as_ptr()) },
    };
    if ret != 0 {
        log::error!("joining \"{name}\": error {ret}");
        return false;
    }
    log::info!("joining \"{name}\"");
    for _ in 0..ASSOC_TIMEOUT_POLLS {
        pump(link, ASSOC_POLL);
        let st = status(link.netdev);
        let keyed = link.session.as_ref().is_none_or(Session::is_keyed);
        if st.associated != 0 && keyed {
            log::info!("joined \"{}\" via {} at {} dBm", ffi::ssid_str(&st.ssid), fmt_mac(&st.bssid), st.rssi);
            // Power save makes the AP hold frames until the radio wakes at a
            // beacon: ~100 ms round trips and drops. Stay awake, as a desktop on
            // mains power can
            // SAFETY: netdev is wl's registered device
            let pm = unsafe { ffi::kpi_wl_set_power_save(link.netdev, 0) };
            if pm != 0 {
                log::warn!("power save still on: WLC_SET_PM error {pm}");
            }
            return true;
        }
    }
    let st = status(link.netdev);
    let state = match (st.associated != 0, link.session.as_ref().is_some_and(Session::is_keyed)) {
        (false, _) => "not associated".to_string(),
        (true, false) => format!("associated to {}, no keys", fmt_mac(&st.bssid)),
        (true, true) => "keyed".to_string(),
    };
    log::warn!("\"{name}\": not joined after {ASSOC_TIMEOUT_POLLS} s ({state}); retrying");
    false
}

fn monitor(link: &mut Link) {
    loop {
        pump(link, MONITOR_INTERVAL);
        let st = status(link.netdev);
        if st.associated == 0 {
            log::warn!("connection lost; rejoining");
            return;
        }
        if link.session.as_ref().is_some_and(|s| !s.is_keyed()) {
            log::warn!("associated without keys (roam or failed handshake); rejoining");
            return;
        }
        log::debug!("link ok, {} dBm", st.rssi);
    }
}

/// Handles the EAPOL frames that arrive within `wait` (key handshakes run
/// during association and, for group rekeys, at any time after)
fn pump(link: &mut Link, wait: Duration) {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match link.eapol.recv_timeout(left) {
            Ok(frame) => match link.session.as_mut() {
                Some(session) => session.on_frame(&frame),
                None => log::debug!("EAPOL frame on an open network ignored"),
            },
            Err(RecvTimeoutError::Timeout) => return,
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(left);
                return;
            }
        }
    }
}

fn status(netdev: *mut c_void) -> KpiWlStatus {
    let mut st = KpiWlStatus::default();
    unsafe { ffi::kpi_wl_status(netdev, &mut st) };
    st
}
