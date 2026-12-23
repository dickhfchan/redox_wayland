//! The text protocol of the `wifi` scheme, which a Wi-Fi daemon serves and
//! a settings program uses. Three files:
//!
//! - `ctl` (write): one command a write. `scan`, `leave`, `off` (the radio, until
//!   `on` or a `join`), `on`, or `join` followed by the lines of a wifi.conf
//!   (`ssid=`, and `psk=` unless the network is open).
//! - `status` (read): `key=value` lines, see [`Status`].
//! - `networks` (read): the last scan, one access point a line:
//!   `rssi <tab> channel <tab> 0|1 (secured) <tab> bssid <tab> ssid`.
//!
//! This file uses only std and its own items, so a client can take it as a
//! module of its own (cosmic-settings does) and both ends share one parser.

/// The scheme's name: its files are /scheme/wifi/ctl and so on
pub const SCHEME: &str = "wifi";

const SSID_MAX: usize = 32;
const PSK_MIN: usize = 8;
const PSK_MAX: usize = 63;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Scan,
    Join { ssid: String, psk: Option<String> },
    Leave,
    /// The radio on again, without joining
    On,
    /// Leaves the network and switches the radio off
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError {
    Empty,
    UnknownVerb,
    BadLine,
    BadSsid,
    BadPsk,
}

impl Command {
    pub fn parse(text: &str) -> Result<Self, CommandError> {
        let mut lines = text.lines().map(|l| l.trim_end_matches('\r'));
        let verb = lines.next().map(str::trim).filter(|v| !v.is_empty());
        match verb.ok_or(CommandError::Empty)? {
            "scan" => Ok(Self::Scan),
            "leave" => Ok(Self::Leave),
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            "join" => {
                let (mut ssid, mut psk) = (None, None);
                for line in lines.filter(|l| !l.is_empty()) {
                    match line.split_once('=') {
                        Some(("ssid", value)) => ssid = Some(value.to_string()),
                        Some(("psk", value)) => psk = Some(value.to_string()),
                        _ => return Err(CommandError::BadLine),
                    }
                }
                let ssid = ssid.filter(|s| valid_ssid(s)).ok_or(CommandError::BadSsid)?;
                if psk.as_deref().is_some_and(|p| !valid_psk(p)) {
                    return Err(CommandError::BadPsk);
                }
                Ok(Self::Join { ssid, psk })
            }
            _ => Err(CommandError::UnknownVerb),
        }
    }

    /// The text to write to `ctl`
    pub fn to_text(&self) -> String {
        match self {
            Self::Scan => "scan\n".into(),
            Self::Leave => "leave\n".into(),
            Self::On => "on\n".into(),
            Self::Off => "off\n".into(),
            Self::Join { ssid, psk } => format!("join\n{}", conf_text(ssid, psk.as_deref())),
        }
    }
}

/// The wifi.conf of a network (also the body of a `join`)
pub fn conf_text(ssid: &str, psk: Option<&str>) -> String {
    match psk {
        Some(psk) => format!("ssid={ssid}\npsk={psk}\n"),
        None => format!("ssid={ssid}\n"),
    }
}

/// An SSID that a `join` line can carry: 1 to 32 bytes, no line break
pub fn valid_ssid(ssid: &str) -> bool {
    !ssid.is_empty() && ssid.len() <= SSID_MAX && !ssid.contains(['\n', '\r'])
}

/// A WPA passphrase: 8 to 63 characters, no line break
pub fn valid_psk(psk: &str) -> bool {
    (PSK_MIN..=PSK_MAX).contains(&psk.len()) && !psk.contains(['\n', '\r'])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// No network chosen
    #[default]
    Idle,
    /// Associating or in the key handshake; keeps trying until `leave`
    Joining,
    Connected,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Joining => "joining",
            Self::Connected => "connected",
        }
    }
}

/// What `status` reads
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// The network being joined or joined; empty when idle
    pub ssid: String,
    /// The access point, as aa:bb:cc:dd:ee:ff; empty unless connected
    pub bssid: String,
    /// Signal in dBm; 0 unless connected
    pub rssi: i32,
    /// Why the last attempt to join failed; empty if none did
    pub error: String,
    /// A scan is running
    pub scanning: bool,
    /// Counts finished scans, so a reader sees when `networks` is new
    pub scans: u64,
    /// Wi-Fi is switched off
    pub off: bool,
}

impl Status {
    pub fn to_text(&self) -> String {
        format!(
            "state={}\nssid={}\nbssid={}\nrssi={}\nerror={}\nscanning={}\nscans={}\noff={}\n",
            self.state.name(),
            self.ssid,
            self.bssid,
            self.rssi,
            self.error.replace(['\n', '\r'], " "),
            u8::from(self.scanning),
            self.scans,
            u8::from(self.off)
        )
    }

    /// Lines it does not know are skipped, so a newer daemon can add some.
    /// None if there is no valid `state` line.
    pub fn parse(text: &str) -> Option<Self> {
        let mut status = Self::default();
        let mut state = None;
        for line in text.lines() {
            let Some((key, value)) = line.trim_end_matches('\r').split_once('=') else { continue };
            match key {
                "state" => {
                    state = Some(match value {
                        "idle" => State::Idle,
                        "joining" => State::Joining,
                        "connected" => State::Connected,
                        _ => return None,
                    })
                }
                "ssid" => status.ssid = value.to_string(),
                "bssid" => status.bssid = value.to_string(),
                "rssi" => status.rssi = value.parse().unwrap_or(0),
                "error" => status.error = value.to_string(),
                "scanning" => status.scanning = value == "1",
                "scans" => status.scans = value.parse().unwrap_or(0),
                "off" => status.off = value == "1",
                _ => {}
            }
        }
        status.state = state?;
        Some(status)
    }
}

/// An access point of the last scan
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    pub bssid: String,
    pub rssi: i32,
    pub channel: u32,
    pub secure: bool,
}

/// `networks` as text. An SSID with a tab or line break in it is left out:
/// it could not be told from the separators, nor joined by name.
pub fn networks_to_text(networks: &[Network]) -> String {
    let mut text = String::new();
    for n in networks.iter().filter(|n| !n.ssid.contains(['\t', '\n', '\r'])) {
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            n.rssi,
            n.channel,
            u8::from(n.secure),
            n.bssid,
            n.ssid
        ));
    }
    text
}

/// Lines that are not an access point are skipped
pub fn parse_networks(text: &str) -> Vec<Network> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.trim_end_matches('\r').splitn(5, '\t');
            let rssi = fields.next()?.parse().ok()?;
            let channel = fields.next()?.parse().ok()?;
            let secure = match fields.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            let bssid = fields.next()?.to_string();
            let ssid = fields.next()?.to_string();
            Some(Network { ssid, bssid, rssi, channel, secure })
        })
        .collect()
}

/// The networks to offer: one entry a name (its strongest access point),
/// strongest first, without hidden (unnamed) ones
pub fn choices(networks: &[Network]) -> Vec<Network> {
    let mut best: Vec<Network> = Vec::new();
    for n in networks.iter().filter(|n| valid_ssid(&n.ssid)) {
        match best.iter_mut().find(|b| b.ssid == n.ssid) {
            Some(b) if b.rssi >= n.rssi => {}
            Some(b) => *b = n.clone(),
            None => best.push(n.clone()),
        }
    }
    best.sort_by(|a, b| b.rssi.cmp(&a.rssi).then_with(|| a.ssid.cmp(&b.ssid)));
    best
}

/// Signal strength as 0 (none) to 4 bars
pub fn bars(rssi: i32) -> u8 {
    match rssi {
        r if r >= -55 => 4,
        r if r >= -67 => 3,
        r if r >= -78 => 2,
        r if r >= -89 => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(ssid: &str, rssi: i32, secure: bool) -> Network {
        Network { ssid: ssid.into(), bssid: "aa:bb:cc:dd:ee:ff".into(), rssi, channel: 36, secure }
    }

    #[test]
    fn commands_round_trip() {
        let join = Command::Join { ssid: "Home Network".into(), psk: Some("correct horse".into()) };
        let open = Command::Join { ssid: "cafe = free".into(), psk: None };
        for cmd in [Command::Scan, Command::Leave, Command::On, Command::Off, join, open] {
            assert_eq!(Command::parse(&cmd.to_text()), Ok(cmd));
        }
        assert_eq!(Command::parse("scan"), Ok(Command::Scan));
        assert_eq!(
            Command::parse("join\r\nssid=a\r\n"),
            Ok(Command::Join { ssid: "a".into(), psk: None })
        );
    }

    #[test]
    fn bad_commands_are_refused() {
        assert_eq!(Command::parse(""), Err(CommandError::Empty));
        assert_eq!(Command::parse("\n"), Err(CommandError::Empty));
        assert_eq!(Command::parse("reboot"), Err(CommandError::UnknownVerb));
        assert_eq!(Command::parse("join"), Err(CommandError::BadSsid));
        assert_eq!(Command::parse("join\nssid="), Err(CommandError::BadSsid));
        assert_eq!(Command::parse(&format!("join\nssid={}", "x".repeat(33))), Err(CommandError::BadSsid));
        assert_eq!(Command::parse("join\nssid=a\npsk=short"), Err(CommandError::BadPsk));
        assert_eq!(Command::parse(&format!("join\nssid=a\npsk={}", "p".repeat(64))), Err(CommandError::BadPsk));
        assert_eq!(Command::parse("join\nssid=a\nchannel=6"), Err(CommandError::BadLine));
        assert_eq!(Command::parse("join\nssid"), Err(CommandError::BadLine));
    }

    #[test]
    fn a_value_cannot_add_a_line() {
        assert!(!valid_ssid("a\npsk=12345678"));
        assert!(!valid_psk("12345678\nssid=b"));
        assert!(valid_ssid(&"x".repeat(32)) && valid_psk(&"p".repeat(63)));
    }

    #[test]
    fn status_round_trips() {
        let status = Status {
            state: State::Connected,
            ssid: "Home = Network".into(),
            bssid: "78:57:73:bf:39:1c".into(),
            rssi: -61,
            error: String::new(),
            scanning: true,
            scans: 3,
            off: true,
        };
        assert_eq!(Status::parse(&status.to_text()), Some(status));
        assert_eq!(Status::parse(&Status::default().to_text()), Some(Status::default()));
    }

    #[test]
    fn status_tolerates_new_lines_but_needs_a_state() {
        let parsed = Status::parse("state=joining\nssid=a\nfuture=1\nnoise\nerror=no keys\n").unwrap();
        assert_eq!((parsed.state, parsed.ssid.as_str(), parsed.error.as_str()), (State::Joining, "a", "no keys"));
        assert_eq!(Status::parse("ssid=a\n"), None);
        assert_eq!(Status::parse("state=flying\n"), None);
        assert_eq!(Status::parse(""), None);
    }

    #[test]
    fn an_error_stays_on_its_line() {
        let status = Status { error: "one\ntwo".into(), ..Status::default() };
        assert_eq!(Status::parse(&status.to_text()).unwrap().error, "one two");
    }

    #[test]
    fn networks_round_trip() {
        let list = vec![net("Home Network", -60, true), net("", -70, false), net("cafe", -80, false)];
        assert_eq!(parse_networks(&networks_to_text(&list)), list);
        // An SSID that would break the line format is left out
        let text = networks_to_text(&[net("a\tb", -50, true), net("ok", -51, true)]);
        assert_eq!(parse_networks(&text), vec![net("ok", -51, true)]);
        assert_eq!(parse_networks("garbage\n-60\t36\t2\tx\ty\n\n"), vec![]);
    }

    #[test]
    fn choices_keep_the_strongest_of_a_name() {
        let list = [
            net("mesh", -80, true),
            net("", -40, false),
            net("far", -90, false),
            net("mesh", -55, true),
            net("mesh", -70, true),
        ];
        let got = choices(&list);
        assert_eq!(got.iter().map(|n| (n.ssid.as_str(), n.rssi)).collect::<Vec<_>>(), [("mesh", -55), ("far", -90)]);
    }

    #[test]
    fn bars_follow_the_signal() {
        assert_eq!([-40, -55, -56, -67, -70, -85, -89, -95].map(bars), [4, 4, 3, 3, 2, 1, 1, 0]);
    }
}
