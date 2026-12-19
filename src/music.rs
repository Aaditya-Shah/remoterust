//! The launch music that plays under the first-run demo. It's a 16-second loop made by
//! scripts/make_demo_music.py (synthesised here, free to use), played with what each system
//! already has: PlaySound on Windows, afplay on macOS, and paplay, pw-play or aplay on Linux.

static LOOP: &[u8] = include_bytes!("../assets/sound/launch-loop.wav");

pub struct Music {
    #[cfg(not(windows))]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(not(windows))]
    child: std::sync::Arc<parking_lot::Mutex<Option<std::process::Child>>>,
}

impl Music {
    /// Starts the loop; it stops when the returned value is dropped.
    pub fn start() -> Option<Music> {
        if std::env::var_os("RR_NO_MUSIC").is_some() {
            return None;
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_LOOP, SND_MEMORY, SND_NODEFAULT};
            // SND_MEMORY reads the bytes in place; LOOP is 'static, so it outlives the sound.
            let ok = unsafe { PlaySoundW(LOOP.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_LOOP | SND_NODEFAULT) };
            return (ok != 0).then_some(Music {});
        }
        #[cfg(not(windows))]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::sync::Arc;
            let path = std::env::temp_dir().join("remoterust-launch-loop.wav");
            std::fs::write(&path, LOOP).ok()?;
            let players: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
                &[("afplay", &[])]
            } else {
                &[("paplay", &[]), ("pw-play", &[]), ("aplay", &["-q"])]
            };
            let (cmd, args) = players.iter().find(|(c, _)| which(c))?;
            let (cmd, args) = (cmd.to_string(), args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
            let stop = Arc::new(AtomicBool::new(false));
            let child: Arc<parking_lot::Mutex<Option<std::process::Child>>> = Arc::new(parking_lot::Mutex::new(None));
            let (s2, c2) = (stop.clone(), child.clone());
            std::thread::Builder::new()
                .name("rr-music".into())
                .spawn(move || {
                    while !s2.load(Ordering::Relaxed) {
                        let spawned = std::process::Command::new(&cmd)
                            .args(&args)
                            .arg(&path)
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn();
                        let Ok(ch) = spawned else { break };
                        *c2.lock() = Some(ch);
                        loop {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                            let mut g = c2.lock();
                            match g.as_mut().map(|c| c.try_wait()) {
                                Some(Ok(Some(status))) => {
                                    *g = None;
                                    if !status.success() {
                                        return; // no sound device: give up quietly
                                    }
                                    break;
                                }
                                Some(Ok(None)) => {}
                                _ => return,
                            }
                        }
                    }
                })
                .ok()?;
            Some(Music { stop, child })
        }
    }
}

impl Drop for Music {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::Audio::PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
        }
        #[cfg(not(windows))]
        {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(mut c) = self.child.lock().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

#[cfg(not(windows))]
fn which(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}
