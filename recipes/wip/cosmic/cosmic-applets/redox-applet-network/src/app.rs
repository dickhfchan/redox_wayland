// SPDX-License-Identifier: GPL-3.0-only

//! The signal in the panel; its popup has the switch, the networks and a way
//! to Settings. As the one Wi-Fi program that always runs, it also asks for
//! an address when a network is joined and saves a new network once it works.

use std::time::{Duration, Instant};

use cosmic::app::{Core, Task};
use cosmic::applet::token::subscription::{
    TokenRequest, TokenUpdate, activation_token_subscription,
};
use cosmic::applet::{menu_button, padded_control};
use cosmic::cctk::sctk::reexports::calloop::channel;
use cosmic::cosmic_theme::Spacing;
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, column, container, divider, icon, row, text, text_input, toggler};
use cosmic::{Element, theme};

use crate::fl;
use crate::wificlient::{self, Files, Lease, Snapshot};
use crate::wifictl::{self, State};

/// How often the daemon's state is read with the popup open, and closed
const REFRESH_OPEN: Duration = Duration::from_secs(2);
const REFRESH_CLOSED: Duration = Duration::from_secs(5);
/// How often the daemon looks for networks while they are shown
const RESCAN: Duration = Duration::from_secs(30);
/// Before dhcpd is run again after a failure
const DHCP_PAUSE: Duration = Duration::from_secs(5);
const ICON_SIZE: u16 = 24;

pub fn run() -> cosmic::iced::Result {
    cosmic::applet::run::<NetworkApplet>(())
}

struct NetworkApplet {
    core: Core,
    popup: Option<window::Id>,
    token_tx: Option<channel::Sender<TokenRequest>>,
    files: Files,
    snapshot: Snapshot,
    show_visible: bool,
    scanned: Option<Instant>,
    entry: Option<PasswordEntry>,
    password_id: cosmic::widget::Id,
    error: Option<String>,
    lease: Lease,
}

/// The network whose password is being typed
struct PasswordEntry {
    ssid: String,
    password: String,
    hidden: bool,
}

#[derive(Clone, Debug)]
enum Message {
    Tick,
    Loaded(Snapshot),
    TogglePopup,
    CloseRequested(window::Id),
    Enable(bool),
    ToggleVisible,
    Connect(String),
    Password(String),
    TogglePassword,
    Join,
    CancelPassword,
    Disconnect,
    DhcpDone(bool),
    OpenSettings,
    Token(TokenUpdate),
}

impl cosmic::Application for NetworkApplet {
    type Message = Message;
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = ();
    const APP_ID: &'static str = "com.system76.CosmicAppletNetwork";

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        let applet = Self {
            core,
            popup: None,
            token_tx: None,
            files: Files::new(),
            snapshot: Snapshot::default(),
            show_visible: false,
            scanned: None,
            entry: None,
            password_id: cosmic::widget::Id::unique(),
            error: None,
            lease: Lease::default(),
        };
        (applet, cosmic::task::message(Message::Tick))
    }

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                let wait = if self.popup.is_some() {
                    REFRESH_OPEN
                } else {
                    REFRESH_CLOSED
                };
                let again = cosmic::task::future(async move {
                    tokio::time::sleep(wait).await;
                    Message::Tick
                });
                return Task::batch([self.load(), again]);
            }
            Message::Loaded(snapshot) => {
                self.snapshot = snapshot;
                self.scan_if_due();
                return self.dhcp_if_needed();
            }
            Message::TogglePopup => return self.toggle_popup(),
            Message::CloseRequested(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    self.entry = None;
                }
            }
            Message::Enable(on) => {
                self.entry = None;
                self.error = self.files.set_enabled(on).err();
                return self.load();
            }
            Message::ToggleVisible => {
                self.show_visible = !self.show_visible;
                self.entry = None;
                self.scan_if_due();
            }
            Message::Connect(ssid) => return self.connect(ssid),
            Message::Password(password) => {
                if let Some(entry) = &mut self.entry {
                    entry.password = password;
                }
            }
            Message::TogglePassword => {
                if let Some(entry) = &mut self.entry {
                    entry.hidden = !entry.hidden;
                }
            }
            Message::Join => match self.entry.take() {
                Some(entry) if wifictl::valid_psk(&entry.password) => {
                    self.error = self.files.join(&entry.ssid, Some(&entry.password)).err();
                    return self.load();
                }
                // Enter on a password that is too short: the entry stays
                entry => self.entry = entry,
            },
            Message::CancelPassword => self.entry = None,
            Message::Disconnect => {
                self.error = self.files.disconnect().err();
                return self.load();
            }
            Message::DhcpDone(ok) => {
                self.lease.done(ok);
                return self.load();
            }
            Message::OpenSettings => match &self.token_tx {
                Some(tx) => {
                    let request = TokenRequest {
                        app_id: Self::APP_ID.to_string(),
                        exec: "cosmic-settings wireless".to_string(),
                    };
                    if tx.send(request).is_err() {
                        open_settings(None);
                    }
                }
                None => open_settings(None),
            },
            Message::Token(update) => match update {
                TokenUpdate::Init(tx) => self.token_tx = Some(tx),
                TokenUpdate::Finished => self.token_tx = None,
                TokenUpdate::ActivationToken { token, .. } => open_settings(token),
            },
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        self.core
            .applet
            .icon_button(self.snapshot.icon())
            .on_press_down(Message::TogglePopup)
            .into()
    }

    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        let mut content = column::with_capacity(8).padding([8, 0]);
        if let Some(status) = &self.snapshot.status {
            if let Some(ssid) = self.snapshot.current() {
                content = content
                    .push(self.current_row(ssid))
                    .push(separator());
            }
            content = content.push(padded_control(
                toggler(!status.off)
                    .label(fl!("wifi"))
                    .on_toggle(Message::Enable)
                    .text_size(14)
                    .width(Length::Fill),
            ));
            if !status.off {
                content = content.push(separator()).push(self.networks());
            }
        } else {
            content = content.push(padded_control(text::body(
                if self.snapshot.address.is_empty() {
                    "No Wi-Fi adapter".to_string()
                } else {
                    format!("{} · {}", fl!("connected"), self.snapshot.address)
                },
            )));
        }
        if let Some(error) = &self.error {
            content = content.push(padded_control(text::caption(error.as_str())));
        }
        let content = content
            .push(separator())
            .push(menu_button(text::body(fl!("settings"))).on_press(Message::OpenSettings));
        self.core.applet.popup_container(content).into()
    }

    fn subscription(&self) -> Subscription<Message> {
        activation_token_subscription(0).map(Message::Token)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::CloseRequested(id))
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

impl NetworkApplet {
    fn load(&self) -> Task<Message> {
        let files = self.files.clone();
        cosmic::task::future(async move {
            let snapshot = tokio::task::spawn_blocking(move || files.snapshot())
                .await
                .unwrap_or_default();
            Message::Loaded(snapshot)
        })
    }

    fn toggle_popup(&mut self) -> Task<Message> {
        use cosmic::surface::{action, surface_task};
        self.entry = None;
        self.error = None;
        if let Some(popup) = self.popup.take() {
            return surface_task(action::destroy_popup(popup));
        }
        let open = surface_task(action::app_popup(
            |_| Default::default(),
            |app: &mut Self| {
                let id = window::Id::unique();
                app.popup = Some(id);
                app.core.applet.get_popup_settings(
                    app.core.main_window_id().unwrap_or(window::Id::RESERVED),
                    id,
                    Some((1, 1)),
                    None,
                    None,
                )
            },
            None,
        ));
        Task::batch([open, self.load()])
    }

    fn connect(&mut self, ssid: String) -> Task<Message> {
        self.error = None;
        if self.snapshot.known.as_deref() == Some(ssid.as_str()) {
            self.error = self.files.join_known().err();
        } else if self.snapshot.network(&ssid).is_some_and(|n| !n.secure) {
            self.error = self.files.join(&ssid, None).err();
        } else {
            self.entry = Some(PasswordEntry {
                ssid,
                password: String::new(),
                hidden: true,
            });
            return text_input::focus(self.password_id.clone());
        }
        self.load()
    }

    /// Keeps the list fresh while it is shown. Not during a join, which a
    /// scan would start over.
    fn scan_if_due(&mut self) {
        let shown = self.popup.is_some() && self.show_visible;
        let busy = self
            .snapshot
            .status
            .as_ref()
            .is_none_or(|s| s.off || s.scanning || s.state == State::Joining);
        if shown && !busy && self.scanned.is_none_or(|at| at.elapsed() >= RESCAN) {
            self.scanned = Some(Instant::now());
            if let Err(why) = self.files.scan() {
                tracing::warn!("Wi-Fi scan: {why}");
            }
        }
    }

    fn dhcp_if_needed(&mut self) -> Task<Message> {
        if !self.lease.wanted(&self.snapshot) {
            return Task::none();
        }
        cosmic::task::future(async move {
            let ok = tokio::task::spawn_blocking(wificlient::run_dhcpd)
                .await
                .unwrap_or(false);
            if !ok {
                tokio::time::sleep(DHCP_PAUSE).await;
            }
            Message::DhcpDone(ok)
        })
    }

    /// The network that is joined or being joined; a press leaves it
    fn current_row<'a>(&'a self, ssid: &'a str) -> Element<'a, Message> {
        let connected = self.snapshot.is_connected();
        let error = self.snapshot.status.as_ref().map_or("", |s| &s.error);
        let detail = if connected {
            self.snapshot.address.as_str()
        } else {
            error
        };
        let mut name = column::with_capacity(2)
            .push(text::body(ssid))
            .width(Length::Fill);
        if !detail.is_empty() {
            name = name.push(text::caption(detail));
        }
        let state = if connected {
            fl!("connected")
        } else {
            fl!("connecting")
        };
        menu_button(
            row::with_capacity(3)
                .push(icon::from_name(self.snapshot.icon()).size(ICON_SIZE).symbolic(true))
                .push(name)
                .push(text::body(state))
                .align_y(Alignment::Center)
                .spacing(8),
        )
        .on_press(Message::Disconnect)
        .into()
    }

    /// The saved network, then those in range under a heading that folds
    fn networks(&self) -> Element<'_, Message> {
        let mut list = column::with_capacity(4);
        let current = self.snapshot.current();
        if let Some(known) = self.snapshot.known.as_deref().filter(|k| Some(*k) != current) {
            list = list.push(self.network_row(known)).push(separator());
        }
        let arrow = if self.show_visible {
            "go-up-symbolic"
        } else {
            "go-down-symbolic"
        };
        list = list.push(
            menu_button(
                row::with_capacity(2)
                    .push(text::body(fl!("visible-wireless-networks")).width(Length::Fill))
                    .push(
                        container(icon::from_name(arrow).size(16).symbolic(true))
                            .center(Length::Fixed(f32::from(ICON_SIZE))),
                    )
                    .align_y(Alignment::Center),
            )
            .on_press(Message::ToggleVisible),
        );
        if let Some(entry) = &self.entry {
            return list.push(self.password_entry(entry)).into();
        }
        if self.show_visible {
            let rows = column::with_children(
                self.snapshot
                    .visible()
                    .map(|network| self.network_row(&network.ssid)),
            );
            list = list.push(
                container(cosmic::widget::scrollable(rows)).max_height(300.0),
            );
        }
        list.into()
    }

    fn network_row<'a>(&'a self, ssid: &'a str) -> Element<'a, Message> {
        let signal = self
            .snapshot
            .network(ssid)
            .map_or("network-wireless-signal-none-symbolic", |n| {
                wificlient::signal_icon(n.rssi)
            });
        menu_button(
            row::with_capacity(2)
                .push(icon::from_name(signal).size(ICON_SIZE).symbolic(true))
                .push(text::body(ssid).width(Length::Fill))
                .align_y(Alignment::Center)
                .spacing(8),
        )
        .on_press(Message::Connect(ssid.to_string()))
        .into()
    }

    fn password_entry<'a>(&'a self, entry: &'a PasswordEntry) -> Element<'a, Message> {
        let input = text_input::secure_input(
            "",
            entry.password.as_str(),
            Some(Message::TogglePassword),
            entry.hidden,
        )
        .id(self.password_id.clone())
        .on_input(Message::Password)
        .on_submit(|_| Message::Join);
        let buttons = row::with_capacity(2)
            .push(button::standard(fl!("cancel")).on_press(Message::CancelPassword))
            .push(
                button::suggested(fl!("connect"))
                    .on_press_maybe(wifictl::valid_psk(&entry.password).then_some(Message::Join)),
            )
            .spacing(24);
        padded_control(
            column::with_capacity(4)
                .push(text::body(entry.ssid.as_str()))
                .push(text::body(fl!("enter-password")))
                .push(input)
                .push(buttons)
                .spacing(8)
                .align_x(Alignment::Center),
        )
        .into()
    }
}

fn separator<'a>() -> Element<'a, Message> {
    let Spacing {
        space_xxs, space_s, ..
    } = theme::active().cosmic().spacing;
    padded_control(divider::horizontal::default())
        .padding([space_xxs, space_s])
        .into()
}

fn open_settings(token: Option<String>) {
    let mut command = std::process::Command::new("cosmic-settings");
    command.arg("wireless");
    if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", &token);
        command.env("DESKTOP_STARTUP_ID", &token);
    }
    tokio::spawn(cosmic_launch::process::spawn(command));
}
