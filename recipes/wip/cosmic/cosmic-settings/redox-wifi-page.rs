// SPDX-License-Identifier: GPL-3.0-only

//! Wi-Fi on Redox: the page of the `wifi` scheme, which the Wi-Fi daemon
//! (wl-kpid) serves. Upstream's page talks to NetworkManager, which Redox
//! does not have. This one lists the networks of the daemon's last scan,
//! joins one (with its password), and leaves it. The network is written to
//! the daemon's wifi.conf too, so it is joined again at the next boot.
//!
//! The protocol (wifictl.rs) is the daemon's own file, copied in by the recipe.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use cosmic::iced::{Alignment, Length};
use cosmic::widget::space::horizontal;
use cosmic::widget::{self, settings};
use cosmic::{Apply, Element, Task};
use cosmic_settings_page::{self as page, Section, section};
use slotmap::SlotMap;

use super::wifictl::{self, Command, Network, State, Status};

/// How often the page reads the daemon's state while it is open
const REFRESH: Duration = Duration::from_secs(2);
/// dhcpd runs after a join; it fails while another dhcpd holds the port
const DHCP_TRIES: u32 = 6;
const ADDRESS_PATH: &str = "/scheme/netcfg/ifaces/eth0/addr/list";

/// The scheme's files. `REDOX_WIFI_DIR` names a directory of plain files
/// instead, for trying the page without an adapter.
fn dir() -> PathBuf {
    match std::env::var_os("REDOX_WIFI_DIR") {
        Some(dir) => dir.into(),
        None => PathBuf::from(format!("/scheme/{}", wifictl::SCHEME)),
    }
}

/// The daemon's wifi.conf: the network it joins at boot
fn conf_path() -> PathBuf {
    match std::env::var_os("REDOX_WIFI_DIR") {
        Some(dir) => PathBuf::from(dir).join("wifi.conf"),
        None => PathBuf::from("/etc/wl-kpid/wifi.conf"),
    }
}

/// What the page shows, read in one go
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// None: there is no `wifi` scheme (no adapter, or its daemon is not running)
    status: Option<Status>,
    networks: Vec<Network>,
    /// The machine's address (a.b.c.d/n), empty if it has none
    address: String,
}

fn snapshot() -> Snapshot {
    let status = std::fs::read_to_string(dir().join("status"))
        .ok()
        .and_then(|text| Status::parse(&text));
    let networks = match &status {
        Some(_) => std::fs::read_to_string(dir().join("networks"))
            .map(|text| wifictl::choices(&wifictl::parse_networks(&text)))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    // "Not configured" until DHCP has set an address
    let address = std::fs::read_to_string(ADDRESS_PATH)
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.starts_with(|c: char| c.is_ascii_digit()) && l.contains('/'))
                .map(str::to_string)
        })
        .unwrap_or_default();
    Snapshot {
        status,
        networks,
        address,
    }
}

fn send(command: &Command) -> Result<(), String> {
    let path = dir().join("ctl");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|mut ctl| ctl.write_all(command.to_text().as_bytes()))
        .map_err(|why| format!("{}: {why}", path.display()))
}

#[derive(Clone, Debug)]
pub enum Message {
    /// Time to read the daemon's state again (of the visit with this number)
    Tick(u64),
    Loaded(Snapshot),
    Scan,
    /// Join this network, asking for its password first if it has one
    Select(String),
    Password(String),
    TogglePassword,
    /// Join the selected network with the password typed
    Join,
    Cancel,
    Leave,
    DhcpDone(bool),
}

impl From<Message> for crate::pages::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::WifiRedox(message)
    }
}

#[derive(Default)]
pub struct Page {
    entity: page::Entity,
    snapshot: Snapshot,
    /// Counts visits, so the refresh loop of an earlier visit ends
    visit: u64,
    /// The network whose password is being typed
    selected: Option<String>,
    password: String,
    password_hidden: bool,
    /// What went wrong with the last action
    error: Option<String>,
    dhcp_running: bool,
    dhcp_tries: u32,
}

impl page::AutoBind<crate::pages::Message> for Page {}

impl page::Page<crate::pages::Message> for Page {
    fn set_id(&mut self, entity: page::Entity) {
        self.entity = entity;
    }

    fn info(&self) -> page::Info {
        // An icon the image has (the Pop theme lacks preferences-wireless-symbolic)
        page::Info::new("wifi", "network-wireless-signal-good-symbolic")
            .title(fl!("wifi"))
            .description(fl!("xdg-entry-wireless-comment"))
    }

    fn content(
        &self,
        sections: &mut SlotMap<section::Entity, Section<crate::pages::Message>>,
    ) -> Option<page::Content> {
        Some(vec![sections.insert(view())])
    }

    fn on_enter(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        self.password_hidden = true;
        cosmic::task::message(crate::pages::Message::WifiRedox(Message::Tick(self.visit)))
    }

    fn on_leave(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        self.selected = None;
        self.password.clear();
        Task::none()
    }
}

fn load() -> Task<crate::pages::Message> {
    cosmic::task::future(async move {
        let snapshot = tokio::task::spawn_blocking(snapshot)
            .await
            .unwrap_or_default();
        crate::pages::Message::WifiRedox(Message::Loaded(snapshot))
    })
}

impl Page {
    pub fn update(&mut self, message: Message) -> Task<crate::pages::Message> {
        match message {
            Message::Tick(visit) if visit == self.visit => {
                let again = cosmic::task::future(async move {
                    tokio::time::sleep(REFRESH).await;
                    crate::pages::Message::WifiRedox(Message::Tick(visit))
                });
                return Task::batch([load(), again]);
            }
            Message::Tick(_) => {}
            Message::Loaded(snapshot) => {
                self.snapshot = snapshot;
                return self.dhcp_if_needed();
            }
            Message::Scan => {
                self.error = send(&Command::Scan).err();
                return load();
            }
            Message::Select(ssid) => {
                let secure = self
                    .snapshot
                    .networks
                    .iter()
                    .any(|n| n.ssid == ssid && n.secure);
                if secure {
                    self.selected = Some(ssid);
                    self.password.clear();
                    self.password_hidden = true;
                    self.error = None;
                } else {
                    return self.join(ssid, None);
                }
            }
            Message::Password(password) => self.password = password,
            Message::TogglePassword => self.password_hidden = !self.password_hidden,
            Message::Join => {
                let Some(ssid) = self.selected.clone() else {
                    return Task::none();
                };
                if !wifictl::valid_psk(&self.password) {
                    self.error = Some("A Wi-Fi password has 8 to 63 characters.".into());
                    return Task::none();
                }
                let password = std::mem::take(&mut self.password);
                return self.join(ssid, Some(password));
            }
            Message::Cancel => {
                self.selected = None;
                self.password.clear();
                self.error = None;
            }
            Message::Leave => {
                self.error = send(&Command::Leave).err();
                // Not joined again at the next boot either
                match std::fs::remove_file(conf_path()) {
                    Err(why) if why.kind() != std::io::ErrorKind::NotFound => {
                        self.error = Some(format!("{}: {why}", conf_path().display()));
                    }
                    _ => {}
                }
                return load();
            }
            Message::DhcpDone(ok) => {
                self.dhcp_running = false;
                if ok {
                    return load();
                }
            }
        }
        Task::none()
    }

    fn join(&mut self, ssid: String, psk: Option<String>) -> Task<crate::pages::Message> {
        self.selected = None;
        self.dhcp_tries = 0;
        let conf = conf_path();
        let saved = conf
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&conf, wifictl::conf_text(&ssid, psk.as_deref())));
        let sent = send(&Command::Join { ssid, psk });
        self.error = match (sent, saved) {
            (Err(why), _) => Some(why),
            (Ok(()), Err(why)) => Some(format!(
                "Joining, but the network is not saved for the next boot ({}: {why})",
                conf.display()
            )),
            (Ok(()), Ok(())) => None,
        };
        load()
    }

    /// Once the network is joined the machine needs an address: runs dhcpd
    /// until there is one (a few times: an earlier dhcpd may hold the port)
    fn dhcp_if_needed(&mut self) -> Task<crate::pages::Message> {
        let connected = self
            .snapshot
            .status
            .as_ref()
            .is_some_and(|s| s.state == State::Connected);
        if !connected {
            self.dhcp_tries = 0;
            return Task::none();
        }
        if !self.snapshot.address.is_empty() || self.dhcp_running || self.dhcp_tries >= DHCP_TRIES {
            return Task::none();
        }
        self.dhcp_running = true;
        self.dhcp_tries += 1;
        cosmic::task::future(async move {
            let ok = tokio::task::spawn_blocking(|| {
                std::process::Command::new("dhcpd")
                    .arg("-v")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            })
            .await
            .unwrap_or(false);
            if !ok {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            crate::pages::Message::WifiRedox(Message::DhcpDone(ok))
        })
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let Some(status) = &self.snapshot.status else {
            return settings::section()
                .title(fl!("wifi"))
                .add(widget::text::body(
                    "No Wi-Fi adapter: its driver is not running (there is no wifi scheme).",
                ))
                .into();
        };

        let mut current = settings::section().title(fl!("wifi"));
        current = current.add(match status.state {
            State::Idle => settings::item_row(vec![widget::text::body("Not connected").into()]),
            State::Joining => settings::item_row(vec![
                label(
                    format!("{} {}", fl!("connecting"), status.ssid),
                    status.error.clone(),
                ),
                horizontal().into(),
                widget::button::standard(fl!("cancel"))
                    .on_press(Message::Leave)
                    .into(),
            ]),
            State::Connected => settings::item_row(vec![
                label(
                    status.ssid.clone(),
                    format!(
                        "{} · {} · {}",
                        fl!("connected"),
                        signal(status.rssi),
                        if self.snapshot.address.is_empty() {
                            "getting an address…"
                        } else {
                            self.snapshot.address.as_str()
                        }
                    ),
                ),
                horizontal().into(),
                widget::button::standard(fl!("disconnect"))
                    .on_press(Message::Leave)
                    .into(),
            ]),
        });
        if let Some(error) = &self.error {
            current = current.add(widget::text::body(error.as_str()));
        }

        let mut networks = settings::section().title(fl!("visible-networks"));
        for network in &self.snapshot.networks {
            let ours = status.state != State::Idle && status.ssid == network.ssid;
            let about = format!(
                "{} · {}",
                signal(network.rssi),
                if network.secure { "Secured" } else { "Open" }
            );
            let control: Element<'_, Message> = if ours {
                widget::text::body(match status.state {
                    State::Connected => fl!("connected"),
                    _ => fl!("connecting"),
                })
                .into()
            } else {
                widget::button::standard(fl!("connect"))
                    .on_press(Message::Select(network.ssid.clone()))
                    .into()
            };
            networks = networks.add(settings::item_row(vec![
                label(network.ssid.clone(), about),
                horizontal().into(),
                control,
            ]));
            if self.selected.as_deref() == Some(network.ssid.as_str()) {
                networks = networks.add(self.password_row());
            }
        }
        if self.snapshot.networks.is_empty() {
            networks = networks.add(widget::text::body(if status.scanning {
                "Scanning…"
            } else {
                "No networks found"
            }));
        }
        let scan = widget::button::standard(if status.scanning {
            "Scanning…"
        } else {
            "Scan again"
        })
        .on_press_maybe((!status.scanning).then_some(Message::Scan));

        widget::column::with_capacity(3)
            .spacing(spacing.space_m)
            .push(current)
            .push(networks)
            .push(widget::container(scan).align_x(Alignment::End).width(Length::Fill))
            .into()
    }

    fn password_row(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let input = widget::text_input::secure_input(
            fl!("password"),
            self.password.as_str(),
            Some(Message::TogglePassword),
            self.password_hidden,
        )
        .on_input(Message::Password)
        .on_submit(|_| Message::Join);
        widget::row::with_capacity(3)
            .spacing(spacing.space_xs)
            .align_y(Alignment::Center)
            .push(input)
            .push(widget::button::suggested(fl!("connect")).on_press(Message::Join))
            .push(widget::button::standard(fl!("cancel")).on_press(Message::Cancel))
            .apply(|row| settings::item_row(vec![row.into()]))
            .into()
    }
}

/// A name with a line of detail under it
fn label<'a>(title: String, detail: String) -> Element<'a, Message> {
    let mut column = widget::column::with_capacity(2).push(widget::text::body(title));
    if !detail.is_empty() {
        column = column.push(widget::text::caption(detail));
    }
    column.into()
}

fn signal(rssi: i32) -> String {
    let bars = usize::from(wifictl::bars(rssi));
    format!("{}{} {rssi} dBm", "●".repeat(bars), "○".repeat(4 - bars))
}

fn view() -> Section<crate::pages::Message> {
    Section::default().view::<Page>(move |_binder, page, _section| {
        page.view().map(crate::pages::Message::WifiRedox)
    })
}
