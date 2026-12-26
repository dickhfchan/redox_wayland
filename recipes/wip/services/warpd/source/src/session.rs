//! Turns the tunnel on and off, keeps it up, and says how it is.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::dns::{Domains, Forwarder};
use crate::servers::{self, Account, Server};
use crate::stack::{self, Proxy};
use crate::tunnel::{self, Tunnel, TUNNEL_MTU};
use crate::{ACCOUNT, REGISTRATION};

const RUN_DIR: &str = "/run/warpd";
const SWITCH: &str = "/run/warpd/switch";
const STATUS: &str = "/run/warpd/status";
/// `warp`, `auto` (the quickest server of the account) or a server's name
const SERVER: &str = "/etc/warpd/server";
/// The names of the account's servers, for the settings
const SERVERS: &str = "/run/warpd/servers";
/// Mbit/s that a Hysteria2 server may send
const SPEED: &str = "/etc/warpd/speed";
const DEFAULT_SPEED: u32 = 50;
const CHINA_DIRECT: &str = "/etc/warpd/china-direct";
/// Another server than WARP's, for tests: the port, and where to ask for the trace
const TEST_CONFIG: &str = "/etc/warpd/test";
const CHINA_NETWORKS: &str = "/usr/share/warpd/china-ipv4.txt";
const CHINA_DOMAINS: &str = "/usr/share/warpd/china-domains.txt";
/// The name server that all programs use
const DNS: &str = "/etc/net/dns";
const DNS_BEFORE: &str = "/run/warpd/dns-before";
const DNS_OURS: &str = "127.0.0.1\n";

const TUN: &str = "/scheme/tun";
const TICK: Duration = Duration::from_millis(300);
/// Then the next server is tried
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
/// WARP can stay connected while nothing gets through: it is asked this often, and after so many
/// failures in a row the connection is made anew
const TRACE_INTERVAL: Duration = Duration::from_secs(30);
const TRACE_RETRY: Duration = Duration::from_secs(5);
const MAX_TRACE_FAILURES: u32 = 3;
const TRACE_URL: &str = "https://1.1.1.1/cdn-cgi/trace";
/// Packets are written to the tunnel this many bytes at a time
const WRITE_SIZE: usize = 32 * 1024;
const MAX_PACKET: usize = 1486;

/// Multicast and broadcast, networks at home, WARP's own servers, and the name server that knows
/// where the others are
const ALWAYS_DIRECT: &str =
    "224.0.0.0/3\n10.0.0.0/8\n172.16.0.0/12\n192.168.0.0/16\n169.254.0.0/16\n162.159.198.0/24\n223.5.5.5/32\n";

fn read_word(path: &str) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

fn is_switched_on() -> bool {
    read_word(SWITCH).as_deref() == Some("on")
}

fn wants_china_direct() -> bool {
    read_word(CHINA_DIRECT).as_deref() != Some("off")
}

/// Replaces a file whole: others may be reading it
fn replace(path: &str, text: &str) -> io::Result<()> {
    let new = format!("{path}.new");
    fs::write(&new, text)?;
    fs::rename(new, path)
}

struct Status {
    state: &'static str,
    since: u64,
    detail: String,
    /// The server in use
    server: String,
    written: String,
}

impl Status {
    fn set(&mut self, state: &'static str, detail: &str) {
        if self.state != state {
            self.since = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_secs());
        }
        if (self.state, self.detail.as_str()) != (state, detail) {
            eprintln!("warpd: {state} {detail}");
        }
        (self.state, self.detail) = (state, detail.to_string());
        self.write(None);
    }

    fn write(&mut self, trace: Option<&Trace>) {
        let mut text = format!("state={}\nsince={}\ndetail={}\nserver={}\n", self.state, self.since, self.detail, self.server);
        if let Some(trace) = trace {
            let _ = writeln!(text, "warp={}\nip={}\ncolo={}\nloc={}", trace.warp, trace.ip, trace.colo, trace.loc);
        }
        if text != self.written {
            match replace(STATUS, &text) {
                Ok(()) => self.written = text,
                Err(why) => eprintln!("warpd: {STATUS}: {why}"),
            }
        }
    }
}

/// What Cloudflare says about a request: whether it came through WARP, and from where
#[derive(Clone, Debug, Default, PartialEq)]
struct Trace {
    warp: String,
    ip: String,
    colo: String,
    loc: String,
}

impl Trace {
    fn parse(text: &str) -> Self {
        let mut trace = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let field = match name {
                "warp" => &mut trace.warp,
                "ip" => &mut trace.ip,
                "colo" => &mut trace.colo,
                "loc" => &mut trace.loc,
                _ => continue,
            };
            *field = value.trim().to_string();
        }
        trace
    }

    /// `None`: it did not come, or `through_warp` it should have, and did not
    fn get(url: &str, through_warp: bool) -> Option<Self> {
        let output = Command::new("curl")
            .args(["-s", "-m", "10", url])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let trace = Self::parse(&String::from_utf8_lossy(&output.stdout));
        let right = !through_warp || matches!(trace.warp.as_str(), "on" | "plus");
        (output.status.success() && !trace.ip.is_empty() && right).then_some(trace)
    }
}

/// Asks for the trace again and again, on a thread of its own
#[derive(Default)]
struct Watch {
    trace: Mutex<Option<Trace>>,
    failures: AtomicU32,
    stop: AtomicBool,
}

impl Watch {
    fn start(url: String, through_warp: bool) -> Arc<Self> {
        let watch = Arc::new(Self::default());
        let ours = Arc::clone(&watch);
        thread::spawn(move || {
            while !ours.stop.load(Ordering::Relaxed) {
                let trace = Trace::get(&url, through_warp);
                let wait = if trace.is_some() { TRACE_INTERVAL } else { TRACE_RETRY };
                if trace.is_some() {
                    ours.failures.store(0, Ordering::Relaxed);
                } else {
                    ours.failures.fetch_add(1, Ordering::Relaxed);
                }
                *ours.trace.lock().unwrap() = trace;
                let next = Instant::now() + wait;
                while Instant::now() < next && !ours.stop.load(Ordering::Relaxed) {
                    thread::sleep(TICK);
                }
            }
        });
        watch
    }
}

/// The tunnel in the network stack, and all that goes with it. Dropping it puts everything back.
struct Device {
    packets: File,
    /// The server that is reached around the tunnel
    server: Ipv4Addr,
    china_direct: Arc<AtomicBool>,
    stop_dns: Arc<AtomicBool>,
    dns: Option<thread::JoinHandle<()>>,
}

fn set_direct(server: Ipv4Addr, china_direct: bool) -> io::Result<()> {
    let mut networks = format!("{ALWAYS_DIRECT}{server}/32\n");
    if china_direct {
        networks.push_str(&fs::read_to_string(CHINA_NETWORKS)?);
    }
    let mut file = OpenOptions::new().write(true).open(format!("{TUN}/direct"))?;
    file.write_all(networks.as_bytes())?;
    file.sync_all()
}

impl Device {
    fn open(address: Ipv4Addr, server: Ipv4Addr) -> io::Result<Self> {
        let direct = wants_china_direct();
        set_direct(server, direct)?;
        let packets = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(format!("{TUN}/{address}"))?;
        let china_direct = Arc::new(AtomicBool::new(direct));
        let domains = Domains::parse(&fs::read_to_string(CHINA_DOMAINS)?);
        let forwarder = Forwarder::new(domains, Arc::clone(&china_direct))?;
        let stop_dns = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stop_dns);
        let dns = Some(thread::spawn(move || forwarder.run(&stop)));
        let device = Self { packets, server, china_direct, stop_dns, dns };
        device.keep_dns()?;
        Ok(device)
    }

    /// Has programs ask us for names, also after DHCP wrote its server there
    fn keep_dns(&self) -> io::Result<()> {
        let now = fs::read_to_string(DNS).unwrap_or_default();
        if now != DNS_OURS {
            replace(DNS_BEFORE, &now)?;
            fs::write(DNS, DNS_OURS)?;
        }
        Ok(())
    }

    /// Before a connection to another server: it must not go into the tunnel
    fn go_around(&mut self, server: Ipv4Addr) -> io::Result<()> {
        if self.server != server {
            set_direct(server, self.china_direct.load(Ordering::Relaxed))?;
            self.server = server;
        }
        Ok(())
    }

    fn follow_china_direct(&self) {
        let wanted = wants_china_direct();
        if wanted != self.china_direct.load(Ordering::Relaxed) {
            match set_direct(self.server, wanted) {
                Ok(()) => self.china_direct.store(wanted, Ordering::Relaxed),
                Err(why) => eprintln!("warpd: China direct: {why}"),
            }
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        restore_dns();
        self.stop_dns.store(true, Ordering::Relaxed);
        if let Some(dns) = self.dns.take() {
            let _ = dns.join();
        }
    }
}

/// Also at the start: we may have been ended without a chance to
fn restore_dns() {
    if fs::read_to_string(DNS).is_ok_and(|now| now == DNS_OURS) {
        let restored = fs::read_to_string(DNS_BEFORE).and_then(|before| fs::write(DNS, before));
        if let Err(why) = restored {
            eprintln!("warpd: {DNS}: {why}");
        }
    }
    let _ = fs::remove_file(DNS_BEFORE);
}

/// The length of the IPv4 packet at the start, if it is whole
fn packet_len(data: &[u8]) -> Option<usize> {
    let &[first, _, high, low, ..] = data else {
        return None;
    };
    let len = usize::from(u16::from_be_bytes([high, low]));
    (first >> 4 == 4 && (20..=data.len()).contains(&len)).then_some(len)
}

fn from_network(tunnel: &mut Link, device: &mut File, batch: &mut Vec<u8>) -> io::Result<()> {
    loop {
        batch.clear();
        while batch.len() + MAX_PACKET <= WRITE_SIZE {
            let Some(packet) = tunnel.receive() else {
                break;
            };
            if let Some(len) = packet_len(&packet).filter(|&len| len <= MAX_PACKET) {
                batch.extend_from_slice(&packet[..len]);
            }
        }
        if batch.is_empty() {
            return Ok(());
        }
        device.write_all(batch)?;
    }
}

fn to_network(tunnel: &mut Link, device: &mut File, buffer: &mut [u8]) -> io::Result<()> {
    loop {
        // Not more than there is room for: what stays in the network stack's queue tells
        // connections to slow down when that is full
        let room = (tunnel.room() / 10 * 9).min(buffer.len());
        if room < TUNNEL_MTU {
            return Ok(());
        }
        let len = match device.read(&mut buffer[..room]) {
            Ok(len) => len,
            Err(why) if why.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(why) => return Err(why),
        };
        let mut rest = &buffer[..len];
        while let Some(len) = packet_len(rest) {
            tunnel.send(&rest[..len]);
            rest = &rest[len..];
        }
    }
}

/// The connection to a server: takes and gives IP packets
enum Link {
    Warp(Box<Tunnel>),
    Hysteria(Box<Proxy>),
}

macro_rules! either {
    ($link:expr, $tunnel:ident => $call:expr) => {
        match $link {
            Link::Warp($tunnel) => $call,
            Link::Hysteria($tunnel) => $call,
        }
    };
}

impl Link {
    fn socket(&self) -> &std::net::UdpSocket {
        either!(self, tunnel => tunnel.socket())
    }

    fn is_open(&self) -> bool {
        either!(self, tunnel => tunnel.is_open())
    }

    fn wants_write(&self) -> bool {
        either!(self, tunnel => tunnel.wants_write())
    }

    fn room(&mut self) -> usize {
        either!(self, tunnel => tunnel.room())
    }

    fn deadline(&mut self) -> Option<Instant> {
        either!(self, tunnel => tunnel.deadline())
    }

    fn send(&mut self, packet: &[u8]) {
        either!(self, tunnel => tunnel.send(packet));
    }

    fn receive(&mut self) -> Option<bytes::Bytes> {
        either!(self, tunnel => tunnel.receive())
    }

    fn drive(&mut self) -> Result<(), String> {
        either!(self, tunnel => tunnel.drive())
    }

    fn close(&mut self) {
        either!(self, tunnel => tunnel.close());
    }
}

/// What was chosen in the settings
enum Choice {
    Warp { config: Config, servers: Vec<SocketAddr>, current: usize },
    /// `server`: `None` for the quickest
    Hysteria { account: Account, server: Option<Server>, mbit: u32 },
}

impl Choice {
    /// `test`: the port of a WARP server on the registration's address
    fn load(test: Option<u16>) -> Result<Self, String> {
        let wanted = read_word(SERVER).unwrap_or_default();
        let account = Account::load(Path::new(ACCOUNT));
        if wanted == "warp" || (wanted.is_empty() && account.is_err()) {
            let config = Config::load(Path::new(REGISTRATION))?;
            config.signing_key()?;
            let servers = match test {
                // The first does not answer
                Some(port) => vec![(config.endpoint, 9).into(), (config.endpoint, port).into()],
                None => tunnel::servers(&config),
            };
            return Ok(Self::Warp { config, servers, current: 0 });
        }
        let account = account?;
        let server = match wanted.as_str() {
            "" | "auto" => None,
            name => Some(
                account
                    .servers
                    .iter()
                    .find(|server| server.name == name)
                    .cloned()
                    .ok_or(format!("the account has no server {name}"))?,
            ),
        };
        let mbit = read_word(SPEED).and_then(|speed| speed.parse().ok()).unwrap_or(DEFAULT_SPEED);
        Ok(Self::Hysteria { account, server, mbit })
    }

    /// Our address in the tunnel
    fn address(&self) -> Ipv4Addr {
        match self {
            Self::Warp { config, .. } => config.address,
            Self::Hysteria { .. } => stack::ADDRESS,
        }
    }

    /// Starts a connection; also its server's address and name
    fn connect(&self, device: Option<&mut Device>) -> Result<(Link, Ipv4Addr, String), String> {
        let around = |ip: Ipv4Addr| match device {
            Some(device) => device.go_around(ip).map_err(|why| format!("the network stack failed: {why}")),
            None => Ok(()),
        };
        match self {
            Self::Warp { config, servers, current } => {
                around(config.endpoint)?;
                let tunnel = Tunnel::new(config, servers[*current])?;
                Ok((Link::Warp(Box::new(tunnel)), config.endpoint, "Cloudflare WARP".into()))
            }
            Self::Hysteria { account, server, mbit } => {
                let server = match server {
                    Some(server) => server.clone(),
                    None => servers::quickest(account).ok_or("none of the servers answers")?,
                };
                let ip = servers::address(&server.host).ok_or("the server's address is not known")?;
                around(ip)?;
                let proxy = Proxy::new(account, &server, SocketAddr::from((ip, server.port)), *mbit)?;
                Ok((Link::Hysteria(Box::new(proxy)), ip, server.name))
            }
        }
    }

    /// After a failure: the one that works stays the first to be tried
    fn next(&mut self) {
        if let Self::Warp { servers, current, .. } = self {
            *current = (*current + 1) % servers.len();
        }
    }
}

/// Waits for packets, or for the time that the connection asks for
fn wait(tunnel: &mut Link, device: Option<&File>) {
    let mut events = libc::POLLIN;
    if tunnel.wants_write() {
        events |= libc::POLLOUT;
    }
    let mut fds = [
        libc::pollfd { fd: tunnel.socket().as_raw_fd(), events, revents: 0 },
        libc::pollfd { fd: -1, events: libc::POLLIN, revents: 0 },
    ];
    let mut count = 1;
    if let Some(device) = device.filter(|_| tunnel.room() / 10 * 9 >= TUNNEL_MTU) {
        fds[1].fd = device.as_raw_fd();
        count = 2;
    }
    let time = tunnel
        .deadline()
        .map_or(TICK, |deadline| deadline.saturating_duration_since(Instant::now()).min(TICK));
    // Rounded up: a little late is better than again and again too early
    let ms = time.as_micros().div_ceil(1000) as i32;
    unsafe { libc::poll(fds.as_mut_ptr(), count as _, ms) };
}

/// One connection, until it fails (`Err`), or is switched off or another server is chosen (`Ok`)
fn connection(
    choice: &Choice,
    trace_url: &str,
    device: &mut Option<Device>,
    status: &mut Status,
) -> Result<(), String> {
    let (mut tunnel, server, name) = choice.connect(device.as_mut())?;
    status.server = name;
    let wanted = read_word(SERVER);
    let start = Instant::now();
    let mut watch: Option<Arc<Watch>> = None;
    let mut buffer = vec![0; 64 * 1024];
    let mut batch = Vec::with_capacity(WRITE_SIZE);
    let mut looked = Instant::now();
    let result = loop {
        if let Err(why) = tunnel.drive() {
            break Err(why);
        }
        if tunnel.is_open() {
            if device.is_none() {
                match Device::open(choice.address(), server) {
                    Ok(opened) => *device = Some(opened),
                    Err(why) => break Err(format!("the tunnel could not be set up: {why}")),
                }
            }
            let packets = &mut device.as_mut().expect("just opened").packets;
            if watch.is_none() {
                watch = Some(Watch::start(trace_url.to_string(), matches!(choice, Choice::Warp { .. })));
                status.set("on", "");
            }
            let moved = from_network(&mut tunnel, packets, &mut batch)
                .and_then(|()| to_network(&mut tunnel, packets, &mut buffer));
            if let Err(why) = moved {
                break Err(format!("the network stack failed: {why}"));
            }
            // Sends what was just read
            if let Err(why) = tunnel.drive() {
                break Err(why);
            }
        } else if start.elapsed() > CONNECT_TIMEOUT {
            break Err("the server does not answer".into());
        }
        if looked.elapsed() >= TICK {
            looked = Instant::now();
            if !is_switched_on() || read_word(SERVER) != wanted {
                break Ok(());
            }
            if let Some(device) = device {
                device.follow_china_direct();
                if let Err(why) = device.keep_dns() {
                    eprintln!("warpd: {DNS}: {why}");
                }
            }
            if let Some(watch) = &watch {
                if watch.failures.load(Ordering::Relaxed) >= MAX_TRACE_FAILURES {
                    break Err("nothing got through the tunnel".into());
                }
                status.write(watch.trace.lock().unwrap().as_ref());
            }
        }
        let packets = device.as_ref().filter(|_| tunnel.is_open()).map(|device| &device.packets);
        wait(&mut tunnel, packets);
    };
    if let Some(watch) = watch {
        watch.stop.store(true, Ordering::Relaxed);
    }
    tunnel.close();
    result
}

/// From switching on to switching off
fn session(status: &mut Status) -> Result<(), String> {
    let test = fs::read_to_string(TEST_CONFIG).unwrap_or_default();
    let mut test = test.split_whitespace();
    let wanted = read_word(SERVER);
    let mut choice = Choice::load(test.next().and_then(|port| port.parse().ok()))?;
    let trace_url = test.next().unwrap_or(TRACE_URL).to_string();
    // While it is there, nothing goes around the tunnel, also when the connection is lost
    let mut device = None;
    status.set("connecting", "");
    while let Err(why) = connection(&choice, &trace_url, &mut device, status) {
        choice.next();
        status.set("connecting", &why);
        let again = Instant::now() + RECONNECT_DELAY;
        while Instant::now() < again {
            if !is_switched_on() || read_word(SERVER) != wanted {
                return Ok(());
            }
            thread::sleep(TICK);
        }
    }
    Ok(())
}

pub fn serve() -> ! {
    if let Err(why) = fs::create_dir_all(RUN_DIR) {
        eprintln!("warpd: {RUN_DIR}: {why}");
    }
    restore_dns();
    let mut status = Status { state: "", since: 0, detail: String::new(), server: String::new(), written: String::new() };
    if let Err(why) = replace(SWITCH, "off\n") {
        eprintln!("warpd: {SWITCH}: {why}");
    }
    status.set("off", "");
    if let Ok(account) = Account::load(Path::new(ACCOUNT)) {
        let names: String = account.servers.iter().map(|server| server.name.clone() + "\n").collect();
        if let Err(why) = replace(SERVERS, &names) {
            eprintln!("warpd: {SERVERS}: {why}");
        }
    }
    loop {
        thread::sleep(TICK);
        if !is_switched_on() {
            continue;
        }
        let ended = session(&mut status);
        // It cannot work: not again before it is switched on again
        if ended.is_err() {
            let _ = replace(SWITCH, "off\n");
        }
        status.set("off", ended.err().as_deref().unwrap_or(""));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traces() {
        let trace = Trace::parse("fl=1\nip=104.28.0.1\ncolo=LAX\nloc=CN\nwarp=on\ngateway=off\n");
        assert_eq!((trace.warp.as_str(), trace.colo.as_str()), ("on", "LAX"));
        assert_eq!(Trace::parse("<html>"), Trace::default());
    }

    #[test]
    fn packets_are_taken_only_whole() {
        let mut data = vec![0x45, 0, 0, 24];
        data.resize(30, 0);
        assert_eq!(packet_len(&data), Some(24));
        assert_eq!(packet_len(&data[..23]), None);
        data[0] = 0x60;
        assert_eq!(packet_len(&data), None);
        assert_eq!(packet_len(&[0x45, 0, 0, 3, 0]), None);
    }

    #[test]
    fn china_networks_can_all_be_read() {
        let text = include_str!("../data/china-ipv4.txt");
        assert!(text.lines().count() > 5_000);
        for line in ALWAYS_DIRECT.lines().chain(text.lines()) {
            let (address, len) = line.split_once('/').unwrap();
            assert!(address.parse::<std::net::Ipv4Addr>().is_ok() && len.parse::<u8>().unwrap() <= 32, "{line}");
        }
    }
}
