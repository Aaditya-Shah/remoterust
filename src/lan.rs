//! "Same Wi-Fi or hotspot": PCs that share find each other on the local network, with no
//! relay and no internet needed.
//!
//! A sharing PC answers on UDP port 47231 and also announces itself there every few seconds.
//! Another RemoteRust asks with a broadcast and lists whoever answers. Only the PC's name, its
//! ID and the Remote Desktop port are sent; never the user name or the access code, which the
//! guest still has to type (and the person at the PC still approves).

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PORT: u16 = 47231;
const MAGIC: &str = "remoterust-lan-1";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct Packet {
    rr: String,
    /// "ask" (looking for PCs) or "here" (a sharing PC).
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    port: u16,
    /// Port for keyboard and mouse sharing (0 when that's off).
    #[serde(default)]
    kvm: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nearby {
    pub name: String,
    pub id: String,
    pub ip: Ipv4Addr,
    /// Remote Desktop port (0 when this entry is only keyboard and mouse sharing).
    pub port: u16,
    /// Keyboard and mouse sharing port (0 when that's off).
    pub kvm: u16,
    pub seen: Instant,
}

fn socket() -> std::io::Result<UdpSocket> {
    let s = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?;
    s.set_broadcast(true)?;
    Ok(s)
}

/// Addresses to broadcast to: the global broadcast plus each local /24's broadcast address
/// (some phone hotspots drop 255.255.255.255).
fn broadcast_targets() -> Vec<SocketAddr> {
    let mut v = vec![SocketAddr::from((Ipv4Addr::BROADCAST, PORT))];
    if let Some(std::net::IpAddr::V4(ip)) = crate::host::lan_ip() {
        let o = ip.octets();
        v.push(SocketAddr::from((Ipv4Addr::new(o[0], o[1], o[2], 255), PORT)));
    }
    // Loopback too, so two copies on one PC (and the tests) find each other.
    v.push(SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)));
    v
}

// ---------------------------------------------------------------- sharing side

/// Answers "who's there?" and announces this PC while sharing. Stops when dropped.
pub struct Announcer {
    stop: Arc<AtomicBool>,
}

impl Drop for Announcer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn announce(name: String, id: String, port: u16) -> std::io::Result<Announcer> {
    announce_packet(Packet { rr: MAGIC.into(), kind: "here".into(), name, id, port, kvm: 0 })
}

/// Announces that this PC lets another PC's keyboard and mouse use it.
pub fn announce_kvm(name: String, kvm: u16) -> std::io::Result<Announcer> {
    announce_packet(Packet { rr: MAGIC.into(), kind: "here".into(), name, id: String::new(), port: 0, kvm })
}

fn announce_packet(packet: Packet) -> std::io::Result<Announcer> {
    // Listen on the well-known port for questions (shared with other listeners on this PC).
    let listen = bind_shared(PORT)?;
    listen.set_read_timeout(Some(Duration::from_millis(500)))?;
    let out = socket()?;
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let here = serde_json::to_vec(&packet).unwrap_or_default();
    std::thread::Builder::new().name("rr-lan-announce".into()).spawn(move || {
        let mut last = Instant::now() - Duration::from_secs(10);
        let mut buf = [0u8; 1500];
        while !s2.load(Ordering::Relaxed) {
            if last.elapsed() > Duration::from_secs(3) {
                for t in broadcast_targets() {
                    let _ = out.send_to(&here, t);
                }
                last = Instant::now();
            }
            if let Ok((n, from)) = listen.recv_from(&mut buf) {
                if let Ok(p) = serde_json::from_slice::<Packet>(&buf[..n]) {
                    if p.rr == MAGIC && p.kind == "ask" {
                        let _ = out.send_to(&here, from);
                    }
                }
            }
        }
    })?;
    Ok(Announcer { stop })
}

fn bind_shared(port: u16) -> std::io::Result<UdpSocket> {
    // SO_REUSEADDR so the finder and the announcer (and two app windows) can share the port.
    let sock = socket2_bind(port)?;
    sock.set_broadcast(true)?;
    Ok(sock)
}

#[cfg(unix)]
fn socket2_bind(port: u16) -> std::io::Result<UdpSocket> {
    use std::os::fd::FromRawFd;
    unsafe {
        let fd = libc_socket()?;
        let one: i32 = 1;
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one as *const i32 as *const _, 4);
        setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one as *const i32 as *const _, 4);
        #[cfg(target_os = "macos")]
        let addr = SockAddrIn { len_family: u16::from_ne_bytes([16, AF_INET as u8]), port: port.to_be(), addr: 0, zero: [0; 8] };
        #[cfg(not(target_os = "macos"))]
        let addr = SockAddrIn { family: AF_INET as _, port: port.to_be(), addr: 0, zero: [0; 8] };
        if bind(fd, &addr as *const SockAddrIn as *const _, std::mem::size_of::<SockAddrIn>() as u32) != 0 {
            let e = std::io::Error::last_os_error();
            close(fd);
            return Err(e);
        }
        Ok(UdpSocket::from_raw_fd(fd))
    }
}

#[cfg(unix)]
#[repr(C)]
struct SockAddrIn {
    #[cfg(target_os = "macos")]
    len_family: u16,
    #[cfg(not(target_os = "macos"))]
    family: u16,
    port: u16,
    addr: u32,
    zero: [u8; 8],
}

#[cfg(unix)]
const AF_INET: i32 = 2;
#[cfg(unix)]
const SOCK_DGRAM: i32 = 2;
#[cfg(all(unix, not(target_os = "macos")))]
const SOL_SOCKET: i32 = 1;
#[cfg(all(unix, not(target_os = "macos")))]
const SO_REUSEADDR: i32 = 2;
#[cfg(all(unix, not(target_os = "macos")))]
const SO_REUSEPORT: i32 = 15;
#[cfg(target_os = "macos")]
const SOL_SOCKET: i32 = 0xffff;
#[cfg(target_os = "macos")]
const SO_REUSEADDR: i32 = 0x4;
#[cfg(target_os = "macos")]
const SO_REUSEPORT: i32 = 0x200;

#[cfg(unix)]
extern "C" {
    #[link_name = "socket"]
    fn c_socket(domain: i32, ty: i32, proto: i32) -> i32;
    fn setsockopt(fd: i32, level: i32, name: i32, val: *const std::ffi::c_void, len: u32) -> i32;
    fn bind(fd: i32, addr: *const std::ffi::c_void, len: u32) -> i32;
    fn close(fd: i32) -> i32;
}

#[cfg(unix)]
unsafe fn libc_socket() -> std::io::Result<i32> {
    let fd = c_socket(AF_INET, SOCK_DGRAM, 0);
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(fd)
    }
}

#[cfg(windows)]
fn socket2_bind(port: u16) -> std::io::Result<UdpSocket> {
    // On Windows a second plain bind fails, but the finder side doesn't need the fixed port
    // (it asks and gets direct answers), so a plain bind here is enough.
    UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))
}

// ---------------------------------------------------------------- finding side

/// Looks for sharing PCs on the local network while it's alive.
pub struct Finder {
    stop: Arc<AtomicBool>,
    found: Arc<Mutex<Vec<Nearby>>>,
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Finder {
    pub fn start(repaint: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Finder> {
        let sock = socket()?;
        sock.set_read_timeout(Some(Duration::from_millis(400)))?;
        // Also hear the periodic announcements, when the port is free to share.
        let passive = bind_shared(PORT).ok();
        if let Some(p) = &passive {
            let _ = p.set_read_timeout(Some(Duration::from_millis(50)));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let found: Arc<Mutex<Vec<Nearby>>> = Arc::new(Mutex::new(Vec::new()));
        let (s2, f2) = (stop.clone(), found.clone());
        let ask = serde_json::to_vec(&Packet { rr: MAGIC.into(), kind: "ask".into(), name: String::new(), id: String::new(), port: 0, kvm: 0 }).unwrap_or_default();
        std::thread::Builder::new().name("rr-lan-find".into()).spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(10);
            let mut buf = [0u8; 1500];
            while !s2.load(Ordering::Relaxed) {
                if last.elapsed() > Duration::from_secs(2) {
                    for t in broadcast_targets() {
                        let _ = sock.send_to(&ask, t);
                    }
                    last = Instant::now();
                }
                let mut got = Vec::new();
                if let Ok((n, from)) = sock.recv_from(&mut buf) {
                    got.push((buf[..n].to_vec(), from));
                }
                if let Some(p) = &passive {
                    while let Ok((n, from)) = p.recv_from(&mut buf) {
                        got.push((buf[..n].to_vec(), from));
                    }
                }
                let mut changed = false;
                for (bytes, from) in got {
                    let (Ok(p), SocketAddr::V4(from)) = (serde_json::from_slice::<Packet>(&bytes), from) else { continue };
                    if p.rr != MAGIC || p.kind != "here" || (p.port == 0 && p.kvm == 0) {
                        continue;
                    }
                    let mut f = f2.lock();
                    let entry = Nearby { name: p.name.chars().take(64).collect(), id: p.id.chars().filter(|c| c.is_ascii_digit()).take(9).collect(), ip: *from.ip(), port: p.port, kvm: p.kvm, seen: Instant::now() };
                    if let Some(e) = f.iter_mut().find(|e| e.ip == entry.ip && e.port == entry.port && e.kvm == entry.kvm) {
                        *e = entry;
                    } else {
                        f.push(entry);
                        changed = true;
                    }
                }
                let before = f2.lock().len();
                f2.lock().retain(|e| e.seen.elapsed() < Duration::from_secs(12));
                if changed || f2.lock().len() != before {
                    repaint();
                }
            }
        })?;
        Ok(Finder { stop, found })
    }

    /// Sharing PCs heard recently, nearest-first by name. Loopback entries are dropped when the
    /// same PC was also heard on a real address.
    pub fn list(&self) -> Vec<Nearby> {
        let mut v = self.found.lock().clone();
        let real: Vec<(String, String, u16)> = v.iter().filter(|e| !e.ip.is_loopback()).map(|e| (e.id.clone(), e.name.clone(), e.kvm)).collect();
        v.retain(|e| !(e.ip.is_loopback() && real.contains(&(e.id.clone(), e.name.clone(), e.kvm))));
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_hears_an_announcer() {
        let _a = announce("Test PC".into(), "123456789".into(), 3390).expect("announce");
        let f = Finder::start(Arc::new(|| {})).expect("finder");
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut hit = None;
        while Instant::now() < deadline && hit.is_none() {
            std::thread::sleep(Duration::from_millis(200));
            hit = f.list().into_iter().find(|n| n.id == "123456789");
        }
        let n = hit.expect("the sharing PC was found");
        assert_eq!(n.name, "Test PC");
        assert_eq!(n.port, 3390);
        assert_eq!(n.kvm, 0);
        let _k = announce_kvm("Desk PC".into(), 47232).expect("announce kvm");
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut hit = None;
        while Instant::now() < deadline && hit.is_none() {
            std::thread::sleep(Duration::from_millis(200));
            hit = f.list().into_iter().find(|n| n.kvm == 47232);
        }
        assert_eq!(hit.expect("the keyboard and mouse PC was found").name, "Desk PC");
    }
}
