//! Connect by ID, through the person's own Cloudflare relay (the `relay/` folder).
//!
//! The relay only pairs two outgoing WebSocket connections by a 9-digit ID and passes bytes
//! between them. What it passes is the Remote Desktop connection itself, already encrypted
//! with TLS between the two RemoteRust apps, and the guest still has to type the user name and
//! access code, and be allowed in, exactly as on Tailscale.
//!
//! - The sharing PC keeps one "waiting" WebSocket open (`/v1/host/<id>?key=…`). When a guest
//!   arrives the relay sends `{"t":"open","sid":…}` and the sharing PC opens a second WebSocket
//!   for that guest and connects it to its own Remote Desktop server on this PC.
//! - The guest's RemoteRust opens a port on 127.0.0.1 and connects the Remote Desktop view to it;
//!   each connection to that port becomes one WebSocket to `/v1/connect/<id>`.

use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

/// The relay's own reply to `/v1/hello`.
const HELLO: &str = "remoterust-relay";
/// Sharing PCs keep their waiting connection alive with this.
const PING_EVERY: Duration = Duration::from_secs(30);
/// Connections from the relay reach this PC's Remote Desktop server from this address, so the
/// app can say "through your relay" instead of "127.0.0.1" (falls back to 127.0.0.1).
pub const RELAY_SOURCE: [u8; 4] = [127, 0, 0, 2];

/// Turns what the person pasted (`https://remoterust-relay.name.workers.dev/`, a bare host name,
/// `http://127.0.0.1:8787` for testing) into the WebSocket base URL.
pub fn ws_base(url: &str) -> Result<String> {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() {
        return Err(anyhow!("Add your relay address in Settings first."));
    }
    let (scheme, rest) = match u.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => ("https".to_string(), u),
    };
    let ws = match scheme.as_str() {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        _ => return Err(anyhow!("The relay address should start with https://")),
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.contains(char::is_whitespace) || host.contains('@') {
        return Err(anyhow!("That doesn't look like a relay address."));
    }
    // Plain ws:// is only for a relay running on this PC while testing.
    if ws == "ws" && !(host.starts_with("127.0.0.1") || host.starts_with("localhost") || host.starts_with("[::1]")) {
        return Err(anyhow!("Use the https:// address of your relay."));
    }
    Ok(format!("{ws}://{rest}"))
}

/// A new 9-digit ID (never starting with 0, so it reads like a number).
pub fn new_id() -> String {
    use rand::Rng;
    let mut r = rand::thread_rng();
    let mut s = String::with_capacity(9);
    s.push(char::from(b'1' + r.gen_range(0..9)));
    for _ in 0..8 {
        s.push(char::from(b'0' + r.gen_range(0..10)));
    }
    s
}

/// The secret that proves to the relay this PC owns its ID.
pub fn new_key() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `123456789` -> `123 456 789`.
pub fn format_id(id: &str) -> String {
    let d: Vec<char> = id.chars().collect();
    d.chunks(3).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// Keeps only the digits; `Some` when there are exactly nine.
pub fn clean_id(s: &str) -> Option<String> {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    (d.len() == 9 && !s.chars().any(|c| c.is_alphabetic())).then_some(d)
}

fn ensure_crypto() {
    // Several crates bring rustls; pick its provider once so connections never panic over it.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// What went wrong talking to the relay, in plain words.
#[derive(Debug, Clone, PartialEq)]
pub enum RelayError {
    /// The ID has no sharing PC waiting right now (HTTP 404).
    NotSharing,
    /// Another PC already uses this ID (HTTP 403).
    Taken,
    Other(String),
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RelayError::NotSharing => write!(f, "That ID isn't sharing right now. Check the ID, and that sharing is on at the other PC."),
            RelayError::Taken => write!(f, "Another PC already uses this ID on your relay. Pick New ID."),
            RelayError::Other(s) => write!(f, "{s}"),
        }
    }
}

async fn open(url: &str) -> Result<Ws, RelayError> {
    ensure_crypto();
    let fut = tokio_tungstenite::connect_async(url);
    match tokio::time::timeout(Duration::from_secs(15), fut).await {
        Err(_) => Err(RelayError::Other("The relay didn't answer in 15 seconds.".into())),
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(WsError::Http(resp))) => Err(match resp.status().as_u16() {
            404 => RelayError::NotSharing,
            403 => RelayError::Taken,
            400 => RelayError::Other("The relay didn't accept that ID.".into()),
            s => RelayError::Other(format!("The relay answered with error {s}. Check the relay address in Settings.")),
        }),
        Ok(Err(e)) => Err(RelayError::Other(format!("Couldn't reach the relay ({e}). Check the relay address and your internet."))),
    }
}

/// Checks that the address points at a RemoteRust relay.
pub async fn hello(base: &str) -> Result<(), RelayError> {
    let mut ws = open(&format!("{base}/v1/hello")).await.map_err(|e| match e {
        RelayError::NotSharing => RelayError::Other("That address answered, but it isn't a RemoteRust relay.".into()),
        e => e,
    })?;
    let wait = async {
        while let Some(m) = ws.next().await {
            if let Ok(Message::Text(t)) = m {
                if t.starts_with(HELLO) {
                    return true;
                }
            }
        }
        false
    };
    match tokio::time::timeout(Duration::from_secs(10), wait).await {
        Ok(true) => Ok(()),
        _ => Err(RelayError::Other("That address answered, but it isn't a RemoteRust relay.".into())),
    }
}

/// Runs [`hello`] on its own small runtime (for the Settings "Test" button).
pub fn test_blocking(url: &str) -> Result<(), RelayError> {
    let base = ws_base(url).map_err(|e| RelayError::Other(e.to_string()))?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| RelayError::Other(e.to_string()))?;
    rt.block_on(hello(&base))
}

/// Passes bytes between a TCP connection and a relay WebSocket until either side ends.
async fn pipe(tcp: TcpStream, ws: Ws) -> Result<()> {
    let _ = tcp.set_nodelay(true);
    let (mut tr, mut tw) = tcp.into_split();
    let (mut sink, mut stream) = ws.split();
    let up = async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = tr.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            sink.send(Message::Binary(buf[..n].to_vec().into())).await?;
        }
        let _ = sink.close().await;
        Ok::<_, anyhow::Error>(())
    };
    let down = async {
        while let Some(m) = stream.next().await {
            match m? {
                Message::Binary(b) => tw.write_all(&b).await?,
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = tw.shutdown().await;
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {
        r = up => r,
        r = down => r,
    }
}

// ---------------------------------------------------------------- guest side

/// A port on 127.0.0.1 that leads to a sharing PC by ID. Stops when dropped.
pub struct ClientBridge {
    pub port: u16,
    /// The last relay problem, shown instead of the Remote Desktop error it causes.
    pub error: Arc<Mutex<Option<RelayError>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for ClientBridge {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

pub fn start_client(relay_url: &str, id: &str) -> Result<ClientBridge> {
    let base = ws_base(relay_url)?;
    let id = clean_id(id).ok_or_else(|| anyhow!("An ID has 9 digits."))?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let error: Arc<Mutex<Option<RelayError>>> = Arc::new(Mutex::new(None));
    let err2 = error.clone();
    let url = format!("{base}/v1/connect/{id}");
    std::thread::Builder::new().name(format!("relay-{id}")).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        rt.block_on(async move {
            let Ok(l) = tokio::net::TcpListener::from_std(listener) else { return };
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    acc = l.accept() => {
                        let Ok((tcp, _)) = acc else { continue };
                        let url = url.clone();
                        let err = err2.clone();
                        tokio::spawn(async move {
                            match open(&url).await {
                                Ok(ws) => {
                                    *err.lock() = None;
                                    if let Err(e) = pipe(tcp, ws).await {
                                        tracing::debug!("relay pipe ended: {e:#}");
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!("relay: {e}");
                                    *err.lock() = Some(e);
                                }
                            }
                        });
                    }
                }
            }
        });
    })?;
    Ok(ClientBridge { port, error, stop: Some(stop_tx) })
}

// ---------------------------------------------------------------- sharing side

#[derive(Debug, Clone, PartialEq)]
pub enum RelayStatus {
    Connecting,
    /// Waiting for guests under this ID.
    Online,
    /// Lost or refused; `retrying` says whether it will try again by itself.
    Offline { why: String, retrying: bool },
}

/// Connects this PC's Remote Desktop server (at `target`) to the relay under `id`, and keeps it
/// connected (with growing pauses) until the future is dropped.
pub async fn run_host(relay_url: String, id: String, key: String, target: SocketAddr, status: impl Fn(RelayStatus)) {
    let base = match ws_base(&relay_url) {
        Ok(b) => b,
        Err(e) => {
            status(RelayStatus::Offline { why: e.to_string(), retrying: false });
            return;
        }
    };
    let mut pause = 1u64;
    loop {
        status(RelayStatus::Connecting);
        match open(&format!("{base}/v1/host/{id}?key={key}")).await {
            Ok(ws) => {
                status(RelayStatus::Online);
                pause = 1;
                let (mut sink, mut stream) = ws.split();
                let mut ping = tokio::time::interval(PING_EVERY);
                ping.tick().await;
                let why = loop {
                    tokio::select! {
                        _ = ping.tick() => {
                            if sink.send(Message::Text("{\"t\":\"ping\"}".into())).await.is_err() {
                                break "lost the connection to the relay".to_string();
                            }
                        }
                        m = stream.next() => match m {
                            Some(Ok(Message::Text(t))) => {
                                let v: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
                                if v["t"] == "open" {
                                    if let Some(sid) = v["sid"].as_str().filter(|s| s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit())) {
                                        let url = format!("{base}/v1/host/{id}/data/{sid}?key={key}");
                                        tokio::spawn(async move {
                                            if let Err(e) = host_guest(url, target).await {
                                                tracing::warn!("relay guest: {e:#}");
                                            }
                                        });
                                    }
                                }
                            }
                            Some(Ok(Message::Close(f))) => {
                                let replaced = f.as_ref().map(|f| f.reason.as_str() == "replaced").unwrap_or(false);
                                if replaced {
                                    status(RelayStatus::Offline { why: "Another RemoteRust started sharing with this ID.".into(), retrying: false });
                                    return;
                                }
                                break "the relay closed the connection".to_string();
                            }
                            None | Some(Err(_)) => break "lost the connection to the relay".to_string(),
                            _ => {}
                        }
                    }
                };
                status(RelayStatus::Offline { why: format!("{why}; trying again"), retrying: true });
            }
            Err(RelayError::Taken) => {
                status(RelayStatus::Offline { why: RelayError::Taken.to_string(), retrying: false });
                return;
            }
            Err(e) => status(RelayStatus::Offline { why: format!("{e} Trying again."), retrying: true }),
        }
        tokio::time::sleep(Duration::from_secs(pause)).await;
        pause = (pause * 2).min(30);
    }
}

async fn host_guest(url: String, target: SocketAddr) -> Result<()> {
    let ws = open(&url).await.map_err(|e| anyhow!("{e}"))?;
    let tcp = connect_target(target).await?;
    pipe(tcp, ws).await
}

/// Connects to this PC's own Remote Desktop server, from 127.0.0.2 when the system allows it.
async fn connect_target(target: SocketAddr) -> Result<TcpStream> {
    if target.ip().is_loopback() && target.is_ipv4() {
        if let Ok(sock) = TcpSocket::new_v4() {
            if sock.bind(SocketAddr::from((RELAY_SOURCE, 0))).is_ok() {
                if let Ok(s) = sock.connect(target).await {
                    return Ok(s);
                }
            }
        }
    }
    Ok(TcpStream::connect(target).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_ids() {
        assert_eq!(ws_base("https://remoterust-relay.you.workers.dev/").unwrap(), "wss://remoterust-relay.you.workers.dev");
        assert_eq!(ws_base("remoterust-relay.x.workers.dev").unwrap(), "wss://remoterust-relay.x.workers.dev");
        assert_eq!(ws_base("http://127.0.0.1:8787").unwrap(), "ws://127.0.0.1:8787");
        assert!(ws_base("http://example.com").is_err());
        assert!(ws_base("").is_err());
        assert!(ws_base("ftp://x").is_err());
        let id = new_id();
        assert_eq!(id.len(), 9);
        assert!(!id.starts_with('0'));
        assert_eq!(format_id("123456789"), "123 456 789");
        assert_eq!(clean_id(" 123 456 789 ").as_deref(), Some("123456789"));
        assert_eq!(clean_id("123-456-789").as_deref(), Some("123456789"));
        assert_eq!(clean_id("12345678"), None);
        assert_eq!(clean_id("abc123456789"), None);
        assert_eq!(new_key().len(), 48);
    }

    /// Needs a relay running (`npx wrangler dev` in relay/): RR_TEST_RELAY=http://127.0.0.1:8787
    #[test]
    fn live_relay_round_trip() {
        let Ok(url) = std::env::var("RR_TEST_RELAY") else { return };
        test_blocking(&url).expect("hello");
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // A pretend "Remote Desktop server" that echoes bytes back, upper-cased.
            let srv = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target = srv.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((mut s, peer)) = srv.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        let _ = s.write_all(format!("from {}\n", peer.ip()).as_bytes()).await;
                        while let Ok(n) = s.read(&mut buf).await {
                            if n == 0 {
                                break;
                            }
                            let up: Vec<u8> = buf[..n].to_ascii_uppercase();
                            if s.write_all(&up).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            });
            let id = new_id();
            let key = new_key();
            // Nobody sharing yet: the guest gets a clear answer.
            let base = ws_base(&url).unwrap();
            assert_eq!(open(&format!("{base}/v1/connect/{id}")).await.err(), Some(RelayError::NotSharing));

            let (stx, mut srx) = tokio::sync::mpsc::unbounded_channel();
            let host = tokio::spawn(run_host(url.clone(), id.clone(), key.clone(), target, move |s| {
                let _ = stx.send(s);
            }));
            loop {
                match srx.recv().await.unwrap() {
                    RelayStatus::Online => break,
                    RelayStatus::Offline { why, .. } => panic!("host offline: {why}"),
                    _ => {}
                }
            }
            // Someone else can't take the ID.
            let thief = open(&format!("{base}/v1/host/{id}?key={}", new_key())).await.err();
            assert_eq!(thief, Some(RelayError::Taken));

            let bridge = tokio::task::spawn_blocking({
                let url = url.clone();
                let id = id.clone();
                move || start_client(&url, &id).unwrap()
            })
            .await
            .unwrap();
            for round in 0..2 {
                let mut c = TcpStream::connect(("127.0.0.1", bridge.port)).await.unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 65536];
                // Greeting shows where the connection came from on the sharing side.
                let n = c.read(&mut buf).await.unwrap();
                let hello = String::from_utf8_lossy(&buf[..n]).to_string();
                assert!(hello.starts_with("from 127.0.0."), "{hello}");
                // A big write, to check large frames go through in order.
                let payload: Vec<u8> = (0..300_000u32).map(|i| b'a' + (i % 26) as u8).collect();
                c.write_all(&payload).await.unwrap();
                while got.len() < payload.len() {
                    let n = tokio::time::timeout(Duration::from_secs(20), c.read(&mut buf)).await.unwrap().unwrap();
                    assert!(n > 0, "closed early in round {round}");
                    got.extend_from_slice(&buf[..n]);
                }
                assert_eq!(got, payload.to_ascii_uppercase());
            }
            drop(bridge);
            host.abort();
        });
    }
}
