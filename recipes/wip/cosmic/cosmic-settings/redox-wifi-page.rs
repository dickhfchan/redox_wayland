// SPDX-License-Identifier: GPL-3.0-only

//! Wi-Fi on Redox: upstream's page (networking/wifi.rs), which talks to
//! NetworkManager, laid out the same over the `wifi` scheme of the Wi-Fi
//! daemon (wl-kpid): the switch, known networks, visible networks, and the
//! password and forget dialogs.
//!
//! The protocol (wifictl.rs) and what is done with it (wificlient.rs, shared
//! with the panel's network applet) are the daemon's own files, copied in by
//! the recipe.

use std::time::{Duration, Instant};

use cosmic::iced::core::text::Wrapping;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::space::horizontal;
use cosmic::widget::{self, icon, settings};
use cosmic::{Apply, Element, Task};
use cosmic_settings_page::{self as page, Section, section};
use slotmap::SlotMap;

use super::wificlient::{self, Files, Lease, Snapshot};
use super::wifictl::{self, State};

/// How often the page reads the daemon's state while it is open
const REFRESH: Duration = Duration::from_secs(2);
/// How often it has the daemon look for networks meanwhile
const RESCAN: Duration = Duration::from_secs(30);
/// Before dhcpd is run again after a failure
const DHCP_PAUSE: Duration = Duration::from_secs(5);
/// Upstream's connection-secure-symbolic is not in the image's icon themes
const LOCK_ICON: &str = "channel-secure-symbolic";

#[derive(Clone, Debug)]
pub enum Message {
    /// Time to read the daemon's state again (of the visit with this number)
    Tick(u64),
    Loaded(Snapshot),
    Enable(bool),
    /// Join this network, asking for its password if it needs one
    Connect(String),
    Password(String),
    TogglePassword,
    /// Join the network of the password dialog
    Join,
    Disconnect,
    ViewMore(Option<String>),
    ForgetRequest(String),
    Forget(String),
    CancelDialog,
    DhcpDone(bool),
}

impl From<Message> for crate::pages::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::WifiRedox(message)
    }
}

enum Dialog {
    Password {
        ssid: String,
        password: String,
        hidden: bool,
    },
    Forget(String),
}

pub struct Page {
    entity: page::Entity,
    files: Files,
    snapshot: Snapshot,
    /// Counts visits, so the refresh loop of an earlier visit ends
    visit: u64,
    scanned: Option<Instant>,
    dialog: Option<Dialog>,
    password_id: widget::Id,
    /// The network whose menu is open
    view_more: Option<String>,
    /// What went wrong with the last action
    error: Option<String>,
    lease: Lease,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            entity: page::Entity::default(),
            files: Files::new(),
            snapshot: Snapshot::default(),
            visit: 0,
            scanned: None,
            dialog: None,
            password_id: widget::Id::unique(),
            view_more: None,
            error: None,
            lease: Lease::default(),
        }
    }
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
        Some(vec![sections.insert(
            Section::default().view::<Page>(move |_binder, page, _section| {
                page.view().map(crate::pages::Message::WifiRedox)
            }),
        )])
    }

    fn dialog(&self) -> Option<Element<'_, crate::pages::Message>> {
        self.dialog
            .as_ref()
            .map(|dialog| self.view_dialog(dialog).map(crate::pages::Message::WifiRedox))
    }

    fn on_enter(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        self.scanned = None;
        self.error = None;
        cosmic::task::message(crate::pages::Message::WifiRedox(Message::Tick(self.visit)))
    }

    fn on_leave(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        self.dialog = None;
        self.view_more = None;
        Task::none()
    }
}

impl Page {
    pub fn update(&mut self, message: Message) -> Task<crate::pages::Message> {
        match message {
            Message::Tick(visit) if visit == self.visit => {
                let again = cosmic::task::future(async move {
                    tokio::time::sleep(REFRESH).await;
                    crate::pages::Message::WifiRedox(Message::Tick(visit))
                });
                return Task::batch([self.load(), again]);
            }
            Message::Tick(_) => {}
            Message::Loaded(snapshot) => {
                self.snapshot = snapshot;
                self.scan_if_due();
                return self.dhcp_if_needed();
            }
            Message::Enable(on) => {
                self.view_more = None;
                self.error = self.files.set_enabled(on).err();
                return self.load();
            }
            Message::Connect(ssid) => {
                self.view_more = None;
                self.error = None;
                if self.snapshot.known.as_deref() == Some(ssid.as_str()) {
                    self.error = self.files.join_known().err();
                    return self.load();
                }
                if self.snapshot.network(&ssid).is_some_and(|n| !n.secure) {
                    self.error = self.files.join(&ssid, None).err();
                    return self.load();
                }
                self.dialog = Some(Dialog::Password {
                    ssid,
                    password: String::new(),
                    hidden: true,
                });
                return widget::text_input::focus(self.password_id.clone());
            }
            Message::Password(text) => {
                if let Some(Dialog::Password { password, .. }) = &mut self.dialog {
                    *password = text;
                }
            }
            Message::TogglePassword => {
                if let Some(Dialog::Password { hidden, .. }) = &mut self.dialog {
                    *hidden = !*hidden;
                }
            }
            Message::Join => match self.dialog.take() {
                Some(Dialog::Password { ssid, password, .. }) if wifictl::valid_psk(&password) => {
                    self.error = self.files.join(&ssid, Some(&password)).err();
                    return self.load();
                }
                // Enter on a password that is too short: the dialog stays
                dialog => self.dialog = dialog,
            },
            Message::Disconnect => {
                self.view_more = None;
                self.error = self.files.disconnect().err();
                return self.load();
            }
            Message::ViewMore(ssid) => self.view_more = ssid,
            Message::ForgetRequest(ssid) => {
                self.view_more = None;
                self.dialog = Some(Dialog::Forget(ssid));
            }
            Message::Forget(ssid) => {
                self.dialog = None;
                self.error = self.files.forget(&ssid).err();
                return self.load();
            }
            Message::CancelDialog => self.dialog = None,
            Message::DhcpDone(ok) => {
                self.lease.done(ok);
                return self.load();
            }
        }
        Task::none()
    }

    fn load(&self) -> Task<crate::pages::Message> {
        let files = self.files.clone();
        cosmic::task::future(async move {
            let snapshot = tokio::task::spawn_blocking(move || files.snapshot())
                .await
                .unwrap_or_default();
            crate::pages::Message::WifiRedox(Message::Loaded(snapshot))
        })
    }

    /// Keeps the list fresh while the page is open. Not during a join, which
    /// a scan would start over.
    fn scan_if_due(&mut self) {
        let busy = self
            .snapshot
            .status
            .as_ref()
            .is_none_or(|s| s.off || s.scanning || s.state == State::Joining);
        if !busy && self.scanned.is_none_or(|at| at.elapsed() >= RESCAN) {
            self.scanned = Some(Instant::now());
            if let Err(why) = self.files.scan() {
                tracing::warn!("Wi-Fi scan: {why}");
            }
        }
    }

    fn dhcp_if_needed(&mut self) -> Task<crate::pages::Message> {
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
            crate::pages::Message::WifiRedox(Message::DhcpDone(ok))
        })
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let Some(status) = &self.snapshot.status else {
            return widget::text::body(
                "No Wi-Fi adapter: its driver is not running (there is no wifi scheme).",
            )
            .apply(widget::container)
            .center_x(Length::Fill)
            .into();
        };

        let switch = widget::list_column().add(
            settings::item::builder(fl!("wifi")).toggler(!status.off, Message::Enable),
        );
        let mut view = widget::column::with_capacity(4)
            .spacing(spacing.space_l)
            .push(switch);
        if let Some(error) = &self.error {
            view = view.push(widget::warning(error.as_str()));
        }
        if status.off {
            return view.into();
        }

        let known = self.snapshot.known_names();
        let mut visible = self.snapshot.visible().peekable();
        if known.is_empty() && visible.peek().is_none() {
            let text = if status.scanning || status.scans == 0 {
                "Scanning…".to_string()
            } else {
                fl!("no-networks")
            };
            return view
                .push(widget::container(widget::text::body(text)).center_x(Length::Fill))
                .into();
        }
        if !known.is_empty() {
            let mut section = settings::section().title(fl!("known-networks"));
            for ssid in known {
                section = section.add(self.network_row(ssid, true));
            }
            view = view.push(section);
        }
        if visible.peek().is_some() {
            let mut section = settings::section().title(fl!("visible-networks"));
            for network in visible {
                section = section.add(self.network_row(&network.ssid, false));
            }
            view = view.push(section);
        }
        view.into()
    }

    /// Signal, lock and name; then Connect or how far it is, and the menu of
    /// a known network
    fn network_row<'a>(&'a self, ssid: &'a str, known: bool) -> Element<'a, Message> {
        let spacing = cosmic::theme::spacing();
        let network = self.snapshot.network(ssid);
        let current = self
            .snapshot
            .status
            .as_ref()
            .filter(|_| self.snapshot.current() == Some(ssid));

        let signal = match (current, network) {
            (Some(s), _) if s.state == State::Connected => wificlient::signal_icon(s.rssi),
            (_, Some(n)) => wificlient::signal_icon(n.rssi),
            _ => "network-wireless-signal-none-symbolic",
        };
        let identifier = widget::row::with_capacity(3)
            .push(icon::from_name(signal))
            .push_maybe(
                network
                    .is_some_and(|n| n.secure)
                    .then(|| icon::from_name(LOCK_ICON)),
            )
            .push(self.name_and_detail(ssid))
            .align_y(Alignment::Center)
            .spacing(spacing.space_xxs);

        let connect: Element<'_, Message> = match current.map(|s| s.state) {
            Some(State::Connected) => widget::text::body(fl!("connected")).into(),
            Some(_) => widget::text::body(fl!("connecting")).into(),
            None => widget::button::text(fl!("connect"))
                .on_press(Message::Connect(ssid.to_string()))
                .into(),
        };
        let controls = widget::row::with_capacity(2)
            .push(connect)
            .push_maybe(known.then(|| self.menu(ssid, current.is_some())))
            .align_y(Alignment::Center)
            .spacing(spacing.space_xxs);

        settings::item_row(vec![identifier.into(), horizontal().into(), controls.into()]).into()
    }

    /// The name; under that of the current network its address, or why it is
    /// not joined yet
    fn name_and_detail<'a>(&'a self, ssid: &'a str) -> Element<'a, Message> {
        let mut column = widget::column::with_capacity(2)
            .push(widget::text::body(ssid).wrapping(Wrapping::Glyph));
        let detail = match &self.snapshot.status {
            Some(s) if self.snapshot.current() == Some(ssid) => match s.state {
                State::Connected => self.snapshot.address.as_str(),
                _ => s.error.as_str(),
            },
            _ => "",
        };
        if !detail.is_empty() {
            column = column.push(widget::text::caption(detail));
        }
        column.into()
    }

    fn menu<'a>(&'a self, ssid: &'a str, current: bool) -> Element<'a, Message> {
        let button = widget::button::icon(icon::from_name("view-more-symbolic"));
        if self.view_more.as_deref() != Some(ssid) {
            return button
                .on_press(Message::ViewMore(Some(ssid.to_string())))
                .into();
        }
        let entries = widget::column::with_capacity(2)
            .push_maybe(current.then(|| popup_button(Message::Disconnect, fl!("disconnect"))))
            .push(popup_button(
                Message::ForgetRequest(ssid.to_string()),
                fl!("forget"),
            ))
            .width(Length::Fixed(200.0))
            .apply(widget::container)
            .padding(cosmic::theme::spacing().space_xxs)
            .class(cosmic::theme::Container::Dropdown);
        widget::popover(button.on_press(Message::ViewMore(None)))
            .position(widget::popover::Position::Bottom)
            .on_close(Message::ViewMore(None))
            .popup(entries)
            .into()
    }

    fn view_dialog<'a>(&'a self, dialog: &'a Dialog) -> Element<'a, Message> {
        let cancel = widget::button::standard(fl!("cancel")).on_press(Message::CancelDialog);
        match dialog {
            Dialog::Password {
                ssid,
                password,
                hidden,
            } => {
                let input = widget::text_input::secure_input(
                    fl!("password"),
                    password.as_str(),
                    Some(Message::TogglePassword),
                    *hidden,
                )
                .id(self.password_id.clone())
                .on_input(Message::Password)
                .on_submit(|_| Message::Join);
                // Upstream's text also offers the router's WPS button, which
                // the daemon cannot use
                widget::dialog()
                    .title(fl!("auth-dialog"))
                    .icon(icon::from_name("network-wireless-signal-good-symbolic").size(64))
                    .body(format!("Enter the password of “{ssid}” (8 to 63 characters)."))
                    .control(input)
                    .primary_action(
                        widget::button::suggested(fl!("connect"))
                            .on_press_maybe(wifictl::valid_psk(password).then_some(Message::Join)),
                    )
                    .secondary_action(cancel)
                    .into()
            }
            Dialog::Forget(ssid) => widget::dialog()
                .title(fl!("forget-dialog"))
                .icon(icon::from_name("dialog-information").size(64))
                .body(fl!("forget-dialog", "description"))
                .primary_action(
                    widget::button::destructive(fl!("forget"))
                        .on_press(Message::Forget(ssid.clone())),
                )
                .secondary_action(cancel)
                .into(),
        }
    }
}

fn popup_button<'a>(message: Message, text: String) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    widget::text::body(text)
        .align_y(Alignment::Center)
        .apply(widget::button::custom)
        .padding([spacing.space_xxxs, spacing.space_xs])
        .width(Length::Fill)
        .class(cosmic::theme::Button::MenuItem)
        .on_press(message)
        .into()
}
