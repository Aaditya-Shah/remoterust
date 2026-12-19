//! The product demo: RemoteRust plays itself. A cursor glides and clicks through every part of
//! the app with captions, using made-up devices, so nothing real is touched. It plays on first
//! launch and from About or Settings, and the same timeline can be recorded to an MP4
//! (RR_DEMO=1 RR_VIEW=showcase RR_RECORD=out.mp4), which is how the launch video is made.

use super::*;
use crate::host::{HostEvent, HostHandle, Live};
use std::io::Write as _;

/// What happens at a moment of the demo.
#[derive(Clone)]
enum Act {
    /// Glide the cursor to a control (by its mark) over some seconds.
    Move(&'static str, f32),
    /// Press: a ripple under the cursor.
    Click,
    Caption(&'static str, &'static str),
    HideCaption,
    Do(Step),
    /// Type text into something over some seconds.
    Type(Field, &'static str, f32),
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    EdName,
    EdHost,
    EdUser,
    Terminal,
    Chat,
    ConnectId,
}

#[derive(Clone)]
enum Step {
    View(View),
    NewDevice,
    EdTab(EditorTab),
    EdAutoSudo,
    EdSave,
    OpenTerminal(&'static str, &'static str, &'static str),
    TermOut(&'static str),
    OpenFiles,
    Home,
    OpenDesktop(&'static str, u8),
    TunnelOn,
    ShareStart,
    ShareAsk,
    ShareAllow,
    GuestSays(&'static str),
    ChatSend,
    OpenConnectId,
    CloseConnectId,
    End,
}

/// Where the cursor is headed.
struct Glide {
    key: &'static str,
    from: egui::Pos2,
    start: f32,
    secs: f32,
}

struct Typing {
    field: Field,
    text: &'static str,
    start: f32,
    secs: f32,
    shown: usize,
}

struct Saved {
    db: Db,
    view: View,
    tabs: Vec<Tab>,
    active: Option<usize>,
    demo: bool,
    ts: Option<Result<tailscale::Snapshot, String>>,
    applied: Option<(bool, f32)>,
}

pub(super) struct Recorder {
    child: Arc<parking_lot::Mutex<Option<std::process::Child>>>,
    stdin: Arc<parking_lot::Mutex<Option<std::process::ChildStdin>>>,
    started: Arc<std::sync::atomic::AtomicBool>,
    pub fps: f64,
    pub frame: u64,
    path: String,
}

pub(super) struct Showcase {
    /// Seconds into the demo.
    pub t: f32,
    origin: f64,
    last: f32,
    next: usize,
    cursor: egui::Pos2,
    /// Cursor path while recording, in screen pixels: [t, x, y], for the video editor.
    track: Vec<[f32; 3]>,
    glide: Option<Glide>,
    clicks: Vec<(egui::Pos2, f32)>,
    caption: Option<(&'static str, &'static str, f32)>,
    caption_out: Option<(&'static str, &'static str, f32)>,
    typing: Vec<Typing>,
    saved: Option<Saved>,
    share_tx: Option<std::sync::mpsc::Sender<HostEvent>>,
    upload_at: Option<f32>,
    pub recorder: Option<Recorder>,
    finished: bool,
    /// The launch music (not while recording; the video gets its own soundtrack).
    music: Option<crate::music::Music>,
    /// Started by itself on the very first launch: the 6-step tour follows it.
    first_run: bool,
}

const INTRO: f32 = 4.6;
const OUTRO: f32 = 5.0;

/// One scene of the demo: what the narrator says (and how long the voice takes to say it,
/// measured from the recorded voice), then the cursor's moves, relative to the scene start.
struct Scene {
    say: &'static str,
    voice: f32,
    acts: Vec<(f32, Act)>,
}

/// The narrator's opening line, said over the title card.
pub const OPENING_LINE: &str = "Meet RemoteRust. Every device you own, one click away.";

fn scenes() -> Vec<Scene> {
    use Act::*;
    use Step as S;
    vec![
        Scene {
            say: "Your Windows PCs, your Mac, Linux servers, a Kali lab and your phones all live on one screen, each with a picture of its last session.",
            voice: 8.9,
            acts: vec![
                (0.0, Caption("Every device, one click away", "Windows, macOS, Linux, Kali, Android and iOS, each with a picture of its last session")),
                (0.2, Move("card:studio-win11", 1.2)),
                (1.8, Move("card:macbook-pro", 1.0)),
                (3.2, Move("card:kali-lab", 1.0)),
                (4.6, Move("card:home-server", 1.0)),
                (6.0, Move("card:iphone-15", 1.0)),
            ],
        },
        Scene {
            say: "Use Tailscale? Bring in every machine on your tailnet with a single click.",
            voice: 5.0,
            acts: vec![
                (0.0, Move("nav:Tailscale", 1.0)),
                (1.1, Click),
                (1.2, Do(S::View(View::Tailscale))),
                (1.3, Caption("Bring in your whole tailnet", "Every Tailscale machine, added with one click")),
                (3.6, Move("nav:All devices", 0.9)),
                (4.6, Click),
                (4.7, Do(S::View(View::All))),
            ],
        },
        Scene {
            say: "Adding a device takes seconds. Passwords and keys stay in an encrypted vault on your own PC.",
            voice: 6.5,
            acts: vec![
                (0.0, Move("btn:new-device", 1.0)),
                (1.1, Click),
                (1.2, Do(S::NewDevice)),
                (1.3, Caption("Add a device in seconds", "Passwords and keys stay in an encrypted vault on this PC")),
                (1.7, Move("ed:name", 0.7)),
                (2.5, Click),
                (2.6, Type(Field::EdName, "Living-room PC", 1.2)),
                (4.0, Move("ed:host", 0.6)),
                (4.7, Click),
                (4.8, Type(Field::EdHost, "100.94.12.7", 1.0)),
            ],
        },
        Scene {
            say: "Turn on auto sudo, and RemoteRust types the sudo password for you whenever a command asks for it.",
            voice: 5.6,
            acts: vec![
                (0.0, Move("ed:tab:SSH & sudo", 0.7)),
                (0.8, Click),
                (0.9, Do(S::EdTab(EditorTab::Ssh))),
                (1.2, Move("ed:user", 0.6)),
                (1.9, Click),
                (2.0, Type(Field::EdUser, "alex", 0.7)),
                (2.9, Move("ed:autosudo", 0.7)),
                (3.7, Click),
                (3.8, Do(S::EdAutoSudo)),
                (3.9, Caption("sudo, handled", "When a command asks for the sudo password, RemoteRust types it for you")),
                (5.0, Move("ed:save", 0.8)),
                (5.9, Click),
                (6.0, Do(S::EdSave)),
            ],
        },
        Scene {
            say: "Open a terminal in its own tab. Watch the password prompt get answered for you.",
            voice: 4.8,
            acts: vec![
                (0.0, Move("card:home-server:terminal", 1.0)),
                (1.1, Click),
                (1.2, Do(S::OpenTerminal("home-server", "Linux home-server 6.12.0-amd64 x86_64 GNU/Linux (Debian 13)", "admin"))),
                (1.3, Caption("A terminal that knows your devices", "Tabs, colours, snippets, and typing into many machines at once")),
                (1.8, Type(Field::Terminal, "sudo apt update", 1.0)),
                (3.0, Do(S::TermOut("\r\n[sudo] password for admin: "))),
                (3.6, Do(S::TermOut("\x1b[38;5;208m\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\x1b[0m  \x1b[2m(typed by RemoteRust)\x1b[0m\r\n"))),
                (4.2, Do(S::TermOut("Hit:1 http://deb.debian.org/debian trixie InRelease\r\nHit:2 http://security.debian.org/debian-security trixie-security InRelease\r\n\x1b[32mAll packages are up to date.\x1b[0m\r\n\x1b[1;32madmin@home-server\x1b[0m:\x1b[1;34m~\x1b[0m$ "))),
                (5.0, Type(Field::Terminal, "docker ps --format '{{.Names}}'", 1.2)),
                (6.4, Do(S::TermOut("\r\nhomeassistant\r\npihole\r\nnextcloud\r\n\x1b[1;32madmin@home-server\x1b[0m:\x1b[1;34m~\x1b[0m$ "))),
            ],
        },
        Scene {
            say: "Drag and drop files to and from any server, with live progress.",
            voice: 4.4,
            acts: vec![
                (0.0, Move("term:files", 0.9)),
                (1.0, Click),
                (1.1, Do(S::OpenFiles)),
                (1.2, Caption("Files by drag and drop", "Browse, upload and download over SFTP, with progress you can cancel")),
                (4.4, Move("tab:devices", 1.0)),
                (5.5, Click),
                (5.6, Do(S::Home)),
            ],
        },
        Scene {
            say: "Remote desktop opens in a tab too. Here is a Windows 11 PC, compressed for speed, with the Windows key sent to the remote machine.",
            voice: 7.9,
            acts: vec![
                (0.0, Move("card:studio-win11:desktop", 1.0)),
                (1.1, Click),
                (1.2, Do(S::OpenDesktop("studio-win11", 0))),
                (1.3, Caption("Remote desktop in a tab", "Compressed for speed, and the Windows key goes to the remote PC")),
                (2.0, Move("rdp:center", 1.4)),
                (4.0, Move("rdp:start", 1.0)),
                (5.1, Click),
                (6.2, Move("tab:devices", 1.0)),
                (7.3, Click),
                (7.4, Do(S::Home)),
            ],
        },
        Scene {
            say: "And here is a Kali Linux desktop, one tab over.",
            voice: 4.5,
            acts: vec![
                (0.0, Move("card:kali-lab:desktop", 1.0)),
                (1.1, Click),
                (1.2, Do(S::OpenDesktop("kali-lab", 3))),
                (1.3, Caption("Linux desktops too", "Ubuntu, Kali, Debian and Raspberry Pi over xrdp")),
                (2.0, Move("rdp:center", 1.4)),
                (4.0, Move("tab:devices", 1.0)),
                (5.1, Click),
                (5.2, Do(S::Home)),
            ],
        },
        Scene {
            say: "Macs connect over SSH, so your Mac's terminal is one click away.",
            voice: 4.5,
            acts: vec![
                (0.0, Move("card:macbook-pro:terminal", 1.0)),
                (1.1, Click),
                (1.2, Do(S::OpenTerminal("macbook-pro", "Darwin macbook-pro 25.2.0 arm64 (macOS 26.2)", "alex"))),
                (1.3, Caption("Your Mac, over SSH", "Turn on Remote Login on the Mac and it's one click away")),
                (1.8, Type(Field::Terminal, "sw_vers", 0.6)),
                (2.6, Do(S::TermOut("\r\nProductName:\t\tmacOS\r\nProductVersion:\t\t26.2\r\nBuildVersion:\t\t25C56\r\n\x1b[1;32malex@macbook-pro\x1b[0m:\x1b[1;34m~\x1b[0m$ "))),
                (4.2, Move("tab:devices", 1.0)),
                (5.3, Click),
                (5.4, Do(S::Home)),
            ],
        },
        Scene {
            say: "Port forwarding opens a server's web pages, like Home Assistant, as if they ran on this PC.",
            voice: 5.7,
            acts: vec![
                (0.0, Move("nav:Port forwarding", 0.9)),
                (1.0, Click),
                (1.1, Do(S::View(View::Tunnels))),
                (1.2, Caption("Open any device's services here", "Home Assistant, admin pages, databases or a SOCKS proxy, through SSH")),
                (1.8, Move("tunnel:Pi-hole admin", 0.9)),
                (2.8, Click),
                (2.9, Do(S::TunnelOn)),
            ],
        },
        Scene {
            say: "Need a hand? Share this PC with any Remote Desktop app, on a phone or a computer.",
            voice: 5.4,
            acts: vec![
                (0.0, Move("nav:Share this PC", 0.9)),
                (1.0, Click),
                (1.1, Do(S::View(View::Share))),
                (1.2, Caption("Share this PC", "Phones and PCs connect with the standard Remote Desktop apps")),
                (2.6, Move("share:start", 0.9)),
                (3.6, Click),
                (3.7, Do(S::ShareStart)),
            ],
        },
        Scene {
            say: "You approve every connection, see who is connected, and chat with them.",
            voice: 4.4,
            acts: vec![
                (0.0, Do(S::ShareAsk)),
                (0.1, Caption("You stay in charge", "Approve each connection, see who's on, chat, and disconnect in one click")),
                (0.6, Move("share:allow", 0.9)),
                (1.7, Click),
                (1.8, Do(S::ShareAllow)),
                (2.8, Do(S::GuestSays("Hi! I'm on my phone, can you see me?"))),
                (3.4, Move("share:chat", 0.9)),
                (4.4, Click),
                (4.5, Type(Field::Chat, "Yes! Go ahead and open the router page.", 1.6)),
                (6.3, Do(S::ChatSend)),
            ],
        },
        Scene {
            say: "From any network, connect by ID, through a free relay on your own Cloudflare account.",
            voice: 5.7,
            acts: vec![
                (0.0, Move("nav:All devices", 0.9)),
                (1.0, Click),
                (1.1, Do(S::View(View::All))),
                (1.6, Move("btn:connect-id", 0.9)),
                (2.6, Click),
                (2.7, Do(S::OpenConnectId)),
                (2.8, Caption("Connect by ID from anywhere", "Like AnyDesk, through a free relay on your own Cloudflare account")),
                (3.3, Type(Field::ConnectId, "482 913 605", 1.1)),
                (5.8, Do(S::CloseConnectId)),
            ],
        },
        Scene {
            say: "RemoteRust is free, with every feature, and written in Rust for Windows and Linux.",
            voice: 5.1,
            acts: vec![
                (0.0, Move("nav:About", 0.9)),
                (1.0, Click),
                (1.1, Do(S::View(View::About))),
                (1.2, Caption("Free. Every feature.", "Written in Rust for Windows and Linux")),
            ],
        },
    ]
}

/// The whole timeline, in seconds from the start of the demo.
fn script() -> Vec<(f32, Act)> {
    let mut out = Vec::new();
    let mut t = INTRO;
    for sc in scenes() {
        let last = sc.acts.last().map(|a| a.0).unwrap_or(0.0);
        for (dt, act) in sc.acts {
            out.push((t + dt, act));
        }
        t += (last + 0.8).max(sc.voice + 0.9);
    }
    out.push((t - 0.4, Act::HideCaption));
    out.push((t - 0.2, Act::Do(Step::End)));
    out
}

/// Where the voice lines and the sounds go, for the video's soundtrack
/// (written next to the recording as `<name>.events.json`).
pub fn timeline_json() -> String {
    let mut lines = vec![serde_json::json!({"t": 0.5, "say": OPENING_LINE})];
    let mut t = INTRO;
    for sc in scenes() {
        lines.push(serde_json::json!({"t": t + 0.15, "say": sc.say}));
        let last = sc.acts.last().map(|a| a.0).unwrap_or(0.0);
        t += (last + 0.8).max(sc.voice + 0.9);
    }
    let mut clicks = Vec::new();
    let mut typing = Vec::new();
    let mut captions = Vec::new();
    let mut moves = Vec::new();
    for (at, act) in script() {
        match act {
            Act::Caption(title, sub) => captions.push(serde_json::json!({"t": at, "title": title, "sub": sub})),
            Act::Move(key, secs) => moves.push(serde_json::json!({"t": at, "key": key, "secs": secs})),
            Act::Click => clicks.push(serde_json::json!(at)),
            Act::Type(_, text, secs) => typing.push(serde_json::json!({"t": at, "secs": secs, "chars": text.chars().count()})),
            _ => {}
        }
    }
    let end = script().last().map(|x| x.0).unwrap_or(0.0) + OUTRO;
    serde_json::json!({"voice": lines, "clicks": clicks, "typing": typing, "captions": captions, "moves": moves, "end": end}).to_string()
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

impl RemoteRust {
    /// Start the demo. Your own devices and tabs are put aside and come back when it ends.
    pub(super) fn start_showcase(&mut self, ctx: &egui::Context) {
        if self.showcase.is_some() {
            return;
        }
        let first_run = !self.db.settings.tour_done && !self.demo;
        if first_run {
            // The intro and tour show once only, even if RemoteRust is closed halfway.
            self.db.settings.tour_done = true;
            self.mark_dirty();
            self.save_now();
        }
        let music = if std::env::var_os("RR_RECORD").is_none() { crate::music::Music::start() } else { None };
        let saved = Saved {
            db: std::mem::replace(&mut self.db, demo_db()),
            view: std::mem::replace(&mut self.view, View::All),
            tabs: std::mem::take(&mut self.tabs),
            active: self.active.take(),
            demo: self.demo,
            ts: self.ts.take(),
            applied: self.applied_theme,
        };
        self.demo = true;
        self.db.settings.tour_done = true;
        if std::env::var("RR_RECORD").is_ok() {
            self.db.settings.ui_scale = std::env::var("RR_RECORD_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.5);
        } else {
            self.db.settings.ui_scale = saved.db.settings.ui_scale;
            self.db.settings.theme = saved.db.settings.theme;
        }
        self.ts = crate::tailscale::parse(DEMO_TS).ok().map(Ok);
        self.editor = None;
        self.tour = None;
        self.toasts.clear();
        let rect = ctx.content_rect();
        self.showcase = Some(Showcase {
            t: 0.0,
            origin: ctx.input(|i| i.time),
            last: -1.0,
            next: 0,
            cursor: rect.center() + vec2(rect.width() * 0.25, rect.height() * 0.2),
            track: Vec::new(),
            glide: None,
            clicks: Vec::new(),
            caption: None,
            caption_out: None,
            typing: Vec::new(),
            saved: Some(saved),
            share_tx: None,
            upload_at: None,
            recorder: None,
            finished: false,
            music,
            first_run,
        });
    }

    /// Leave the demo and put everything back the way it was.
    pub(super) fn end_showcase(&mut self, ctx: &egui::Context) {
        let Some(mut sc) = self.showcase.take() else { return };
        sc.music = None;
        self.connect_id = None;
        if sc.first_run && sc.recorder.is_none() {
            // First launch: the demo, then the 6-step tour, each only this once.
            self.tour = Some(super::about_ui::Tour { step: 0, since: ctx.input(|i| i.time) });
        }
        for t in &mut self.tabs {
            if let TabKind::Rdp(r) = &mut t.kind {
                r.session.close();
            }
        }
        self.share = None;
        self.editor = None;
        self.toasts.clear();
        if let Some(s) = sc.saved.take() {
            self.db = s.db;
            self.view = s.view;
            self.tabs = s.tabs;
            self.active = s.active;
            self.demo = s.demo;
            self.ts = s.ts;
            self.applied_theme = s.applied;
        }
        self.applied_theme = None;
        if !self.db.settings.tour_done && !self.demo {
            self.db.settings.tour_done = true;
            self.mark_dirty();
        }
        if let Some(rec) = sc.recorder.take() {
            let _ = std::fs::write(format!("{}.track.json", rec.path), serde_json::to_string(&sc.track).unwrap_or_default());
            rec.finish();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Advance the demo: run what's due, move typing along. Call early in the frame.
    pub(super) fn showcase_tick(&mut self, ctx: &egui::Context) {
        let Some(sc) = &mut self.showcase else { return };
        ctx.request_repaint();
        sc.t = (ctx.input(|i| i.time) - sc.origin) as f32;
        let (last, now) = (sc.last, sc.t);
        sc.last = now;
        let script = script();
        let mut due = Vec::new();
        while sc.next < script.len() && script[sc.next].0 <= now {
            if script[sc.next].0 > last {
                due.push(script[sc.next].clone());
            }
            sc.next += 1;
        }
        let total = script.last().map(|x| x.0).unwrap_or(0.0) + OUTRO;
        let mut end = now >= total;
        for (at, act) in due {
            match act {
                Act::Move(key, secs) => {
                    let sc = self.showcase.as_mut().unwrap();
                    sc.glide = Some(Glide { key, from: sc.cursor, start: at, secs });
                }
                Act::Click => {
                    let sc = self.showcase.as_mut().unwrap();
                    sc.clicks.push((sc.cursor, at));
                }
                Act::Caption(a, b) => {
                    let sc = self.showcase.as_mut().unwrap();
                    sc.caption_out = sc.caption.take();
                    sc.caption = Some((a, b, at));
                }
                Act::HideCaption => {
                    let sc = self.showcase.as_mut().unwrap();
                    sc.caption_out = sc.caption.take().map(|(a, b, _)| (a, b, at));
                }
                Act::Type(field, text, secs) => {
                    let sc = self.showcase.as_mut().unwrap();
                    sc.typing.push(Typing { field, text, start: at, secs, shown: 0 });
                }
                Act::Do(step) => {
                    if matches!(step, Step::End) {
                        // The outro plays on; the real end comes after it.
                    } else {
                        self.showcase_step(ctx, step);
                    }
                }
            }
        }
        // Typing
        let mut typed: Vec<(Field, String)> = Vec::new();
        if let Some(sc) = &mut self.showcase {
            for ty in &mut sc.typing {
                let n = ty.text.chars().count();
                let k = (((now - ty.start) / ty.secs).clamp(0.0, 1.0) * n as f32).round() as usize;
                if k > ty.shown {
                    let piece: String = ty.text.chars().skip(ty.shown).take(k - ty.shown).collect();
                    ty.shown = k;
                    typed.push((ty.field, piece));
                }
            }
            sc.typing.retain(|ty| ty.shown < ty.text.chars().count());
        }
        for (field, piece) in typed {
            match field {
                Field::EdName | Field::EdHost | Field::EdUser => {
                    if let Some(ed) = &mut self.editor {
                        let f = match field {
                            Field::EdName => &mut ed.device.name,
                            Field::EdHost => &mut ed.device.host,
                            _ => &mut ed.device.username,
                        };
                        f.push_str(&piece);
                    }
                }
                Field::Terminal => {
                    if let Some(TabKind::Ssh(s)) = self.active.and_then(|i| self.tabs.get_mut(i)).map(|t| &mut t.kind) {
                        s.term.feed(piece.as_bytes());
                    }
                }
                Field::Chat => {
                    if let Some(s) = &mut self.share {
                        s.chat_input.push_str(&piece);
                    }
                }
                Field::ConnectId => {
                    if let Some(c) = &mut self.connect_id {
                        c.id.push_str(&piece);
                    }
                }
            }
        }
        // A pretend upload in the file browser.
        if let Some(sc) = &self.showcase {
            if let Some(at) = sc.upload_at {
                let k = ((now - at) / 2.6).clamp(0.0, 1.0);
                if let Some(TabKind::Files(f)) = self.active.and_then(|i| self.tabs.get_mut(i)).map(|t| &mut t.kind) {
                    if let Some(tr) = f.transfers.first_mut() {
                        tr.done = (tr.total as f32 * k) as u64;
                        if k >= 1.0 {
                            tr.state = TransferState::Done("Uploaded".into());
                        }
                    }
                }
            }
        }
        // Esc leaves (not while recording).
        if self.showcase.as_ref().map(|s| s.recorder.is_none()).unwrap_or(false) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            end = true;
        }
        if end {
            if let Some(sc) = &mut self.showcase {
                sc.finished = true;
            }
            self.end_showcase(ctx);
        }
    }

    fn showcase_step(&mut self, ctx: &egui::Context, step: Step) {
        match step {
            Step::View(v) => {
                self.active = None;
                self.view = v;
            }
            Step::NewDevice => {
                let d = Device { os: DeviceOs::Windows, rdp_enabled: true, ssh_enabled: true, ..Default::default() };
                self.editor = Some(Editor { device: d, is_new: true, show_pw: false, tab: EditorTab::Basics });
            }
            Step::EdTab(t) => {
                if let Some(ed) = &mut self.editor {
                    ed.tab = t;
                }
            }
            Step::EdAutoSudo => {
                if let Some(ed) = &mut self.editor {
                    ed.device.auto_sudo = true;
                }
            }
            Step::EdSave => {
                if let Some(ed) = self.editor.take() {
                    let mut d = ed.device;
                    d.group = "Home".into();
                    if let Some(b64) = demo_thumb(1) {
                        d.thumb = b64;
                        d.thumb_at = Some(now_unix());
                    }
                    let name = d.display_name();
                    self.db.upsert_device(d);
                    self.toast(format!("Saved {name}"), GOOD);
                }
            }
            Step::OpenTerminal(name, banner, user) => {
                let dev = self.db.devices.iter().find(|d| d.name == name).cloned().unwrap_or_default();
                let (tx, rx_unused) = tokio::sync::mpsc::unbounded_channel();
                std::mem::forget(rx_unused);
                let (etx, erx) = std::sync::mpsc::channel();
                std::mem::forget(etx);
                let mut term = Terminal::new(1000);
                term.feed(format!("\x1b[2mRemoteRust \u{b7} connected to {name} over Tailscale\x1b[0m\r\n{banner}\r\n\r\n\x1b[1;32m{user}@{name}\x1b[0m:\x1b[1;34m~\x1b[0m$ ").as_bytes());
                self.tabs.push(Tab {
                    id: Uuid::new_v4(),
                    title: name.into(),
                    kind: TabKind::Ssh(SshTab {
                        device: dev.id,
                        handle: SshHandle { tx, rx: erx },
                        term,
                        status: SshStatus::Connected(dev.tailscale.clone()),
                        auto_sudo: true,
                        prompt: None,
                        sent_size: (1, 1),
                    }),
                });
                self.active = Some(self.tabs.len() - 1);
            }
            Step::TermOut(text) => {
                if let Some(TabKind::Ssh(s)) = self.active.and_then(|i| self.tabs.get_mut(i)).map(|t| &mut t.kind) {
                    s.term.feed(text.as_bytes());
                }
            }
            Step::OpenFiles => {
                let id = self.db.devices.iter().find(|d| d.name == "home-server").map(|d| d.id).unwrap_or_default();
                let (tx, rx_unused) = tokio::sync::mpsc::unbounded_channel();
                std::mem::forget(rx_unused);
                let (etx, erx) = std::sync::mpsc::channel();
                std::mem::forget(etx);
                let handle = SftpHandle { tx, rx: erx, cancels: Default::default() };
                let mut f = new_files_tab(id, handle);
                f.status = SshStatus::Connected("100.83.17.201".into());
                f.loading = false;
                f.path = "/home/admin".into();
                f.path_edit = f.path.clone();
                let now = now_unix() as u32;
                let e = |name: &str, dir: bool, size: u64, ago: u32| sftp::Entry { name: name.into(), is_dir: dir, is_link: false, size, mtime: Some(now - ago), perms: Some(if dir { 0o40755 } else { 0o100644 }) };
                f.entries = vec![
                    e("backups", true, 0, 86_400 * 3),
                    e("homeassistant", true, 0, 3_600 * 5),
                    e("projects", true, 0, 600),
                    e("scripts", true, 0, 86_400),
                    e("docker-compose.yml", false, 2_413, 7_200),
                    e("notes.md", false, 9_870, 300),
                    e("pihole-backup.tar.gz", false, 48_211_002, 86_400 * 2),
                    e("setup-ssh.sh", false, 1_204, 86_400 * 9),
                ];
                f.transfers.push(TransferUpdate { id: 1, upload: true, name: "holiday-photos.zip".into(), done: 0, total: 268_435_456, state: TransferState::Running });
                self.tabs.push(Tab { id: Uuid::new_v4(), title: "home-server".into(), kind: TabKind::Files(f) });
                self.active = Some(self.tabs.len() - 1);
                if let Some(sc) = &mut self.showcase {
                    sc.upload_at = Some(sc.t + 0.3);
                }
            }
            Step::Home => self.active = None,
            Step::OpenConnectId => {
                let mut c = super::ConnectById::new("", "k7qm-29fx-hp4d", "Studio PC", None);
                c.fake = super::demo_nearby();
                self.connect_id = Some(c);
            }
            Step::CloseConnectId => self.connect_id = None,
            Step::OpenDesktop(name, style) => {
                let dev = self.db.devices.iter().find(|d| d.name == name).cloned().unwrap_or_default();
                let img = demo_picture(style, 1600, 900);
                let ci = egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw());
                let session = RdpSession::showcase(ctx, ci, &dev.tailscale);
                self.tabs.push(Tab { id: Uuid::new_v4(), title: name.into(), kind: TabKind::Rdp(RdpTab { device: dev.id, session }) });
                self.active = Some(self.tabs.len() - 1);
            }
            Step::TunnelOn => {
                if let Some(d) = self.db.devices.iter().find(|d| d.name == "home-server") {
                    let dev = d.id;
                    let ids: Vec<Uuid> = d.tunnels.iter().map(|t| t.id).collect();
                    let (tx, rx_unused) = tokio::sync::mpsc::unbounded_channel();
                    std::mem::forget(rx_unused);
                    let (etx, rx) = std::sync::mpsc::channel();
                    std::mem::forget(etx);
                    let mut states = std::collections::HashMap::new();
                    let mut active = std::collections::HashMap::new();
                    for (k, id) in ids.iter().enumerate() {
                        states.insert(*id, TunState::Listening(if k == 0 { 8123 } else { 8080 }));
                        active.insert(*id, k + 1);
                    }
                    self.tunnels.insert(dev, TunnelConn { handle: TunnelHandle { tx, rx }, status: SshStatus::Connected("100.83.17.201".into()), prompt: None, states, active });
                }
            }
            Step::ShareStart => {
                self.db.host.code = "k7qm-29fx-hp4d".into();
                let _ = crate::host::ensure_certificate(&mut self.db.host);
                let (tx, rx_unused) = tokio::sync::mpsc::unbounded_channel();
                std::mem::forget(rx_unused);
                let (etx, rx) = std::sync::mpsc::channel();
                let live = Arc::new(Live { control: std::sync::atomic::AtomicBool::new(true), last_guest_input_ms: std::sync::atomic::AtomicU64::new(0) });
                let _ = etx.send(HostEvent::Listening { port: 3390, width: 2560, height: 1440 });
                self.share = Some(share_ui::ShareState::new_for_demo(HostHandle { tx, rx, live }));
                if let Some(sc) = &mut self.showcase {
                    sc.share_tx = Some(etx);
                }
            }
            Step::ShareAsk => {
                if let Some(tx) = self.showcase.as_ref().and_then(|s| s.share_tx.clone()) {
                    let _ = tx.send(HostEvent::Ask { id: 1, peer: "100.96.233.12".into(), user: "remoterust".into() });
                }
            }
            Step::ShareAllow => {
                if let Some(s) = &mut self.share {
                    s.ask = None;
                }
                if let Some(tx) = self.showcase.as_ref().and_then(|s| s.share_tx.clone()) {
                    let _ = tx.send(HostEvent::Connected { peer: "100.96.233.12".into(), client: "pixel-8".into() });
                }
                if let Some(s) = &mut self.share {
                    s.chat_open = true;
                }
            }
            Step::GuestSays(text) => {
                if let Some(s) = &mut self.share {
                    s.chat_open = true;
                    s.chat.push(share_ui::ChatLine { guest: true, text: text.into(), at: now_unix() });
                }
            }
            Step::ChatSend => {
                if let Some(s) = &mut self.share {
                    let text = std::mem::take(&mut s.chat_input);
                    s.chat.push(share_ui::ChatLine { guest: false, text, at: now_unix() });
                }
            }
            Step::End => {}
        }
    }

    /// Draw the cursor, ripples, captions, the intro and the outro over everything.
    pub(super) fn showcase_paint(&mut self, ctx: &egui::Context) {
        let logo = self.logo.clone();
        let Some(sc) = &mut self.showcase else { return };
        let t = sc.t;
        let screen = ctx.content_rect();

        // Where the remote desktop's picture is, for the cursor to wander over it.
        if let Some(TabKind::Rdp(_)) = self.active.and_then(|i| self.tabs.get(i)).map(|t| &t.kind) {
            mark(ctx, "rdp:center", egui::Rect::from_center_size(screen.center() + vec2(-80.0, 30.0), vec2(10.0, 10.0)));
            mark(ctx, "rdp:start", egui::Rect::from_center_size(pos2(screen.center().x - 150.0, screen.bottom() - 40.0), vec2(10.0, 10.0)));
        }

        // Cursor glide
        if let Some(g) = &sc.glide {
            if let Some(r) = marked(ctx, g.key) {
                let target = if g.key.starts_with("card:") && !g.key.contains("terminal") && !g.key.contains("desktop") {
                    // Over a card's picture rather than its middle.
                    pos2(r.center().x + 30.0, r.top() + 70.0)
                } else {
                    r.center()
                };
                let u = ease((t - g.start) / g.secs);
                let straight = g.from + (target - g.from) * u;
                let d = target - g.from;
                let normal = vec2(-d.y, d.x).normalized() * (d.length() * 0.08).min(40.0);
                sc.cursor = straight + normal * (u * std::f32::consts::PI).sin();
            }
        }

        if sc.recorder.is_some() {
            let ppp = ctx.pixels_per_point();
            sc.track.push([t, sc.cursor.x * ppp, sc.cursor.y * ppp]);
        }
        // A "clean" recording leaves out the captions and title cards, for the edited videos.
        let clean = sc.recorder.is_some() && std::env::var_os("RR_RECORD_CLEAN").is_some();

        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("showcase")));

        // Intro
        let intro = (1.0 - ((t - (INTRO - 0.6)) / 0.6).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if intro > 0.0 && !clean {
            paint_title_card(&painter, screen, t, intro, logo.as_ref(), "RemoteRust", "Every device you own, one click away");
        }

        // Caption, bottom centre
        let draw_caption = |painter: &egui::Painter, title: &str, sub: &str, alpha: f32| {
            if alpha <= 0.01 {
                return;
            }
            let w = (screen.width() * 0.62).clamp(420.0, 880.0);
            let rect = egui::Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 70.0 + (1.0 - alpha) * 16.0), vec2(w, 78.0));
            painter.add(egui::Shadow { offset: [0, 10], blur: 34, spread: 0, color: Color32::from_black_alpha((120.0 * alpha) as u8) }.as_shape(rect, CornerRadius::same(20)));
            painter.rect_filled(rect, CornerRadius::same(20), Color32::from_rgba_unmultiplied(0x14, 0x12, 0x24, (238.0 * alpha) as u8));
            painter.rect_stroke(rect, CornerRadius::same(20), Stroke::new(1.0, Color32::from_white_alpha((30.0 * alpha) as u8)), egui::StrokeKind::Inside);
            let bar = egui::Rect::from_min_size(rect.min + vec2(18.0, 20.0), vec2(4.0, 38.0));
            painter.rect_filled(bar, CornerRadius::same(2), ACCENT.gamma_multiply(alpha));
            painter.text(rect.min + vec2(36.0, 18.0), egui::Align2::LEFT_TOP, title, theme::semi(20.0), Color32::from_white_alpha((255.0 * alpha) as u8));
            painter.text(rect.min + vec2(36.0, 46.0), egui::Align2::LEFT_TOP, sub, egui::FontId::proportional(14.5), Color32::from_white_alpha((185.0 * alpha) as u8));
        };
        if let Some((a, b, at)) = sc.caption_out.filter(|_| !clean) {
            let k = 1.0 - ((t - at) / 0.35).clamp(0.0, 1.0);
            draw_caption(&painter, a, b, k);
        }
        if let Some((a, b, at)) = sc.caption.filter(|_| !clean) {
            let k = ((t - at - 0.25) / 0.4).clamp(0.0, 1.0);
            draw_caption(&painter, a, b, k);
        }

        // Click ripples
        sc.clicks.retain(|(_, at)| t - at < 0.8);
        for (p, at) in &sc.clicks {
            let k = ((t - at) / 0.7).clamp(0.0, 1.0);
            painter.circle_stroke(*p, 8.0 + 26.0 * k, Stroke::new(3.0 * (1.0 - k), ACCENT.gamma_multiply(1.0 - k)));
            painter.circle_filled(*p, 10.0 * (1.0 - k), ACCENT.gamma_multiply(0.35 * (1.0 - k)));
        }

        // The cursor itself (hidden during the title cards)
        let script_end = script().last().map(|x| x.0).unwrap_or(0.0);
        let outro_k = ((t - script_end) / 0.6).clamp(0.0, 1.0);
        if intro < 0.5 && outro_k < 0.5 {
            let pressed = sc.clicks.iter().any(|(_, at)| t - at < 0.15);
            paint_cursor(&painter, sc.cursor, if pressed { 0.88 } else { 1.0 });
        }

        // Outro
        if outro_k > 0.0 && !clean {
            paint_title_card(&painter, screen, t - script_end, outro_k, logo.as_ref(), "RemoteRust", "Free · Written in Rust · Windows and Linux");
            let a = (outro_k * 255.0) as u8;
            painter.text(
                pos2(screen.center().x, screen.center().y + 118.0),
                egui::Align2::CENTER_CENTER,
                "by Aaditya Shah  \u{b7}  github.com/Aaditya-Shah",
                egui::FontId::proportional(15.0),
                Color32::from_white_alpha(a / 2 + 40),
            );
        }

        // A way out, when someone is watching rather than recording.
        if sc.recorder.is_none() && intro < 1.0 {
            let r = egui::Rect::from_min_size(pos2(screen.right() - 150.0, screen.top() + 54.0), vec2(130.0, 34.0));
            let resp = egui::Area::new(egui::Id::new("showcase-skip"))
                .order(egui::Order::Tooltip)
                .fixed_pos(r.min)
                .show(ctx, |ui| {
                    ui.add(
                        egui::Button::new(RichText::new(format!("Skip demo  {}", icons::X)).color(Color32::WHITE).font(theme::semi(13.0)))
                            .fill(Color32::from_rgba_unmultiplied(0x14, 0x12, 0x24, 230))
                            .corner_radius(CornerRadius::same(17))
                            .min_size(vec2(130.0, 34.0)),
                    )
                })
                .inner;
            if resp.clicked() {
                sc.finished = true;
            }
        }
        if sc.finished {
            self.end_showcase(ctx);
        }
    }

    /// While the demo plays, the pointer is the demo's: buttons light up under it,
    /// and the person's own mouse and keys don't change anything (Esc and Skip still work).
    pub(super) fn showcase_input(&mut self, raw: &mut egui::RawInput) {
        let Some(sc) = &mut self.showcase else { return };
        if let Some(rec) = &mut sc.recorder {
            raw.time = Some(rec.frame as f64 / rec.fps);
            raw.predicted_dt = (1.0 / rec.fps) as f32;
            rec.frame += 1;
        }
        let skip_area = raw.screen_rect.map(|r| egui::Rect::from_min_size(pos2(r.right() - 150.0, r.top() + 54.0), vec2(130.0, 34.0)));
        raw.events.retain(|e| match e {
            egui::Event::Key { key: egui::Key::Escape, .. } => true,
            egui::Event::PointerButton { pos, .. } => skip_area.map(|r| r.contains(*pos)).unwrap_or(false),
            egui::Event::PointerMoved(p) => skip_area.map(|r| r.contains(*p)).unwrap_or(false),
            egui::Event::WindowFocused(_) => true,
            _ => false,
        });
        raw.events.push(egui::Event::PointerMoved(sc.cursor));
    }

    /// Recording: start ffmpeg on the first frame, then send every frame to it.
    pub(super) fn showcase_record(&mut self, ctx: &egui::Context) {
        let Some(sc) = &mut self.showcase else { return };
        let Ok(path) = std::env::var("RR_RECORD") else { return };
        if sc.recorder.is_none() {
            let fps = std::env::var("RR_RECORD_FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(30.0);
            let _ = std::fs::write(format!("{path}.events.json"), timeline_json());
            sc.recorder = Some(Recorder { child: Default::default(), stdin: Default::default(), started: Default::default(), fps, frame: 0, path });
            sc.origin = 0.0;
            return;
        }
        let rec = sc.recorder.as_mut().unwrap();
        let (stdin, child, started, fps, out) = (rec.stdin.clone(), rec.child.clone(), rec.started.clone(), rec.fps, rec.path.clone());
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let [w, h] = img.resolution();
            let mut guard = stdin.lock();
            if !started.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let spawned = std::process::Command::new("ffmpeg")
                    .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-r", &format!("{fps}"), "-i", "-"])
                    .args(["-c:v", "libx264", "-preset", "slow", "-crf", "17", "-pix_fmt", "yuv420p", "-movflags", "+faststart", &out])
                    .stdin(std::process::Stdio::piped())
                    .spawn();
                match spawned {
                    Ok(mut c) => {
                        *guard = c.stdin.take();
                        *child.lock() = Some(c);
                    }
                    Err(e) => tracing::error!("could not start ffmpeg: {e}"),
                }
            }
            if let Some(si) = guard.as_mut() {
                let mut buf = Vec::with_capacity(w * h * 4);
                for c in img.pixels() {
                    buf.extend_from_slice(&c.to_array());
                }
                let _ = si.write_all(&buf);
            }
        })));
    }
}

impl Recorder {
    fn finish(self) {
        // Close ffmpeg's input so it writes the file, then wait for it.
        *self.stdin.lock() = None;
        if let Some(mut c) = self.child.lock().take() {
            let _ = c.wait();
        }
    }
}

fn paint_cursor(painter: &egui::Painter, at: egui::Pos2, scale: f32) {
    let s = 1.15 * scale;
    let pts = |dx: f32, dy: f32| at + vec2(dx, dy) * s;
    let shape = vec![pts(0.0, 0.0), pts(0.0, 22.0), pts(5.6, 17.0), pts(9.4, 25.6), pts(13.0, 24.0), pts(9.4, 15.6), pts(16.4, 15.6)];
    // Shadow
    let shadow: Vec<egui::Pos2> = shape.iter().map(|p| *p + vec2(1.5, 2.5)).collect();
    painter.add(egui::Shape::Path(egui::epaint::PathShape::closed_line(shadow.clone(), Stroke::new(3.0, Color32::from_black_alpha(50)))));
    painter.add(egui::Shape::Path(egui::epaint::PathShape {
        points: shape.clone(),
        closed: true,
        fill: Color32::from_black_alpha(230),
        stroke: egui::epaint::PathStroke::new(1.6, Color32::WHITE),
    }));
}

/// A full-screen title card that fades with `alpha`.
fn paint_title_card(painter: &egui::Painter, screen: egui::Rect, t: f32, alpha: f32, logo: Option<&egui::TextureHandle>, title: &str, sub: &str) {
    let a = |x: f32| (x * alpha * 255.0) as u8;
    painter.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0x0D, 0x0A, 0x22, a(1.0)));
    let c = screen.center();
    // Soft glows
    for (pos, col, r) in [
        (screen.left_top() + vec2(screen.width() * 0.2, screen.height() * 0.15), Color32::from_rgb(0x6D, 0x4A, 0xE8), screen.width() * 0.45),
        (screen.right_bottom() - vec2(screen.width() * 0.15, screen.height() * 0.1), Color32::from_rgb(0xFF, 0x6A, 0x2B), screen.width() * 0.4),
    ] {
        for k in 0..12 {
            let f = k as f32 / 12.0;
            painter.circle_filled(pos, r * (1.0 - f), Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a(0.018)));
        }
    }
    let pop = ease((t / 0.9).clamp(0.0, 1.0));
    let size = 150.0 * (0.8 + 0.2 * pop);
    let glow = 0.5 + 0.5 * (t * 2.0).sin();
    for k in 0..4 {
        painter.circle_filled(c - vec2(0.0, 40.0), size * 0.62 + k as f32 * 14.0 + glow * 6.0, Color32::from_rgba_unmultiplied(0xFF, 0x6A, 0x2B, a(0.05)));
    }
    if let Some(l) = logo {
        painter.image(l.id(), egui::Rect::from_center_size(c - vec2(0.0, 40.0), vec2(size, size)), egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::from_white_alpha(a(pop)));
    }
    let tk = ease(((t - 0.35) / 0.7).clamp(0.0, 1.0));
    painter.text(c + vec2(0.0, 60.0 + (1.0 - tk) * 14.0), egui::Align2::CENTER_CENTER, title, theme::semi(46.0), Color32::from_white_alpha(a(tk)));
    let sk = ease(((t - 0.7) / 0.7).clamp(0.0, 1.0));
    painter.text(c + vec2(0.0, 96.0 + (1.0 - sk) * 10.0), egui::Align2::CENTER_CENTER, sub, egui::FontId::proportional(19.0), Color32::from_white_alpha(a(sk * 0.75)));
}
