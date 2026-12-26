//! A QUIC connection (quinn-proto, which does no input or output itself) on a UDP socket: what
//! WARP and Hysteria2 have in common.

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use quinn_proto::{
    ClientConfig, Connection, ConnectionError, ConnectionHandle, DatagramEvent, Endpoint,
    EndpointConfig, Event, RandomConnectionIdGenerator, StreamId,
};

/// WARP ends some connections of clients with shorter ones ("protocol violation")
const CONNECTION_ID_LEN: usize = 20;
/// Packets taken from the socket before others get their turn
const BATCH: usize = 64;

pub struct Quic {
    socket: UdpSocket,
    remote: SocketAddr,
    endpoint: Endpoint,
    handle: ConnectionHandle,
    pub connection: Connection,
    /// Written, but the socket had no room for it
    unsent: Vec<u8>,
    failed: Option<String>,
}

pub fn endpoint_config() -> EndpointConfig {
    let mut config = EndpointConfig::default();
    config.cid_generator(|| Box::new(RandomConnectionIdGenerator::new(CONNECTION_ID_LEN)));
    config
}

impl Quic {
    pub fn new(client: ClientConfig, remote: SocketAddr, name: &str) -> Result<Self, String> {
        let open = || -> io::Result<UdpSocket> {
            let socket = UdpSocket::bind("0.0.0.0:0")?;
            socket.connect(remote)?;
            socket.set_nonblocking(true)?;
            Ok(socket)
        };
        let socket = open().map_err(|why| format!("no UDP socket: {why}"))?;
        let mut endpoint = Endpoint::new(Arc::new(endpoint_config()), None, true, None);
        let (handle, connection) =
            endpoint.connect(Instant::now(), client, remote, name).map_err(|why| why.to_string())?;
        Ok(Self { socket, remote, endpoint, handle, connection, unsent: Vec::new(), failed: None })
    }

    pub fn socket(&self) -> &UdpSocket {
        &self.socket
    }

    /// When `receive` has to be called again if nothing comes before
    pub fn deadline(&mut self) -> Option<Instant> {
        self.connection.poll_timeout()
    }

    /// Whether `transmit` waits for the socket to have room
    pub fn wants_write(&self) -> bool {
        !self.unsent.is_empty()
    }

    /// Takes what came and does what is due
    pub fn receive(&mut self) -> Result<(), String> {
        let mut buffer = [0; 2048];
        for _ in 0..BATCH {
            match self.socket.recv(&mut buffer) {
                Ok(len) => self.take(&buffer[..len]),
                Err(why) if why.kind() == ErrorKind::WouldBlock => break,
                // An answer that nobody is at the port, for example: the timeout tells
                Err(why) if why.kind() == ErrorKind::ConnectionRefused => break,
                Err(why) if why.kind() == ErrorKind::Interrupted => {}
                Err(why) => return Err(format!("the network failed: {why}")),
            }
        }
        let now = Instant::now();
        if self.deadline().is_some_and(|deadline| deadline <= now) {
            self.connection.handle_timeout(now);
        }
        Ok(())
    }

    fn take(&mut self, data: &[u8]) {
        let (now, mut answer) = (Instant::now(), Vec::new());
        let event = self.endpoint.handle(now, self.remote, None, None, BytesMut::from(data), &mut answer);
        if let Some(DatagramEvent::ConnectionEvent(_, event)) = event {
            self.connection.handle_event(event);
        }
    }

    /// What happened, one after the other
    pub fn poll(&mut self) -> Option<Event> {
        while let Some(event) = self.connection.poll_endpoint_events() {
            if let Some(event) = self.endpoint.handle_event(self.handle, event) {
                self.connection.handle_event(event);
            }
        }
        self.connection.poll()
    }

    /// Sends what there is to send, and tells of a failure
    pub fn transmit(&mut self) -> Result<(), String> {
        self.send(Instant::now())?;
        match self.failed.take() {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    fn send(&mut self, now: Instant) -> Result<(), String> {
        loop {
            if self.unsent.is_empty()
                && self.connection.poll_transmit(now, 1, &mut self.unsent).is_none()
            {
                return Ok(());
            }
            match self.socket.send(&self.unsent) {
                Err(why) if why.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(why) if why.kind() == ErrorKind::Interrupted => continue,
                Err(why) if !matches!(why.kind(), ErrorKind::ConnectionRefused)
                    && why.raw_os_error() != Some(libc::EMSGSIZE) =>
                {
                    return Err(format!("the network failed: {why}"));
                }
                // Sent, or lost: QUIC finds out. (Too large: it was looking for the limit.)
                _ => self.unsent.clear(),
            }
        }
    }

    /// All that is there on a stream, and whether it ended
    pub fn read(&mut self, stream: StreamId, max: usize) -> (Vec<u8>, bool) {
        let (mut data, mut ended) = (Vec::new(), false);
        if let Ok(mut chunks) = self.connection.recv_stream(stream).read(true) {
            while data.len() < max {
                match chunks.next(max - data.len()) {
                    Ok(Some(chunk)) => data.extend_from_slice(&chunk.bytes),
                    Ok(None) | Err(quinn_proto::ReadError::Reset(_)) => {
                        ended = true;
                        break;
                    }
                    Err(quinn_proto::ReadError::Blocked) => break,
                }
            }
            let _ = chunks.finalize();
        } else {
            ended = true;
        }
        (data, ended)
    }

    /// `transmit` ends the connection with the first of these
    pub fn fail(&mut self, why: String) {
        self.failed.get_or_insert(why);
    }

    /// Tells the server that this is over
    pub fn close(&mut self) {
        let now = Instant::now();
        // H3_NO_ERROR
        self.connection.close(now, quinn_proto::VarInt::from_u32(0x100), Bytes::new());
        let _ = self.send(now);
    }
}

pub fn explain(reason: &ConnectionError) -> String {
    match reason {
        ConnectionError::TimedOut => "the server does not answer".into(),
        other => format!("the connection ended: {other}"),
    }
}
