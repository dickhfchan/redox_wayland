//! The connection to WARP: IP packets as the datagrams of a QUIC connection.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn_proto::crypto::rustls::QuicClientConfig;
use quinn_proto::{
    ClientConfig, ConnectionError, Dir, Event, SendDatagramError, StreamEvent, StreamId,
    TransportConfig,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{DigitallySignedStruct, SignatureScheme};

use crate::config::{certificate, Config};
use crate::h3;
use crate::quic::{self, Quic};

const OTHER_SERVER: Ipv4Addr = Ipv4Addr::new(162, 159, 198, 1);
/// The largest packet in the tunnel, and the QUIC packet that has room for it
pub const TUNNEL_MTU: usize = 1280;
const QUIC_MTU: u16 = 1350;
const KEEP_ALIVE: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT_MS: u32 = 30_000;
/// Packets waiting for their turn: more would only wait longer
const SEND_BUFFER: usize = 256 * 1024;
const RECEIVE_BUFFER: usize = 4 * 1024 * 1024;

/// Where WARP answers: networks that block it often do so for one address and port at a time, and
/// for some minutes. The registration's own is first.
pub fn servers(config: &Config) -> Vec<SocketAddr> {
    let own = config.endpoint;
    let mut servers = Vec::new();
    for port in [443, 4500, 500, 8443] {
        for address in [own, OTHER_SERVER] {
            let server = SocketAddr::from((address, port));
            if !servers.contains(&server) {
                servers.push(server);
            }
        }
    }
    servers
}

/// Trusts the one key of the registration, whatever the certificate says
#[derive(Debug)]
struct Pinned {
    key: Vec<u8>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let certificate = ParsedCertificate::try_from(end_entity)?;
        if certificate.subject_public_key_info().as_ref() == self.key {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("the server has another key than registered".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

pub fn transport() -> TransportConfig {
    let mut transport = TransportConfig::default();
    transport
        .initial_mtu(QUIC_MTU)
        // Never less: after some losses it would go down to this, and then no full packet of the
        // tunnel fits any more
        .min_mtu(QUIC_MTU)
        .keep_alive_interval(Some(KEEP_ALIVE))
        .max_idle_timeout(Some(quinn_proto::VarInt::from_u32(IDLE_TIMEOUT_MS).into()))
        .datagram_send_buffer_size(SEND_BUFFER)
        .datagram_receive_buffer_size(Some(RECEIVE_BUFFER))
        .enable_segmentation_offload(false);
    transport
}

fn client_config(config: &Config) -> Result<ClientConfig, String> {
    #[allow(deprecated, reason = "WARP needs no post-quantum key exchange, and the others need a C++ compiler")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = config.signing_key()?;
    let certified = rustls::sign::CertifiedKey::new(vec![certificate(&*key)?], key);
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|why| why.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            key: config.endpoint_key.clone(),
            provider,
        }))
        .with_client_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(certified)));
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let quic = QuicClientConfig::try_from(tls).map_err(|why| why.to_string())?;
    let mut client = ClientConfig::new(Arc::new(quic));
    client.transport_config(Arc::new(transport()));
    Ok(client)
}

/// How far the request for the tunnel is
enum Stage {
    /// Until the server's settings are there
    Settings { seen: Vec<u8> },
    Asked { stream: StreamId, answer: Vec<u8> },
    Open { stream: StreamId },
}

pub struct Tunnel {
    quic: Quic,
    stage: Stage,
}

impl Tunnel {
    pub fn new(config: &Config, remote: SocketAddr) -> Result<Self, String> {
        // An address instead of a name: TLS then sends none. Networks that block WARP can know it
        // by its name (once, those with it failed while those without got through). The name
        // proves nothing here: the server's key does.
        let quic = Quic::new(client_config(config)?, remote, &remote.ip().to_string())?;
        Ok(Self { quic, stage: Stage::Settings { seen: Vec::new() } })
    }

    pub fn socket(&self) -> &UdpSocket {
        self.quic.socket()
    }

    pub fn is_open(&self) -> bool {
        matches!(self.stage, Stage::Open { .. })
    }

    /// How many bytes `send` takes before it drops something
    pub fn room(&mut self) -> usize {
        self.quic.connection.datagrams().send_buffer_space()
    }

    /// Queues an IP packet; `drive` sends it. One that cannot go is dropped, as on any network.
    pub fn send(&mut self, packet: &[u8]) {
        let data = [&h3::DATAGRAM_PREFIX, packet].concat();
        match self.quic.connection.datagrams().send(Bytes::from(data), true) {
            Ok(()) | Err(SendDatagramError::TooLarge | SendDatagramError::Blocked(_)) => {}
            Err(why) => self.fail(format!("the server takes no packets: {why}")),
        }
    }

    /// The next IP packet that came
    pub fn receive(&mut self) -> Option<Bytes> {
        loop {
            let mut data = self.quic.connection.datagrams().recv()?;
            // Of another request or context: not an IP packet
            if data.starts_with(&h3::DATAGRAM_PREFIX) {
                return Some(data.split_off(h3::DATAGRAM_PREFIX.len()));
            }
        }
    }

    /// When `drive` has to be called again if nothing comes before
    pub fn deadline(&mut self) -> Option<Instant> {
        self.quic.deadline()
    }

    /// Whether `drive` waits for the socket to have room
    pub fn wants_write(&self) -> bool {
        self.quic.wants_write()
    }

    /// Takes what came, does what is due and sends what there is to send
    pub fn drive(&mut self) -> Result<(), String> {
        self.quic.receive()?;
        self.process();
        self.quic.transmit()
    }

    /// Tells the server that this is over
    pub fn close(&mut self) {
        self.quic.close();
    }

    fn process(&mut self) {
        while let Some(event) = self.quic.poll() {
            match event {
                Event::Connected => {
                    let sent = self.quic.connection.streams().open(Dir::Uni).is_some_and(|control| {
                        let settings = h3::control_stream();
                        let written = self.quic.connection.send_stream(control).write(&settings);
                        matches!(written, Ok(len) if len == settings.len())
                    });
                    if !sent {
                        self.fail("the server lets no stream be opened".into());
                    }
                }
                Event::ConnectionLost { reason } => self.fail(explain(&reason)),
                Event::Stream(StreamEvent::Opened { dir: Dir::Uni }) => {
                    while let Some(stream) = self.quic.connection.streams().accept(Dir::Uni) {
                        self.read(stream);
                    }
                }
                Event::Stream(StreamEvent::Readable { id }) => self.read(id),
                _ => {}
            }
        }
    }

    fn read(&mut self, stream: StreamId) {
        let (data, ended) = self.quic.read(stream, usize::MAX);
        match &mut self.stage {
            Stage::Settings { seen } if stream.dir() == Dir::Uni => {
                // The other streams of the server's (QPACK's) are short, and start otherwise
                let start = if seen.is_empty() { data } else { [&seen[..], &data].concat() };
                if h3::has_settings(&start) {
                    self.ask();
                } else if start.first() == Some(&0) {
                    *seen = start;
                }
            }
            Stage::Asked { stream: request, answer } if *request == stream => {
                answer.extend_from_slice(&data);
                match h3::response_status(answer) {
                    Some(Ok(200..=299)) => self.stage = Stage::Open { stream },
                    Some(Ok(status)) => self.fail(format!("WARP refused the tunnel (HTTP {status})")),
                    Some(Err(why)) => self.fail(why),
                    None if ended => self.fail("WARP closed the request".into()),
                    None => {}
                }
            }
            Stage::Open { stream: request } if *request == stream && ended => {
                self.fail("WARP closed the tunnel".into());
            }
            _ => {}
        }
    }

    fn ask(&mut self) {
        let request = h3::connect_request();
        let stream = self.quic.connection.streams().open(Dir::Bi);
        let written = stream.map(|stream| self.quic.connection.send_stream(stream).write(&request));
        match (stream, written) {
            (Some(stream), Some(Ok(len))) if len == request.len() => {
                self.stage = Stage::Asked { stream, answer: Vec::new() };
            }
            _ => self.fail("the server lets no request be sent".into()),
        }
    }

    fn fail(&mut self, why: String) {
        self.quic.fail(why);
    }
}

fn explain(reason: &ConnectionError) -> String {
    match reason {
        // TLS alert 49, access denied
        ConnectionError::ConnectionClosed(close)
            if close.error_code == quinn_proto::TransportErrorCode::crypto(49) =>
        {
            "WARP does not know this device: register it again".into()
        }
        other => quic::explain(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_server_is_tried_once() {
        let config = |endpoint: &str| {
            Config::parse(&format!(
                r#"{{"private_key":"AAAA","endpoint_v4":"{endpoint}","ipv4":"172.16.0.2","endpoint_pub_key":"AAAA"}}"#
            ))
            .unwrap()
        };
        assert_eq!(servers(&config("162.159.198.2")).len(), 8);
        assert_eq!(servers(&config("162.159.198.1")).len(), 4);
    }

    /// 1 (type), 20 (connection id), 4 (number), 1 (frame), 16 (seal), and our 2
    #[test]
    fn a_full_packet_fits_whatever_was_lost() {
        assert!(usize::from(QUIC_MTU) >= TUNNEL_MTU + 44);
        let shown = format!("{:?}", transport());
        assert!(shown.contains(&format!("min_mtu: {QUIC_MTU}")), "{shown}");
    }
}
