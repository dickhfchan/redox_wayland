//! Wi-Fi bring-up on its own thread (the main thread serves the network
//! scheme): scan, then join the chosen network and keep it joined. The
//! network comes from wifi.conf at start and from the `wifi` scheme's
//! commands after (ctl.rs); what this thread knows is kept in ctl::Shared
//! for that scheme's readers. For WPA2-PSK networks this thread also runs
//! the key handshakes (supplicant.rs), during association and after.
use std::ffi::{c_void, CString};
use std::fs::File;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use wl_kpid_logic::joinresult::{self, JoinResult};
use wl_kpid_logic::wificonf::WifiConf;
use wl_kpid_logic::wifictl::{Command, Network, State};
use wl_kpid_logic::wpa::crypto;

use crate::ctl::{self, Shared, SharedRef};
use crate::ffi::{self, KpiWlBss, KpiWlStatus};
use crate::plat::fmt_mac;
use crate::supplicant::Session;

pub const CONF_PATH: &str = "/etc/wl-kpid/wifi.conf";
/// There if Wi-Fi was switched off in the settings (wificlient.rs writes it)
pub const OFF_PATH: &str = "/etc/wl-kpid/wifi.off";
const SCAN_WAIT: Duration = Duration::from_secs(4);
const MAX_BSS: usize = 64;
const ASSOC_POLL: Duration = Duration::from_millis(250);
const ASSOC_TIMEOUT: Duration = Duration::from_secs(30);
/// The pause before the next attempt when wl says one failed (it says so
/// about 4 s in, and on the BCM4360 about every second attempt fails)
const RETRY_PAUSE: Duration = Duration::from_secs(1);
const MONITOR_INTERVAL: Duration = Duration::from_secs(10);
/// How long a wait goes on before it looks for a command
const COMMAND_POLL: Duration = Duration::from_millis(250);

/// What the bring-up thread needs, gathered on the main thread before it
/// enters the null namespace
pub struct Setup {
    pub netdev: *mut c_void,
    pub mac: [u8; 6],
    pub conf: Option<WifiConf>,
    /// Wi-Fi was switched off before the restart
    pub off: bool,
    /// Received EAPOL frames (plat::eapol_frames)
    pub eapol: Receiver<Vec<u8>>,
    /// /scheme/rand for handshake nonces; None if it could not be opened
    pub rand: Option<File>,
    /// Commands written to the `wifi` scheme
    pub commands: Receiver<Command>,
    pub shared: SharedRef,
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
struct Target {
    name: String,
    ssid: CString,
    session: Option<Session>,
    joined: bool,
}

struct Worker {
    netdev: *mut c_void,
    mac: [u8; 6],
    eapol: Receiver<Vec<u8>>,
    rand: Option<File>,
    commands: Receiver<Command>,
    shared: SharedRef,
    target: Option<Target>,
    /// A command that ended a wait, for the main loop
    pending: Option<Command>,
}

fn run(setup: Setup) {
    // SAFETY (all ffi calls in this file): netdev is wl's registered net_device
    if unsafe { ffi::kpi_wl_up(setup.netdev) } != 0 {
        log::error!("wl up failed");
    }
    let mut worker = Worker {
        netdev: setup.netdev,
        mac: setup.mac,
        eapol: setup.eapol,
        rand: setup.rand,
        commands: setup.commands,
        shared: setup.shared,
        target: None,
        pending: None,
    };
    if setup.off {
        worker.set_radio(false);
    } else {
        worker.scan();
    }
    match setup.conf {
        _ if setup.off => log::info!("Wi-Fi is switched off ({OFF_PATH})"),
        Some(conf) => worker.choose(conf.ssid, conf.psk),
        None => log::info!("no {CONF_PATH}: not joining a network until told to"),
    }
    loop {
        while let Some(command) = worker.pending.take().or_else(|| worker.commands.try_recv().ok()) {
            worker.handle(command);
        }
        match worker.target.as_ref().map(|t| t.joined) {
            None => {
                worker.pump(MONITOR_INTERVAL);
            }
            Some(false) => worker.join(),
            Some(true) => worker.monitor(),
        }
    }
}

impl Worker {
    fn update(&self, change: impl FnOnce(&mut Shared)) {
        change(&mut ctl::lock(&self.shared));
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Scan => self.scan(),
            Command::Leave => self.leave(),
            Command::Off => {
                self.leave();
                self.set_radio(false);
            }
            Command::On => {
                self.set_radio(true);
                self.scan();
            }
            Command::Join { ssid, psk } => {
                self.leave();
                self.set_radio(true);
                self.choose(ssid, psk);
            }
        }
    }

    fn is_off(&self) -> bool {
        ctl::lock(&self.shared).status.off
    }

    /// The radio switch; nothing to do if it is so already
    fn set_radio(&mut self, on: bool) {
        if self.is_off() != on {
            return;
        }
        let ret = unsafe { ffi::kpi_wl_set_radio(self.netdev, on.into()) };
        if on {
            // Harmless if wl brought the interface up with the radio
            unsafe { ffi::kpi_wl_up(self.netdev) };
        }
        if ret != 0 {
            // Off then still means no network and no scans
            log::warn!("radio {}: error {ret}", if on { "on" } else { "off" });
        } else {
            log::info!("radio {}", if on { "on" } else { "off" });
        }
        self.update(|s| {
            s.status.off = !on;
            if !on {
                s.networks.clear();
            }
        });
    }

    /// Makes `ssid` the network to join; the main loop then joins it
    fn choose(&mut self, ssid: String, psk: Option<String>) {
        self.update(|s| {
            s.status.state = State::Joining;
            s.status.ssid = ssid.clone();
            s.status.error.clear();
        });
        let fail = |worker: &Self, why: &str| {
            log::error!("\"{ssid}\": {why}");
            worker.update(|s| {
                s.status.state = State::Idle;
                s.status.error = why.to_string();
            });
        };
        let Ok(cssid) = CString::new(ssid.as_bytes()) else {
            return fail(self, "the name has a NUL byte");
        };
        let session = match (&psk, self.rand.as_ref().map(File::try_clone)) {
            (None, _) => None,
            (Some(psk), Some(Ok(rand))) => {
                let pmk = crypto::pmk(psk, ssid.as_bytes());
                Some(Session::new(self.netdev, self.mac, pmk, rand))
            }
            (Some(_), _) => return fail(self, "no random source: cannot join a network with a password"),
        };
        self.target = Some(Target { name: ssid, ssid: cssid, session, joined: false });
    }

    fn leave(&mut self) {
        if self.target.take().is_some() {
            let ret = unsafe { ffi::kpi_wl_disconnect(self.netdev) };
            if ret != 0 {
                log::warn!("disconnect: error {ret}");
            }
            log::info!("left the network");
        }
        self.update(|s| {
            s.status.state = State::Idle;
            s.status.ssid.clear();
            s.status.bssid.clear();
            s.status.rssi = 0;
            s.status.error.clear();
        });
    }

    fn scan(&mut self) {
        if self.is_off() {
            return;
        }
        if unsafe { ffi::kpi_wl_scan(self.netdev) } != 0 {
            log::warn!("scan request failed");
            return;
        }
        self.update(|s| s.status.scanning = true);
        wl_kpid_logic::pacing::sleep(SCAN_WAIT);
        let mut found = vec![KpiWlBss::default(); MAX_BSS];
        let n = unsafe { ffi::kpi_wl_scan_results(self.netdev, found.as_mut_ptr(), MAX_BSS as i32) };
        if n < 0 {
            log::warn!("scan results: error {n}");
            self.update(|s| s.status.scanning = false);
            return;
        }
        log::info!("scan: {n} networks");
        let mut networks = Vec::new();
        for b in found.iter().take(n as usize) {
            let network = Network {
                ssid: ffi::ssid_str(&b.ssid),
                bssid: fmt_mac(&b.bssid),
                rssi: b.rssi.into(),
                channel: b.channel.into(),
                secure: b.secure != 0,
            };
            log::info!(
                "  {} ch {:3} {:4} dBm {} \"{}\"",
                network.bssid,
                network.channel,
                network.rssi,
                if network.secure { "secured" } else { "open   " },
                network.ssid
            );
            networks.push(network);
        }
        self.update(|s| {
            s.networks = networks;
            s.status.scanning = false;
            s.status.scans += 1;
        });
    }

    /// One attempt to join the target: starts association and waits until
    /// the link is up (and keyed, for WPA2). A command ends it early. After
    /// a failed attempt it waits a while, so the main loop can just call it
    /// again.
    fn join(&mut self) {
        let Some(target) = self.target.as_mut() else { return };
        while self.eapol.try_recv().is_ok() {} // frames of an earlier association
        let name = target.name.clone();
        let ret = match target.session.as_mut() {
            Some(session) => {
                session.reset();
                unsafe { ffi::kpi_wl_connect_wpa2_psk(self.netdev, target.ssid.as_ptr()) }
            }
            None => unsafe { ffi::kpi_wl_connect_open(self.netdev, target.ssid.as_ptr()) },
        };
        if ret != 0 {
            log::error!("joining \"{name}\": error {ret}");
            self.update(|s| s.status.error = format!("the driver refused to join (error {ret})"));
            self.pump(MONITOR_INTERVAL);
            return;
        }
        log::info!("joining \"{name}\"");
        let started = Instant::now();
        while started.elapsed() < ASSOC_TIMEOUT {
            if self.pump(ASSOC_POLL) {
                return;
            }
            if let JoinResult::Failed(why) = joinresult::classify(unsafe { ffi::kpi_wl_join_result() }) {
                log::warn!("\"{name}\": {why}; trying again");
                self.update(|s| s.status.error = why.to_string());
                self.pump(RETRY_PAUSE);
                return;
            }
            let st = status(self.netdev);
            if st.associated != 0 && self.keyed() {
                log::info!("joined \"{}\" via {} at {} dBm", ffi::ssid_str(&st.ssid), fmt_mac(&st.bssid), st.rssi);
                // Power save makes the AP hold frames until the radio wakes at a
                // beacon: ~100 ms round trips and drops. Stay awake, as a desktop on
                // mains power can
                let pm = unsafe { ffi::kpi_wl_set_power_save(self.netdev, 0) };
                if pm != 0 {
                    log::warn!("power save still on: WLC_SET_PM error {pm}");
                }
                if let Some(target) = self.target.as_mut() {
                    target.joined = true;
                }
                self.update(|s| {
                    s.status.state = State::Connected;
                    s.status.bssid = fmt_mac(&st.bssid);
                    s.status.rssi = st.rssi;
                    s.status.error.clear();
                });
                return;
            }
        }
        let st = status(self.netdev);
        let why = if st.associated == 0 {
            "no answer from the network (out of range?)".to_string()
        } else {
            format!("associated to {} but no keys (wrong password?)", fmt_mac(&st.bssid))
        };
        log::warn!("\"{name}\": not joined after {} s: {why}; retrying", ASSOC_TIMEOUT.as_secs());
        self.update(|s| s.status.error = why);
        self.pump(MONITOR_INTERVAL);
    }

    /// One look at the joined network after a quiet interval
    fn monitor(&mut self) {
        if self.pump(MONITOR_INTERVAL) {
            return;
        }
        let st = status(self.netdev);
        let lost = if st.associated == 0 {
            Some("connection lost")
        } else if !self.keyed() {
            Some("associated without keys (roam or failed handshake)")
        } else {
            None
        };
        match lost {
            Some(why) => {
                log::warn!("{why}; rejoining");
                if let Some(target) = self.target.as_mut() {
                    target.joined = false;
                }
                self.update(|s| {
                    s.status.state = State::Joining;
                    s.status.bssid.clear();
                    s.status.rssi = 0;
                    s.status.error = why.to_string();
                });
            }
            None => {
                log::debug!("link ok, {} dBm", st.rssi);
                self.update(|s| s.status.rssi = st.rssi);
            }
        }
    }

    /// Whether the target needs no keys or has them
    fn keyed(&self) -> bool {
        self.target.as_ref().and_then(|t| t.session.as_ref()).is_none_or(Session::is_keyed)
    }

    /// Handles the EAPOL frames that arrive within `wait` (key handshakes
    /// run during association and, for group rekeys, at any time after).
    /// Ends early, with true, when a command has come.
    fn pump(&mut self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if self.pending.is_none() {
                self.pending = self.commands.try_recv().ok();
            }
            if self.pending.is_some() {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            match self.eapol.recv_timeout(left.min(COMMAND_POLL)) {
                Ok(frame) => match self.target.as_mut().and_then(|t| t.session.as_mut()) {
                    Some(session) => session.on_frame(&frame),
                    None => log::debug!("EAPOL frame without a handshake to run ignored"),
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(left.min(COMMAND_POLL)),
            }
        }
    }
}

fn status(netdev: *mut c_void) -> KpiWlStatus {
    let mut st = KpiWlStatus::default();
    unsafe { ffi::kpi_wl_status(netdev, &mut st) };
    st
}
