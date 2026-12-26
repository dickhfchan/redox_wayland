//! warpd: a VPN for Redox. Cloudflare WARP over MASQUE (HTTP/3; WireGuard to WARP is blocked in
//! China, this gets through), or the Hysteria2 servers of a vpn07 account, which stay fast on lines
//! that lose packets.
//!
//! The VPN page of COSMIC Settings, or a shell, uses these files:
//! - `/run/warpd/switch`: `on` or `off`. Off after each start of the computer.
//! - `/run/warpd/status`: lines of `name=value`; `state` is `off`, `connecting` or `on`.
//! - `/etc/warpd/china-direct`: `off` sends the traffic to China through the tunnel as well.
//! - `/etc/warpd/server`: `warp`, `auto` (the quickest of the account's servers) or the name of one,
//!   from `/run/warpd/servers`. Without it `auto`, or `warp` if there is no account.
//! - `/etc/warpd/speed`: Mbit/s that a Hysteria2 server may send (50).
//! - `/etc/warpd/vpn07.json`: the account, from tools/vpn07-servers.py.
//! - `/etc/warpd/warp.json`: the registration, from tools/warp-register.py or `usque register`.
//!
//! `warpd` runs until the end; `warpd check [FILE]` only tries the registration, and
//! `warpd servers FILE [NAME [SECONDS [MBIT [AT_ONCE]]]]` the servers of an account.

mod check;
mod config;
mod dns;
mod h3;
mod hysteria;
mod quic;
mod servers;
mod session;
mod stack;
mod tunnel;

use std::path::Path;
use std::process::ExitCode;

use config::Config;

pub const REGISTRATION: &str = "/etc/warpd/warp.json";
pub const ACCOUNT: &str = "/etc/warpd/vpn07.json";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => session::serve(),
        Some("check") => {
            let path = args.next().unwrap_or(REGISTRATION.into());
            match Config::load(Path::new(&path)).and_then(|config| check::check(&config)) {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("warpd: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("servers") => {
            let path = args.next().unwrap_or_default();
            let part = args.next().unwrap_or_default();
            let mut number = |default| args.next().and_then(|n| n.parse().ok()).unwrap_or(default);
            let (seconds, mbit, at_once) = (number(0), number(50), number(16));
            match servers::Account::load(Path::new(&path)) {
                Ok(account) => {
                    servers::try_all(&account, &part, seconds.into(), mbit, at_once as usize);
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("warpd: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(_) => {
            eprintln!("usage: warpd [check [FILE] | servers FILE [NAME [SECONDS [MBIT [AT_ONCE]]]]]");
            ExitCode::FAILURE
        }
    }
}
