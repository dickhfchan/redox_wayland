// SPDX-License-Identifier: GPL-3.0-only

//! The panel's network applet on Redox. Upstream's talks to NetworkManager,
//! which Redox does not have; this one is laid out the same over the `wifi`
//! scheme of the Wi-Fi daemon (wl-kpid). The recipe puts these sources in
//! upstream's crate, whose name, translations and desktop file it keeps, and
//! copies in the daemon's own protocol (wifictl.rs) and client (wificlient.rs,
//! shared with the Wi-Fi page of Settings).

mod app;
mod localize;
#[allow(dead_code)]
mod wificlient;
#[allow(dead_code)]
mod wifictl;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let _ = tracing_log::LogTracer::init();
    localize::localize();
    app::run()
}
