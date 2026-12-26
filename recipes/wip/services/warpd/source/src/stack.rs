//! Between the packets of the network stack and Hysteria2, which knows only connections: each TCP
//! connection ends here (smoltcp) and goes on as a stream, and UDP packets as datagrams.
//!
//! So what is lost on the way is QUIC's to repeat, and programs never see it.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn_proto::StreamId;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant as Time;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpListenEndpoint};

use crate::hysteria::{Hysteria, News, UdpAnswers};
use crate::servers::{Account, Server};
use crate::tunnel::TUNNEL_MTU;

/// Our end of the tunnel in the network stack
pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(172, 19, 0, 1);
/// smoltcp's own address: it takes the packets for all others too
const GATEWAY: Ipv4Addr = Ipv4Addr::new(172, 19, 0, 2);
const TO_SERVER: usize = 128 * 1024;
const FROM_SERVER: usize = 256 * 1024;
const MAX_FLOWS: usize = 600;
const UDP_IDLE: Duration = Duration::from_secs(90);
/// Bytes that `send` takes at a time. There is no queue to fill: connections wait by themselves
const ROOM: usize = 64 * 1024;
/// The largest packet that the network stack's tunnel takes
const MAX_PACKET: usize = 1486;
const HTTPS: u16 = 443;

const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMP: u8 = 1;

#[derive(Default)]
struct Queues {
    incoming: VecDeque<Vec<u8>>,
    outgoing: VecDeque<Vec<u8>>,
}

struct Incoming(Vec<u8>);
struct Outgoing<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Incoming {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Outgoing<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.push_back(packet);
        result
    }
}

impl Device for Queues {
    type RxToken<'a> = Incoming;
    type TxToken<'a> = Outgoing<'a>;

    fn receive(&mut self, _: Time) -> Option<(Incoming, Outgoing<'_>)> {
        let packet = self.incoming.pop_front()?;
        Some((Incoming(packet), Outgoing(&mut self.outgoing)))
    }

    fn transmit(&mut self, _: Time) -> Option<Outgoing<'_>> {
        Some(Outgoing(&mut self.outgoing))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = TUNNEL_MTU;
        capabilities
    }
}

/// Of an IPv4 packet with TCP or UDP, not in fragments
struct Head<'a> {
    protocol: u8,
    from: SocketAddrV4,
    to: SocketAddrV4,
    /// From the TCP or UDP header on
    body: &'a [u8],
}

fn head(packet: &[u8]) -> Option<Head<'_>> {
    let start = usize::from(packet.first()? & 15) * 4;
    let body = packet.get(start.max(20)..)?;
    let fragment = u16::from_be_bytes([packet[6], packet[7]]) & 0x3fff != 0;
    if packet[0] >> 4 != 4 || fragment || body.len() < 8 {
        return None;
    }
    let address = |at: usize| Ipv4Addr::new(packet[at], packet[at + 1], packet[at + 2], packet[at + 3]);
    let port = |at: usize| u16::from_be_bytes([body[at], body[at + 1]]);
    Some(Head {
        protocol: packet[9],
        from: SocketAddrV4::new(address(12), port(0)),
        to: SocketAddrV4::new(address(16), port(2)),
        body,
    })
}

fn is_first(head: &Head) -> bool {
    head.protocol == TCP && head.body.get(13).is_some_and(|flags| flags & 0x12 == 0x02)
}

fn sum(parts: &[&[u8]]) -> u16 {
    let mut sum: u32 = 0;
    for part in parts {
        for pair in part.chunks(2) {
            sum += u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)]));
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn ipv4(protocol: u8, from: Ipv4Addr, to: Ipv4Addr, body: &[u8]) -> Vec<u8> {
    let len = (20 + body.len()) as u16;
    let mut packet = vec![0x45, 0];
    packet.extend(len.to_be_bytes());
    packet.extend([0, 0, 0x40, 0, 64, protocol, 0, 0]);
    packet.extend(from.octets());
    packet.extend(to.octets());
    let check = sum(&[&packet]);
    packet[10..12].copy_from_slice(&check.to_be_bytes());
    packet.extend(body);
    packet
}

fn udp_packet(from: SocketAddrV4, to: SocketAddrV4, data: &[u8]) -> Vec<u8> {
    let len = ((8 + data.len()) as u16).to_be_bytes();
    let mut body = [&from.port().to_be_bytes()[..], &to.port().to_be_bytes(), &len, &[0, 0], data].concat();
    let check = sum(&[&from.ip().octets(), &to.ip().octets(), &[0, UDP], &len, &body]);
    let check = if check == 0 { 0xffff } else { check };
    body[6..8].copy_from_slice(&check.to_be_bytes());
    ipv4(UDP, *from.ip(), *to.ip(), &body)
}

/// "Nobody is at this port", as the answer to a packet
fn unreachable(packet: &[u8], head: &Head) -> Vec<u8> {
    let mut body = vec![3, 3, 0, 0, 0, 0, 0, 0];
    body.extend(&packet[..packet.len().min(28)]);
    let check = sum(&[&body]);
    body[2..4].copy_from_slice(&check.to_be_bytes());
    ipv4(ICMP, *head.to.ip(), *head.from.ip(), &body)
}

/// A TCP connection of a program's
struct Flow {
    from: SocketAddrV4,
    to: SocketAddrV4,
    /// `None`: the server has yet to be asked
    stream: Option<StreamId>,
    /// The program sends nothing more, and the server knows
    finished: bool,
    /// The server sends nothing more
    ended: bool,
}

struct UdpFlow {
    session: u32,
    used: Instant,
}

/// All of it: takes and gives packets, as `Tunnel` does
pub struct Proxy {
    hysteria: Hysteria,
    interface: Interface,
    queues: Queues,
    sockets: SocketSet<'static>,
    flows: HashMap<SocketHandle, Flow>,
    handles: HashMap<(SocketAddrV4, SocketAddrV4), SocketHandle>,
    udp: HashMap<SocketAddrV4, UdpFlow>,
    sessions: HashMap<u32, SocketAddrV4>,
    next_session: u32,
    answers: UdpAnswers,
    start: Instant,
    cleaned: Instant,
}

impl Proxy {
    pub fn new(account: &Account, server: &Server, remote: SocketAddr, mbit: u32) -> Result<Self, String> {
        let mut queues = Queues::default();
        let mut interface = Interface::new(Config::new(HardwareAddress::Ip), &mut queues, Time::ZERO);
        interface.update_ip_addrs(|addresses| {
            let _ = addresses.push(IpCidr::new(IpAddress::Ipv4(GATEWAY), 32));
        });
        let _ = interface.routes_mut().add_default_ipv4_route(GATEWAY);
        interface.set_any_ip(true);
        let now = Instant::now();
        Ok(Self {
            hysteria: Hysteria::new(account, server, remote, mbit)?,
            interface,
            queues,
            sockets: SocketSet::new(Vec::new()),
            flows: HashMap::new(),
            handles: HashMap::new(),
            udp: HashMap::new(),
            sessions: HashMap::new(),
            next_session: 1,
            answers: UdpAnswers::default(),
            start: now,
            cleaned: now,
        })
    }

    fn now(&self) -> Time {
        Time::from_micros(self.start.elapsed().as_micros() as i64)
    }

    fn poll(&mut self) {
        let now = self.now();
        self.interface.poll(now, &mut self.queues, &mut self.sockets);
    }

    pub fn socket(&self) -> &UdpSocket {
        self.hysteria.socket()
    }

    pub fn is_open(&self) -> bool {
        self.hysteria.is_open()
    }

    pub fn wants_write(&self) -> bool {
        self.hysteria.wants_write()
    }

    pub fn room(&self) -> usize {
        ROOM
    }

    pub fn deadline(&mut self) -> Option<Instant> {
        let now = self.now();
        let ours = self.interface.poll_delay(now, &self.sockets).map(|delay| Instant::now() + delay.into());
        [self.hysteria.deadline(), ours].into_iter().flatten().min()
    }

    pub fn close(&mut self) {
        self.hysteria.close();
    }

    /// A packet from a program
    pub fn send(&mut self, packet: &[u8]) {
        let Some(head) = head(packet) else {
            return;
        };
        match head.protocol {
            TCP => {
                if is_first(&head) && !self.handles.contains_key(&(head.from, head.to)) {
                    self.listen(head.from, head.to);
                }
                self.queues.incoming.push_back(packet.to_vec());
                // Now: a socket that listens would take the next connection to the same place
                if is_first(&head) {
                    self.poll();
                }
            }
            // HTTP/3, for which browsers use HTTP/2 if it does not work: that is faster here, as
            // what is lost is then repeated by one, not two
            UDP if head.to.port() == HTTPS => {
                self.queues.outgoing.push_back(unreachable(packet, &head));
            }
            UDP => {
                let (used, next) = (Instant::now(), &mut self.next_session);
                let flow = self.udp.entry(head.from).or_insert_with(|| {
                    let session = *next;
                    *next = next.wrapping_add(1);
                    self.sessions.insert(session, head.from);
                    UdpFlow { session, used }
                });
                flow.used = used;
                self.hysteria.send_udp(flow.session, &head.to.to_string(), &head.body[8..]);
            }
            _ => {}
        }
    }

    fn listen(&mut self, from: SocketAddrV4, to: SocketAddrV4) {
        // Without a socket the program is told that nobody is there
        if self.flows.len() >= MAX_FLOWS {
            return;
        }
        let buffer = |len| tcp::SocketBuffer::new(vec![0; len]);
        let mut socket = tcp::Socket::new(buffer(TO_SERVER), buffer(FROM_SERVER));
        socket.set_nagle_enabled(false);
        let there = IpListenEndpoint { addr: Some(IpAddress::Ipv4(*to.ip())), port: to.port() };
        if socket.listen(there).is_err() {
            return;
        }
        let handle = self.sockets.add(socket);
        self.handles.insert((from, to), handle);
        self.flows.insert(handle, Flow { from, to, stream: None, finished: false, ended: false });
    }

    /// The next packet for a program
    pub fn receive(&mut self) -> Option<Bytes> {
        self.queues.outgoing.pop_front().map(Bytes::from)
    }

    pub fn drive(&mut self) -> Result<(), String> {
        for news in self.hysteria.receive()? {
            // What can be read or written is looked at below, for all. A server that takes nothing
            // more may still send: `write` tells of it.
            let News::Refused(stream, _) = news else {
                continue;
            };
            let flow = self.flows.iter().find(|(_, flow)| flow.stream == Some(stream));
            if let Some((&handle, _)) = flow {
                self.sockets.get_mut::<tcp::Socket>(handle).abort();
            }
        }
        while let Some((session, from, data)) = self.hysteria.receive_udp(&mut self.answers) {
            if let (Some(&to), Ok(from)) = (self.sessions.get(&session), from.parse()) {
                if data.len() + 28 <= MAX_PACKET {
                    self.queues.outgoing.push_back(udp_packet(from, to, &data));
                }
            }
        }
        self.poll();
        if self.is_open() {
            self.move_data();
            // What was just put into the sockets
            self.poll();
        }
        self.clean();
        self.hysteria.transmit()
    }

    fn move_data(&mut self) {
        for (&handle, flow) in &mut self.flows {
            let socket = self.sockets.get_mut::<tcp::Socket>(handle);
            if !socket.is_open() || matches!(socket.state(), tcp::State::Listen | tcp::State::SynReceived) {
                continue;
            }
            let Some(stream) = flow.stream.or_else(|| self.hysteria.connect(&flow.to.to_string())) else {
                socket.abort();
                continue;
            };
            flow.stream = Some(stream);
            // Before the answer to the request: it saves the time of a round trip
            while socket.can_recv() && !flow.finished {
                let taken = socket.recv(|data| {
                    let taken = self.hysteria.write(stream, data);
                    // Nobody wants it any more
                    (taken.unwrap_or(data.len()), taken)
                });
                match taken {
                    Ok(Some(1..)) => {}
                    Ok(None) => {}
                    Ok(Some(0)) | Err(_) => break,
                }
            }
            if !socket.may_recv() && !socket.can_recv() && !flow.finished {
                flow.finished = true;
                self.hysteria.finish(stream);
            }
            while !flow.ended && socket.can_send() && self.hysteria.is_connected(stream) {
                let room = socket.send_capacity() - socket.send_queue();
                let (data, ended) = self.hysteria.read(stream, room);
                let _ = socket.send_slice(&data);
                if ended {
                    flow.ended = true;
                    socket.close();
                }
                if data.is_empty() {
                    break;
                }
            }
        }
    }

    fn clean(&mut self) {
        let over: Vec<_> = self
            .flows
            .keys()
            .copied()
            .filter(|&handle| {
                let state = self.sockets.get::<tcp::Socket>(handle).state();
                // The other end is on this computer: no packet of this connection comes late
                matches!(state, tcp::State::Closed | tcp::State::TimeWait | tcp::State::Listen)
            })
            .collect();
        for handle in over {
            if let Some(flow) = self.flows.remove(&handle) {
                self.handles.remove(&(flow.from, flow.to));
                self.sockets.remove(handle);
                if let Some(stream) = flow.stream.filter(|_| !(flow.finished && flow.ended)) {
                    self.hysteria.reset(stream);
                }
            }
        }
        if self.cleaned.elapsed() > UDP_IDLE / 3 {
            self.cleaned = Instant::now();
            let sessions = &mut self.sessions;
            self.udp.retain(|_, flow| {
                let keep = flow.used.elapsed() < UDP_IDLE;
                if !keep {
                    sessions.remove(&flow.session);
                }
                keep
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_packets_are_whole_and_right() {
        let from = SocketAddrV4::new(Ipv4Addr::new(1, 1, 1, 1), 53);
        let to = SocketAddrV4::new(ADDRESS, 4000);
        let packet = udp_packet(from, to, b"odd");
        let head = head(&packet).unwrap();
        assert_eq!((head.protocol, head.from, head.to, &head.body[8..]), (UDP, from, to, &b"odd"[..]));
        assert_eq!(sum(&[&packet[..20]]), 0);
        assert_eq!(sum(&[&packet[12..20], &[0, UDP], &11u16.to_be_bytes(), head.body]), 0);
        let answer = unreachable(&packet, &head);
        assert_eq!((answer[9], sum(&[&answer[20..]])), (ICMP, 0));
        assert_eq!(&answer[16..20], from.ip().octets());
    }

    #[test]
    fn broken_packets_are_nothing() {
        let packet = udp_packet(SocketAddrV4::new(ADDRESS, 1), SocketAddrV4::new(GATEWAY, 2), b"");
        assert!(head(&packet).is_some());
        for len in 0..packet.len() {
            assert!(head(&packet[..len]).is_none(), "{len}");
        }
        let mut fragment = packet.clone();
        fragment[6] = 0x20;
        assert!(head(&fragment).is_none());
    }
}
