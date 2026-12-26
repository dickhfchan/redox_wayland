//! Hysteria2 (v2.hysteria.network/docs/developers/Protocol): after an HTTP/3 request with a
//! password, each TCP connection is a stream of a QUIC connection, and UDP goes in datagrams.
//!
//! The server is told how fast this line is, and then sends at that speed also when packets are
//! lost. On a line that loses one in ten, that is what makes it usable.

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn_proto::congestion::BbrConfig;
use quinn_proto::crypto::rustls::QuicClientConfig;
use quinn_proto::{ClientConfig, Dir, Event, StreamEvent, StreamId, TransportConfig, VarInt};

use crate::h3::{self, put_varint, take_varint};
use crate::quic::{explain, Quic};
use crate::servers::{Account, Server};

const TCP_REQUEST: u64 = 0x401;
/// The answer to the password: "233 HyOK"
const STATUS_OK: u16 = 233;
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT_MS: u32 = 30_000;
/// What may be on its way: at 50 Mbit/s and 300 ms it is 2 MB, and as much again waits for what
/// was lost
const STREAM_WINDOW: u32 = 6 * 1024 * 1024;
const WINDOW: u32 = 24 * 1024 * 1024;
const DATAGRAMS: usize = 2 * 1024 * 1024;
/// More than this before the end of an answer is no answer
const MAX_ANSWER: usize = 16 * 1024;

#[derive(Debug, PartialEq)]
pub enum News {
    /// The server connected this stream, or could not
    Connected(StreamId),
    Refused(StreamId, String),
    /// There may be something to read
    Readable(StreamId),
    /// There may be room to write again
    Writable(StreamId),
}

enum Stage {
    /// Until the QUIC connection is there
    Connecting,
    Asked { stream: StreamId, answer: Vec<u8> },
    Open,
}

pub struct Hysteria {
    quic: Quic,
    stage: Stage,
    password: String,
    /// Bytes per second that this line can receive
    speed: u64,
    /// The request's stream, which is not a connection's
    request: Option<StreamId>,
    /// Streams without an answer yet, and what came of it
    waiting: HashMap<StreamId, Vec<u8>>,
    news: Vec<News>,
}

fn client_config(account: &Account) -> Result<ClientConfig, String> {
    #[allow(deprecated, reason = "as in tunnel.rs")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(ca) = &account.test_ca {
        roots.add(ca.clone().into()).map_err(|why| why.to_string())?;
    }
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|why| why.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let quic = QuicClientConfig::try_from(tls).map_err(|why| why.to_string())?;
    let mut transport = TransportConfig::default();
    transport
        .keep_alive_interval(Some(KEEP_ALIVE))
        .max_idle_timeout(Some(VarInt::from_u32(IDLE_TIMEOUT_MS).into()))
        .stream_receive_window(VarInt::from_u32(STREAM_WINDOW))
        .receive_window(VarInt::from_u32(WINDOW))
        .datagram_receive_buffer_size(Some(DATAGRAMS))
        .datagram_send_buffer_size(DATAGRAMS)
        // Cubic, the default, takes each lost packet for a full line
        .congestion_controller_factory(Arc::new(BbrConfig::default()))
        .enable_segmentation_offload(false);
    let mut client = ClientConfig::new(Arc::new(quic));
    client.transport_config(Arc::new(transport));
    Ok(client)
}

/// "host:port" and nothing as padding
fn tcp_request(address: &str) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, TCP_REQUEST);
    put_varint(&mut out, address.len() as u64);
    out.extend(address.as_bytes());
    put_varint(&mut out, 0);
    out
}

/// How the server answered, and how long that is; `None`: it is not there whole
fn tcp_answer(mut data: &[u8]) -> Option<(Result<(), String>, usize)> {
    let all = data.len();
    let (&status, rest) = data.split_first()?;
    data = rest;
    let len = usize::try_from(take_varint(&mut data)?).ok()?;
    let (message, rest) = data.split_at_checked(len)?;
    data = rest;
    let padding = usize::try_from(take_varint(&mut data)?).ok()?;
    let rest = data.get(padding..)?;
    let result = if status == 0 { Ok(()) } else { Err(String::from_utf8_lossy(message).into_owned()) };
    Some((result, all - rest.len()))
}

/// Not in parts: a packet from the tunnel (1280 bytes) nearly always fits, and is dropped if not
fn udp_message(session: u32, address: &str, data: &[u8]) -> Vec<u8> {
    let mut out = session.to_be_bytes().to_vec();
    out.extend([0, 0, 0, 1]);
    put_varint(&mut out, address.len() as u64);
    out.extend(address.as_bytes());
    out.extend(data);
    out
}

struct Part<'a> {
    session: u32,
    /// Whom it came from
    address: &'a str,
    packet: u16,
    number: u8,
    count: u8,
    data: &'a [u8],
}

fn udp_part(message: &[u8]) -> Option<Part<'_>> {
    let (head, mut rest) = message.split_at_checked(8)?;
    let len = usize::try_from(take_varint(&mut rest)?).ok()?;
    let (address, data) = rest.split_at_checked(len)?;
    let address = std::str::from_utf8(address).ok()?;
    let session = u32::from_be_bytes(head[..4].try_into().ok()?);
    let packet = u16::from_be_bytes([head[4], head[5]]);
    (head[6] < head[7]).then_some(Part { session, address, packet, number: head[6], count: head[7], data })
}

/// Puts packets together that came in parts. Only the newest of each session: the parts of one
/// come right after each other.
#[derive(Default)]
struct Parts(HashMap<u32, (u16, Vec<Option<Vec<u8>>>)>);

impl Parts {
    fn take(&mut self, part: &Part) -> Option<Vec<u8>> {
        if part.count == 1 {
            return Some(part.data.to_vec());
        }
        let entry = self.0.entry(part.session).or_default();
        if entry.0 != part.packet || entry.1.len() != usize::from(part.count) {
            *entry = (part.packet, vec![None; part.count.into()]);
        }
        entry.1[usize::from(part.number)] = Some(part.data.to_vec());
        if entry.1.iter().any(Option::is_none) {
            return None;
        }
        let (_, parts) = self.0.remove(&part.session)?;
        Some(parts.into_iter().flatten().flatten().collect())
    }
}

#[derive(Default)]
pub struct UdpAnswers(Parts);

impl Hysteria {
    pub fn new(account: &Account, server: &Server, remote: SocketAddr, mbit: u32) -> Result<Self, String> {
        Ok(Self {
            quic: Quic::new(client_config(account)?, remote, &server.sni)?,
            stage: Stage::Connecting,
            password: account.password.clone(),
            speed: u64::from(mbit) * 125_000,
            request: None,
            waiting: HashMap::new(),
            news: Vec::new(),
        })
    }

    pub fn socket(&self) -> &UdpSocket {
        self.quic.socket()
    }

    pub fn is_open(&self) -> bool {
        matches!(self.stage, Stage::Open)
    }

    pub fn deadline(&mut self) -> Option<Instant> {
        self.quic.deadline()
    }

    pub fn wants_write(&self) -> bool {
        self.quic.wants_write()
    }

    /// Takes what came and does what is due; `transmit` has to follow
    pub fn receive(&mut self) -> Result<Vec<News>, String> {
        self.quic.receive()?;
        while let Some(event) = self.quic.poll() {
            match event {
                Event::Connected => self.ask(),
                Event::ConnectionLost { reason } => self.quic.fail(explain(&reason)),
                Event::Stream(StreamEvent::Opened { dir: Dir::Uni }) => {
                    while let Some(stream) = self.quic.connection.streams().accept(Dir::Uni) {
                        self.quic.read(stream, usize::MAX);
                    }
                }
                Event::Stream(StreamEvent::Readable { id }) => self.readable(id),
                Event::Stream(StreamEvent::Writable { id }) => self.news.push(News::Writable(id)),
                _ => {}
            }
        }
        Ok(std::mem::take(&mut self.news))
    }

    pub fn transmit(&mut self) -> Result<(), String> {
        self.quic.transmit()
    }

    pub fn close(&mut self) {
        self.quic.close();
    }

    fn ask(&mut self) {
        let control = self.quic.connection.streams().open(Dir::Uni);
        let stream = self.quic.connection.streams().open(Dir::Bi);
        let request = h3::hysteria_request(&self.password, self.speed);
        let sent = control.zip(stream).filter(|&(control, stream)| {
            let settings = h3::plain_control_stream();
            matches!(self.quic.connection.send_stream(control).write(&settings), Ok(len) if len == settings.len())
                && matches!(self.quic.connection.send_stream(stream).write(&request), Ok(len) if len == request.len())
                && self.quic.connection.send_stream(stream).finish().is_ok()
        });
        match sent {
            Some((_, stream)) => {
                self.request = Some(stream);
                self.stage = Stage::Asked { stream, answer: Vec::new() };
            }
            None => self.quic.fail("the server lets no request be sent".into()),
        }
    }

    fn readable(&mut self, stream: StreamId) {
        if stream.dir() == Dir::Uni {
            self.quic.read(stream, usize::MAX);
            return;
        }
        if let Stage::Asked { stream: request, answer } = &mut self.stage {
            if *request == stream {
                let (data, ended) = self.quic.read(stream, usize::MAX);
                answer.extend(data);
                match h3::response_status(answer) {
                    Some(Ok(STATUS_OK)) => self.stage = Stage::Open,
                    Some(Ok(status)) => {
                        self.quic.fail(format!("the server does not take the account (HTTP {status})"));
                    }
                    Some(Err(why)) => self.quic.fail(why),
                    None if ended => self.quic.fail("the server closed the request".into()),
                    None => {}
                }
            }
            return;
        }
        if self.request == Some(stream) {
            self.quic.read(stream, usize::MAX);
            return;
        }
        let Some(answer) = self.waiting.get_mut(&stream) else {
            self.news.push(News::Readable(stream));
            return;
        };
        // Byte by byte at the end: what follows the answer is the connection's, and is left there
        loop {
            let (data, ended) = self.quic.read(stream, 1);
            answer.extend(&data);
            if let Some((result, _)) = tcp_answer(answer) {
                self.waiting.remove(&stream);
                self.news.push(match result {
                    Ok(()) => News::Connected(stream),
                    Err(why) => News::Refused(stream, why),
                });
                self.news.push(News::Readable(stream));
                return;
            }
            if ended || answer.len() > MAX_ANSWER {
                self.waiting.remove(&stream);
                self.news.push(News::Refused(stream, "no answer".into()));
                return;
            }
            if data.is_empty() {
                return;
            }
        }
    }

    /// Asks for a TCP connection; `None`: there are too many
    pub fn connect(&mut self, address: &str) -> Option<StreamId> {
        let stream = self.quic.connection.streams().open(Dir::Bi)?;
        let request = tcp_request(address);
        match self.quic.connection.send_stream(stream).write(&request) {
            Ok(len) if len == request.len() => {
                self.waiting.insert(stream, Vec::new());
                Some(stream)
            }
            _ => {
                self.reset(stream);
                None
            }
        }
    }

    /// Whether the server answered that it is
    pub fn is_connected(&self, stream: StreamId) -> bool {
        !self.waiting.contains_key(&stream)
    }

    /// At most `max` bytes, and whether that was the end
    pub fn read(&mut self, stream: StreamId, max: usize) -> (Vec<u8>, bool) {
        self.quic.read(stream, max)
    }

    /// How much of it was taken; `None`: the other side takes nothing more
    pub fn write(&mut self, stream: StreamId, data: &[u8]) -> Option<usize> {
        match self.quic.connection.send_stream(stream).write(data) {
            Ok(len) => Some(len),
            Err(quinn_proto::WriteError::Blocked) => Some(0),
            Err(_) => None,
        }
    }

    pub fn finish(&mut self, stream: StreamId) {
        let _ = self.quic.connection.send_stream(stream).finish();
    }

    /// Gives a stream up, in both directions
    pub fn reset(&mut self, stream: StreamId) {
        self.waiting.remove(&stream);
        let _ = self.quic.connection.send_stream(stream).reset(VarInt::from_u32(0));
        let _ = self.quic.connection.recv_stream(stream).stop(VarInt::from_u32(0));
    }

    /// One that cannot go is dropped, as on any network
    pub fn send_udp(&mut self, session: u32, address: &str, data: &[u8]) {
        let message = udp_message(session, address, data);
        let _ = self.quic.connection.datagrams().send(Bytes::from(message), true);
    }

    pub fn receive_udp(&mut self, answers: &mut UdpAnswers) -> Option<(u32, String, Vec<u8>)> {
        loop {
            let message = self.quic.connection.datagrams().recv()?;
            if let Some(part) = udp_part(&message) {
                if let Some(data) = answers.0.take(&part) {
                    return Some((part.session, part.address.to_string(), data));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_has_the_address() {
        assert_eq!(tcp_request("a:80"), [0x44, 0x01, 4, b'a', b':', b'8', b'0', 0]);
    }

    #[test]
    fn answers_are_taken_when_whole() {
        let answer = [0, 2, b'o', b'k', 3, 9, 9, 9, b'H'];
        assert_eq!(tcp_answer(&answer), Some((Ok(()), 8)));
        for len in 0..8 {
            assert_eq!(tcp_answer(&answer[..len]), None);
        }
        assert_eq!(tcp_answer(&[1, 1, b'x', 0]), Some((Err("x".into()), 4)));
    }

    #[test]
    fn udp_comes_back_also_in_parts() {
        let message = udp_message(7, "1.1.1.1:53", b"data");
        let part = udp_part(&message).unwrap();
        assert_eq!((part.session, part.count, part.data), (7, 1, &b"data"[..]));
        assert!(udp_part(&message[..9]).is_none());
        let mut parts = Parts::default();
        let part = |packet, number, data| Part { session: 7, address: "", packet, number, count: 2, data };
        assert_eq!(parts.take(&part(1, 0, b"lost")), None);
        assert_eq!(parts.take(&part(2, 1, b"cd")), None);
        assert_eq!(parts.take(&part(2, 0, b"ab")), Some(b"abcd".to_vec()));
    }
}
