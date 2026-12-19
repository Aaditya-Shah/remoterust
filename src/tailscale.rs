//! Reads the Tailscale device list from the local `tailscale` command, if it is installed.

use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct Peer {
    pub hostname: String,
    pub dns_name: String,
    pub ip: String,
    pub os: String,
    pub online: bool,
    pub is_self: bool,
    /// Some(true): a direct link; Some(false): traffic goes through a Tailscale relay (DERP),
    /// which adds delay; None: not known yet (no traffic since Tailscale started).
    pub direct: Option<bool>,
    /// The relay region, such as "blr" or "sin".
    pub relay: String,
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "Self")]
    me: Option<RawPeer>,
    #[serde(rename = "Peer", default)]
    peers: HashMap<String, RawPeer>,
    #[serde(rename = "BackendState", default)]
    backend_state: String,
}

#[derive(Deserialize)]
struct RawPeer {
    #[serde(rename = "HostName", default)]
    host_name: String,
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "OS", default)]
    os: String,
    #[serde(rename = "TailscaleIPs", default)]
    ips: Vec<String>,
    #[serde(rename = "Online", default)]
    online: bool,
    #[serde(rename = "CurAddr", default)]
    cur_addr: String,
    #[serde(rename = "Relay", default)]
    relay: String,
    #[serde(rename = "RxBytes", default)]
    rx_bytes: u64,
}

pub struct Snapshot {
    pub running: bool,
    pub peers: Vec<Peer>,
}

fn convert(raw: RawPeer, is_self: bool) -> Peer {
    let ip = raw
        .ips
        .iter()
        .find(|i| i.contains('.'))
        .or(raw.ips.first())
        .cloned()
        .unwrap_or_default();
    Peer {
        hostname: raw.host_name,
        dns_name: raw.dns_name.trim_end_matches('.').to_string(),
        ip,
        os: raw.os,
        online: raw.online || is_self,
        is_self,
        direct: if is_self {
            Some(true)
        } else if !raw.cur_addr.is_empty() {
            Some(true)
        } else if raw.online && raw.rx_bytes > 0 && !raw.relay.is_empty() {
            Some(false)
        } else {
            None
        },
        relay: raw.relay,
    }
}

pub fn parse(json: &str) -> anyhow::Result<Snapshot> {
    let st: Status = serde_json::from_str(json)?;
    let mut peers: Vec<Peer> = st.peers.into_values().map(|p| convert(p, false)).collect();
    if let Some(me) = st.me {
        peers.push(convert(me, true));
    }
    peers.sort_by(|a, b| b.online.cmp(&a.online).then(a.hostname.to_lowercase().cmp(&b.hostname.to_lowercase())));
    Ok(Snapshot {
        running: st.backend_state == "Running",
        peers,
    })
}

fn binary() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        for p in [
            r"C:\Program Files\Tailscale\tailscale.exe",
            r"C:\Program Files (x86)\Tailscale\tailscale.exe",
        ] {
            if std::path::Path::new(p).exists() {
                return p.into();
            }
        }
    }
    "tailscale".into()
}

impl Snapshot {
    /// The peer a saved address points at: its Tailscale IP, MagicDNS name or host name.
    pub fn peer_for(&self, address: &str) -> Option<&Peer> {
        let a = address.trim().trim_end_matches('.').to_lowercase();
        if a.is_empty() {
            return None;
        }
        self.peers.iter().find(|p| {
            p.ip == a || p.dns_name.to_lowercase() == a || p.hostname.to_lowercase() == a || p.dns_name.to_lowercase().split('.').next() == Some(a.as_str())
        })
    }
}

/// Run `tailscale status --json`. Returns None when Tailscale isn't installed.
pub fn status() -> Option<anyhow::Result<Snapshot>> {
    let mut cmd = std::process::Command::new(binary());
    cmd.args(["status", "--json"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(e.into())),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if text.trim().is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Some(Err(anyhow::anyhow!("{}", err.trim())));
    }
    Some(parse(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_json() {
        let json = r#"{
          "BackendState": "Running",
          "Self": {"HostName": "studio-win11", "DNSName": "studio-win11.tail.ts.net.", "OS": "windows", "TailscaleIPs": ["100.101.42.18", "fd7a::1"], "Online": true},
          "Peer": {
            "k1": {"HostName": "home-server", "DNSName": "home-server.tail.ts.net.", "OS": "linux", "TailscaleIPs": ["100.83.17.201"], "Online": true, "CurAddr": "", "Relay": "blr", "RxBytes": 52000},
            "k2": {"HostName": "pixel-8", "DNSName": "", "OS": "android", "TailscaleIPs": ["100.96.233.12"], "Online": false}
          }
        }"#;
        let s = parse(json).unwrap();
        assert!(s.running);
        assert_eq!(s.peers.len(), 3);
        assert!(!s.peers.last().unwrap().online, "offline peers sort last");
        let me = s.peers.iter().find(|p| p.is_self).unwrap();
        let server = s.peers.iter().find(|p| p.hostname == "home-server").unwrap();
        assert_eq!(server.direct, Some(false));
        assert_eq!(server.relay, "blr");
        assert_eq!(me.ip, "100.101.42.18");
        assert_eq!(me.dns_name, "studio-win11.tail.ts.net");
    }
}
