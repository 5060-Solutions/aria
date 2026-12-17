use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, Mutex};

/// Configure TCP keepalive on a TcpStream for fast dead-peer detection.
/// idle=10s, interval=5s → detects dead connections within ~20s.
fn configure_tcp_keepalive(stream: &TcpStream) {
    let sock = socket2::SockRef::from(stream);
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(std::time::Duration::from_secs(10))
        .with_interval(std::time::Duration::from_secs(5));
    if let Err(e) = sock.set_tcp_keepalive(&keepalive) {
        log::warn!("Failed to set TCP keepalive: {}", e);
    }
}

use super::diagnostics::DiagnosticSender;

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TransportType {
    Udp,
    Tcp,
    Tls,
    /// Let DNS SRV decide: `_sips._tcp`, then `_sip._tcp`, then `_sip._udp`.
    /// An account holds this only as its configured choice; the transport it
    /// is actually using is always one of the other three.
    Auto,
}

impl TransportType {
    #[allow(dead_code)]
    pub fn default_port(&self) -> u16 {
        match self {
            Self::Udp | Self::Tcp | Self::Auto => 5060,
            Self::Tls => 5061,
        }
    }

    pub fn param(&self) -> &str {
        match self {
            Self::Udp | Self::Auto => "udp",
            Self::Tcp => "tcp",
            Self::Tls => "tls",
        }
    }
}

#[derive(Debug)]
pub struct SipMessage {
    pub data: Vec<u8>,
    pub remote: SocketAddr,
}

// ---------------------------------------------------------------------------
// Unified SipTransport enum
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub enum SipTransport {
    Udp(UdpTransport),
    Tcp(TcpTransport),
    Tls(TlsTransport),
}

impl SipTransport {
    /// Registration can fail over after a call starts. Check the actual
    /// connection, including on the authenticated INVITE and retransmits.
    pub(super) fn check_target(&self, target: &[u8]) -> Result<(), String> {
        if target
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"sips:"))
            && !matches!(self, Self::Tls(_))
        {
            return Err("SIPS requires an account connected over TLS".into());
        }
        Ok(())
    }

    pub async fn send_to(&self, data: &[u8], addr: SocketAddr) -> Result<(), String> {
        // The second token is the Request-URI (or a numeric response code).
        if let Some(target) = data.split(|&b| b == b' ').nth(1) {
            self.check_target(target)?;
        }
        // Log outbound SIP message to diagnostics before sending
        if let Some(diag) = self.diagnostic_sender() {
            if let Ok(text) = std::str::from_utf8(data) {
                diag.log_sent(text, addr).await;
            }
        }

        match self {
            Self::Udp(t) => t.send_to(data, addr).await,
            Self::Tcp(t) => t.send_to(data, addr).await,
            Self::Tls(t) => t.send_to(data, addr).await,
        }
    }

    /// Whether the connection is a stream, where a CRLF keep-alive (RFC 5626
    /// §3.5.1) applies.
    pub fn is_stream(&self) -> bool {
        !matches!(self, Self::Udp(_))
    }

    /// An RFC 5626 CRLF ping on a stream connection. Bypasses the diagnostic
    /// log: a ping every 25 s is not a SIP message anyone wants to read.
    pub async fn send_crlf_ping(&self) -> Result<(), String> {
        match self {
            Self::Udp(_) => Ok(()),
            Self::Tcp(t) => t.send_to(b"\r\n\r\n", t.local_addr).await,
            Self::Tls(t) => t.send_to(b"\r\n\r\n", t.local_addr).await,
        }
    }

    pub fn local_addr(&self) -> SocketAddr {
        match self {
            Self::Udp(t) => t.local_addr(),
            Self::Tcp(t) => t.local_addr(),
            Self::Tls(t) => t.local_addr(),
        }
    }

    /// Attach a diagnostic sender to this transport for automatic send logging.
    pub fn set_diagnostic_sender(&mut self, sender: DiagnosticSender) {
        match self {
            Self::Udp(t) => t.diagnostic = Some(sender),
            Self::Tcp(t) => t.diagnostic = Some(sender),
            Self::Tls(t) => t.diagnostic = Some(sender),
        }
    }

    fn diagnostic_sender(&self) -> Option<&DiagnosticSender> {
        match self {
            Self::Udp(t) => t.diagnostic.as_ref(),
            Self::Tcp(t) => t.diagnostic.as_ref(),
            Self::Tls(t) => t.diagnostic.as_ref(),
        }
    }
}

// ---------------------------------------------------------------------------
// UDP transport
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct UdpTransport {
    socket: Arc<UdpSocket>,
    local_addr: SocketAddr,
    pub diagnostic: Option<DiagnosticSender>,
}

impl UdpTransport {
    pub async fn bind(addr: &str) -> Result<(Self, mpsc::Receiver<SipMessage>), String> {
        let socket = UdpSocket::bind(addr)
            .await
            .map_err(|e| format!("Failed to bind UDP: {}", e))?;
        let local_addr = socket
            .local_addr()
            .map_err(|e| format!("Failed to get local addr: {}", e))?;

        log::info!("SIP UDP transport bound to {}", local_addr);

        let socket = Arc::new(socket);
        let (tx, rx) = mpsc::channel::<SipMessage>(256);

        let recv_socket = socket.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65535];
            let mut consecutive_errors = 0u32;
            loop {
                // A retired dialog may never receive another packet. Release
                // the reader's socket even when its peer stays silent.
                let packet = tokio::select! {
                    _ = tx.closed() => break,
                    packet = recv_socket.recv_from(&mut buf) => packet,
                };
                match packet {
                    Ok((len, remote)) => {
                        consecutive_errors = 0;
                        let msg = SipMessage {
                            data: buf[..len].to_vec(),
                            remote,
                        };
                        if tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        // A persistent error (the interface went away, the
                        // descriptor is bad) used to spin this loop at full
                        // speed forever. Treat it as the transport dying:
                        // closing the channel ends the receive loop, which
                        // starts the reconnect.
                        consecutive_errors += 1;
                        log::error!("UDP recv error ({}): {}", consecutive_errors, e);
                        if consecutive_errors >= 10 {
                            log::error!("UDP socket keeps failing; giving it up");
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                }
            }
        });

        Ok((
            Self {
                socket,
                local_addr,
                diagnostic: None,
            },
            rx,
        ))
    }

    pub async fn send_to(&self, data: &[u8], addr: SocketAddr) -> Result<(), String> {
        self.socket
            .send_to(data, addr)
            .await
            .map_err(|e| format!("UDP send error: {}", e))?;
        Ok(())
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

// ---------------------------------------------------------------------------
// SIP message framing helpers for stream transports (TCP / TLS)
// ---------------------------------------------------------------------------

/// Largest SIP message (headers + body) we are willing to assemble.
/// RFC 3261 has no hard limit, but real SIP is a few KB; 128 KiB is generous.
pub(crate) const MAX_SIP_MESSAGE: usize = 128 * 1024;

/// Largest amount of un-framed data we will hold for a stream peer before
/// giving up. Prevents a peer that never sends a complete message (or never
/// sends the double-CRLF at all) from exhausting memory.
pub(crate) const MAX_PENDING: usize = 512 * 1024;

/// Outcome of a framing attempt.
enum FrameResult {
    /// Number of bytes consumed from the front of the buffer.
    Consumed(usize),
    /// The peer sent something we refuse to parse; the connection must be torn
    /// down (continuing would desynchronise the stream).
    Fatal(&'static str),
}

/// Extract complete SIP messages from a byte buffer using Content-Length
/// framing. Returns the number of bytes consumed, or a fatal framing error.
fn extract_sip_messages(buf: &[u8], out: &mut Vec<Vec<u8>>) -> FrameResult {
    let mut consumed = 0;

    loop {
        // RFC 5626 keep-alives: a server answers our CRLF CRLF ping with a
        // CRLF, and may send its own ping. They are not SIP messages and
        // must not end up in front of the next one.
        while buf[consumed..].starts_with(b"\r\n") {
            consumed += 2;
        }
        let remaining = &buf[consumed..];
        if remaining.is_empty() {
            break;
        }

        // Find the header/body separator: \r\n\r\n
        let sep = match find_double_crlf(remaining) {
            Some(pos) => pos,
            None => {
                // No complete header block yet. Refuse to buffer an unbounded
                // header section.
                if remaining.len() > MAX_SIP_MESSAGE {
                    return FrameResult::Fatal("SIP header block exceeds maximum size");
                }
                break; // incomplete headers
            }
        };

        let body_start = sep + 4; // past the double-CRLF

        let headers = match std::str::from_utf8(&remaining[..sep]) {
            Ok(s) => s,
            Err(_) => return FrameResult::Fatal("non-UTF-8 SIP header block"),
        };

        let content_length = match parse_content_length(headers) {
            Ok(n) => n,
            Err(e) => return FrameResult::Fatal(e),
        };

        // Checked arithmetic: a hostile Content-Length must not be able to wrap
        // `total_len` and desynchronise the framer (or panic in debug builds).
        let total_len = match body_start.checked_add(content_length) {
            Some(n) if n <= MAX_SIP_MESSAGE => n,
            Some(_) => return FrameResult::Fatal("SIP message exceeds maximum size"),
            None => return FrameResult::Fatal("Content-Length overflow"),
        };

        if remaining.len() < total_len {
            break; // incomplete body
        }

        out.push(remaining[..total_len].to_vec());
        consumed += total_len;
    }

    FrameResult::Consumed(consumed)
}

fn find_double_crlf(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Parse the Content-Length header.
///
/// Rejects values above `MAX_SIP_MESSAGE` and rejects *conflicting* duplicate
/// headers: letting a peer supply two different lengths and picking one is a
/// request-smuggling primitive when a proxy sits in front of us.
fn parse_content_length(headers: &str) -> Result<usize, &'static str> {
    let mut found: Option<usize> = None;

    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if !(lower.starts_with("content-length:") || lower.starts_with("l:")) {
            continue;
        }
        let value = match line.split_once(':') {
            Some((_, v)) => v.trim(),
            None => continue,
        };
        let n: usize = match value.parse() {
            Ok(n) => n,
            Err(_) => return Err("malformed Content-Length"),
        };
        if n > MAX_SIP_MESSAGE {
            return Err("Content-Length exceeds maximum message size");
        }
        match found {
            Some(prev) if prev != n => return Err("conflicting Content-Length headers"),
            _ => found = Some(n),
        }
    }

    Ok(found.unwrap_or(0))
}

/// Shared receive logic for any `AsyncRead` stream.
async fn stream_receive_loop<R: AsyncReadExt + Unpin>(
    mut reader: R,
    tx: mpsc::Sender<SipMessage>,
    remote: SocketAddr,
    label: &str,
) {
    let mut buf = vec![0u8; 65535];
    let mut pending = Vec::new();

    loop {
        let read = tokio::select! {
            _ = tx.closed() => break,
            read = reader.read(&mut buf) => read,
        };
        match read {
            Ok(0) => {
                log::info!("{} connection closed by remote {}", label, remote);
                break;
            }
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                let mut messages = Vec::new();
                match extract_sip_messages(&pending, &mut messages) {
                    FrameResult::Consumed(consumed) => {
                        if consumed > 0 {
                            pending.drain(..consumed);
                        }
                    }
                    FrameResult::Fatal(reason) => {
                        log::error!("{} framing error from {}: {}", label, remote, reason);
                        break;
                    }
                }
                // A peer that keeps sending without ever yielding a complete
                // message must not be able to grow this buffer without bound.
                if pending.len() > MAX_PENDING {
                    log::error!(
                        "{} peer {} exceeded {} bytes of unframed data — closing",
                        label,
                        remote,
                        MAX_PENDING
                    );
                    break;
                }
                for data in messages {
                    let msg = SipMessage { data, remote };
                    if tx.send(msg).await.is_err() {
                        return;
                    }
                }
            }
            Err(e) => {
                log::error!("{} recv error from {}: {}", label, remote, e);
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// TCP transport
// ---------------------------------------------------------------------------

/// A writer trait-object so we can store either a TCP or TLS write half.
type AsyncWriter = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

#[derive(Clone)]
pub struct TcpTransport {
    writer: Arc<Mutex<AsyncWriter>>,
    local_addr: SocketAddr,
    pub diagnostic: Option<DiagnosticSender>,
}

impl TcpTransport {
    pub async fn connect(
        server_addr: SocketAddr,
    ) -> Result<(Self, mpsc::Receiver<SipMessage>), String> {
        // 10 second connection timeout
        let stream = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            TcpStream::connect(server_addr),
        )
        .await
        .map_err(|_| format!("TCP connect to {} timed out", server_addr))?
        .map_err(|e| format!("TCP connect to {} failed: {}", server_addr, e))?;

        let local_addr = stream
            .local_addr()
            .map_err(|e| format!("Failed to get TCP local addr: {}", e))?;

        log::info!(
            "SIP TCP transport connected {} -> {}",
            local_addr,
            server_addr
        );

        configure_tcp_keepalive(&stream);

        let (read_half, write_half) = stream.into_split();
        let writer: Arc<Mutex<AsyncWriter>> = Arc::new(Mutex::new(Box::new(write_half)));

        let (tx, rx) = mpsc::channel::<SipMessage>(256);

        let remote = server_addr;
        tokio::spawn(async move {
            stream_receive_loop(read_half, tx, remote, "TCP").await;
        });

        Ok((
            Self {
                writer,
                local_addr,
                diagnostic: None,
            },
            rx,
        ))
    }

    pub async fn send_to(&self, data: &[u8], _addr: SocketAddr) -> Result<(), String> {
        let mut w = self.writer.lock().await;
        w.write_all(data)
            .await
            .map_err(|e| format!("TCP send error: {}", e))?;
        w.flush()
            .await
            .map_err(|e| format!("TCP flush error: {}", e))?;
        Ok(())
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

// ---------------------------------------------------------------------------
// TLS transport
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct TlsTransport {
    writer: Arc<Mutex<AsyncWriter>>,
    local_addr: SocketAddr,
    pub diagnostic: Option<DiagnosticSender>,
}

impl TlsTransport {
    /// Connect a SIP/TLS transport.
    ///
    /// `insecure` disables certificate and hostname verification. It exists
    /// only for deployments with a private PBX certificate that cannot be
    /// installed into the OS trust store, must be opted into explicitly per
    /// account, and is never enabled by QR provisioning.
    pub async fn connect(
        server_addr: SocketAddr,
        server_name: &str,
        insecure: bool,
    ) -> Result<(Self, mpsc::Receiver<SipMessage>), String> {
        // 10 second TCP connection timeout
        let tcp_stream = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            TcpStream::connect(server_addr),
        )
        .await
        .map_err(|_| format!("TLS/TCP connect to {} timed out", server_addr))?
        .map_err(|e| format!("TLS/TCP connect to {} failed: {}", server_addr, e))?;

        let local_addr = tcp_stream
            .local_addr()
            .map_err(|e| format!("Failed to get TLS local addr: {}", e))?;

        configure_tcp_keepalive(&tcp_stream);

        let tls_config =
            build_tls_config(insecure).map_err(|e| format!("TLS config error: {}", e))?;

        let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config));
        let dns_name = rustls_pki_types::ServerName::try_from(server_name.to_string())
            .map_err(|e| format!("Invalid server name '{}': {}", server_name, e))?;

        // 10 second TLS handshake timeout
        let tls_stream = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            connector.connect(dns_name, tcp_stream),
        )
        .await
        .map_err(|_| format!("TLS handshake with {} timed out", server_addr))?
        .map_err(|e| {
            format!(
                "TLS handshake with {} failed: {}",
                server_addr,
                describe_tls_error(&e)
            )
        })?;

        log::info!(
            "SIP TLS transport connected {} -> {}",
            local_addr,
            server_addr
        );

        let (read_half, write_half) = tokio::io::split(tls_stream);
        let writer: Arc<Mutex<AsyncWriter>> = Arc::new(Mutex::new(Box::new(write_half)));

        let (tx, rx) = mpsc::channel::<SipMessage>(256);

        let remote = server_addr;
        tokio::spawn(async move {
            stream_receive_loop(read_half, tx, remote, "TLS").await;
        });

        Ok((
            Self {
                writer,
                local_addr,
                diagnostic: None,
            },
            rx,
        ))
    }

    pub async fn send_to(&self, data: &[u8], _addr: SocketAddr) -> Result<(), String> {
        let mut w = self.writer.lock().await;
        w.write_all(data)
            .await
            .map_err(|e| format!("TLS send error: {}", e))?;
        w.flush()
            .await
            .map_err(|e| format!("TLS flush error: {}", e))?;
        Ok(())
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

// ---------------------------------------------------------------------------
// TLS configuration
// ---------------------------------------------------------------------------

/// Build the TLS client config for SIP/TLS.
///
/// By default the platform trust store is used, so certificates are validated
/// against the OS root CAs *and* any CA an administrator has installed —
/// which is the supported way to run a PBX with a private certificate.
///
/// `insecure` restores the legacy "trust anything" behaviour. It is opt-in per
/// account and logs loudly, because with it enabled any on-path attacker can
/// read the digest credentials and the SDES-SRTP keys off the wire.
/// The handshake error in words the connection panel can key a hint on.
///
/// rustls reports certificate problems as `InvalidCertificate`; the
/// platform verifier on macOS often wraps the OS verdict in
/// `CertificateError::Other`, which is left as the OS wrote it. Only the
/// unambiguous variants get the `certificate not trusted` / `certificate
/// name mismatch` prefixes that `connection::classify_connect` looks for.
pub(crate) fn describe_tls_error(e: &std::io::Error) -> String {
    use rustls::CertificateError as C;
    match e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        Some(rustls::Error::InvalidCertificate(c)) => match c {
            C::UnknownIssuer | C::BadSignature | C::Expired | C::NotValidYet | C::Revoked => {
                format!("certificate not trusted: {c:?}")
            }
            C::NotValidForName => format!("certificate name mismatch: {c:?}"),
            _ => e.to_string(),
        },
        _ => e.to_string(),
    }
}

/// The crypto provider for every rustls client config in the app. aws-lc-rs
/// offers the hybrid post-quantum group X25519MLKEM768 first in TLS 1.3; a
/// server that does not know it negotiates X25519, and TLS 1.2 is untouched.
/// Explicit, because rustls 0.23 would otherwise need a process default.
pub(crate) fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn build_tls_config(insecure: bool) -> Result<rustls::ClientConfig, rustls::Error> {
    let provider = tls_provider();

    if insecure {
        log::error!(
            "SIP/TLS certificate verification is DISABLED for this account. \
             The connection is not protected against interception — SIP credentials \
             and SRTP keys can be read by anyone on the network path."
        );
        return Ok(rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert))
            .with_no_client_auth());
    }

    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| rustls::Error::General(format!("platform verifier: {e}")))?;

    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}

/// Certificate verifier that accepts anything. Only reachable when an account
/// explicitly opts into `tls_insecure`.
#[derive(Debug)]
struct AcceptAnyCert;

impl rustls::client::danger::ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls_pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls_pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![
            rustls::SignatureScheme::RSA_PKCS1_SHA256,
            rustls::SignatureScheme::RSA_PKCS1_SHA384,
            rustls::SignatureScheme::RSA_PKCS1_SHA512,
            rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
            rustls::SignatureScheme::ECDSA_NISTP384_SHA384,
            rustls::SignatureScheme::ECDSA_NISTP521_SHA512,
            rustls::SignatureScheme::RSA_PSS_SHA256,
            rustls::SignatureScheme::RSA_PSS_SHA384,
            rustls::SignatureScheme::RSA_PSS_SHA512,
            rustls::SignatureScheme::ED25519,
            rustls::SignatureScheme::ED448,
        ]
    }
}

#[cfg(test)]
mod framing_tests {
    use super::*;

    fn frames(buf: &[u8]) -> (Vec<Vec<u8>>, usize) {
        let mut out = Vec::new();
        match extract_sip_messages(buf, &mut out) {
            FrameResult::Consumed(n) => (out, n),
            FrameResult::Fatal(e) => panic!("{e}"),
        }
    }

    #[test]
    fn a_keepalive_pong_in_front_of_a_message_is_dropped() {
        let msg = b"SIP/2.0 200 OK\r\nContent-Length: 0\r\n\r\n";
        let mut buf = b"\r\n".to_vec();
        buf.extend_from_slice(msg);
        let (out, n) = frames(&buf);
        assert_eq!(out, vec![msg.to_vec()]);
        assert_eq!(n, buf.len());
    }

    #[test]
    fn a_lone_pong_is_consumed() {
        let (out, n) = frames(b"\r\n\r\n");
        assert!(out.is_empty());
        assert_eq!(n, 4);
    }
}

#[cfg(test)]
mod tls_tests {
    use super::*;
    use rustls::crypto::aws_lc_rs;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
    use rustls::{ClientConnection, NamedGroup, ServerConfig, ServerConnection, StreamOwned};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    /// A loopback TLS server that will only agree to `groups`; it completes
    /// one handshake and answers a single line.
    fn serve_once(
        groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
    ) -> std::net::SocketAddr {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let chain = vec![CertificateDer::from(made.cert.der().to_vec())];
        let key = PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
        let provider = rustls::crypto::CryptoProvider {
            kx_groups: groups,
            ..aws_lc_rs::default_provider()
        };
        let config = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
            let mut buf = [0u8; 64];
            if tls.read(&mut buf).is_ok() {
                let _ = tls.write_all(b"ok\n");
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        });
        addr
    }

    /// Handshake the app's real SIP/TLS client config against `groups`.
    /// `tls_insecure` is the one path whose certificate check a throwaway
    /// certificate can pass; the provider and key exchange are the same as the
    /// verified path (see `both_paths_use_the_same_provider`).
    fn negotiate(groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>) -> NamedGroup {
        let addr = serve_once(groups);
        let config = build_tls_config(true).unwrap();
        let conn =
            ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap())
                .unwrap();
        let mut tls = StreamOwned::new(conn, TcpStream::connect(addr).unwrap());
        tls.write_all(b"hi\n")
            .expect("handshake completes against the restricted server");
        let mut reply = Vec::new();
        let _ = tls.read_to_end(&mut reply);
        assert_eq!(reply, b"ok\n");
        assert_eq!(
            tls.conn.protocol_version(),
            Some(rustls::ProtocolVersion::TLSv1_3)
        );
        tls.conn.negotiated_key_exchange_group().unwrap().name()
    }

    #[test]
    fn sip_tls_handshakes_with_a_server_that_only_speaks_x25519mlkem768() {
        assert_eq!(
            negotiate(vec![aws_lc_rs::kx_group::X25519MLKEM768]),
            NamedGroup::X25519MLKEM768
        );
    }

    #[test]
    fn sip_tls_still_reaches_a_classical_only_server() {
        assert_eq!(
            negotiate(vec![aws_lc_rs::kx_group::X25519]),
            NamedGroup::X25519
        );
    }

    #[test]
    fn both_paths_use_the_same_provider() {
        for insecure in [true, false] {
            let config = build_tls_config(insecure).unwrap();
            let first = config.crypto_provider().kx_groups.first().map(|g| g.name());
            assert_eq!(
                first,
                Some(NamedGroup::X25519MLKEM768),
                "insecure={insecure}"
            );
        }
    }
}
