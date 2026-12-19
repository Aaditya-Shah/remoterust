//! RemoteRust: remote desktop (RDP) and SSH for every device you own.
//!
//! The app itself. `src/main.rs` starts it on Windows, macOS and Linux; `android/` starts it
//! as an Android app with the same code.

mod app;
mod autosudo;
mod cfsetup;
mod firewall;
mod host;
mod icons;
mod keygrab;
mod kvm;
mod lan;
mod sftp;
mod model;
mod music;
mod probe;
mod rdp;
mod relay;
mod ssh;
mod tailscale;
mod tunnel;
mod term;
mod theme;
mod vault;

/// Hooks the Android launcher fills in, so the app can see what only the phone knows.
pub mod platform {
    use std::sync::OnceLock;

    /// What the phone tells the app.
    pub struct Hooks {
        /// The visible part of the window in pixels (left, top, right, bottom) and the whole
        /// window's size (width, height). It shrinks when the on-screen keyboard opens.
        pub visible_rect: Box<dyn Fn() -> Option<([f32; 4], [f32; 2])> + Send + Sync>,
        /// Opens a web address in the phone's browser.
        pub open_url: Box<dyn Fn(&str) + Send + Sync>,
        /// Shows (true) or hides (false) the on-screen keyboard.
        pub keyboard: Box<dyn Fn(bool) + Send + Sync>,
    }

    static HOOKS: OnceLock<Hooks> = OnceLock::new();

    /// Called once by the Android launcher.
    pub fn set(hooks: Hooks) {
        let _ = HOOKS.set(hooks);
    }

    /// Opens a web address with the phone's browser; false where there's no such hook.
    pub(crate) fn open_url(url: &str) -> bool {
        match HOOKS.get() {
            Some(h) => {
                (h.open_url)(url);
                true
            }
            None => false,
        }
    }

    /// Shows or hides the phone's on-screen keyboard (nothing elsewhere).
    pub(crate) fn keyboard(show: bool) {
        if let Some(h) = HOOKS.get() {
            (h.keyboard)(show);
        }
    }

    /// How much of each edge (left, top, right, bottom) is covered, in pixels: the status bar,
    /// the navigation bar and the on-screen keyboard.
    pub(crate) fn covered_px() -> Option<[f32; 4]> {
        let ([l, t, r, b], [w, h]) = (HOOKS.get()?.visible_rect)()?;
        if r <= l || b <= t || w <= 0.0 || h <= 0.0 {
            return None;
        }
        Some([l.max(0.0), t.max(0.0), (w - r).max(0.0), (h - b).max(0.0)])
    }
}

/// The windowing library, re-exported so the Android launcher uses the same version.
pub use eframe;

/// Runs RemoteRust with the given window options (used by the Android launcher).
pub fn run(options: eframe::NativeOptions) -> eframe::Result<()> {
    eframe::run_native("RemoteRust", options, Box::new(|cc| Ok(Box::new(app::RemoteRust::new(cc)))))
}

/// Starts the desktop app (Windows, macOS, Linux).
pub fn desktop_main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("RR_LOG").unwrap_or_else(|_| "warn".into()))
        .init();

    let icon = image::load_from_memory(include_bytes!("../assets/icon/remoterust-256.png"))
        .ok()
        .map(|i| {
            let i = i.to_rgba8();
            egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }
        });

    // RR_WINDOW=1920x1080 sets the starting size (used to record the demo video).
    let size = std::env::var("RR_WINDOW")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?])))
        .unwrap_or([1280.0, 800.0]);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("RemoteRust")
        .with_app_id("remoterust")
        .with_inner_size(size)
        .with_min_inner_size([760.0, 520.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let make = |renderer: eframe::Renderer| eframe::NativeOptions { viewport: viewport.clone(), renderer, ..Default::default() };
    let wanted = std::env::var("RR_RENDERER").unwrap_or_default();
    #[cfg(windows)]
    {
        // Direct3D first; if this PC can't do it, fall back to OpenGL.
        if wanted != "opengl" {
            match eframe::run_native("RemoteRust", make(eframe::Renderer::Wgpu), Box::new(|cc| Ok(Box::new(app::RemoteRust::new(cc))))) {
                Ok(()) => return Ok(()),
                Err(e) => tracing::warn!("Direct3D renderer failed ({e}), trying OpenGL"),
            }
        }
    }
    let _ = &wanted;
    eframe::run_native("RemoteRust", make(eframe::Renderer::Glow), Box::new(|cc| Ok(Box::new(app::RemoteRust::new(cc)))))
}
