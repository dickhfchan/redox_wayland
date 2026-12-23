//! The settings side of the `wifi` scheme (wifictl.rs): what the Wi-Fi page
//! of COSMIC Settings and the panel's network applet both do. Reads the
//! daemon's state, sends it commands, and keeps the files it reads at boot:
//!
//! - `wifi.conf`: the network it joins
//! - `wifi.conf.new`: a network being joined for the first time. It becomes
//!   wifi.conf once it is connected, so a mistyped password never replaces a
//!   network that works.
//! - `wifi.off`: there if Wi-Fi was switched off
//!
//! Like wifictl.rs it uses only std, and the recipes of both programs copy it.
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use super::wifictl::{self, Command, Network, State, Status};

const CONF_DIR: &str = "/etc/wl-kpid";
const ADDRESS_PATH: &str = "/scheme/netcfg/ifaces/eth0/addr/list";

/// Where the daemon's files are
#[derive(Clone, Debug)]
pub struct Files {
    scheme: PathBuf,
    conf: PathBuf,
    address: PathBuf,
}

/// What a program shows, read in one go. Holds no password.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// None: there is no `wifi` scheme (no adapter, or its daemon is not running)
    pub status: Option<Status>,
    /// The networks to offer, strongest first
    pub networks: Vec<Network>,
    /// The saved network, which is joined at boot
    pub known: Option<String>,
    /// The machine's address (a.b.c.d/n), empty if it has none
    pub address: String,
}

impl Snapshot {
    pub fn is_on(&self) -> bool {
        self.status.as_ref().is_some_and(|s| !s.off)
    }

    pub fn is_connected(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.state == State::Connected)
    }

    /// The network being joined or joined
    pub fn current(&self) -> Option<&str> {
        self.status.as_ref().filter(|s| s.state != State::Idle).map(|s| s.ssid.as_str())
    }

    /// The names to list as known: the current network, then the saved one
    pub fn known_names(&self) -> Vec<&str> {
        let current = self.current();
        let saved = self.known.as_deref().filter(|k| Some(*k) != current);
        current.into_iter().chain(saved).collect()
    }

    /// The other networks in range
    pub fn visible(&self) -> impl Iterator<Item = &Network> {
        let known = self.known_names();
        self.networks.iter().filter(move |n| !known.contains(&n.ssid.as_str()))
    }

    pub fn network(&self, ssid: &str) -> Option<&Network> {
        self.networks.iter().find(|n| n.ssid == ssid)
    }

    /// The icon for the panel
    pub fn icon(&self) -> &'static str {
        match &self.status {
            None if !self.address.is_empty() => "network-wired-symbolic",
            None => "network-wireless-disabled-symbolic",
            Some(s) if s.off => "network-wireless-disabled-symbolic",
            Some(s) => match s.state {
                State::Idle => "network-wireless-disconnected-symbolic",
                State::Joining => "network-wireless-acquiring-symbolic",
                State::Connected => signal_icon(s.rssi),
            },
        }
    }
}

/// The icon for a signal strength in dBm
pub fn signal_icon(rssi: i32) -> &'static str {
    match wifictl::bars(rssi) {
        0 | 1 => "network-wireless-signal-weak-symbolic",
        2 => "network-wireless-signal-ok-symbolic",
        3 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}

impl Files {
    /// The scheme's files. `REDOX_WIFI_DIR` names a directory of plain files
    /// instead, for trying a program without an adapter.
    pub fn new() -> Self {
        match std::env::var_os("REDOX_WIFI_DIR") {
            Some(dir) => Self::under(Path::new(&dir)),
            None => Self {
                scheme: PathBuf::from(format!("/scheme/{}", wifictl::SCHEME)),
                conf: CONF_DIR.into(),
                address: ADDRESS_PATH.into(),
            },
        }
    }

    /// Everything in one directory of plain files
    pub fn under(dir: &Path) -> Self {
        Self { scheme: dir.into(), conf: dir.into(), address: dir.join("address") }
    }

    fn saved_path(&self) -> PathBuf {
        self.conf.join("wifi.conf")
    }

    fn new_path(&self) -> PathBuf {
        self.conf.join("wifi.conf.new")
    }

    fn off_path(&self) -> PathBuf {
        self.conf.join("wifi.off")
    }

    /// Reads the daemon's state, and saves a new network that has connected
    pub fn snapshot(&self) -> Snapshot {
        let status = fs::read_to_string(self.scheme.join("status")).ok().and_then(|t| Status::parse(&t));
        let networks = match &status {
            Some(s) if !s.off => fs::read_to_string(self.scheme.join("networks"))
                .map(|text| wifictl::choices(&wifictl::parse_networks(&text)))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if let Some(s) = status.as_ref().filter(|s| s.state == State::Connected) {
            if read_conf(&self.new_path()).is_some_and(|(ssid, _)| ssid == s.ssid) {
                // Tried again at the next look if it fails
                let _ = fs::rename(self.new_path(), self.saved_path());
            }
        }
        Snapshot {
            status,
            networks,
            known: read_conf(&self.saved_path()).map(|(ssid, _)| ssid),
            address: fs::read_to_string(&self.address).map(|t| address(&t)).unwrap_or_default(),
        }
    }

    pub fn scan(&self) -> Result<(), String> {
        self.send(&Command::Scan)
    }

    /// Joins a network, to be saved once it is connected
    pub fn join(&self, ssid: &str, psk: Option<&str>) -> Result<(), String> {
        let saved = write_private(&self.new_path(), &wifictl::conf_text(ssid, psk));
        self.send(&Command::Join { ssid: ssid.into(), psk: psk.map(Into::into) })?;
        saved.map_err(|why| format!("Joining, but the network cannot be saved: {why}"))
    }

    /// Joins the saved network
    pub fn join_known(&self) -> Result<(), String> {
        let (ssid, psk) = read_conf(&self.saved_path()).ok_or("The saved network cannot be read.")?;
        remove(&self.new_path())?;
        self.send(&Command::Join { ssid, psk })
    }

    /// Leaves the network. A saved one stays saved.
    pub fn disconnect(&self) -> Result<(), String> {
        self.send(&Command::Leave)?;
        remove(&self.new_path())
    }

    /// Forgets the network with this name, leaving it first if it is joined
    pub fn forget(&self, ssid: &str) -> Result<(), String> {
        // Even if the daemon does not answer, the password goes
        let left = match self.snapshot().current() {
            Some(current) if current == ssid => self.send(&Command::Leave),
            _ => Ok(()),
        };
        for path in [self.saved_path(), self.new_path()] {
            if read_conf(&path).is_some_and(|(saved, _)| saved == ssid) {
                remove(&path)?;
            }
        }
        left
    }

    /// Switches Wi-Fi on or off, and keeps it so after a restart
    pub fn set_enabled(&self, on: bool) -> Result<(), String> {
        if !on {
            self.send(&Command::Off)?;
            remove(&self.new_path())?;
            return write_private(&self.off_path(), "")
                .map_err(|why| format!("Wi-Fi is off, but will be on again after a restart: {why}"));
        }
        self.send(&Command::On)?;
        remove(&self.off_path())?;
        match read_conf(&self.saved_path()) {
            Some((ssid, psk)) => self.send(&Command::Join { ssid, psk }),
            None => Ok(()),
        }
    }

    fn send(&self, command: &Command) -> Result<(), String> {
        let path = self.scheme.join("ctl");
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|mut ctl| ctl.write_all(command.to_text().as_bytes()))
            .map_err(|why| format!("{}: {why}", path.display()))
    }
}

impl Default for Files {
    fn default() -> Self {
        Self::new()
    }
}

/// Asks the network for an address. Fails while another dhcpd holds the port.
pub fn run_dhcpd() -> bool {
    use std::process::{Command, Stdio};
    Command::new("dhcpd")
        .arg("-v")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// dhcpd runs after a join; it fails while another dhcpd holds the port
const DHCP_TRIES: u32 = 6;

/// When to ask the network for an address: once it is joined, if the machine
/// has none or has the one of the network before
#[derive(Clone, Debug, Default)]
pub struct Lease {
    /// The network the address is from, as far as known
    network: Option<String>,
    asking: Option<String>,
    tries: u32,
}

impl Lease {
    /// Whether to run dhcpd now; `done` must follow
    pub fn wanted(&mut self, snapshot: &Snapshot) -> bool {
        let Some(current) = snapshot.current().filter(|_| snapshot.is_connected()) else {
            self.tries = 0;
            return false;
        };
        if self.asking.is_some() {
            return false;
        }
        if !snapshot.address.is_empty() && self.network.as_deref().is_none_or(|n| n == current) {
            self.network = Some(current.into());
            self.tries = 0;
            return false;
        }
        if self.tries >= DHCP_TRIES {
            return false;
        }
        self.tries += 1;
        self.asking = Some(current.into());
        true
    }

    pub fn done(&mut self, ok: bool) {
        let asked = self.asking.take();
        if ok {
            self.network = asked;
        }
    }
}

/// The a.b.c.d/n line; netcfg reads "Not configured" until DHCP has set one
fn address(text: &str) -> String {
    text.lines()
        .find(|l| l.starts_with(|c: char| c.is_ascii_digit()) && l.contains('/'))
        .unwrap_or_default()
        .to_string()
}

/// The network of a wifi.conf (name, password); None without a valid one
fn read_conf(path: &Path) -> Option<(String, Option<String>)> {
    let text = fs::read_to_string(path).ok()?;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_start)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    // The body of a `join` is a wifi.conf
    match Command::parse(&format!("join\n{}", lines.join("\n"))) {
        Ok(Command::Join { ssid, psk }) => Some((ssid, psk)),
        _ => None,
    }
}

/// Writes a file only its owner can read (it may hold a password)
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // An older file would keep its mode
    match fs::remove_file(path) {
        Err(why) if why.kind() != ErrorKind::NotFound => return Err(why),
        _ => {}
    }
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(text.as_bytes())
}

fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(why) if why.kind() != ErrorKind::NotFound => Err(format!("{}: {why}", path.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A directory of plain files, removed at the end
    struct Fake(PathBuf);
    impl Fake {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("wificlient-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("ctl"), "").unwrap();
            Self(dir)
        }
        fn files(&self) -> Files {
            Files::under(&self.0)
        }
        fn put(&self, name: &str, text: &str) {
            fs::write(self.0.join(name), text).unwrap();
        }
        fn get(&self, name: &str) -> Option<String> {
            fs::read_to_string(self.0.join(name)).ok()
        }
        fn status(&self, state: State, ssid: &str) {
            self.put("status", &Status { state, ssid: ssid.into(), rssi: -60, ..Status::default() }.to_text());
        }
        /// The last command (a plain ctl file keeps what an earlier, longer one left)
        fn sent(&self) -> Option<Command> {
            let text = self.get("ctl")?;
            self.put("ctl", "");
            Command::parse(&text).ok()
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn no_scheme_is_no_status() {
        let fake = Fake::new("none");
        let s = fake.files().snapshot();
        assert_eq!((s.status.is_none(), s.is_on(), s.icon()), (true, false, "network-wireless-disabled-symbolic"));
        fake.put("address", "Not configured\n");
        assert_eq!(fake.files().snapshot().address, "");
        fake.put("address", "10.0.2.15/24\n");
        assert_eq!(fake.files().snapshot().icon(), "network-wired-symbolic");
    }

    #[test]
    fn a_new_network_is_saved_only_once_connected() {
        let fake = Fake::new("save");
        fake.put("wifi.conf", "ssid=old\npsk=password-old\n");
        fake.files().join("new", Some("password-new")).unwrap();
        assert_eq!(fake.sent(), Some(Command::Join { ssid: "new".into(), psk: Some("password-new".into()) }));
        fake.status(State::Joining, "new");
        assert_eq!(fake.files().snapshot().known.as_deref(), Some("old"));
        fake.status(State::Connected, "new");
        assert_eq!(fake.files().snapshot().known.as_deref(), Some("new"));
        assert_eq!(fake.get("wifi.conf").as_deref(), Some("ssid=new\npsk=password-new\n"));
        assert_eq!(fake.get("wifi.conf.new"), None);
        let mode = fs::metadata(fake.0.join("wifi.conf")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn another_connected_network_does_not_save_the_new_one() {
        let fake = Fake::new("other");
        fake.files().join("new", None).unwrap();
        fake.status(State::Connected, "old");
        assert_eq!(fake.files().snapshot().known, None);
        assert!(fake.get("wifi.conf.new").is_some());
    }

    #[test]
    fn disconnect_keeps_and_forget_removes_the_network() {
        let fake = Fake::new("forget");
        fake.put("wifi.conf", "# mine\nssid=home\npsk=password\n");
        fake.status(State::Connected, "home");
        fake.files().disconnect().unwrap();
        assert_eq!(fake.sent(), Some(Command::Leave));
        assert_eq!(fake.files().snapshot().known.as_deref(), Some("home"));
        fake.files().join_known().unwrap();
        assert_eq!(fake.sent(), Some(Command::Join { ssid: "home".into(), psk: Some("password".into()) }));
        fake.files().forget("home").unwrap();
        assert_eq!((fake.sent(), fake.get("wifi.conf")), (Some(Command::Leave), None));
        assert!(fake.files().join_known().is_err());
    }

    #[test]
    fn forgetting_the_saved_network_does_not_leave_another() {
        let fake = Fake::new("forget-other");
        fake.put("wifi.conf", "ssid=home\n");
        fake.status(State::Connected, "cafe");
        fake.files().forget("home").unwrap();
        assert_eq!((fake.sent(), fake.get("wifi.conf")), (None, None));
    }

    #[test]
    fn off_is_remembered_and_on_rejoins() {
        let fake = Fake::new("off");
        fake.put("wifi.conf", "ssid=home\n");
        fake.files().set_enabled(false).unwrap();
        assert_eq!(fake.sent(), Some(Command::Off));
        assert!(fake.get("wifi.off").is_some() && fake.get("wifi.conf").is_some());
        fake.put("status", "state=idle\noff=1\n");
        fake.put("networks", "-60\t1\t0\tx\tcafe\n");
        let s = fake.files().snapshot();
        assert_eq!((s.is_on(), s.networks.len(), s.icon()), (false, 0, "network-wireless-disabled-symbolic"));
        fake.files().set_enabled(true).unwrap();
        assert_eq!(fake.get("wifi.off"), None);
        // One write a command on the scheme; the plain file shows the last
        assert_eq!(fake.sent(), Some(Command::Join { ssid: "home".into(), psk: None }));
    }

    #[test]
    fn known_and_visible_do_not_overlap() {
        let fake = Fake::new("lists");
        fake.put("wifi.conf", "ssid=home\n");
        fake.put("networks", "-50\t1\t1\tx\thome\n-60\t1\t1\tx\tcafe\n-70\t1\t0\tx\tpark\n");
        fake.status(State::Joining, "cafe");
        let s = fake.files().snapshot();
        assert_eq!(s.known_names(), ["cafe", "home"]);
        assert_eq!(s.visible().map(|n| n.ssid.as_str()).collect::<Vec<_>>(), ["park"]);
        fake.status(State::Connected, "home");
        assert_eq!(fake.files().snapshot().known_names(), ["home"]);
    }

    #[test]
    fn a_missing_daemon_is_an_error_but_forget_still_forgets() {
        let fake = Fake::new("gone");
        fs::remove_file(fake.0.join("ctl")).unwrap();
        fake.put("wifi.conf", "ssid=home\n");
        fake.status(State::Connected, "home");
        assert!(fake.files().scan().is_err());
        assert!(fake.files().forget("home").is_err());
        assert_eq!(fake.get("wifi.conf"), None);
    }

    #[test]
    fn an_address_is_asked_for_once_a_network_is_joined() {
        let snap = |state, ssid: &str, address: &str| Snapshot {
            status: Some(Status { state, ssid: ssid.into(), ..Status::default() }),
            address: address.into(),
            ..Snapshot::default()
        };
        let mut lease = Lease::default();
        assert!(!lease.wanted(&snap(State::Joining, "a", "")));
        assert!(lease.wanted(&snap(State::Connected, "a", "")));
        assert!(!lease.wanted(&snap(State::Connected, "a", ""))); // one at a time
        lease.done(true);
        assert!(!lease.wanted(&snap(State::Connected, "a", "10.0.0.2/24")));
        // Another network: the old address is no use
        assert!(lease.wanted(&snap(State::Connected, "b", "10.0.0.2/24")));
        lease.done(false);
        for _ in 1..DHCP_TRIES {
            assert!(lease.wanted(&snap(State::Connected, "b", "10.0.0.2/24")));
            lease.done(false);
        }
        assert!(!lease.wanted(&snap(State::Connected, "b", "10.0.0.2/24"))); // gives up
        assert!(!lease.wanted(&snap(State::Joining, "b", "")));
        assert!(lease.wanted(&snap(State::Connected, "b", ""))); // until it is joined again
    }

    #[test]
    fn an_address_from_boot_is_kept() {
        let status = Some(Status { state: State::Connected, ssid: "a".into(), ..Status::default() });
        let mut lease = Lease::default();
        assert!(!lease.wanted(&Snapshot { status, address: "10.0.0.2/24".into(), ..Snapshot::default() }));
    }

    #[test]
    fn the_icon_follows_the_state() {
        let icon = |state, rssi| {
            let status = Some(Status { state, rssi, ..Status::default() });
            Snapshot { status, ..Snapshot::default() }.icon()
        };
        assert_eq!(icon(State::Idle, 0), "network-wireless-disconnected-symbolic");
        assert_eq!(icon(State::Joining, 0), "network-wireless-acquiring-symbolic");
        assert_eq!(icon(State::Connected, -50), "network-wireless-signal-excellent-symbolic");
        assert_eq!(icon(State::Connected, -60), "network-wireless-signal-good-symbolic");
        assert_eq!(icon(State::Connected, -75), "network-wireless-signal-ok-symbolic");
        assert_eq!(icon(State::Connected, -88), "network-wireless-signal-weak-symbolic");
    }
}
