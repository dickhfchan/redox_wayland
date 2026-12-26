//! Name lookups while the tunnel is on: programs ask 127.0.0.1, and this asks Cloudflare through
//! the tunnel, or AliDNS for sites in China (with "China direct"), which then give their servers
//! in China.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WORLD: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
const CHINA: Ipv4Addr = Ipv4Addr::new(223, 5, 5, 5);
const TICK: Duration = Duration::from_millis(300);
/// A packet may be lost: a question without an answer is sent again after this, three times in all
const RETRY: Duration = Duration::from_millis(1200);
const TRIES: u32 = 3;
const MAX_PENDING: usize = 1024;

pub struct Domains(HashSet<String>);

impl Domains {
    pub fn parse(text: &str) -> Self {
        let lines = text.lines().map(str::trim);
        Self(
            lines
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_ascii_lowercase)
                .collect(),
        )
    }

    /// Whether the name is one of these or below one
    fn has(&self, name: &str) -> bool {
        let below = name.match_indices('.').map(|(at, _)| &name[at + 1..]);
        std::iter::once(name).chain(below).any(|name| self.0.contains(name))
    }
}

/// The name that a message asks for, in lower case
fn question_name(message: &[u8]) -> Option<String> {
    let questions = u16::from_be_bytes([*message.get(4)?, *message.get(5)?]);
    if questions == 0 {
        return None;
    }
    let (mut at, mut name) = (12, String::new());
    loop {
        let len = usize::from(*message.get(at)?);
        if len == 0 {
            return Some(name.to_ascii_lowercase());
        }
        if len > 63 {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(message.get(at + 1..at + 1 + len)?));
        at += 1 + len;
    }
}

struct Pending {
    client: SocketAddr,
    id: [u8; 2],
    question: Vec<u8>,
    to_china: bool,
    sent: Instant,
    tries: u32,
}

pub struct Forwarder {
    listener: UdpSocket,
    /// To `WORLD` and to `CHINA`
    servers: [UdpSocket; 2],
    domains: Domains,
    china_direct: Arc<AtomicBool>,
    pending: HashMap<u16, Pending>,
    next_id: u16,
}

fn connected(server: SocketAddr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(server)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

impl Forwarder {
    pub fn new(domains: Domains, china_direct: Arc<AtomicBool>) -> io::Result<Self> {
        let listener = UdpSocket::bind("127.0.0.1:53")?;
        Self::with(listener, [(WORLD, 53).into(), (CHINA, 53).into()], domains, china_direct)
    }

    fn with(
        listener: UdpSocket,
        servers: [SocketAddr; 2],
        domains: Domains,
        china_direct: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |time| time.subsec_nanos() as u16);
        Ok(Self {
            listener,
            servers: [connected(servers[0])?, connected(servers[1])?],
            domains,
            china_direct,
            pending: HashMap::new(),
            next_id: seed,
        })
    }

    pub fn run(mut self, stop: &AtomicBool) {
        while !stop.load(Ordering::Relaxed) {
            let sockets = [&self.listener, &self.servers[0], &self.servers[1]];
            let mut fds = sockets.map(|socket| libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, TICK.as_millis() as i32) };
            self.take_questions();
            self.take_answers();
            self.ask_again(Instant::now());
        }
    }

    fn take_questions(&mut self) {
        let mut buffer = [0; 1500];
        while let Ok((len, client)) = self.listener.recv_from(&mut buffer) {
            let question = &buffer[..len];
            if len < 12 || self.pending.len() >= MAX_PENDING {
                continue;
            }
            let to_china = self.china_direct.load(Ordering::Relaxed)
                && question_name(question).is_some_and(|name| self.domains.has(&name));
            // Two programs may use the same number at the same time
            while self.pending.contains_key(&self.next_id) {
                self.next_id = self.next_id.wrapping_add(1);
            }
            let number = self.next_id;
            self.next_id = self.next_id.wrapping_mul(25_173).wrapping_add(13_849);
            let id = [question[0], question[1]];
            let question = [&number.to_be_bytes(), &question[2..]].concat();
            let _ = self.servers[usize::from(to_china)].send(&question);
            let sent = Instant::now();
            let pending = Pending { client, id, question, to_china, sent, tries: 1 };
            self.pending.insert(number, pending);
        }
    }

    fn take_answers(&mut self) {
        let mut buffer = [0; 4096];
        for (from_china, server) in self.servers.iter().enumerate() {
            // An error: nothing there, or that nobody listens
            while let Ok(len) = server.recv(&mut buffer) {
                if len < 12 {
                    continue;
                }
                let number = u16::from_be_bytes([buffer[0], buffer[1]]);
                let asked = |pending: &Pending| {
                    usize::from(pending.to_china) == from_china
                        && question_name(&buffer[..len]) == question_name(&pending.question)
                };
                if !self.pending.get(&number).is_some_and(asked) {
                    continue;
                }
                if let Some(pending) = self.pending.remove(&number) {
                    buffer[..2].copy_from_slice(&pending.id);
                    let _ = self.listener.send_to(&buffer[..len], pending.client);
                }
            }
        }
    }

    fn ask_again(&mut self, now: Instant) {
        let servers = &self.servers;
        self.pending.retain(|_, pending| {
            if now.duration_since(pending.sent) < RETRY {
                return true;
            }
            if pending.tries == TRIES {
                return false;
            }
            pending.tries += 1;
            pending.sent = now;
            let _ = servers[usize::from(pending.to_china)].send(&pending.question);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(id: u16, name: &str) -> Vec<u8> {
        let mut message = [&id.to_be_bytes()[..], &[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]].concat();
        for label in name.split('.') {
            message.push(label.len() as u8);
            message.extend(label.as_bytes());
        }
        message.extend([0, 0, 1, 0, 1]);
        message
    }

    #[test]
    fn names_and_domains() {
        let domains = Domains::parse("# a comment\ncn\nqq.com\n");
        let has = |name: &str| domains.has(&question_name(&question(1, name)).unwrap());
        assert!(has("cn") && has("www.gov.CN") && has("QQ.com") && has("a.b.qq.com"));
        assert!(!has("example.com") && !has("notqq.com") && !has("qq.com.evil.net"));
        assert_eq!(question_name(&question(1, "a.bc")[..14]), None, "cut off");
        assert_eq!(question_name(&[0; 12]), None);
    }

    #[test]
    fn questions_go_to_the_right_server_and_answers_come_back() {
        let bind = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let (listener, world, china) = (bind(), bind(), bind());
        let address = listener.local_addr().unwrap();
        for socket in [&world, &china] {
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        let servers = [world.local_addr().unwrap(), china.local_addr().unwrap()];
        let direct = Arc::new(AtomicBool::new(true));
        let forwarder =
            Forwarder::with(listener, servers, Domains::parse("cn"), Arc::clone(&direct)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopper = Arc::clone(&stop);
        let thread = std::thread::spawn(move || forwarder.run(&stopper));

        let mut buffer = [0; 1500];
        let mut ask = |name: &str, server: &UdpSocket, lost: bool| {
            let client = bind();
            client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            client.send_to(&question(7, name), address).unwrap();
            if lost {
                server.recv_from(&mut buffer).unwrap();
            }
            let (len, from) = server.recv_from(&mut buffer).unwrap();
            assert_eq!(question_name(&buffer[..len]).unwrap(), name);
            // One for another question is not taken
            server.send_to(&[&buffer[..2], &question(0, "other.net")[2..]].concat(), from).unwrap();
            let answer = [&buffer[..len], b"answer"].concat();
            server.send_to(&answer, from).unwrap();
            let len = client.recv(&mut buffer).unwrap();
            assert_eq!(buffer[..2], [0, 7], "the program's own number");
            assert!(buffer[..len].ends_with(b"answer"));
        };
        ask("example.com", &world, false);
        ask("baidu.cn", &china, false);
        ask("lost.org", &world, true);
        direct.store(false, Ordering::Relaxed);
        ask("baidu.cn", &world, false);
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
    }
}
