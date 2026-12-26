// SPDX-License-Identifier: GPL-3.0-only

//! VPN on Redox: its switch, the server (Cloudflare WARP, or one of the account's), whether it works
//! and from where the traffic leaves, and "China direct". Upstream's page (networking/vpn) talks to NetworkManager; this
//! one uses the files of warpd (its main.rs describes them).

use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};

use cosmic::iced::Length;
use cosmic::widget::{self, settings};
use cosmic::{Apply, Element, Task};
use cosmic_settings_page::{self as page, Section, section};
use slotmap::SlotMap;

const SWITCH: &str = "/run/warpd/switch";
const STATUS: &str = "/run/warpd/status";
/// `warp`, `auto` or the name of a server
const SERVER: &str = "/etc/warpd/server";
/// The names of the account's servers; not there without an account
const SERVERS: &str = "/run/warpd/servers";
const AUTOMATIC: &str = "Automatic (the quickest)";
const WARP: &str = "Cloudflare WARP";
const CHINA_DIRECT: &str = "/etc/warpd/china-direct";
const REFRESH: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub enum Message {
    /// Time to read the state again (of the visit with this number)
    Tick(u64),
    Switch(bool),
    ChinaDirect(bool),
    /// The number of a server in the list
    Server(usize),
}

impl From<Message> for crate::pages::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::VpnRedox(message)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Status {
    state: String,
    detail: String,
    server: String,
    since: u64,
    warp: String,
    ip: String,
    colo: String,
    country: String,
}

#[derive(Default)]
pub struct Page {
    entity: page::Entity,
    /// `None`: warpd is not running
    status: Option<Status>,
    switched_on: bool,
    china_direct: bool,
    /// What can be chosen, and what is. Empty: only WARP
    servers: Vec<String>,
    server: Option<usize>,
    duration: String,
    visit: u64,
    loaded: bool,
    error: Option<String>,
}

impl page::AutoBind<crate::pages::Message> for Page {}

impl page::Page<crate::pages::Message> for Page {
    fn set_id(&mut self, entity: page::Entity) {
        self.entity = entity;
    }

    fn info(&self) -> page::Info {
        page::Info::new("vpn", "network-vpn-symbolic")
            .title(fl!("vpn"))
            .description("Cloudflare WARP, vpn07")
    }

    fn content(
        &self,
        sections: &mut SlotMap<section::Entity, Section<crate::pages::Message>>,
    ) -> Option<page::Content> {
        Some(vec![sections.insert(
            Section::default().view::<Page>(move |_binder, page, _section| {
                page.view().map(crate::pages::Message::VpnRedox)
            }),
        )])
    }

    fn on_enter(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        self.error = None;
        cosmic::task::message(crate::pages::Message::VpnRedox(Message::Tick(self.visit)))
    }

    fn on_leave(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        Task::none()
    }
}

impl Page {
    pub fn update(&mut self, message: Message) -> Task<crate::pages::Message> {
        match message {
            Message::Tick(visit) if visit == self.visit => {
                self.load();
                return cosmic::task::future(async move {
                    tokio::time::sleep(REFRESH).await;
                    crate::pages::Message::VpnRedox(Message::Tick(visit))
                });
            }
            Message::Tick(_) => {}
            Message::Switch(on) => self.write("The VPN could not be switched", SWITCH, on_off(on)),
            Message::ChinaDirect(on) => self.write("China direct could not be switched", CHINA_DIRECT, on_off(on)),
            Message::Server(number) => {
                let name = match number {
                    0 => "auto",
                    1 => "warp",
                    _ => self.servers.get(number).map_or("auto", String::as_str),
                };
                self.write("The server could not be chosen", SERVER, &format!("{name}\n"));
            }
        }
        Task::none()
    }

    fn write(&mut self, what: &str, path: &str, text: &str) {
        self.error = replace(path, text)
            .err()
            .map(|why| format!("{what}: {why}"));
        self.load();
    }

    fn load(&mut self) {
        self.loaded = true;
        self.status = fs::read_to_string(STATUS).ok().map(|text| parse(&text));
        self.switched_on = word(SWITCH).as_deref() == Some("on");
        self.china_direct = word(CHINA_DIRECT).as_deref() != Some("off");
        let names = fs::read_to_string(SERVERS).unwrap_or_default();
        self.servers.clear();
        if !names.is_empty() {
            self.servers.extend([AUTOMATIC, WARP].map(String::from));
            self.servers.extend(names.lines().map(String::from));
        }
        self.server = match word(SERVER).as_deref() {
            None | Some("" | "auto") => Some(0),
            Some("warp") => Some(1),
            Some(name) => self.servers.iter().position(|server| server == name),
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        let since = self.status.as_ref().map_or(now, |status| status.since);
        self.duration = duration(now.saturating_sub(since));
    }

    fn view(&self) -> Element<'_, Message> {
        let Some(status) = &self.status else {
            let text = if self.loaded { "The VPN service (warpd) is not running." } else { "" };
            return widget::text::body(text)
                .apply(widget::container)
                .center_x(Length::Fill)
                .into();
        };
        let state = match status.state.as_str() {
            "on" if status.warp.is_empty() => "Connected, checking the tunnel…",
            "on" => "Connected",
            "connecting" => "Connecting…",
            _ if self.switched_on => "Connecting…",
            _ => "Off",
        };
        let title = if self.servers.is_empty() { WARP } else { "" };
        let mut warp = settings::section().title(title).add(
            settings::item::builder("VPN")
                .description(state)
                .toggler(self.switched_on, Message::Switch),
        );
        if !self.servers.is_empty() {
            warp = warp.add(settings::item(
                "Server",
                widget::dropdown(&self.servers, self.server, Message::Server),
            ));
        }
        if status.state == "on" {
            if !status.server.is_empty() && !self.servers.is_empty() {
                warp = warp.add(settings::item("Connected to", widget::text::body(status.server.as_str())));
            }
            warp = warp.add(settings::item("Connected for", widget::text::body(self.duration.as_str())));
            if !status.warp.is_empty() {
                let details = [
                    ("Public address", &status.ip),
                    ("Nearest Cloudflare data center", &status.colo),
                    ("Location that sites see", &status.country),
                ];
                for (name, value) in details {
                    warp = warp.add(settings::item(name, widget::text::body(value.as_str())));
                }
            }
        }
        let china = settings::section().add(
            settings::item::builder("China direct")
                .description("Sites in China are reached without the VPN, everything else through it")
                .toggler(self.china_direct, Message::ChinaDirect),
        );
        let mut view = widget::column::with_capacity(4).spacing(cosmic::theme::spacing().space_l);
        if let Some(error) = &self.error {
            view = view.push(widget::warning(error.as_str()));
        }
        if !status.detail.is_empty() {
            view = view.push(widget::warning(status.detail.as_str()));
        }
        view.push(warp).push(china).into()
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on\n" } else { "off\n" }
}

fn word(path: &str) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

/// Whole or not at all: warpd reads it at any time
fn replace(path: &str, text: &str) -> io::Result<()> {
    let new = format!("{path}.new");
    fs::write(&new, text)?;
    fs::rename(new, path)
}

fn parse(text: &str) -> Status {
    let mut status = Status::default();
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        let value = value.to_string();
        match name {
            "state" => status.state = value,
            "detail" => status.detail = value,
            "server" => status.server = value,
            "since" => status.since = value.parse().unwrap_or(0),
            "warp" => status.warp = value,
            "ip" => status.ip = value,
            "colo" => status.colo = value,
            "loc" => status.country = value,
            _ => {}
        }
    }
    status
}

fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}
