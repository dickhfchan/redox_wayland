//! `warpd check`: connects, and looks a name up through the tunnel, without using it for
//! anything else. Needs no rights and works on Linux too.

use std::net::{Ipv4Addr, SocketAddr};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::tunnel::{servers, Tunnel};

const DNS: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
const PORT: u16 = 53_535;
const NAME: [&str; 2] = ["cloudflare", "com"];

pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u32;
    for part in parts {
        for pair in part.chunks(2) {
            sum += u32::from(pair[0]) << 8 | u32::from(*pair.get(1).unwrap_or(&0));
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// A DNS question for `NAME`'s address, as an IP packet
fn question(source: Ipv4Addr) -> Vec<u8> {
    let mut dns = vec![0x57, 0x41, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in NAME {
        dns.push(label.len() as u8);
        dns.extend(label.as_bytes());
    }
    dns.extend([0, 0, 1, 0, 1]);
    let udp_len = (8 + dns.len()) as u16;
    let mut udp = [PORT.to_be_bytes(), 53u16.to_be_bytes(), udp_len.to_be_bytes(), [0, 0]].concat();
    udp.extend(dns);
    let pseudo = [&source.octets()[..], &DNS.octets(), &[0, 17], &udp_len.to_be_bytes()].concat();
    let sum = checksum(&[&pseudo, &udp]);
    udp[6..8].copy_from_slice(&sum.to_be_bytes());
    let mut ip = vec![0x45, 0, 0, 0, 0, 1, 0x40, 0, 64, 17, 0, 0];
    ip[2..4].copy_from_slice(&(20 + udp_len).to_be_bytes());
    ip.extend(source.octets());
    ip.extend(DNS.octets());
    let sum = checksum(&[&ip]);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    ip.extend(udp);
    ip
}

/// Tries all of WARP's servers, until one works
pub fn check(config: &Config) -> Result<String, String> {
    let mut result = Err(String::new());
    for server in servers(config) {
        result = check_server(config, server)
            .map(|text| format!("{server}: {text}"))
            .map_err(|why| format!("{server}: {why}"));
        match &result {
            Ok(_) => break,
            Err(why) => eprintln!("{why}"),
        }
    }
    result
}

fn check_server(config: &Config, server: SocketAddr) -> Result<String, String> {
    let start = Instant::now();
    let mut tunnel = Tunnel::new(config, server)?;
    let (mut opened, mut asked) = (None, None::<Instant>);
    while start.elapsed() < Duration::from_secs(10) {
        tunnel.drive()?;
        if tunnel.is_open() {
            opened.get_or_insert(start.elapsed());
            if asked.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
                asked = Some(Instant::now());
                tunnel.send(&question(config.address));
                tunnel.drive()?;
            }
        }
        while let Some(packet) = tunnel.receive() {
            let answer = packet.len() > 40
                && packet[9] == 17
                && packet[12..16] == DNS.octets()
                && packet[22..24] == PORT.to_be_bytes();
            if let (true, Some(opened), Some(asked)) = (answer, opened, asked) {
                tunnel.close();
                return Ok(format!(
                    "OK: connected in {} ms; an answer came through the tunnel in {} ms ({} records)",
                    opened.as_millis(),
                    asked.elapsed().as_millis(),
                    u16::from_be_bytes([packet[34], packet[35]]),
                ));
            }
        }
        let wait = tunnel.deadline().map_or(Duration::from_millis(500), |deadline| {
            deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(500))
        });
        let mut fd = libc::pollfd { fd: tunnel.socket().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut fd, 1, wait.as_millis() as i32 + 1) };
    }
    tunnel.close();
    Err(if tunnel.is_open() { "connected, but nothing comes back through the tunnel" } else { "WARP does not answer" }.into())
}
