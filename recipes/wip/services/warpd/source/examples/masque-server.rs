//! A MASQUE server like WARP's, for tests on Linux: `masque-server CONFIG PORT TUN_DEVICE`.
//! CONFIG is a registration with the server's private key and the client's public key (as
//! `endpoint_pub_key`): others are refused. One client at a time.

#[path = "../src/config.rs"]
#[allow(dead_code)]
mod config;
#[path = "../src/h3.rs"]
#[allow(dead_code)]
mod h3;
#[path = "../src/quic.rs"]
mod quic;
#[path = "../src/tunnel.rs"]
#[allow(dead_code)]
mod tunnel;

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::UdpSocket;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use quinn_proto::crypto::rustls::QuicServerConfig;
use quinn_proto::{Connection, ConnectionHandle, DatagramEvent, Dir, Endpoint, Event, ServerConfig, StreamEvent};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};

#[derive(Debug)]
struct OnlyClient(Vec<u8>);

impl ClientCertVerifier for OnlyClient {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: rustls::pki_types::UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let certificate = rustls::server::ParsedCertificate::try_from(end_entity)?;
        if certificate.subject_public_key_info().as_ref() == self.0 {
            Ok(ClientCertVerified::assertion())
        } else {
            // Alert 49, access denied, as WARP does it
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
        }
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        unreachable!("QUIC has TLS 1.3")
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        rustls::crypto::verify_tls13_signature(message, cert, dss, &provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

fn open_tun(name: &str) -> File {
    let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/net/tun").unwrap();
    let mut request = [0u8; 40];
    request[..name.len()].copy_from_slice(name.as_bytes());
    let flags = (libc::IFF_TUN | libc::IFF_NO_PI) as i16;
    request[16..18].copy_from_slice(&flags.to_ne_bytes());
    assert_eq!(unsafe { libc::ioctl(file.as_raw_fd(), libc::TUNSETIFF, request.as_ptr()) }, 0, "TUNSETIFF");
    file
}

fn events(endpoint: &mut Endpoint, handle: ConnectionHandle, connection: &mut Connection) -> bool {
    loop {
        while let Some(event) = connection.poll_endpoint_events() {
            if let Some(event) = endpoint.handle_event(handle, event) {
                connection.handle_event(event);
            }
        }
        match connection.poll() {
            None => return true,
            Some(Event::Connected) => {
                let data = connection.crypto_session().handshake_data().unwrap();
                let data = data.downcast::<quinn_proto::crypto::rustls::HandshakeData>().unwrap();
                println!("connected, asked for the name {:?}", data.server_name);
                let control = connection.streams().open(Dir::Uni).unwrap();
                connection.send_stream(control).write(&h3::control_stream()).unwrap();
            }
            Some(Event::ConnectionLost { reason }) => {
                println!("lost: {reason}");
                return false;
            }
            Some(Event::Stream(StreamEvent::Opened { dir: Dir::Bi })) => {
                let request = connection.streams().accept(Dir::Bi).unwrap();
                let mut seen = Vec::new();
                if let Ok(mut chunks) = connection.recv_stream(request).read(true) {
                    while let Ok(Some(chunk)) = chunks.next(usize::MAX) {
                        seen.extend_from_slice(&chunk.bytes);
                    }
                    let _ = chunks.finalize();
                }
                let asks = seen == h3::connect_request();
                println!("request: {}", if asks { "a tunnel" } else { "not understood" });
                // HEADERS with :status 200 or 400
                let answer = [1, 3, 0, 0, if asks { 0xd9 } else { 0xff }, 4];
                connection.send_stream(request).write(&answer[..if asks { 5 } else { 6 }]).unwrap();
            }
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let config = config::Config::load(args[1].as_ref()).unwrap();
    let key = config.signing_key().unwrap();
    let certificate = config::certificate(&*key).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(Arc::new(OnlyClient(config.endpoint_key.clone())))
        .with_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(rustls::sign::CertifiedKey::new(
            vec![certificate],
            key,
        ))));
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let mut server = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
    server.transport_config(Arc::new(tunnel::transport()));

    let socket = UdpSocket::bind(format!("0.0.0.0:{}", args[2])).unwrap();
    socket.set_nonblocking(true).unwrap();
    let mut tun = open_tun(&args[3]);
    let mut endpoint = Endpoint::new(Arc::new(quic::endpoint_config()), Some(Arc::new(server)), true, None);
    let mut client: Option<(ConnectionHandle, Connection)> = None;
    let mut buffer = [0; 2048];
    println!("ready");
    let mut reported = (Instant::now(), 0);
    loop {
        let mut answer = Vec::new();
        for _ in 0..64 {
            let Ok((len, from)) = socket.recv_from(&mut buffer) else { break };
            let now = Instant::now();
            answer.clear();
            match endpoint.handle(now, from, None, None, BytesMut::from(&buffer[..len]), &mut answer) {
                Some(DatagramEvent::NewConnection(incoming)) => match endpoint.accept(incoming, now, &mut answer, None) {
                    Ok(new) => client = Some(new),
                    Err(why) => println!("refused: {}", why.cause),
                },
                Some(DatagramEvent::ConnectionEvent(handle, event)) => {
                    if let Some((_, connection)) = client.as_mut().filter(|(ours, _)| *ours == handle) {
                        connection.handle_event(event);
                    }
                }
                Some(DatagramEvent::Response(transmit)) => {
                    let _ = socket.send_to(&answer[..transmit.size], from);
                }
                None => {}
            }
        }
        let mut wait = 500;
        if let Some((_, connection)) = client.as_ref().filter(|_| reported.0.elapsed().as_secs() >= 2) {
            let stats = connection.stats();
            if stats.udp_tx.bytes > reported.1 + 100_000 {
                println!(
                    "sent {} KB, lost {} of {} packets, window {} KB, round trip {} ms, mtu {}",
                    stats.udp_tx.bytes / 1000, stats.path.lost_packets, stats.path.sent_packets,
                    stats.path.cwnd / 1000, stats.path.rtt.as_millis(), stats.path.current_mtu
                );
            }
            reported = (Instant::now(), stats.udp_tx.bytes);
        }
        if let Some((handle, connection)) = &mut client {
            let now = Instant::now();
            if connection.poll_timeout().is_some_and(|at| at <= now) {
                connection.handle_timeout(now);
            }
            let alive = events(&mut endpoint, *handle, connection);
            while let Some(data) = connection.datagrams().recv() {
                let _ = tun.write(&data[2..]);
            }
            while connection.datagrams().send_buffer_space() > 4096 {
                let Ok(len) = tun.read(&mut buffer[2..]) else { break };
                buffer[..2].copy_from_slice(&h3::DATAGRAM_PREFIX);
                let _ = connection.datagrams().send(Bytes::copy_from_slice(&buffer[..len + 2]), true);
            }
            loop {
                answer.clear();
                let Some(transmit) = connection.poll_transmit(now, 1, &mut answer) else { break };
                let _ = socket.send_to(&answer[..transmit.size], transmit.destination);
            }
            if let Some(at) = connection.poll_timeout() {
                wait = at.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000).min(500) as i32;
            }
            if !alive {
                client = None;
            }
        }
        let mut fds = [&socket.as_raw_fd(), &tun.as_raw_fd()].map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) };
    }
}
