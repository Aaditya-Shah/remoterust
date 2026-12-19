//! Keyboard and mouse sharing, like Barrier or Synergy: one keyboard and mouse for two PCs.
//!
//! The PC that is *used* (the "other PC") turns on "Let another PC's keyboard and mouse use
//! this one". It listens on TCP port 47232, shows an access code, announces itself on the
//! local network, and shows a sign while someone is using it, with a Disconnect button.
//!
//! The PC with the keyboard and mouse connects with that code and says on which side of its
//! screen the other PC sits. When the mouse runs off that edge, its movements, clicks, wheel
//! and keys go to the other PC instead. Moving back across the edge, or pressing Scroll Lock,
//! brings them back. Clipboard text goes across too.
//!
//! Everything on the wire is encrypted (XChaCha20-Poly1305) with a key made from the access
//! code and two random salts (Argon2id). A wrong code is refused, and after five wrong codes an
//! address is refused for ten minutes.

use anyhow::{anyhow, bail, Context, Result};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use crate::model::ScreenSide;

pub const PORT: u16 = 47232;
const MAGIC: &[u8; 6] = b"RRKVM1";
const MAX_FRAME: usize = 1 << 20;
const MAX_CLIP: usize = 512 * 1024;
/// Scroll Lock: always brings the keyboard and mouse back to this PC.
const SCROLL_LOCK: u8 = 0x46;

// ---------------------------------------------------------------- messages

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "t")]
pub enum Msg {
    /// First message each way. The other PC sends its screen size.
    Hello { name: String, w: i32, h: i32, ver: u32 },
    /// The mouse arrived on the other PC at this point.
    Enter { x: i32, y: i32 },
    /// The keyboard and mouse went back to the main PC.
    Leave,
    Move { x: i32, y: i32 },
    /// 1 left, 2 middle, 3 right, 4 back, 5 forward.
    Button { b: u8, down: bool },
    Wheel { v: i16, horizontal: bool },
    /// PC scancode (set 1), as Windows and RDP use.
    Key { code: u8, ext: bool, down: bool },
    Clipboard { text: String },
    Ping,
}

// ---------------------------------------------------------------- where the edges are

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Still on the other PC, at this point of its screen.
    There(i32, i32),
    /// Came back: put this PC's pointer here.
    Back(i32, i32),
}

/// Maps the main PC's screen edge to the other PC's screen.
#[derive(Clone, Debug)]
pub struct Crossing {
    pub local: Rect,
    pub remote: (i32, i32),
    pub side: ScreenSide,
    pos: (i32, i32),
}

fn scale(v: i32, from: i32, to: i32) -> i32 {
    if from <= 1 {
        return 0;
    }
    ((v.clamp(0, from - 1) as i64 * (to.max(1) - 1) as i64) / (from - 1) as i64) as i32
}

impl Crossing {
    pub fn new(local: Rect, remote: (i32, i32), side: ScreenSide) -> Self {
        Self { local, remote: (remote.0.max(1), remote.1.max(1)), side, pos: (0, 0) }
    }

    /// If this PC's pointer is at the edge that leads to the other PC, where it arrives there.
    pub fn enter(&mut self, x: i32, y: i32) -> Option<(i32, i32)> {
        let l = self.local;
        let (rw, rh) = self.remote;
        let at = match self.side {
            ScreenSide::Right if x >= l.x + l.w - 1 => (0, scale(y - l.y, l.h, rh)),
            ScreenSide::Left if x <= l.x => (rw - 1, scale(y - l.y, l.h, rh)),
            ScreenSide::Below if y >= l.y + l.h - 1 => (scale(x - l.x, l.w, rw), 0),
            ScreenSide::Above if y <= l.y => (scale(x - l.x, l.w, rw), rh - 1),
            _ => return None,
        };
        self.pos = at;
        Some(at)
    }

    /// Moves the pointer on the other PC by (dx, dy), or brings it back across the edge.
    pub fn step(&mut self, dx: i32, dy: i32) -> Step {
        let l = self.local;
        let (rw, rh) = self.remote;
        let (nx, ny) = (self.pos.0 + dx, self.pos.1 + dy);
        let back = match self.side {
            ScreenSide::Right if nx < 0 => Some((l.x + l.w - 3, l.y + scale(ny, rh, l.h))),
            ScreenSide::Left if nx >= rw => Some((l.x + 2, l.y + scale(ny, rh, l.h))),
            ScreenSide::Below if ny < 0 => Some((l.x + scale(nx, rw, l.w), l.y + l.h - 3)),
            ScreenSide::Above if ny >= rh => Some((l.x + scale(nx, rw, l.w), l.y + 2)),
            _ => None,
        };
        if let Some((bx, by)) = back {
            return Step::Back(bx, by);
        }
        self.pos = (nx.clamp(0, rw - 1), ny.clamp(0, rh - 1));
        Step::There(self.pos.0, self.pos.1)
    }

    /// Where to put this PC's pointer when coming back without crossing (Scroll Lock).
    pub fn back_point(&self) -> (i32, i32) {
        let l = self.local;
        let (rw, rh) = self.remote;
        match self.side {
            ScreenSide::Right => (l.x + l.w - 3, l.y + scale(self.pos.1, rh, l.h)),
            ScreenSide::Left => (l.x + 2, l.y + scale(self.pos.1, rh, l.h)),
            ScreenSide::Below => (l.x + scale(self.pos.0, rw, l.w), l.y + l.h - 3),
            ScreenSide::Above => (l.x + scale(self.pos.0, rw, l.w), l.y + 2),
        }
    }
}

// ---------------------------------------------------------------- encrypted channel

pub fn clean_code(code: &str) -> String {
    code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

fn derive(code: &str, salt_used: &[u8; 32], salt_main: &[u8; 32]) -> Result<[u8; 64]> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let params = Params::new(16 * 1024, 2, 1, Some(64)).map_err(|e| anyhow!("{e}"))?;
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(salt_used);
    salt[32..].copy_from_slice(salt_main);
    let mut out = [0u8; 64];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(clean_code(code).as_bytes(), &salt, &mut out)
        .map_err(|e| anyhow!("{e}"))?;
    Ok(out)
}

struct Half {
    cipher: XChaCha20Poly1305,
    dir: u8,
    n: u64,
}

impl Half {
    fn nonce(&mut self) -> XNonce {
        let mut b = [0u8; 24];
        b[0] = self.dir;
        b[16..].copy_from_slice(&self.n.to_le_bytes());
        self.n += 1;
        XNonce::from(b)
    }
}

pub struct Writer {
    stream: TcpStream,
    half: Half,
}

pub struct Reader {
    stream: TcpStream,
    half: Half,
}

impl Writer {
    pub fn send(&mut self, m: &Msg) -> Result<()> {
        let plain = serde_json::to_vec(m)?;
        let nonce = self.half.nonce();
        let ct = self.half.cipher.encrypt(&nonce, plain.as_slice()).map_err(|_| anyhow!("encrypt"))?;
        let mut frame = Vec::with_capacity(ct.len() + 4);
        frame.extend_from_slice(&(ct.len() as u32).to_be_bytes());
        frame.extend_from_slice(&ct);
        self.stream.write_all(&frame)?;
        Ok(())
    }
}

impl Reader {
    /// Next message; `Ok(None)` when the read timed out with nothing waiting.
    pub fn recv(&mut self) -> Result<Option<Msg>> {
        let mut len = [0u8; 4];
        match self.stream.read(&mut len[..1]) {
            Ok(0) => bail!("closed"),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        read_full(&mut self.stream, &mut len[1..])?;
        let n = u32::from_be_bytes(len) as usize;
        if n > MAX_FRAME {
            bail!("frame too large");
        }
        let mut ct = vec![0u8; n];
        read_full(&mut self.stream, &mut ct)?;
        let nonce = self.half.nonce();
        let plain = self.half.cipher.decrypt(&nonce, ct.as_slice()).map_err(|_| anyhow!("wrong code"))?;
        Ok(Some(serde_json::from_slice(&plain)?))
    }
}

/// Reads exactly `buf.len()` bytes, riding out read timeouts in the middle of a frame.
fn read_full(s: &mut TcpStream, buf: &mut [u8]) -> Result<()> {
    let mut got = 0;
    let started = Instant::now();
    while got < buf.len() {
        match s.read(&mut buf[got..]) {
            Ok(0) => bail!("closed"),
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if started.elapsed() > Duration::from_secs(10) {
                    bail!("timed out");
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Swaps salts and makes the two directions' ciphers. `main` is the PC with the keyboard.
fn handshake(mut stream: TcpStream, code: &str, main: bool) -> Result<(Writer, Reader)> {
    stream.set_nodelay(true).ok();
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut mine = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut mine);
    let mut hello = Vec::with_capacity(38);
    hello.extend_from_slice(MAGIC);
    hello.extend_from_slice(&mine);
    stream.write_all(&hello)?;
    let mut theirs = [0u8; 38];
    read_full(&mut stream, &mut theirs).context("the other PC didn't answer")?;
    if &theirs[..6] != MAGIC {
        bail!("that address isn't RemoteRust keyboard and mouse sharing");
    }
    let mut their_salt = [0u8; 32];
    their_salt.copy_from_slice(&theirs[6..]);
    let (salt_used, salt_main) = if main { (their_salt, mine) } else { (mine, their_salt) };
    let key = derive(code, &salt_used, &salt_main)?;
    let m2s = XChaCha20Poly1305::new_from_slice(&key[..32]).map_err(|_| anyhow!("key"))?;
    let s2m = XChaCha20Poly1305::new_from_slice(&key[32..]).map_err(|_| anyhow!("key"))?;
    let (wc, rc, wd, rd) = if main { (m2s, s2m, 1, 2) } else { (s2m, m2s, 2, 1) };
    let read_stream = stream.try_clone()?;
    read_stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok((Writer { stream, half: Half { cipher: wc, dir: wd, n: 0 } }, Reader { stream: read_stream, half: Half { cipher: rc, dir: rd, n: 0 } }))
}

// ---------------------------------------------------------------- clipboard

/// Keeps one clipboard handle alive on its own thread (on X11 the owner has to stay around).
#[derive(Clone)]
struct Clip {
    tx: mpsc::Sender<(Option<String>, Option<mpsc::Sender<Option<String>>>)>,
}

impl Clip {
    fn start() -> Self {
        let (tx, rx) = mpsc::channel::<(Option<String>, Option<mpsc::Sender<Option<String>>>)>();
        std::thread::Builder::new()
            .name("rr-kvm-clip".into())
            .spawn(move || {
                #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
                let mut cb = arboard::Clipboard::new().ok();
                #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
                let mut cb: Option<NoClipboard> = None;
                while let Ok((set, reply)) = rx.recv() {
                    let Some(c) = cb.as_mut() else {
                        if let Some(r) = reply {
                            let _ = r.send(None);
                        }
                        continue;
                    };
                    if let Some(t) = set {
                        let _ = c.set_text(t);
                    }
                    if let Some(r) = reply {
                        let _ = r.send(c.get_text().ok());
                    }
                }
            })
            .ok();
        Self { tx }
    }
    fn get(&self) -> Option<String> {
        let (rtx, rrx) = mpsc::channel();
        self.tx.send((None, Some(rtx))).ok()?;
        rrx.recv_timeout(Duration::from_secs(2)).ok().flatten()
    }
    fn set(&self, text: String) {
        let _ = self.tx.send((Some(text), None));
    }
}

/// Stand-in where there's no clipboard library (Android).
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
struct NoClipboard;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl NoClipboard {
    fn set_text(&mut self, _: String) -> Result<()> {
        Ok(())
    }
    fn get_text(&mut self) -> Result<String> {
        bail!("no clipboard")
    }
}

fn clip_text(t: String) -> Option<String> {
    if t.is_empty() || t.len() > MAX_CLIP {
        return None;
    }
    Some(t)
}

// ---------------------------------------------------------------- the PC being used

#[derive(Debug, Clone, PartialEq)]
pub enum UsedEvent {
    Listening(u16),
    /// Someone's keyboard and mouse are now connected.
    Connected { name: String, peer: String },
    Disconnected(String),
    WrongCode(String),
    Failed(String),
}

pub struct UsedHandle {
    pub rx: mpsc::Receiver<UsedEvent>,
    stop: Arc<AtomicBool>,
    current: Arc<Mutex<Option<TcpStream>>>,
}

impl UsedHandle {
    /// A handle with nothing behind it, for the demo screens.
    pub fn demo() -> Self {
        let (tx, rx) = mpsc::channel();
        std::mem::forget(tx);
        UsedHandle { rx, stop: Arc::new(AtomicBool::new(false)), current: Arc::new(Mutex::new(None)) }
    }
    /// Drops whoever is connected now (sharing stays on).
    pub fn disconnect(&self) {
        if let Some(s) = self.current.lock().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for UsedHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.disconnect();
    }
}

/// This PC's whole desktop (all monitors), in the coordinates injected input uses.
pub fn desktop() -> Result<Rect> {
    imp::desktop()
}

/// Lets another PC's keyboard and mouse use this one. Stops when the handle is dropped.
pub fn start_used(code: String, name: String, port: u16, repaint: Arc<dyn Fn() + Send + Sync>) -> UsedHandle {
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let current: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
    let (s2, c2) = (stop.clone(), current.clone());
    let send = move |e: UsedEvent| {
        let _ = tx.send(e);
        repaint();
    };
    std::thread::Builder::new()
        .name("rr-kvm-used".into())
        .spawn(move || {
            let listener = match TcpListener::bind(("0.0.0.0", port)) {
                Ok(l) => l,
                Err(e) => return send(UsedEvent::Failed(format!("Couldn't listen on port {port}: {e}"))),
            };
            let _ = listener.set_nonblocking(true);
            send(UsedEvent::Listening(port));
            let mut fails: HashMap<IpAddr, (u32, Instant)> = HashMap::new();
            let busy = Arc::new(AtomicBool::new(false));
            while !s2.load(Ordering::Relaxed) {
                let (stream, peer) = match listener.accept() {
                    Ok(x) => x,
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                };
                let _ = stream.set_nonblocking(false);
                if let Some((n, at)) = fails.get(&peer.ip()) {
                    if *n >= 5 && at.elapsed() < Duration::from_secs(600) {
                        continue;
                    }
                }
                if busy.load(Ordering::Relaxed) {
                    // One keyboard and mouse at a time.
                    continue;
                }
                let session = (|| -> Result<(Writer, Reader, String)> {
                    let (mut w, mut r) = handshake(stream.try_clone()?, &code, false)?;
                    let first = loop {
                        if let Some(m) = r.recv()? {
                            break m;
                        }
                    };
                    let Msg::Hello { name: their, .. } = first else { bail!("unexpected first message") };
                    let d = desktop()?;
                    w.send(&Msg::Hello { name: name.clone(), w: d.w, h: d.h, ver: 1 })?;
                    Ok((w, r, their.chars().take(64).collect()))
                })();
                match session {
                    Err(e) => {
                        let wrong = e.to_string().contains("wrong code");
                        if wrong {
                            let f = fails.entry(peer.ip()).or_insert((0, Instant::now()));
                            if f.1.elapsed() > Duration::from_secs(600) {
                                *f = (0, Instant::now());
                            }
                            f.0 += 1;
                            f.1 = Instant::now();
                            send(UsedEvent::WrongCode(peer.ip().to_string()));
                        }
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                    Ok((w, r, their)) => {
                        fails.remove(&peer.ip());
                        *c2.lock() = stream.try_clone().ok();
                        send(UsedEvent::Connected { name: their.clone(), peer: peer.ip().to_string() });
                        busy.store(true, Ordering::Relaxed);
                        let why = serve(w, r, &s2);
                        busy.store(false, Ordering::Relaxed);
                        c2.lock().take();
                        send(UsedEvent::Disconnected(why));
                    }
                }
            }
        })
        .ok();
    UsedHandle { rx, stop, current }
}

/// Plays one connection's input on this PC until it ends. Returns why it ended.
fn serve(mut w: Writer, mut r: Reader, stop: &AtomicBool) -> String {
    let mut inj = match imp::Injector::open() {
        Ok(i) => i,
        Err(e) => return format!("Couldn't control this PC's input: {e}"),
    };
    let clip = Clip::start();
    let mut last_clip: Option<String> = None;
    let mut keys: HashSet<(u8, bool)> = HashSet::new();
    let mut buttons: HashSet<u8> = HashSet::new();
    let mut last_seen = Instant::now();
    let mut last_ping = Instant::now();
    let why = loop {
        if stop.load(Ordering::Relaxed) {
            break "Sharing stopped".to_string();
        }
        if last_ping.elapsed() > Duration::from_secs(2) {
            if w.send(&Msg::Ping).is_err() {
                break "Connection closed".into();
            }
            last_ping = Instant::now();
        }
        let m = match r.recv() {
            Ok(Some(m)) => m,
            Ok(None) => {
                if last_seen.elapsed() > Duration::from_secs(8) {
                    break "The other PC stopped answering".into();
                }
                continue;
            }
            Err(_) => break "Disconnected".into(),
        };
        last_seen = Instant::now();
        match m {
            Msg::Enter { x, y } | Msg::Move { x, y } => inj.move_to(x, y),
            Msg::Button { b, down } => {
                if down {
                    buttons.insert(b);
                } else {
                    buttons.remove(&b);
                }
                inj.button(b, down);
            }
            Msg::Wheel { v, horizontal } => inj.wheel(v, horizontal),
            Msg::Key { code, ext, down } => {
                if down {
                    keys.insert((code, ext));
                } else {
                    keys.remove(&(code, ext));
                }
                inj.key(code, ext, down);
            }
            Msg::Clipboard { text } => {
                if let Some(t) = clip_text(text) {
                    last_clip = Some(t.clone());
                    clip.set(t);
                }
            }
            Msg::Leave => {
                release_all(&mut inj, &mut keys, &mut buttons);
                if let Some(t) = clip.get().and_then(clip_text) {
                    if last_clip.as_ref() != Some(&t) {
                        last_clip = Some(t.clone());
                        let _ = w.send(&Msg::Clipboard { text: t });
                    }
                }
            }
            Msg::Hello { .. } | Msg::Ping => {}
        }
    };
    release_all(&mut inj, &mut keys, &mut buttons);
    let _ = w.stream.shutdown(Shutdown::Both);
    why
}

fn release_all(inj: &mut imp::Injector, keys: &mut HashSet<(u8, bool)>, buttons: &mut HashSet<u8>) {
    for (c, e) in keys.drain() {
        inj.key(c, e, false);
    }
    for b in buttons.drain() {
        inj.button(b, false);
    }
}

// ---------------------------------------------------------------- the PC with the keyboard

#[derive(Debug, Clone, PartialEq)]
pub enum MainEvent {
    Connected { name: String, w: i32, h: i32 },
    /// True while the keyboard and mouse are on the other PC.
    OnOther(bool),
    Failed(String),
    Closed(String),
}

/// Shared between the capture and the network.
pub struct Ctl {
    pub stop: AtomicBool,
    /// Ask the capture to bring the keyboard and mouse back (for example, the link dropped).
    pub come_back: AtomicBool,
    pub on_other: AtomicBool,
    #[cfg(windows)]
    pub thread: std::sync::atomic::AtomicU32,
}

impl Ctl {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            stop: AtomicBool::new(false),
            come_back: AtomicBool::new(false),
            on_other: AtomicBool::new(false),
            #[cfg(windows)]
            thread: std::sync::atomic::AtomicU32::new(0),
        })
    }
}

pub struct MainHandle {
    pub rx: mpsc::Receiver<MainEvent>,
    ctl: Arc<Ctl>,
}

impl MainHandle {
    /// A handle with nothing behind it, for the demo screens.
    pub fn demo() -> Self {
        let (tx, rx) = mpsc::channel();
        std::mem::forget(tx);
        MainHandle { rx, ctl: Ctl::new() }
    }
    pub fn on_other(&self) -> bool {
        self.ctl.on_other.load(Ordering::Relaxed)
    }
}

impl Drop for MainHandle {
    fn drop(&mut self) {
        self.ctl.stop.store(true, Ordering::Relaxed);
        imp::wake(&self.ctl);
    }
}

pub fn parse_address(addr: &str) -> Result<SocketAddr> {
    let a = addr.trim();
    if a.is_empty() {
        bail!("type the other PC's address");
    }
    let with_port = if a.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{a}]:{PORT}")
    } else if a.contains(':') {
        a.to_string()
    } else {
        format!("{a}:{PORT}")
    };
    with_port.to_socket_addrs()?.next().ok_or_else(|| anyhow!("couldn't find {a}"))
}

/// Connects this PC's keyboard and mouse to the other PC.
pub fn start_main(addr: String, code: String, name: String, side: ScreenSide, share_clipboard: bool, repaint: Arc<dyn Fn() + Send + Sync>) -> MainHandle {
    let (tx, rx) = mpsc::channel();
    let ctl = Ctl::new();
    let c2 = ctl.clone();
    let send: Arc<dyn Fn(MainEvent) + Send + Sync> = {
        let tx = Mutex::new(tx);
        Arc::new(move |e: MainEvent| {
            let _ = tx.lock().send(e);
            repaint();
        })
    };
    std::thread::Builder::new()
        .name("rr-kvm-main".into())
        .spawn(move || {
            let r = run_main(addr, code, name, side, share_clipboard, c2.clone(), send.clone());
            c2.stop.store(true, Ordering::Relaxed);
            imp::wake(&c2);
            match r {
                Ok(why) => send(MainEvent::Closed(why)),
                Err(e) => send(MainEvent::Failed(friendly(&e))),
            }
        })
        .ok();
    MainHandle { rx, ctl }
}

fn friendly(e: &anyhow::Error) -> String {
    let s = format!("{e:#}");
    if s.contains("refused") {
        "The other PC isn't sharing its keyboard and mouse (nothing answered on that address).".into()
    } else if s.contains("closed") || s.contains("wrong code") {
        "The other PC didn't accept the code. Check the code it shows.".into()
    } else if s.contains("timed out") || s.contains("didn't answer") {
        "The other PC didn't answer. Check the address and that both PCs are on the same network.".into()
    } else {
        s
    }
}

fn run_main(addr: String, code: String, name: String, side: ScreenSide, share_clipboard: bool, ctl: Arc<Ctl>, send: Arc<dyn Fn(MainEvent) + Send + Sync>) -> Result<String> {
    let sa = parse_address(&addr)?;
    let stream = TcpStream::connect_timeout(&sa, Duration::from_secs(6))?;
    let (mut w, mut r) = handshake(stream, &code, true)?;
    w.send(&Msg::Hello { name, w: 0, h: 0, ver: 1 })?;
    let started = Instant::now();
    let (their, rw, rh) = loop {
        match r.recv()? {
            Some(Msg::Hello { name, w, h, .. }) => break (name, w, h),
            Some(_) => {}
            None if started.elapsed() > Duration::from_secs(8) => bail!("timed out"),
            None => {}
        }
    };
    if rw <= 0 || rh <= 0 {
        bail!("the other PC sent no screen size");
    }
    let local = imp::main_desktop()?;
    send(MainEvent::Connected { name: their.chars().take(64).collect(), w: rw, h: rh });

    // Capture → network.
    let (out_tx, out_rx) = mpsc::channel::<Msg>();
    let cross = Crossing::new(local, (rw, rh), side);
    {
        let (ctl, send) = (ctl.clone(), send.clone());
        let out_tx = out_tx.clone();
        std::thread::Builder::new()
            .name("rr-kvm-capture".into())
            .spawn(move || {
                if let Err(e) = imp::capture(cross, out_tx, ctl.clone(), send.clone()) {
                    send(MainEvent::Failed(format!("Couldn't read this PC's keyboard and mouse: {e}")));
                    ctl.stop.store(true, Ordering::Relaxed);
                }
            })
            .ok();
    }
    let clip = share_clipboard.then(Clip::start);
    let mut last_clip: Option<String> = None;
    let mut last_seen = Instant::now();
    let mut last_ping = Instant::now();
    let why = loop {
        if ctl.stop.load(Ordering::Relaxed) {
            break "Disconnected".to_string();
        }
        // Send what the capture produced.
        loop {
            match out_rx.try_recv() {
                Ok(m) => {
                    if let (Msg::Enter { .. }, Some(c)) = (&m, &clip) {
                        if let Some(t) = c.get().and_then(clip_text) {
                            if last_clip.as_ref() != Some(&t) {
                                last_clip = Some(t.clone());
                                w.send(&Msg::Clipboard { text: t })?;
                            }
                        }
                    }
                    w.send(&m)?;
                    last_ping = Instant::now();
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        if last_ping.elapsed() > Duration::from_secs(2) {
            w.send(&Msg::Ping)?;
            last_ping = Instant::now();
        }
        // Read with a short timeout so input stays snappy.
        r.stream.set_read_timeout(Some(Duration::from_millis(4))).ok();
        match r.recv() {
            Ok(Some(Msg::Clipboard { text })) => {
                last_seen = Instant::now();
                if let (Some(c), Some(t)) = (&clip, clip_text(text)) {
                    last_clip = Some(t.clone());
                    c.set(t);
                }
            }
            Ok(Some(_)) => last_seen = Instant::now(),
            Ok(None) => {
                if last_seen.elapsed() > Duration::from_secs(8) {
                    break "The other PC stopped answering".into();
                }
            }
            Err(_) => break "The other PC disconnected".into(),
        }
    };
    ctl.come_back.store(true, Ordering::Relaxed);
    ctl.stop.store(true, Ordering::Relaxed);
    imp::wake(&ctl);
    Ok(why)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum KeyOutcome {
    /// Sent to the other PC (keep it from this PC).
    Sent,
    /// Scroll Lock: the keyboard and mouse came back.
    CameBack,
    /// Belongs to this PC (a key let go that was pressed here).
    Local,
}

/// What the capture keeps while running, the same on every system.
pub struct CaptureState {
    pub cross: Crossing,
    pub out: mpsc::Sender<Msg>,
    pub ctl: Arc<Ctl>,
    pub send: Arc<dyn Fn(MainEvent) + Send + Sync>,
    pub keys: HashSet<(u8, bool)>,
    pub buttons: HashSet<u8>,
}

impl CaptureState {
    fn new(cross: Crossing, out: mpsc::Sender<Msg>, ctl: Arc<Ctl>, send: Arc<dyn Fn(MainEvent) + Send + Sync>) -> Self {
        Self { cross, out, ctl, send, keys: HashSet::new(), buttons: HashSet::new() }
    }
    pub fn on_other(&self) -> bool {
        self.ctl.on_other.load(Ordering::Relaxed)
    }
    fn went(&mut self, there: bool) {
        self.ctl.on_other.store(there, Ordering::Relaxed);
        (self.send)(MainEvent::OnOther(there));
    }
    /// The pointer reached (x, y) on this PC. Returns where it lands on the other PC if it crossed.
    pub fn local_move(&mut self, x: i32, y: i32) -> Option<(i32, i32)> {
        let (rx, ry) = self.cross.enter(x, y)?;
        let _ = self.out.send(Msg::Enter { x: rx, y: ry });
        self.went(true);
        Some((rx, ry))
    }
    /// The pointer moved by (dx, dy) while on the other PC. Returns this PC's point if it came back.
    pub fn remote_move(&mut self, dx: i32, dy: i32) -> Option<(i32, i32)> {
        match self.cross.step(dx, dy) {
            Step::There(x, y) => {
                let _ = self.out.send(Msg::Move { x, y });
                None
            }
            Step::Back(x, y) => {
                self.leave();
                Some((x, y))
            }
        }
    }
    /// Lets go of everything held on the other PC and comes back.
    pub fn leave(&mut self) {
        for (c, e) in self.keys.drain() {
            let _ = self.out.send(Msg::Key { code: c, ext: e, down: false });
        }
        for b in self.buttons.drain() {
            let _ = self.out.send(Msg::Button { b, down: false });
        }
        let _ = self.out.send(Msg::Leave);
        self.went(false);
    }
    /// A key while on the other PC.
    pub fn key(&mut self, code: u8, ext: bool, down: bool) -> KeyOutcome {
        if code == SCROLL_LOCK && !ext {
            if down {
                self.leave();
                return KeyOutcome::CameBack;
            }
            return KeyOutcome::Sent;
        }
        if down {
            self.keys.insert((code, ext));
        } else if !self.keys.remove(&(code, ext)) {
            // A key let go that went down on this PC: let this PC have it.
            return KeyOutcome::Local;
        }
        let _ = self.out.send(Msg::Key { code, ext, down });
        KeyOutcome::Sent
    }
    pub fn button(&mut self, b: u8, down: bool) {
        if down {
            self.buttons.insert(b);
        } else {
            self.buttons.remove(&b);
        }
        let _ = self.out.send(Msg::Button { b, down });
    }
    pub fn wheel(&mut self, v: i16, horizontal: bool) {
        let _ = self.out.send(Msg::Wheel { v, horizontal });
    }
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub fn desktop() -> Result<Rect> {
        let r = unsafe {
            Rect {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        };
        if r.w <= 0 || r.h <= 0 {
            bail!("no screen found");
        }
        Ok(r)
    }

    pub fn main_desktop() -> Result<Rect> {
        desktop()
    }

    fn send(inputs: &[INPUT]) {
        unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
        let mut i: INPUT = unsafe { std::mem::zeroed() };
        i.r#type = INPUT_MOUSE;
        i.Anonymous.mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        i
    }

    fn kb(scan: u16, flags: u32) -> INPUT {
        let mut i: INPUT = unsafe { std::mem::zeroed() };
        i.r#type = INPUT_KEYBOARD;
        i.Anonymous.ki = KEYBDINPUT { wVk: 0, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        i
    }

    pub struct Injector {
        d: Rect,
    }

    impl Injector {
        pub fn open() -> Result<Self> {
            Ok(Self { d: desktop()? })
        }
        /// (x, y) counted from the top-left of the whole desktop.
        pub fn move_to(&mut self, x: i32, y: i32) {
            if let Ok(d) = desktop() {
                self.d = d;
            }
            let nx = (x.clamp(0, self.d.w - 1) as i64 * 65535 / (self.d.w.max(2) as i64 - 1)) as i32;
            let ny = (y.clamp(0, self.d.h - 1) as i64 * 65535 / (self.d.h.max(2) as i64 - 1)) as i32;
            send(&[mouse(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)]);
        }
        pub fn button(&mut self, b: u8, down: bool) {
            let (flag, data) = match (b, down) {
                (1, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (1, false) => (MOUSEEVENTF_LEFTUP, 0),
                (2, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (2, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (3, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (3, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (4, true) => (MOUSEEVENTF_XDOWN, 1),
                (4, false) => (MOUSEEVENTF_XUP, 1),
                (5, true) => (MOUSEEVENTF_XDOWN, 2),
                (5, false) => (MOUSEEVENTF_XUP, 2),
                _ => return,
            };
            send(&[mouse(0, 0, data, flag)]);
        }
        pub fn wheel(&mut self, v: i16, horizontal: bool) {
            send(&[mouse(0, 0, v as i32, if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL })]);
        }
        pub fn key(&mut self, code: u8, ext: bool, down: bool) {
            let mut f = KEYEVENTF_SCANCODE;
            if ext {
                f |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                f |= KEYEVENTF_KEYUP;
            }
            send(&[kb(code as u16, f)]);
        }
    }

    struct St {
        cap: CaptureState,
        center: (i32, i32),
    }

    thread_local! {
        static ST: RefCell<Option<St>> = const { RefCell::new(None) };
    }

    fn buttons_held() -> bool {
        unsafe { [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|v| GetAsyncKeyState(*v as i32) as u16 & 0x8000 != 0) }
    }

    unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && l != 0 {
            let info = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
            if info.flags & LLMHF_INJECTED == 0 {
                let eat = ST.with(|s| {
                    let mut g = s.borrow_mut();
                    let Some(st) = g.as_mut() else { return false };
                    let msg = w as u32;
                    if !st.cap.on_other() {
                        if msg == WM_MOUSEMOVE && !buttons_held() && st.cap.local_move(info.pt.x, info.pt.y).is_some() {
                            unsafe { SetCursorPos(st.center.0, st.center.1) };
                            return true;
                        }
                        return false;
                    }
                    match msg {
                        WM_MOUSEMOVE => {
                            let (dx, dy) = (info.pt.x - st.center.0, info.pt.y - st.center.1);
                            if (dx, dy) != (0, 0) {
                                if let Some((bx, by)) = st.cap.remote_move(dx, dy) {
                                    unsafe { SetCursorPos(bx, by) };
                                }
                            }
                        }
                        WM_LBUTTONDOWN => st.cap.button(1, true),
                        WM_LBUTTONUP => st.cap.button(1, false),
                        WM_MBUTTONDOWN => st.cap.button(2, true),
                        WM_MBUTTONUP => st.cap.button(2, false),
                        WM_RBUTTONDOWN => st.cap.button(3, true),
                        WM_RBUTTONUP => st.cap.button(3, false),
                        WM_XBUTTONDOWN | WM_XBUTTONUP => {
                            let which = (info.mouseData >> 16) as u16;
                            st.cap.button(if which == 1 { 4 } else { 5 }, msg == WM_XBUTTONDOWN);
                        }
                        WM_MOUSEWHEEL => st.cap.wheel((info.mouseData >> 16) as i16, false),
                        WM_MOUSEHWHEEL => st.cap.wheel((info.mouseData >> 16) as i16, true),
                        _ => {}
                    }
                    true
                });
                if eat {
                    return 1;
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
    }

    unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && l != 0 {
            let kbd = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
            if kbd.flags & LLKHF_INJECTED == 0 {
                let eat = ST.with(|s| {
                    let mut g = s.borrow_mut();
                    let Some(st) = g.as_mut() else { return false };
                    if !st.cap.on_other() {
                        return false;
                    }
                    let down = matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
                    let mut sc = kbd.scanCode as u8;
                    let mut ext = kbd.flags & LLKHF_EXTENDED != 0;
                    match kbd.vkCode {
                        0x5B => (sc, ext) = (0x5B, true),
                        0x5C => (sc, ext) = (0x5C, true),
                        0x5D => (sc, ext) = (0x5D, true),
                        _ => {}
                    }
                    match st.cap.key(sc, ext, down) {
                        KeyOutcome::CameBack => {
                            let p = st.cap.cross.back_point();
                            unsafe { SetCursorPos(p.0, p.1) };
                            true
                        }
                        KeyOutcome::Sent => true,
                        KeyOutcome::Local => false,
                    }
                });
                if eat {
                    return 1;
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
    }

    pub fn wake(ctl: &Ctl) {
        let t = ctl.thread.load(Ordering::Relaxed);
        if t != 0 {
            unsafe { PostThreadMessageW(t, WM_APP + 7, 0, 0) };
        }
    }

    pub fn capture(cross: Crossing, out: mpsc::Sender<Msg>, ctl: Arc<Ctl>, send: Arc<dyn Fn(MainEvent) + Send + Sync>) -> Result<()> {
        let l = cross.local;
        let center = (l.x + l.w / 2, l.y + l.h / 2);
        ST.with(|s| *s.borrow_mut() = Some(St { cap: CaptureState::new(cross, out, ctl.clone(), send), center }));
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Make sure this thread has a message queue before anyone posts to it.
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            ctl.thread.store(GetCurrentThreadId(), Ordering::Relaxed);
            let hm = GetModuleHandleW(std::ptr::null());
            let mh = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hm, 0);
            let kh = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), hm, 0);
            if mh.is_null() || kh.is_null() {
                if !mh.is_null() {
                    UnhookWindowsHookEx(mh);
                }
                if !kh.is_null() {
                    UnhookWindowsHookEx(kh);
                }
                bail!("Windows refused the keyboard and mouse hooks");
            }
            let timer = SetTimer(std::ptr::null_mut(), 0, 200, None);
            loop {
                let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                if r <= 0 || ctl.stop.load(Ordering::Relaxed) {
                    break;
                }
                if ctl.come_back.swap(false, Ordering::Relaxed) {
                    ST.with(|s| {
                        if let Some(st) = s.borrow_mut().as_mut() {
                            if st.cap.on_other() {
                                let p = st.cap.cross.back_point();
                                st.cap.leave();
                                SetCursorPos(p.0, p.1);
                            }
                        }
                    });
                }
                DispatchMessageW(&msg);
            }
            KillTimer(std::ptr::null_mut(), timer);
            ST.with(|s| {
                if let Some(mut st) = s.borrow_mut().take() {
                    if st.cap.on_other() {
                        let p = st.cap.cross.back_point();
                        st.cap.leave();
                        SetCursorPos(p.0, p.1);
                    }
                }
            });
            UnhookWindowsHookEx(mh);
            UnhookWindowsHookEx(kh);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- Linux (X11)

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::*;
    use x11rb::protocol::xtest::ConnectionExt as _;
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;
    use x11rb::CURRENT_TIME;
    use std::sync::Arc;

    /// Which X display to use. The tests run both PCs on one machine with two displays.
    fn display(role: &str) -> Option<String> {
        std::env::var(format!("RR_KVM_{role}_DISPLAY")).ok().or_else(|| std::env::var("DISPLAY").ok())
    }

    fn connect() -> Result<(RustConnection, Window, i32, i32)> {
        connect_as("USED")
    }

    fn connect_as(role: &str) -> Result<(RustConnection, Window, i32, i32)> {
        let Some(d) = display(role) else {
            bail!("this needs an X11 desktop (on Wayland, apps can't share the keyboard and mouse this way)");
        };
        let (conn, n) = x11rb::connect(Some(&d)).context("connecting to the X display")?;
        let s = &conn.setup().roots[n];
        let (root, w, h) = (s.root, s.width_in_pixels as i32, s.height_in_pixels as i32);
        Ok((conn, root, w, h))
    }

    pub fn desktop() -> Result<Rect> {
        let (_, _, w, h) = connect()?;
        Ok(Rect { x: 0, y: 0, w, h })
    }

    pub fn main_desktop() -> Result<Rect> {
        let (_, _, w, h) = connect_as("MAIN")?;
        Ok(Rect { x: 0, y: 0, w, h })
    }

    pub struct Injector {
        conn: RustConnection,
        root: Window,
    }

    impl Injector {
        pub fn open() -> Result<Self> {
            let (conn, root, _, _) = connect()?;
            conn.xtest_get_version(2, 2)?.reply().context("XTEST extension")?;
            Ok(Self { conn, root })
        }
        fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
            let _ = self.conn.xtest_fake_input(kind, detail, 0, self.root, x, y, 0);
            let _ = self.conn.flush();
        }
        pub fn move_to(&mut self, x: i32, y: i32) {
            self.fake(6, 0, x as i16, y as i16);
        }
        pub fn button(&mut self, b: u8, down: bool) {
            let n = match b {
                1 => 1,
                2 => 2,
                3 => 3,
                4 => 8,
                5 => 9,
                _ => return,
            };
            self.fake(if down { 4 } else { 5 }, n, 0, 0);
        }
        pub fn wheel(&mut self, v: i16, horizontal: bool) {
            let n = match (horizontal, v > 0) {
                (false, true) => 4,
                (false, false) => 5,
                (true, true) => 7,
                (true, false) => 6,
            };
            let steps = ((v.unsigned_abs() as u32 + 119) / 120).clamp(1, 10);
            for _ in 0..steps {
                self.fake(4, n, 0, 0);
                self.fake(5, n, 0, 0);
            }
        }
        pub fn key(&mut self, code: u8, ext: bool, down: bool) {
            if let Some(k) = crate::host::x_keycode(code, ext) {
                self.fake(if down { 2 } else { 3 }, k, 0, 0);
            }
        }
    }

    /// X keycode back to a PC scancode.
    pub fn scancode(keycode: u8) -> Option<(u8, bool)> {
        for ext in [false, true] {
            for code in 0u8..0x80 {
                if crate::host::x_keycode(code, ext) == Some(keycode) {
                    return Some((code, ext));
                }
            }
        }
        None
    }

    pub fn wake(_ctl: &Ctl) {}

    pub fn capture(cross: Crossing, out: mpsc::Sender<Msg>, ctl: Arc<Ctl>, send: Arc<dyn Fn(MainEvent) + Send + Sync>) -> Result<()> {
        let (conn, root, _, _) = connect_as("MAIN")?;
        let l = cross.local;
        let center = ((l.x + l.w / 2) as i16, (l.y + l.h / 2) as i16);
        let mut cap = CaptureState::new(cross, out, ctl.clone(), send);
        let ungrab = |conn: &RustConnection| {
            let _ = conn.ungrab_pointer(CURRENT_TIME);
            let _ = conn.ungrab_keyboard(CURRENT_TIME);
            let _ = conn.flush();
        };
        let warp = |conn: &RustConnection, x: i16, y: i16| {
            let _ = conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x, y);
            let _ = conn.flush();
        };
        let come_back = |cap: &mut CaptureState, conn: &RustConnection| {
            let p = cap.cross.back_point();
            cap.leave();
            ungrab(conn);
            warp(conn, p.0 as i16, p.1 as i16);
        };
        while !ctl.stop.load(Ordering::Relaxed) {
            if ctl.come_back.swap(false, Ordering::Relaxed) && cap.on_other() {
                come_back(&mut cap, &conn);
            }
            if !cap.on_other() {
                // Drain events from an earlier grab.
                while let Ok(Some(_)) = conn.poll_for_event() {}
                let q = conn.query_pointer(root)?.reply()?;
                let held = u16::from(q.mask) & (u16::from(KeyButMask::BUTTON1) | u16::from(KeyButMask::BUTTON2) | u16::from(KeyButMask::BUTTON3)) != 0;
                if !held {
                    let (x, y) = (q.root_x as i32, q.root_y as i32);
                    if cap.cross.clone().enter(x, y).is_some() {
                        let mask = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
                        let pg = conn.grab_pointer(false, root, mask, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, CURRENT_TIME)?.reply()?;
                        let kg = conn.grab_keyboard(false, root, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?;
                        if pg.status == GrabStatus::SUCCESS && kg.status == GrabStatus::SUCCESS {
                            cap.local_move(x, y);
                            warp(&conn, center.0, center.1);
                            // Skip the motion the warp itself makes.
                            std::thread::sleep(Duration::from_millis(5));
                            while let Ok(Some(_)) = conn.poll_for_event() {}
                        } else {
                            // Another app holds the keyboard or mouse (a menu is open): try again later.
                            ungrab(&conn);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            let mut any = false;
            while let Some(ev) = conn.poll_for_event()? {
                any = true;
                match ev {
                    Event::MotionNotify(m) => {
                        let (dx, dy) = (m.root_x as i32 - center.0 as i32, m.root_y as i32 - center.1 as i32);
                        if (dx, dy) == (0, 0) {
                            continue;
                        }
                        if let Some((bx, by)) = cap.remote_move(dx, dy) {
                            ungrab(&conn);
                            warp(&conn, bx as i16, by as i16);
                            break;
                        }
                        warp(&conn, center.0, center.1);
                    }
                    Event::ButtonPress(b) | Event::ButtonRelease(b) => {
                        let down = matches!(ev, Event::ButtonPress(_));
                        match b.detail {
                            1 => cap.button(1, down),
                            2 => cap.button(2, down),
                            3 => cap.button(3, down),
                            8 => cap.button(4, down),
                            9 => cap.button(5, down),
                            4 if down => cap.wheel(120, false),
                            5 if down => cap.wheel(-120, false),
                            6 if down => cap.wheel(-120, true),
                            7 if down => cap.wheel(120, true),
                            _ => {}
                        }
                    }
                    Event::KeyPress(k) | Event::KeyRelease(k) => {
                        let down = matches!(ev, Event::KeyPress(_));
                        if let Some((sc, ext)) = scancode(k.detail) {
                            if cap.key(sc, ext, down) == KeyOutcome::CameBack {
                                let p = cap.cross.back_point();
                                ungrab(&conn);
                                warp(&conn, p.0 as i16, p.1 as i16);
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !any {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if cap.on_other() {
            come_back(&mut cap, &conn);
        }
        ungrab(&conn);
        Ok(())
    }
}

// ---------------------------------------------------------------- elsewhere (macOS later)

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::*;
    pub fn desktop() -> Result<Rect> {
        bail!("keyboard and mouse sharing isn't available on this system yet")
    }
    pub fn main_desktop() -> Result<Rect> {
        desktop()
    }
    pub struct Injector;
    impl Injector {
        pub fn open() -> Result<Self> {
            bail!("not available")
        }
        pub fn move_to(&mut self, _: i32, _: i32) {}
        pub fn button(&mut self, _: u8, _: bool) {}
        pub fn wheel(&mut self, _: i16, _: bool) {}
        pub fn key(&mut self, _: u8, _: bool, _: bool) {}
    }
    pub fn wake(_: &Ctl) {}
    pub fn capture(_: Crossing, _: mpsc::Sender<Msg>, _: Arc<Ctl>, _: Arc<dyn Fn(MainEvent) + Send + Sync>) -> Result<()> {
        bail!("not available")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Rect {
        Rect { x: 0, y: 0, w: 1920, h: 1080 }
    }

    #[test]
    fn crossing_right_and_back() {
        let mut c = Crossing::new(screen(), (2560, 1440), ScreenSide::Right);
        assert_eq!(c.enter(1000, 540), None);
        assert_eq!(c.enter(1919, 540), Some((0, 720)));
        assert_eq!(c.step(100, 0), Step::There(100, 720));
        assert_eq!(c.step(5000, 5000), Step::There(2559, 1439), "stays on the other screen");
        assert_eq!(c.step(-2559, -1439), Step::There(0, 0));
        assert_eq!(c.step(-1, 0), Step::Back(1917, 0));
    }

    #[test]
    fn crossing_other_sides() {
        let mut c = Crossing::new(screen(), (1280, 800), ScreenSide::Left);
        assert_eq!(c.enter(0, 1079), Some((1279, 799)));
        assert!(matches!(c.step(1, 0), Step::Back(2, _)));

        let mut c = Crossing::new(Rect { x: -1920, y: 0, w: 3840, h: 1080 }, (1920, 1080), ScreenSide::Above);
        assert_eq!(c.enter(0, 0), Some((959, 1079)));
        assert!(matches!(c.step(0, 1), Step::Back(_, 2)));

        let mut c = Crossing::new(screen(), (1920, 1080), ScreenSide::Below);
        assert_eq!(c.enter(960, 1079), Some((960, 0)));
        assert_eq!(c.back_point(), (960, 1077));
    }

    #[test]
    fn capture_state_releases_held_keys_and_scroll_lock_comes_back() {
        let (tx, rx) = mpsc::channel();
        let ctl = Ctl::new();
        let mut cap = CaptureState::new(Crossing::new(screen(), (1000, 1000), ScreenSide::Right), tx, ctl.clone(), Arc::new(|_| {}));
        assert!(cap.local_move(1919, 0).is_some());
        assert!(cap.on_other());
        assert_eq!(cap.key(0x1E, false, true), KeyOutcome::Sent); // A down
        cap.button(1, true);
        assert_eq!(cap.key(0x2E, false, false), KeyOutcome::Local, "a key pressed here stays here");
        assert_eq!(cap.key(SCROLL_LOCK, false, true), KeyOutcome::CameBack);
        assert!(!cap.on_other());
        let sent: Vec<Msg> = rx.try_iter().collect();
        assert!(sent.contains(&Msg::Key { code: 0x1E, ext: false, down: false }), "held key let go: {sent:?}");
        assert!(sent.contains(&Msg::Button { b: 1, down: false }));
        assert_eq!(sent.last(), Some(&Msg::Leave));
    }

    #[test]
    fn codes_and_addresses() {
        assert_eq!(clean_code(" K7QM-29fx hp4d "), "k7qm29fxhp4d");
        assert_eq!(parse_address("127.0.0.1").unwrap().port(), PORT);
        assert_eq!(parse_address("127.0.0.1:5000").unwrap().port(), 5000);
        assert!(parse_address("").is_err());
    }

    fn pair(code_used: &str, code_main: &str) -> (Result<(Writer, Reader)>, Result<(Writer, Reader)>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        let cm = code_main.to_string();
        let t = std::thread::spawn(move || handshake(TcpStream::connect(a).unwrap(), &cm, true));
        let (s, _) = l.accept().unwrap();
        let used = handshake(s, code_used, false);
        (used, t.join().unwrap())
    }

    #[test]
    fn channel_round_trip_and_wrong_code() {
        let (u, m) = pair("abcd-1234", "ABCD 1234");
        let (mut uw, mut ur) = u.unwrap();
        let (mut mw, mut mr) = m.unwrap();
        mw.send(&Msg::Key { code: 0x1E, ext: false, down: true }).unwrap();
        mw.send(&Msg::Clipboard { text: "héllo".into() }).unwrap();
        let mut got = Vec::new();
        while got.len() < 2 {
            if let Some(m) = ur.recv().unwrap() {
                got.push(m);
            }
        }
        assert_eq!(got[1], Msg::Clipboard { text: "héllo".into() });
        uw.send(&Msg::Hello { name: "x".into(), w: 1, h: 2, ver: 1 }).unwrap();
        let back = loop {
            if let Some(m) = mr.recv().unwrap() {
                break m;
            }
        };
        assert!(matches!(back, Msg::Hello { h: 2, .. }));

        let (u, m) = pair("right-code", "wrong-code");
        let (_, mut ur) = u.unwrap();
        let (mut mw, _) = m.unwrap();
        mw.send(&Msg::Ping).unwrap();
        let err = loop {
            match ur.recv() {
                Ok(None) => continue,
                other => break other,
            }
        };
        assert!(err.unwrap_err().to_string().contains("wrong code"));
    }

    /// Both ends over the network on one PC: a wrong code is refused, the right one connects
    /// and the used side reports who connected.
    #[test]
    fn used_side_accepts_the_right_code_only() {
        if desktop().is_err() {
            eprintln!("no desktop here; skipping");
            return;
        }
        let used = start_used("good-code".into(), "Studio".into(), 47292, Arc::new(|| {}));
        assert_eq!(used.rx.recv_timeout(Duration::from_secs(5)).unwrap(), UsedEvent::Listening(47292));
        let bad = start_main("127.0.0.1:47292".into(), "bad-code".into(), "Laptop".into(), ScreenSide::Right, false, Arc::new(|| {}));
        assert!(matches!(used.rx.recv_timeout(Duration::from_secs(10)).unwrap(), UsedEvent::WrongCode(_)));
        assert!(matches!(bad.rx.recv_timeout(Duration::from_secs(10)).unwrap(), MainEvent::Failed(_)));
        drop(bad);
        let good = start_main("127.0.0.1:47292".into(), "GOOD CODE".into(), "Laptop".into(), ScreenSide::Right, false, Arc::new(|| {}));
        match good.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            MainEvent::Connected { name, w, h } => {
                assert_eq!(name, "Studio");
                assert!(w > 0 && h > 0);
            }
            e => panic!("expected Connected, got {e:?}"),
        }
        assert!(matches!(used.rx.recv_timeout(Duration::from_secs(5)).unwrap(), UsedEvent::Connected { ref name, .. } if name == "Laptop"));
        drop(good);
        assert!(matches!(used.rx.recv_timeout(Duration::from_secs(12)).unwrap(), UsedEvent::Disconnected(_)));
    }

    /// Two PCs on one machine: the main PC on X display :92, the other on :91 (both Xvfb,
    /// kept apart from :77, where other tests move the pointer).
    /// Runs only with RR_TEST_KVM=1.
    #[cfg(target_os = "linux")]
    #[test]
    fn live_two_screens() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt as _;
        use x11rb::protocol::xtest::ConnectionExt as _;
        if std::env::var_os("RR_TEST_KVM").is_none() {
            eprintln!("set RR_TEST_KVM=1 with Xvfb on :92 and :91 to run");
            return;
        }
        std::env::set_var("RR_KVM_MAIN_DISPLAY", ":92");
        std::env::set_var("RR_KVM_USED_DISPLAY", ":91");
        let (mc, mn) = x11rb::connect(Some(":92")).unwrap();
        let (uc, un) = x11rb::connect(Some(":91")).unwrap();
        let (mroot, mw, mh) = { let s = &mc.setup().roots[mn]; (s.root, s.width_in_pixels as i16, s.height_in_pixels as i16) };
        let uroot = uc.setup().roots[un].root;
        let fake = |kind: u8, detail: u8, x: i16, y: i16| {
            mc.xtest_fake_input(kind, detail, 0, mroot, x, y, 0).unwrap();
            mc.flush().unwrap();
            std::thread::sleep(Duration::from_millis(60));
        };
        fake(6, 0, mw / 2, mh / 2);

        let used = start_used("live-code".into(), "Studio".into(), 47293, Arc::new(|| {}));
        assert_eq!(used.rx.recv_timeout(Duration::from_secs(5)).unwrap(), UsedEvent::Listening(47293));
        let main = start_main("127.0.0.1:47293".into(), "live-code".into(), "Laptop".into(), ScreenSide::Right, false, Arc::new(|| {}));
        assert!(matches!(main.rx.recv_timeout(Duration::from_secs(10)).unwrap(), MainEvent::Connected { .. }));
        std::thread::sleep(Duration::from_millis(300));

        // Push the pointer to the right edge: it crosses.
        fake(6, 0, mw - 1, mh / 2);
        assert_eq!(main.rx.recv_timeout(Duration::from_secs(5)).unwrap(), MainEvent::OnOther(true));
        std::thread::sleep(Duration::from_millis(100));
        // Move 100 px right: the other screen's pointer follows.
        fake(6, 0, mw / 2 + 100, mh / 2);
        std::thread::sleep(Duration::from_millis(300));
        let q = uc.query_pointer(uroot).unwrap().reply().unwrap();
        assert!((95..=105).contains(&q.root_x), "pointer x on the other PC: {}", q.root_x);
        // Press and hold A (X keycode 38): it's held on the other PC.
        fake(2, 38, 0, 0);
        std::thread::sleep(Duration::from_millis(200));
        let km = uc.query_keymap().unwrap().reply().unwrap().keys;
        assert!(km[38 / 8] & (1 << (38 % 8)) != 0, "A is down on the other PC");
        // Scroll Lock (X keycode 78) brings everything back and lets go of A there.
        fake(2, 78, 0, 0);
        fake(3, 78, 0, 0);
        assert_eq!(main.rx.recv_timeout(Duration::from_secs(5)).unwrap(), MainEvent::OnOther(false));
        std::thread::sleep(Duration::from_millis(300));
        let km = uc.query_keymap().unwrap().reply().unwrap().keys;
        assert!(km[38 / 8] & (1 << (38 % 8)) == 0, "A was let go on the other PC");
        fake(3, 38, 0, 0);
        let q = mc.query_pointer(mroot).unwrap().reply().unwrap();
        assert!(q.root_x >= mw - 4, "pointer back at this PC's right edge: {}", q.root_x);
        drop(main);
        assert!(matches!(used.rx.recv_timeout(Duration::from_secs(5)).unwrap(), UsedEvent::Connected { .. }));
    }
}
