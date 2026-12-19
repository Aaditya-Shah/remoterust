//! "Share this PC": a standard RDP server, so Windows Remote Desktop, the Microsoft
//! Remote Desktop / Windows App on phones, and RemoteRust itself can connect to this PC.
//!
//! Safety rules built in:
//! - Sharing only runs while the person at this PC has it switched on.
//! - Sign-in uses NLA (CredSSP) with a user name and access code; TLS with this PC's own certificate.
//! - Only addresses allowed by [`HostReach`] may even try; 5 wrong codes lock that address out for 10 minutes.
//! - Optional "Allow / Deny" before each connection.
//! - One guest at a time; the app shows a sign on screen while someone is connected, with Disconnect.
//! - "View only" drops every mouse and keyboard event from the guest.

use crate::model::{HostReach, HostSettings};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use ironrdp_server::{
    BitmapUpdate, ConnectionHandler, ConnectionInfo, ConnectionPolicy, CredentialDecision, CredentialOrigin,
    CredentialValidationError, CredentialValidator, Credentials, DesktopSize, DisplayContext, DisplayUpdate,
    KeyboardEvent, MouseButton, MouseEvent, PixelFormat, PostConnectionAction, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, RdpServerInputHandler, ServerError, ServerEvent, TlsIdentityCtx,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::{NonZeroU16, NonZeroUsize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// How long the guest's client waits while the person here decides (the RDP handshake times out at 30 s).
pub const ASK_SECONDS: u64 = 25;
const MAX_FAILS: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(600);
const FRAME_GAP: Duration = Duration::from_millis(50);

pub enum HostCmd {
    Stop,
    Disconnect,
    Answer { id: u64, allow: bool },
}

#[derive(Debug, Clone)]
pub enum HostEvent {
    Listening { port: u16, width: u16, height: u16 },
    Failed(String),
    Ask { id: u64, peer: String, user: String },
    Connected { peer: String, client: String },
    Disconnected { peer: String, note: Option<String> },
    Refused { peer: String, why: String },
    /// Connect by ID through the relay (only when it's turned on).
    Relay(crate::relay::RelayStatus),
    Stopped,
}

/// State the UI and the server threads share.
pub struct Live {
    pub control: AtomicBool,
    /// Unix milliseconds of the guest's last mouse or keyboard event (0 = never).
    pub last_guest_input_ms: AtomicU64,
}

pub struct HostHandle {
    pub tx: mpsc::UnboundedSender<HostCmd>,
    pub rx: std::sync::mpsc::Receiver<HostEvent>,
    pub live: Arc<Live>,
}

#[derive(Clone)]
struct Out {
    tx: std::sync::mpsc::Sender<HostEvent>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Out {
    fn send(&self, e: HostEvent) {
        let _ = self.tx.send(e);
        (self.repaint)();
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------- certificate

/// Makes this PC's certificate the first time sharing starts (RSA 2048, which every RDP client accepts).
pub fn ensure_certificate(s: &mut HostSettings) -> Result<bool> {
    if !s.cert_b64.is_empty() && !s.key_b64.is_empty() {
        return Ok(false);
    }
    let name = this_pc_name();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).context("making a key for this PC")?;
    let mut params = rcgen::CertificateParams::new(vec![name.clone()]).context("certificate details")?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    params.distinguished_name.push(rcgen::DnType::CommonName, format!("RemoteRust on {name}"));
    params.not_before = rcgen::date_time_ymd(2025, 1, 1);
    params.not_after = rcgen::date_time_ymd(2045, 1, 1);
    let cert = params.self_signed(&key).context("signing the certificate")?;
    let b64 = base64::engine::general_purpose::STANDARD;
    s.cert_b64 = b64.encode(cert.der().as_ref());
    s.key_b64 = b64.encode(key.serialize_der());
    Ok(true)
}

/// SHA-256 of this PC's certificate, as Windows shows it ("Thumbprint" uses SHA-1; we show both).
pub fn fingerprints(s: &HostSettings) -> Option<(String, String)> {
    use sha2::Digest as _;
    let der = base64::engine::general_purpose::STANDARD.decode(&s.cert_b64).ok()?;
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(":");
    let sha256 = hex(&sha2::Sha256::digest(&der));
    let sha1 = hex(&sha1_digest(&der));
    Some((sha256, sha1))
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    // Small SHA-1, only to show the same "thumbprint" Windows prints in its certificate warning.
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

pub fn this_pc_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this-pc".into())
}

fn tls_identity(s: &HostSettings) -> Result<TlsIdentityCtx> {
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use x509_cert::der::Decode as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let cert = b64.decode(&s.cert_b64).context("stored certificate")?;
    let key = b64.decode(&s.key_b64).context("stored key")?;
    let parsed = x509_cert::Certificate::from_der(&cert).map_err(|e| anyhow!("reading the certificate: {e}"))?;
    let pub_key = parsed
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key
        .as_bytes()
        .ok_or_else(|| anyhow!("certificate public key"))?
        .to_vec();
    Ok(TlsIdentityCtx {
        certs: vec![CertificateDer::from(cert)],
        priv_key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
        pub_key,
    })
}

// ---------------------------------------------------------------- addresses

/// The addresses other devices can use to reach this PC, best first.
pub fn reach_addresses(reach: HostReach, tailscale_ip: Option<String>) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    match reach {
        HostReach::ThisPc => out.push(("127.0.0.1".into(), "this PC")),
        _ => {
            if let Some(ip) = tailscale_ip.filter(|s| !s.is_empty()) {
                out.push((ip, "Tailscale"));
            }
            if reach != HostReach::Tailscale {
                if let Some(ip) = lan_ip() {
                    out.push((ip.to_string(), "home network"));
                }
            }
        }
    }
    out
}

/// The address this PC uses on its main network (no packet is sent).
pub fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

// ---------------------------------------------------------------- server

pub struct HostConfig {
    pub settings: HostSettings,
    /// Your relay's address, when sharing should also wait for guests by ID.
    pub relay_url: Option<String>,
}

pub fn spawn(cfg: HostConfig, repaint: Arc<dyn Fn() + Send + Sync>) -> HostHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let live = Arc::new(Live {
        control: AtomicBool::new(cfg.settings.allow_control),
        last_guest_input_ms: AtomicU64::new(0),
    });
    let out = Out { tx: ev_tx, repaint };
    let live2 = live.clone();
    std::thread::Builder::new()
        .name("rr-host".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    out.send(HostEvent::Failed(format!("Couldn't start: {e}")));
                    return;
                }
            };
            let local = tokio::task::LocalSet::new();
            let o2 = out.clone();
            local.block_on(&rt, async move {
                if let Err(e) = run(cfg, cmd_rx, out.clone(), live2).await {
                    out.send(HostEvent::Failed(friendly(&e)));
                }
            });
            o2.send(HostEvent::Stopped);
        })
        .expect("host thread");
    HostHandle { tx: cmd_tx, rx: ev_rx, live }
}

fn friendly(e: &anyhow::Error) -> String {
    let s = format!("{e:#}");
    if s.contains("Address already in use") || s.contains("os error 10048") || s.contains("os error 98") {
        "That port is already in use on this PC (Windows' own Remote Desktop uses 3389). Pick another port.".into()
    } else if s.contains("os error 10013") || s.contains("Permission denied") {
        "This PC didn't allow RemoteRust to use that port. Pick a port above 1024.".into()
    } else {
        s
    }
}

struct Shared {
    out: Out,
    reach: HostReach,
    user: String,
    code: String,
    ask: bool,
    current_peer: Mutex<Option<SocketAddr>>,
    fails: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<bool>>>,
    next_id: AtomicU64,
}

async fn run(
    cfg: HostConfig,
    mut cmds: mpsc::UnboundedReceiver<HostCmd>,
    out: Out,
    live: Arc<Live>,
) -> Result<()> {
    let s = cfg.settings;
    if s.code.trim().len() < 8 {
        return Err(anyhow!("The access code must be at least 8 characters."));
    }
    if s.user.trim().is_empty() {
        return Err(anyhow!("Pick a user name for people to type."));
    }
    let (width, height) = screen::size().context("reading this PC's screen")?;
    let identity = tls_identity(&s)?;
    let acceptor = identity.make_acceptor().map_err(|e| anyhow!("{e}"))?;
    let bind_ip = if s.reach == HostReach::ThisPc { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { IpAddr::V4(Ipv4Addr::UNSPECIFIED) };
    // Bind first ourselves, so a busy port is reported plainly before the server starts.
    drop(std::net::TcpListener::bind(SocketAddr::new(bind_ip, s.port)).context("opening the port")?);

    let shared = Arc::new(Shared {
        out: out.clone(),
        reach: s.reach,
        user: s.user.trim().to_string(),
        code: s.code.clone(),
        ask: s.ask_each_time,
        current_peer: Mutex::new(None),
        fails: Mutex::new(HashMap::new()),
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
    });

    let mut server = RdpServer::builder()
        .with_addr(SocketAddr::new(bind_ip, s.port))
        .with_hybrid(acceptor, identity.pub_key.clone())
        .with_input_handler(Input::new(live.clone(), width, height))
        .with_display_handler(Screen { width, height })
        .with_connection_handler(Some(Box::new(Conn { shared: shared.clone(), started: None })))
        .with_connection_policy(ConnectionPolicy::Reject)
        .with_credential_validator(Some(Arc::new(Gate { shared: shared.clone() })))
        .build();
    server.set_credentials(Some(Credentials {
        username: s.user.trim().to_string(),
        password: s.code.clone(),
        domain: None,
    }));
    let events = server.event_sender().clone();
    let handle = server.handle().clone();
    let server_task = tokio::task::spawn_local(async move { server.run().await });
    out.send(HostEvent::Listening { port: s.port, width, height });

    // Connect by ID: guests through the relay reach the server on this PC's own loopback address.
    let relay_task = match cfg.relay_url.filter(|u| !u.trim().is_empty()) {
        Some(url) if !s.relay_id.is_empty() && !s.relay_key.is_empty() => {
            let o = out.clone();
            let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), s.port);
            Some(tokio::task::spawn_local(crate::relay::run_host(url, s.relay_id.clone(), s.relay_key.clone(), target, move |st| {
                o.send(HostEvent::Relay(st))
            })))
        }
        _ => None,
    };
    let _stop_relay = AbortOnDrop(relay_task);

    let mut server_task = server_task;
    loop {
        tokio::select! {
            res = &mut server_task => {
                return match res {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(e)) => Err(anyhow!("{e}")),
                    Err(e) => Err(anyhow!("{e}")),
                };
            }
            cmd = cmds.recv() => match cmd {
                None | Some(HostCmd::Stop) => {
                    for (_, tx) in shared.pending.lock().drain() {
                        let _ = tx.send(false);
                    }
                    let _ = handle.quit("sharing stopped");
                    let _ = tokio::time::timeout(Duration::from_secs(6), &mut server_task).await;
                    return Ok(());
                }
                Some(HostCmd::Disconnect) => {
                    use ironrdp_server::ErrorInfo;
                    use ironrdp_pdu::rdp::server_error_info::ProtocolIndependentCode;
                    let _ = events.send(ServerEvent::Disconnect(ErrorInfo::ProtocolIndependentCode(
                        ProtocolIndependentCode::RpcInitiatedDisconnect,
                    )));
                }
                Some(HostCmd::Answer { id, allow }) => {
                    if let Some(tx) = shared.pending.lock().remove(&id) {
                        let _ = tx.send(allow);
                    }
                }
            }
        }
    }
}

struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.abort();
        }
    }
}

fn peer_text(p: Option<SocketAddr>) -> String {
    match p {
        Some(a) if a.ip() == IpAddr::V4(Ipv4Addr::from(crate::relay::RELAY_SOURCE)) => "your relay (by ID)".into(),
        Some(a) => match a.ip() {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(|v4| v4.to_string()).unwrap_or_else(|| v6.to_string()),
            v4 => v4.to_string(),
        },
        None => "unknown address".into(),
    }
}

struct Conn {
    shared: Arc<Shared>,
    started: Option<Instant>,
}

impl ConnectionHandler for Conn {
    fn on_accept(&mut self, peer: SocketAddr) -> bool {
        let sh = &self.shared;
        if !sh.reach.allows(peer.ip()) {
            sh.out.send(HostEvent::Refused {
                peer: peer_text(Some(peer)),
                why: format!("not allowed by \"{}\"", sh.reach.label()),
            });
            return false;
        }
        if let Some((n, until)) = sh.fails.lock().get(&peer.ip()).copied() {
            if n >= MAX_FAILS && until > Instant::now() {
                return false;
            }
        }
        *sh.current_peer.lock() = Some(peer);
        true
    }

    fn on_authenticated(&mut self, success: bool, _reason: Option<&str>) {
        let sh = &self.shared;
        let Some(peer) = *sh.current_peer.lock() else { return };
        let mut fails = sh.fails.lock();
        if success {
            fails.remove(&peer.ip());
            return;
        }
        let e = fails.entry(peer.ip()).or_insert((0, Instant::now()));
        if e.1 < Instant::now() && e.0 >= MAX_FAILS {
            *e = (0, Instant::now());
        }
        e.0 += 1;
        let n = e.0;
        if n >= MAX_FAILS {
            e.1 = Instant::now() + LOCKOUT;
        }
        drop(fails);
        sh.out.send(HostEvent::Refused {
            peer: peer_text(Some(peer)),
            why: if n >= MAX_FAILS {
                "wrong user name or code 5 times; blocked for 10 minutes".into()
            } else {
                "wrong user name or code".into()
            },
        });
    }

    fn on_connection_info(&mut self, info: &ConnectionInfo) {
        self.started = Some(Instant::now());
        let peer = *self.shared.current_peer.lock();
        self.shared.out.send(HostEvent::Connected { peer: peer_text(peer), client: info.client_name.clone() });
    }

    fn on_disconnected(&mut self, peer: SocketAddr, _duration: Duration, error: Option<&ServerError>) -> PostConnectionAction {
        if self.started.take().is_some() {
            self.shared.out.send(HostEvent::Disconnected {
                peer: peer_text(Some(peer)),
                note: error.map(|e| format!("{e}")),
            });
        }
        *self.shared.current_peer.lock() = None;
        PostConnectionAction::Continue
    }
}

/// Runs after the access code checked out: asks the person at this PC, when they want that.
struct Gate {
    shared: Arc<Shared>,
}

#[async_trait::async_trait]
impl CredentialValidator for Gate {
    async fn validate(&self, c: &Credentials) -> Result<CredentialDecision, CredentialValidationError> {
        self.validate_received(c, CredentialOrigin::ClientInfo).await
    }

    async fn validate_received(
        &self,
        c: &Credentials,
        _origin: CredentialOrigin,
    ) -> Result<CredentialDecision, CredentialValidationError> {
        let sh = &self.shared;
        // CredSSP has already checked the code; this check also covers any other path.
        if !same_user(&c.username, &sh.user) || !ct_eq(c.password.as_bytes(), sh.code.as_bytes()) {
            return Ok(CredentialDecision::Reject);
        }
        if !sh.ask {
            return Ok(CredentialDecision::Accept);
        }
        let peer = *sh.current_peer.lock();
        let id = sh.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        sh.pending.lock().insert(id, tx);
        sh.out.send(HostEvent::Ask { id, peer: peer_text(peer), user: c.username.clone() });
        let allow = matches!(tokio::time::timeout(Duration::from_secs(ASK_SECONDS), rx).await, Ok(Ok(true)));
        sh.pending.lock().remove(&id);
        if allow {
            Ok(CredentialDecision::Accept)
        } else {
            sh.out.send(HostEvent::Refused { peer: peer_text(peer), why: "not allowed".into() });
            Ok(CredentialDecision::Reject)
        }
    }
}

/// User names match without case, and "DOMAIN\user" or "user@x" forms count as "user".
fn same_user(given: &str, want: &str) -> bool {
    let g = given.rsplit('\\').next().unwrap_or(given);
    let g = g.split('@').next().unwrap_or(g);
    g.trim().eq_ignore_ascii_case(want.trim())
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------------------------------------------------------------- display

struct Screen {
    width: u16,
    height: u16,
}

#[async_trait::async_trait]
impl RdpServerDisplay for Screen {
    async fn size(&mut self) -> DesktopSize {
        DesktopSize { width: self.width, height: self.height }
    }

    async fn updates(&mut self, ctx: DisplayContext) -> ironrdp_server::ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let (tx, rx) = mpsc::channel::<DisplayUpdate>(2);
        let suppressed = ctx.display_suppressed.clone();
        let (w, h) = (self.width, self.height);
        std::thread::Builder::new()
            .name("rr-capture".into())
            .spawn(move || capture_loop(tx, suppressed, w, h))
            .map_err(|e| ServerError::new("starting screen capture", ironrdp_server::ServerErrorKind::Io(e)))?;
        Ok(Box::new(Frames { rx, sent_pointer: false }))
    }

    async fn offers_display_control(&mut self) -> bool {
        false
    }
}

struct Frames {
    rx: mpsc::Receiver<DisplayUpdate>,
    sent_pointer: bool,
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Frames {
    async fn next_update(&mut self) -> ironrdp_server::ServerResult<Option<DisplayUpdate>> {
        if !self.sent_pointer {
            self.sent_pointer = true;
            return Ok(Some(DisplayUpdate::DefaultPointer));
        }
        Ok(self.rx.recv().await)
    }
}

fn capture_loop(tx: mpsc::Sender<DisplayUpdate>, suppressed: Arc<AtomicBool>, w: u16, h: u16) {
    tracing::debug!("capture starting {w}x{h}");
    let mut cap = match screen::Capturer::open() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("screen capture failed: {e:#}");
            return;
        }
    };
    let mut last: Vec<u8> = Vec::new();
    let mut last_sent = Instant::now() - Duration::from_secs(10);
    loop {
        let t0 = Instant::now();
        if tx.is_closed() {
            return;
        }
        if !suppressed.load(Ordering::Relaxed) {
            match cap.grab() {
                Ok(frame) => {
                    let (fw, fh) = (w, h);
                    // Resend now and then even when nothing changed, so a lost frame heals itself.
                    let stale = last_sent.elapsed() > Duration::from_secs(5);
                    if (fw, fh) == (w, h) && (frame != last.as_slice() || stale) {
                        last.clear();
                        last.extend_from_slice(frame);
                        let update = BitmapUpdate {
                            x: 0,
                            y: 0,
                            width: NonZeroU16::new(w).unwrap_or(NonZeroU16::MIN),
                            height: NonZeroU16::new(h).unwrap_or(NonZeroU16::MIN),
                            format: PixelFormat::BgrX32,
                            data: bytes::Bytes::copy_from_slice(frame),
                            stride: NonZeroUsize::new(w as usize * 4).unwrap_or(NonZeroUsize::MIN),
                        };
                        tracing::debug!(first = ?&frame[..4], "sending frame {w}x{h}");
                        if tx.blocking_send(DisplayUpdate::Bitmap(update)).is_err() {
                            return;
                        }
                        last_sent = Instant::now();
                    }
                }
                Err(e) => {
                    tracing::debug!("capture: {e:#}");
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
        let spent = t0.elapsed();
        if spent < FRAME_GAP {
            std::thread::sleep(FRAME_GAP - spent);
        }
    }
}

// ---------------------------------------------------------------- input

struct Input {
    live: Arc<Live>,
    inj: Option<screen::Injector>,
    tried: bool,
    w: u16,
    h: u16,
}

impl Input {
    fn new(live: Arc<Live>, w: u16, h: u16) -> Self {
        Self { live, inj: None, tried: false, w, h }
    }

    fn inj(&mut self) -> Option<&mut screen::Injector> {
        if !self.live.control.load(Ordering::Relaxed) {
            return None;
        }
        self.live.last_guest_input_ms.store(now_ms(), Ordering::Relaxed);
        if self.inj.is_none() && !self.tried {
            self.tried = true;
            match screen::Injector::open(self.w, self.h) {
                Ok(i) => self.inj = Some(i),
                Err(e) => tracing::warn!("input injection unavailable: {e:#}"),
            }
        }
        self.inj.as_mut()
    }
}

impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, event: KeyboardEvent) {
        let Some(i) = self.inj() else { return };
        match event {
            KeyboardEvent::Pressed { code, extended, .. } => i.key(code, extended, true),
            KeyboardEvent::Released { code, extended, .. } => i.key(code, extended, false),
            KeyboardEvent::UnicodePressed(c) => i.unicode(c, true),
            KeyboardEvent::UnicodeReleased(c) => i.unicode(c, false),
            _ => {}
        }
    }

    fn mouse(&mut self, event: MouseEvent) {
        let Some(i) = self.inj() else { return };
        match event {
            MouseEvent::Move { x, y } => i.move_to(x, y),
            MouseEvent::Button { x, y, button, pressed } => {
                i.move_to(x, y);
                i.button(button, pressed);
            }
            MouseEvent::VerticalScroll { value } => i.wheel(value, false),
            MouseEvent::HorizontalScroll { value } => i.wheel(value, true),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- platform: screen + input

#[cfg(windows)]
mod screen {
    use super::MouseButton;
    use anyhow::{anyhow, Result};
    use std::ptr::null_mut;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    pub fn size() -> Result<(u16, u16)> {
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        if w <= 0 || h <= 0 {
            return Err(anyhow!("no screen found"));
        }
        // Keep to an even width; RDP bitmap encoders like it.
        Ok(((w as u16) & !1, h as u16))
    }

    pub struct Capturer {
        screen_dc: HDC,
        mem_dc: HDC,
        bmp: HBITMAP,
        bits: *mut u8,
        w: u16,
        h: u16,
    }

    impl Capturer {
        pub fn open() -> Result<Self> {
            let (w, h) = size()?;
            unsafe {
                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return Err(anyhow!("GetDC failed"));
                }
                let mem_dc = CreateCompatibleDC(screen_dc);
                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = w as i32;
                bmi.bmiHeader.biHeight = -(h as i32);
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB;
                let mut bits: *mut core::ffi::c_void = null_mut();
                let bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if bmp.is_null() || bits.is_null() {
                    DeleteDC(mem_dc);
                    ReleaseDC(null_mut(), screen_dc);
                    return Err(anyhow!("CreateDIBSection failed"));
                }
                SelectObject(mem_dc, bmp);
                Ok(Self { screen_dc, mem_dc, bmp, bits: bits as *mut u8, w, h })
            }
        }

        pub fn size(&self) -> (u16, u16) {
            (self.w, self.h)
        }

        pub fn grab(&mut self) -> Result<&[u8]> {
            let (w, h) = size()?;
            if (w, h) != (self.w, self.h) {
                return Err(anyhow!("screen size changed"));
            }
            unsafe {
                if BitBlt(self.mem_dc, 0, 0, w as i32, h as i32, self.screen_dc, 0, 0, SRCCOPY) == 0 {
                    // Happens on the secure desktop (lock screen, UAC prompts): nothing we may read.
                    return Err(anyhow!("screen not readable right now"));
                }
                GdiFlush();
                Ok(std::slice::from_raw_parts(self.bits, w as usize * h as usize * 4))
            }
        }
    }

    impl Drop for Capturer {
        fn drop(&mut self) {
            unsafe {
                DeleteObject(self.bmp);
                DeleteDC(self.mem_dc);
                ReleaseDC(null_mut(), self.screen_dc);
            }
        }
    }

    pub struct Injector {
        w: u16,
        h: u16,
    }

    fn send(inputs: &[INPUT]) {
        unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn kb(scan: u16, flags: u32) -> INPUT {
        let mut i: INPUT = unsafe { std::mem::zeroed() };
        i.r#type = INPUT_KEYBOARD;
        i.Anonymous.ki = KEYBDINPUT { wVk: 0, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        i
    }

    fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
        let mut i: INPUT = unsafe { std::mem::zeroed() };
        i.r#type = INPUT_MOUSE;
        i.Anonymous.mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        i
    }

    impl Injector {
        pub fn open(w: u16, h: u16) -> Result<Self> {
            Ok(Self { w, h })
        }

        pub fn key(&mut self, code: u8, extended: bool, down: bool) {
            let mut f = KEYEVENTF_SCANCODE;
            if extended {
                f |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                f |= KEYEVENTF_KEYUP;
            }
            send(&[kb(code as u16, f)]);
        }

        pub fn unicode(&mut self, c: u16, down: bool) {
            let mut f = KEYEVENTF_UNICODE;
            if !down {
                f |= KEYEVENTF_KEYUP;
            }
            send(&[kb(c, f)]);
        }

        pub fn move_to(&mut self, x: u16, y: u16) {
            let nx = (x.min(self.w.saturating_sub(1)) as i64 * 65535 / (self.w.max(2) as i64 - 1)) as i32;
            let ny = (y.min(self.h.saturating_sub(1)) as i64 * 65535 / (self.h.max(2) as i64 - 1)) as i32;
            send(&[mouse(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE)]);
        }

        pub fn button(&mut self, b: MouseButton, down: bool) {
            let (flag, data) = match (b, down) {
                (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
                (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (MouseButton::X1, true) => (MOUSEEVENTF_XDOWN, 1),
                (MouseButton::X1, false) => (MOUSEEVENTF_XUP, 1),
                (MouseButton::X2, true) => (MOUSEEVENTF_XDOWN, 2),
                (MouseButton::X2, false) => (MOUSEEVENTF_XUP, 2),
                _ => return,
            };
            send(&[mouse(0, 0, data, flag)]);
        }

        pub fn wheel(&mut self, value: i16, horizontal: bool) {
            let f = if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL };
            send(&[mouse(0, 0, value as i32, f)]);
        }
    }
}

/// PC scancode (set 1) to the X keycode Linux uses (shared with keyboard and mouse sharing).
#[cfg(target_os = "linux")]
pub fn x_keycode(code: u8, extended: bool) -> Option<u8> {
    screen::keycode(code, extended)
}

#[cfg(target_os = "linux")]
mod screen {
    //! X11 (Xorg, Xvfb). Wayland desktops don't let apps read the screen this way.
    use super::MouseButton;
    use anyhow::{anyhow, Context, Result};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
    use x11rb::protocol::xtest::ConnectionExt as _;
    use x11rb::rust_connection::RustConnection;

    fn connect() -> Result<(RustConnection, Window, u16, u16)> {
        if std::env::var_os("DISPLAY").is_none() {
            return Err(anyhow!("sharing needs an X11 desktop (DISPLAY is not set)"));
        }
        let (conn, n) = x11rb::connect(None).context("connecting to the X display")?;
        let s = &conn.setup().roots[n];
        let (root, w, h) = (s.root, s.width_in_pixels, s.height_in_pixels);
        Ok((conn, root, w & !1, h))
    }

    pub fn size() -> Result<(u16, u16)> {
        let (_, _, w, h) = connect()?;
        Ok((w, h))
    }

    pub struct Capturer {
        conn: RustConnection,
        root: Window,
        w: u16,
        h: u16,
        buf: Vec<u8>,
    }

    impl Capturer {
        pub fn open() -> Result<Self> {
            let (conn, root, w, h) = connect()?;
            Ok(Self { conn, root, w, h, buf: Vec::new() })
        }

        pub fn size(&self) -> (u16, u16) {
            (self.w, self.h)
        }

        pub fn grab(&mut self) -> Result<&[u8]> {
            let r = self
                .conn
                .get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, self.w, self.h, !0)?
                .reply()?;
            if r.depth < 24 || r.data.len() < self.w as usize * self.h as usize * 4 {
                return Err(anyhow!("unsupported screen depth {}", r.depth));
            }
            self.buf = r.data;
            Ok(&self.buf[..self.w as usize * self.h as usize * 4])
        }
    }

    pub struct Injector {
        conn: RustConnection,
        root: Window,
    }

    /// PC scancode (set 1) to evdev X keycode.
    pub fn keycode(code: u8, extended: bool) -> Option<u8> {
        if !extended {
            return (code < 0x59 || code == 0x5D).then_some(code.wrapping_add(8));
        }
        let ev = match code {
            0x1C => 96,  // keypad Enter
            0x1D => 97,  // right Ctrl
            0x35 => 98,  // keypad /
            0x37 => 99,  // Print Screen
            0x38 => 100, // right Alt
            0x47 => 102, // Home
            0x48 => 103, // Up
            0x49 => 104, // Page Up
            0x4B => 105, // Left
            0x4D => 106, // Right
            0x4F => 107, // End
            0x50 => 108, // Down
            0x51 => 109, // Page Down
            0x52 => 110, // Insert
            0x53 => 111, // Delete
            0x5B => 125, // left Windows
            0x5C => 126, // right Windows
            0x5D => 127, // menu
            _ => return None,
        };
        Some(ev + 8)
    }

    impl Injector {
        pub fn open(_w: u16, _h: u16) -> Result<Self> {
            let (conn, root, _, _) = connect()?;
            conn.xtest_get_version(2, 2)?.reply().context("XTEST extension")?;
            Ok(Self { conn, root })
        }

        fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
            let _ = self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0);
            let _ = self.conn.flush();
        }

        pub fn key(&mut self, code: u8, extended: bool, down: bool) {
            if let Some(k) = keycode(code, extended) {
                self.fake(if down { 2 } else { 3 }, k, 0, 0);
            }
        }

        pub fn unicode(&mut self, _c: u16, _down: bool) {}

        pub fn move_to(&mut self, x: u16, y: u16) {
            self.fake(6, 0, x as i16, y as i16);
        }

        pub fn button(&mut self, b: MouseButton, down: bool) {
            let n = match b {
                MouseButton::Left => 1,
                MouseButton::Middle => 2,
                MouseButton::Right => 3,
                MouseButton::X1 => 8,
                MouseButton::X2 => 9,
                _ => return,
            };
            self.fake(if down { 4 } else { 5 }, n, 0, 0);
        }

        pub fn wheel(&mut self, value: i16, horizontal: bool) {
            let n = match (horizontal, value > 0) {
                (false, true) => 4,
                (false, false) => 5,
                (true, true) => 7,
                (true, false) => 6,
            };
            let steps = ((value.unsigned_abs() as u32 + 119) / 120).clamp(1, 10);
            for _ in 0..steps {
                self.fake(4, n, 0, 0);
                self.fake(5, n, 0, 0);
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod screen {
    use super::MouseButton;
    use anyhow::{anyhow, Result};
    pub fn size() -> Result<(u16, u16)> {
        Err(anyhow!("sharing isn't available on this system yet"))
    }
    pub struct Capturer;
    impl Capturer {
        pub fn open() -> Result<Self> {
            Err(anyhow!("not available"))
        }
        pub fn size(&self) -> (u16, u16) {
            (0, 0)
        }
        pub fn grab(&mut self) -> Result<&[u8]> {
            Err(anyhow!("not available"))
        }
    }
    pub struct Injector;
    impl Injector {
        pub fn open(_: u16, _: u16) -> Result<Self> {
            Err(anyhow!("not available"))
        }
        pub fn key(&mut self, _: u8, _: bool, _: bool) {}
        pub fn unicode(&mut self, _: u16, _: bool) {}
        pub fn move_to(&mut self, _: u16, _: u16) {}
        pub fn button(&mut self, _: MouseButton, _: bool) {}
        pub fn wheel(&mut self, _: i16, _: bool) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_and_codes() {
        assert!(same_user("remoterust", "RemoteRust"));
        assert!(same_user("OFFICE-PC\\remoterust", "remoterust"));
        assert!(same_user("remoterust@home", "remoterust"));
        assert!(!same_user("admin", "remoterust"));
        assert!(ct_eq(b"abcd-efgh", b"abcd-efgh"));
        assert!(!ct_eq(b"abcd-efgh", b"abcd-efgx"));
        assert!(!ct_eq(b"abc", b"abcd"));
    }

    #[test]
    fn sha1_matches_known_value() {
        let d = sha1_digest(b"abc");
        let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn home_network_sharing_listens_on_the_network_address() {
        // Sharing on "Tailscale and my home network" must accept a connection on this PC's
        // own network address, not just on loopback or Tailscale.
        if std::env::var("RR_TEST_HOST").is_err() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        let Some(ip) = lan_ip() else { return };
        let mut s = HostSettings::default();
        s.port = 33992;
        s.reach = HostReach::HomeNetwork;
        s.code = "test-code-lan1".into();
        ensure_certificate(&mut s).unwrap();
        let h = spawn(HostConfig { settings: s, relay_url: None }, Arc::new(|| {}));
        let mut listening = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline && !listening {
            if let Ok(HostEvent::Listening { .. }) = h.rx.recv_timeout(Duration::from_millis(200)) {
                listening = true;
            }
        }
        assert!(listening, "sharing didn't start");
        let c = std::net::TcpStream::connect_timeout(&SocketAddr::new(ip, 33992), Duration::from_secs(3));
        assert!(c.is_ok(), "nothing answered on {ip}:33992: {c:?}");
    }

    #[test]
    fn certificate_is_made_once_and_loads() {
        let mut s = HostSettings::default();
        assert!(ensure_certificate(&mut s).unwrap());
        assert!(!ensure_certificate(&mut s).unwrap());
        let id = tls_identity(&s).unwrap();
        assert!(id.pub_key.len() > 200, "RSA public key expected");
        assert!(id.make_acceptor().is_ok());
        let (a, b) = fingerprints(&s).unwrap();
        assert_eq!(a.len(), 32 * 3 - 1);
        assert_eq!(b.len(), 20 * 3 - 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scancodes_to_x_keycodes() {
        assert_eq!(screen::keycode(0x1E, false), Some(38)); // A
        assert_eq!(screen::keycode(0x01, false), Some(9)); // Esc
        assert_eq!(screen::keycode(0x48, true), Some(111)); // Up
        assert_eq!(screen::keycode(0x53, true), Some(119)); // Delete
        assert_eq!(screen::keycode(0x77, true), None);
    }
}

/// Test helper: covers the X screen with one colour (0xRRGGBB) and keeps it there while the
/// returned connection lives.
#[cfg(all(test, target_os = "linux"))]
pub fn paint_x_screen(rgb: u32) -> x11rb::rust_connection::RustConnection {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::*;
    let (c, n) = x11rb::connect(None).unwrap();
    let scr = c.setup().roots[n].clone();
    let win = c.generate_id().unwrap();
    c.create_window(
        scr.root_depth,
        win,
        scr.root,
        0,
        0,
        scr.width_in_pixels,
        scr.height_in_pixels,
        0,
        WindowClass::INPUT_OUTPUT,
        scr.root_visual,
        &CreateWindowAux::new().background_pixel(rgb).override_redirect(1),
    )
    .unwrap();
    c.map_window(win).unwrap();
    c.flush().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    c
}

#[cfg(all(test, target_os = "linux"))]
mod capture_tests {
    #[test]
    fn grabs_x_screen_when_available() {
        if std::env::var("RR_TEST_HOST").is_err() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        let _keep = super::paint_x_screen(0x3366CC);
        let mut c = super::screen::Capturer::open().unwrap();
        let (w, h) = c.size();
        let f = c.grab().unwrap();
        assert_eq!(f.len(), w as usize * h as usize * 4);
        eprintln!("first pixel bytes {:?}", &f[..4]);
        // #3366CC stored as B, G, R, X.
        assert_eq!(&f[..3], &[0xCC, 0x66, 0x33]);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod external_client {
    /// Serves this X desktop for RR_TEST_SERVE seconds so another RDP client (FreeRDP, mstsc)
    /// can be tried against it. User "remoterust", code "test-code-9fk2", port 33991.
    #[test]
    fn serve_for_external_client() {
        let Ok(secs) = std::env::var("RR_TEST_SERVE") else { return };
        let secs: u64 = secs.parse().unwrap_or(30);
        let _keep = super::paint_x_screen(0x3366CC);
        let mut s = crate::model::HostSettings::default();
        s.port = 33991;
        s.reach = crate::model::HostReach::ThisPc;
        s.code = "test-code-9fk2".into();
        s.ask_each_time = false;
        super::ensure_certificate(&mut s).unwrap();
        let h = super::spawn(super::HostConfig { settings: s, relay_url: None }, std::sync::Arc::new(|| {}));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        while std::time::Instant::now() < end {
            if let Ok(ev) = h.rx.recv_timeout(std::time::Duration::from_millis(200)) {
                eprintln!("host event: {ev:?}");
            }
        }
        let _ = h.tx.send(super::HostCmd::Stop);
    }
}
