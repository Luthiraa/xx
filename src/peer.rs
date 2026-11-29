use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector, client,
    rustls::{
        self,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    },
    server,
};

const HANDSHAKE: Duration = Duration::from_secs(5);
pub const CHAT_PROTOCOL: &[u8] = b"xx-chat/1";
pub const UHD_PROTOCOL: &[u8] = b"xx-pixels/5";
pub const COMMS_PROTOCOL: &[u8] = b"xx-pixels/4";
pub const PIXEL_PROTOCOL: &[u8] = b"xx-pixels/3";
pub const SCROLL_PROTOCOL: &[u8] = b"xx-pixels/2";
fn pixel_protocols() -> Vec<Vec<u8>> {
    [
        UHD_PROTOCOL,
        COMMS_PROTOCOL,
        PIXEL_PROTOCOL,
        SCROLL_PROTOCOL,
    ]
    .map(<[u8]>::to_vec)
    .into()
}
pub fn supports_comms(protocol: Option<&[u8]>) -> bool {
    matches!(protocol, Some(COMMS_PROTOCOL | UHD_PROTOCOL))
}

#[derive(Clone)]
pub struct Invite {
    pub addr: String,
    pin: [u8; 32],
    key: [u8; 32],
}
impl Invite {
    pub const MAX_INPUT: usize = 1024;

    pub fn from_stdin(input: impl std::io::Read) -> Result<Self> {
        use std::io::Read;
        let mut text = String::new();
        input
            .take(Self::MAX_INPUT as u64 + 1)
            .read_to_string(&mut text)
            .context("reading the invitation from standard input")?;
        Self::parse(&text)
    }

    pub fn encode(&self) -> String {
        format!(
            "xx://{}/{}",
            self.addr,
            URL_SAFE_NO_PAD.encode([self.pin, self.key].concat())
        )
    }
    pub fn parse(s: &str) -> Result<Self> {
        ensure!(s.len() <= Self::MAX_INPUT, "invitation too long");
        let (addr, token) = s
            .trim()
            .strip_prefix("xx://")
            .and_then(|s| s.split_once('/'))
            .context("expected the complete xx:// invitation from the sender")?;
        validate_addr(addr)?;
        // Copying a wrapped terminal selection can insert physical line breaks in the key.
        let token: String = token.lines().map(str::trim).collect();
        ensure!(
            token.len() == 86,
            "incomplete or extra invitation text; copy the whole xx:// line"
        );
        let bytes = URL_SAFE_NO_PAD.decode(token).map_err(|_| {
            anyhow::anyhow!("invalid invitation characters; copy the whole xx:// line")
        })?;
        Ok(Self {
            addr: addr.into(),
            pin: bytes[..32].try_into()?,
            key: bytes[32..].try_into()?,
        })
    }
}
fn validate_addr(s: &str) -> Result<()> {
    if let Ok(a) = s.parse::<SocketAddr>() {
        ensure!(a.port() > 0, "invalid port");
        return Ok(());
    }
    let (host, port) = s.rsplit_once(':').context("expected HOST:PORT")?;
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
            && port.parse::<u16>()? > 0,
        "invalid network address"
    );
    Ok(())
}
pub fn advertised(bound: SocketAddr, host: Option<&str>) -> Result<String> {
    let addr = if let Some(host) = host {
        if let Ok(ip) = host.parse::<IpAddr>() {
            SocketAddr::new(ip, bound.port()).to_string()
        } else if host.contains(':') && !host.ends_with(']') {
            host.into()
        } else {
            format!("{host}:{}", bound.port())
        }
    } else if bound.ip().is_unspecified() {
        // A UDP connect only asks the OS for its source address; no packet is sent.
        let socket = UdpSocket::bind(SocketAddr::new(bound.ip(), 0))?;
        socket
            .connect(if bound.is_ipv4() {
                "192.0.2.1:9"
            } else {
                "[2001:db8::1]:9"
            })
            .context("choose the reachable host with --advertise")?;
        SocketAddr::new(socket.local_addr()?.ip(), bound.port()).to_string()
    } else {
        bound.to_string()
    };
    validate_addr(&addr)?;
    Ok(addr)
}

fn hash(cert: &[u8]) -> [u8; 32] {
    digest::digest(&digest::SHA256, cert)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}
#[derive(Debug)]
struct Pin([u8; 32]);
impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.0 != hash(cert) {
            return Err(rustls::Error::General(
                "sender identity differs from the invitation".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            msg,
            cert,
            sig,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 required".into()))
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
pub struct Host {
    pub ticket: Invite,
    tls: TlsAcceptor,
    chat_only: bool,
}
impl Host {
    pub fn new(addr: String) -> Result<Self> {
        Self::create(addr, false)
    }
    pub fn chat(addr: String) -> Result<Self> {
        Self::create(addr, true)
    }
    fn create(addr: String, chat_only: bool) -> Result<Self> {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["xx.local".into()])?;
        let mut key = [0; 32];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| anyhow::anyhow!("system random source unavailable"))?;
        let ticket = Invite {
            addr,
            key,
            pin: hash(cert.der()),
        };
        let mut cfg =
            rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
                )?;
        cfg.send_tls13_tickets = 0;
        cfg.alpn_protocols = if chat_only {
            vec![CHAT_PROTOCOL.to_vec()]
        } else {
            pixel_protocols()
        };
        Ok(Self {
            ticket,
            tls: TlsAcceptor::from(Arc::new(cfg)),
            chat_only,
        })
    }
    pub async fn accept_stream<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        io: S,
    ) -> Result<server::TlsStream<S>> {
        let peer = authenticate(self.tls.clone(), self.ticket.key, io, self.chat_only).await?;
        confirm(peer).await
    }
    pub async fn accept(&self, ln: TcpListener) -> Result<server::TlsStream<TcpStream>> {
        let mut candidates: JoinSet<Result<server::TlsStream<TcpStream>>> = JoinSet::new();
        loop {
            tokio::select! {
                Some(result) = candidates.join_next(), if !candidates.is_empty() => {
                    if let Ok(Ok(peer)) = result {
                        drop(ln);
                        candidates.abort_all();
                        return confirm(peer).await;
                    }
                }
                incoming = ln.accept() => {
                    let (io, _) = incoming?;
                    if candidates.len() < 8 {
                        io.set_nodelay(true)?;
                        candidates.spawn(authenticate(self.tls.clone(), self.ticket.key, io, self.chat_only));
                    }
                }
            }
        }
    }
}
// Confirm only the winning authenticated connection once the listener has closed.
async fn confirm<S: AsyncRead + AsyncWrite + Unpin>(
    mut peer: server::TlsStream<S>,
) -> Result<server::TlsStream<S>> {
    timeout(HANDSHAKE, async {
        peer.write_u8(1).await?;
        peer.flush().await
    })
    .await??;
    Ok(peer)
}

async fn authenticate<S: AsyncRead + AsyncWrite + Unpin>(
    tls: TlsAcceptor,
    key: [u8; 32],
    io: S,
    chat_only: bool,
) -> Result<server::TlsStream<S>> {
    timeout(HANDSHAKE, async {
        let mut peer = tls.accept(io).await?;
        ensure!(
            !chat_only || peer.get_ref().1.alpn_protocol() == Some(CHAT_PROTOCOL),
            "peer does not support chat invitations"
        );
        let mut presented = [0; 32];
        peer.read_exact(&mut presented).await?;
        if !bool::from(key.ct_eq(&presented)) {
            bail!("invalid viewer credential")
        }
        Ok(peer)
    })
    .await?
}
pub async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
    ticket: &Invite,
    io: S,
) -> Result<client::TlsStream<S>> {
    let mut protocols = pixel_protocols();
    protocols.push(CHAT_PROTOCOL.to_vec());
    connect_with_protocols(ticket, io, protocols).await
}

pub(crate) async fn connect_with_protocols<S: AsyncRead + AsyncWrite + Unpin>(
    ticket: &Invite,
    io: S,
    protocols: Vec<Vec<u8>>,
) -> Result<client::TlsStream<S>> {
    let mut cfg = rustls::ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin(ticket.pin)))
        .with_no_client_auth();
    cfg.alpn_protocols = protocols;
    timeout(HANDSHAKE, async {
        let mut peer = TlsConnector::from(Arc::new(cfg))
            .connect(ServerName::try_from("xx.local")?, io)
            .await?;
        peer.write_all(&ticket.key).await?;
        peer.flush().await?;
        ensure!(
            peer.read_u8().await.context("invitation refused")? == 1,
            "invitation refused"
        );
        Ok(peer)
    })
    .await?
}
