//! Background reachability checks: is each saved device answering, and how fast?

use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    Unknown,
    Checking,
    Up { ms: u32 },
    Down,
}

#[derive(Clone)]
pub struct Target {
    pub id: Uuid,
    pub addresses: Vec<String>,
    pub ports: Vec<u16>,
}

#[derive(Default)]
struct Inner {
    results: HashMap<Uuid, (Reach, Instant)>,
    busy: bool,
}

#[derive(Clone, Default)]
pub struct Prober {
    inner: Arc<Mutex<Inner>>,
}

impl Prober {
    pub fn get(&self, id: &Uuid) -> Reach {
        self.inner.lock().results.get(id).map(|r| r.0).unwrap_or(Reach::Unknown)
    }

    pub fn due(&self, every: Duration) -> bool {
        let g = self.inner.lock();
        !g.busy && g.results.values().all(|(_, t)| t.elapsed() > every)
    }

    /// Check every target on a background thread, a few at a time.
    pub fn run(&self, targets: Vec<Target>, repaint: Arc<dyn Fn() + Send + Sync>) {
        {
            let mut g = self.inner.lock();
            if g.busy {
                return;
            }
            g.busy = true;
            for t in &targets {
                let prev = g.results.get(&t.id).map(|r| r.0);
                if prev.is_none() || prev == Some(Reach::Unknown) {
                    g.results.insert(t.id, (Reach::Checking, Instant::now()));
                }
            }
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            let chunks: Vec<Vec<Target>> = targets.chunks(8).map(|c| c.to_vec()).collect();
            for chunk in chunks {
                let handles: Vec<_> = chunk
                    .into_iter()
                    .map(|t| std::thread::spawn(move || (t.id, check(&t))))
                    .collect();
                for h in handles {
                    if let Ok((id, r)) = h.join() {
                        inner.lock().results.insert(id, (r, Instant::now()));
                    }
                }
                repaint();
            }
            inner.lock().busy = false;
            repaint();
        });
    }
}

fn check(t: &Target) -> Reach {
    for addr in &t.addresses {
        for &port in &t.ports {
            let Ok(mut it) = (addr.as_str(), port).to_socket_addrs() else {
                continue;
            };
            let Some(sa) = it.next() else { continue };
            let start = Instant::now();
            if std::net::TcpStream::connect_timeout(&sa, Duration::from_millis(2500)).is_ok() {
                // The first connection can include a slow path set-up (Tailscale finding a
                // direct route, ARP, DNS), so take the better of two tries.
                let first = start.elapsed();
                let again = Instant::now();
                let second = std::net::TcpStream::connect_timeout(&sa, Duration::from_millis(1500)).ok().map(|_| again.elapsed());
                let best = second.map(|s| s.min(first)).unwrap_or(first);
                return Reach::Up {
                    ms: best.as_millis().min(9999) as u32,
                };
            }
        }
    }
    Reach::Down
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_listener_is_up_and_closed_port_is_down() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let up = check(&Target {
            id: Uuid::new_v4(),
            addresses: vec!["127.0.0.1".into()],
            ports: vec![port],
        });
        assert!(matches!(up, Reach::Up { .. }));
        drop(l);
        let down = check(&Target {
            id: Uuid::new_v4(),
            addresses: vec!["127.0.0.1".into()],
            ports: vec![port],
        });
        assert_eq!(down, Reach::Down);
    }
}
