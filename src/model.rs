//! The data RemoteRust keeps: devices, groups, snippets, known host keys and settings.
//!
//! Everything here lives inside the encrypted vault (see `vault.rs`), so secrets such as
//! passwords and private keys are never written to disk in plain text.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DeviceOs {
    #[default]
    Linux,
    Ubuntu,
    Debian,
    RaspberryPi,
    Windows,
    MacOs,
    Android,
    Server,
    Router,
    Other,
    Windows11,
    Kali,
    Ios,
}

impl DeviceOs {
    pub const ALL: [DeviceOs; 13] = [
        DeviceOs::Linux,
        DeviceOs::Ubuntu,
        DeviceOs::Debian,
        DeviceOs::Kali,
        DeviceOs::RaspberryPi,
        DeviceOs::Windows,
        DeviceOs::Windows11,
        DeviceOs::MacOs,
        DeviceOs::Android,
        DeviceOs::Ios,
        DeviceOs::Server,
        DeviceOs::Router,
        DeviceOs::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DeviceOs::Linux => "Linux",
            DeviceOs::Ubuntu => "Ubuntu",
            DeviceOs::Debian => "Debian",
            DeviceOs::RaspberryPi => "Raspberry Pi",
            DeviceOs::Windows => "Windows",
            DeviceOs::MacOs => "macOS",
            DeviceOs::Android => "Android",
            DeviceOs::Server => "Server",
            DeviceOs::Router => "Router",
            DeviceOs::Other => "Other",
            DeviceOs::Windows11 => "Windows 11",
            DeviceOs::Kali => "Kali Linux",
            DeviceOs::Ios => "iOS",
        }
    }

    /// Short glyph drawn inside the device badge.
    pub fn glyph(self) -> &'static str {
        match self {
            DeviceOs::Linux => crate::icons::LINUX,
            DeviceOs::Ubuntu => "U",
            DeviceOs::Debian => "D",
            DeviceOs::RaspberryPi => "π",
            DeviceOs::Windows => crate::icons::WINDOWS,
            DeviceOs::MacOs => crate::icons::APPLE,
            DeviceOs::Android => crate::icons::ANDROID,
            DeviceOs::Server => crate::icons::SERVER,
            DeviceOs::Router => crate::icons::WIFI,
            DeviceOs::Other => crate::icons::DESKTOP,
            DeviceOs::Windows11 => crate::icons::WINDOWS,
            DeviceOs::Kali => "K",
            DeviceOs::Ios => crate::icons::APPLE,
        }
    }

    /// Badge colour (r, g, b).
    pub fn tint(self) -> (u8, u8, u8) {
        match self {
            DeviceOs::Linux => (245, 166, 35),
            DeviceOs::Ubuntu => (233, 84, 32),
            DeviceOs::Debian => (215, 10, 83),
            DeviceOs::RaspberryPi => (197, 26, 74),
            DeviceOs::Windows => (0, 120, 212),
            DeviceOs::MacOs => (142, 142, 147),
            DeviceOs::Android => (61, 220, 132),
            DeviceOs::Server => (94, 92, 230),
            DeviceOs::Router => (48, 176, 199),
            DeviceOs::Other => (120, 120, 128),
            DeviceOs::Windows11 => (0, 103, 192),
            DeviceOs::Kali => (37, 125, 220),
            DeviceOs::Ios => (10, 132, 255),
        }
    }

    pub fn guess(os_text: &str) -> DeviceOs {
        let t = os_text.to_ascii_lowercase();
        if t.contains("windows 11") {
            DeviceOs::Windows11
        } else if t.contains("windows") {
            DeviceOs::Windows
        } else if t.contains("android") {
            DeviceOs::Android
        } else if t.contains("ios") || t.contains("iphone") || t.contains("ipad") {
            DeviceOs::Ios
        } else if t.contains("mac") || t.contains("darwin") {
            DeviceOs::MacOs
        } else if t.contains("kali") {
            DeviceOs::Kali
        } else if t.contains("raspbian") || t.contains("raspberry") {
            DeviceOs::RaspberryPi
        } else if t.contains("ubuntu") {
            DeviceOs::Ubuntu
        } else if t.contains("debian") {
            DeviceOs::Debian
        } else if t.contains("linux") {
            DeviceOs::Linux
        } else {
            DeviceOs::Other
        }
    }

    /// Whether this kind of device usually speaks RDP rather than SSH first.
    pub fn prefers_rdp(self) -> bool {
        matches!(self, DeviceOs::Windows | DeviceOs::Windows11)
    }
}

/// Which address to dial when a device has both a LAN/public address and a Tailscale address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AddressPref {
    #[default]
    Auto,
    Host,
    Tailscale,
}

/// How a remote desktop trades picture quality for speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RdpSpeed {
    /// Full colour and effects: for a fast home network.
    Best,
    /// Compressed, no wallpaper or window animations: good over Tailscale and the internet.
    #[default]
    Balanced,
    /// Fewer colours, no themes: for slow or relayed links.
    Fastest,
}

impl RdpSpeed {
    pub fn label(self) -> &'static str {
        match self {
            RdpSpeed::Best => "Best picture",
            RdpSpeed::Balanced => "Balanced",
            RdpSpeed::Fastest => "Fastest",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RdpScaling {
    /// Ask the server to match the tab size, and follow it when the tab is resized.
    #[default]
    FitToWindow,
    /// Keep the remote resolution and scale the picture to fit.
    ScalePicture,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: Uuid,
    pub name: String,
    pub os: DeviceOs,
    pub group: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub notes: String,

    // Network
    pub host: String,
    pub tailscale: String,
    pub address_pref: AddressPref,
    pub ssh_port: u16,
    pub rdp_port: u16,
    pub ssh_enabled: bool,
    pub rdp_enabled: bool,

    // Credentials (stored only inside the encrypted vault)
    pub username: String,
    pub password: String,
    pub sudo_password: String,
    pub root_password: String,
    /// Id of a key in `Db::keys`, used for SSH public key sign-in.
    pub ssh_key: Option<Uuid>,
    pub rdp_username: String,
    pub rdp_password: String,
    pub rdp_domain: String,

    // Behaviour
    pub auto_sudo: bool,
    pub open_as_root: bool,
    pub startup_command: String,
    pub rdp_scaling: RdpScaling,
    pub rdp_width: u16,
    pub rdp_height: u16,
    pub rdp_clipboard: bool,
    pub rdp_speed: RdpSpeed,
    /// A small picture of the remote desktop from the last session (PNG, base64), for the card.
    pub thumb: String,
    pub thumb_at: Option<i64>,
    /// The last lines of the terminal from the last SSH session, for the card.
    pub preview: Vec<String>,
    pub keepalive: bool,

    pub last_used: Option<i64>,
    pub use_count: u32,

    /// Saved port forwards for this device.
    pub tunnels: Vec<Tunnel>,
    /// Reach this device's shared desktop by RemoteRust ID through your Cloudflare relay
    /// (9 digits; empty = connect directly).
    pub relay_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TunnelKind {
    /// A port on this PC that leads to host:port as seen from the device (ssh -L).
    #[default]
    Local,
    /// A SOCKS5 proxy on this PC whose traffic leaves from the device (ssh -D).
    Socks,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tunnel {
    pub id: Uuid,
    pub name: String,
    pub kind: TunnelKind,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
}

impl Default for Tunnel {
    fn default() -> Self {
        Self { id: Uuid::new_v4(), name: String::new(), kind: TunnelKind::Local, local_port: 8080, remote_host: "localhost".into(), remote_port: 80 }
    }
}

impl Tunnel {
    /// "localhost:8080 → localhost:80" style summary.
    pub fn summary(&self) -> String {
        match self.kind {
            TunnelKind::Local => format!("localhost:{} \u{2192} {}:{}", self.local_port, self.remote_host.trim(), self.remote_port),
            TunnelKind::Socks => format!("SOCKS proxy on localhost:{}", self.local_port),
        }
    }

    pub fn problem(&self) -> Option<&'static str> {
        if self.local_port == 0 {
            return Some("Pick a local port.");
        }
        if self.kind == TunnelKind::Local {
            if self.remote_host.trim().is_empty() {
                return Some("Enter the address to reach from the device (often localhost).");
            }
            if self.remote_port == 0 {
                return Some("Pick the port to reach on the device side.");
            }
        }
        None
    }
}

impl Default for Device {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            os: DeviceOs::Linux,
            group: String::new(),
            tags: Vec::new(),
            favorite: false,
            notes: String::new(),
            host: String::new(),
            tailscale: String::new(),
            address_pref: AddressPref::Auto,
            ssh_port: 22,
            rdp_port: 3389,
            ssh_enabled: true,
            rdp_enabled: true,
            username: String::new(),
            password: String::new(),
            sudo_password: String::new(),
            root_password: String::new(),
            ssh_key: None,
            rdp_username: String::new(),
            rdp_password: String::new(),
            rdp_domain: String::new(),
            auto_sudo: false,
            open_as_root: false,
            startup_command: String::new(),
            rdp_scaling: RdpScaling::FitToWindow,
            rdp_width: 1600,
            rdp_height: 900,
            rdp_clipboard: true,
            rdp_speed: RdpSpeed::Balanced,
            thumb: String::new(),
            thumb_at: None,
            preview: Vec::new(),
            keepalive: true,
            last_used: None,
            use_count: 0,
            tunnels: Vec::new(),
            relay_id: String::new(),
        }
    }
}

/// Turn what people paste into an address field into a plain host name or IP:
/// drops `http://` and other prefixes, `user@`, a path, brackets and a `:port`.
/// Returns the host and the port that was cut off, if any.
pub fn clean_address(raw: &str) -> (String, Option<u16>) {
    let mut a = raw.trim();
    if let Some(i) = a.find("://") {
        a = &a[i + 3..];
    }
    if let Some(i) = a.find(['/', '?', '#']) {
        a = &a[..i];
    }
    if let Some(i) = a.rfind('@') {
        a = &a[i + 1..];
    }
    // [v6]:port or [v6]
    if let Some(rest) = a.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let host = &rest[..end];
            let port = rest[end + 1..].strip_prefix(':').and_then(|p| p.parse().ok());
            return (host.to_string(), port);
        }
    }
    // host:port, but leave bare IPv6 (several colons) alone
    if a.matches(':').count() == 1 {
        let (h, p) = a.split_once(':').unwrap();
        return (h.trim_end_matches('.').to_string(), p.parse().ok());
    }
    (a.trim_end_matches('.').to_string(), None)
}

impl Device {
    /// The address to dial, following the device's preference.
    pub fn dial_address(&self) -> String {
        let host_c = clean_address(&self.host).0;
        let ts_c = clean_address(&self.tailscale).0;
        let host = host_c.as_str();
        let ts = ts_c.as_str();
        match self.address_pref {
            AddressPref::Host if !host.is_empty() => host.to_string(),
            AddressPref::Tailscale if !ts.is_empty() => ts.to_string(),
            _ => {
                if !ts.is_empty() {
                    ts.to_string()
                } else {
                    host.to_string()
                }
            }
        }
    }

    /// Every address worth trying, preferred first, without duplicates.
    pub fn addresses(&self) -> Vec<String> {
        let mut out = vec![self.dial_address()];
        let (ts, host) = (clean_address(&self.tailscale).0, clean_address(&self.host).0);
        for a in [ts.as_str(), host.as_str()] {
            if !a.is_empty() && !out.iter().any(|x| x == a) {
                out.push(a.to_string());
            }
        }
        out.retain(|a| !a.is_empty());
        out
    }

    pub fn rdp_user(&self) -> &str {
        if self.rdp_username.trim().is_empty() {
            &self.username
        } else {
            &self.rdp_username
        }
    }

    pub fn rdp_pass(&self) -> &str {
        if self.rdp_password.is_empty() {
            &self.password
        } else {
            &self.rdp_password
        }
    }

    /// The password to answer a `sudo` prompt with.
    pub fn sudo_secret(&self) -> &str {
        if self.sudo_password.is_empty() {
            &self.password
        } else {
            &self.sudo_password
        }
    }

    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            self.dial_address()
        } else {
            self.name.clone()
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        [
            self.name.as_str(),
            self.host.as_str(),
            self.tailscale.as_str(),
            self.group.as_str(),
            self.username.as_str(),
            self.os.label(),
        ]
        .iter()
        .any(|f| f.to_lowercase().contains(&q))
            || self.tags.iter().any(|t| t.to_lowercase().contains(&q))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SshKey {
    pub id: Uuid,
    pub name: String,
    /// OpenSSH private key text.
    pub private_pem: String,
    pub passphrase: String,
    pub public_openssh: String,
    pub created: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snippet {
    pub id: Uuid,
    pub name: String,
    pub command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnownHost {
    /// "host:port"
    pub endpoint: String,
    pub algorithm: String,
    /// SHA256 fingerprint, as OpenSSH prints it.
    pub fingerprint: String,
    pub added: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub terminal_font_size: f32,
    pub scrollback: usize,
    pub copy_on_select: bool,
    pub confirm_close_tab: bool,
    pub auto_lock_minutes: u32,
    pub status_checks: bool,
    pub ui_scale: f32,
    /// Where downloads from the file browser go. Empty = the Downloads folder.
    pub download_dir: String,
    /// In a remote desktop, send the Windows key, Alt+Tab and the like to the remote computer.
    pub grab_system_keys: bool,
    /// Keep a small picture of each desktop and the last terminal lines for the device cards.
    pub save_previews: bool,
    /// The first-run tour has been seen (or skipped).
    pub tour_done: bool,
    /// Your own RemoteRust relay on Cloudflare (for connect by ID), e.g. https://remoterust-relay.name.workers.dev
    pub relay_url: String,
}

impl Settings {
    pub fn downloads(&self) -> std::path::PathBuf {
        if !self.download_dir.trim().is_empty() {
            return std::path::PathBuf::from(self.download_dir.trim());
        }
        directories::UserDirs::new()
            .and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
            .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().join("Downloads")))
            .unwrap_or_else(|| std::env::temp_dir())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Dark,
            terminal_font_size: 14.0,
            scrollback: 10_000,
            copy_on_select: true,
            confirm_close_tab: true,
            auto_lock_minutes: 0,
            status_checks: true,
            ui_scale: 1.0,
            download_dir: String::new(),
            grab_system_keys: true,
            save_previews: true,
            tour_done: false,
            relay_url: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Db {
    pub version: u32,
    pub devices: Vec<Device>,
    pub keys: Vec<SshKey>,
    pub snippets: Vec<Snippet>,
    pub known_hosts: Vec<KnownHost>,
    pub settings: Settings,
    /// "Share this PC" settings, including this PC's own certificate.
    pub host: HostSettings,
    /// Keyboard and mouse sharing between PCs.
    pub kvm: KvmSettings,
}

/// Which side of this PC's screen the other PC sits on.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ScreenSide {
    Left,
    #[default]
    Right,
    Above,
    Below,
}

impl ScreenSide {
    pub const ALL: [ScreenSide; 4] = [ScreenSide::Left, ScreenSide::Right, ScreenSide::Above, ScreenSide::Below];
    pub fn label(self) -> &'static str {
        match self {
            ScreenSide::Left => "Left",
            ScreenSide::Right => "Right",
            ScreenSide::Above => "Above",
            ScreenSide::Below => "Below",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct KvmSettings {
    /// Where the other PC sits, seen from this one.
    pub side: ScreenSide,
    /// The other PC's address, as last typed or picked.
    pub address: String,
    pub share_clipboard: bool,
    /// The code other PCs type to use this PC's screen.
    pub code: String,
}

impl Default for KvmSettings {
    fn default() -> Self {
        Self { side: ScreenSide::Right, address: String::new(), share_clipboard: true, code: String::new() }
    }
}

/// Who may reach this PC while it is shared.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum HostReach {
    /// Devices on the same Tailscale network (100.64.0.0/10 and Tailscale's IPv6 range).
    #[default]
    Tailscale,
    /// Tailscale plus home and office networks (private addresses).
    HomeNetwork,
    /// Only this PC itself, for trying it out.
    ThisPc,
    /// Any address that can reach the port.
    Anyone,
}

impl HostReach {
    pub fn label(self) -> &'static str {
        match self {
            HostReach::Tailscale => "My Tailscale devices",
            HostReach::HomeNetwork => "Tailscale and my home network",
            HostReach::ThisPc => "Only this PC (for trying it out)",
            HostReach::Anyone => "Anyone who can reach this PC",
        }
    }

    /// Whether a client at `ip` may even try to sign in.
    pub fn allows(self, ip: std::net::IpAddr) -> bool {
        use std::net::IpAddr;
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        };
        if ip.is_loopback() {
            return true;
        }
        let tailscale = match ip {
            IpAddr::V4(v4) => {
                let o = v4.octets();
                o[0] == 100 && (o[1] & 0xC0) == 64
            }
            IpAddr::V6(v6) => {
                let s = v6.segments();
                s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
            }
        };
        let private = match ip {
            IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
            IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
        };
        match self {
            HostReach::ThisPc => false,
            HostReach::Tailscale => tailscale,
            HostReach::HomeNetwork => tailscale || private,
            HostReach::Anyone => true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HostSettings {
    pub port: u16,
    pub reach: HostReach,
    /// User name the other person types.
    pub user: String,
    /// Access code (the password they type).
    pub code: String,
    /// Show "Allow / Deny" before each connection.
    pub ask_each_time: bool,
    /// Let the other person use this PC's mouse and keyboard (otherwise view only).
    pub allow_control: bool,
    /// This PC's self-made certificate and key (DER, base64), made on first use.
    pub cert_b64: String,
    pub key_b64: String,
    /// Who connected to this PC and when, newest last (kept to the last 50).
    pub history: Vec<ShareRecord>,
    /// While sharing, also wait for guests by ID on your relay.
    pub relay: bool,
    /// This PC's ID on the relay (9 digits) and the secret that proves it owns it.
    pub relay_id: String,
    pub relay_key: String,
    /// While sharing, let RemoteRust on the same Wi-Fi or hotspot find this PC.
    pub nearby: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct ShareRecord {
    pub at: i64,
    pub peer: String,
    pub client: String,
    pub seconds: u64,
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            port: 3390,
            reach: HostReach::Tailscale,
            user: "remoterust".into(),
            code: String::new(),
            ask_each_time: true,
            allow_control: true,
            cert_b64: String::new(),
            key_b64: String::new(),
            history: Vec::new(),
            relay: false,
            relay_id: String::new(),
            relay_key: String::new(),
            nearby: false,
        }
    }
}

/// A fresh access code like "k7qm-4xpz-9hd2" (about 60 bits, no look-alike characters).
pub fn new_access_code() -> String {
    use rand::Rng;
    const A: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut r = rand::thread_rng();
    let mut s = String::new();
    for i in 0..12 {
        if i > 0 && i % 4 == 0 {
            s.push('-');
        }
        s.push(A[r.gen_range(0..A.len())] as char);
    }
    s
}

impl Db {
    pub fn new() -> Self {
        let mut db = Db {
            version: 1,
            ..Default::default()
        };
        db.snippets = default_snippets();
        db
    }

    pub fn device(&self, id: Uuid) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    pub fn device_mut(&mut self, id: Uuid) -> Option<&mut Device> {
        self.devices.iter_mut().find(|d| d.id == id)
    }

    pub fn key(&self, id: Uuid) -> Option<&SshKey> {
        self.keys.iter().find(|k| k.id == id)
    }

    pub fn groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self
            .devices
            .iter()
            .map(|d| d.group.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();
        g.sort_by_key(|s| s.to_lowercase());
        g.dedup();
        g
    }

    pub fn known_host(&self, endpoint: &str) -> Option<&KnownHost> {
        self.known_hosts.iter().find(|k| k.endpoint == endpoint)
    }

    pub fn upsert_device(&mut self, device: Device) {
        if let Some(d) = self.device_mut(device.id) {
            *d = device;
        } else {
            self.devices.push(device);
        }
    }
}

fn default_snippets() -> Vec<Snippet> {
    [
        ("System overview", "uptime && free -h && df -h /"),
        ("Update packages (apt)", "sudo apt update && sudo apt -y upgrade"),
        ("Top processes", "top -b -n 1 | head -20"),
        ("Disk usage here", "du -sh * | sort -h"),
        ("Listening ports", "sudo ss -tulpn"),
        ("Tailscale status", "tailscale status"),
        ("Restart xrdp", "sudo systemctl restart xrdp"),
        ("Pi temperature", "vcgencmd measure_temp"),
    ]
    .into_iter()
    .map(|(n, c)| Snippet {
        id: Uuid::new_v4(),
        name: n.into(),
        command: c.into(),
    })
    .collect()
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_reach_rules() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        assert!(HostReach::Tailscale.allows(ip("100.101.42.18")));
        assert!(!HostReach::Tailscale.allows(ip("192.168.50.12")));
        assert!(!HostReach::Tailscale.allows(ip("100.200.1.1")));
        assert!(HostReach::Tailscale.allows(ip("fd7a:115c:a1e0::1")));
        assert!(HostReach::Tailscale.allows(ip("::ffff:100.83.17.201")));
        assert!(HostReach::HomeNetwork.allows(ip("192.168.50.12")));
        assert!(HostReach::HomeNetwork.allows(ip("10.0.0.5")));
        assert!(!HostReach::HomeNetwork.allows(ip("8.8.8.8")));
        assert!(HostReach::Anyone.allows(ip("8.8.8.8")));
        assert!(HostReach::ThisPc.allows(ip("127.0.0.1")));
        assert!(!HostReach::ThisPc.allows(ip("100.101.42.18")));
    }

    #[test]
    fn access_codes_look_right() {
        let a = new_access_code();
        let b = new_access_code();
        assert_eq!(a.len(), 14);
        assert_eq!(a.matches('-').count(), 2);
        assert_ne!(a, b);
        assert!(!a.contains('l') && !a.contains('0') && !a.contains('o') && !a.contains('1'));
    }

    #[test]
    fn dial_prefers_tailscale_on_auto() {
        let d = Device {
            host: "192.168.1.5".into(),
            tailscale: "100.83.17.201".into(),
            ..Default::default()
        };
        assert_eq!(d.dial_address(), "100.83.17.201");
        assert_eq!(d.addresses(), vec!["100.83.17.201", "192.168.1.5"]);
        let d2 = Device {
            address_pref: AddressPref::Host,
            ..d
        };
        assert_eq!(d2.dial_address(), "192.168.1.5");
    }

    #[test]
    fn sudo_falls_back_to_login_password() {
        let mut d = Device {
            password: "login".into(),
            ..Default::default()
        };
        assert_eq!(d.sudo_secret(), "login");
        d.sudo_password = "sudo".into();
        assert_eq!(d.sudo_secret(), "sudo");
    }

    #[test]
    fn addresses_are_cleaned() {
        assert_eq!(clean_address("http://100.83.17.201"), ("100.83.17.201".into(), None));
        assert_eq!(clean_address(" https://pi.local:8080/admin "), ("pi.local".into(), Some(8080)));
        assert_eq!(clean_address("ssh://root@10.0.0.5:2222"), ("10.0.0.5".into(), Some(2222)));
        assert_eq!(clean_address("[fd7a::1]:3389"), ("fd7a::1".into(), Some(3389)));
        assert_eq!(clean_address("fd7a:115c:a1e0::5a1:2b3c"), ("fd7a:115c:a1e0::5a1:2b3c".into(), None));
        assert_eq!(clean_address("home-server.example.ts.net."), ("home-server.example.ts.net".into(), None));
        let mut d = Device::default();
        d.host = "http://100.83.17.201".into();
        assert_eq!(d.dial_address(), "100.83.17.201");
    }

    #[test]
    fn os_guess() {
        assert_eq!(DeviceOs::guess("Windows 11 26H2"), DeviceOs::Windows11);
        assert_eq!(DeviceOs::guess("Windows 10"), DeviceOs::Windows);
        assert_eq!(DeviceOs::guess("iOS 19"), DeviceOs::Ios);
        assert_eq!(DeviceOs::guess("Kali GNU/Linux Rolling"), DeviceOs::Kali);
        assert_eq!(DeviceOs::guess("linux"), DeviceOs::Linux);
        assert_eq!(DeviceOs::guess("Android 16"), DeviceOs::Android);
    }

    #[test]
    fn search_matches_tags_and_ip() {
        let d = Device {
            name: "home-server".into(),
            tailscale: "100.83.17.201".into(),
            tags: vec!["prod".into()],
            ..Default::default()
        };
        assert!(d.matches("HOME-SERVER"));
        assert!(d.matches("100.83"));
        assert!(d.matches("prod"));
        assert!(!d.matches("raspberry"));
    }
}
