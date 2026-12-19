//! Port forwarding over SSH.
//!
//! A device's tunnels share one SSH connection. Each tunnel listens on this PC
//! (127.0.0.1 only, so other computers on your network can't use it) and carries
//! every connection through the device:
//! - Local:  localhost:PORT → host:port as the device sees it (like `ssh -L`).
//! - Socks:  a SOCKS5 proxy on localhost:PORT; traffic leaves from the device (like `ssh -D`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use russh::Disconnect;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::model::{Tunnel, TunnelKind};
use crate::ssh::{self, EventTx, SshEvent, SshParams};

pub enum TunnelCmd {
    Start(Tunnel),
    Stop(Uuid),
    Close,
}

pub enum TunnelEvent {
    Conn(SshEvent),
    Connected { address: String },
    Listening { id: Uuid, port: u16 },
    Failed { id: Uuid, error: String },
    Stopped { id: Uuid },
    /// Number of connections currently going through a tunnel.
    Active { id: Uuid, count: usize },
    Closed(Option<String>),
}

pub struct TunnelHandle {
    pub tx: mpsc::UnboundedSender<TunnelCmd>,
    pub rx: std::sync::mpsc::Receiver<TunnelEvent>,
}

#[derive(Clone)]
struct Out {
    tx: std::sync::mpsc::Sender<TunnelEvent>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Out {
    fn send(&self, e: TunnelEvent) {
        let _ = self.tx.send(e);
        (self.repaint)();
    }
}

pub fn spawn(rt: &tokio::runtime::Handle, params: SshParams, first: Vec<Tunnel>, repaint: Arc<dyn Fn() + Send + Sync>) -> TunnelHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let out = Out { tx: ev_tx, repaint };
    for t in first {
        let _ = cmd_tx.send(TunnelCmd::Start(t));
    }
    rt.spawn(async move {
        let o = out.clone();
        match run(params, cmd_rx, out).await {
            Ok(()) => o.send(TunnelEvent::Closed(None)),
            Err(e) => o.send(TunnelEvent::Closed(Some(format!("{e:#}")))),
        }
    });
    TunnelHandle { tx: cmd_tx, rx: ev_rx }
}

type Session = Arc<russh::client::Handle<ssh::Handler>>;

async fn run(params: SshParams, mut cmd_rx: mpsc::UnboundedReceiver<TunnelCmd>, out: Out) -> Result<()> {
    let o = out.clone();
    let events = EventTx::new(move |e| o.send(TunnelEvent::Conn(e)));
    let (h, addr) = ssh::login(&params, &events).await?;
    let h: Session = Arc::new(h);
    out.send(TunnelEvent::Connected { address: addr });
    let mut running: HashMap<Uuid, tokio::task::JoinHandle<()>> = HashMap::new();
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => match cmd {
                Some(TunnelCmd::Start(t)) => {
                    if let Some(old) = running.remove(&t.id) {
                        old.abort();
                    }
                    match TcpListener::bind(("127.0.0.1", t.local_port)).await {
                        Ok(listener) => {
                            let port = listener.local_addr().map(|a| a.port()).unwrap_or(t.local_port);
                            out.send(TunnelEvent::Listening { id: t.id, port });
                            let task = tokio::spawn(serve(listener, t.clone(), h.clone(), out.clone()));
                            running.insert(t.id, task);
                        }
                        Err(e) => out.send(TunnelEvent::Failed {
                            id: t.id,
                            error: if e.kind() == std::io::ErrorKind::AddrInUse {
                                format!("Port {} on this PC is already in use. Pick another local port.", t.local_port)
                            } else {
                                format!("Couldn't open port {}: {e}", t.local_port)
                            },
                        }),
                    }
                }
                Some(TunnelCmd::Stop(id)) => {
                    if let Some(task) = running.remove(&id) {
                        task.abort();
                    }
                    out.send(TunnelEvent::Stopped { id });
                }
                Some(TunnelCmd::Close) | None => break,
            },
            // Notice when the SSH connection drops.
            _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {
                if h.is_closed() {
                    for (_, t) in running.drain() { t.abort(); }
                    return Err(anyhow!("the SSH connection closed"));
                }
            }
        }
    }
    for (_, t) in running.drain() {
        t.abort();
    }
    let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
    Ok(())
}

async fn serve(listener: TcpListener, t: Tunnel, h: Session, out: Out) {
    let active = Arc::new(AtomicUsize::new(0));
    loop {
        let Ok((sock, peer)) = listener.accept().await else { continue };
        let _ = sock.set_nodelay(true);
        let (h, t, out, active) = (h.clone(), t.clone(), out.clone(), active.clone());
        tokio::spawn(async move {
            let n = active.fetch_add(1, Ordering::Relaxed) + 1;
            out.send(TunnelEvent::Active { id: t.id, count: n });
            let r = match t.kind {
                TunnelKind::Local => forward(sock, &h, t.remote_host.trim(), t.remote_port, peer).await,
                TunnelKind::Socks => socks5(sock, &h, peer).await,
            };
            if let Err(e) = r {
                tracing::debug!("tunnel connection ended: {e:#}");
            }
            let n = active.fetch_sub(1, Ordering::Relaxed) - 1;
            out.send(TunnelEvent::Active { id: t.id, count: n });
        });
    }
}

async fn forward(mut sock: TcpStream, h: &Session, host: &str, port: u16, peer: std::net::SocketAddr) -> Result<()> {
    let ch = h.channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32).await?;
    let mut stream = ch.into_stream();
    tokio::io::copy_bidirectional(&mut sock, &mut stream).await?;
    Ok(())
}

/// Minimal SOCKS5 (no auth, CONNECT only), enough for browsers and most apps.
async fn socks5(mut sock: TcpStream, h: &Session, peer: std::net::SocketAddr) -> Result<()> {
    let (host, port) = socks5_handshake(&mut sock).await?;
    match h.channel_open_direct_tcpip(host.clone(), port as u32, peer.ip().to_string(), peer.port() as u32).await {
        Ok(ch) => {
            sock.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            let mut stream = ch.into_stream();
            tokio::io::copy_bidirectional(&mut sock, &mut stream).await?;
            Ok(())
        }
        Err(e) => {
            // 0x05 = connection refused
            let _ = sock.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            Err(anyhow!("couldn't reach {host}:{port} from the device: {e}"))
        }
    }
}

/// Reads the SOCKS5 greeting and request. Returns the destination.
pub async fn socks5_handshake<S: AsyncReadExt + AsyncWriteExt + Unpin>(sock: &mut S) -> Result<(String, u16)> {
    let mut head = [0u8; 2];
    sock.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(anyhow!("not a SOCKS5 client"));
    }
    let mut methods = vec![0u8; head[1] as usize];
    sock.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        sock.write_all(&[5, 0xff]).await?;
        return Err(anyhow!("client wants a SOCKS password, which isn't supported"));
    }
    sock.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    sock.read_exact(&mut req).await?;
    if req[1] != 1 {
        // 0x07 = command not supported
        sock.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(anyhow!("only CONNECT is supported"));
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            sock.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            sock.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            sock.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| anyhow!("bad host name"))?
        }
        4 => {
            let mut a = [0u8; 16];
            sock.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => return Err(anyhow!("unknown address type")),
    };
    let mut p = [0u8; 2];
    sock.read_exact(&mut p).await?;
    Ok((host, u16::from_be_bytes(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn socks5_reads_domain_and_ipv4_requests() {
        let (mut client, mut server) = tokio::io::duplex(256);
        let task = tokio::spawn(async move { socks5_handshake(&mut server).await.unwrap() });
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut reply = [0u8; 2];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [5, 0]);
        let mut req = vec![5, 1, 0, 3, 11];
        req.extend_from_slice(b"example.org");
        req.extend_from_slice(&443u16.to_be_bytes());
        client.write_all(&req).await.unwrap();
        assert_eq!(task.await.unwrap(), ("example.org".to_string(), 443));

        let (mut client, mut server) = tokio::io::duplex(256);
        let task = tokio::spawn(async move { socks5_handshake(&mut server).await.unwrap() });
        client.write_all(&[5, 1, 0]).await.unwrap();
        client.read_exact(&mut reply).await.unwrap();
        client.write_all(&[5, 1, 0, 1, 10, 0, 0, 7, 0, 22]).await.unwrap();
        assert_eq!(task.await.unwrap(), ("10.0.0.7".to_string(), 22));
    }

    #[tokio::test]
    async fn socks5_refuses_password_only_clients() {
        let (mut client, mut server) = tokio::io::duplex(64);
        let task = tokio::spawn(async move { socks5_handshake(&mut server).await });
        client.write_all(&[5, 1, 2]).await.unwrap();
        let mut reply = [0u8; 2];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [5, 0xff]);
        assert!(task.await.unwrap().is_err());
    }
}

/// Live check: RR_TEST_SSH="host:port:user:password" and a TCP service on the server's port 22
/// (the SSH server itself) to forward to.
#[cfg(test)]
mod live_tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn live_local_and_socks_forward() {
        let Ok(spec) = std::env::var("RR_TEST_SSH") else { return };
        let f: Vec<&str> = spec.splitn(4, ':').collect();
        let ssh_port: u16 = f[1].parse().unwrap();
        let params = SshParams {
            label: "live".into(),
            addresses: vec![f[0].into()],
            port: ssh_port,
            username: f[2].into(),
            password: Zeroizing::new(f[3].into()),
            sudo_password: Zeroizing::new(String::new()),
            root_password: Zeroizing::new(String::new()),
            private_key: None,
            auto_sudo: false,
            open_as_root: false,
            startup_command: String::new(),
            keepalive: false,
            known_fingerprint: None,
            cols: 80,
            rows: 24,
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let local = Tunnel { name: "to ssh".into(), kind: TunnelKind::Local, local_port: 47011, remote_host: "127.0.0.1".into(), remote_port: ssh_port, ..Default::default() };
        let socks = Tunnel { name: "socks".into(), kind: TunnelKind::Socks, local_port: 47012, ..Default::default() };
        let h = spawn(rt.handle(), params, vec![local.clone(), socks.clone()], Arc::new(|| {}));
        let mut listening = 0;
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while listening < 2 {
            match h.rx.recv_timeout(end - std::time::Instant::now()).expect("timed out") {
                TunnelEvent::Conn(SshEvent::HostKey { reply, .. }) => {
                    let _ = reply.send(true);
                }
                TunnelEvent::Listening { .. } => listening += 1,
                TunnelEvent::Failed { error, .. } => panic!("{error}"),
                TunnelEvent::Closed(r) => panic!("closed {r:?}"),
                _ => {}
            }
        }
        rt.block_on(async {
            // Through the local tunnel we should meet the SSH server's banner.
            let mut s = TcpStream::connect(("127.0.0.1", 47011)).await.unwrap();
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"SSH-");
            // Same through SOCKS.
            let mut s = TcpStream::connect(("127.0.0.1", 47012)).await.unwrap();
            s.write_all(&[5, 1, 0]).await.unwrap();
            let mut r = [0u8; 2];
            s.read_exact(&mut r).await.unwrap();
            let mut req = vec![5, 1, 0, 3, 9];
            req.extend_from_slice(b"localhost");
            req.extend_from_slice(&ssh_port.to_be_bytes());
            s.write_all(&req).await.unwrap();
            let mut rep = [0u8; 10];
            s.read_exact(&mut rep).await.unwrap();
            assert_eq!(rep[1], 0, "socks connect failed");
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"SSH-");
        });
        h.tx.send(TunnelCmd::Close).unwrap();
    }
}
