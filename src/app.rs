//! The RemoteRust window: unlock, devices, sessions in tabs, editor, settings.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Ui};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::icons;
use crate::autosudo::Secret;
use crate::model::*;
use crate::probe::{Prober, Reach, Target};
use crate::rdp::{RdpParams, RdpSession, RdpState};
use crate::sftp::{self, Entry, SftpCmd, SftpEvent, SftpHandle, TransferState, TransferUpdate};
use crate::ssh::{self, SshCmd, SshEvent, SshHandle, SshParams};
use crate::tunnel::{TunnelCmd, TunnelEvent, TunnelHandle};
use crate::tailscale;
use crate::term::Terminal;
use crate::theme::{self, Palette, ACCENT, ACCENT2, BAD, GOOD, WARN};
use crate::vault::{Protection, Vault};

type Repaint = Arc<dyn Fn() + Send + Sync>;

// ---------------------------------------------------------------- state

enum Phase {
    Setup { pw: String, pw2: String, use_pw: bool, this_pc: bool, error: Option<String> },
    Locked { pw: String, error: Option<String>, this_pc: bool, password: bool, tried_auto: bool },
    Ready,
}

#[path = "share_ui.rs"]
mod share_ui;
#[path = "about_ui.rs"]
mod about_ui;
#[path = "showcase.rs"]
mod showcase;
#[path = "kvm_ui.rs"]
mod kvm_ui;
#[path = "phone_ui.rs"]
mod phone_ui;
use share_ui::ShareState;

#[derive(Clone, PartialEq)]
enum View {
    /// Phones: the list of everything that isn't on the bottom bar.
    More,
    Kvm,
    All,
    Favorites,
    Recent,
    Group(String),
    Tailscale,
    Tunnels,
    Keys,
    Snippets,
    Share,
    Settings,
    About,
}

enum SshStatus {
    Connecting(String),
    Connected(String),
    Closed(String),
}

struct HostKeyPrompt {
    endpoint: String,
    algorithm: String,
    fingerprint: String,
    changed: bool,
    reply: Option<tokio::sync::oneshot::Sender<bool>>,
}

struct SshTab {
    device: Uuid,
    handle: SshHandle,
    term: Terminal,
    status: SshStatus,
    auto_sudo: bool,
    prompt: Option<HostKeyPrompt>,
    sent_size: (u16, u16),
}

struct RdpTab {
    device: Uuid,
    session: RdpSession,
}

struct FilesTab {
    device: Uuid,
    handle: SftpHandle,
    status: SshStatus,
    prompt: Option<HostKeyPrompt>,
    path: String,
    path_edit: String,
    entries: Vec<Entry>,
    loading: bool,
    selected: Option<String>,
    transfers: Vec<TransferUpdate>,
    rename: Option<(String, String)>,
    new_folder: Option<String>,
    confirm_delete: Option<(String, bool)>,
    back: Vec<String>,
    filter: String,
    show_hidden: bool,
}

impl FilesTab {
    fn go(&mut self, path: String) {
        if !self.path.is_empty() && self.path != path {
            self.back.push(self.path.clone());
        }
        self.loading = true;
        self.selected = None;
        let _ = self.handle.tx.send(SftpCmd::List(path));
    }

    fn refresh(&mut self) {
        self.loading = true;
        let _ = self.handle.tx.send(SftpCmd::List(self.path.clone()));
    }
}

#[derive(Clone, PartialEq)]
enum TunState {
    Starting,
    Listening(u16),
    Failed(String),
}

/// One SSH connection carrying the running tunnels of one device.
struct TunnelConn {
    handle: TunnelHandle,
    status: SshStatus,
    prompt: Option<HostKeyPrompt>,
    states: std::collections::HashMap<Uuid, TunState>,
    active: std::collections::HashMap<Uuid, usize>,
}

struct TunnelEdit {
    device: Uuid,
    tunnel: Tunnel,
    is_new: bool,
}

struct KeyGen {
    name: String,
    error: Option<String>,
}

struct KeyInstall {
    key: Uuid,
    device: Option<Uuid>,
    use_after: bool,
    running: Option<KeyJob>,
    error: Option<String>,
}

struct KeyJob {
    rx: std::sync::mpsc::Receiver<SshEvent>,
    done: std::sync::mpsc::Receiver<Result<(), String>>,
    prompt: Option<HostKeyPrompt>,
    status: String,
}

enum TabKind {
    Ssh(SshTab),
    Rdp(RdpTab),
    Files(FilesTab),
}

struct Tab {
    id: Uuid,
    title: String,
    kind: TabKind,
}

/// The "Connect by ID" dialog.
struct ConnectById {
    id: String,
    user: String,
    code: String,
    name: String,
    error: Option<String>,
    /// Looks for sharing PCs on the same Wi-Fi or hotspot while the dialog is open.
    finder: Option<crate::lan::Finder>,
    /// Made-up nearby PCs for the demo.
    fake: Vec<crate::lan::Nearby>,
}

/// Made-up PCs "on this Wi-Fi" for the demo and screenshots.
fn demo_nearby() -> Vec<crate::lan::Nearby> {
    let now = Instant::now();
    vec![
        crate::lan::Nearby { name: "living-room-pc".into(), id: "731204586".into(), ip: std::net::Ipv4Addr::new(192, 168, 50, 23), port: 3390, kvm: 0, seen: now },
        crate::lan::Nearby { name: "studio-win11".into(), id: "482913605".into(), ip: std::net::Ipv4Addr::new(192, 168, 50, 12), port: 3390, kvm: 0, seen: now },
    ]
}

impl ConnectById {
    fn new(id: &str, code: &str, name: &str, repaint: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        ConnectById {
            id: id.into(),
            user: "remoterust".into(),
            code: code.into(),
            name: name.into(),
            error: None,
            finder: repaint.and_then(|r| crate::lan::Finder::start(r).ok()),
            fake: Vec::new(),
        }
    }
}

/// "Sign in with Cloudflare" while it runs, and how it ended.
struct CfSetup {
    rx: std::sync::mpsc::Receiver<crate::cfsetup::Progress>,
    step: String,
    log: Vec<String>,
    /// Which of the setup steps is running.
    stage: usize,
}

struct Toast {
    text: String,
    color: Color32,
    /// Set on first show, in egui time (so recorded demos time it right).
    at: Option<f64>,
}

struct Editor {
    device: Device,
    is_new: bool,
    show_pw: bool,
    tab: EditorTab,
}

#[derive(PartialEq, Clone, Copy)]
enum EditorTab {
    Basics,
    Ssh,
    Desktop,
    Notes,
}

struct KeyImport {
    name: String,
    pem: String,
    passphrase: String,
    error: Option<String>,
}

#[derive(Clone)]
enum Action {
    ClearPreview(Uuid),
    OpenSsh(Uuid),
    OpenRdp(Uuid),
    OpenFiles(Uuid),
    AddTunnel(Uuid),
    Edit(Uuid),
    NewDevice(Option<Device>),
    Delete(Uuid),
    Duplicate(Uuid),
    ToggleFavorite(Uuid),
    CloseTab(usize),
    Reconnect(usize),
    Copy(String),
    Toast(String, Color32),
}

pub struct RemoteRust {
    data_dir: PathBuf,
    vault_path: PathBuf,
    phase: Phase,
    vault: Option<Vault>,
    pub db: Db,
    rt: tokio::runtime::Runtime,
    repaint: Repaint,
    tabs: Vec<Tab>,
    /// None = home screen.
    active: Option<usize>,
    view: View,
    search: String,
    editor: Option<Editor>,
    confirm_delete: Option<Uuid>,
    confirm_close: Option<usize>,
    prober: Prober,
    ts_rx: Option<std::sync::mpsc::Receiver<Option<anyhow::Result<tailscale::Snapshot>>>>,
    ts: Option<Result<tailscale::Snapshot, String>>,
    ts_at: Option<Instant>,
    tour: Option<about_ui::Tour>,
    tour_jump: Option<usize>,
    share_help_tab: usize,
    connect_id: Option<ConnectById>,
    relay_test: Option<(std::sync::mpsc::Receiver<Result<(), String>>, String)>,
    relay_test_result: Option<Result<(), String>>,
    relay_help: bool,
    cf_setup: Option<CfSetup>,
    cf_result: Option<Result<String, crate::cfsetup::Failure>>,
    showcase: Option<showcase::Showcase>,
    /// Device-card pictures decoded from the vault, by device and picture time.
    thumbs: std::collections::HashMap<Uuid, (Option<i64>, egui::TextureHandle)>,
    previews_at: Instant,
    toasts: Vec<Toast>,
    dirty: Option<Instant>,
    last_input: Instant,
    demo: bool,
    fullscreen: bool,
    key_import: Option<KeyImport>,
    snippet_edit: Option<Snippet>,
    change_pw: Option<(String, String, Option<String>)>,
    logo: Option<egui::TextureHandle>,
    applied_theme: Option<(bool, f32)>,
    /// The phone sizes (bigger touch targets) are applied.
    applied_phone: Option<bool>,
    /// Phones: the on-screen keyboard is wanted for the open terminal or desktop.
    soft_kb: bool,
    /// Phones: Ctrl or Alt from the extra keys row applies to the next key typed.
    sticky_ctrl: bool,
    sticky_alt: bool,
    /// Phones: the short welcome shows on first start (instead of the desktop demo).
    phone_welcome: bool,
    shot: Option<(PathBuf, u32)>,
    shot_image: Arc<parking_lot::Mutex<Option<Arc<egui::ColorImage>>>>,
    shot_started: Option<Instant>,
    frame_no: u32,
    /// Typing in one terminal goes to every connected terminal.
    broadcast: bool,
    tunnels: std::collections::HashMap<Uuid, TunnelConn>,
    tunnel_edit: Option<TunnelEdit>,
    key_gen: Option<KeyGen>,
    key_install: Option<KeyInstall>,
    share: Option<ShareState>,
    share_error: Option<String>,
    share_show_code: bool,
    kvm_main: Option<kvm_ui::KvmMain>,
    kvm_used: Option<kvm_ui::KvmUsed>,
    kvm_finder: Option<crate::lan::Finder>,
    /// The other PC's code, typed here (kept in memory only).
    kvm_code_in: String,
    kvm_show_code: bool,
    kvm_error: Option<String>,
    kvm_error_used: Option<String>,
}

impl RemoteRust {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        let repaint: Repaint = Arc::new(move || ctx.request_repaint());
        {
            let ctx = cc.egui_ctx.clone();
            crate::keygrab::install(Box::new(move || ctx.request_repaint()));
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("rr-net")
            .build()
            .expect("tokio runtime");

        let data_dir = data_dir();
        let _ = std::fs::create_dir_all(&data_dir);
        let vault_path = data_dir.join("vault.json");
        let demo = std::env::var("RR_DEMO").is_ok();
        let shot = std::env::var("RR_SHOT").ok().map(|p| (PathBuf::from(p), 0));

        let phase = if demo {
            Phase::Ready
        } else if Vault::exists(&vault_path) {
            let m = Vault::methods(&vault_path).unwrap_or(crate::vault::UnlockMethods { password: true, this_pc: false });
            Phase::Locked { pw: String::new(), error: None, this_pc: m.this_pc, password: m.password, tried_auto: false }
        } else {
            Phase::Setup {
                pw: String::new(),
                pw2: String::new(),
                use_pw: !Vault::os_protection_available(),
                this_pc: Vault::os_protection_available(),
                error: None,
            }
        };

        let logo = image::load_from_memory(include_bytes!("../assets/icon/remoterust-256.png")).ok().map(|img| {
            let img = img.to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            cc.egui_ctx.load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
                egui::TextureOptions::LINEAR,
            )
        });

        let mut app = Self {
            data_dir,
            vault_path,
            phase,
            vault: None,
            db: if demo { demo_db() } else { Db::new() },
            rt,
            repaint,
            tabs: Vec::new(),
            active: None,
            view: View::All,
            search: String::new(),
            editor: None,
            confirm_delete: None,
            confirm_close: None,
            prober: Prober::default(),
            ts_rx: None,
            ts: None,
            toasts: Vec::new(),
            dirty: None,
            last_input: Instant::now(),
            demo,
            fullscreen: false,
            key_import: None,
            snippet_edit: None,
            change_pw: None,
            logo,
            applied_theme: None,
            applied_phone: None,
            soft_kb: false,
            sticky_ctrl: false,
            sticky_alt: false,
            phone_welcome: false,
            shot,
            shot_image: Default::default(),
            shot_started: None,
            frame_no: 0,
            broadcast: false,
            tunnels: Default::default(),
            tunnel_edit: None,
            key_gen: None,
            key_install: None,
            share: None,
            share_error: None,
            kvm_main: None,
            kvm_used: None,
            kvm_finder: None,
            kvm_code_in: String::new(),
            kvm_show_code: false,
            kvm_error: None,
            kvm_error_used: None,
            share_show_code: false,
            ts_at: None,
            tour: None,
            tour_jump: None,
            share_help_tab: 0,
            connect_id: None,
            relay_test: None,
            relay_test_result: None,
            relay_help: false,
            cf_setup: None,
            cf_result: None,
            showcase: None,
            thumbs: Default::default(),
            previews_at: Instant::now(),
        };
        if demo {
            if let Ok(v) = std::env::var("RR_VIEW") {
                match v.as_str() {
                    "editor" => {
                        let d = app.db.devices[0].clone();
                        app.editor = Some(Editor { device: d, is_new: false, show_pw: false, tab: EditorTab::Ssh });
                    }
                    "settings" => app.view = View::Settings,
                    "about" => app.view = View::About,
                    "welcome" => app.phone_welcome = true,
                    "connect-id-phone" => app.connect_id = Some(ConnectById::new("", "", "", None)),
                    "new-device" => {
                        app.editor = Some(Editor { device: Device::default(), is_new: true, show_pw: false, tab: EditorTab::Basics });
                    }
                    "showcase" => app.start_showcase(&cc.egui_ctx),
                    v if v.starts_with("tour") => {
                        let step = v.trim_start_matches("tour").trim_start_matches('-').parse().unwrap_or(0);
                        let at = std::env::var("RR_TOUR_T").ok().and_then(|t| t.parse::<f64>().ok()).unwrap_or(3.0);
                        app.tour = Some(about_ui::Tour { step, since: -at });
                    }
                    // Headless check against a real server: RR_LIVE="host:rdp_port:ssh_port:user:password"
                    "rdp" | "ssh" | "files" => {
                        if let Ok(spec) = std::env::var("RR_LIVE") {
                            let f: Vec<&str> = spec.splitn(5, ':').collect();
                            if f.len() == 5 {
                                let mut d = Device { name: "Lab Linux box".into(), ..Default::default() };
                                d.os = DeviceOs::Ubuntu;
                                d.host = f[0].into();
                                d.rdp_port = f[1].parse().unwrap_or(3389);
                                d.ssh_port = f[2].parse().unwrap_or(22);
                                d.username = f[3].into();
                                d.password = f[4].into();
                                d.rdp_enabled = true;
                                d.ssh_enabled = true;
                                d.auto_sudo = true;
                                d.startup_command = std::env::var("RR_LIVE_CMD").unwrap_or_default();
                                if let Ok(fp) = std::env::var("RR_LIVE_FP") {
                                    app.db.known_hosts.push(KnownHost {
                                        endpoint: format!("{}:{}", d.host, d.ssh_port),
                                        algorithm: "ssh-ed25519".into(),
                                        fingerprint: fp,
                                        added: now_unix(),
                                    });
                                }
                                let id = d.id;
                                app.db.devices.push(d);
                                match v.as_str() {
                                    "rdp" => app.open_rdp(id),
                                    "files" => app.open_files(id),
                                    _ => app.open_ssh(id),
                                }
                            }
                        }
                    }
                    "tailscale" => app.view = View::Tailscale,
                    "tunnels" => {
                        app.view = View::Tunnels;
                        // Show one as running (state only; nothing listens in the demo).
                        let dev = app.db.devices[3].id;
                        let t = app.db.devices[3].tunnels[0].id;
                        let (tx, _r) = tokio::sync::mpsc::unbounded_channel();
                        let (_t2, rx) = std::sync::mpsc::channel();
                        let mut states = std::collections::HashMap::new();
                        states.insert(t, TunState::Listening(8123));
                        let mut active = std::collections::HashMap::new();
                        active.insert(t, 2);
                        app.tunnels.insert(dev, TunnelConn { handle: TunnelHandle { tx, rx }, status: SshStatus::Connected("100.83.17.201".into()), prompt: None, states, active });
                    }
                    "tunnel-edit" => {
                        app.view = View::Tunnels;
                        let d = app.db.devices[3].id;
                        app.tunnel_edit = Some(TunnelEdit { device: d, tunnel: Tunnel { name: "Grafana".into(), local_port: 3000, remote_port: 3000, ..Default::default() }, is_new: true });
                    }
                    "keys" => app.view = View::Keys,
                    "more" => app.view = View::More,
                    "kvm" | "kvm-setup" | "kvm-used" => app.demo_kvm(&v),
                    "connect-id" => {
                        let mut c = ConnectById::new("482 913 605", "k7qm-29fx-hp4d", "Studio PC", None);
                        c.fake = demo_nearby();
                        app.connect_id = Some(c);
                    }
                    "settings-relay" => {
                        app.view = View::Settings;
                        app.relay_help = true;
                        app.relay_test_result = Some(Ok(()));
                    }
                    "share" | "share-ask" | "share-connected" => {
                        app.view = View::Share;
                        app.ts = crate::tailscale::parse(DEMO_TS).ok().map(Ok);
                        app.db.host.code = "k7qm-29fx-hp4d".into();
                        let _ = crate::host::ensure_certificate(&mut app.db.host);
                        // Show the screen as it looks while sharing (state only; nothing listens in the demo).
                        let (tx, _r) = tokio::sync::mpsc::unbounded_channel();
                        let (etx, rx) = std::sync::mpsc::channel();
                        let live = Arc::new(crate::host::Live {
                            control: std::sync::atomic::AtomicBool::new(true),
                            last_guest_input_ms: std::sync::atomic::AtomicU64::new(0),
                        });
                        std::mem::forget(_r);
                        let _ = etx.send(crate::host::HostEvent::Listening { port: 3390, width: 2560, height: 1440 });
                        match v.as_str() {
                            "share-ask" => {
                                let _ = etx.send(crate::host::HostEvent::Ask { id: 1, peer: "100.92.61.140".into(), user: "remoterust".into() });
                            }
                            "share-connected" => {
                                let _ = etx.send(crate::host::HostEvent::Connected { peer: "100.96.233.12".into(), client: "pixel-8".into() });
                            }
                            _ => {}
                        }
                        std::mem::forget(etx);
                        app.db.host.nearby = true;
                        app.db.host.relay = true;
                        app.db.host.relay_id = "731204586".into();
                        app.db.settings.relay_url = "https://remoterust-relay.example.workers.dev".into();
                        let mut st = ShareState::new_for_demo(crate::host::HostHandle { tx, rx, live });
                        st.nearby_on = true;
                        st.relay = Some(crate::relay::RelayStatus::Online);
                        if v == "share-connected" {
                            st.chat_open = true;
                            st.chat.push(share_ui::ChatLine { guest: true, text: "Hi! I'm on the phone, can you see me?".into(), at: now_unix() - 40 });
                            st.chat.push(share_ui::ChatLine { guest: false, text: "Yes, go ahead and open the router page.".into(), at: now_unix() - 12 });
                        }
                        app.share = Some(st);
                    }
                    "terminal" => app.demo_terminal(),
                    "setup" => {
                        app.phase = Phase::Setup { pw: String::new(), pw2: String::new(), use_pw: true, this_pc: true, error: None }
                    }
                    _ => {}
                }
            }
        }
        app
    }

    fn pal(&self) -> Palette {
        theme::palette(self.db.settings.theme == ThemeChoice::Dark)
    }

    fn mark_dirty(&mut self) {
        if self.dirty.is_none() {
            self.dirty = Some(Instant::now());
        }
    }

    fn save_now(&mut self) {
        self.dirty = None;
        if self.demo {
            return;
        }
        if let Some(v) = &mut self.vault {
            if let Err(e) = v.save(&self.db) {
                self.toast(format!("Couldn't save: {e}"), BAD);
            }
        }
    }

    fn toast(&mut self, text: impl Into<String>, color: Color32) {
        self.toasts.push(Toast { text: text.into(), color, at: None });
    }

    fn demo_terminal(&mut self) {
        let id = self.db.devices[3].id;
        let (tx, _rx_unused) = tokio::sync::mpsc::unbounded_channel();
        let (_etx, erx) = std::sync::mpsc::channel();
        let mut term = Terminal::new(1000);
        term.feed(b"\x1b[1;32madmin@home-server\x1b[0m:\x1b[1;34m~\x1b[0m$ sudo apt update\r\n[sudo] password for admin: \r\n\x1b[2m(RemoteRust entered your sudo password)\x1b[0m\r\nHit:1 http://deb.debian.org/debian bookworm InRelease\r\nGet:2 http://archive.raspberrypi.com/debian bookworm InRelease [39.0 kB]\r\nFetched 39.0 kB in 1s (52.1 kB/s)\r\nAll packages are up to date.\r\n\x1b[1;32madmin@home-server\x1b[0m:\x1b[1;34m~\x1b[0m$ vcgencmd measure_temp\r\ntemp=47.2'C\r\n\x1b[1;32madmin@home-server\x1b[0m:\x1b[1;34m~\x1b[0m$ ");
        self.tabs.push(Tab {
            id: Uuid::new_v4(),
            title: "home-server".into(),
            kind: TabKind::Ssh(SshTab {
                device: id,
                handle: SshHandle { tx, rx: erx },
                term,
                status: SshStatus::Connected("100.83.17.201".into()),
                auto_sudo: true,
                prompt: None,
                sent_size: (0, 0),
            }),
        });
        self.active = Some(0);
    }

    // ------------------------------------------------------------ sessions

    fn open_ssh(&mut self, id: Uuid) {
        let Some(dev) = self.db.device(id).cloned() else { return };
        if !dev.ssh_enabled {
            self.toast("SSH is turned off for this device. Turn it on in Edit.", WARN);
            return;
        }
        if dev.username.trim().is_empty() {
            self.toast("Add a user name for this device first.", WARN);
            self.editor = Some(Editor { device: dev, is_new: false, show_pw: false, tab: EditorTab::Ssh });
            return;
        }
        let handle = self.spawn_ssh(&dev);
        let mut term = Terminal::new(self.db.settings.scrollback);
        term.feed(format!("\x1b[2mRemoteRust · connecting to {}…\x1b[0m\r\n", dev.display_name()).as_bytes());
        self.tabs.push(Tab {
            id: Uuid::new_v4(),
            title: dev.display_name(),
            kind: TabKind::Ssh(SshTab {
                device: id,
                handle,
                term,
                status: SshStatus::Connecting("Connecting…".into()),
                auto_sudo: dev.auto_sudo,
                prompt: None,
                sent_size: (0, 0),
            }),
        });
        self.active = Some(self.tabs.len() - 1);
        self.touch(id);
    }

    fn spawn_ssh(&self, dev: &Device) -> SshHandle {
        ssh::spawn(self.rt.handle(), self.ssh_params(dev), self.repaint.clone())
    }

    fn ssh_params(&self, dev: &Device) -> SshParams {
        let addresses = dev.addresses();
        let known = addresses
            .iter()
            .find_map(|a| self.db.known_host(&format!("{a}:{}", dev.ssh_port)))
            .map(|k| k.fingerprint.clone());
        let private_key = dev
            .ssh_key
            .and_then(|k| self.db.key(k))
            .map(|k| (Zeroizing::new(k.private_pem.clone()), Zeroizing::new(k.passphrase.clone())));
        let params = SshParams {
            label: dev.display_name(),
            addresses,
            port: dev.ssh_port,
            username: dev.username.trim().to_string(),
            password: Zeroizing::new(dev.password.clone()),
            sudo_password: Zeroizing::new(dev.sudo_secret().to_string()),
            root_password: Zeroizing::new(dev.root_password.clone()),
            private_key,
            auto_sudo: dev.auto_sudo,
            open_as_root: dev.open_as_root,
            startup_command: dev.startup_command.clone(),
            keepalive: dev.keepalive,
            known_fingerprint: known,
            cols: 100,
            rows: 30,
        };
        params
    }

    fn open_files(&mut self, id: Uuid) {
        let Some(dev) = self.db.device(id).cloned() else { return };
        if !dev.ssh_enabled {
            self.toast("File transfer uses SSH, which is turned off for this device. Turn it on in Edit.", WARN);
            return;
        }
        if dev.username.trim().is_empty() {
            self.toast("Add a user name for this device first.", WARN);
            self.editor = Some(Editor { device: dev, is_new: false, show_pw: false, tab: EditorTab::Ssh });
            return;
        }
        let handle = sftp::spawn(self.rt.handle(), self.ssh_params(&dev), self.repaint.clone());
        self.tabs.push(Tab {
            id: Uuid::new_v4(),
            title: dev.display_name(),
            kind: TabKind::Files(new_files_tab(id, handle)),
        });
        self.active = Some(self.tabs.len() - 1);
        self.touch(id);
    }

    fn open_rdp(&mut self, id: Uuid) {
        self.open_rdp_via(id, false);
    }

    /// `direct`: connect to the device's address even when it also has an ID (it was found on
    /// this Wi-Fi or hotspot).
    fn open_rdp_via(&mut self, id: Uuid, direct: bool) {
        let Some(mut dev) = self.db.device(id).cloned() else { return };
        if direct {
            dev.relay_id.clear();
        }
        if !dev.rdp_enabled {
            self.toast("Remote desktop is turned off for this device. Turn it on in Edit.", WARN);
            return;
        }
        let session = self.spawn_rdp(&dev);
        self.tabs.push(Tab { id: Uuid::new_v4(), title: dev.display_name(), kind: TabKind::Rdp(RdpTab { device: id, session }) });
        self.active = Some(self.tabs.len() - 1);
        self.touch(id);
    }

    fn spawn_rdp(&self, dev: &Device) -> RdpSession {
        // Connect by ID: a port on this PC that leads through your relay to the sharing PC.
        let mut addresses = dev.addresses();
        let mut port = dev.rdp_port;
        let mut bridge = None;
        let has_address = !dev.addresses().is_empty();
        if !dev.relay_id.trim().is_empty() && !(has_address && self.db.settings.relay_url.trim().is_empty()) {
            match crate::relay::start_client(&self.db.settings.relay_url, &dev.relay_id) {
                Ok(b) => {
                    addresses = vec!["127.0.0.1".into()];
                    port = b.port;
                    bridge = Some(b);
                }
                Err(e) => return RdpSession::failed(e.to_string()),
            }
        }
        let mut session = RdpSession::start(
            RdpParams {
                label: dev.display_name(),
                addresses,
                port,
                username: dev.rdp_user().to_string(),
                password: Zeroizing::new(dev.rdp_pass().to_string()),
                domain: dev.rdp_domain.clone(),
                width: dev.rdp_width,
                height: dev.rdp_height,
                scaling: dev.rdp_scaling,
                clipboard: dev.rdp_clipboard,
                speed: dev.rdp_speed,
            },
            self.repaint.clone(),
        );
        session.bridge = bridge;
        session
    }

    fn touch(&mut self, id: Uuid) {
        if let Some(d) = self.db.device_mut(id) {
            d.last_used = Some(now_unix());
            d.use_count += 1;
        }
        self.mark_dirty();
    }

    /// Keep a small picture of a remote desktop, or the last terminal lines, for the device card.
    fn capture_preview(&mut self, i: usize) {
        if !self.db.settings.save_previews || self.demo {
            return;
        }
        let Some(tab) = self.tabs.get(i) else { return };
        match &tab.kind {
            TabKind::Rdp(r) if matches!(r.session.state, RdpState::Connected) => {
                let id = r.device;
                if let Some(png) = r.session.thumbnail_png(480) {
                    use base64::Engine;
                    if let Some(d) = self.db.device_mut(id) {
                        d.thumb = base64::engine::general_purpose::STANDARD.encode(png);
                        d.thumb_at = Some(now_unix());
                    }
                    self.mark_dirty();
                }
            }
            TabKind::Ssh(s) if matches!(s.status, SshStatus::Connected(_)) => {
                let id = s.device;
                let text = s.term.parser.screen().contents();
                let mut lines: Vec<String> = text.lines().map(|l| l.trim_end().chars().take(90).collect::<String>()).collect();
                while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
                    lines.pop();
                }
                let start = lines.len().saturating_sub(14);
                let lines = lines[start..].to_vec();
                if !lines.is_empty() {
                    if let Some(d) = self.db.device_mut(id) {
                        if d.preview != lines {
                            d.preview = lines;
                            self.mark_dirty();
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The card picture for a device, decoded once and kept as a texture.
    fn thumb_texture(&mut self, ctx: &egui::Context, d: &Device) -> Option<egui::TextureHandle> {
        if d.thumb.is_empty() {
            self.thumbs.remove(&d.id);
            return None;
        }
        if let Some((at, t)) = self.thumbs.get(&d.id) {
            if *at == d.thumb_at {
                return Some(t.clone());
            }
        }
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode(&d.thumb).ok()?;
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
        let tex = ctx.load_texture(format!("thumb-{}", d.id), ci, egui::TextureOptions::LINEAR);
        self.thumbs.insert(d.id, (d.thumb_at, tex.clone()));
        Some(tex)
    }

    /// How a device is reached over Tailscale: direct, or through a relay (and which one).
    fn tailscale_link(&self, d: &Device) -> Option<(bool, String)> {
        let Some(Ok(snap)) = &self.ts else { return None };
        for a in d.addresses() {
            if let Some(peer) = snap.peer_for(&a) {
                return peer.direct.map(|direct| (direct, peer.relay.clone()));
            }
        }
        None
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.capture_preview(i);
        let mut tab = self.tabs.remove(i);
        match &mut tab.kind {
            TabKind::Ssh(s) => {
                let _ = s.handle.tx.send(SshCmd::Close);
            }
            TabKind::Rdp(r) => r.session.close(),
            TabKind::Files(f) => {
                let _ = f.handle.tx.send(SftpCmd::Close);
            }
        }
        self.active = match self.active {
            Some(a) if a == i => {
                if self.tabs.is_empty() {
                    None
                } else {
                    Some(i.min(self.tabs.len() - 1))
                }
            }
            Some(a) if a > i => Some(a - 1),
            other => other,
        };
        if self.tabs.is_empty() && self.fullscreen {
            self.fullscreen = false;
        }
    }

    fn reconnect(&mut self, i: usize) {
        let Some(tab) = self.tabs.get(i) else { return };
        match &tab.kind {
            TabKind::Ssh(s) => {
                let id = s.device;
                if let Some(dev) = self.db.device(id).cloned() {
                    let handle = self.spawn_ssh(&dev);
                    if let Some(Tab { kind: TabKind::Ssh(s), .. }) = self.tabs.get_mut(i) {
                        let _ = s.handle.tx.send(SshCmd::Close);
                        s.handle = handle;
                        s.status = SshStatus::Connecting("Reconnecting…".into());
                        s.sent_size = (0, 0);
                        s.term.feed(b"\r\n\x1b[2mRemoteRust \xc2\xb7 reconnecting\xe2\x80\xa6\x1b[0m\r\n");
                    }
                }
            }
            TabKind::Rdp(r) => {
                let id = r.device;
                if let Some(dev) = self.db.device(id).cloned() {
                    let session = self.spawn_rdp(&dev);
                    if let Some(Tab { kind: TabKind::Rdp(r), .. }) = self.tabs.get_mut(i) {
                        r.session.close();
                        r.session = session;
                    }
                }
            }
            TabKind::Files(f) => {
                let id = f.device;
                if let Some(dev) = self.db.device(id).cloned() {
                    let handle = sftp::spawn(self.rt.handle(), self.ssh_params(&dev), self.repaint.clone());
                    if let Some(Tab { kind: TabKind::Files(f), .. }) = self.tabs.get_mut(i) {
                        let _ = f.handle.tx.send(SftpCmd::Close);
                        let path = f.path.clone();
                        *f = new_files_tab(id, handle);
                        f.path_edit = path.clone();
                        f.back.clear();
                        if !path.is_empty() {
                            f.path = path;
                        }
                    }
                }
            }
        }
    }

    /// Read events from every SSH session.
    /// When a remote desktop answered on the other usual port (3389 or RemoteRust's 3390),
    /// remember it on the device so next time goes straight there.
    fn save_found_ports(&mut self) {
        let mut found = Vec::new();
        for t in &mut self.tabs {
            if let TabKind::Rdp(r) = &mut t.kind {
                if let Some(port) = r.session.found_port.take() {
                    found.push((r.device, port));
                }
            }
        }
        for (id, port) in found {
            let mut name = None;
            if let Some(d) = self.db.device_mut(id) {
                if d.rdp_port != port {
                    d.rdp_port = port;
                    name = Some(d.display_name());
                }
            }
            if let Some(n) = name {
                self.mark_dirty();
                self.toast(format!("{n} answered on port {port}; saved for next time"), GOOD);
            }
        }
    }

    fn pump_ssh(&mut self) {
        let mut trust: Vec<KnownHost> = Vec::new();
        let mut toasts: Vec<(String, Color32)> = Vec::new();
        for tab in &mut self.tabs {
            let TabKind::Ssh(s) = &mut tab.kind else { continue };
            while let Ok(ev) = s.handle.rx.try_recv() {
                match ev {
                    SshEvent::Status(m) => {
                        if !matches!(s.status, SshStatus::Connected(_)) {
                            s.status = SshStatus::Connecting(m);
                        }
                    }
                    SshEvent::HostKey { endpoint, algorithm, fingerprint, changed, reply } => {
                        s.prompt = Some(HostKeyPrompt { endpoint, algorithm, fingerprint, changed, reply: Some(reply) });
                    }
                    SshEvent::TrustKey { endpoint, algorithm, fingerprint } => {
                        trust.push(KnownHost { endpoint, algorithm, fingerprint, added: now_unix() });
                    }
                    SshEvent::Connected { address } => {
                        s.status = SshStatus::Connected(address);
                        s.sent_size = (0, 0);
                    }
                    SshEvent::Output(bytes) => s.term.feed(&bytes),
                    SshEvent::SudoFilled(which) => {
                        let what = match which {
                            Secret::Sudo => "sudo",
                            Secret::Root => "root",
                        };
                        toasts.push((format!("{}: entered the saved {what} password", tab.title), GOOD));
                    }
                    SshEvent::SudoRejected => {
                        toasts.push((
                            format!("{}: the saved password was refused, so auto sudo stopped for that command. Check it in Edit.", tab.title),
                            WARN,
                        ));
                    }
                    SshEvent::AuthFailed(m) => {
                        s.term.feed(format!("\r\n\x1b[31m{m}\x1b[0m\r\n").as_bytes());
                    }
                    SshEvent::Closed(reason) => {
                        let msg = reason.unwrap_or_else(|| "Session ended.".into());
                        s.term.feed(format!("\r\n\x1b[2m{}\x1b[0m\r\n", msg.replace('\n', "\r\n")).as_bytes());
                        s.status = SshStatus::Closed(msg);
                    }
                }
            }
        }
        self.pump_files(&mut trust, &mut toasts);
        self.pump_tunnels(&mut trust, &mut toasts);
        self.pump_key_job(&mut trust, &mut toasts);
        for k in trust {
            self.db.known_hosts.retain(|h| h.endpoint != k.endpoint);
            self.db.known_hosts.push(k);
            self.mark_dirty();
        }
        for (t, c) in toasts {
            self.toast(t, c);
        }
    }

    fn pump_files(&mut self, trust: &mut Vec<KnownHost>, toasts: &mut Vec<(String, Color32)>) {
        for tab in &mut self.tabs {
            let TabKind::Files(f) = &mut tab.kind else { continue };
            while let Ok(ev) = f.handle.rx.try_recv() {
                match ev {
                    SftpEvent::Conn(c) => conn_event(c, &mut f.status, &mut f.prompt, trust, toasts, &tab.title),
                    SftpEvent::Ready { home } => {
                        f.status = SshStatus::Connected(String::new());
                        // After a reconnect, stay in the same folder.
                        let start = if f.path.is_empty() { home } else { std::mem::take(&mut f.path) };
                        f.go(start);
                    }
                    SftpEvent::Listing { path, entries } => {
                        f.path_edit = path.clone();
                        f.path = path;
                        f.entries = entries;
                        f.loading = false;
                    }
                    SftpEvent::Transfer(t) => {
                        match &t.state {
                            TransferState::Done(m) => toasts.push((m.clone(), GOOD)),
                            TransferState::Failed(m) => toasts.push((format!("{}: {m}", t.name), BAD)),
                            _ => {}
                        }
                        if let Some(x) = f.transfers.iter_mut().find(|x| x.id == t.id) {
                            *x = t;
                        } else {
                            f.transfers.push(t);
                        }
                    }
                    SftpEvent::Changed(m) => {
                        if !m.is_empty() {
                            toasts.push((m, GOOD));
                        }
                        f.refresh();
                    }
                    SftpEvent::Error(m) => {
                        f.loading = false;
                        toasts.push((m, BAD));
                    }
                    SftpEvent::Closed(r) => {
                        f.loading = false;
                        f.status = SshStatus::Closed(r.unwrap_or_else(|| "Disconnected.".into()));
                    }
                }
            }
        }
    }

    fn pump_tunnels(&mut self, trust: &mut Vec<KnownHost>, toasts: &mut Vec<(String, Color32)>) {
        let mut gone = Vec::new();
        for (dev, c) in self.tunnels.iter_mut() {
            let title = self.db.device(*dev).map(|d| d.display_name()).unwrap_or_default();
            while let Ok(ev) = c.handle.rx.try_recv() {
                match ev {
                    TunnelEvent::Conn(e) => conn_event(e, &mut c.status, &mut c.prompt, trust, toasts, &title),
                    TunnelEvent::Connected { address } => c.status = SshStatus::Connected(address),
                    TunnelEvent::Listening { id, port } => {
                        c.states.insert(id, TunState::Listening(port));
                    }
                    TunnelEvent::Failed { id, error } => {
                        toasts.push((error.clone(), BAD));
                        c.states.insert(id, TunState::Failed(error));
                    }
                    TunnelEvent::Stopped { id } => {
                        c.states.remove(&id);
                        c.active.remove(&id);
                    }
                    TunnelEvent::Active { id, count } => {
                        c.active.insert(id, count);
                    }
                    TunnelEvent::Closed(r) => {
                        if let Some(r) = r {
                            toasts.push((format!("{title}: port forwarding stopped. {r}"), WARN));
                        }
                        gone.push(*dev);
                    }
                }
            }
        }
        for d in gone {
            self.tunnels.remove(&d);
        }
    }

    fn pump_key_job(&mut self, trust: &mut Vec<KnownHost>, toasts: &mut Vec<(String, Color32)>) {
        let Some(ki) = &mut self.key_install else { return };
        let Some(job) = &mut ki.running else { return };
        while let Ok(e) = job.rx.try_recv() {
            let mut st = SshStatus::Connecting(String::new());
            conn_event(e, &mut st, &mut job.prompt, trust, toasts, "");
            if let SshStatus::Connecting(m) = st {
                if !m.is_empty() {
                    job.status = m;
                }
            }
        }
        if let Ok(r) = job.done.try_recv() {
            ki.running = None;
            match r {
                Ok(()) => {
                    let (key, dev, use_after) = (ki.key, ki.device, ki.use_after);
                    self.key_install = None;
                    let dname = dev.and_then(|d| self.db.device(d)).map(|d| d.display_name()).unwrap_or_default();
                    if use_after {
                        if let Some(d) = dev.and_then(|d| self.db.device_mut(d)) {
                            d.ssh_key = Some(key);
                        }
                        self.mark_dirty();
                        toasts.push((format!("Key installed on {dname}. It now signs in with the key."), GOOD));
                    } else {
                        toasts.push((format!("Key installed on {dname}."), GOOD));
                    }
                }
                Err(e) => ki.error = Some(e),
            }
        }
    }

    /// Start (or add to) the tunnel connection for a device.
    fn start_tunnel(&mut self, dev_id: Uuid, t: Tunnel) {
        if let Some(p) = t.problem() {
            self.toast(p, WARN);
            return;
        }
        if let Some(c) = self.tunnels.get_mut(&dev_id) {
            c.states.insert(t.id, TunState::Starting);
            let _ = c.handle.tx.send(TunnelCmd::Start(t));
            return;
        }
        let Some(dev) = self.db.device(dev_id).cloned() else { return };
        if dev.username.trim().is_empty() {
            self.toast("Add a user name for this device first.", WARN);
            return;
        }
        let id = t.id;
        let handle = crate::tunnel::spawn(self.rt.handle(), self.ssh_params(&dev), vec![t], self.repaint.clone());
        let mut states = std::collections::HashMap::new();
        states.insert(id, TunState::Starting);
        self.tunnels.insert(
            dev_id,
            TunnelConn { handle, status: SshStatus::Connecting("Connecting…".into()), prompt: None, states, active: Default::default() },
        );
    }

    fn stop_tunnel(&mut self, dev_id: Uuid, id: Uuid) {
        let close = if let Some(c) = self.tunnels.get_mut(&dev_id) {
            c.states.remove(&id);
            c.active.remove(&id);
            let _ = c.handle.tx.send(TunnelCmd::Stop(id));
            c.states.is_empty()
        } else {
            false
        };
        if close {
            if let Some(c) = self.tunnels.remove(&dev_id) {
                let _ = c.handle.tx.send(TunnelCmd::Close);
            }
        }
    }

    fn tunnel_state(&self, dev: Uuid, id: Uuid) -> Option<(TunState, usize)> {
        let c = self.tunnels.get(&dev)?;
        let st = c.states.get(&id)?.clone();
        Some((st, c.active.get(&id).copied().unwrap_or(0)))
    }

    fn start_tailscale_refresh(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let _ = tx.send(tailscale::status());
            repaint();
        });
        self.ts_rx = Some(rx);
    }

    fn poll_tailscale(&mut self) {
        if let Some(rx) = &self.ts_rx {
            if let Ok(r) = rx.try_recv() {
                self.ts = Some(match r {
                    None => Err("Tailscale isn't installed on this PC (or its command isn't on the PATH).".into()),
                    Some(Ok(s)) => Ok(s),
                    Some(Err(e)) => Err(format!("Couldn't read Tailscale: {e}")),
                });
                self.ts_rx = None;
            }
        }
    }

    fn run_probes(&mut self) {
        if !self.db.settings.status_checks || self.demo {
            return;
        }
        if !self.prober.due(Duration::from_secs(20)) {
            return;
        }
        let targets: Vec<Target> = self
            .db
            .devices
            .iter()
            .map(|d| {
                let mut ports = Vec::new();
                if d.ssh_enabled {
                    ports.push(d.ssh_port);
                }
                if d.rdp_enabled {
                    ports.push(d.rdp_port);
                }
                Target { id: d.id, addresses: d.addresses(), ports }
            })
            .filter(|t| !t.addresses.is_empty() && !t.ports.is_empty())
            .collect();
        if !targets.is_empty() {
            self.prober.run(targets, self.repaint.clone());
        }
        // Keep the Tailscale picture fresh too, to tell a direct link from a relayed one.
        let has_ts = self.db.devices.iter().any(|d| !d.tailscale.trim().is_empty() || d.host.trim().starts_with("100."));
        if has_ts && self.ts_rx.is_none() && self.ts_at.map(|t| t.elapsed() > Duration::from_secs(60)).unwrap_or(true) {
            self.ts_at = Some(Instant::now());
            self.start_tailscale_refresh();
        }
    }

    fn reach(&self, id: &Uuid) -> Reach {
        if self.demo {
            let i = self.db.devices.iter().position(|d| d.id == *id).unwrap_or(0);
            // Made-up response times; the iPhone (last) only connects to this PC, so it shows offline.
            return match i {
                0 => Reach::Up { ms: 18 },
                1 => Reach::Up { ms: 42 },
                2 => Reach::Up { ms: 24 },
                3 => Reach::Up { ms: 9 },
                4 => Reach::Up { ms: 31 },
                5 => Reach::Up { ms: 12 },
                6 => Reach::Up { ms: 63 },
                _ => Reach::Down,
            };
        }
        self.prober.get(id)
    }

    fn apply(&mut self, actions: Vec<Action>, ctx: &egui::Context) {
        for a in actions {
            match a {
                Action::OpenSsh(id) => self.open_ssh(id),
                Action::OpenRdp(id) => self.open_rdp(id),
                Action::OpenFiles(id) => self.open_files(id),
                Action::AddTunnel(id) => {
                    self.active = None;
                    self.view = View::Tunnels;
                    self.tunnel_edit = Some(TunnelEdit { device: id, tunnel: Tunnel::default(), is_new: true });
                }
                Action::Edit(id) => {
                    if let Some(d) = self.db.device(id).cloned() {
                        self.editor = Some(Editor { device: d, is_new: false, show_pw: false, tab: EditorTab::Basics });
                    }
                }
                Action::NewDevice(d) => {
                    let device = d.unwrap_or_default();
                    self.editor = Some(Editor { device, is_new: true, show_pw: false, tab: EditorTab::Basics });
                }
                Action::Delete(id) => self.confirm_delete = Some(id),
                Action::Duplicate(id) => {
                    if let Some(d) = self.db.device(id).cloned() {
                        let mut copy = d;
                        copy.id = Uuid::new_v4();
                        copy.name = format!("{} copy", copy.display_name());
                        copy.last_used = None;
                        copy.use_count = 0;
                        copy.thumb.clear();
                        copy.thumb_at = None;
                        copy.preview.clear();
                        self.editor = Some(Editor { device: copy, is_new: true, show_pw: false, tab: EditorTab::Basics });
                    }
                }
                Action::ToggleFavorite(id) => {
                    if let Some(d) = self.db.device_mut(id) {
                        d.favorite = !d.favorite;
                    }
                    self.mark_dirty();
                }
                Action::CloseTab(i) => {
                    let live = match self.tabs.get(i).map(|t| &t.kind) {
                        Some(TabKind::Ssh(s)) => !matches!(s.status, SshStatus::Closed(_)),
                        Some(TabKind::Rdp(r)) => r.session.is_live(),
                        Some(TabKind::Files(f)) => f.transfers.iter().any(|t| t.state == TransferState::Running),
                        None => false,
                    };
                    if live && self.db.settings.confirm_close_tab {
                        self.confirm_close = Some(i);
                    } else {
                        self.close_tab(i);
                    }
                }
                Action::Reconnect(i) => self.reconnect(i),
                Action::Copy(t) => {
                    ctx.copy_text(t);
                    self.toast("Copied", GOOD);
                }
                Action::Toast(t, c) => self.toast(t, c),
                Action::ClearPreview(id) => {
                    if let Some(d) = self.db.device_mut(id) {
                        d.thumb.clear();
                        d.thumb_at = None;
                        d.preview.clear();
                    }
                    self.thumbs.remove(&id);
                    self.mark_dirty();
                }
            }
        }
    }
}

fn new_files_tab(device: Uuid, handle: SftpHandle) -> FilesTab {
    FilesTab {
        device,
        handle,
        status: SshStatus::Connecting("Connecting…".into()),
        prompt: None,
        path: String::new(),
        path_edit: String::new(),
        entries: Vec::new(),
        loading: true,
        selected: None,
        transfers: Vec::new(),
        rename: None,
        new_folder: None,
        confirm_delete: None,
        back: Vec::new(),
        filter: String::new(),
        show_hidden: false,
    }
}

/// Handle a connection-level event from any kind of SSH-based session.
fn conn_event(
    e: SshEvent,
    status: &mut SshStatus,
    prompt: &mut Option<HostKeyPrompt>,
    trust: &mut Vec<KnownHost>,
    toasts: &mut Vec<(String, Color32)>,
    title: &str,
) {
    match e {
        SshEvent::Status(m) => {
            if !matches!(status, SshStatus::Connected(_)) {
                *status = SshStatus::Connecting(m);
            }
        }
        SshEvent::HostKey { endpoint, algorithm, fingerprint, changed, reply } => {
            *prompt = Some(HostKeyPrompt { endpoint, algorithm, fingerprint, changed, reply: Some(reply) });
        }
        SshEvent::TrustKey { endpoint, algorithm, fingerprint } => {
            trust.push(KnownHost { endpoint, algorithm, fingerprint, added: now_unix() });
        }
        SshEvent::Connected { address } => *status = SshStatus::Connected(address),
        SshEvent::AuthFailed(m) => {
            toasts.push((if title.is_empty() { m } else { format!("{title}: {m}") }, BAD));
        }
        SshEvent::Closed(r) => *status = SshStatus::Closed(r.unwrap_or_default()),
        SshEvent::Output(_) | SshEvent::SudoFilled(_) | SshEvent::SudoRejected => {}
    }
}

/// The `relay/` folder shipped next to the app (or in the source tree when run from it).
fn relay_folder() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..4 {
        let c = dir.join("relay");
        if c.join("wrangler.toml").is_file() {
            return Some(c);
        }
        dir = dir.parent()?.to_path_buf();
    }
    None
}

/// Open a web address in the default browser (Windows, macOS and Linux).
pub(crate) fn open_browser(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    if crate::platform::open_url(url) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // rundll32 hands the address to the default browser without a console window.
        let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Open a folder in the system file manager.
fn open_folder(path: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("RR_DATA_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("portable.txt").exists() {
                return dir.join("data");
            }
        }
    }
    directories::ProjectDirs::from("app", "RemoteRust", "RemoteRust")
        .map(|p| p.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("remoterust-data"))
}

fn demo_db() -> Db {
    let mut db = Db::new();
    let mk = |name: &str, os: DeviceOs, host: &str, ts: &str, group: &str, user: &str, rdp_port: u16, fav: bool, rdp: bool| Device {
        name: name.into(),
        os,
        host: host.into(),
        tailscale: ts.into(),
        group: group.into(),
        username: user.into(),
        password: "demo".into(),
        rdp_port,
        rdp_enabled: rdp,
        favorite: fav,
        auto_sudo: true,
        tags: if os == DeviceOs::RaspberryPi { vec!["pi".into(), "xrdp".into()] } else { vec![] },
        last_used: Some(now_unix() - 3600),
        ..Default::default()
    };
    // Every name and address here is made up (Tailscale-style 100.x addresses picked at random).
    db.devices = vec![
        mk("studio-win11", DeviceOs::Windows11, "192.168.50.12", "100.101.42.18", "Home", "alex", 3389, true, true),
        mk("office-pc", DeviceOs::Windows, "", "100.87.203.54", "Work", "alex", 3389, false, true),
        mk("macbook-pro", DeviceOs::MacOs, "", "100.79.150.33", "Home", "alex", 3389, true, false),
        mk("ubuntu-dev", DeviceOs::Ubuntu, "192.168.50.31", "100.92.61.140", "Work", "dev", 3389, false, true),
        mk("kali-lab", DeviceOs::Kali, "", "100.110.8.77", "Lab", "kali", 3389, false, true),
        mk("home-server", DeviceOs::Linux, "", "100.83.17.201", "Home", "admin", 3389, false, false),
        mk("pixel-8", DeviceOs::Android, "", "100.96.233.12", "Phones", "", 3389, false, false),
        mk("iphone-15", DeviceOs::Ios, "", "100.71.88.46", "Phones", "", 3389, false, false),
    ];
    db.devices[6].ssh_port = 8022;
    db.devices[6].username = "u0_a312".into();
    // An iPhone can't be reached by SSH or Remote Desktop; it connects to this PC instead.
    db.devices[7].ssh_enabled = false;
    db.devices[7].auto_sudo = false;
    db.devices[7].notes = "Connects to this PC with the Windows App".into();
    db.devices[5].tunnels = vec![
        Tunnel { name: "Home Assistant".into(), local_port: 8123, remote_port: 8123, ..Default::default() },
        Tunnel { name: "Pi-hole admin".into(), local_port: 8080, remote_port: 80, ..Default::default() },
    ];
    db.devices[3].tunnels = vec![Tunnel { name: "Browse from work".into(), kind: TunnelKind::Socks, local_port: 1080, ..Default::default() }];
    // Pictures for the cards, as RemoteRust would keep them after a session.
    for (i, style) in [(0usize, 0u8), (1, 1), (3, 2), (4, 3)] {
        if let Some(b64) = demo_thumb(style) {
            db.devices[i].thumb = b64;
            db.devices[i].thumb_at = Some(now_unix() - 600);
        }
    }
    db.devices[2].preview = vec![
        "alex@macbook-pro ~ % sw_vers".into(),
        "ProductName:    macOS".into(),
        "ProductVersion: 26.2".into(),
        "alex@macbook-pro ~ % df -h /".into(),
        "Filesystem      Size   Used  Avail Capacity  Mounted on".into(),
        "/dev/disk3s1s1  926Gi  412Gi  498Gi    46%    /".into(),
        "alex@macbook-pro ~ % brew upgrade".into(),
        "==> Upgrading 3 outdated packages".into(),
        "==> Pouring node--24.3.0.arm64_sequoia.bottle.tar.gz".into(),
        "alex@macbook-pro ~ % ".into(),
    ];
    db.devices[5].preview = vec![
        "admin@home-server:~$ uptime".into(),
        " 10:41:52 up 31 days,  2:07,  1 user,  load average: 0.08, 0.12, 0.10".into(),
        "admin@home-server:~$ docker ps --format '{{.Names}}'".into(),
        "homeassistant".into(),
        "pihole".into(),
        "nextcloud".into(),
        "admin@home-server:~$ df -h /srv".into(),
        "Filesystem      Size  Used Avail Use% Mounted on".into(),
        "/dev/sda1       3.6T  1.1T  2.4T  32% /srv".into(),
        "admin@home-server:~$ ".into(),
    ];
    db.devices[6].preview = vec![
        "~ $ termux-info | head -2".into(),
        "Termux Variables:".into(),
        "TERMUX_VERSION=0.119".into(),
        "~ $ uname -m".into(),
        "aarch64".into(),
        "~ $ ".into(),
    ];
    if let Ok((pem, public)) = ssh::generate_ed25519("remoterust demo") {
        db.keys.push(SshKey { id: Uuid::new_v4(), name: "RemoteRust on this PC".into(), private_pem: pem, passphrase: String::new(), public_openssh: public, created: now_unix() - 86_400 });
    }
    db.settings.relay_url = "https://remoterust-relay.you.workers.dev".into();
    db.host.relay = true;
    db.host.relay_id = "482913605".into();
    db.host.relay_key = "demo-demo-demo-demo-demo-demo-demo".into();
    db
}

/// A made-up desktop picture for demo cards: 0 = Windows 11 style, 1 = Windows dark, 2 = Linux.
fn demo_thumb(style: u8) -> Option<String> {
    use base64::Engine;
    let img = demo_picture(style, 480, 270);
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(png))
}

/// A made-up desktop for the demo and its cards: 0 = Windows 11 style, 1 = Windows 10 style,
/// 2 = Ubuntu style, 3 = Kali style. Drawn by scripts/make_demo_desktops.py; every name,
/// address and file on them is invented.
fn demo_picture(style: u8, w: u32, h: u32) -> image::RgbImage {
    let bytes: &[u8] = match style {
        0 => include_bytes!("../assets/demo/windows11.png"),
        1 => include_bytes!("../assets/demo/windows10.png"),
        2 => include_bytes!("../assets/demo/ubuntu.png"),
        _ => include_bytes!("../assets/demo/kali.png"),
    };
    match image::load_from_memory_with_format(bytes, image::ImageFormat::Png) {
        Ok(img) => {
            let img = img.to_rgb8();
            if img.width() == w && img.height() == h {
                img
            } else {
                image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
            }
        }
        Err(_) => image::RgbImage::new(w, h),
    }
}

// ---------------------------------------------------------------- drawing helpers

/// A dialog with even padding, a soft shadow and a dark backdrop, so the page behind
/// never shows through or crowds the text.
fn dialog(id: impl std::hash::Hash + std::fmt::Debug, p: &Palette) -> egui::Modal {
    egui::Modal::new(egui::Id::new(id))
        .frame(
            Frame::new()
                .fill(p.card)
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::same(24))
                .stroke(Stroke::new(1.0, p.line))
                .shadow(egui::Shadow { offset: [0, 18], blur: 48, spread: 0, color: Color32::from_black_alpha(120) }),
        )
        .backdrop_color(Color32::from_black_alpha(if p.dark { 185 } else { 120 }))
}

/// A dialog's width, narrowed to fit a phone screen.
fn fit_width(ui: &Ui, want: f32) -> f32 {
    want.min(ui.ctx().content_rect().width() - 56.0).max(260.0)
}

/// Phones (and narrow windows): bottom navigation, no sidebar. RR_PHONE=1 forces it for testing.
fn phone_layout(ctx: &egui::Context) -> bool {
    cfg!(target_os = "android") || std::env::var_os("RR_PHONE").is_some() || ctx.content_rect().width() < 640.0
}

/// Sharing this PC and keyboard and mouse sharing need screen capture and input control,
/// which RemoteRust has on Windows and Linux so far.
pub(crate) const CAN_HOST: bool = cfg!(any(windows, target_os = "linux"));

fn card_frame(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.card)
        .corner_radius(CornerRadius::same(14))
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(Margin::same(14))
}

fn pill(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(11.5), color);
    let size = galley.size() + vec2(14.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(255), color.gamma_multiply(0.16));
    ui.painter().galley(rect.min + vec2(7.0, 3.0), galley, color);
}

fn status_dot(ui: &mut Ui, reach: Reach) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    let c = match reach {
        Reach::Up { .. } => GOOD,
        Reach::Down => BAD,
        Reach::Checking => WARN,
        Reach::Unknown => Color32::GRAY,
    };
    ui.painter().circle_filled(rect.center(), 4.5, c);
    if matches!(reach, Reach::Up { .. }) {
        ui.painter().circle_stroke(rect.center(), 6.5, Stroke::new(1.5, c.gamma_multiply(0.35)));
    }
    resp.on_hover_text(match reach {
        Reach::Up { ms } => format!("Answering · {ms} ms"),
        Reach::Down => "Not answering on its SSH or desktop port".into(),
        Reach::Checking => "Checking…".into(),
        Reach::Unknown => "Not checked yet".into(),
    })
}

fn os_badge(ui: &mut Ui, os: DeviceOs, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_os_badge(ui.painter(), rect, os);
}

fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).font(theme::semi(13.5)))
            .fill(ACCENT)
            .corner_radius(CornerRadius::same(9))
            .min_size(vec2(0.0, 32.0)),
    )
}

fn soft_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).font(theme::semi(13.0))).corner_radius(CornerRadius::same(9)).min_size(vec2(0.0, 30.0)))
}

fn section_label(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text.to_uppercase()).size(11.0).color(p.faint).font(theme::semi(11.0)));
    ui.add_space(2.0);
}

fn secret_field(ui: &mut Ui, value: &mut String, show: bool, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(value).password(!show).hint_text(hint).desired_width(f32::INFINITY))
}

/// Remember where a control was drawn, so the product demo's cursor can aim at it.
pub(crate) fn mark(ctx: &egui::Context, key: &str, rect: egui::Rect) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(("rr-mark", key)), rect));
}

pub(crate) fn marked(ctx: &egui::Context, key: &str) -> Option<egui::Rect> {
    ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("rr-mark", key))))
}

/// A page title with its buttons: on one line on a computer, buttons under the title on phones.
fn page_header(ui: &mut Ui, title: &str, buttons: impl FnOnce(&mut Ui)) {
    if phone_layout(ui.ctx()) {
        ui.label(RichText::new(title).font(theme::semi(28.0)));
        ui.horizontal_wrapped(buttons);
        ui.add_space(4.0);
    } else {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).font(theme::semi(24.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), buttons);
        });
    }
}

/// A label column of fixed width, left-aligned, then the controls.
fn field_row(ui: &mut Ui, p: &Palette, label: &str, add: impl FnOnce(&mut Ui)) {
    if ui.available_width() < 480.0 {
        // Narrow (phones): the label above, the controls on their own full-width line.
        ui.add_space(2.0);
        ui.label(RichText::new(label).size(13.0).color(p.sub));
        ui.horizontal_wrapped(add);
        return;
    }
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(158.0, 26.0), Sense::hover());
        let g = ui.painter().layout(label.to_string(), egui::FontId::proportional(13.5), p.sub, 154.0);
        ui.painter().galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, p.sub);
        ui.with_layout(Layout::left_to_right(Align::Center), add);
    });
}

/// Two side-by-side columns that fill the width (or one under the other when narrow).
/// Draw into each with the returned closures' Ui, then call `finish`.
struct Columns {
    left: Ui,
    right: Option<Ui>,
    top: f32,
    width: f32,
}

impl Columns {
    fn new(ui: &mut Ui, left_frac: f32) -> Self {
        let mut r = ui.available_rect_before_wrap();
        // Keep clear of the scroll bar.
        r.max.x -= 12.0;
        let w = r.width();
        let gap = 18.0;
        let tall = 100_000.0;
        if w < 980.0 {
            let left = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(r.min, vec2(w, tall))).layout(Layout::top_down(Align::Min)));
            return Columns { left, right: None, top: r.top(), width: w };
        }
        let lw = ((w - gap) * left_frac).floor();
        let rw = w - gap - lw;
        let left = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(r.min, vec2(lw, tall))).layout(Layout::top_down(Align::Min)));
        let right = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(r.min + vec2(lw + gap, 0.0), vec2(rw, tall))).layout(Layout::top_down(Align::Min)));
        Columns { left, right: Some(right), top: r.top(), width: w }
    }

    /// The right column, or the left one continued when there is only one.
    fn right(&mut self) -> &mut Ui {
        match &mut self.right {
            Some(r) => r,
            None => {
                self.left.add_space(14.0);
                &mut self.left
            }
        }
    }

    fn finish(self, ui: &mut Ui) {
        let bottom = self.left.min_rect().bottom().max(self.right.as_ref().map(|r| r.min_rect().bottom()).unwrap_or(0.0));
        ui.allocate_space(vec2(self.width, (bottom - self.top).max(0.0)));
    }
}

fn ago(ts: i64) -> String {
    if ts <= 0 {
        return "never".into();
    }
    let s = (now_unix() - ts).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

// ---------------------------------------------------------------- eframe

impl eframe::App for RemoteRust {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.showcase_input(raw_input);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dark = self.db.settings.theme == ThemeChoice::Dark;
        if self.applied_theme != Some((dark, self.db.settings.ui_scale)) {
            theme::apply(&ctx, dark, self.db.settings.ui_scale);
            self.applied_theme = Some((dark, self.db.settings.ui_scale));
            self.applied_phone = None;
        }
        let phone = phone_layout(&ctx);
        if self.applied_phone != Some(phone) {
            if phone {
                theme::phone_sizes(&ctx);
            } else if self.applied_phone.is_some() {
                theme::apply(&ctx, dark, self.db.settings.ui_scale);
            }
            self.applied_phone = Some(phone);
        }
        self.frame_no += 1;

        if ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving()) {
            self.last_input = Instant::now();
        }

        self.ui_share_overlay(&ctx);
        self.ui_kvm_overlay(&ctx);

        match &self.phase {
            Phase::Ready => {}
            _ => {
                self.ui_gate(ui);
                self.take_screenshot(&ctx);
                return;
            }
        }

        // Auto-lock after inactivity, only when a password can unlock it again.
        let mins = self.db.settings.auto_lock_minutes;
        if mins > 0 && !self.demo && self.last_input.elapsed() > Duration::from_secs(mins as u64 * 60) {
            if let Some(v) = &self.vault {
                let m = v.methods_now();
                if m.password {
                    self.save_now();
                    self.phase = Phase::Locked { pw: String::new(), error: None, this_pc: false, password: true, tried_auto: true };
                    return;
                }
            }
        }

        if phone && !self.db.settings.tour_done && !self.demo && self.share.is_none() {
            // Phones get a short welcome instead of the desktop demo and tour.
            self.phone_welcome = true;
            self.db.settings.tour_done = true;
            self.mark_dirty();
        }
        if self.showcase.is_none() && !self.db.settings.tour_done && !self.demo && self.share.is_none() {
            self.start_showcase(&ctx);
        }
        if phone {
            self.phone_back_key(&ctx);
        }
        self.showcase_tick(&ctx);
        self.save_found_ports();
        self.pump_ssh();
        self.poll_tailscale();
        self.run_probes();
        if self.previews_at.elapsed() > Duration::from_secs(45) {
            self.previews_at = Instant::now();
            for i in 0..self.tabs.len() {
                self.capture_preview(i);
            }
        }
        if let Some(t) = self.dirty {
            if t.elapsed() > Duration::from_millis(800) {
                self.save_now();
            } else {
                ctx.request_repaint_after(Duration::from_millis(850));
            }
        }

        let mut actions = Vec::new();
        let p = self.pal();
        let in_fullscreen_session = self.fullscreen && self.active.is_some();

        if phone {
            // Keep clear of the status bar, the navigation bar and the on-screen keyboard.
            let [l, t, r, b] = self.covered_points(&ctx);
            let fill = if self.active.is_some() { Color32::BLACK } else { p.sidebar };
            if t > 0.5 {
                egui::Panel::top("safe-top").exact_size(t).frame(Frame::new().fill(fill)).show_separator_line(false).show(ui, |_| {});
            }
            if b > 0.5 {
                egui::Panel::bottom("safe-bottom").exact_size(b).frame(Frame::new().fill(fill)).show_separator_line(false).show(ui, |_| {});
            }
            if l > 0.5 {
                egui::Panel::left("safe-left").exact_size(l).frame(Frame::new().fill(fill)).show_separator_line(false).show(ui, |_| {});
            }
            if r > 0.5 {
                egui::Panel::right("safe-right").exact_size(r).frame(Frame::new().fill(fill)).show_separator_line(false).show(ui, |_| {});
            }
            if self.phone_welcome {
                egui::CentralPanel::default().frame(Frame::new().fill(p.window).inner_margin(Margin::symmetric(22, 18))).show(ui, |ui| self.ui_phone_welcome(ui, &mut actions));
                self.ui_editor(&ctx);
                self.ui_connect_id(&ctx);
                self.ui_toasts(&ctx);
                self.apply(actions, &ctx);
                self.take_screenshot(&ctx);
                return;
            }
            if self.active.is_none() {
                self.ui_share_banner(ui);
                self.ui_kvm_banner(ui);
            }
        } else if !in_fullscreen_session {
            egui::Panel::top("tabs")
                .exact_size(46.0)
                .frame(Frame::new().fill(p.sidebar).inner_margin(Margin { left: 12, right: 12, top: 7, bottom: 0 }))
                .show_separator_line(false)
                .show(ui, |ui| self.ui_tab_bar(ui, &mut actions));
            self.ui_share_banner(ui);
            self.ui_kvm_banner(ui);
        }

        match self.active {
            None if phone_layout(&ctx) => {
                egui::Panel::bottom("phone-nav")
                    .exact_size(64.0)
                    .frame(Frame::new().fill(p.sidebar).inner_margin(Margin { left: 6, right: 6, top: 6, bottom: 8 }))
                    .show_separator_line(false)
                    .show(ui, |ui| self.ui_phone_nav(ui));
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(p.window).inner_margin(Margin { left: 12, right: 12, top: 12, bottom: 8 }))
                    .show(ui, |ui| {
                        if self.view == View::More {
                            self.ui_phone_more(ui, &mut actions);
                        } else {
                            self.ui_home(ui, &mut actions);
                        }
                    });
            }
            None => {
                egui::Panel::left("sidebar")
                    .exact_size(222.0)
                    .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::same(12)))
                    .show_separator_line(false)
                    .show(ui, |ui| self.ui_sidebar(ui, &mut actions));
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(p.window).inner_margin(Margin { left: 26, right: 26, top: 20, bottom: 12 }))
                    .show(ui, |ui| self.ui_home(ui, &mut actions));
            }
            Some(i) => {
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(p.window))
                    .show(ui, |ui| self.ui_session(ui, i, &mut actions));
            }
        }

        self.ui_editor(&ctx);
        self.ui_confirmations(&ctx);
        self.ui_host_key_prompt(&ctx);
        self.ui_key_import(&ctx);
        self.ui_key_gen(&ctx);
        self.ui_key_install(&ctx);
        self.ui_tunnel_edit(&ctx);
        self.ui_snippet_edit(&ctx);
        self.ui_connect_id(&ctx);
        self.ui_tour(&ctx);
        self.ui_toasts(&ctx);
        if self.showcase.is_some() {
            // The demo only acts through its own script.
            actions.clear();
        }
        self.apply(actions, &ctx);
        self.showcase_paint(&ctx);
        self.showcase_record(&ctx);
        self.take_screenshot(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_sharing();
        if self.dirty.is_some() {
            self.save_now();
        }
        for t in &mut self.tabs {
            match &mut t.kind {
                TabKind::Ssh(s) => {
                    let _ = s.handle.tx.send(SshCmd::Close);
                }
                TabKind::Rdp(r) => r.session.close(),
                TabKind::Files(f) => {
                    let _ = f.handle.tx.send(SftpCmd::Close);
                }
            }
        }
        for (_, c) in self.tunnels.drain() {
            let _ = c.handle.tx.send(TunnelCmd::Close);
        }
    }
}

impl RemoteRust {
    /// Headless check: RR_SHOT=path saves a picture of the window after a few frames, then quits.
    fn take_screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, asked)) = self.shot.clone() else { return };
        ctx.request_repaint();
        let wait = std::env::var("RR_SHOT_AFTER").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let started = *self.shot_started.get_or_insert_with(Instant::now);
        if asked == 0 && self.frame_no >= 12 && started.elapsed().as_secs_f32() >= wait {
            let slot = self.shot_image.clone();
            let repaint = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                *slot.lock() = Some(img);
                repaint.request_repaint();
            })));
            self.shot = Some((path.clone(), 1));
        }
        let image = self.shot_image.lock().take();
        if let Some(img) = image {
            let [w, h] = img.resolution();
            let mut buf = Vec::with_capacity(w * h * 4);
            for c in img.pixels() {
                buf.extend_from_slice(&c.to_array());
            }
            if let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, buf) {
                let _ = rgba.save(&path);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot = None;
        }
        if self.frame_no > 400 && started.elapsed().as_secs_f32() > wait + 20.0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // ------------------------------------------------------------ unlock / setup

    fn ui_gate(&mut self, ui: &mut Ui) {
        let p = self.pal();
        let logo = self.logo.clone();
        let mut unlocked: Option<(Vault, Db)> = None;
        let mut created: Option<Vault> = None;
        let vault_path = self.vault_path.clone();
        egui::CentralPanel::default().frame(Frame::new().fill(p.window)).show(ui, |ui| {
            let avail = ui.available_rect_before_wrap();
            let w = 420.0f32.min(avail.width() - 40.0);
            let rect = egui::Rect::from_center_size(avail.center() - vec2(0.0, 20.0), vec2(w, 470.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(l) = &logo {
                        ui.add(egui::Image::new(l).fit_to_exact_size(vec2(88.0, 88.0)));
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("RemoteRust").font(theme::semi(28.0)).color(p.text));
                    ui.label(RichText::new("Remote desktop and SSH for every device you own").color(p.sub));
                    ui.add_space(18.0);
                });
                card_frame(&p).inner_margin(Margin::same(20)).show(ui, |ui| match &mut self.phase {
                    Phase::Setup { pw, pw2, use_pw, this_pc, error } => {
                        let phone = cfg!(target_os = "android") || std::env::var_os("RR_PHONE").is_some();
                        ui.label(RichText::new("Set up your vault").font(theme::semi(16.0)));
                        ui.label(
                            RichText::new(if phone {
                                "Passwords and keys you save stay on this phone, encrypted, in RemoteRust's private storage."
                            } else {
                                "Passwords and keys you save are encrypted on this PC. Choose how the vault unlocks."
                            })
                            .color(p.sub),
                        );
                        ui.add_space(8.0);
                        if Vault::os_protection_available() {
                            check(ui, this_pc, "Unlock automatically when I'm signed in to Windows");
                        }
                        check(ui, use_pw, "Also protect it with a master password");
                        if !Vault::os_protection_available() && !*use_pw {
                            ui.label(
                                RichText::new(if phone {
                                    "Without a password, only Android's app storage protects the vault."
                                } else {
                                    "Without a password, anyone using this computer account can read the vault."
                                })
                                .color(WARN)
                                .size(12.0),
                            );
                        }
                        if *use_pw {
                            ui.add(egui::TextEdit::singleline(pw).password(true).hint_text("Master password").desired_width(f32::INFINITY));
                            ui.add(egui::TextEdit::singleline(pw2).password(true).hint_text("Type it again").desired_width(f32::INFINITY));
                            ui.label(RichText::new("If you forget it, the saved passwords can't be recovered.").color(p.faint).size(12.0));
                        }
                        if let Some(e) = error {
                            ui.colored_label(BAD, e.as_str());
                        }
                        ui.add_space(8.0);
                        let create = if phone { phone_ui::big_button(ui, "Create vault", true) } else { primary_button(ui, "Create vault") };
                        if create.clicked() {
                            if *use_pw && pw.len() < 6 {
                                *error = Some("Use at least 6 characters.".into());
                            } else if *use_pw && pw != pw2 {
                                *error = Some("The two passwords don't match.".into());
                            } else {
                                let prot = Protection {
                                    password: if *use_pw { Some(Zeroizing::new(pw.clone())) } else { None },
                                    this_pc: *this_pc || !*use_pw,
                                };
                                match Vault::create(&vault_path, &Db::new(), prot) {
                                    Ok(v) => created = Some(v),
                                    Err(e) => *error = Some(format!("Couldn't create the vault: {e}")),
                                }
                            }
                        }
                    }
                    Phase::Locked { pw, error, this_pc, password, tried_auto } => {
                        if *this_pc && !*tried_auto {
                            *tried_auto = true;
                            match Vault::open_on_this_pc(&vault_path) {
                                Ok(r) => {
                                    unlocked = Some(r);
                                    return;
                                }
                                Err(e) => {
                                    if !*password {
                                        *error = Some(format!("Couldn't unlock on this PC: {e}"));
                                    }
                                }
                            }
                        }
                        ui.label(RichText::new("Unlock your vault").font(theme::semi(16.0)));
                        ui.add_space(6.0);
                        if *password {
                            let r = ui.add(egui::TextEdit::singleline(pw).password(true).hint_text("Master password").desired_width(f32::INFINITY));
                            if !r.has_focus() && pw.is_empty() {
                                r.request_focus();
                            }
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if let Some(e) = error {
                                ui.colored_label(BAD, e.as_str());
                            }
                            ui.add_space(6.0);
                            let phone = cfg!(target_os = "android") || std::env::var_os("RR_PHONE").is_some();
                            let unlock = if phone { phone_ui::big_button(ui, "Unlock", true) } else { primary_button(ui, "Unlock") };
                            if unlock.clicked() || enter {
                                match Vault::open_with_password(&vault_path, pw) {
                                    Ok(r) => unlocked = Some(r),
                                    Err(_) => *error = Some("That password didn't work.".into()),
                                }
                                pw.clear();
                            }
                        } else if let Some(e) = error {
                            ui.colored_label(BAD, e.as_str());
                        }
                        if *this_pc && soft_button(ui, "Unlock with this PC").clicked() {
                            match Vault::open_on_this_pc(&vault_path) {
                                Ok(r) => unlocked = Some(r),
                                Err(e) => *error = Some(format!("Couldn't unlock on this PC: {e}")),
                            }
                        }
                    }
                    Phase::Ready => {}
                });
            });
        });
        if let Some(v) = created {
            self.vault = Some(v);
            self.db = Db::new();
            self.phase = Phase::Ready;
            self.toast("Vault created. Add your first device.", GOOD);
        }
        if let Some((v, db)) = unlocked {
            self.vault = Some(v);
            self.db = db;
            self.phase = Phase::Ready;
            self.applied_theme = None;
        }
    }

    // ------------------------------------------------------------ tab bar

    fn ui_tab_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.pal();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some(l) = &self.logo {
                ui.add(egui::Image::new(l).fit_to_exact_size(vec2(24.0, 24.0)));
            }
            ui.add_space(4.0);
            let home_sel = self.active.is_none();
            let home = tab_chip(ui, &p, "Devices", None, home_sel, false).0;
            mark(ui.ctx(), "tab:devices", home.rect);
            if home.clicked() {
                self.active = None;
            }
            for i in 0..self.tabs.len() {
                let (title, color) = {
                    let t = &self.tabs[i];
                    let (kind, c) = match &t.kind {
                        TabKind::Ssh(s) => (
                            "SSH",
                            match s.status {
                                SshStatus::Connected(_) => GOOD,
                                SshStatus::Connecting(_) => WARN,
                                SshStatus::Closed(_) => BAD,
                            },
                        ),
                        TabKind::Files(f) => (
                            "Files",
                            match f.status {
                                SshStatus::Connected(_) => GOOD,
                                SshStatus::Connecting(_) => WARN,
                                SshStatus::Closed(_) => BAD,
                            },
                        ),
                        TabKind::Rdp(r) => (
                            "Desktop",
                            match r.session.state {
                                RdpState::Connected => GOOD,
                                RdpState::Connecting(_) | RdpState::Reconnecting(..) => WARN,
                                _ => BAD,
                            },
                        ),
                    };
                    (format!("{} · {kind}", t.title), c)
                };
                let (resp, close) = tab_chip(ui, &p, &title, Some(color), self.active == Some(i), true);
                mark(ui.ctx(), &format!("tab:{i}"), resp.rect);
                if close || resp.middle_clicked() {
                    actions.push(Action::CloseTab(i));
                } else if resp.clicked() {
                    self.active = Some(i);
                }
            }
        });
    }

    // ------------------------------------------------------------ sidebar

    fn ui_sidebar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.pal();
        let fav = self.db.devices.iter().filter(|d| d.favorite).count();
        let recent = self.db.devices.iter().filter(|d| d.last_used.is_some()).count();
        let all = self.db.devices.len();
        let mut item = |ui: &mut Ui, view: View, icon: &str, label: &str, count: Option<usize>| {
            let selected = self.view == view;
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
            mark(ui.ctx(), &format!("nav:{label}"), rect);
            if selected {
                ui.painter().rect_filled(rect, CornerRadius::same(8), ACCENT2.gamma_multiply(if p.dark { 0.35 } else { 0.18 }));
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(8), p.card_hover);
            }
            ui.painter().text(rect.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(14.0), if selected { p.text } else { p.sub });
            ui.painter().text(rect.left_center() + vec2(34.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), p.text);
            if let Some(c) = count {
                ui.painter().text(rect.right_center() - vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, c.to_string(), egui::FontId::proportional(12.0), p.faint);
            }
            if resp.clicked() {
                self.view = view;
            }
        };
        section_label(ui, &p, "Library");
        item(ui, View::All, icons::GRID, "All devices", Some(all));
        item(ui, View::Favorites, icons::STAR, "Favorites", Some(fav));
        item(ui, View::Recent, icons::CLOCK, "Recent", Some(recent));
        let groups = self.db.groups();
        if !groups.is_empty() {
            section_label(ui, &p, "Groups");
            for g in groups {
                let n = self.db.devices.iter().filter(|d| d.group == g).count();
                item(ui, View::Group(g.clone()), icons::FOLDER, &g, Some(n));
            }
        }
        section_label(ui, &p, "Tools");
        item(ui, View::Tailscale, icons::GLOBE, "Tailscale", None);
        let tcount: usize = self.db.devices.iter().map(|d| d.tunnels.len()).sum();
        item(ui, View::Tunnels, icons::PLUGS, "Port forwarding", Some(tcount));
        item(ui, View::Keys, icons::KEY, "SSH keys", Some(self.db.keys.len()));
        item(ui, View::Snippets, icons::CODE, "Snippets", Some(self.db.snippets.len()));
        section_label(ui, &p, "This PC");
        if CAN_HOST {
            item(ui, View::Share, icons::SHARE, "Share this PC", None);
            item(ui, View::Kvm, icons::KEYBOARD, "Keyboard & mouse", None);
        }
        item(ui, View::Settings, icons::GEAR, "Settings", None);
        item(ui, View::About, icons::INFO, "About", None);

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.label(RichText::new(format!("RemoteRust {}", env!("CARGO_PKG_VERSION"))).size(11.0).color(p.faint));
            if self.vault.as_ref().map(|v| v.methods_now().password).unwrap_or(false) && soft_button(ui, &format!("{}  Lock", icons::LOCK)).clicked() {
                self.save_now();
                self.phase = Phase::Locked { pw: String::new(), error: None, this_pc: false, password: true, tried_auto: true };
            }
            let _ = actions;
        });
    }

    // ------------------------------------------------------------ phone

    /// The bottom bar on phones: big touch targets with an icon over a short label.
    fn ui_phone_nav(&mut self, ui: &mut Ui) {
        let p = self.pal();
        let mut items: Vec<(&str, &str, u8)> = vec![(icons::GRID, "Devices", 0), (icons::GLOBE, "Connect", 1)];
        if CAN_HOST {
            items.push((icons::SHARE, "Share", 2));
        }
        items.push((icons::GEAR, "Settings", 3));
        items.push((icons::MORE, "More", 4));
        let w = ui.available_width() / items.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (icon, label, id) in items {
                let on = match id {
                    0 => matches!(self.view, View::All | View::Favorites | View::Recent | View::Group(_)),
                    2 => self.view == View::Share,
                    3 => self.view == View::Settings,
                    4 => matches!(self.view, View::More | View::Tailscale | View::Tunnels | View::Keys | View::Snippets | View::Kvm | View::About),
                    _ => self.connect_id.is_some(),
                };
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 50.0), Sense::click());
                let c = if on { ACCENT } else { p.sub };
                if on {
                    ui.painter().rect_filled(rect.shrink2(vec2(8.0, 2.0)), CornerRadius::same(12), ACCENT.gamma_multiply(0.12));
                }
                ui.painter().text(rect.center() - vec2(0.0, 9.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(20.0), c);
                ui.painter().text(rect.center() + vec2(0.0, 13.0), egui::Align2::CENTER_CENTER, label, theme::semi(11.0), c);
                if resp.clicked() {
                    match id {
                        0 => self.view = View::All,
                        1 => self.connect_id = Some(ConnectById::new("", "", "", Some(self.repaint.clone()))),
                        2 => self.view = View::Share,
                        3 => self.view = View::Settings,
                        _ => self.view = View::More,
                    }
                }
            }
        });
    }

    /// Phones: everything that isn't on the bottom bar, as one big list.
    fn ui_phone_more(&mut self, ui: &mut Ui, _actions: &mut Vec<Action>) {
        let p = self.pal();
        ui.label(RichText::new("More").font(theme::semi(24.0)));
        ui.add_space(8.0);
        let mut rows: Vec<(&str, &str, &str, View)> = vec![
            (icons::STAR, "Favorites", "Devices you starred", View::Favorites),
            (icons::CLOCK, "Recent", "Devices you used lately", View::Recent),
            (icons::GLOBE, "Tailscale", "Add devices from your tailnet", View::Tailscale),
            (icons::PLUGS, "Port forwarding", "Open a device's service here", View::Tunnels),
            (icons::KEY, "SSH keys", "Make and install keys", View::Keys),
            (icons::CODE, "Snippets", "Saved commands", View::Snippets),
        ];
        if CAN_HOST {
            rows.push((icons::KEYBOARD, "Keyboard & mouse", "One keyboard and mouse for two PCs", View::Kvm));
        }
        rows.push((icons::INFO, "About", "The story, the demo and the tour", View::About));
        for g in self.db.groups() {
            let _ = g;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (icon, title, sub, view) in rows {
                let r = card_frame(&p).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon).size(22.0).color(ACCENT));
                        ui.vertical(|ui| {
                            ui.label(RichText::new(title).font(theme::semi(15.0)));
                            ui.label(RichText::new(sub).size(12.5).color(p.sub));
                        });
                    });
                });
                if r.response.interact(Sense::click()).clicked() {
                    self.view = view;
                }
                ui.add_space(8.0);
            }
            let groups = self.db.groups();
            if !groups.is_empty() {
                section_label(ui, &p, "Groups");
                ui.horizontal_wrapped(|ui| {
                    for g in groups {
                        if soft_button(ui, &format!("{}  {g}", icons::FOLDER)).clicked() {
                            self.view = View::Group(g.clone());
                        }
                    }
                });
            }
        });
    }

    // ------------------------------------------------------------ home

    fn ui_home(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        match self.view.clone() {
            View::Tailscale => return self.ui_tailscale(ui, actions),
            View::Tunnels => return self.ui_tunnels(ui),
            View::Keys => return self.ui_keys(ui, actions),
            View::Snippets => return self.ui_snippets(ui),
            View::Share => return self.ui_share(ui),
            View::Kvm => return self.ui_kvm(ui),
            View::Settings => return self.ui_settings(ui),
            View::About => return self.ui_about(ui),
            _ => {}
        }
        let p = self.pal();
        let title = match &self.view {
            View::All => "All devices".to_string(),
            View::Favorites => "Favorites".into(),
            View::Recent => "Recent".into(),
            View::Group(g) => g.clone(),
            _ => String::new(),
        };
        if phone_layout(ui.ctx()) {
            // Phones: a big title, then search. New is the round button at the bottom right,
            // Connect by ID is on the bottom bar.
            ui.label(RichText::new(&title).font(theme::semi(28.0)).color(p.text));
            ui.add_space(2.0);
            if self.db.devices.len() > 3 || !self.search.is_empty() {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(format!("{}   Search", icons::SEARCH))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(14, 12)),
                );
            }
        } else {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&title).font(theme::semi(24.0)).color(p.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let nd = primary_button(ui, &format!("{}  New device", icons::PLUS));
                mark(ui.ctx(), "btn:new-device", nd.rect);
                let cb = soft_button(ui, &format!("{}  Connect by ID", icons::GLOBE))
                    .on_hover_text("Reach a PC that shares by ID through your relay, from any network");
                mark(ui.ctx(), "btn:connect-id", cb.rect);
                if cb.clicked() {
                    self.connect_id = Some(ConnectById::new("", "", "", Some(self.repaint.clone())));
                }
                if nd.clicked() {
                    let mut d = Device::default();
                    if let View::Group(g) = &self.view {
                        d.group = g.clone();
                    }
                    actions.push(Action::NewDevice(Some(d)));
                }
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(format!("{}   Search name, IP, tag   Ctrl+K", icons::SEARCH))
                        .desired_width(280.0)
                        .margin(Margin::symmetric(10, 6)),
                );
                if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
                    search.request_focus();
                }
            });
        });
        }
        ui.add_space(if phone_layout(ui.ctx()) { 8.0 } else { 14.0 });

        let mut list: Vec<&Device> = self
            .db
            .devices
            .iter()
            .filter(|d| match &self.view {
                View::Favorites => d.favorite,
                View::Recent => d.last_used.is_some(),
                View::Group(g) => &d.group == g,
                _ => true,
            })
            .filter(|d| d.matches(&self.search))
            .collect();
        match self.view {
            View::Recent => list.sort_by(|a, b| b.last_used.cmp(&a.last_used)),
            _ => list.sort_by(|a, b| b.favorite.cmp(&a.favorite).then(a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase()))),
        }

        if list.is_empty() {
            if phone_layout(ui.ctx()) {
                self.ui_phone_open_sessions(ui);
            }
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                if self.db.devices.is_empty() {
                    ui.label(RichText::new("No devices yet").font(theme::semi(18.0)));
                    ui.label(RichText::new("Add a PC, server or Raspberry Pi, or bring in everything from Tailscale.").color(p.sub));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() - 330.0).max(0.0) / 2.0);
                        if primary_button(ui, &format!("{}  Add a device", icons::PLUS)).clicked() {
                            actions.push(Action::NewDevice(None));
                        }
                        if soft_button(ui, "Import from Tailscale").clicked() {
                            self.view = View::Tailscale;
                        }
                    });
                } else {
                    ui.label(RichText::new("Nothing matches").font(theme::semi(16.0)));
                    ui.label(RichText::new("Try another name, address or tag.").color(p.sub));
                }
            });
            return;
        }

        let reach: Vec<(Uuid, Reach)> = list.iter().map(|d| (d.id, self.reach(&d.id))).collect();
        let list: Vec<Device> = list.into_iter().cloned().collect();
        if phone_layout(ui.ctx()) {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.ui_phone_open_sessions(ui);
                if !self.tabs.is_empty() {
                    section_label(ui, &p, "Devices");
                }
                for d in &list {
                    let r = reach.iter().find(|(id, _)| *id == d.id).map(|x| x.1).unwrap_or(Reach::Unknown);
                    Self::phone_device_row(ui, &p, d, r, actions);
                    ui.add_space(2.0);
                }
                // Room so the round button never covers the last device.
                ui.add_space(80.0);
            });
            self.phone_fab(ui, actions);
            return;
        }
        let ctx = ui.ctx().clone();
        let extras: Vec<CardExtras> = list
            .iter()
            .map(|d| CardExtras { picture: self.thumb_texture(&ctx, d), link: self.tailscale_link(d) })
            .collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let card_w = 320.0;
            let gap = 14.0;
            let cols = (((ui.available_width() + gap) / (card_w + gap)).floor() as usize).max(1);
            let w = (ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32;
            for row in list.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for d in row {
                        let r = reach.iter().find(|(id, _)| *id == d.id).map(|x| x.1).unwrap_or(Reach::Unknown);
                        let k = list.iter().position(|x| x.id == d.id).unwrap_or(0);
                        device_card(ui, &p, d, r, &extras[k], w, actions);
                    }
                });
                ui.add_space(gap);
            }
        });
    }

    fn ui_tailscale(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.pal();
        if self.ts.is_none() && self.ts_rx.is_none() {
            if self.demo {
                self.ts = Some(tailscale::parse(DEMO_TS).map_err(|e| e.to_string()));
            } else {
                self.start_tailscale_refresh();
            }
        }
        page_header(ui, "Tailscale", |ui| {
                if soft_button(ui, &format!("{}  Refresh", icons::REFRESH)).clicked() && self.ts_rx.is_none() {
                    self.start_tailscale_refresh();
                }
        });
        ui.label(RichText::new("Devices on your tailnet. Add one to save it with its Tailscale address; RemoteRust prefers that address when it's set.").color(p.sub));
        ui.add_space(12.0);
        match &self.ts {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading Tailscale…");
                });
            }
            Some(Err(e)) => {
                card_frame(&p).show(ui, |ui| {
                    ui.label(RichText::new(e.as_str()).color(p.sub));
                    ui.label(RichText::new("You can still add devices by their Tailscale IP (100.x.y.z) by hand.").color(p.faint));
                });
            }
            Some(Ok(snap)) => {
                if !snap.running {
                    ui.colored_label(WARN, "Tailscale isn't connected on this PC right now.");
                }
                let peers = snap.peers.clone();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for peer in peers {
                        let saved = self.db.devices.iter().any(|d| d.tailscale == peer.ip || (!peer.dns_name.is_empty() && d.tailscale == peer.dns_name));
                        card_frame(&p).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                os_badge(ui, DeviceOs::guess(&peer.os), 34.0);
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&peer.hostname).font(theme::semi(14.5)));
                                        if peer.is_self {
                                            pill(ui, "this PC", ACCENT2);
                                        }
                                        pill(ui, if peer.online { "online" } else { "offline" }, if peer.online { GOOD } else { p.faint });
                                    });
                                    ui.label(RichText::new(format!("{}  ·  {}  ·  {}", peer.ip, peer.os, peer.dns_name)).color(p.sub).size(12.5));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if saved {
                                        pill(ui, "saved", GOOD);
                                    } else if !peer.is_self && soft_button(ui, &format!("{}  Add", icons::PLUS)).clicked() {
                                        let os = DeviceOs::guess(&peer.os);
                                        let d = Device {
                                            name: peer.hostname.clone(),
                                            os,
                                            tailscale: peer.ip.clone(),
                                            address_pref: AddressPref::Tailscale,
                                            rdp_enabled: os.prefers_rdp(),
                                            ssh_enabled: !os.prefers_rdp(),
                                            group: "Tailscale".into(),
                                            ..Default::default()
                                        };
                                        actions.push(Action::NewDevice(Some(d)));
                                    }
                                    if soft_button(ui, "Copy IP").clicked() {
                                        actions.push(Action::Copy(peer.ip.clone()));
                                    }
                                });
                            });
                        });
                        ui.add_space(8.0);
                    }
                });
            }
        }
    }

    fn ui_keys(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.pal();
        page_header(ui, "SSH keys", |ui| {
                if primary_button(ui, &format!("{}  Make a new key", icons::SPARKLE)).clicked() {
                    self.key_gen = Some(KeyGen { name: String::new(), error: None });
                }
                if soft_button(ui, &format!("{}  Import key", icons::PLUS)).clicked() {
                    self.key_import = Some(KeyImport { name: String::new(), pem: String::new(), passphrase: String::new(), error: None });
                }
        });
        ui.label(RichText::new("Keys are stored inside the encrypted vault. Pick one in a device's SSH settings.").color(p.sub));
        ui.add_space(12.0);
        let mut remove = None;
        let mut install = None;
        for k in &self.db.keys {
            card_frame(&p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let phone = phone_layout(ui.ctx());
                let mut body = |ui: &mut Ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&k.name).font(theme::semi(14.5)));
                        let short: String = k.public_openssh.chars().take(70).collect();
                        ui.label(RichText::new(short).monospace().size(11.5).color(p.sub));
                        let used = self.db.devices.iter().filter(|d| d.ssh_key == Some(k.id)).count();
                        ui.label(RichText::new(format!("Used by {used} device(s) · added {}", ago(k.created))).size(11.5).color(p.faint));
                    });
                    let buttons = |ui: &mut Ui| {
                        if soft_button(ui, "Remove").clicked() {
                            remove = Some(k.id);
                        }
                        if soft_button(ui, "Copy public key").clicked() {
                            actions.push(Action::Copy(k.public_openssh.clone()));
                        }
                        if soft_button(ui, &format!("{}  Put on a device", icons::UPLOAD)).on_hover_text("Adds this key to the device's list of allowed keys, so it can sign in without a password.").clicked() {
                            install = Some(k.id);
                        }
                    };
                    if phone {
                        ui.horizontal_wrapped(buttons);
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), buttons);
                    }
                };
                if phone {
                    body(ui);
                } else {
                    ui.horizontal(body);
                }
            });
            ui.add_space(8.0);
        }
        if let Some(id) = remove {
            self.db.keys.retain(|k| k.id != id);
            for d in &mut self.db.devices {
                if d.ssh_key == Some(id) {
                    d.ssh_key = None;
                }
            }
            self.mark_dirty();
        }
        if let Some(k) = install {
            self.key_install = Some(KeyInstall { key: k, device: None, use_after: true, running: None, error: None });
        }
        if self.db.keys.is_empty() {
            ui.label(RichText::new("No keys yet. Make a new one, or paste an OpenSSH private key you already have.").color(p.faint));
        }
    }

    fn ui_snippets(&mut self, ui: &mut Ui) {
        let p = self.pal();
        page_header(ui, "Snippets", |ui| {
                if primary_button(ui, &format!("{}  New snippet", icons::PLUS)).clicked() {
                    self.snippet_edit = Some(Snippet { id: Uuid::new_v4(), name: String::new(), command: String::new() });
                }
        });
        ui.label(RichText::new("Commands you run often. Send one from the Snippets menu in any SSH tab.").color(p.sub));
        ui.add_space(12.0);
        let mut edit = None;
        let mut remove = None;
        for s in &self.db.snippets {
            card_frame(&p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&s.name).font(theme::semi(14.0)));
                        ui.label(RichText::new(&s.command).monospace().size(12.0).color(p.sub));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if soft_button(ui, "Delete").clicked() {
                            remove = Some(s.id);
                        }
                        if soft_button(ui, "Edit").clicked() {
                            edit = Some(s.clone());
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
        if let Some(s) = edit {
            self.snippet_edit = Some(s);
        }
        if let Some(id) = remove {
            self.db.snippets.retain(|s| s.id != id);
            self.mark_dirty();
        }
    }

    fn ui_settings(&mut self, ui: &mut Ui) {
        let p = self.pal();
        ui.label(RichText::new("Settings").font(theme::semi(24.0)));
        ui.add_space(10.0);
        let mut changed = false;
        let mut s_previews = self.db.settings.save_previews;
        let mut go_about = false;
        let mut show_tour = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut cols = Columns::new(ui, 0.55);
            {
            let ui = &mut cols.left;
            card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "Appearance");
                let s = &mut self.db.settings;
                field_row(ui, &p, "Theme", |ui| {
                    changed |= ui.selectable_value(&mut s.theme, ThemeChoice::Dark, "Dark").changed();
                    changed |= ui.selectable_value(&mut s.theme, ThemeChoice::Light, "Light").changed();
                });
                field_row(ui, &p, "Interface size", |ui| {
                    changed |= ui.add(egui::Slider::new(&mut s.ui_scale, 0.8..=1.6).step_by(0.05).show_value(true)).changed();
                });
                section_label(ui, &p, "Terminal");
                field_row(ui, &p, "Font size", |ui| {
                    changed |= ui.add(egui::Slider::new(&mut s.terminal_font_size, 10.0..=24.0).step_by(1.0)).changed();
                });
                field_row(ui, &p, "Scrollback lines", |ui| {
                    changed |= ui.add(egui::DragValue::new(&mut s.scrollback).range(500..=200_000).speed(100)).changed();
                });
                field_row(ui, &p, "Copy on select", |ui| {
                    changed |= check(ui, &mut s.copy_on_select, "Copy text as soon as I select it").changed();
                });
            });
            ui.add_space(14.0);
            card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let s = &mut self.db.settings;
                section_label(ui, &p, "Remote desktop");
                field_row(ui, &p, "System keys", |ui| {
                    changed |= check(ui, &mut s.grab_system_keys, "Send the Windows key, Alt+Tab, Ctrl+Esc and Alt+Space to the remote computer")
                        .on_hover_text("While a remote desktop tab has the keyboard. Ctrl+Alt+Del always stays with this PC; use the button in the bar.")
                        .changed();
                });
                section_label(ui, &p, "Behaviour");
                field_row(ui, &p, "Close tabs", |ui| {
                    changed |= check(ui, &mut s.confirm_close_tab, "Ask before closing a live session").changed();
                });
                field_row(ui, &p, "Status checks", |ui| {
                    changed |= check(ui, &mut s.status_checks, "Check every 20 s whether devices answer").changed();
                });
                field_row(ui, &p, "Downloads", |ui| {
                    let hint = s.downloads().display().to_string();
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut s.download_dir)
                            .hint_text(hint)
                            .desired_width(320.0),
                    );
                    changed |= r.on_hover_text("Where the file browser saves downloads. Leave empty for your Downloads folder.").changed();
                });
                field_row(ui, &p, "Auto-lock", |ui| {
                    changed |= ui
                        .add(egui::DragValue::new(&mut s.auto_lock_minutes).range(0..=240).suffix(" min"))
                        .on_hover_text("0 = never. Only works when the vault has a master password.")
                        .changed();
                });
            });
            }
            {
            let ui = cols.right();
            self.ui_relay_settings(ui, &p, &mut changed);
            ui.add_space(14.0);
            card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "Vault");
                if self.demo {
                    ui.label(RichText::new("Demo mode: nothing is saved.").color(p.sub));
                } else if let Some(v) = &self.vault {
                    let m = v.methods_now();
                    ui.label(format!(
                        "Unlocks with: {}{}{}",
                        if m.password { "master password" } else { "" },
                        if m.password && m.this_pc { " or " } else { "" },
                        if m.this_pc {
                            if Vault::os_protection_available() { "your Windows sign-in" } else { "this computer account (not encrypted with a password)" }
                        } else {
                            ""
                        }
                    ));
                    ui.label(RichText::new(format!("File: {}", self.vault_path.display())).size(11.5).color(p.faint));
                    if self.change_pw.is_none() && soft_button(ui, if m.password { "Change master password" } else { "Add a master password" }).clicked() {
                        self.change_pw = Some((String::new(), String::new(), None));
                    }
                }
                let mut done: Option<Result<String, String>> = None;
                if let Some((a, b, err)) = &mut self.change_pw {
                    ui.add(egui::TextEdit::singleline(a).password(true).hint_text("New master password"));
                    ui.add(egui::TextEdit::singleline(b).password(true).hint_text("Type it again"));
                    if let Some(e) = err {
                        ui.colored_label(BAD, e.as_str());
                    }
                    ui.horizontal(|ui| {
                        if primary_button(ui, "Save password").clicked() {
                            if a.len() < 6 {
                                *err = Some("Use at least 6 characters.".into());
                            } else if a != b {
                                *err = Some("The two passwords don't match.".into());
                            } else if let Some(v) = &mut self.vault {
                                let this_pc = v.methods_now().this_pc;
                                done = Some(
                                    v.set_protection(Protection { password: Some(Zeroizing::new(a.clone())), this_pc })
                                        .map(|_| "Master password saved.".to_string())
                                        .map_err(|e| e.to_string()),
                                );
                            }
                        }
                        if soft_button(ui, "Cancel").clicked() {
                            done = Some(Ok(String::new()));
                        }
                    });
                }
                if let Some(r) = done {
                    self.change_pw = None;
                    match r {
                        Ok(m) if !m.is_empty() => self.toast(m, GOOD),
                        Ok(_) => {}
                        Err(e) => self.toast(format!("Couldn't change it: {e}"), BAD),
                    }
                }
            });
            ui.add_space(14.0);
            card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "Device cards");
                field_row(ui, &p, "Previews", |ui| {
                    changed |= check(ui, &mut s_previews, "Keep a small picture of each desktop and the last terminal lines").changed();
                });
                ui.label(RichText::new("They're stored inside the encrypted vault and shown on the device cards. Clear one from the card's menu.").color(p.faint).size(12.0));
                ui.add_space(6.0);
                section_label(ui, &p, "About");
                ui.label(format!("RemoteRust {} · written in Rust · every feature free", env!("CARGO_PKG_VERSION")));
                ui.horizontal(|ui| {
                    if soft_button(ui, "About RemoteRust").clicked() {
                        go_about = true;
                    }
                    if soft_button(ui, &format!("{}  Watch the demo", icons::PLAY)).clicked() {
                        show_tour = true;
                    }
                });
                ui.label(RichText::new(format!("Data folder: {}", self.data_dir.display())).color(p.faint).size(11.5));
            });
            ui.add_space(14.0);
            card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "Keyboard shortcuts");
                for (keys, what) in [
                    ("Ctrl+K", "Search devices"),
                    ("Ctrl+Alt+Enter", "Full screen in a remote desktop"),
                    ("Ctrl+C / Ctrl+V", "Copy and paste in a terminal"),
                    ("F2", "Rename in the file browser"),
                    ("Double-click a card", "Connect the usual way"),
                    ("Drag and drop", "Upload files in the file browser"),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        Frame::new().fill(p.field).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(8, 3)).show(ui, |ui| {
                            ui.label(RichText::new(keys).monospace().size(12.0));
                        });
                        ui.add(egui::Label::new(RichText::new(what).size(13.0).color(p.sub)).wrap());
                    });
                }
            });
            }
            cols.finish(ui);
        });
        if s_previews != self.db.settings.save_previews {
            self.db.settings.save_previews = s_previews;
        }
        if go_about {
            self.view = View::About;
        }
        if show_tour {
            if self.share.is_some() {
                self.toast("Stop sharing first, then watch the demo", WARN);
            } else {
                self.start_showcase(ui.ctx());
            }
        }
        if changed {
            self.mark_dirty();
        }
    }

    // ------------------------------------------------------------ sessions view

    fn ui_session(&mut self, ui: &mut Ui, i: usize, actions: &mut Vec<Action>) {
        if phone_layout(ui.ctx()) {
            return self.ui_phone_session(ui, i, actions);
        }
        let p = self.pal();
        let font = self.db.settings.terminal_font_size;
        let copy_on_select = self.db.settings.copy_on_select;
        let grab_keys = self.db.settings.grab_system_keys;
        let dark = p.dark;
        let snippets = self.db.snippets.clone();
        let fullscreen = self.fullscreen;
        let mut toggle_fs = false;
        let mut set_auto_sudo: Option<(Uuid, bool)> = None;
        let mut broadcast = self.broadcast;
        let mut to_others: Option<Vec<u8>> = None;
        let live_terms = self
            .tabs
            .iter()
            .filter(|t| matches!(&t.kind, TabKind::Ssh(s) if matches!(s.status, SshStatus::Connected(_))))
            .count();
        let downloads = self.db.settings.downloads();
        let Some(tab) = self.tabs.get_mut(i) else { return };
        let title = tab.title.clone();
        match &mut tab.kind {
            TabKind::Ssh(s) => {
                egui::Panel::top("ssh-bar")
                    .exact_size(40.0)
                    .frame(Frame::new().fill(p.window).inner_margin(Margin::symmetric(14, 6)))
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (txt, c) = match &s.status {
                                SshStatus::Connected(a) => (format!("Connected · {a}"), GOOD),
                                SshStatus::Connecting(m) => (m.clone(), WARN),
                                SshStatus::Closed(_) => ("Disconnected".to_string(), BAD),
                            };
                            pill(ui, &txt, c);
                            let mut auto = s.auto_sudo;
                            if check(ui, &mut auto, "Auto sudo")
                                .on_hover_text("When a command asks for the sudo (or su) password, RemoteRust types the saved one once. If it's refused, it stops and lets you type.")
                                .changed()
                            {
                                s.auto_sudo = auto;
                                let _ = s.handle.tx.send(SshCmd::SetAutoSudo(auto));
                                set_auto_sudo = Some((s.device, auto));
                            }
                            ui.menu_button(format!("{}  Snippets {}", icons::CODE, icons::CARET_DOWN), |ui| {
                                if snippets.is_empty() {
                                    ui.label("No snippets yet");
                                }
                                for sn in &snippets {
                                    if ui.button(&sn.name).on_hover_text(&sn.command).clicked() {
                                        let mut bytes = sn.command.clone().into_bytes();
                                        bytes.push(b'\r');
                                        if broadcast {
                                            to_others = Some(bytes.clone());
                                        }
                                        let _ = s.handle.tx.send(SshCmd::Data(bytes));
                                        ui.close();
                                    }
                                }
                            });
                            let label = if broadcast {
                                RichText::new(format!("{}  Typing in {live_terms} terminals", icons::BROADCAST)).color(Color32::WHITE)
                            } else {
                                RichText::new(format!("{}  Type in all", icons::BROADCAST))
                            };
                            let mut b = egui::Button::new(label).corner_radius(CornerRadius::same(8));
                            if broadcast {
                                b = b.fill(WARN);
                            }
                            if ui
                                .add(b)
                                .on_hover_text("Send what you type here to every connected terminal at once. Handy for updating several machines. Click again to stop.")
                                .clicked()
                            {
                                broadcast = !broadcast;
                            }
                            let fb = soft_button(ui, &format!("{}  Files", icons::FOLDER));
                            mark(ui.ctx(), "term:files", fb.rect);
                            if fb.on_hover_text("Browse and transfer files on this device").clicked() {
                                actions.push(Action::OpenFiles(s.device));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if soft_button(ui, "Close").clicked() {
                                    actions.push(Action::CloseTab(i));
                                }
                                if soft_button(ui, "Reconnect").clicked() {
                                    actions.push(Action::Reconnect(i));
                                }
                            });
                        });
                    });
                egui::CentralPanel::default().frame(Frame::new().fill(theme::terminal_palette(dark).bg)).show(ui, |ui| {
                    let out = s.term.ui(ui, font, dark, copy_on_select);
                    if !out.input.is_empty() && matches!(s.status, SshStatus::Connected(_)) {
                        if broadcast {
                            to_others = Some(out.input.clone());
                        }
                        let _ = s.handle.tx.send(SshCmd::Data(out.input));
                    }
                    if let Some((c, r)) = out.resized.or(if s.sent_size == (0, 0) { Some((s.term.cols, s.term.rows)) } else { None }) {
                        if (c, r) != s.sent_size {
                            let _ = s.handle.tx.send(SshCmd::Resize(c, r));
                            s.sent_size = (c, r);
                        }
                    }
                    if let Some(t) = out.copied {
                        ui.ctx().copy_text(t);
                    }
                });
            }
            TabKind::Files(f) => files_ui(ui, &p, f, i, &downloads, actions),
            TabKind::Rdp(r) => {
                r.session.grab_keys = grab_keys;
                if !fullscreen {
                    egui::Panel::top("rdp-bar")
                        .exact_size(40.0)
                        .frame(Frame::new().fill(p.window).inner_margin(Margin::symmetric(14, 6)))
                        .show_separator_line(false)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (txt, c) = match &r.session.state {
                                    RdpState::Connected => (format!("Connected · {}", r.session.address.clone().unwrap_or_default()), GOOD),
                                    RdpState::Connecting(m) => (m.clone(), WARN),
                                    RdpState::Reconnecting(a, m) => (format!("Reconnecting {a}/{m}"), WARN),
                                    RdpState::Failed(_) => ("Couldn't connect".to_string(), BAD),
                                    RdpState::Closed(_) => ("Disconnected".to_string(), BAD),
                                };
                                pill(ui, &txt, c);
                                if soft_button(ui, "Ctrl+Alt+Del").clicked() {
                                    r.session.send_ctrl_alt_del();
                                }
                                let mut fit = r.session.scaling == RdpScaling::FitToWindow;
                                if check(ui, &mut fit, "Match window size").on_hover_text("Ask the remote desktop to change its resolution to fit this window.").changed() {
                                    r.session.scaling = if fit { RdpScaling::FitToWindow } else { RdpScaling::ScalePicture };
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if soft_button(ui, "Close").clicked() {
                                        actions.push(Action::CloseTab(i));
                                    }
                                    if soft_button(ui, "Reconnect").clicked() {
                                        actions.push(Action::Reconnect(i));
                                    }
                                    if soft_button(ui, &format!("{}  Full screen", icons::FULLSCREEN)).on_hover_text("Ctrl+Alt+Enter toggles full screen").clicked() {
                                        toggle_fs = true;
                                    }
                                });
                            });
                        });
                }
                egui::CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ui, |ui| {
                    r.session.ui(ui);
                    if fullscreen {
                        // A small bar at the top edge to leave full screen.
                        let top = ui.max_rect();
                        let hover = ui.input(|inp| inp.pointer.hover_pos()).map(|h| h.y < top.top() + 6.0).unwrap_or(false);
                        let id = ui.id().with("fs-reveal");
                        let shown = ui.ctx().animate_bool(id, hover || ui.ctx().memory(|m| m.data.get_temp::<bool>(id).unwrap_or(false)));
                        if shown > 0.01 {
                            let w = 340.0;
                            let rect = egui::Rect::from_min_size(pos2(top.center().x - w / 2.0, top.top() - 44.0 + 52.0 * shown), vec2(w, 40.0));
                            let resp = egui::Area::new(ui.id().with("fs-bar")).fixed_pos(rect.min).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
                                Frame::new().fill(p.card).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(10, 6)).stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&title).font(theme::semi(13.0)));
                                        if soft_button(ui, "Ctrl+Alt+Del").clicked() {
                                            r.session.send_ctrl_alt_del();
                                        }
                                        if soft_button(ui, "Exit full screen").clicked() {
                                            toggle_fs = true;
                                        }
                                    });
                                })
                            });
                            let keep = resp.response.contains_pointer() || hover;
                            ui.ctx().memory_mut(|m| m.data.insert_temp(id, keep));
                        }
                    }
                });
            }
        }
        if ui.input(|inp| inp.modifiers.ctrl && inp.modifiers.alt && inp.key_pressed(egui::Key::Enter)) {
            toggle_fs = true;
        }
        if toggle_fs {
            self.fullscreen = !self.fullscreen;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if let Some((id, v)) = set_auto_sudo {
            if let Some(d) = self.db.device_mut(id) {
                d.auto_sudo = v;
            }
            self.mark_dirty();
        }
        if broadcast != self.broadcast {
            self.broadcast = broadcast;
            self.toast(
                if broadcast { "Typing now goes to every connected terminal" } else { "Typing goes to this terminal only" },
                if broadcast { WARN } else { GOOD },
            );
        }
        if let Some(bytes) = to_others {
            for (j, t) in self.tabs.iter().enumerate() {
                if j == i {
                    continue;
                }
                if let TabKind::Ssh(o) = &t.kind {
                    if matches!(o.status, SshStatus::Connected(_)) {
                        let _ = o.handle.tx.send(SshCmd::Data(bytes.clone()));
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ dialogs

    fn ui_editor(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let keys: Vec<(Uuid, String)> = self.db.keys.iter().map(|k| (k.id, k.name.clone())).collect();
        let groups = self.db.groups();
        let phone = phone_layout(ctx);
        let [_, safe_top, _, safe_bottom] = self.covered_points(ctx);
        let Some(ed) = &mut self.editor else { return };
        let mut save = false;
        let mut cancel = false;
        let screen = ctx.content_rect();
        let modal = egui::Modal::new(egui::Id::new("editor"))
            .backdrop_color(if phone { p.window } else { Color32::from_black_alpha(if p.dark { 185 } else { 120 }) })
            .frame(if phone {
                // Phones: a full screen page, not a floating box.
                Frame::new().fill(p.window).inner_margin(Margin { left: 16, right: 16, top: (safe_top + 8.0) as i8, bottom: (safe_bottom + 8.0).min(120.0) as i8 })
            } else {
                Frame::new().fill(p.card).corner_radius(CornerRadius::same(16)).inner_margin(Margin::same(20)).stroke(Stroke::new(1.0, p.line))
            })
            .show(ctx, |ui| {
                if phone {
                    ui.set_width(screen.width() - 32.0);
                    ui.set_height(screen.height() - safe_top - 16.0 - (safe_bottom + 8.0).min(120.0));
                    let ok = !(ed.device.host.trim().is_empty() && ed.device.tailscale.trim().is_empty()) || crate::relay::clean_id(&ed.device.relay_id).is_some();
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(icons::X).size(22.0)).frame(false).min_size(vec2(44.0, 44.0))).clicked() {
                            cancel = true;
                        }
                        ui.label(RichText::new(if ed.is_new { "New device" } else { "Edit device" }).font(theme::semi(19.0)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let sb = ui.add_enabled(ok, egui::Button::new(RichText::new("Save").color(Color32::WHITE).font(theme::semi(15.0))).fill(ACCENT).corner_radius(CornerRadius::same(12)).min_size(vec2(84.0, 42.0)));
                            mark(ui.ctx(), "ed:save", sb.rect);
                            if sb.clicked() {
                                save = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::horizontal().id_salt("ed-tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (t, label) in [(EditorTab::Basics, "Basics"), (EditorTab::Ssh, "Terminal (SSH)"), (EditorTab::Desktop, "Remote desktop"), (EditorTab::Notes, "Notes")] {
                                let on = ed.tab == t;
                                let b = egui::Button::new(RichText::new(label).font(theme::semi(14.0)).color(if on { Color32::WHITE } else { p.text }))
                                    .fill(if on { ACCENT2 } else { p.field })
                                    .corner_radius(CornerRadius::same(20))
                                    .min_size(vec2(0.0, 40.0));
                                if ui.add(b).clicked() {
                                    ed.tab = t;
                                }
                            }
                        });
                    });
                    if matches!(ed.tab, EditorTab::Ssh | EditorTab::Desktop) {
                        check(ui, &mut ed.show_pw, "Show passwords");
                    }
                    if !ok {
                        ui.label(RichText::new("Add an address (or an ID) to save.").size(13.0).color(p.faint));
                    }
                    ui.separator();
                } else {
                ui.set_width(fit_width(ui, 560.0));
                ui.horizontal(|ui| {
                    os_badge(ui, ed.device.os, 40.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(if ed.is_new { "New device" } else { "Edit device" }).font(theme::semi(18.0)));
                        ui.label(RichText::new(if ed.device.name.is_empty() { "Give it a name you'll recognise".to_string() } else { ed.device.name.clone() }).color(p.sub));
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (t, label) in [(EditorTab::Basics, "Basics"), (EditorTab::Ssh, "SSH & sudo"), (EditorTab::Desktop, "Remote desktop"), (EditorTab::Notes, "Notes")] {
                        let r = ui.selectable_value(&mut ed.tab, t, label);
                        mark(ui.ctx(), &format!("ed:tab:{label}"), r.rect);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.toggle_value(&mut ed.show_pw, format!("{}  Show passwords", icons::EYE));
                    });
                });
                ui.separator();
                }
                let d = &mut ed.device;
                let max_h = if phone { ui.available_height() } else { 420.0 };
                egui::ScrollArea::vertical().max_height(max_h).auto_shrink([!phone, !phone]).show(ui, |ui| {
                    // Leave room for the scroll bar so fields never run under it.
                    ui.set_max_width(ui.available_width() - 16.0);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    match ed.tab {
                        EditorTab::Basics => {
                            field_row(ui, &p, "Name", |ui| {
                                let r = ui.add(egui::TextEdit::singleline(&mut d.name).hint_text("Living-room PC").desired_width(f32::INFINITY));
                                mark(ui.ctx(), "ed:name", r.rect);
                            });
                            field_row(ui, &p, "Type", |ui| {
                                egui::ComboBox::from_id_salt("os").selected_text(d.os.label()).width(200.0).show_ui(ui, |ui| {
                                    for os in DeviceOs::ALL {
                                        ui.selectable_value(&mut d.os, os, os.label());
                                    }
                                });
                            });
                            field_row(ui, &p, "Group", |ui| {
                                ui.add(egui::TextEdit::singleline(&mut d.group).hint_text("Home, Servers…").desired_width(200.0));
                                egui::ComboBox::from_id_salt("grp").selected_text("Pick").width(80.0).show_ui(ui, |ui| {
                                    for g in &groups {
                                        if ui.selectable_label(&d.group == g, g).clicked() {
                                            d.group = g.clone();
                                        }
                                    }
                                });
                            });
                            let mut tags = d.tags.join(", ");
                            field_row(ui, &p, "Tags", |ui| {
                                if ui.add(egui::TextEdit::singleline(&mut tags).hint_text("pi, lab, xrdp").desired_width(f32::INFINITY)).changed() {
                                    d.tags = tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
                                }
                            });
                            field_row(ui, &p, "Favorite", |ui| {
                                check(ui, &mut d.favorite, "Show at the top");
                            });
                            section_label(ui, &p, "Addresses");
                            field_row(ui, &p, "IP or host name", |ui| {
                                let r = ui.add(egui::TextEdit::singleline(&mut d.host).hint_text("192.168.50.12 or pi.local").desired_width(f32::INFINITY));
                                mark(ui.ctx(), "ed:host", r.rect);
                            });
                            field_row(ui, &p, "Tailscale address", |ui| {
                                ui.add(egui::TextEdit::singleline(&mut d.tailscale).hint_text("100.x.y.z or name.tailnet.ts.net").desired_width(f32::INFINITY));
                            });
                            field_row(ui, &p, "Connect using", |ui| {
                                ui.selectable_value(&mut d.address_pref, AddressPref::Auto, "Automatic");
                                ui.selectable_value(&mut d.address_pref, AddressPref::Tailscale, "Tailscale first");
                                ui.selectable_value(&mut d.address_pref, AddressPref::Host, "IP first");
                            });
                            ui.label(RichText::new("RemoteRust tries the first address, then the other if it doesn't answer.").size(12.0).color(p.faint));
                        }
                        EditorTab::Ssh => {
                            field_row(ui, &p, "SSH", |ui| {
                                check(ui, &mut d.ssh_enabled, "Use SSH for this device");
                            });
                            field_row(ui, &p, "Port", |ui| {
                                ui.add(egui::DragValue::new(&mut d.ssh_port).range(1..=65535));
                            });
                            field_row(ui, &p, "User name", |ui| {
                                let r = ui.add(egui::TextEdit::singleline(&mut d.username).hint_text("pi").desired_width(f32::INFINITY));
                                mark(ui.ctx(), "ed:user", r.rect);
                            });
                            field_row(ui, &p, "Password", |ui| {
                                secret_field(ui, &mut d.password, ed.show_pw, "Login password");
                            });
                            field_row(ui, &p, "Key", |ui| {
                                let current = d.ssh_key.and_then(|id| keys.iter().find(|k| k.0 == id)).map(|k| k.1.clone()).unwrap_or_else(|| "None (use the password)".into());
                                egui::ComboBox::from_id_salt("key").selected_text(current).width(260.0).show_ui(ui, |ui| {
                                    ui.selectable_value(&mut d.ssh_key, None, "None (use the password)");
                                    for (id, name) in &keys {
                                        ui.selectable_value(&mut d.ssh_key, Some(*id), name);
                                    }
                                });
                            });
                            section_label(ui, &p, "sudo and root");
                            field_row(ui, &p, "Auto sudo", |ui| {
                                let r = check(ui, &mut d.auto_sudo, "Type the sudo password for me when asked");
                                mark(ui.ctx(), "ed:autosudo", r.rect);
                            });
                            ui.label(
                                RichText::new("When a command prints a sudo or su password prompt, RemoteRust types the saved password once. If it's refused, it stops and you type it yourself. You can switch this per tab.")
                                    .size(12.0)
                                    .color(p.faint),
                            );
                            field_row(ui, &p, "sudo password", |ui| {
                                secret_field(ui, &mut d.sudo_password, ed.show_pw, "Leave empty to use the login password");
                            });
                            field_row(ui, &p, "root password", |ui| {
                                secret_field(ui, &mut d.root_password, ed.show_pw, "Used for su");
                            });
                            field_row(ui, &p, "Open as root", |ui| {
                                check(ui, &mut d.open_as_root, "Run sudo -i when the session opens");
                            });
                            field_row(ui, &p, "Startup command", |ui| {
                                ui.add(egui::TextEdit::singleline(&mut d.startup_command).hint_text("htop, cd /srv …").desired_width(f32::INFINITY));
                            });
                            field_row(ui, &p, "Keep alive", |ui| {
                                check(ui, &mut d.keepalive, "Send a heartbeat so idle sessions stay open");
                            });
                        }
                        EditorTab::Desktop => {
                            field_row(ui, &p, "Remote desktop", |ui| {
                                check(ui, &mut d.rdp_enabled, "Use RDP for this device");
                            });
                            field_row(ui, &p, "Port", |ui| {
                                ui.add(egui::DragValue::new(&mut d.rdp_port).range(1..=65535));
                                ui.label(RichText::new("3389 is the usual one").color(p.faint).size(12.0));
                            });
                            field_row(ui, &p, "Connect by ID", |ui| {
                                ui.add(egui::TextEdit::singleline(&mut d.relay_id).hint_text("Empty: connect by address").desired_width(160.0));
                                ui.label(RichText::new("A RemoteRust ID, through your relay").color(p.faint).size(12.0));
                            });
                            field_row(ui, &p, "User name", |ui| {
                                ui.add(egui::TextEdit::singleline(&mut d.rdp_username).hint_text("Same as SSH if empty").desired_width(f32::INFINITY));
                            });
                            field_row(ui, &p, "Password", |ui| {
                                secret_field(ui, &mut d.rdp_password, ed.show_pw, "Same as SSH if empty");
                            });
                            field_row(ui, &p, "Domain", |ui| {
                                ui.add(egui::TextEdit::singleline(&mut d.rdp_domain).hint_text("Usually empty").desired_width(f32::INFINITY));
                            });
                            field_row(ui, &p, "Resolution", |ui| {
                                ui.selectable_value(&mut d.rdp_scaling, RdpScaling::FitToWindow, "Match the window");
                                ui.selectable_value(&mut d.rdp_scaling, RdpScaling::ScalePicture, "Fixed size");
                            });
                            field_row(ui, &p, "Start size", |ui| {
                                ui.add(egui::DragValue::new(&mut d.rdp_width).range(640..=7680));
                                ui.label("×");
                                ui.add(egui::DragValue::new(&mut d.rdp_height).range(480..=4320));
                            });
                            field_row(ui, &p, "Clipboard", |ui| {
                                check(ui, &mut d.rdp_clipboard, "Share copy and paste");
                            });
                            field_row(ui, &p, "Speed", |ui| {
                                for sp in [RdpSpeed::Best, RdpSpeed::Balanced, RdpSpeed::Fastest] {
                                    ui.selectable_value(&mut d.rdp_speed, sp, sp.label());
                                }
                            });
                            ui.label(
                                RichText::new("Balanced compresses the picture and turns off the wallpaper and window animations, which helps a lot over Tailscale. Fastest also uses fewer colours, for slow or relayed links.")
                                    .size(12.0)
                                    .color(p.faint),
                            );
                            ui.label(RichText::new("Works with Windows Remote Desktop and with xrdp on Linux and Raspberry Pi.").size(12.0).color(p.faint));
                        }
                        EditorTab::Notes => {
                            ui.add(egui::TextEdit::multiline(&mut d.notes).desired_rows(10).desired_width(f32::INFINITY).hint_text("Anything you want to remember about this device"));
                        }
                    }
                });
                if phone {
                    return;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if d.name.trim().is_empty() && d.host.trim().is_empty() && d.tailscale.trim().is_empty() {
                        ui.label(RichText::new("Add a name and an address.").color(p.faint));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = !(d.host.trim().is_empty() && d.tailscale.trim().is_empty()) || crate::relay::clean_id(&d.relay_id).is_some();
                        let sb = ui.add_enabled(ok, egui::Button::new(RichText::new("Save").color(Color32::WHITE).font(theme::semi(13.5))).fill(ACCENT).corner_radius(CornerRadius::same(9)).min_size(vec2(90.0, 32.0)));
                        mark(ui.ctx(), "ed:save", sb.rect);
                        if sb.clicked() {
                            save = true;
                        }
                        if soft_button(ui, "Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        if modal.should_close() {
            cancel = true;
        }
        if save {
            let mut d = self.editor.take().unwrap().device;
            d.relay_id = crate::relay::clean_id(&d.relay_id).unwrap_or_default();
            let mut cut_port = None;
            for field in [&mut d.host, &mut d.tailscale] {
                let (clean, port) = clean_address(field);
                cut_port = cut_port.or(port);
                *field = clean;
            }
            if let Some(port) = cut_port {
                self.toast(format!("Port {port} was taken out of the address. Set it on the SSH or Remote desktop tab if you need it."), WARN);
            }
            if d.name.trim().is_empty() {
                d.name = if d.tailscale.is_empty() { d.host.clone() } else { d.tailscale.clone() };
            }
            let name = d.display_name();
            self.db.upsert_device(d);
            self.save_now();
            self.toast(format!("Saved {name}"), GOOD);
        } else if cancel {
            self.editor = None;
        }
    }

    fn ui_confirmations(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        if let Some(id) = self.confirm_delete {
            let name = self.db.device(id).map(|d| d.display_name()).unwrap_or_default();
            let mut close = false;
            let m = dialog("confirm-delete", &p).show(ctx, |ui| {
                ui.set_width(fit_width(ui, 360.0));
                ui.label(RichText::new(format!("Delete {name}?")).font(theme::semi(16.0)));
                ui.label(RichText::new("Its saved passwords go too. This can't be undone.").color(p.sub));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Delete").color(Color32::WHITE)).fill(BAD)).clicked() {
                        self.db.devices.retain(|d| d.id != id);
                        self.save_now();
                        close = true;
                    }
                    if soft_button(ui, "Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if close || m.should_close() {
                self.confirm_delete = None;
            }
        }
        if let Some(i) = self.confirm_close {
            let name = self.tabs.get(i).map(|t| t.title.clone()).unwrap_or_default();
            let mut result = None;
            let m = dialog("confirm-close", &p).show(ctx, |ui| {
                ui.set_width(fit_width(ui, 360.0));
                ui.label(RichText::new(format!("Disconnect from {name}?")).font(theme::semi(16.0)));
                ui.label(RichText::new("The session is still open.").color(p.sub));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Disconnect").clicked() {
                        result = Some(true);
                    }
                    if soft_button(ui, "Keep it open").clicked() {
                        result = Some(false);
                    }
                });
            });
            if m.should_close() && result.is_none() {
                result = Some(false);
            }
            if let Some(r) = result {
                self.confirm_close = None;
                if r {
                    self.close_tab(i);
                }
            }
        }
    }

    /// The first SSH-based session waiting for a host key answer: its title and its prompt slot.
    fn waiting_prompt(&mut self) -> Option<(String, &mut Option<HostKeyPrompt>)> {
        for t in self.tabs.iter_mut() {
            let slot = match &mut t.kind {
                TabKind::Ssh(s) => &mut s.prompt,
                TabKind::Files(f) => &mut f.prompt,
                TabKind::Rdp(_) => continue,
            };
            if slot.is_some() {
                return Some((t.title.clone(), slot));
            }
        }
        let names: std::collections::HashMap<Uuid, String> = self.db.devices.iter().map(|d| (d.id, d.display_name())).collect();
        for (dev, c) in self.tunnels.iter_mut() {
            if c.prompt.is_some() {
                return Some((names.get(dev).cloned().unwrap_or_default(), &mut c.prompt));
            }
        }
        if let Some(ki) = &mut self.key_install {
            let title = ki.device.and_then(|d| names.get(&d).cloned()).unwrap_or_default();
            if let Some(job) = &mut ki.running {
                if job.prompt.is_some() {
                    return Some((title, &mut job.prompt));
                }
            }
        }
        None
    }

    fn ui_host_key_prompt(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some((title, slot)) = self.waiting_prompt() else { return };
        let Some(prompt) = slot.as_mut() else { return };
        let mut answer = None;
        dialog("hostkey", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 460.0));
            if prompt.changed {
                ui.label(RichText::new(format!("{}  {title}'s identity changed", icons::WARNING)).font(theme::semi(17.0)).color(BAD));
                ui.label("The key this server presents is different from the one you trusted before. That happens after a reinstall, but it can also mean someone is in the middle. Only continue if you expected it.");
            } else {
                ui.label(RichText::new(format!("First connection to {title}")).font(theme::semi(17.0)));
                ui.label(RichText::new("Check that this fingerprint matches the server's (run ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub on it). RemoteRust will remember it.").color(p.sub));
            }
            ui.add_space(6.0);
            card_frame(&p).show(ui, |ui| {
                ui.label(RichText::new(format!("{}  ·  {}", prompt.endpoint, prompt.algorithm)).color(p.sub).size(12.0));
                ui.label(RichText::new(&prompt.fingerprint).monospace().size(12.5));
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary_button(ui, if prompt.changed { "Trust the new key" } else { "Trust and connect" }).clicked() {
                    answer = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(a) = answer {
            if let Some(r) = prompt.reply.take() {
                let _ = r.send(a);
            }
            *slot = None;
        }
    }

    // ------------------------------------------------------------ port forwarding

    fn ui_tunnels(&mut self, ui: &mut Ui) {
        let p = self.pal();
        page_header(ui, "Port forwarding", |ui| {
                if primary_button(ui, &format!("{}  New tunnel", icons::PLUS)).clicked() {
                    if let Some(d) = self.db.devices.iter().find(|d| d.ssh_enabled) {
                        self.tunnel_edit = Some(TunnelEdit { device: d.id, tunnel: Tunnel::default(), is_new: true });
                    } else {
                        self.toast("Add a device with SSH first.", WARN);
                    }
                }
        });
        ui.label(
            RichText::new("Reach a service on a device as if it ran on this PC, or browse through a device. Tunnels listen on this PC only (127.0.0.1), so others on your network can't use them.")
                .color(p.sub),
        );
        ui.add_space(12.0);
        let devices: Vec<Device> = self.db.devices.iter().filter(|d| !d.tunnels.is_empty()).cloned().collect();
        if devices.is_empty() {
            card_frame(&p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("No tunnels yet").font(theme::semi(15.0)));
                ui.label(RichText::new("Examples: open a web dashboard that only listens on the Pi (localhost:8080 \u{2192} localhost:80), reach a database safely, or make a SOCKS proxy so your browser goes out through your home server.").color(p.sub));
            });
            return;
        }
        let mut start: Vec<(Uuid, Tunnel)> = Vec::new();
        let mut stop: Vec<(Uuid, Uuid)> = Vec::new();
        let mut edit: Option<TunnelEdit> = None;
        let mut delete: Option<(Uuid, Uuid)> = None;
        let mut copy: Option<String> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for d in &devices {
                let conn = self.tunnels.get(&d.id).map(|c| match &c.status {
                    SshStatus::Connected(a) => (format!("Connected via {a}"), GOOD),
                    SshStatus::Connecting(m) => (m.clone(), WARN),
                    SshStatus::Closed(m) => (m.clone(), BAD),
                });
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    paint_os_badge(ui.painter(), r, d.os);
                    ui.label(RichText::new(d.display_name()).font(theme::semi(15.0)));
                    if let Some((t, c)) = conn {
                        pill(ui, &t, c);
                    }
                });
                ui.add_space(4.0);
                for t in &d.tunnels {
                    let st = self.tunnel_state(d.id, t.id);
                    card_frame(&p).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let on = matches!(st, Some((TunState::Listening(_), _)) | Some((TunState::Starting, _)));
                            let mut v = on;
                            let tg = toggle(ui, &mut v);
                            mark(ui.ctx(), &format!("tunnel:{}", t.name), tg.rect);
                            if tg.on_hover_text(if on { "Stop" } else { "Start" }).changed() {
                                if v {
                                    start.push((d.id, t.clone()));
                                } else {
                                    stop.push((d.id, t.id));
                                }
                            }
                            ui.vertical(|ui| {
                                let name = if t.name.trim().is_empty() { t.summary() } else { t.name.clone() };
                                ui.label(RichText::new(name).font(theme::semi(14.0)));
                                ui.label(RichText::new(t.summary()).monospace().size(12.0).color(p.sub));
                                match &st {
                                    Some((TunState::Listening(port), n)) => {
                                        let use_hint = match t.kind {
                                            TunnelKind::Local => format!("Open localhost:{port} on this PC"),
                                            TunnelKind::Socks => format!("Set your browser's SOCKS5 proxy to 127.0.0.1:{port}"),
                                        };
                                        ui.label(RichText::new(format!("{}  On · {use_hint} · {n} connection(s)", icons::CHECK_CIRCLE)).size(12.0).color(GOOD));
                                    }
                                    Some((TunState::Starting, _)) => {
                                        ui.label(RichText::new("Starting…").size(12.0).color(WARN));
                                    }
                                    Some((TunState::Failed(e), _)) => {
                                        ui.label(RichText::new(e).size(12.0).color(BAD));
                                    }
                                    None => {
                                        ui.label(RichText::new("Off").size(12.0).color(p.faint));
                                    }
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button(icons::TRASH).on_hover_text("Delete").clicked() {
                                    delete = Some((d.id, t.id));
                                }
                                if ui.small_button(icons::PENCIL).on_hover_text("Edit").clicked() {
                                    edit = Some(TunnelEdit { device: d.id, tunnel: t.clone(), is_new: false });
                                }
                                if t.kind == TunnelKind::Local && ui.small_button(icons::COPY).on_hover_text("Copy the local address").clicked() {
                                    copy = Some(format!("localhost:{}", t.local_port));
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
                ui.add_space(10.0);
            }
        });
        for (d, t) in start {
            self.start_tunnel(d, t);
        }
        for (d, id) in stop {
            self.stop_tunnel(d, id);
        }
        if let Some(e) = edit {
            self.tunnel_edit = Some(e);
        }
        if let Some((d, id)) = delete {
            self.stop_tunnel(d, id);
            if let Some(dev) = self.db.device_mut(d) {
                dev.tunnels.retain(|t| t.id != id);
            }
            self.mark_dirty();
        }
        if let Some(c) = copy {
            ui.ctx().copy_text(c);
            self.toast("Copied", GOOD);
        }
    }

    fn ui_tunnel_edit(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let devices: Vec<(Uuid, String)> = self.db.devices.iter().filter(|d| d.ssh_enabled).map(|d| (d.id, d.display_name())).collect();
        let Some(te) = &mut self.tunnel_edit else { return };
        let mut done: Option<bool> = None;
        let mut start_now = false;
        let m = dialog("tunnel-edit", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 500.0));
            ui.label(RichText::new(if te.is_new { "New tunnel" } else { "Edit tunnel" }).font(theme::semi(17.0)));
            ui.add_space(6.0);
            let t = &mut te.tunnel;
            field_row(ui, &p, "Device", |ui| {
                let cur = devices.iter().find(|(id, _)| *id == te.device).map(|(_, n)| n.clone()).unwrap_or_default();
                egui::ComboBox::from_id_salt("tun-dev").selected_text(cur).width(260.0).show_ui(ui, |ui| {
                    for (id, n) in &devices {
                        ui.selectable_value(&mut te.device, *id, n);
                    }
                });
            });
            field_row(ui, &p, "Kind", |ui| {
                radio(ui, &mut t.kind, TunnelKind::Local, "Reach a port on the device");
                radio(ui, &mut t.kind, TunnelKind::Socks, "SOCKS proxy");
            });
            field_row(ui, &p, "Name", |ui| {
                ui.add(egui::TextEdit::singleline(&mut t.name).hint_text("e.g. Home Assistant").desired_width(260.0));
            });
            field_row(ui, &p, "Port on this PC", |ui| {
                ui.add(egui::DragValue::new(&mut t.local_port).range(1..=65535));
            });
            if t.kind == TunnelKind::Local {
                field_row(ui, &p, "Goes to", |ui| {
                    ui.add(egui::TextEdit::singleline(&mut t.remote_host).hint_text("localhost").desired_width(170.0));
                    ui.label(":");
                    ui.add(egui::DragValue::new(&mut t.remote_port).range(1..=65535));
                });
                ui.label(RichText::new("\u{201c}localhost\u{201d} means the device itself. Use another address to reach something on the device's network.").size(12.0).color(p.faint));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Quick picks:").size(12.0).color(p.sub));
                    for (label, lp, rp) in [("Web 80", 8080u16, 80u16), ("Web 443", 8443, 443), ("Home Assistant", 8123, 8123), ("VNC", 5901, 5900), ("PostgreSQL", 15432, 5432), ("MySQL", 13306, 3306), ("RDP", 13389, 3389)] {
                        if ui.small_button(label).clicked() {
                            t.local_port = lp;
                            t.remote_port = rp;
                            t.remote_host = "localhost".into();
                            if t.name.trim().is_empty() {
                                t.name = label.to_string();
                            }
                        }
                    }
                });
            } else {
                ui.label(RichText::new("Point a browser or app at SOCKS5 127.0.0.1 and this port; its traffic then leaves from the device.").size(12.0).color(p.faint));
            }
            if let Some(prob) = t.problem() {
                ui.colored_label(WARN, prob);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Save and start").clicked() {
                    done = Some(true);
                    start_now = true;
                }
                if soft_button(ui, "Save").clicked() {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if m.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                if let Some(prob) = te.tunnel.problem() {
                    self.toast(prob, WARN);
                    return;
                }
                let te = self.tunnel_edit.take().unwrap();
                // A tunnel moved to another device leaves the old one.
                for d in &mut self.db.devices {
                    if d.id != te.device {
                        d.tunnels.retain(|t| t.id != te.tunnel.id);
                    }
                }
                if let Some(d) = self.db.device_mut(te.device) {
                    if let Some(x) = d.tunnels.iter_mut().find(|x| x.id == te.tunnel.id) {
                        *x = te.tunnel.clone();
                    } else {
                        d.tunnels.push(te.tunnel.clone());
                    }
                }
                self.mark_dirty();
                let running = self.tunnels.values().any(|c| c.states.contains_key(&te.tunnel.id));
                if start_now || running {
                    for dev in self.tunnels.keys().cloned().collect::<Vec<_>>() {
                        self.stop_tunnel(dev, te.tunnel.id);
                    }
                    self.start_tunnel(te.device, te.tunnel);
                }
            }
            Some(false) => self.tunnel_edit = None,
            None => {}
        }
    }

    // ------------------------------------------------------------ key tools

    fn ui_key_gen(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some(k) = &mut self.key_gen else { return };
        let mut done: Option<bool> = None;
        let m = dialog("key-gen", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 440.0));
            ui.label(RichText::new("Make a new SSH key").font(theme::semi(17.0)));
            ui.label(RichText::new("RemoteRust makes an Ed25519 key, the modern default, and keeps the private half in the encrypted vault. Then use Put on a device to sign in without a password.").color(p.sub));
            ui.add_space(6.0);
            ui.add(egui::TextEdit::singleline(&mut k.name).hint_text("Name, e.g. RemoteRust on my PC").desired_width(f32::INFINITY));
            if let Some(e) = &k.error {
                ui.colored_label(BAD, e.as_str());
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "Make key").clicked() {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if m.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                let name = if k.name.trim().is_empty() { "RemoteRust key".to_string() } else { k.name.trim().to_string() };
                match ssh::generate_ed25519(&format!("remoterust {name}")) {
                    Ok((pem, public)) => {
                        self.db.keys.push(SshKey { id: Uuid::new_v4(), name, private_pem: pem, passphrase: String::new(), public_openssh: public, created: now_unix() });
                        self.key_gen = None;
                        self.save_now();
                        self.toast("New key made. Use Put on a device to install it.", GOOD);
                    }
                    Err(e) => k.error = Some(format!("Couldn't make the key: {e}")),
                }
            }
            Some(false) => self.key_gen = None,
            None => {}
        }
    }

    fn ui_key_install(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let devices: Vec<(Uuid, String)> = self.db.devices.iter().filter(|d| d.ssh_enabled).map(|d| (d.id, d.display_name())).collect();
        let key_name = self.key_install.as_ref().and_then(|k| self.db.key(k.key)).map(|k| k.name.clone()).unwrap_or_default();
        let Some(ki) = &mut self.key_install else { return };
        let mut go = false;
        let mut cancel = false;
        dialog("key-install", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 460.0));
            ui.label(RichText::new(format!("Put \u{201c}{key_name}\u{201d} on a device")).font(theme::semi(17.0)));
            ui.label(RichText::new("RemoteRust signs in with the device's saved password once, adds the public key to ~/.ssh/authorized_keys and fixes its permissions. Nothing else on the device changes.").color(p.sub));
            ui.add_space(6.0);
            let busy = ki.running.is_some();
            ui.add_enabled_ui(!busy, |ui| {
                field_row(ui, &p, "Device", |ui| {
                    let cur = ki.device.and_then(|id| devices.iter().find(|(d, _)| *d == id)).map(|(_, n)| n.clone()).unwrap_or_else(|| "Choose…".into());
                    egui::ComboBox::from_id_salt("ki-dev").selected_text(cur).width(260.0).show_ui(ui, |ui| {
                        for (id, n) in &devices {
                            ui.selectable_value(&mut ki.device, Some(*id), n);
                        }
                    });
                });
                check(ui, &mut ki.use_after, "Sign in to this device with the key from now on");
            });
            if let Some(job) = &ki.running {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(if job.status.is_empty() { "Working…" } else { job.status.as_str() }).color(p.sub));
                });
            }
            if let Some(e) = &ki.error {
                ui.colored_label(BAD, e.as_str());
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy && ki.device.is_some(), egui::Button::new(RichText::new("Install key").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    go = true;
                }
                if soft_button(ui, if busy { "Close" } else { "Cancel" }).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.key_install = None;
            return;
        }
        if go {
            let (Some(dev_id), key_id) = (ki.device, ki.key) else { return };
            let Some(dev) = self.db.device(dev_id).cloned() else { return };
            let Some(key) = self.db.key(key_id).cloned() else { return };
            let mut params = self.ssh_params(&dev);
            // Sign in with the password for this, since the key isn't there yet.
            if params.password.is_empty() {
                if let Some(ki) = &mut self.key_install {
                    ki.error = Some("This device has no saved password, so RemoteRust can't sign in to add the key. Add the password in Edit, or add the key by hand.".into());
                }
                return;
            }
            params.private_key = None;
            let (etx, erx) = std::sync::mpsc::channel();
            let (dtx, drx) = std::sync::mpsc::channel();
            let events = ssh::EventTx::to_channel(etx, self.repaint.clone());
            let repaint = self.repaint.clone();
            self.rt.spawn(async move {
                let r = ssh::install_public_key(params, key.public_openssh.clone(), events).await.map_err(|e| format!("Couldn't install the key: {e:#}"));
                let _ = dtx.send(r);
                repaint();
            });
            if let Some(ki) = &mut self.key_install {
                ki.error = None;
                ki.running = Some(KeyJob { rx: erx, done: drx, prompt: None, status: "Connecting…".into() });
            }
        }
    }

    fn ui_key_import(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some(k) = &mut self.key_import else { return };
        let mut done: Option<bool> = None;
        let m = dialog("key-import", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 520.0));
            ui.label(RichText::new("Import an SSH key").font(theme::semi(17.0)));
            ui.add(egui::TextEdit::singleline(&mut k.name).hint_text("Name, e.g. laptop ed25519").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::multiline(&mut k.pem).hint_text("-----BEGIN OPENSSH PRIVATE KEY-----").desired_rows(8).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
            ui.add(egui::TextEdit::singleline(&mut k.passphrase).password(true).hint_text("Passphrase (if the key has one)").desired_width(f32::INFINITY));
            if let Some(e) = &k.error {
                ui.colored_label(BAD, e.as_str());
            }
            ui.label(RichText::new("The key is checked, then stored inside the encrypted vault.").size(12.0).color(p.faint));
            ui.horizontal(|ui| {
                if primary_button(ui, "Import").clicked() {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if m.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => match ssh::public_key_of(&k.pem, &k.passphrase) {
                Ok(public) => {
                    let key = SshKey {
                        id: Uuid::new_v4(),
                        name: if k.name.trim().is_empty() { "SSH key".into() } else { k.name.trim().to_string() },
                        private_pem: k.pem.trim().to_string() + "\n",
                        passphrase: k.passphrase.clone(),
                        public_openssh: public,
                        created: now_unix(),
                    };
                    self.db.keys.push(key);
                    self.key_import = None;
                    self.save_now();
                    self.toast("Key imported", GOOD);
                }
                Err(e) => k.error = Some(format!("That key couldn't be read: {e}")),
            },
            Some(false) => self.key_import = None,
            None => {}
        }
    }

    fn ui_snippet_edit(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some(s) = &mut self.snippet_edit else { return };
        let mut done: Option<bool> = None;
        let m = dialog("snippet", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 460.0));
            ui.label(RichText::new("Snippet").font(theme::semi(17.0)));
            ui.add(egui::TextEdit::singleline(&mut s.name).hint_text("Name").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::multiline(&mut s.command).hint_text("Command").desired_rows(3).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
            ui.horizontal(|ui| {
                if primary_button(ui, "Save").clicked() {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if m.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                let s = self.snippet_edit.take().unwrap();
                if !s.command.trim().is_empty() {
                    let mut s = s;
                    if s.name.trim().is_empty() {
                        s.name = s.command.chars().take(30).collect();
                    }
                    if let Some(e) = self.db.snippets.iter_mut().find(|x| x.id == s.id) {
                        *e = s;
                    } else {
                        self.db.snippets.push(s);
                    }
                    self.mark_dirty();
                }
            }
            Some(false) => self.snippet_edit = None,
            None => {}
        }
    }

    /// Settings card: the address of your own relay on Cloudflare, a Test button and the setup steps.
    fn ui_relay_settings(&mut self, ui: &mut Ui, p: &Palette, changed: &mut bool) {
        if let Some((rx, _)) = &self.relay_test {
            if let Ok(r) = rx.try_recv() {
                self.relay_test_result = Some(r);
                self.relay_test = None;
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
        }
        card_frame(p).inner_margin(Margin::same(18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            section_label(ui, p, "Connect from any network (your relay)");
            ui.label(
                RichText::new("On the same Wi-Fi or hotspot, PCs find each other with nothing to set up. To reach a PC on another network by its ID, like AnyDesk, both PCs need a relay: a small program on your own free Cloudflare account that passes the encrypted connection between them. RemoteRust sets it up for you.")
                    .size(12.5)
                    .color(p.sub),
            );
            ui.add_space(8.0);
            self.cf_setup_ui(ui, p);
            ui.add_space(6.0);
            field_row(ui, p, "Relay address", |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.db.settings.relay_url)
                        .hint_text("https://remoterust-relay.you.workers.dev")
                        .desired_width(f32::INFINITY),
                );
                if r.changed() {
                    *changed = true;
                    self.relay_test_result = None;
                }
            });
            ui.horizontal(|ui| {
                let testing = self.relay_test.is_some();
                let can = !self.db.settings.relay_url.trim().is_empty() && !testing;
                if ui.add_enabled(can, egui::Button::new(format!("{}  Test", icons::PLUGS))).clicked() {
                    let url = self.db.settings.relay_url.clone();
                    let (tx, rx) = std::sync::mpsc::channel();
                    let repaint = self.repaint.clone();
                    std::thread::spawn(move || {
                        let r = crate::relay::test_blocking(&url).map_err(|e| e.to_string());
                        let _ = tx.send(r);
                        repaint();
                    });
                    self.relay_test = Some((rx, self.db.settings.relay_url.clone()));
                    self.relay_test_result = None;
                }
                if testing {
                    ui.spinner();
                    ui.label(RichText::new("Checking\u{2026}").color(p.sub));
                }
                match &self.relay_test_result {
                    Some(Ok(())) => {
                        ui.label(RichText::new(format!("{}  Your relay works", icons::CHECK)).color(GOOD));
                    }
                    Some(Err(e)) => {
                        ui.add(egui::Label::new(RichText::new(e.as_str()).color(BAD).size(12.5)).wrap());
                    }
                    None => {}
                }
            });
            ui.add_space(6.0);
            let label = if self.relay_help { "Hide the steps" } else { "Set it up by hand instead" };
            if ui.link(RichText::new(label).color(ACCENT2)).clicked() {
                self.relay_help = !self.relay_help;
            }
            if self.relay_help {
                ui.add_space(4.0);
                for (n, step) in [
                    "Make a free Cloudflare account at dash.cloudflare.com (no card needed for the free plan).",
                    "Install Node.js from nodejs.org if you don't have it.",
                    "Open the relay folder that came with RemoteRust in a terminal (the button below opens it).",
                    "Run: npx wrangler login   (it opens your browser to allow it)",
                    "Run: npx wrangler deploy   (it prints your relay's address, ending in workers.dev)",
                    "Paste that address above and press Test. Do the same on the other PC.",
                ]
                .iter()
                .enumerate()
                {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{}.", n + 1)).color(ACCENT2).strong());
                        ui.add(egui::Label::new(RichText::new(*step).size(12.5).color(p.text)).wrap());
                    });
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if soft_button(ui, &format!("{}  Open the relay folder", icons::FOLDER)).clicked() {
                        match relay_folder() {
                            Some(dir) => open_folder(&dir),
                            None => self.toast("The relay folder isn't next to RemoteRust. It's in the source download, in relay/.", WARN),
                        }
                    }
                    if soft_button(ui, &format!("{}  Copy the commands", icons::COPY)).clicked() {
                        ui.ctx().copy_text("npx wrangler login\nnpx wrangler deploy".into());
                        self.toast("Copied", GOOD);
                    }
                });
                ui.label(
                    RichText::new("The free plan has daily limits that suit personal use. The relay can't see your screen: the connection stays encrypted from one RemoteRust to the other, and the other person still needs the code and your OK.")
                        .size(12.0)
                        .color(p.faint),
                );
            }
        });
    }

    /// Runs "Sign in with Cloudflare" one step at a time and shows where it is.
    fn cf_setup_ui(&mut self, ui: &mut Ui, p: &Palette) {
        if cfg!(target_os = "android") {
            // Setting up a relay runs Cloudflare's own tool, which needs a computer.
            ui.label(
                RichText::new("Making a relay needs a computer: press Sign in with Cloudflare in RemoteRust on your Windows or Linux PC, then type the relay address it shows into this phone.")
                    .size(12.5)
                    .color(p.sub),
            );
            return;
        }
        use crate::cfsetup::{Failure, Progress};
        if let Some(cf) = &mut self.cf_setup {
            let mut end = None;
            while let Ok(m) = cf.rx.try_recv() {
                match m {
                    Progress::Step(n, s) => {
                        cf.stage = n;
                        cf.step = s;
                    }
                    Progress::Line(l) => {
                        cf.log.push(l);
                        if cf.log.len() > 4 {
                            cf.log.remove(0);
                        }
                    }
                    Progress::Done(url) => end = Some(Ok(url)),
                    Progress::Failed(f) => end = Some(Err(f)),
                }
            }
            if let Some(r) = end {
                if let Ok(url) = &r {
                    self.db.settings.relay_url = url.clone();
                    self.mark_dirty();
                    // The setup tested it already.
                    self.relay_test_result = Some(Ok(()));
                }
                self.cf_result = Some(r);
                self.cf_setup = None;
            }
        }
        if let Some(cf) = &self.cf_setup {
            for (i, name) in crate::cfsetup::STAGES.iter().enumerate() {
                ui.horizontal(|ui| {
                    if i < cf.stage {
                        ui.label(RichText::new(icons::CHECK_CIRCLE).color(GOOD));
                        ui.label(RichText::new(*name).color(p.sub));
                    } else if i == cf.stage {
                        ui.spinner();
                        ui.label(RichText::new(*name).font(theme::semi(13.5)).color(p.text));
                    } else {
                        ui.label(RichText::new("\u{25cb}").color(p.faint));
                        ui.label(RichText::new(*name).color(p.faint));
                    }
                });
            }
            ui.add(egui::Label::new(RichText::new(&cf.step).size(12.5).color(ACCENT)).wrap());
            for l in &cf.log {
                ui.label(RichText::new(l).monospace().size(11.5).color(p.faint));
            }
            if ui.small_button("Cancel").clicked() {
                self.cf_setup = None;
                return;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let b = egui::Button::new(RichText::new(format!("{}  Sign in with Cloudflare", icons::CLOUD)).color(Color32::WHITE).font(theme::semi(13.5)))
                .fill(Color32::from_rgb(0xF3, 0x80, 0x20))
                .corner_radius(CornerRadius::same(9))
                .min_size(vec2(0.0, 34.0));
            if ui.add(b).on_hover_text("Opens your browser to sign in, then puts your relay on your free Cloudflare account").clicked() {
                self.cf_result = None;
                self.cf_setup = Some(CfSetup { rx: crate::cfsetup::start(self.data_dir.clone(), self.repaint.clone()), step: "Starting".into(), log: Vec::new(), stage: 0 });
            }
            if matches!(self.cf_result, Some(Err(Failure::NoNode))) && soft_button(ui, &format!("{}  Get Node.js", icons::DOWNLOAD)).clicked() {
                open_browser("https://nodejs.org/");
            }
            if let Some(Err(Failure::NeedsSubdomain(account))) = &self.cf_result {
                if soft_button(ui, &format!("{}  Pick a name", icons::OPEN_OUT)).clicked() {
                    open_browser(&format!("https://dash.cloudflare.com/{account}/workers/onboarding"));
                }
            }
        });
        match &self.cf_result {
            Some(Ok(url)) => {
                ui.label(RichText::new(format!("{}  Your relay is ready: {url}", icons::CHECK_CIRCLE)).color(GOOD));
            }
            Some(Err(f)) => {
                ui.add(egui::Label::new(RichText::new(f.to_string()).color(BAD).size(12.5)).wrap());
            }
            None => {}
        }
    }

    fn ui_connect_id(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        if self.connect_id.is_none() {
            return;
        }
        let relay_set = !self.db.settings.relay_url.trim().is_empty();
        let nearby: Vec<crate::lan::Nearby> = match self.connect_id.as_ref() {
            Some(c) if !c.fake.is_empty() => c.fake.clone(),
            Some(c) => c.finder.as_ref().map(|f| f.list().into_iter().filter(|n| n.port != 0).collect()).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut done: Option<bool> = None;
        let mut pick_nearby: Option<crate::lan::Nearby> = None;
        let mut show_setup = false;
        let m = dialog("connect-id", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 520.0));
            {
            let c = self.connect_id.as_mut().unwrap();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(12), ACCENT2.gamma_multiply(0.18));
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icons::GLOBE, egui::FontId::proportional(20.0), ACCENT2);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Connect by ID").font(theme::semi(18.0)));
                    ui.label(RichText::new("Same Wi-Fi, a phone hotspot, or any network").size(12.5).color(p.sub));
                });
            });
            ui.add_space(12.0);
            // PCs sharing on this Wi-Fi or hotspot
            ui.label(RichText::new(format!("{}  ON THIS WI-FI OR HOTSPOT", icons::WIFI)).size(11.5).strong().color(p.faint));
            if nearby.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Looking for PCs that share on this network\u{2026}").size(12.5).color(p.sub));
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    for n in &nearby {
                        let on = crate::relay::clean_id(&c.id).as_deref() == Some(n.id.as_str());
                        let b = egui::Button::new(RichText::new(format!("{}  {}  \u{b7}  {}", icons::DESKTOP, n.name, crate::relay::format_id(&n.id))).color(if on { Color32::WHITE } else { p.text }))
                            .fill(if on { ACCENT2 } else { p.field })
                            .corner_radius(CornerRadius::same(9));
                        if ui.add(b).on_hover_text(format!("{}:{}", n.ip, n.port)).clicked() {
                            pick_nearby = Some(n.clone());
                        }
                    }
                });
            }
            ui.add_space(10.0);
            field_row(ui, &p, "Their ID", |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut c.id).hint_text("123 456 789").font(egui::FontId::monospace(18.0)).desired_width(if phone_layout(ui.ctx()) { f32::INFINITY } else { 220.0 }));
                if c.id.is_empty() && !r.has_focus() && nearby.is_empty() {
                    r.request_focus();
                }
            });
            field_row(ui, &p, "User name", |ui| {
                ui.add(egui::TextEdit::singleline(&mut c.user).desired_width(if phone_layout(ui.ctx()) { f32::INFINITY } else { 220.0 }));
            });
            field_row(ui, &p, "Access code", |ui| {
                ui.add(egui::TextEdit::singleline(&mut c.code).password(true).hint_text("Shown on their Share this PC page").desired_width(if phone_layout(ui.ctx()) { f32::INFINITY } else { 220.0 }));
            });
            field_row(ui, &p, "Save as", |ui| {
                ui.add(egui::TextEdit::singleline(&mut c.name).hint_text("Name (optional)").desired_width(if phone_layout(ui.ctx()) { f32::INFINITY } else { 220.0 }));
            });
            // Where the connection will go
            let id = crate::relay::clean_id(&c.id);
            let here = id.as_ref().and_then(|id| nearby.iter().find(|n| &n.id == id));
            ui.add_space(4.0);
            match (&id, here) {
                (Some(_), Some(n)) => {
                    ui.label(RichText::new(format!("{}  Found on this network ({}), so it connects directly, no internet needed.", icons::CHECK_CIRCLE, n.ip)).size(12.5).color(GOOD));
                }
                (Some(_), None) if relay_set => {
                    ui.label(RichText::new(format!("{}  Not on this network, so it goes through your relay.", icons::CLOUD)).size(12.5).color(p.sub));
                }
                (Some(_), None) => {
                    ui.label(RichText::new("That PC isn't on this network. To reach it from anywhere, set up your relay once (free):").size(12.5).color(WARN));
                    show_setup = true;
                }
                _ => {
                    ui.label(RichText::new("You approve nothing here: the person at that PC lets you in.").size(12.0).color(p.faint));
                }
            }
            if let Some(e) = &c.error {
                ui.add_space(6.0);
                ui.label(RichText::new(format!("{}  {e}", icons::WARNING)).color(BAD));
            }
            }
            if show_setup || self.cf_setup.is_some() {
                ui.add_space(6.0);
                self.cf_setup_ui(ui, &p);
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary_button(ui, &format!("{}  Connect", icons::DESKTOP)).clicked() {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            done = Some(true);
        }
        if let Some(n) = pick_nearby {
            if let Some(c) = &mut self.connect_id {
                c.id = crate::relay::format_id(&n.id);
                if c.name.trim().is_empty() {
                    c.name = n.name.clone();
                }
            }
        }
        if m.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                let c = self.connect_id.as_mut().unwrap();
                let Some(id) = crate::relay::clean_id(&c.id) else {
                    c.error = Some("An ID has 9 digits, like 123 456 789.".into());
                    return;
                };
                if c.code.is_empty() {
                    c.error = Some("Type the access code shown on their Share this PC page.".into());
                    return;
                }
                let here = nearby.iter().find(|n| n.id == id).cloned();
                if here.is_none() && !relay_set {
                    c.error = Some("That PC isn't on this network. Set up your relay (below) to reach it from anywhere.".into());
                    return;
                }
                let c = self.connect_id.take().unwrap();
                // Reuse a saved device with this ID, or add one.
                let existing = self.db.devices.iter().find(|d| d.relay_id == id).map(|d| d.id);
                let dev_id = match existing {
                    Some(did) => did,
                    None => {
                        let mut d = Device::default();
                        d.name = if c.name.trim().is_empty() { format!("ID {}", crate::relay::format_id(&id)) } else { c.name.trim().to_string() };
                        d.os = crate::model::DeviceOs::Windows;
                        d.relay_id = id.clone();
                        d.ssh_enabled = false;
                        d.tags = vec!["by ID".into()];
                        let did = d.id;
                        self.db.devices.push(d);
                        did
                    }
                };
                if let Some(d) = self.db.device_mut(dev_id) {
                    d.rdp_username = c.user.trim().to_string();
                    d.rdp_password = c.code.clone();
                    d.rdp_enabled = true;
                    match &here {
                        // On the same network: connect straight to it (the ID stays for next time).
                        Some(n) => {
                            d.host = n.ip.to_string();
                            d.rdp_port = n.port;
                            d.address_pref = crate::model::AddressPref::Host;
                        }
                        None => {}
                    }
                }
                self.mark_dirty();
                self.open_rdp_via(dev_id, here.is_some());
            }
            Some(false) => self.connect_id = None,
            None => {}
        }
    }

    fn ui_toasts(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let now = ctx.input(|i| i.time);
        for t in &mut self.toasts {
            t.at.get_or_insert(now);
        }
        self.toasts.retain(|t| now - t.at.unwrap_or(now) < 4.0);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(300));
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("toasts"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-18.0, -18.0))
            .show(ctx, |ui| {
                ui.set_max_width(screen.width().min(420.0));
                for t in &self.toasts {
                    Frame::new()
                        .fill(p.card)
                        .corner_radius(CornerRadius::same(12))
                        .stroke(Stroke::new(1.0, p.line))
                        .shadow(egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(60) })
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, t.color);
                                ui.label(&t.text);
                            });
                        });
                    ui.add_space(6.0);
                }
            });
    }
}

fn tab_chip(ui: &mut Ui, p: &Palette, title: &str, dot: Option<Color32>, selected: bool, closable: bool) -> (egui::Response, bool) {
    let font = egui::FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(title.to_string(), font, if selected { p.text } else { p.sub });
    let w = galley.size().x.min(220.0) + 24.0 + if dot.is_some() { 14.0 } else { 0.0 } + if closable { 20.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let fill = if selected { p.window } else if resp.hovered() { p.card_hover } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, fill);
    let mut x = rect.left() + 12.0;
    if let Some(c) = dot {
        ui.painter().circle_filled(pos2(x + 3.0, rect.center().y), 3.5, c);
        x += 14.0;
    }
    let clip = egui::Rect::from_min_max(pos2(x, rect.top()), pos2(rect.right() - if closable { 26.0 } else { 8.0 }, rect.bottom()));
    ui.painter().with_clip_rect(clip).galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, p.text);
    let mut close = false;
    if closable {
        let c = egui::Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(18.0, 18.0));
        let hovered = ui.input(|i| i.pointer.hover_pos()).map(|h| c.contains(h)).unwrap_or(false);
        if hovered {
            ui.painter().rect_filled(c, CornerRadius::same(5), p.line);
        }
        ui.painter().text(c.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(14.0), p.sub);
        if resp.clicked() && hovered {
            close = true;
        }
    }
    (resp, close)
}

/// What a device card shows besides the device itself.
struct CardExtras {
    picture: Option<egui::TextureHandle>,
    /// Over Tailscale: (direct?, relay region).
    link: Option<(bool, String)>,
}

pub(crate) const CARD_H: f32 = 314.0;

fn device_card(ui: &mut Ui, p: &Palette, d: &Device, reach: Reach, extras: &CardExtras, w: f32, actions: &mut Vec<Action>) {
    let h = CARD_H;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
    let lift = ui.ctx().animate_bool(resp.id.with("lift"), hovered);
    let painter = ui.painter_at(rect.expand(12.0));
    // Soft shadow that grows on hover.
    painter.add(egui::Shadow { offset: [0, 4 + (4.0 * lift) as i8], blur: 14 + (14.0 * lift) as u8, spread: 0, color: Color32::from_black_alpha(if p.dark { 70 } else { 28 }) }.as_shape(rect, CornerRadius::same(16)));
    painter.rect(
        rect,
        CornerRadius::same(16),
        if hovered { p.card_hover } else { p.card },
        Stroke::new(1.0 + 0.5 * lift, if hovered { ACCENT.gamma_multiply(0.55) } else { p.line }),
        egui::StrokeKind::Inside,
    );
    let pad = 14.0;

    // ---- picture ----
    let pic = egui::Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(w - 16.0, ((w - 16.0) * 0.56).min(170.0)));
    let pic_painter = ui.painter_at(pic);
    let radius = CornerRadius::same(11);
    if let Some(tex) = &extras.picture {
        // Cover the box, keeping the picture's shape.
        let ts = tex.size_vec2();
        let (ba, ta) = (pic.width() / pic.height(), ts.x / ts.y);
        let uv = if ta > ba {
            let k = ba / ta;
            egui::Rect::from_min_max(pos2((1.0 - k) / 2.0, 0.0), pos2((1.0 + k) / 2.0, 1.0))
        } else {
            let k = ta / ba;
            egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, k))
        };
        pic_painter.add(egui::epaint::RectShape::filled(pic, radius, Color32::WHITE).with_texture(tex.id(), uv));
    } else if !d.preview.is_empty() {
        let bg = Color32::from_rgb(0x0E, 0x10, 0x14);
        pic_painter.rect_filled(pic, radius, bg);
        let font = egui::FontId::monospace(9.5);
        let line_h = 11.5;
        let max = ((pic.height() - 40.0) / line_h).floor() as usize;
        let start = d.preview.len().saturating_sub(max);
        for (k, line) in d.preview[start..].iter().enumerate() {
            let c = if line.contains('$') || line.contains('#') { Color32::from_rgb(0x8E, 0xE3, 0xA5) } else { Color32::from_gray(190) };
            pic_painter.text(pic.min + vec2(10.0, 36.0 + k as f32 * line_h), egui::Align2::LEFT_TOP, line, font.clone(), c);
        }
    } else {
        let (c1, c2) = os_tint(d.os);
        let mesh = gradient_mesh(pic, c1, c2);
        pic_painter.rect_filled(pic, radius, c2);
        pic_painter.add(mesh);
        let badge = egui::Rect::from_center_size(pic.center() - vec2(0.0, 10.0), vec2(52.0, 52.0));
        paint_os_badge(&pic_painter, badge, d.os);
        pic_painter.text(pic.center() + vec2(0.0, 32.0), egui::Align2::CENTER_CENTER, "Connect once to see a preview", egui::FontId::proportional(11.5), Color32::from_white_alpha(170));
    }
    // Status chip, top left of the picture.
    let (dot_c, label) = match reach {
        Reach::Up { ms } => (GOOD, format!("Online · {ms} ms")),
        Reach::Down => (BAD, "Offline".to_string()),
        Reach::Checking => (WARN, "Checking".to_string()),
        Reach::Unknown => (Color32::GRAY, "Not checked".to_string()),
    };
    let chip_font = egui::FontId::proportional(11.5);
    let g = painter.layout_no_wrap(label, chip_font.clone(), Color32::WHITE);
    let chip = egui::Rect::from_min_size(pic.min + vec2(8.0, 8.0), vec2(g.size().x + 26.0, 22.0));
    painter.rect_filled(chip, CornerRadius::same(11), Color32::from_black_alpha(150));
    painter.circle_filled(pos2(chip.left() + 11.0, chip.center().y), 3.5, dot_c);
    painter.galley(pos2(chip.left() + 19.0, chip.center().y - g.size().y / 2.0), g, Color32::WHITE);
    if let Some((direct, relay)) = &extras.link {
        if matches!(reach, Reach::Up { .. }) {
            let (txt, c, tip) = if *direct {
                ("Direct".to_string(), GOOD, "Tailscale has a direct link to this device, the fastest way.".to_string())
            } else {
                (
                    if relay.is_empty() { "Relayed".to_string() } else { format!("Relayed · {relay}") },
                    WARN,
                    format!(
                        "Tailscale couldn't make a direct link, so traffic goes through its relay server{}. That adds delay and makes remote desktops feel slow. It usually gets fixed when both networks allow UDP (for example port 41641) or when the devices are on the same network.",
                        if relay.is_empty() { String::new() } else { format!(" ({relay})") }
                    ),
                )
            };
            let g2 = painter.layout_no_wrap(txt, chip_font.clone(), c);
            let chip2 = egui::Rect::from_min_size(pos2(chip.right() + 6.0, chip.top()), vec2(g2.size().x + 16.0, 22.0));
            painter.rect_filled(chip2, CornerRadius::same(11), Color32::from_black_alpha(150));
            painter.galley(pos2(chip2.left() + 8.0, chip2.center().y - g2.size().y / 2.0), g2, c);
            ui.interact(chip2, resp.id.with("link"), Sense::hover()).on_hover_text(tip);
        }
    }

    // ---- name, address, pills ----
    let text_x = rect.left() + pad;
    let mut y = pic.bottom() + 12.0;
    let max_name_w = w - pad * 2.0 - 22.0;
    let name_galley = painter.layout(d.display_name().to_string(), theme::semi(15.5), p.text, max_name_w);
    let name_w = name_galley.size().x.min(max_name_w);
    painter.galley(pos2(text_x, y), name_galley, p.text);
    if d.favorite {
        painter.text(pos2(text_x + name_w + 7.0, y + 10.0), egui::Align2::LEFT_CENTER, icons::STAR, egui::FontId::proportional(13.0), WARN);
    }
    y += 23.0;
    let addr = match crate::relay::clean_id(&d.relay_id) {
        Some(id) if d.dial_address().is_empty() => format!("ID {}", crate::relay::format_id(&id)),
        Some(id) => format!("{} \u{b7} ID {}", d.dial_address(), crate::relay::format_id(&id)),
        None => d.dial_address(),
    };
    let sub_line = match d.last_used {
        Some(t) => format!("{addr}  ·  {}", ago(t)),
        None => addr,
    };
    painter.text(pos2(text_x, y), egui::Align2::LEFT_TOP, sub_line, egui::FontId::proportional(12.0), p.sub);
    y += 22.0;
    let mut pills_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(pos2(text_x, y), vec2(w - pad * 2.0, 22.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    pills_ui.spacing_mut().item_spacing.x = 6.0;
    pill(&mut pills_ui, d.os.label(), p.sub);
    if !d.group.is_empty() {
        pill(&mut pills_ui, &d.group, ACCENT2);
    }
    if d.auto_sudo && d.ssh_enabled {
        pill(&mut pills_ui, "auto sudo", ACCENT);
    }
    for t in d.tags.iter().take(2) {
        if pills_ui.available_width() > 60.0 {
            pill(&mut pills_ui, t, p.faint);
        }
    }

    // ---- buttons ----
    let mut btn_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(pos2(rect.left() + pad, rect.bottom() - pad - 30.0), pos2(rect.right() - pad, rect.bottom() - pad)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    btn_ui.spacing_mut().item_spacing.x = 8.0;
    mark(ui.ctx(), &format!("card:{}", d.display_name()), rect);
    if d.ssh_enabled {
        let b = card_button(&mut btn_ui, icons::TERMINAL, "Terminal", d.os.prefers_rdp() == false || !d.rdp_enabled);
        mark(ui.ctx(), &format!("card:{}:terminal", d.display_name()), b.rect);
        if b.clicked() {
            actions.push(Action::OpenSsh(d.id));
        }
    }
    if d.rdp_enabled {
        let b = card_button(&mut btn_ui, icons::DESKTOP, "Desktop", d.os.prefers_rdp() || !d.ssh_enabled);
        mark(ui.ctx(), &format!("card:{}:desktop", d.display_name()), b.rect);
        if b.clicked() {
            actions.push(Action::OpenRdp(d.id));
        }
    }
    if !d.ssh_enabled && !d.rdp_enabled {
        let note = if d.notes.trim().is_empty() { "No connection set up yet" } else { d.notes.lines().next().unwrap_or("") };
        btn_ui.label(RichText::new(note).size(12.5).color(p.faint));
    }
    if d.ssh_enabled && btn_ui.available_width() > 40.0 {
        btn_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new(icons::FOLDER).size(15.0)).frame(false).min_size(vec2(30.0, 30.0)))
                .on_hover_text("Browse files")
                .clicked()
            {
                actions.push(Action::OpenFiles(d.id));
            }
        });
    }

    // ---- more menu, over the picture's top right ----
    let menu_rect = egui::Rect::from_min_size(pos2(pic.right() - 36.0, pic.top() + 6.0), vec2(30.0, 26.0));
    painter.rect_filled(menu_rect, CornerRadius::same(13), Color32::from_black_alpha(150));
    let mut menu_ui = ui.new_child(egui::UiBuilder::new().max_rect(menu_rect).layout(Layout::centered_and_justified(egui::Direction::LeftToRight)));
    menu_ui.menu_button(RichText::new(icons::MORE).size(17.0).color(Color32::WHITE), |ui| phone_ui::device_menu(ui, d, actions));

    if resp.double_clicked() {
        if d.rdp_enabled && (d.os.prefers_rdp() || !d.ssh_enabled) {
            actions.push(Action::OpenRdp(d.id));
        } else if d.ssh_enabled {
            actions.push(Action::OpenSsh(d.id));
        }
    }
}

/// Two colours for a device type's placeholder picture.
fn os_tint(os: DeviceOs) -> (Color32, Color32) {
    match os {
        DeviceOs::Windows | DeviceOs::Windows11 => (Color32::from_rgb(0x1E, 0x5B, 0xC6), Color32::from_rgb(0x0E, 0x22, 0x4A)),
        DeviceOs::Kali => (Color32::from_rgb(0x25, 0x6F, 0xC4), Color32::from_rgb(0x0B, 0x16, 0x2E)),
        DeviceOs::Ios => (Color32::from_rgb(0x2A, 0x7B, 0xF0), Color32::from_rgb(0x10, 0x1E, 0x3C)),
        DeviceOs::Linux | DeviceOs::Ubuntu | DeviceOs::Debian | DeviceOs::Server => (Color32::from_rgb(0xC2, 0x6B, 0x1C), Color32::from_rgb(0x3A, 0x1E, 0x10)),
        DeviceOs::RaspberryPi => (Color32::from_rgb(0xC5, 0x1A, 0x4A), Color32::from_rgb(0x3A, 0x0B, 0x18)),
        DeviceOs::MacOs => (Color32::from_rgb(0x6B, 0x6F, 0x7B), Color32::from_rgb(0x1E, 0x1F, 0x24)),
        DeviceOs::Android => (Color32::from_rgb(0x2E, 0x9E, 0x5B), Color32::from_rgb(0x0E, 0x2E, 0x1C)),
        _ => (Color32::from_rgb(0x6D, 0x4A, 0xE8), Color32::from_rgb(0x1E, 0x15, 0x40)),
    }
}

/// A diagonal two-colour gradient filling `r` (square corners; draw a rounded base under it).
fn gradient_mesh(r: egui::Rect, top_left: Color32, bottom_right: Color32) -> egui::Shape {
    let r = r.shrink(1.0);
    let mid = Color32::from_rgb(
        ((top_left.r() as u16 + bottom_right.r() as u16) / 2) as u8,
        ((top_left.g() as u16 + bottom_right.g() as u16) / 2) as u8,
        ((top_left.b() as u16 + bottom_right.b() as u16) / 2) as u8,
    );
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.left_top(), top_left.gamma_multiply(0.85));
    mesh.colored_vertex(r.right_top(), mid);
    mesh.colored_vertex(r.right_bottom(), bottom_right);
    mesh.colored_vertex(r.left_bottom(), mid);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

/// A checkbox that reads clearly on dark and light cards: a rounded box that fills with the
/// accent colour and shows a white tick when on.
fn check(ui: &mut Ui, on: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    let text: egui::WidgetText = text.into();
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Wrap), ui.available_width() - 30.0, egui::TextStyle::Body);
    let size = vec2(26.0 + galley.size().x, galley.size().y.max(20.0));
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let p = theme::palette(ui.visuals().dark_mode);
    let t = ui.ctx().animate_bool(resp.id, *on);
    let bx = egui::Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(18.0, 18.0));
    let enabled = ui.is_enabled();
    let border = if resp.hovered() { ACCENT } else { p.sub.gamma_multiply(0.7) };
    ui.painter().rect(bx, CornerRadius::same(5), ACCENT.gamma_multiply(t), Stroke::new(1.5, if *on { ACCENT } else { border }), egui::StrokeKind::Inside);
    if t > 0.05 {
        let c = Color32::WHITE.gamma_multiply(t);
        let pts = [bx.left_center() + vec2(4.0, 0.5), bx.center_bottom() + vec2(-1.5, -5.0), bx.right_top() + vec2(-4.0, 5.0)];
        ui.painter().line(pts.to_vec(), Stroke::new(2.0, c));
    }
    let tc = if enabled { p.text } else { p.faint };
    ui.painter().galley(pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0), galley, tc);
    resp
}

/// A radio choice drawn to match `check`: a ring that fills with the accent colour.
fn radio<T: PartialEq + Clone>(ui: &mut Ui, current: &mut T, value: T, text: impl Into<egui::WidgetText>) -> egui::Response {
    let text: egui::WidgetText = text.into();
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Wrap), ui.available_width() - 30.0, egui::TextStyle::Body);
    let size = vec2(26.0 + galley.size().x, galley.size().y.max(20.0));
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    let on = *current == value;
    if resp.clicked() && !on {
        *current = value;
        resp.mark_changed();
    }
    let p = theme::palette(ui.visuals().dark_mode);
    let t = ui.ctx().animate_bool(resp.id, on);
    let c = pos2(rect.left() + 9.0, rect.center().y);
    let border = if resp.hovered() { ACCENT } else { p.sub.gamma_multiply(0.7) };
    ui.painter().circle_stroke(c, 8.0, Stroke::new(1.5, if on { ACCENT } else { border }));
    if on {
        ui.painter().circle_filled(c, 4.5 * t.max(0.6), ACCENT);
    }
    let tc = if ui.is_enabled() { p.text } else { p.faint };
    ui.painter().galley(pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0), galley, tc);
    resp
}

/// An iOS-style switch.
fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = vec2(38.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let bg = egui::lerp(egui::Rgba::from(Color32::from_gray(110)) ..= egui::Rgba::from(GOOD), t);
    ui.painter().rect_filled(rect, CornerRadius::same(11), Color32::from(bg));
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.5, Color32::WHITE);
    resp
}

fn card_button(ui: &mut Ui, icon: &str, label: &str, main: bool) -> egui::Response {
    let text = RichText::new(format!("{icon}  {label}")).font(theme::semi(12.5));
    let b = if main {
        egui::Button::new(text.color(Color32::WHITE)).fill(ACCENT)
    } else {
        egui::Button::new(text)
    };
    ui.add(b.corner_radius(CornerRadius::same(8)).min_size(vec2(0.0, 28.0)))
}

fn paint_os_badge(painter: &egui::Painter, rect: egui::Rect, os: DeviceOs) {
    let (r, g, b) = os.tint();
    let base = Color32::from_rgb(r, g, b);
    let cr = CornerRadius::same((rect.width() * 0.28) as u8);
    painter.rect_filled(rect, cr, base.gamma_multiply(0.20));
    painter.rect_stroke(rect, cr, Stroke::new(1.0, base.gamma_multiply(0.45)), egui::StrokeKind::Inside);
    let size = if os.glyph().chars().next().map(|c| c as u32 >= 0xe000).unwrap_or(false) { 0.55 } else { 0.46 };
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, os.glyph(), theme::semi(rect.width() * size), base);
}

const DEMO_TS: &str = r#"{"BackendState":"Running",
"Self":{"HostName":"my-laptop","DNSName":"my-laptop.example.ts.net.","OS":"windows","TailscaleIPs":["100.120.5.66"],"Online":true},
"Peer":{
"a":{"HostName":"studio-win11","DNSName":"studio-win11.example.ts.net.","OS":"windows","TailscaleIPs":["100.101.42.18"],"Online":true,"CurAddr":"192.168.50.12:41641"},
"b":{"HostName":"office-pc","DNSName":"office-pc.example.ts.net.","OS":"windows","TailscaleIPs":["100.87.203.54"],"Online":true},
"c":{"HostName":"macbook-pro","DNSName":"macbook-pro.example.ts.net.","OS":"macOS","TailscaleIPs":["100.79.150.33"],"Online":true},
"d":{"HostName":"ubuntu-dev","DNSName":"ubuntu-dev.example.ts.net.","OS":"linux","TailscaleIPs":["100.92.61.140"],"Online":true},
"e":{"HostName":"kali-lab","DNSName":"kali-lab.example.ts.net.","OS":"linux","TailscaleIPs":["100.110.8.77"],"Online":true},
"f":{"HostName":"home-server","DNSName":"home-server.example.ts.net.","OS":"linux","TailscaleIPs":["100.83.17.201"],"Online":true},
"g":{"HostName":"pixel-8","DNSName":"pixel-8.example.ts.net.","OS":"android","TailscaleIPs":["100.96.233.12"],"Online":true},
"h":{"HostName":"iphone-15","DNSName":"iphone-15.example.ts.net.","OS":"iOS","TailscaleIPs":["100.71.88.46"],"Online":false}}}"#;

// ---------------------------------------------------------------- file browser

fn files_ui(ui: &mut Ui, p: &Palette, f: &mut FilesTab, i: usize, downloads: &std::path::Path, actions: &mut Vec<Action>) {
    let connected = matches!(f.status, SshStatus::Connected(_));

    // Files dragged in from Explorer upload into the folder on screen.
    let dropped: Vec<PathBuf> = ui.ctx().input(|inp| inp.raw.dropped_files.iter().map(|d| d.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
    let hovering = ui.ctx().input(|inp| !inp.raw.hovered_files.is_empty());
    if connected && !f.path.is_empty() {
        for path in dropped {
            let _ = f.handle.tx.send(SftpCmd::Upload { local: path, remote_dir: f.path.clone() });
        }
    }

    egui::Panel::top("files-bar")
        .exact_size(44.0)
        .frame(Frame::new().fill(p.window).inner_margin(Margin::symmetric(14, 7)))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (txt, c) = match &f.status {
                    SshStatus::Connected(_) => ("Connected".to_string(), GOOD),
                    SshStatus::Connecting(m) => (m.clone(), WARN),
                    SshStatus::Closed(_) => ("Disconnected".to_string(), BAD),
                };
                pill(ui, &txt, c);
                if ui.add_enabled(!f.back.is_empty(), egui::Button::new(icons::ARROW_LEFT)).on_hover_text("Back").clicked() {
                    if let Some(prev) = f.back.pop() {
                        f.loading = true;
                        let _ = f.handle.tx.send(SftpCmd::List(prev));
                    }
                }
                if ui.add_enabled(connected && f.path != "/", egui::Button::new(icons::ARROW_UP)).on_hover_text("Up one folder").clicked() {
                    f.go(sftp::parent(&f.path));
                }
                let w = (ui.available_width() - 520.0).max(180.0);
                let r = ui.add(egui::TextEdit::singleline(&mut f.path_edit).desired_width(w).font(egui::TextStyle::Monospace).margin(Margin::symmetric(8, 4)));
                if r.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter)) && connected {
                    let target = f.path_edit.trim().to_string();
                    if !target.is_empty() {
                        f.go(target);
                    }
                }
                if ui.add_enabled(connected, egui::Button::new(icons::REFRESH)).on_hover_text("Refresh").clicked() {
                    f.refresh();
                }
                if ui.add_enabled(connected, egui::Button::new(format!("{}  New folder", icons::FOLDER_PLUS))).clicked() {
                    f.new_folder = Some(String::new());
                }
                if ui.add_enabled(connected, egui::Button::new(format!("{}  Upload", icons::UPLOAD))).on_hover_text("Choose files to upload here. You can also drag files from Explorer onto this window.").clicked() {
                    for path in pick_files() {
                        let _ = f.handle.tx.send(SftpCmd::Upload { local: path, remote_dir: f.path.clone() });
                    }
                }
                let hid = if f.show_hidden { icons::EYE } else { icons::EYE_SLASH };
                if ui.selectable_label(f.show_hidden, hid).on_hover_text("Show hidden files (names starting with a dot)").clicked() {
                    f.show_hidden = !f.show_hidden;
                }
                ui.add(egui::TextEdit::singleline(&mut f.filter).hint_text(format!("{}  Filter", icons::SEARCH)).desired_width(130.0).margin(Margin::symmetric(8, 4)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if soft_button(ui, "Close").clicked() {
                        actions.push(Action::CloseTab(i));
                    }
                    if !connected && soft_button(ui, "Reconnect").clicked() {
                        actions.push(Action::Reconnect(i));
                    }
                });
            });
        });

    // Transfers
    let shown: Vec<usize> = (0..f.transfers.len()).rev().take(4).collect();
    if !shown.is_empty() {
        let h = 34.0 + 30.0 * shown.len() as f32;
        egui::Panel::bottom("files-transfers")
            .exact_size(h)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(14, 6)))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Transfers").font(theme::semi(13.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Clear finished").clicked() {
                            f.transfers.retain(|t| t.state == TransferState::Running);
                        }
                        if ui.small_button(format!("{}  Open downloads folder", icons::OPEN_OUT)).clicked() {
                            let _ = std::fs::create_dir_all(downloads);
                            open_folder(downloads);
                        }
                    });
                });
                let mut cancel = None;
                for &k in &shown {
                    let t = &f.transfers[k];
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if t.upload { icons::UPLOAD } else { icons::DOWNLOAD }).color(p.sub));
                        ui.add_sized([220.0, 18.0], egui::Label::new(RichText::new(&t.name).size(12.5)).truncate());
                        let frac = if t.total > 0 { t.done as f32 / t.total as f32 } else { 0.0 };
                        match &t.state {
                            TransferState::Running => {
                                ui.add(egui::ProgressBar::new(frac).desired_width(220.0).desired_height(8.0).fill(ACCENT));
                                ui.label(RichText::new(format!("{} of {}", sftp::human_size(t.done), sftp::human_size(t.total))).size(12.0).color(p.sub));
                                if ui.small_button("Cancel").clicked() {
                                    cancel = Some(t.id);
                                }
                            }
                            TransferState::Done(m) => {
                                ui.label(RichText::new(format!("{}  {m}", icons::CHECK_CIRCLE)).size(12.0).color(GOOD));
                            }
                            TransferState::Failed(m) => {
                                ui.add(egui::Label::new(RichText::new(format!("{}  {m}", icons::X_CIRCLE)).size(12.0).color(BAD)).truncate());
                            }
                            TransferState::Cancelled => {
                                ui.label(RichText::new("Cancelled").size(12.0).color(p.faint));
                            }
                        }
                    });
                }
                if let Some(id) = cancel {
                    f.handle.cancel(id);
                }
            });
    }

    egui::CentralPanel::default().frame(Frame::new().fill(p.window).inner_margin(Margin { left: 14, right: 14, top: 2, bottom: 8 })).show(ui, |ui| {
        if let SshStatus::Closed(m) = &f.status {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("File transfer is disconnected").font(theme::semi(16.0)));
                if !m.is_empty() {
                    ui.label(RichText::new(m).color(p.sub));
                }
                ui.add_space(8.0);
                if primary_button(ui, "Reconnect").clicked() {
                    actions.push(Action::Reconnect(i));
                }
            });
            return;
        }
        if !connected || (f.loading && f.entries.is_empty()) {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label(RichText::new(match &f.status { SshStatus::Connecting(m) => m.as_str(), _ => "Loading…" }).color(p.sub));
            });
            return;
        }

        // Column header
        let full = ui.available_width();
        let (cw_size, cw_date, cw_perm) = (90.0, 140.0, 96.0);
        let name_w = (full - cw_size - cw_date - cw_perm - 40.0).max(160.0);
        let (hr, _) = ui.allocate_exact_size(vec2(full, 24.0), Sense::hover());
        let hp = ui.painter();
        let hf = egui::FontId::proportional(11.5);
        let mut x = hr.left() + 36.0;
        hp.text(pos2(x, hr.center().y), egui::Align2::LEFT_CENTER, "Name", hf.clone(), p.faint);
        x += name_w;
        hp.text(pos2(x + cw_size - 8.0, hr.center().y), egui::Align2::RIGHT_CENTER, "Size", hf.clone(), p.faint);
        x += cw_size;
        hp.text(pos2(x + 8.0, hr.center().y), egui::Align2::LEFT_CENTER, "Modified", hf.clone(), p.faint);
        x += cw_date;
        hp.text(pos2(x, hr.center().y), egui::Align2::LEFT_CENTER, "Permissions", hf, p.faint);
        ui.painter().hline(hr.x_range(), hr.bottom(), Stroke::new(1.0, p.line));

        let q = f.filter.trim().to_lowercase();
        let rows: Vec<Entry> = f
            .entries
            .iter()
            .filter(|e| f.show_hidden || !e.name.starts_with('.'))
            .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
            .cloned()
            .collect();
        if rows.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(if f.entries.is_empty() { "This folder is empty" } else { "Nothing matches" }).color(p.sub));
                ui.label(RichText::new("Drag files here from Explorer to upload them.").color(p.faint).size(12.0));
            });
        }
        let mut open: Option<Entry> = None;
        let mut download: Option<Entry> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 30.0, rows.len(), |ui, range| {
            for e in &rows[range] {
                let (r, resp) = ui.allocate_exact_size(vec2(full, 30.0), Sense::click());
                let sel = f.selected.as_deref() == Some(e.name.as_str());
                if sel {
                    ui.painter().rect_filled(r, CornerRadius::same(6), ACCENT2.gamma_multiply(if p.dark { 0.35 } else { 0.18 }));
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, CornerRadius::same(6), p.card_hover);
                }
                let pt = ui.painter();
                let icon = if e.is_dir { icons::FOLDER_SIMPLE } else { icons::FILE_TEXT };
                let icolor = if e.is_dir { ACCENT } else { p.sub };
                pt.text(pos2(r.left() + 12.0, r.center().y), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(16.0), icolor);
                let name = if e.is_link { format!("{} \u{2197}", e.name) } else { e.name.clone() };
                let galley = pt.layout_no_wrap(name, egui::FontId::proportional(13.5), p.text);
                let clip = egui::Rect::from_min_max(pos2(r.left() + 36.0, r.top()), pos2(r.left() + 36.0 + name_w - 12.0, r.bottom()));
                pt.with_clip_rect(clip).galley(pos2(clip.left(), r.center().y - galley.size().y / 2.0), galley, p.text);
                let mut x = r.left() + 36.0 + name_w;
                if !e.is_dir {
                    pt.text(pos2(x + cw_size - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, sftp::human_size(e.size), egui::FontId::proportional(12.5), p.sub);
                }
                x += cw_size;
                if let Some(m) = e.mtime {
                    pt.text(pos2(x + 8.0, r.center().y), egui::Align2::LEFT_CENTER, short_date(m as i64), egui::FontId::proportional(12.5), p.sub);
                }
                x += cw_date;
                if let Some(m) = e.perms {
                    pt.text(pos2(x, r.center().y), egui::Align2::LEFT_CENTER, sftp::perm_string(m), egui::FontId::monospace(11.5), p.faint);
                }
                if resp.clicked() {
                    f.selected = Some(e.name.clone());
                }
                if resp.double_clicked() {
                    open = Some(e.clone());
                }
                resp.context_menu(|ui| {
                    f.selected = Some(e.name.clone());
                    if e.is_dir && ui.button(format!("{}  Open", icons::FOLDER)).clicked() {
                        open = Some(e.clone());
                        ui.close();
                    }
                    if ui.button(format!("{}  Download", icons::DOWNLOAD)).clicked() {
                        download = Some(e.clone());
                        ui.close();
                    }
                    if ui.button(format!("{}  Rename", icons::PENCIL)).clicked() {
                        f.rename = Some((e.name.clone(), e.name.clone()));
                        ui.close();
                    }
                    if ui.button(format!("{}  Copy path", icons::COPY)).clicked() {
                        actions.push(Action::Copy(sftp::join(&f.path, &e.name)));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(RichText::new(format!("{}  Delete", icons::TRASH)).color(BAD)).clicked() {
                        f.confirm_delete = Some((e.name.clone(), e.is_dir));
                        ui.close();
                    }
                });
            }
        });
        if let Some(e) = open {
            if e.is_dir {
                f.go(sftp::join(&f.path, &e.name));
            } else {
                download = Some(e);
            }
        }
        if let Some(e) = download {
            let _ = std::fs::create_dir_all(downloads);
            let _ = f.handle.tx.send(SftpCmd::Download { remote: sftp::join(&f.path, &e.name), is_dir: e.is_dir, local_dir: downloads.to_path_buf() });
        }
        // Keyboard: Enter opens, Backspace goes up, Delete asks to delete.
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing {
            if ui.input(|inp| inp.key_pressed(egui::Key::Backspace)) && f.path != "/" {
                f.go(sftp::parent(&f.path));
            }
            if let Some(name) = f.selected.clone() {
                if let Some(e) = f.entries.iter().find(|e| e.name == name).cloned() {
                    if ui.input(|inp| inp.key_pressed(egui::Key::Delete)) {
                        f.confirm_delete = Some((e.name.clone(), e.is_dir));
                    }
                    if ui.input(|inp| inp.key_pressed(egui::Key::Enter)) && e.is_dir {
                        f.go(sftp::join(&f.path, &e.name));
                    }
                    if ui.input(|inp| inp.key_pressed(egui::Key::F2)) {
                        f.rename = Some((e.name.clone(), e.name.clone()));
                    }
                }
            }
        }

        if hovering {
            let r = ui.max_rect();
            ui.painter().rect_filled(r, CornerRadius::same(12), ACCENT.gamma_multiply(0.18));
            ui.painter().rect_stroke(r.shrink(4.0), CornerRadius::same(12), Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, format!("{}  Drop to upload to {}", icons::UPLOAD, f.path), egui::FontId::proportional(18.0), p.text);
        }
    });

    // Small dialogs for this tab
    let ctx = ui.ctx().clone();
    if let Some(name) = &mut f.new_folder {
        let mut done = None;
        dialog(("new-folder", i), &p).show(&ctx, |ui| {
            ui.set_width(fit_width(ui, 360.0));
            ui.label(RichText::new("New folder").font(theme::semi(16.0)));
            let r = ui.add(egui::TextEdit::singleline(name).hint_text("Folder name").desired_width(f32::INFINITY));
            r.request_focus();
            let enter = ui.input(|inp| inp.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                if primary_button(ui, "Create").clicked() || enter {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() || ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                    done = Some(false);
                }
            });
        });
        if let Some(ok) = done {
            let n = name.trim().to_string();
            if ok && !n.is_empty() && !n.contains('/') {
                let _ = f.handle.tx.send(SftpCmd::Mkdir(sftp::join(&f.path, &n)));
            }
            f.new_folder = None;
        }
    }
    if let Some((old, new)) = &mut f.rename {
        let mut done = None;
        dialog(("rename", i), &p).show(&ctx, |ui| {
            ui.set_width(fit_width(ui, 380.0));
            ui.label(RichText::new(format!("Rename {old}")).font(theme::semi(16.0)));
            let r = ui.add(egui::TextEdit::singleline(new).desired_width(f32::INFINITY));
            r.request_focus();
            let enter = ui.input(|inp| inp.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                if primary_button(ui, "Rename").clicked() || enter {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() || ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                    done = Some(false);
                }
            });
        });
        if let Some(ok) = done {
            let n = new.trim().to_string();
            if ok && !n.is_empty() && n != *old && !n.contains('/') {
                let _ = f.handle.tx.send(SftpCmd::Rename(sftp::join(&f.path, old), sftp::join(&f.path, &n)));
            }
            f.rename = None;
        }
    }
    if let Some((name, is_dir)) = f.confirm_delete.clone() {
        let mut done = None;
        dialog(("del", i), &p).show(&ctx, |ui| {
            ui.set_width(fit_width(ui, 380.0));
            ui.label(RichText::new(format!("Delete {name}?")).font(theme::semi(16.0)));
            ui.label(
                RichText::new(if is_dir {
                    "The folder and everything inside it are deleted on the device. This can't be undone."
                } else {
                    "The file is deleted on the device. This can't be undone."
                })
                .color(p.sub),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Delete").color(Color32::WHITE)).fill(BAD)).clicked() {
                    done = Some(true);
                }
                if soft_button(ui, "Cancel").clicked() || ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                    done = Some(false);
                }
            });
        });
        if let Some(ok) = done {
            if ok {
                let _ = f.handle.tx.send(SftpCmd::Delete { path: sftp::join(&f.path, &name), is_dir });
            }
            f.confirm_delete = None;
        }
    }
}

/// Native "choose files" dialog on Windows and macOS. Elsewhere, drag and drop is the way in.
#[cfg(any(windows, target_os = "macos"))]
fn pick_files() -> Vec<PathBuf> {
    rfd::FileDialog::new().set_title("Upload to the device").pick_files().unwrap_or_default()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn pick_files() -> Vec<PathBuf> {
    match std::env::var("RR_PICK") {
        Ok(p) => vec![PathBuf::from(p)],
        Err(_) => Vec::new(),
    }
}

/// "12 Mar 2026 14:05" in local time (UTC if the zone can't be read).
fn short_date(ts: i64) -> String {
    let (y, mo, d, h, mi) = civil(ts + local_offset_secs());
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{d} {} {y} {h:02}:{mi:02}", M[(mo - 1) as usize])
}

fn civil(ts: i64) -> (i64, u32, u32, u32, u32) {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d, (secs / 3600) as u32, ((secs % 3600) / 60) as u32)
}

#[cfg(windows)]
fn local_offset_secs() -> i64 {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut tz: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let r = unsafe { GetTimeZoneInformation(&mut tz) };
    let mut bias = tz.Bias;
    if r == 2 {
        bias += tz.DaylightBias;
    } else {
        bias += tz.StandardBias;
    }
    -(bias as i64) * 60
}

#[cfg(not(windows))]
fn local_offset_secs() -> i64 {
    0
}
