//! File transfer over SFTP: browse, upload, download, make folders, rename and delete.
//!
//! A file browser tab opens its own SSH connection (same sign-in as the terminal) and runs
//! the "sftp" subsystem on it. Transfers run as separate tasks, so you can keep browsing
//! while big files move. Each transfer can be cancelled.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use russh::Disconnect;
use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::ssh::{self, EventTx, SshEvent, SshParams};

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub mtime: Option<u32>,
    pub perms: Option<u32>,
}

pub enum SftpCmd {
    List(String),
    Download { remote: String, is_dir: bool, local_dir: PathBuf },
    Upload { local: PathBuf, remote_dir: String },
    Mkdir(String),
    Rename(String, String),
    Delete { path: String, is_dir: bool },
    Close,
}

pub enum SftpEvent {
    Conn(SshEvent),
    Ready { home: String },
    Listing { path: String, entries: Vec<Entry> },
    Transfer(TransferUpdate),
    /// A finished change (made a folder, renamed, deleted); the view should refresh.
    Changed(String),
    Error(String),
    Closed(Option<String>),
}

#[derive(Clone, Debug)]
pub struct TransferUpdate {
    pub id: u64,
    pub upload: bool,
    pub name: String,
    pub done: u64,
    pub total: u64,
    pub state: TransferState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransferState {
    Running,
    Done(String),
    Failed(String),
    Cancelled,
}

pub struct SftpHandle {
    pub tx: mpsc::UnboundedSender<SftpCmd>,
    pub rx: std::sync::mpsc::Receiver<SftpEvent>,
    pub cancels: Arc<parking_lot::Mutex<Vec<(u64, Arc<AtomicBool>)>>>,
}

impl SftpHandle {
    pub fn cancel(&self, id: u64) {
        for (i, flag) in self.cancels.lock().iter() {
            if *i == id {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

#[derive(Clone)]
struct Out {
    tx: std::sync::mpsc::Sender<SftpEvent>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Out {
    fn send(&self, e: SftpEvent) {
        let _ = self.tx.send(e);
        (self.repaint)();
    }
}

pub fn spawn(rt: &tokio::runtime::Handle, params: SshParams, repaint: Arc<dyn Fn() + Send + Sync>) -> SftpHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let out = Out { tx: ev_tx, repaint };
    let cancels: Arc<parking_lot::Mutex<Vec<(u64, Arc<AtomicBool>)>>> = Default::default();
    let c2 = cancels.clone();
    rt.spawn(async move {
        let o = out.clone();
        match run(params, cmd_rx, out, c2).await {
            Ok(()) => o.send(SftpEvent::Closed(None)),
            Err(e) => o.send(SftpEvent::Closed(Some(format!("{e:#}")))),
        }
    });
    SftpHandle { tx: cmd_tx, rx: ev_rx, cancels }
}

async fn run(
    params: SshParams,
    mut cmd_rx: mpsc::UnboundedReceiver<SftpCmd>,
    out: Out,
    cancels: Arc<parking_lot::Mutex<Vec<(u64, Arc<AtomicBool>)>>>,
) -> Result<()> {
    let o = out.clone();
    let events = EventTx::new(move |e| o.send(SftpEvent::Conn(e)));
    let (h, _addr) = ssh::login(&params, &events).await?;
    let channel = h.channel_open_session().await?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .context("the server doesn't offer file transfer (the SFTP subsystem is off)")?;
    let sftp = Arc::new(SftpSession::new(channel.into_stream()).await.context("couldn't start file transfer")?);
    let home = sftp.canonicalize(".").await.unwrap_or_else(|_| "/".into());
    out.send(SftpEvent::Ready { home });

    let mut next_id: u64 = 1;
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            SftpCmd::List(path) => match list(&sftp, &path).await {
                Ok((path, entries)) => out.send(SftpEvent::Listing { path, entries }),
                Err(e) => out.send(SftpEvent::Error(format!("Couldn't open {path}: {}", nice(&e)))),
            },
            SftpCmd::Mkdir(path) => match sftp.create_dir(path.clone()).await {
                Ok(()) => out.send(SftpEvent::Changed(format!("Made folder {}", base(&path)))),
                Err(e) => out.send(SftpEvent::Error(format!("Couldn't make {}: {}", base(&path), nice(&e.into())))),
            },
            SftpCmd::Rename(a, b) => match sftp.rename(a.clone(), b.clone()).await {
                Ok(()) => out.send(SftpEvent::Changed(format!("Renamed to {}", base(&b)))),
                Err(e) => out.send(SftpEvent::Error(format!("Couldn't rename {}: {}", base(&a), nice(&e.into())))),
            },
            SftpCmd::Delete { path, is_dir } => {
                let r = if is_dir { remove_tree(&sftp, &path).await } else { sftp.remove_file(path.clone()).await.map_err(Into::into) };
                match r {
                    Ok(()) => out.send(SftpEvent::Changed(format!("Deleted {}", base(&path)))),
                    Err(e) => out.send(SftpEvent::Error(format!("Couldn't delete {}: {}", base(&path), nice(&e)))),
                }
            }
            SftpCmd::Download { remote, is_dir, local_dir } => {
                let id = next_id;
                next_id += 1;
                let flag = Arc::new(AtomicBool::new(false));
                cancels.lock().push((id, flag.clone()));
                let (s, o) = (sftp.clone(), out.clone());
                tokio::spawn(async move {
                    let name = base(&remote).to_string();
                    let mut t = Tracker { id, upload: false, name: name.clone(), done: 0, total: 0, out: o.clone(), cancel: flag, last: None };
                    let res = async {
                        let jobs = plan_download(&s, &remote, is_dir, &local_dir).await?;
                        t.total = jobs.iter().map(|j| j.size).sum();
                        t.tick(true);
                        for j in jobs {
                            match j.kind {
                                JobKind::Dir => tokio::fs::create_dir_all(&j.local).await.with_context(|| format!("couldn't make {}", j.local.display()))?,
                                JobKind::File => download_file(&s, &j.remote, &j.local, &mut t).await?,
                            }
                        }
                        Ok::<_, anyhow::Error>(local_dir.join(&name))
                    }
                    .await;
                    t.finish(res.map(|p| format!("Saved to {}", p.display())));
                });
            }
            SftpCmd::Upload { local, remote_dir } => {
                let id = next_id;
                next_id += 1;
                let flag = Arc::new(AtomicBool::new(false));
                cancels.lock().push((id, flag.clone()));
                let (s, o) = (sftp.clone(), out.clone());
                tokio::spawn(async move {
                    let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                    let mut t = Tracker { id, upload: true, name: name.clone(), done: 0, total: 0, out: o.clone(), cancel: flag, last: None };
                    let res = async {
                        let jobs = plan_upload(&local, &remote_dir)?;
                        t.total = jobs.iter().map(|j| j.size).sum();
                        t.tick(true);
                        for j in jobs {
                            match j.kind {
                                JobKind::Dir => {
                                    if !s.try_exists(j.remote.clone()).await.unwrap_or(false) {
                                        s.create_dir(j.remote.clone()).await.map_err(|e| anyhow!("couldn't make {}: {}", j.remote, nice(&e.into())))?;
                                    }
                                }
                                JobKind::File => upload_file(&s, &j.local, &j.remote, &mut t).await?,
                            }
                        }
                        Ok::<_, anyhow::Error>(join(&remote_dir, &name))
                    }
                    .await;
                    let ok = res.is_ok();
                    t.finish(res.map(|p| format!("Uploaded to {p}")));
                    if ok {
                        o.send(SftpEvent::Changed(String::new()));
                    }
                });
            }
            SftpCmd::Close => break,
        }
    }
    for (_, f) in cancels.lock().iter() {
        f.store(true, Ordering::Relaxed);
    }
    let _ = sftp.close().await;
    let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
    Ok(())
}

async fn list(sftp: &SftpSession, path: &str) -> Result<(String, Vec<Entry>)> {
    let path = sftp.canonicalize(path.to_string()).await.unwrap_or_else(|_| path.to_string());
    let mut entries = Vec::new();
    for e in sftp.read_dir(path.clone()).await? {
        let name = e.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let m = e.metadata();
        let ft = e.file_type();
        let is_link = ft.is_symlink();
        let mut is_dir = ft.is_dir();
        if is_link {
            // Follow the link to see whether it points at a folder.
            if let Ok(t) = sftp.metadata(join(&path, &name)).await {
                is_dir = t.is_dir();
            }
        }
        entries.push(Entry { name, is_dir, is_link, size: m.size.unwrap_or(0), mtime: m.mtime, perms: m.permissions });
    }
    sort_entries(&mut entries);
    Ok((path, entries))
}

pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
}

async fn remove_tree(sftp: &SftpSession, path: &str) -> Result<()> {
    // Depth-first without recursion: collect folders, delete files as we go, then folders deepest first.
    let mut dirs = vec![path.to_string()];
    let mut queue = VecDeque::from([path.to_string()]);
    while let Some(d) = queue.pop_front() {
        for e in sftp.read_dir(d.clone()).await? {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let p = join(&d, &name);
            if e.file_type().is_dir() {
                dirs.push(p.clone());
                queue.push_back(p);
            } else {
                sftp.remove_file(p).await?;
            }
        }
    }
    for d in dirs.iter().rev() {
        sftp.remove_dir(d.clone()).await?;
    }
    Ok(())
}

enum JobKind {
    Dir,
    File,
}

struct Job {
    kind: JobKind,
    remote: String,
    local: PathBuf,
    size: u64,
}

async fn plan_download(sftp: &SftpSession, remote: &str, is_dir: bool, local_dir: &Path) -> Result<Vec<Job>> {
    let name = base(remote);
    let target = local_dir.join(safe_local_name(name));
    if !is_dir {
        let size = sftp.metadata(remote.to_string()).await.map(|m| m.size.unwrap_or(0)).unwrap_or(0);
        return Ok(vec![Job { kind: JobKind::File, remote: remote.to_string(), local: target, size }]);
    }
    let mut jobs = vec![Job { kind: JobKind::Dir, remote: remote.to_string(), local: target.clone(), size: 0 }];
    let mut queue = VecDeque::from([(remote.to_string(), target)]);
    while let Some((r, l)) = queue.pop_front() {
        for e in sftp.read_dir(r.clone()).await? {
            let n = e.file_name();
            if n == "." || n == ".." {
                continue;
            }
            let rp = join(&r, &n);
            let lp = l.join(safe_local_name(&n));
            if e.file_type().is_dir() {
                jobs.push(Job { kind: JobKind::Dir, remote: rp.clone(), local: lp.clone(), size: 0 });
                queue.push_back((rp, lp));
            } else if e.file_type().is_file() {
                jobs.push(Job { kind: JobKind::File, remote: rp, local: lp, size: e.metadata().size.unwrap_or(0) });
            }
        }
    }
    Ok(jobs)
}

fn plan_upload(local: &Path, remote_dir: &str) -> Result<Vec<Job>> {
    let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| anyhow!("no file name"))?;
    let meta = std::fs::metadata(local).with_context(|| format!("couldn't read {}", local.display()))?;
    let target = join(remote_dir, &name);
    if meta.is_file() {
        return Ok(vec![Job { kind: JobKind::File, remote: target, local: local.to_path_buf(), size: meta.len() }]);
    }
    let mut jobs = vec![Job { kind: JobKind::Dir, remote: target.clone(), local: local.to_path_buf(), size: 0 }];
    let mut queue = VecDeque::from([(local.to_path_buf(), target)]);
    while let Some((l, r)) = queue.pop_front() {
        let mut items: Vec<_> = std::fs::read_dir(&l)?.flatten().collect();
        items.sort_by_key(|e| e.file_name());
        for e in items {
            let n = e.file_name().to_string_lossy().into_owned();
            let lp = e.path();
            let rp = join(&r, &n);
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                jobs.push(Job { kind: JobKind::Dir, remote: rp.clone(), local: lp.clone(), size: 0 });
                queue.push_back((lp, rp));
            } else if m.is_file() {
                jobs.push(Job { kind: JobKind::File, remote: rp, local: lp, size: m.len() });
            }
        }
    }
    Ok(jobs)
}

const CHUNK: usize = 256 * 1024;

async fn download_file(sftp: &SftpSession, remote: &str, local: &Path, t: &mut Tracker) -> Result<()> {
    let mut src = sftp.open(remote.to_string()).await.map_err(|e| anyhow!("couldn't open {remote}: {}", nice(&e.into())))?;
    let part = local.with_extension(format!("{}rrpart", local.extension().map(|e| format!("{}.", e.to_string_lossy())).unwrap_or_default()));
    let mut dst = tokio::fs::File::create(&part).await.with_context(|| format!("couldn't create {}", part.display()))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if t.cancelled() {
            drop(dst);
            let _ = tokio::fs::remove_file(&part).await;
            return Err(anyhow!("cancelled"));
        }
        let n = src.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await?;
        t.add(n as u64);
    }
    dst.flush().await?;
    drop(dst);
    tokio::fs::rename(&part, local).await.with_context(|| format!("couldn't finish {}", local.display()))?;
    Ok(())
}

async fn upload_file(sftp: &SftpSession, local: &Path, remote: &str, t: &mut Tracker) -> Result<()> {
    let mut src = tokio::fs::File::open(local).await.with_context(|| format!("couldn't open {}", local.display()))?;
    let mut dst = sftp.create(remote.to_string()).await.map_err(|e| anyhow!("couldn't write {remote}: {}", nice(&e.into())))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if t.cancelled() {
            drop(dst);
            let _ = sftp.remove_file(remote.to_string()).await;
            return Err(anyhow!("cancelled"));
        }
        let n = src.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await?;
        t.add(n as u64);
    }
    dst.flush().await?;
    dst.shutdown().await?;
    Ok(())
}

struct Tracker {
    id: u64,
    upload: bool,
    name: String,
    done: u64,
    total: u64,
    out: Out,
    cancel: Arc<AtomicBool>,
    last: Option<std::time::Instant>,
}

impl Tracker {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn add(&mut self, n: u64) {
        self.done += n;
        self.tick(false);
    }

    fn tick(&mut self, force: bool) {
        let now = std::time::Instant::now();
        if force || self.last.map(|l| now.duration_since(l).as_millis() > 120).unwrap_or(true) {
            self.last = Some(now);
            self.send(TransferState::Running);
        }
    }

    fn send(&self, state: TransferState) {
        self.out.send(SftpEvent::Transfer(TransferUpdate {
            id: self.id,
            upload: self.upload,
            name: self.name.clone(),
            done: self.done,
            total: self.total,
            state,
        }));
    }

    fn finish(&self, r: Result<String>) {
        match r {
            Ok(msg) => self.send(TransferState::Done(msg)),
            Err(_) if self.cancelled() => self.send(TransferState::Cancelled),
            Err(e) => self.send(TransferState::Failed(format!("{e:#}"))),
        }
    }
}

// ---------------------------------------------------------------- paths

/// Join a remote (always "/"-separated) path.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => t[..i].to_string(),
        None => "/".into(),
    }
}

pub fn base(path: &str) -> &str {
    let t = path.trim_end_matches('/');
    t.rsplit('/').next().unwrap_or(t)
}

/// A remote name made safe to use as a Windows file name.
pub fn safe_local_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 32 { '_' } else { c })
        .collect();
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    let upper = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2", "LPT3"];
    if s.is_empty() || reserved.contains(&upper.as_str()) {
        s.insert(0, '_');
    }
    s
}

fn nice(e: &anyhow::Error) -> String {
    let t = format!("{e:#}");
    if t.contains("Permission denied") || t.contains("PermissionDenied") {
        "permission denied".into()
    } else if t.contains("No such file") || t.contains("NoSuchFile") {
        "it isn't there any more".into()
    } else {
        t
    }
}

pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v >= 100.0 {
        format!("{v:.0} {}", U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// "rwxr-xr-x" from a mode.
pub fn perm_string(mode: u32) -> String {
    let bits = [(0o400, 'r'), (0o200, 'w'), (0o100, 'x'), (0o040, 'r'), (0o020, 'w'), (0o010, 'x'), (0o004, 'r'), (0o002, 'w'), (0o001, 'x')];
    bits.iter().map(|(b, c)| if mode & b != 0 { *c } else { '-' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths() {
        assert_eq!(join("/home/pi", "a.txt"), "/home/pi/a.txt");
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(parent("/home/pi/docs"), "/home/pi");
        assert_eq!(parent("/home"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(base("/home/pi/docs/"), "docs");
        assert_eq!(base("file"), "file");
    }

    #[test]
    fn windows_safe_names() {
        assert_eq!(safe_local_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_local_name("CON"), "_CON");
        assert_eq!(safe_local_name("con.txt"), "_con.txt");
        assert_eq!(safe_local_name("dots..."), "dots");
        assert_eq!(safe_local_name("normal name.log"), "normal name.log");
    }

    #[test]
    fn sizes_and_perms() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(perm_string(0o755), "rwxr-xr-x");
        assert_eq!(perm_string(0o640), "rw-r-----");
    }

    #[test]
    fn folders_sort_first() {
        let mk = |n: &str, d: bool| Entry { name: n.into(), is_dir: d, is_link: false, size: 0, mtime: None, perms: None };
        let mut v = vec![mk("b.txt", false), mk("Zeta", true), mk("a.txt", false), mk("alpha", true)];
        sort_entries(&mut v);
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "a.txt", "b.txt"]);
    }

    #[test]
    fn upload_plan_walks_folders() {
        let root = std::env::temp_dir().join(format!("rr-up-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("one.txt"), b"12345").unwrap();
        std::fs::write(root.join("sub/two.txt"), b"12").unwrap();
        let jobs = plan_upload(&root, "/srv").unwrap();
        let total: u64 = jobs.iter().map(|j| j.size).sum();
        assert_eq!(total, 7);
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        assert!(jobs.iter().any(|j| j.remote == format!("/srv/{name}/sub/two.txt")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// Live check against a real server. Runs only with RR_TEST_SSH="host:port:user:password".
#[cfg(test)]
mod live_tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn live_upload_list_download_delete() {
        let Ok(spec) = std::env::var("RR_TEST_SSH") else { return };
        let f: Vec<&str> = spec.splitn(4, ':').collect();
        let params = SshParams {
            label: "live".into(),
            addresses: vec![f[0].into()],
            port: f[1].parse().unwrap(),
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
        let h = spawn(rt.handle(), params, Arc::new(|| {}));
        let recv = |want: &dyn Fn(&SftpEvent) -> bool| -> SftpEvent {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let ev = h.rx.recv_timeout(end - std::time::Instant::now()).expect("timed out");
                if let SftpEvent::Conn(SshEvent::HostKey { reply, .. }) = ev {
                    let _ = reply.send(true);
                    continue;
                }
                if let SftpEvent::Closed(r) = &ev {
                    panic!("closed: {r:?}");
                }
                if want(&ev) {
                    return ev;
                }
            }
        };
        let SftpEvent::Ready { home } = recv(&|e| matches!(e, SftpEvent::Ready { .. })) else { unreachable!() };

        // A local folder with two files to upload.
        let local = std::env::temp_dir().join(format!("rr-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(local.join("inner")).unwrap();
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(local.join("big.bin"), &big).unwrap();
        std::fs::write(local.join("inner/note.txt"), b"hello from RemoteRust").unwrap();
        let name = local.file_name().unwrap().to_string_lossy().into_owned();

        h.tx.send(SftpCmd::Upload { local: local.clone(), remote_dir: home.clone() }).unwrap();
        let SftpEvent::Transfer(t) = recv(&|e| matches!(e, SftpEvent::Transfer(t) if t.state != TransferState::Running)) else { unreachable!() };
        assert!(matches!(t.state, TransferState::Done(_)), "{t:?}");
        assert_eq!(t.done, big.len() as u64 + 21);

        let remote = join(&home, &name);
        h.tx.send(SftpCmd::List(remote.clone())).unwrap();
        let SftpEvent::Listing { entries, .. } = recv(&|e| matches!(e, SftpEvent::Listing { .. })) else { unreachable!() };
        let names: Vec<_> = entries.iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["inner", "big.bin"]);
        assert_eq!(entries[1].size, big.len() as u64);

        let back = std::env::temp_dir().join(format!("rr-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&back);
        std::fs::create_dir_all(&back).unwrap();
        h.tx.send(SftpCmd::Download { remote: remote.clone(), is_dir: true, local_dir: back.clone() }).unwrap();
        let SftpEvent::Transfer(t) = recv(&|e| matches!(e, SftpEvent::Transfer(t) if t.state != TransferState::Running)) else { unreachable!() };
        assert!(matches!(t.state, TransferState::Done(_)), "{t:?}");
        assert_eq!(std::fs::read(back.join(&name).join("big.bin")).unwrap(), big);
        assert_eq!(std::fs::read(back.join(&name).join("inner/note.txt")).unwrap(), b"hello from RemoteRust");

        h.tx.send(SftpCmd::Rename(remote.clone(), format!("{remote}-renamed"))).unwrap();
        recv(&|e| matches!(e, SftpEvent::Changed(_)));
        h.tx.send(SftpCmd::Delete { path: format!("{remote}-renamed"), is_dir: true }).unwrap();
        let ev = recv(&|e| matches!(e, SftpEvent::Changed(_) | SftpEvent::Error(_)));
        assert!(matches!(ev, SftpEvent::Changed(_)));
        h.tx.send(SftpCmd::List(home.clone())).unwrap();
        let SftpEvent::Listing { entries, .. } = recv(&|e| matches!(e, SftpEvent::Listing { .. })) else { unreachable!() };
        assert!(!entries.iter().any(|e| e.name.starts_with(&name)));
        h.tx.send(SftpCmd::Close).unwrap();
        std::fs::remove_dir_all(&local).unwrap();
        std::fs::remove_dir_all(&back).unwrap();
    }
}
