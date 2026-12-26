//! The Hysteria2 servers of the user's account (from tools/vpn07-servers.py), and how fast
//! each of them is.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine};

use crate::hysteria::{Hysteria, News};

const NAME_SERVER: &str = "223.5.5.5:53";
const TEST_HOST: &str = "speed.cloudflare.com";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_RACE: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub sni: String,
}

pub struct Account {
    pub servers: Vec<Server>,
    pub password: String,
    /// Also trusted: the certificate (base64) of a server for tests
    pub test_ca: Option<Vec<u8>>,
}

impl Account {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|why| format!("no account ({}: {why})", path.display()))?;
        Self::parse(&text)
    }

    /// The errors never quote it: it has a password
    pub fn parse(text: &str) -> Result<Self, String> {
        let json: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "the account's file is not JSON".to_string())?;
        let password = json["password"].as_str().ok_or("the account's file has no password")?.into();
        let server = |entry: &serde_json::Value| {
            let field = |name: &str| entry[name].as_str().map(str::to_string);
            let host = field("server")?;
            Some(Server {
                name: field("name")?,
                sni: field("sni").unwrap_or_else(|| host.clone()),
                host,
                port: entry["port"].as_u64()?.try_into().ok()?,
            })
        };
        let servers: Vec<_> = json["servers"].as_array().into_iter().flatten().filter_map(server).collect();
        if servers.is_empty() {
            return Err("the account's file has no servers".into());
        }
        let test_ca = json["test_ca"].as_str().and_then(|ca| STANDARD.decode(ca).ok());
        Ok(Self { servers, password, test_ca })
    }
}

/// Asks AliDNS itself: while the VPN is on, the usual way goes through it
pub fn address(host: &str) -> Option<Ipv4Addr> {
    if let Ok(address) = host.parse() {
        return Some(address);
    }
    let mut question = vec![0x4a, 0x7b, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in host.split('.') {
        question.push(label.len().try_into().ok().filter(|len| (1..64).contains(len))?);
        question.extend(label.as_bytes());
    }
    question.extend([0, 0, 1, 0, 1]);
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(NAME_SERVER).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(1500))).ok()?;
    let mut answer = [0; 1500];
    for _ in 0..3 {
        socket.send(&question).ok()?;
        if let Ok(len) = socket.recv(&mut answer) {
            if let Some(address) = first_address(&answer[..len], question.len()) {
                return Some(address);
            }
        }
    }
    None
}

/// The first A record after the question, which ends at `at`
fn first_address(message: &[u8], mut at: usize) -> Option<Ipv4Addr> {
    for _ in 0..u16::from_be_bytes([*message.get(6)?, *message.get(7)?]) {
        while !matches!(*message.get(at)?, 0 | 192..) {
            at += 1 + usize::from(message[at]);
        }
        at += if message[at] == 0 { 1 } else { 2 };
        let head = message.get(at..at + 10)?;
        let len = usize::from(u16::from_be_bytes([head[8], head[9]]));
        let data = message.get(at + 10..at + 10 + len)?;
        if head[..2] == [0, 1] {
            return Some(Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?));
        }
        at += 10 + len;
    }
    None
}

fn wait(hysteria: &mut Hysteria, most: Duration) {
    let events = libc::POLLIN | if hysteria.wants_write() { libc::POLLOUT } else { 0 };
    let mut fds = [libc::pollfd { fd: hysteria.socket().as_raw_fd(), events, revents: 0 }];
    let time = hysteria
        .deadline()
        .map_or(most, |deadline| deadline.saturating_duration_since(Instant::now()).min(most));
    unsafe { libc::poll(fds.as_mut_ptr(), 1, time.as_micros().div_ceil(1000) as i32) };
}

/// How long until the server took the account, and Mbit/s of a download of some seconds
/// (with `seconds` 0, none)
fn measure(account: &Account, server: &Server, seconds: u64, mbit: u32) -> Result<(Duration, f64), String> {
    let ip = address(&server.host).ok_or("its name has no address")?;
    let start = Instant::now();
    let mut hysteria = Hysteria::new(account, server, SocketAddr::from((ip, server.port)), mbit)?;
    let (mut opened, mut bytes, mut first) = (None, 0, None);
    loop {
        for news in hysteria.receive()? {
            match news {
                News::Connected(stream) => {
                    let request = format!("GET /__down?bytes=50000000 HTTP/1.1\r\nHost: {TEST_HOST}\r\n\r\n");
                    hysteria.write(stream, request.as_bytes());
                }
                News::Refused(_, why) => return Err(format!("it does not connect: {why}")),
                News::Readable(stream) => {
                    let (data, ended) = hysteria.read(stream, usize::MAX);
                    bytes += data.len();
                    if !data.is_empty() {
                        first.get_or_insert_with(Instant::now);
                    }
                    if ended {
                        return Err("the download ended".into());
                    }
                }
                _ => {}
            }
        }
        if hysteria.is_open() && opened.is_none() {
            opened = Some(start.elapsed());
            if seconds > 0 {
                hysteria.connect(&format!("{TEST_HOST}:80"));
            }
        }
        hysteria.transmit()?;
        let over = match opened {
            None if start.elapsed() > CONNECT_TIMEOUT => return Err("it does not answer".into()),
            None => false,
            Some(opened) => start.elapsed() > opened + Duration::from_secs(seconds),
        };
        if over {
            hysteria.close();
            let time = first.map_or(1.0, |first| first.elapsed().as_secs_f64().max(0.5));
            return Ok((opened.unwrap_or_default(), bytes as f64 * 8.0 / 1e6 / time));
        }
        wait(&mut hysteria, Duration::from_millis(100));
    }
}

/// The server that takes the account first, of the fast ones. Not in Hong Kong: ChatGPT, Claude and
/// Gemini do not serve it.
pub fn quickest(account: &Account) -> Option<Server> {
    let fast = |server: &&Server| server.name.contains("超高速") && !server.name.contains("Hong Kong");
    let mut servers: Vec<_> = account.servers.iter().filter(fast).collect();
    if servers.is_empty() {
        servers = account.servers.iter().take(MAX_RACE).collect();
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for server in servers {
            let sender = sender.clone();
            scope.spawn(move || {
                if let Ok((time, _)) = measure(account, server, 0, 0) {
                    let _ = sender.send((time, server.clone()));
                }
            });
        }
        drop(sender);
        receiver.iter().min_by_key(|(time, _)| *time).map(|(_, server)| server)
    })
}

/// Tries the servers whose names have `part`, some at the same time, and prints a line for each
pub fn try_all(account: &Account, part: &str, seconds: u64, mbit: u32, at_once: usize) {
    let left = Mutex::new(account.servers.iter().filter(|server| server.name.contains(part)));
    std::thread::scope(|scope| {
        for _ in 0..at_once {
            scope.spawn(|| loop {
                let Some(server) = left.lock().unwrap().next() else {
                    return;
                };
                match measure(account, server, seconds, mbit) {
                    Ok((time, speed)) => println!("{:5} ms {speed:6.2} Mbit/s  {}", time.as_millis(), server.name),
                    Err(why) => println!("   --                 {}: {why}", server.name),
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts() {
        let text = r#"{"password":"p","servers":[{"name":"A","server":"a.example","port":443,"sni":"b.example"},
            {"name":"B","server":"1.2.3.4","port":5},{"name":"no port","server":"x"}]}"#;
        let account = Account::parse(text).unwrap();
        assert_eq!(account.servers.len(), 2);
        assert_eq!(account.servers[1].sni, "1.2.3.4");
        assert!(Account::parse(r#"{"password":"p","servers":[]}"#).is_err());
        assert!(!Account::parse(r#"{"password":"secret"#).err().unwrap().contains("secret"));
    }

    #[test]
    fn an_address_after_another_name() {
        let mut message = vec![0, 0, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0, 1, b'a', 0, 0, 1, 0, 1];
        let question = message.len();
        message.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 3, 1, b'b', 0]);
        message.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 1, 2, 3, 4]);
        assert_eq!(first_address(&message, question), Some(Ipv4Addr::new(1, 2, 3, 4)));
        assert_eq!(first_address(&message[..message.len() - 1], question), None);
    }
}
