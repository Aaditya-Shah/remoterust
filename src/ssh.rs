//! SSH sessions: sign-in, host key checks, an interactive shell with a PTY, and auto sudo.
//!
//! Each session runs on the shared Tokio runtime. The UI talks to it through two channels:
//! `SshCmd` in, `SshEvent` out.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{ChannelMsg, Disconnect};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::autosudo::{self, Action, Secret};

#[derive(Clone)]
pub struct SshParams {
    pub label: String,
    pub addresses: Vec<String>,
    pub port: u16,
    pub username: String,
    pub password: Zeroizing<String>,
    pub sudo_password: Zeroizing<String>,
    pub root_password: Zeroizing<String>,
    pub private_key: Option<(Zeroizing<String>, Zeroizing<String>)>,
    pub auto_sudo: bool,
    pub open_as_root: bool,
    pub startup_command: String,
    pub keepalive: bool,
    /// Known fingerprint for "host:port", if any.
    pub known_fingerprint: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

pub enum SshCmd {
    Data(Vec<u8>),
    Resize(u16, u16),
    SetAutoSudo(bool),
    Close,
}

pub enum SshEvent {
    Status(String),
    /// The server's key is new or changed. Answer `true` to trust it.
    HostKey {
        endpoint: String,
        algorithm: String,
        fingerprint: String,
        changed: bool,
        reply: oneshot::Sender<bool>,
    },
    /// The person accepted a host key; store it.
    TrustKey {
        endpoint: String,
        algorithm: String,
        fingerprint: String,
    },
    Connected {
        address: String,
    },
    Output(Vec<u8>),
    SudoFilled(Secret),
    SudoRejected,
    AuthFailed(String),
    Closed(Option<String>),
}

pub struct SshHandle {
    pub tx: mpsc::UnboundedSender<SshCmd>,
    pub rx: std::sync::mpsc::Receiver<SshEvent>,
}

pub struct Handler {
    endpoint: String,
    known: Option<String>,
    events: EventTx,
}

/// Where connection-level events (status, host key questions, sign-in failures) go.
#[derive(Clone)]
pub struct EventTx {
    f: Arc<dyn Fn(SshEvent) + Send + Sync>,
}

impl EventTx {
    pub fn new(f: impl Fn(SshEvent) + Send + Sync + 'static) -> Self {
        Self { f: Arc::new(f) }
    }

    pub fn to_channel(tx: std::sync::mpsc::Sender<SshEvent>, repaint: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::new(move |e| {
            let _ = tx.send(e);
            repaint();
        })
    }

    pub fn send(&self, e: SshEvent) {
        (self.f)(e)
    }
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key: PublicKey = match key {
            russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            russh::keys::PublicKeyOrCertificate::Certificate(c) => c.public_key().clone().into(),
        };
        let key = &key;
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let alg = key.algorithm().to_string();
        if self.known.as_deref() == Some(fp.as_str()) {
            return Ok(true);
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.events.send(SshEvent::HostKey {
            endpoint: self.endpoint.clone(),
            algorithm: alg.clone(),
            fingerprint: fp.clone(),
            changed: self.known.is_some(),
            reply: reply_tx,
        });
        let ok = reply_rx.await.unwrap_or(false);
        if ok {
            self.events.send(SshEvent::TrustKey {
                endpoint: self.endpoint.clone(),
                algorithm: alg,
                fingerprint: fp,
            });
        }
        Ok(ok)
    }
}

pub fn spawn(rt: &tokio::runtime::Handle, params: SshParams, repaint: Arc<dyn Fn() + Send + Sync>) -> SshHandle {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let events = EventTx::to_channel(ev_tx, repaint);
    rt.spawn(async move {
        let ev = events.clone();
        match run(params, cmd_rx, events).await {
            Ok(()) => ev.send(SshEvent::Closed(None)),
            Err(e) => ev.send(SshEvent::Closed(Some(format!("{e:#}")))),
        }
    });
    SshHandle { tx: cmd_tx, rx: ev_rx }
}

pub async fn connect_any(params: &SshParams, events: &EventTx) -> Result<(client::Handle<Handler>, String)> {
    let mut last_err = anyhow!("no address to connect to");
    for addr in &params.addresses {
        events.send(SshEvent::Status(format!("Connecting to {addr}:{}…", params.port)));
        let config = client::Config {
            inactivity_timeout: None,
            keepalive_interval: if params.keepalive { Some(Duration::from_secs(20)) } else { None },
            keepalive_max: 4,
            nodelay: true,
            ..Default::default()
        };
        let endpoint = format!("{addr}:{}", params.port);
        let handler = Handler {
            endpoint: endpoint.clone(),
            known: params.known_fingerprint.clone(),
            events: events.clone(),
        };
        let fut = client::connect(Arc::new(config), (addr.as_str(), params.port), handler);
        match tokio::time::timeout(Duration::from_secs(12), fut).await {
            Ok(Ok(h)) => return Ok((h, addr.clone())),
            Ok(Err(russh::Error::UnknownKey)) => {
                return Err(anyhow!("the server's key was not trusted, so the connection was stopped"))
            }
            Ok(Err(e)) => last_err = anyhow!("{addr}: {e}"),
            Err(_) => last_err = anyhow!("{addr}: no answer after 12 seconds"),
        }
    }
    Err(last_err)
}

pub async fn authenticate(h: &mut client::Handle<Handler>, params: &SshParams, events: &EventTx) -> Result<bool> {
    let user = params.username.clone();
    if let Some((pem, pass)) = &params.private_key {
        events.send(SshEvent::Status("Signing in with key…".into()));
        let key = if pass.is_empty() {
            russh::keys::decode_secret_key(pem, None)
        } else {
            russh::keys::decode_secret_key(pem, Some(pass))
        };
        match key {
            Ok(key) => {
                let hash = h.best_supported_rsa_hash().await.ok().flatten().flatten();
                let res = h
                    .authenticate_publickey(user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await?;
                if res.success() {
                    return Ok(true);
                }
            }
            Err(e) => events.send(SshEvent::Status(format!("The saved key could not be read: {e}"))),
        }
    }
    if !params.password.is_empty() {
        events.send(SshEvent::Status("Signing in with password…".into()));
        let res = h.authenticate_password(user.clone(), params.password.as_str()).await?;
        if res.success() {
            return Ok(true);
        }
        // Some servers only allow keyboard-interactive; answer its prompts with the password.
        let mut resp = h.authenticate_keyboard_interactive_start(user.clone(), None).await?;
        for _ in 0..4 {
            match resp {
                client::KeyboardInteractiveAuthResponse::Success => return Ok(true),
                client::KeyboardInteractiveAuthResponse::Failure { .. } => break,
                client::KeyboardInteractiveAuthResponse::InfoRequest { ref prompts, .. } => {
                    let answers = prompts.iter().map(|_| params.password.to_string()).collect();
                    resp = h.authenticate_keyboard_interactive_respond(answers).await?;
                }
            }
        }
    }
    Ok(false)
}

/// Connect to the first address that answers and sign in. Used by every kind of session.
pub async fn login(params: &SshParams, events: &EventTx) -> Result<(client::Handle<Handler>, String)> {
    let (mut h, addr) = connect_any(params, events).await?;
    if !authenticate(&mut h, params, events).await? {
        let msg = if params.password.is_empty() && params.private_key.is_none() {
            "No password or key is saved for this device. Add one in Edit device.".to_string()
        } else {
            "The server did not accept the saved username, password or key.".to_string()
        };
        events.send(SshEvent::AuthFailed(msg.clone()));
        let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
        return Err(anyhow!(msg));
    }
    Ok((h, addr))
}

/// Run one command and return what it printed (stdout and stderr) and its exit code.
pub async fn exec(h: &client::Handle<Handler>, command: &str) -> Result<(String, Option<u32>)> {
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, command).await?;
    let mut out = Vec::new();
    let mut code = None;
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::ExtendedData { data, .. } => out.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    Ok((String::from_utf8_lossy(&out).into_owned(), code))
}

/// Single-quote a value for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Add a public key to ~/.ssh/authorized_keys on the server (once), fixing permissions.
pub async fn install_public_key(params: SshParams, public_openssh: String, events: EventTx) -> Result<()> {
    let line = public_openssh.trim().to_string();
    if !line.starts_with("ssh-") && !line.starts_with("ecdsa-") {
        return Err(anyhow!("that doesn't look like an OpenSSH public key"));
    }
    let (h, _) = login(&params, &events).await?;
    let q = shell_quote(&line);
    let cmd = format!(
        "umask 077; mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && (grep -qxF {q} ~/.ssh/authorized_keys || printf '%s\\n' {q} >> ~/.ssh/authorized_keys) && chmod 700 ~/.ssh && chmod 600 ~/.ssh/authorized_keys && echo RR-KEY-OK"
    );
    let (out, code) = exec(&h, &cmd).await?;
    let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
    if out.contains("RR-KEY-OK") {
        Ok(())
    } else {
        Err(anyhow!("the server answered {}: {}", code.map(|c| c.to_string()).unwrap_or("nothing".into()), out.trim()))
    }
}

/// Make a new Ed25519 key pair. Returns (OpenSSH private key text, public key line).
pub fn generate_ed25519(comment: &str) -> Result<(String, String)> {
    let mut key = russh::keys::PrivateKey::random(&mut rand10::rng(), russh::keys::Algorithm::Ed25519)
        .map_err(|e| anyhow!("{e}"))?;
    key.set_comment(comment);
    let pem = key.to_openssh(russh::keys::ssh_key::LineEnding::LF).map_err(|e| anyhow!("{e}"))?.to_string();
    let public = key.public_key().to_openssh().map_err(|e| anyhow!("{e}"))?;
    Ok((pem, public))
}

async fn run(params: SshParams, mut cmd_rx: mpsc::UnboundedReceiver<SshCmd>, events: EventTx) -> Result<()> {
    let (h, addr) = login(&params, &events).await?;

    let channel = h.channel_open_session().await?;
    channel
        .request_pty(
            true,
            "xterm-256color",
            params.cols.max(20) as u32,
            params.rows.max(5) as u32,
            0,
            0,
            &[],
        )
        .await?;
    let _ = channel.set_env(false, "COLORTERM", "truecolor").await;
    channel.request_shell(true).await?;
    events.send(SshEvent::Connected { address: addr });

    let mut watcher = autosudo::Watcher::new(params.auto_sudo, !params.root_password.is_empty());
    let (mut reader, writer) = channel.split();

    let mut pending_startup: std::collections::VecDeque<String> = Default::default();
    if params.open_as_root {
        pending_startup.push_back("sudo -i".into());
    }
    if !params.startup_command.trim().is_empty() {
        pending_startup.push_back(params.startup_command.trim().to_string());
    }
    // Give the shell a moment to print its prompt before typing startup commands.
    let mut startup_at = tokio::time::Instant::now() + Duration::from_millis(700);
    let mut startup_done = pending_startup.is_empty();

    loop {
        tokio::select! {
            msg = reader.wait() => {
                match msg {
                    Some(ChannelMsg::Data { data }) => {
                        let bytes = data.to_vec();
                        let action = watcher.on_output(&bytes);
                        events.send(SshEvent::Output(bytes));
                        match action {
                            Some(Action::Fill(kind)) => {
                                let secret = match kind {
                                    Secret::Sudo => if params.sudo_password.is_empty() { params.password.clone() } else { params.sudo_password.clone() },
                                    Secret::Root => params.root_password.clone(),
                                };
                                if !secret.is_empty() {
                                    let mut line = Zeroizing::new(secret.as_bytes().to_vec());
                                    line.push(b'\r');
                                    writer.data_bytes(line.to_vec()).await?;
                                    events.send(SshEvent::SudoFilled(kind));
                                    if !startup_done {
                                        startup_at = tokio::time::Instant::now() + Duration::from_millis(1200);
                                    }
                                }
                            }
                            Some(Action::Rejected) => events.send(SshEvent::SudoRejected),
                            None => {}
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        events.send(SshEvent::Output(data.to_vec()));
                    }
                    Some(ChannelMsg::ExitStatus { .. }) | Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                        break;
                    }
                    _ => {}
                }
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(SshCmd::Data(bytes)) => {
                        watcher.on_input(&bytes);
                        writer.data_bytes(bytes).await?;
                    }
                    Some(SshCmd::Resize(c, r)) => {
                        let _ = writer.window_change(c.max(2) as u32, r.max(2) as u32, 0, 0).await;
                    }
                    Some(SshCmd::SetAutoSudo(on)) => watcher.enabled = on,
                    Some(SshCmd::Close) | None => {
                        let _ = writer.eof().await;
                        let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
                        return Ok(());
                    }
                }
            }
            _ = tokio::time::sleep_until(startup_at), if !startup_done => {
                // One command at a time, so a password prompt from the first one is never
                // answered with the text of the next command.
                if let Some(cmd) = pending_startup.pop_front() {
                    watcher.note_command(&cmd);
                    writer.data_bytes(format!("{cmd}\r").into_bytes()).await?;
                }
                if pending_startup.is_empty() {
                    startup_done = true;
                } else {
                    startup_at = tokio::time::Instant::now() + Duration::from_millis(2500);
                }
            }
        }
    }
    let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
    Ok(())
}

/// Check a private key and return its public half in OpenSSH form.
pub fn public_key_of(pem: &str, passphrase: &str) -> Result<String> {
    let pem = pem.trim();
    let key = if passphrase.is_empty() {
        russh::keys::decode_secret_key(pem, None)
    } else {
        russh::keys::decode_secret_key(pem, Some(passphrase))
    }?;
    Ok(key.public_key().to_openssh()?)
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Runs only when RR_TEST_SSH="host:port:user:password" points at a real server
    /// where that user may sudo. Checks login, the shell and auto sudo end to end.
    #[test]
    fn live_login_and_auto_sudo() {
        let Ok(spec) = std::env::var("RR_TEST_SSH") else { return };
        let parts: Vec<&str> = spec.splitn(4, ':').collect();
        let (host, port, user, pass) = (parts[0], parts[1].parse().unwrap(), parts[2], parts[3]);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let params = SshParams {
            label: "test".into(),
            addresses: vec!["203.0.113.1".into(), host.into()],
            port,
            username: user.into(),
            password: Zeroizing::new(pass.into()),
            sudo_password: Zeroizing::new(String::new()),
            root_password: Zeroizing::new(String::new()),
            private_key: None,
            auto_sudo: true,
            open_as_root: false,
            startup_command: String::new(),
            keepalive: true,
            known_fingerprint: None,
            cols: 100,
            rows: 30,
        };
        let h = spawn(rt.handle(), params, Arc::new(|| {}));
        let mut out = String::new();
        let mut sent = false;
        let mut filled = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(40);
        while std::time::Instant::now() < deadline {
            match h.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(SshEvent::HostKey { reply, .. }) => {
                    let _ = reply.send(true);
                }
                Ok(SshEvent::Connected { address }) => {
                    assert_eq!(address, host);
                }
                Ok(SshEvent::Output(b)) => out.push_str(&String::from_utf8_lossy(&b)),
                Ok(SshEvent::SudoFilled(_)) => filled = true,
                Ok(SshEvent::Closed(e)) => panic!("closed early: {e:?}\n{out}"),
                Ok(SshEvent::AuthFailed(e)) => panic!("auth failed: {e}"),
                _ => {}
            }
            if !sent && out.contains('$') {
                h.tx.send(SshCmd::Data(b"sudo -k; sudo whoami; echo DONE-$((40+2))\n".to_vec())).unwrap();
                sent = true;
            }
            if out.contains("DONE-42") {
                break;
            }
        }
        eprintln!("--- live session output ---\n{out}\n---");
        let _ = h.tx.send(SshCmd::Close);
        assert!(filled, "auto sudo never typed the password:\n{out}");
        assert!(out.contains("\nroot") || out.contains("root\r"), "sudo whoami didn't print root:\n{out}");
        assert!(!out.contains(pass), "password leaked into the terminal:\n{out}");
    }
}
