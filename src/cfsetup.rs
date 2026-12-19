//! One-click relay setup: "Sign in with Cloudflare".
//!
//! 1. Cloudflare's own command-line tool (wrangler, through npx) opens the browser so the person
//!    signs in and presses Allow. This always happens, so they see which account is used.
//! 2. With the sign-in wrangler got, a small script talks to Cloudflare's API: it finds the
//!    account and, if the account has no workers.dev name yet, registers one (remoterust-xxxxxx).
//! 3. wrangler puts the relay (bundled here) on the account.
//! 4. RemoteRust tests the relay and saves its address.
//!
//! It needs Node.js on this PC; without it, the app offers Node's download page instead. The
//! sign-in token is only passed from wrangler to the script in memory; it isn't shown or saved.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

const WRANGLER_TOML: &str = include_str!("../relay/wrangler.toml");
const INDEX_JS: &str = include_str!("../relay/src/index.js");
const WRANGLER: &str = "wrangler@4";

/// Finds the account and makes sure it has a workers.dev name. Prints one JSON line.
const ACCOUNT_JS: &str = r#"
const token = process.env.RR_CF_TOKEN;
const out = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const api = async (path, opts = {}) => {
  const r = await fetch("https://api.cloudflare.com/client/v4" + path, {
    ...opts,
    headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
  });
  let body = {};
  try { body = await r.json(); } catch {}
  return body;
};
(async () => {
  const acc = await api("/accounts?per_page=50");
  if (!acc.success || !acc.result || !acc.result.length) {
    return out({ error: "accounts", detail: JSON.stringify(acc.errors || []) });
  }
  const a = acc.result[0];
  const base = { account: a.id, account_name: a.name || "", accounts: acc.result.length };
  const sub = await api(`/accounts/${a.id}/workers/subdomain`);
  if (sub.success && sub.result && sub.result.subdomain) {
    return out({ ...base, subdomain: sub.result.subdomain, created: false });
  }
  for (let i = 0; i < 6; i++) {
    const name = "remoterust-" + Math.random().toString(36).slice(2, 8);
    const put = await api(`/accounts/${a.id}/workers/subdomain`, { method: "PUT", body: JSON.stringify({ subdomain: name }) });
    if (put.success) return out({ ...base, subdomain: (put.result && put.result.subdomain) || name, created: true });
    const code = put.errors && put.errors[0] && put.errors[0].code;
    if (code !== 10031) return out({ ...base, error: "subdomain", detail: JSON.stringify(put.errors || []) });
  }
  out({ ...base, error: "subdomain", detail: "every name tried was taken" });
})().catch((e) => out({ error: "network", detail: String(e) }));
"#;

/// The steps shown to the person, in order.
pub const STAGES: [&str; 5] = ["Check for Node.js", "Sign in to Cloudflare", "Set up your workers.dev name", "Put the relay on your account", "Test the relay"];

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// Now on step `n` of [`STAGES`], with a line saying what's happening.
    Step(usize, String),
    Line(String),
    Done(String),
    Failed(Failure),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Node.js (npx) isn't installed.
    NoNode,
    /// The workers.dev name couldn't be made automatically; the page to pick one by hand.
    NeedsSubdomain(String),
    /// Sign-in didn't finish (closed the browser or pressed Deny).
    NotSignedIn,
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NoNode => write!(f, "Node.js isn't installed on this PC. Install it from nodejs.org, then press the button again."),
            Failure::NeedsSubdomain(_) => write!(
                f,
                "Cloudflare didn't let RemoteRust pick a workers.dev name for your account. Press Pick a name: type any name on the page that opens, then press Sign in with Cloudflare again."
            ),
            Failure::NotSignedIn => write!(f, "Sign-in didn't finish. Press the button again and choose Allow in the browser."),
            Failure::Other(s) => write!(f, "{s}"),
        }
    }
}

/// The relay's address in wrangler's output, e.g. `https://remoterust-relay.name.workers.dev`.
pub fn find_url(text: &str) -> Option<String> {
    for word in text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '(' || c == ')') {
        let w = word.trim_end_matches(|c: char| c == '.' || c == ',' || c == ';');
        if w.starts_with("https://") && w.ends_with(".workers.dev") && !w.contains('@') {
            return Some(w.to_string());
        }
    }
    None
}

fn tool(name: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        c.args(["/C", name]).creation_flags(0x0800_0000);
        c
    }
    #[cfg(not(windows))]
    Command::new(name)
}

fn npx() -> Command {
    tool("npx")
}

fn has_node() -> bool {
    npx().arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn wrangler(dir: &Path) -> Command {
    let mut c = npx();
    c.arg("--yes").arg(WRANGLER).current_dir(dir).env("WRANGLER_SEND_METRICS", "false").env("NO_COLOR", "1").stdin(Stdio::null());
    c
}

/// Runs a command, passing each output line on; returns all output and whether it succeeded.
fn run(mut cmd: Command, tx: &mpsc::Sender<Progress>, repaint: &dyn Fn()) -> Result<(String, bool), Failure> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Failure::Other(format!("Couldn't start Cloudflare's tool: {e}")))?;
    let mut all = String::new();
    let (ltx, lrx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
    {
        let ltx = ltx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let _ = ltx.send(line);
            }
        }));
    }
    drop(ltx);
    for line in lrx {
        let clean: String = line.chars().filter(|c| !c.is_control()).collect();
        all.push_str(&clean);
        all.push('\n');
        if !clean.trim().is_empty() {
            let _ = tx.send(Progress::Line(clean.chars().take(160).collect()));
            repaint();
        }
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|e| Failure::Other(e.to_string()))?;
    Ok((all, status.success()))
}

/// Runs a command quietly (its output may hold the sign-in token, so none of it is shown).
fn run_quiet(mut cmd: Command) -> Option<String> {
    let out = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

fn last_line(all: &str) -> String {
    all.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(200).collect()
}

/// Pulls `"key":"value"` or `"key":number/bool` out of one line of JSON.
fn json_str(line: &str, key: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    match v.get(key)? {
        serde_json::Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn first_json_line(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| l.starts_with('{')).map(str::to_string)
}

/// Writes the relay into `dir` (inside RemoteRust's data folder).
fn write_relay(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::write(dir.join("wrangler.toml"), WRANGLER_TOML)?;
    std::fs::write(dir.join("src").join("index.js"), INDEX_JS)?;
    std::fs::write(dir.join("rr-account.mjs"), ACCOUNT_JS)?;
    Ok(())
}

/// Signs in (browser), sets up the account, deploys and tests. Runs on its own thread;
/// progress arrives on the receiver.
pub fn start(data_dir: PathBuf, repaint: std::sync::Arc<dyn Fn() + Send + Sync>) -> mpsc::Receiver<Progress> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("rr-cloudflare".into())
        .spawn(move || {
            let step = |n: usize, text: &str| {
                let _ = tx.send(Progress::Step(n, text.to_string()));
                repaint();
            };
            let r = (|| -> Result<String, Failure> {
                step(0, "Checking for Node.js");
                if !has_node() {
                    return Err(Failure::NoNode);
                }
                let dir = data_dir.join("relay");
                write_relay(&dir).map_err(|e| Failure::Other(format!("Couldn't write the relay files: {e}")))?;

                step(1, "Your browser is opening Cloudflare. Sign in (or make a free account) and press Allow.");
                let mut login = wrangler(&dir);
                login.arg("login");
                let (out, ok) = run(login, &tx, &*repaint)?;
                let low = out.to_lowercase();
                if !ok || low.contains("denied") || low.contains("error") && !low.contains("successfully logged in") {
                    return Err(Failure::NotSignedIn);
                }

                step(2, "Checking your account's workers.dev name");
                let mut tok = wrangler(&dir);
                tok.args(["auth", "token", "--json"]);
                let token = run_quiet(tok).and_then(|o| first_json_line(&o)).and_then(|l| json_str(&l, "token")).ok_or_else(|| {
                    Failure::Other("Signed in, but Cloudflare's tool didn't share the sign-in. Press the button again.".into())
                })?;
                let mut node = tool("node");
                node.arg("rr-account.mjs").current_dir(&dir).env("RR_CF_TOKEN", &token).stdin(Stdio::null());
                let info = run_quiet(node).and_then(|o| first_json_line(&o)).ok_or_else(|| Failure::Other("Couldn't reach Cloudflare's API. Check your internet connection and press the button again.".into()))?;
                drop(token);
                let account = json_str(&info, "account").unwrap_or_default();
                if let Some(e) = json_str(&info, "error") {
                    if e == "subdomain" && !account.is_empty() {
                        return Err(Failure::NeedsSubdomain(account));
                    }
                    let detail = json_str(&info, "detail").unwrap_or_default();
                    return Err(Failure::Other(format!("Cloudflare's API said no ({e}): {}", detail.chars().take(160).collect::<String>())));
                }
                let sub = json_str(&info, "subdomain").unwrap_or_default();
                if json_str(&info, "created").as_deref() == Some("true") {
                    let _ = tx.send(Progress::Line(format!("Made your workers.dev name: {sub}.workers.dev")));
                } else {
                    let _ = tx.send(Progress::Line(format!("Your workers.dev name: {sub}.workers.dev")));
                }
                if json_str(&info, "accounts").map(|n| n != "1").unwrap_or(false) {
                    let name = json_str(&info, "account_name").unwrap_or_default();
                    let _ = tx.send(Progress::Line(format!("You have more than one Cloudflare account; using \u{201c}{name}\u{201d}.")));
                }

                step(3, "Putting the relay on your account");
                let mut deploy = wrangler(&dir);
                deploy.arg("deploy").env("CLOUDFLARE_ACCOUNT_ID", &account);
                let (out, ok) = run(deploy, &tx, &*repaint)?;
                let url = find_url(&out).or_else(|| (!sub.is_empty() && ok).then(|| format!("https://remoterust-relay.{sub}.workers.dev")));
                let Some(url) = url else {
                    return Err(Failure::Other(format!("Cloudflare's tool stopped: {}", last_line(&out))));
                };

                step(4, "Testing your relay (a new workers.dev name can take a minute to start working)");
                let started = std::time::Instant::now();
                loop {
                    match crate::relay::test_blocking(&url) {
                        Ok(()) => break,
                        Err(e) if started.elapsed() > std::time::Duration::from_secs(120) => {
                            return Err(Failure::Other(format!("The relay is on your account at {url}, but it didn't answer yet ({e}). Press Test in a few minutes.")));
                        }
                        Err(_) => std::thread::sleep(std::time::Duration::from_secs(5)),
                    }
                }
                Ok(url)
            })();
            let _ = tx.send(match r {
                Ok(url) => Progress::Done(url),
                Err(e) => Progress::Failed(e),
            });
            repaint();
        })
        .expect("cloudflare thread");
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_relay_address() {
        let out = "Total Upload: 5.12 KiB\nUploaded remoterust-relay (3.1 sec)\nDeployed remoterust-relay triggers (0.9 sec)\n  https://remoterust-relay.alex-123.workers.dev\nCurrent Version ID: abc";
        assert_eq!(find_url(out).as_deref(), Some("https://remoterust-relay.alex-123.workers.dev"));
        assert_eq!(find_url("Published (https://remoterust-relay.x.workers.dev)."), Some("https://remoterust-relay.x.workers.dev".into()));
        assert_eq!(find_url("see https://developers.cloudflare.com/workers"), None);
    }

    #[test]
    fn reads_the_account_script_output() {
        let line = first_json_line("noise\n{\"account\":\"abc\",\"subdomain\":\"remoterust-x1\",\"created\":true,\"accounts\":1}\n").unwrap();
        assert_eq!(json_str(&line, "account").as_deref(), Some("abc"));
        assert_eq!(json_str(&line, "created").as_deref(), Some("true"));
        assert_eq!(json_str(&line, "accounts").as_deref(), Some("1"));
        assert_eq!(json_str(&line, "error"), None);
    }
}
