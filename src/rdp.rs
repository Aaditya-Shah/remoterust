//! RDP session: runs IronRDP on its own thread and draws the remote desktop as an egui texture.

use std::collections::HashSet;
use std::num::NonZeroU16;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Color32, ColorImage, Key, Rect, Sense, TextureHandle, TextureOptions, Ui};
use ironrdp::input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_client::config::{ClipboardType, ConfigBuilder, Destination, MissingField};
use ironrdp_client::rdp::{AutoReconnectDecision, RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent};
use smallvec::SmallVec;
use zeroize::Zeroizing;

use crate::model::RdpScaling;

pub struct RdpParams {
    pub label: String,
    pub addresses: Vec<String>,
    pub port: u16,
    pub username: String,
    pub password: Zeroizing<String>,
    pub domain: String,
    pub width: u16,
    pub height: u16,
    pub scaling: RdpScaling,
    pub clipboard: bool,
    pub speed: crate::model::RdpSpeed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RdpState {
    Connecting(String),
    Connected,
    Reconnecting(u32, u32),
    Failed(String),
    Closed(String),
}

enum Msg {
    Status(String),
    Address(String),
    /// The PC answered on another port than the one saved (3389 vs RemoteRust's 3390).
    Port(u16),
    Out(RdpOutputEvent),
    Sender(RdpInputSender),
    Done(Option<String>),
}

pub struct RdpSession {
    pub state: RdpState,
    pub address: Option<String>,
    /// Set when the PC was found on another port than the device's, so it can be saved.
    pub found_port: Option<u16>,
    pub scaling: RdpScaling,
    rx: mpsc::Receiver<Msg>,
    input: Option<RdpInputSender>,
    db: Database,
    texture: Option<TextureHandle>,
    fb_size: (u16, u16),
    cursor: Option<(TextureHandle, [f32; 2])>,
    cursor_hidden: bool,
    pending_size: Option<((u16, u16), Instant)>,
    sent_size: (u16, u16),
    pressed: HashSet<u16>,
    mods: egui::Modifiers,
    pub frames: u64,
    /// A copy of the remote screen in memory (0x00RRGGBB), for device-card pictures.
    fb: Vec<u32>,
    pub focused: bool,
    /// Send the Windows key, Alt+Tab and similar to the remote side while focused.
    pub grab_keys: bool,
    started: Instant,
    /// When connecting by ID: the local port that leads through the relay (stops with the tab).
    pub bridge: Option<crate::relay::ClientBridge>,
    /// Phones and tablets: typed text goes as characters (on-screen keyboards don't send
    /// physical keys reliably) and two fingers scroll.
    pub touch_mode: bool,
    wheel_accum: f32,
    /// Where the desktop is on screen (for the on-screen keyboard).
    pub view_rect: Rect,
    /// The desktop was tapped this frame.
    pub tapped: bool,
}

const SHIFT_L: Scancode = Scancode::from_u8(false, 0x2A);
const CTRL_L: Scancode = Scancode::from_u8(false, 0x1D);
const ALT_L: Scancode = Scancode::from_u8(false, 0x38);

impl RdpSession {
    pub fn start(params: RdpParams, repaint: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::channel();
        let scaling = params.scaling;
        let size = (params.width, params.height);
        std::thread::Builder::new()
            .name(format!("rdp-{}", params.label))
            .spawn(move || run_thread(params, tx, repaint))
            .expect("spawn rdp thread");
        Self {
            state: RdpState::Connecting("Connecting…".into()),
            address: None,
            found_port: None,
            scaling,
            rx,
            input: None,
            db: Database::new(),
            texture: None,
            fb_size: (0, 0),
            cursor: None,
            cursor_hidden: false,
            pending_size: None,
            sent_size: size,
            pressed: HashSet::new(),
            mods: Default::default(),
            frames: 0,
            fb: Vec::new(),
            focused: false,
            grab_keys: true,
            touch_mode: false,
            wheel_accum: 0.0,
            view_rect: Rect::NOTHING,
            tapped: false,
            started: Instant::now(),
            bridge: None,
        }
    }

    /// A session that only shows a picture, for the product demo. Nothing connects.
    pub fn showcase(ctx: &egui::Context, img: ColorImage, address: &str) -> Self {
        let (tx, rx) = mpsc::channel();
        std::mem::forget(tx);
        let size = (img.width() as u16, img.height() as u16);
        let texture = ctx.load_texture("rdp-showcase", img, TextureOptions::LINEAR);
        Self {
            state: RdpState::Connected,
            address: Some(address.to_string()),
            found_port: None,
            scaling: RdpScaling::ScalePicture,
            rx,
            input: None,
            db: Database::new(),
            texture: Some(texture),
            fb_size: size,
            cursor: None,
            cursor_hidden: false,
            pending_size: None,
            sent_size: size,
            pressed: HashSet::new(),
            mods: Default::default(),
            frames: 1,
            fb: Vec::new(),
            focused: false,
            grab_keys: false,
            touch_mode: false,
            wheel_accum: 0.0,
            view_rect: Rect::NOTHING,
            tapped: false,
            started: Instant::now(),
            bridge: None,
        }
    }

    /// A session that couldn't even start (for example, no relay address set).
    pub fn failed(message: String) -> Self {
        let (tx, rx) = mpsc::channel();
        drop(tx);
        Self {
            state: RdpState::Failed(message),
            address: None,
            found_port: None,
            scaling: RdpScaling::ScalePicture,
            rx,
            input: None,
            db: Database::new(),
            texture: None,
            fb_size: (0, 0),
            cursor: None,
            cursor_hidden: false,
            pending_size: None,
            sent_size: (0, 0),
            pressed: HashSet::new(),
            mods: Default::default(),
            frames: 0,
            fb: Vec::new(),
            focused: false,
            grab_keys: false,
            touch_mode: false,
            wheel_accum: 0.0,
            view_rect: Rect::NOTHING,
            tapped: false,
            started: Instant::now(),
            bridge: None,
        }
    }

    pub fn close(&mut self) {
        if let Some(i) = &self.input {
            i.request_close();
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self.state, RdpState::Connecting(_) | RdpState::Connected | RdpState::Reconnecting(..))
    }

    fn send(&mut self, ops: impl IntoIterator<Item = Operation>) {
        let events = self.db.apply(ops);
        if events.is_empty() {
            return;
        }
        if let Some(i) = &self.input {
            let _ = i.try_send(RdpInputEvent::FastPath(events));
        }
    }

    /// Release every key we pressed, so nothing stays stuck when focus leaves.
    fn release_all(&mut self) {
        let ops: SmallVec<[Operation; 8]> = self
            .pressed
            .drain()
            .map(|c| Operation::KeyReleased(Scancode::from_u16(c)))
            .collect();
        let mut ops: Vec<Operation> = ops.into_iter().collect();
        for sc in [SHIFT_L, CTRL_L, ALT_L] {
            ops.push(Operation::KeyReleased(sc));
        }
        self.mods = Default::default();
        self.send(ops);
    }

    /// Send Ctrl+Alt+Del (the OS keeps this combination for itself, so we offer a button).
    pub fn send_ctrl_alt_del(&mut self) {
        let del = Scancode::from_u8(true, 0x53);
        self.send([
            Operation::KeyPressed(CTRL_L),
            Operation::KeyPressed(ALT_L),
            Operation::KeyPressed(del),
            Operation::KeyReleased(del),
            Operation::KeyReleased(ALT_L),
            Operation::KeyReleased(CTRL_L),
        ]);
    }

    /// Press and let go of one key (phones: the extra keys row).
    pub fn tap_key(&mut self, extended: bool, code: u8) {
        let sc = Scancode::from_u8(extended, code);
        self.send([Operation::KeyPressed(sc), Operation::KeyReleased(sc)]);
    }

    /// The Windows key (opens Start).
    pub fn send_windows_key(&mut self) {
        self.tap_key(true, 0x5B);
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Status(s) => {
                    if !matches!(self.state, RdpState::Connected) {
                        self.state = RdpState::Connecting(s);
                    }
                }
                Msg::Address(a) => {
                    // Through the relay the address is just 127.0.0.1; say what it really is.
                    self.address = Some(if self.bridge.is_some() { "through your relay".into() } else { a });
                }
                Msg::Port(p) => self.found_port = Some(p),
                Msg::Sender(s) => self.input = Some(s),
                Msg::Done(err) => {
                    self.input = None;
                    let relay_err = self.bridge.as_ref().and_then(|b| b.error.lock().clone());
                    self.state = match err {
                        Some(_) if relay_err.is_some() => RdpState::Failed(relay_err.map(|e| e.to_string()).unwrap_or_default()),
                        Some(e) => RdpState::Failed(e),
                        None => match &self.state {
                            RdpState::Failed(e) => RdpState::Failed(e.clone()),
                            _ => RdpState::Closed("The session ended.".into()),
                        },
                    };
                }
                Msg::Out(ev) => self.on_output(ctx, ev),
            }
        }
    }

    fn on_output(&mut self, ctx: &egui::Context, ev: RdpOutputEvent) {
        match ev {
            RdpOutputEvent::Connected => self.state = RdpState::Connected,
            RdpOutputEvent::AutoReconnected => self.state = RdpState::Connected,
            RdpOutputEvent::AutoReconnecting {
                attempt,
                maximum_attempts,
                response,
                ..
            } => {
                self.state = RdpState::Reconnecting(attempt, maximum_attempts);
                let _ = response.send(AutoReconnectDecision::Continue);
            }
            RdpOutputEvent::Image { buffer, width, height } => {
                self.state = RdpState::Connected;
                let (w, h) = (width.get(), height.get());
                let img = to_image(&buffer, w as usize, h as usize);
                self.fb.clear();
                self.fb.extend_from_slice(&buffer[..buffer.len().min(w as usize * h as usize)]);
                self.set_full(ctx, img, (w, h));
            }
            RdpOutputEvent::DesktopUpdate(update) => {
                self.state = RdpState::Connected;
                let (buffer, width, height, region) = update.into_parts();
                let (w, h) = (width.get(), height.get());
                if self.texture.is_none() || self.fb_size != (w, h) {
                    self.set_full(ctx, ColorImage::filled([w as usize, h as usize], Color32::BLACK), (w, h));
                }
                let rw = (region.right - region.left + 1) as usize;
                let rh = (region.bottom - region.top + 1) as usize;
                let img = to_image(&buffer, rw, rh);
                let (fw, fh) = (w as usize, h as usize);
                if self.fb.len() != fw * fh {
                    self.fb = vec![0; fw * fh];
                }
                for row in 0..rh {
                    let y = region.top as usize + row;
                    let x = region.left as usize;
                    if y >= fh || x + rw > fw || (row + 1) * rw > buffer.len() {
                        break;
                    }
                    self.fb[y * fw + x..y * fw + x + rw].copy_from_slice(&buffer[row * rw..(row + 1) * rw]);
                }
                if let Some(t) = &mut self.texture {
                    t.set_partial([region.left as usize, region.top as usize], img, TextureOptions::LINEAR);
                }
                self.frames += 1;
            }
            RdpOutputEvent::DesktopSize(size) => {
                self.fb_size = (size.width, size.height);
            }
            RdpOutputEvent::PointerDefault => {
                self.cursor = None;
                self.cursor_hidden = false;
            }
            RdpOutputEvent::PointerHidden => self.cursor_hidden = true,
            RdpOutputEvent::PointerBitmap(p) => {
                self.cursor_hidden = false;
                if p.width > 0 && p.height > 0 && p.bitmap_data.len() == p.width as usize * p.height as usize * 4 {
                    let img = ColorImage::from_rgba_premultiplied([p.width as usize, p.height as usize], &p.bitmap_data);
                    let tex = ctx.load_texture("rdp-cursor", img, TextureOptions::NEAREST);
                    self.cursor = Some((tex, [p.hotspot_x as f32, p.hotspot_y as f32]));
                }
            }
            RdpOutputEvent::ConnectionFailure(e) => {
                self.state = RdpState::Failed(friendly_error(&format!("{e:#}")));
            }
            RdpOutputEvent::LogonError(e) => {
                tracing::warn!("rdp logon error: {e:?}");
            }
            RdpOutputEvent::Terminated(result) => {
                self.state = match result {
                    Ok(reason) => RdpState::Closed(format!("Disconnected ({reason:?}).")),
                    Err(e) => RdpState::Failed(friendly_error(&format!("{e:#}"))),
                };
            }
            _ => {}
        }
    }

    /// A small PNG of the remote screen as it is now, `max_w` pixels wide.
    pub fn thumbnail_png(&self, max_w: u32) -> Option<Vec<u8>> {
        let (w, h) = (self.fb_size.0 as u32, self.fb_size.1 as u32);
        if w == 0 || h == 0 || self.fb.len() != (w * h) as usize || self.frames == 0 {
            return None;
        }
        // Skip an all-black screen (still drawing, or a locked display).
        if self.fb.iter().step_by(97).all(|p| p & 0xFFFFFF == 0) {
            return None;
        }
        let tw = max_w.min(w);
        let th = (h as u64 * tw as u64 / w as u64).max(1) as u32;
        let mut out = image::RgbImage::new(tw, th);
        // Box filter: average the source pixels behind each thumbnail pixel.
        for ty in 0..th {
            let y0 = ty * h / th;
            let y1 = ((ty + 1) * h / th).max(y0 + 1).min(h);
            for tx in 0..tw {
                let x0 = tx * w / tw;
                let x1 = ((tx + 1) * w / tw).max(x0 + 1).min(w);
                let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
                let step = ((y1 - y0) / 4).max(1);
                let xstep = ((x1 - x0) / 4).max(1);
                let mut y = y0;
                while y < y1 {
                    let mut x = x0;
                    while x < x1 {
                        let px = self.fb[(y * w + x) as usize];
                        r += (px >> 16) & 0xFF;
                        g += (px >> 8) & 0xFF;
                        b += px & 0xFF;
                        n += 1;
                        x += xstep;
                    }
                    y += step;
                }
                out.put_pixel(tx, ty, image::Rgb([(r / n) as u8, (g / n) as u8, (b / n) as u8]));
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(out).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(png)
    }

    fn set_full(&mut self, ctx: &egui::Context, img: ColorImage, size: (u16, u16)) {
        self.fb_size = size;
        match &mut self.texture {
            Some(t) if t.resolution() == [size.0 as usize, size.1 as usize] => t.set(img, TextureOptions::LINEAR),
            _ => self.texture = Some(ctx.load_texture("rdp-desktop", img, TextureOptions::LINEAR)),
        }
        self.frames += 1;
    }

    /// Draw the session into the remaining space and forward input.
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        if self.is_live() {
            // Keep reading frames while connected, even when the mouse is still.
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        let avail = ui.available_rect_before_wrap();
        let (rect, response) = ui.allocate_exact_size(avail.size(), Sense::click_and_drag());
        self.view_rect = rect;
        self.tapped = response.clicked();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(0x0C, 0x0C, 0x0F));

        // Dynamic resize: ask the server for the view size once it has been stable for a moment.
        if self.scaling == RdpScaling::FitToWindow && matches!(self.state, RdpState::Connected) {
            let ppp = ctx.pixels_per_point();
            let want = (
                ((rect.width() * ppp) as u16).clamp(640, 8192) & !1,
                ((rect.height() * ppp) as u16).clamp(480, 8192),
            );
            if want != self.sent_size {
                match self.pending_size {
                    Some((p, t)) if p == want => {
                        if t.elapsed() > Duration::from_millis(600) {
                            if let Some(i) = &self.input {
                                let _ = i.try_send(RdpInputEvent::Resize {
                                    width: want.0,
                                    height: want.1,
                                    scale_factor: (ppp * 100.0).round() as u32,
                                    physical_size: None,
                                });
                            }
                            self.sent_size = want;
                            self.pending_size = None;
                        } else {
                            ctx.request_repaint_after(Duration::from_millis(200));
                        }
                    }
                    _ => {
                        self.pending_size = Some((want, Instant::now()));
                        ctx.request_repaint_after(Duration::from_millis(650));
                    }
                }
            }
        }

        let Some(tex) = &self.texture else {
            self.paint_status(ui, rect);
            return;
        };

        // Fit the picture keeping its shape.
        let fb = vec2(self.fb_size.0 as f32, self.fb_size.1 as f32);
        let scale = (rect.width() / fb.x).min(rect.height() / fb.y);
        let size = fb * scale;
        let img_rect = Rect::from_center_size(rect.center(), size);
        painter.image(tex.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        if !matches!(self.state, RdpState::Connected) {
            painter.rect_filled(img_rect, 0.0, Color32::from_black_alpha(140));
            self.paint_status(ui, rect);
        }

        // ---- focus ----
        if response.clicked() || response.drag_started() || response.secondary_clicked() {
            response.request_focus();
        }
        let focused = response.has_focus();
        if self.focused && !focused {
            crate::keygrab::release();
            let _ = crate::keygrab::take();
            self.release_all();
        }
        self.focused = focused;
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
        }

        // ---- mouse ----
        let to_remote = |p: egui::Pos2| -> Option<MousePosition> {
            if !img_rect.contains(p) {
                return None;
            }
            let x = ((p.x - img_rect.left()) / scale).clamp(0.0, fb.x - 1.0) as u16;
            let y = ((p.y - img_rect.top()) / scale).clamp(0.0, fb.y - 1.0) as u16;
            Some(MousePosition { x, y })
        };

        let hovering = response.hovered();
        let events = ui.input(|i| i.events.clone());
        let mut ops: Vec<Operation> = Vec::new();
        // Phones and tablets: a long press is a right-click.
        if response.long_touched() {
            if let Some(p) = response.interact_pointer_pos().and_then(|p| to_remote(p)) {
                ops.push(Operation::MouseButtonReleased(MouseButton::Left));
                ops.push(Operation::MouseMove(p));
                ops.push(Operation::MouseButtonPressed(MouseButton::Right));
                ops.push(Operation::MouseButtonReleased(MouseButton::Right));
            }
        }
        // Two fingers: scroll (and never press a button while doing it).
        let two_fingers = self.touch_mode && ui.input(|i| i.multi_touch().map(|t| t.num_touches >= 2).unwrap_or(false));
        if two_fingers {
            let dy = ui.input(|i| i.multi_touch().map(|t| t.translation_delta.y).unwrap_or(0.0));
            self.wheel_accum += dy * 4.0;
            let units = self.wheel_accum.trunc();
            if units.abs() >= 1.0 {
                self.wheel_accum -= units;
                ops.push(Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: units.clamp(-3000.0, 3000.0) as i16 }));
            }
            if self.db.mouse_buttons_state().any() {
                ops.push(Operation::MouseButtonReleased(MouseButton::Left));
            }
        }
        for ev in &events {
            match ev {
                egui::Event::PointerButton { .. } if two_fingers => {}
                egui::Event::PointerMoved(p) if hovering || focused => {
                    if let Some(pos) = to_remote(*p) {
                        ops.push(Operation::MouseMove(pos));
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, .. } if hovering || (focused && !pressed) => {
                    if let Some(p) = to_remote(*pos) {
                        ops.push(Operation::MouseMove(p));
                    }
                    let b = match button {
                        egui::PointerButton::Primary => MouseButton::Left,
                        egui::PointerButton::Secondary => MouseButton::Right,
                        egui::PointerButton::Middle => MouseButton::Middle,
                        egui::PointerButton::Extra1 => MouseButton::X1,
                        egui::PointerButton::Extra2 => MouseButton::X2,
                    };
                    ops.push(if *pressed {
                        Operation::MouseButtonPressed(b)
                    } else {
                        Operation::MouseButtonReleased(b)
                    });
                }
                egui::Event::MouseWheel { unit, delta, .. } if hovering => {
                    let k = match unit {
                        egui::MouseWheelUnit::Point => 3.0,
                        egui::MouseWheelUnit::Line => 120.0,
                        egui::MouseWheelUnit::Page => 360.0,
                    };
                    if delta.y.abs() > 0.01 {
                        ops.push(Operation::WheelRotations(WheelRotations {
                            is_vertical: true,
                            rotation_units: (delta.y * k).clamp(-3000.0, 3000.0) as i16,
                        }));
                    }
                    if delta.x.abs() > 0.01 {
                        ops.push(Operation::WheelRotations(WheelRotations {
                            is_vertical: false,
                            rotation_units: (-delta.x * k).clamp(-3000.0, 3000.0) as i16,
                        }));
                    }
                }
                _ => {}
            }
        }

        // ---- keyboard ----
        let grabbing = focused && self.grab_keys && ctx.input(|i| i.focused) && matches!(self.state, RdpState::Connected);
        if grabbing {
            crate::keygrab::want();
            for k in crate::keygrab::take() {
                let sc = Scancode::from_u8(k.extended, k.code);
                if k.pressed {
                    self.pressed.insert(sc.as_u16());
                    ops.push(Operation::KeyPressed(sc));
                } else {
                    self.pressed.remove(&sc.as_u16());
                    ops.push(Operation::KeyReleased(sc));
                }
            }
        } else if focused {
            crate::keygrab::release();
        }
        if focused {
            for ev in &events {
                match ev {
                    egui::Event::ModifiersChanged(m) => {
                        let m = *m;
                        let pairs = [(m.shift, self.mods.shift, SHIFT_L), (m.ctrl, self.mods.ctrl, CTRL_L), (m.alt, self.mods.alt, ALT_L)];
                        for (now, before, sc) in pairs {
                            if now != before {
                                ops.push(if now { Operation::KeyPressed(sc) } else { Operation::KeyReleased(sc) });
                            }
                        }
                        self.mods = m;
                    }
                    // On-screen keyboards: letters, digits and symbols come as text.
                    egui::Event::Text(t) if self.touch_mode => {
                        for ch in t.chars() {
                            ops.push(Operation::UnicodeKeyPressed(ch));
                            ops.push(Operation::UnicodeKeyReleased(ch));
                        }
                    }
                    egui::Event::Key { key, .. } if self.touch_mode && makes_text(*key) => {}
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed,
                        ..
                    } => {
                        let k = if self.touch_mode { *key } else { physical_key.unwrap_or(*key) };
                        if let Some(sc) = scancode(k) {
                            let code = sc.as_u16();
                            if *pressed {
                                self.pressed.insert(code);
                                ops.push(Operation::KeyPressed(sc));
                            } else {
                                self.pressed.remove(&code);
                                ops.push(Operation::KeyReleased(sc));
                            }
                        }
                    }
                    // egui turns Ctrl+C / Ctrl+X / Ctrl+V into these, so send the letter ourselves.
                    // The clipboard itself is shared by the RDP clipboard channel.
                    egui::Event::Copy => tap(&mut ops, Scancode::from_u8(false, 0x2E)),
                    egui::Event::Cut => tap(&mut ops, Scancode::from_u8(false, 0x2D)),
                    egui::Event::Paste(_) => tap(&mut ops, Scancode::from_u8(false, 0x2F)),
                    _ => {}
                }
            }
        }
        if !ops.is_empty() && matches!(self.state, RdpState::Connected) {
            self.send(ops);
        }

        // ---- cursor ----
        if hovering && matches!(self.state, RdpState::Connected) {
            if let Some(p) = response.hover_pos() {
                if img_rect.contains(p) {
                    if self.cursor_hidden {
                        ctx.set_cursor_icon(egui::CursorIcon::None);
                    } else if let Some((tex, hot)) = &self.cursor {
                        ctx.set_cursor_icon(egui::CursorIcon::None);
                        let k = scale;
                        let s = tex.resolution_vec2() * k;
                        let min = p - vec2(hot[0], hot[1]) * k;
                        ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, response.id.with("cur"))).image(
                            tex.id(),
                            Rect::from_min_size(min, s),
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }
            }
        }
    }

    fn paint_status(&self, ui: &mut Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        let (title, sub, spinner) = match &self.state {
            RdpState::Connecting(s) => ("Connecting…".to_string(), s.clone(), true),
            RdpState::Reconnecting(a, m) => ("Reconnecting…".to_string(), format!("Attempt {a} of {m}"), true),
            RdpState::Connected => ("Waiting for the first picture…".to_string(), String::new(), true),
            RdpState::Failed(e) => ("Couldn't connect".to_string(), e.clone(), false),
            RdpState::Closed(e) => ("Session closed".to_string(), e.clone(), false),
        };
        let c = rect.center();
        if spinner {
            let t = self.started.elapsed().as_secs_f32();
            for i in 0..10 {
                let a = t * 5.0 + i as f32 * std::f32::consts::TAU / 10.0;
                let alpha = ((i as f32) / 10.0 * 220.0) as u8;
                painter.circle_filled(c + vec2(a.cos(), a.sin()) * 18.0 - vec2(0.0, 40.0), 3.0, Color32::from_white_alpha(alpha));
            }
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        painter.text(c, egui::Align2::CENTER_CENTER, title, crate::theme::semi(18.0), Color32::from_gray(235));
        if !sub.is_empty() {
            let g = painter.layout(sub.clone(), egui::FontId::proportional(13.0), Color32::from_gray(170), (rect.width() - 80.0).clamp(200.0, 560.0));
            let h = g.size().y;
            painter.galley(c + vec2(-g.size().x / 2.0, 18.0), g, Color32::from_gray(170));
            if matches!(self.state, RdpState::Failed(_)) {
                let b = Rect::from_center_size(c + vec2(0.0, 18.0 + h + 24.0), vec2(150.0, 28.0));
                if ui.put(b, egui::Button::new("Copy this message")).clicked() {
                    ui.ctx().copy_text(sub);
                }
            }
        }
    }
}

/// Keys whose letter or symbol also arrives as text (so phones send them once, as text).
fn makes_text(key: egui::Key) -> bool {
    use egui::Key::*;
    let name = key.name();
    name.chars().count() == 1
        || matches!(
            key,
            Space | Minus | Plus | Equals | Comma | Period | Slash | Backslash | Semicolon | Quote | OpenBracket | CloseBracket | Backtick | Colon | Pipe | Questionmark | Exclamationmark | OpenCurlyBracket | CloseCurlyBracket
        )
}

fn tap(ops: &mut Vec<Operation>, sc: Scancode) {
    ops.push(Operation::KeyPressed(sc));
    ops.push(Operation::KeyReleased(sc));
}

fn to_image(buf: &[u32], w: usize, h: usize) -> ColorImage {
    let pixels: Vec<Color32> = buf
        .iter()
        .take(w * h)
        .map(|&p| Color32::from_rgb((p >> 16) as u8, (p >> 8) as u8, p as u8))
        .collect();
    if pixels.len() != w * h {
        return ColorImage::filled([w, h], Color32::BLACK);
    }
    ColorImage::new([w, h], pixels)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Dial {
    /// The PC is there and said no: nothing listens on that port.
    Refused,
    /// No answer at all: off, asleep, another network, or a firewall dropping it.
    TimedOut,
    Other(String),
}

/// What to tell the person when no address answered, with the likely fixes.
pub fn explain_no_answer(port: u16, outcomes: &[(String, u16, Dial)]) -> String {
    let addrs: Vec<String> = {
        let mut v: Vec<String> = outcomes.iter().map(|o| o.0.clone()).collect();
        v.dedup();
        v
    };
    let tried_ports: Vec<String> = {
        let mut v: Vec<u16> = outcomes.iter().map(|o| o.1).collect();
        v.sort();
        v.dedup();
        v.iter().map(|p| p.to_string()).collect()
    };
    let refused = outcomes.iter().any(|o| o.2 == Dial::Refused);
    let all_refused = !outcomes.is_empty() && outcomes.iter().all(|o| o.2 == Dial::Refused);
    let who = addrs.join(" or ");
    let ports = tried_ports.join(" and ");
    let head = if all_refused {
        format!("{who} is on and answered, but no remote desktop is waiting on port {ports}.")
    } else if refused {
        format!("{who} answered on one address but no remote desktop is waiting there, and the other address didn't answer.")
    } else if outcomes.iter().all(|o| o.2 == Dial::TimedOut) {
        format!("{who} didn't answer on port {ports}.")
    } else {
        let other = outcomes.iter().find_map(|o| if let Dial::Other(e) = &o.2 { Some(e.clone()) } else { None }).unwrap_or_default();
        format!("Couldn't reach {who} on port {ports}: {other}")
    };
    let open_port = outcomes.iter().map(|o| o.1).find(|p| *p == 3390).unwrap_or(port);
    let fixes: Vec<String> = if all_refused {
        vec![
            "If that PC has RemoteRust, open Share this PC there and press Start sharing (it uses port 3390).".into(),
            "For Windows' own Remote Desktop, turn it on in Settings > System > Remote Desktop. Windows Home can't do this; use RemoteRust's Share this PC instead.".into(),
            "For a Linux PC with xrdp, check that xrdp is running (sudo systemctl status xrdp) and that the port in this device matches.".into(),
        ]
    } else {
        vec![
            "Check that the PC is on and awake, and on the same Wi-Fi (or that Tailscale is connected on both).".into(),
            format!(
                "A firewall on that PC is the usual cause. On Linux, run there: {} (or, with firewalld: {}).",
                crate::firewall::ufw_command(open_port),
                crate::firewall::firewalld_command(open_port)
            ),
            format!("On Windows, allow RemoteRust when Windows Firewall asks, or run this there as administrator: {}", crate::firewall::windows_command(open_port)),
            "Some guest or office Wi-Fi keeps devices apart. Then use Tailscale or your relay instead.".into(),
        ]
    };
    let _ = port;
    let mut out = head;
    out.push_str("\n");
    for f in fixes {
        out.push_str("\n\u{2022} ");
        out.push_str(&f);
    }
    out
}

fn needs_nla(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    l.contains("requires enhanced rdp security") || (l.contains("credssp") && l.contains("require")) || l.contains("hybrid_required")
}

fn is_sign_in_refusal(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    l.contains("logon") || l.contains("0xc000006d") || l.contains("access denied") || l.contains("wrong password") || l.contains("invalid credentials")
}

/// The underlying error in plain text, without the library's file paths and line numbers.
pub fn clean_detail(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw.lines().next().unwrap_or(raw);
    // "[negotiation failure @ /root/.cargo/.../connection.rs:1730] negotiation failure: ..."
    while let Some(start) = rest.find('[') {
        let Some(end) = rest[start..].find(']') else { break };
        let inner = &rest[start + 1..start + end];
        out.push_str(&rest[..start]);
        if !(inner.contains(" @ ") || inner.contains(".rs:")) {
            out.push('[');
            out.push_str(inner);
            out.push(']');
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    let mut t = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // Repeated "x: x: y" chains from nested errors.
    if let Some((a, b)) = t.split_once(": ") {
        if b.starts_with(a) {
            t = b.to_string();
        }
    }
    t.chars().take(220).collect()
}

pub fn friendly_error(raw: &str) -> String {
    let l = raw.to_ascii_lowercase();
    let hint = if needs_nla(raw) {
        "That PC only allows the secure sign-in (NLA), and it didn't accept this sign-in. Check the user name and password (for a PC sharing with RemoteRust: the user name and access code on its Share this PC page), and that the person there pressed Allow."
    } else if l.contains("refused") {
        "The computer answered but nothing is listening on that port. Check that RDP (or xrdp) is running and the port is right."
    } else if l.contains("timed out") || l.contains("timeout") {
        "No answer from that address. Check that the computer is on and that Tailscale is connected on both ends."
    } else if is_sign_in_refusal(raw) || l.contains("credssp") || l.contains("authentication") {
        "The computer refused the sign-in. Check the user name and password (for a PC sharing with RemoteRust: the user name and access code on its Share this PC page), and that the person there pressed Allow."
    } else if l.contains("certificate") || l.contains("tls") {
        "The secure connection could not be set up."
    } else {
        ""
    };
    let detail = clean_detail(raw);
    if hint.is_empty() {
        detail
    } else {
        format!("{hint}\n\nDetails: {detail}")
    }
}

/// Map an egui key (by its physical position) to a PC scan code.
pub fn scancode(k: Key) -> Option<Scancode> {
    let (ext, code): (bool, u8) = match k {
        Key::Escape => (false, 0x01),
        Key::Num1 => (false, 0x02),
        Key::Num2 => (false, 0x03),
        Key::Num3 => (false, 0x04),
        Key::Num4 => (false, 0x05),
        Key::Num5 => (false, 0x06),
        Key::Num6 => (false, 0x07),
        Key::Num7 => (false, 0x08),
        Key::Num8 => (false, 0x09),
        Key::Num9 => (false, 0x0A),
        Key::Num0 => (false, 0x0B),
        Key::Minus => (false, 0x0C),
        Key::Equals | Key::Plus => (false, 0x0D),
        Key::Backspace => (false, 0x0E),
        Key::Tab => (false, 0x0F),
        Key::Q => (false, 0x10),
        Key::W => (false, 0x11),
        Key::E => (false, 0x12),
        Key::R => (false, 0x13),
        Key::T => (false, 0x14),
        Key::Y => (false, 0x15),
        Key::U => (false, 0x16),
        Key::I => (false, 0x17),
        Key::O => (false, 0x18),
        Key::P => (false, 0x19),
        Key::OpenBracket | Key::OpenCurlyBracket => (false, 0x1A),
        Key::CloseBracket | Key::CloseCurlyBracket => (false, 0x1B),
        Key::Enter => (false, 0x1C),
        Key::A => (false, 0x1E),
        Key::S => (false, 0x1F),
        Key::D => (false, 0x20),
        Key::F => (false, 0x21),
        Key::G => (false, 0x22),
        Key::H => (false, 0x23),
        Key::J => (false, 0x24),
        Key::K => (false, 0x25),
        Key::L => (false, 0x26),
        Key::Semicolon | Key::Colon => (false, 0x27),
        Key::Quote => (false, 0x28),
        Key::Backtick => (false, 0x29),
        Key::Backslash | Key::Pipe => (false, 0x2B),
        Key::Z => (false, 0x2C),
        Key::X => (false, 0x2D),
        Key::C => (false, 0x2E),
        Key::V => (false, 0x2F),
        Key::B => (false, 0x30),
        Key::N => (false, 0x31),
        Key::M => (false, 0x32),
        Key::Comma => (false, 0x33),
        Key::Period => (false, 0x34),
        Key::Slash | Key::Questionmark => (false, 0x35),
        Key::Space => (false, 0x39),
        Key::F1 => (false, 0x3B),
        Key::F2 => (false, 0x3C),
        Key::F3 => (false, 0x3D),
        Key::F4 => (false, 0x3E),
        Key::F5 => (false, 0x3F),
        Key::F6 => (false, 0x40),
        Key::F7 => (false, 0x41),
        Key::F8 => (false, 0x42),
        Key::F9 => (false, 0x43),
        Key::F10 => (false, 0x44),
        Key::F11 => (false, 0x57),
        Key::F12 => (false, 0x58),
        Key::Home => (true, 0x47),
        Key::ArrowUp => (true, 0x48),
        Key::PageUp => (true, 0x49),
        Key::ArrowLeft => (true, 0x4B),
        Key::ArrowRight => (true, 0x4D),
        Key::End => (true, 0x4F),
        Key::ArrowDown => (true, 0x50),
        Key::PageDown => (true, 0x51),
        Key::Insert => (true, 0x52),
        Key::Delete => (true, 0x53),
        _ => return None,
    };
    Some(Scancode::from_u8(ext, code))
}

fn run_thread(p: RdpParams, tx: mpsc::Sender<Msg>, repaint: Arc<dyn Fn() + Send + Sync>) {
    let send = |m: Msg| {
        let _ = tx.send(m);
        repaint();
    };
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            send(Msg::Done(Some(format!("Could not start: {e}"))));
            return;
        }
    };
    let mut p = p;
    rt.block_on(async {
        // Pick the first address that answers on the RDP port. Windows' own Remote Desktop
        // uses 3389 and RemoteRust's Share this PC uses 3390, so if the saved port doesn't
        // answer, the other one is tried too.
        let mut ports = vec![p.port];
        match p.port {
            3389 => ports.push(3390),
            3390 => ports.push(3389),
            _ => {}
        }
        let mut chosen = None;
        let mut outcomes: Vec<(String, u16, Dial)> = Vec::new();
        'search: for port in &ports {
            for addr in &p.addresses {
                send(Msg::Status(format!("Trying {addr}:{port}…")));
                let target = format!("{}:{}", addr.trim(), port);
                let d = match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(&target)).await {
                    Ok(Ok(_)) => {
                        chosen = Some((addr.trim().to_string(), *port));
                        break 'search;
                    }
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => Dial::Refused,
                    Ok(Err(e)) => {
                        tracing::info!("{target}: {e}");
                        Dial::Other(e.to_string())
                    }
                    Err(_) => Dial::TimedOut,
                };
                outcomes.push((addr.trim().to_string(), *port, d));
            }
        }
        let Some((addr, port)) = chosen else {
            send(Msg::Done(Some(explain_no_answer(p.port, &outcomes))));
            return;
        };
        if port != p.port {
            p.port = port;
            send(Msg::Port(port));
        }
        send(Msg::Address(addr.clone()));

        // First try with network-level authentication, then without (xrdp and older servers).
        let plan = [true, false];
        let mut attempt = 0;
        // Why the secure (NLA) sign-in failed, so a fallback that the server refuses doesn't hide it.
        let mut first_error: Option<String> = None;
        while attempt < plan.len() {
            let credssp = plan[attempt];
            send(Msg::Status(if attempt == 0 {
                format!("Signing in to {addr}…")
            } else {
                format!("Trying again without network-level sign-in…")
            }));
            let config = match build_config(&p, &addr, credssp) {
                Ok(c) => c,
                Err(e) => {
                    send(Msg::Done(Some(format!("Settings problem: {e:#}"))));
                    return;
                }
            };
            let (out_tx, mut out_rx) = ironrdp_client::output_channel::output_channel(256);
            let client = RdpClient::new(config, out_tx).with_auto_reconnect(5).with_desktop_updates();
            send(Msg::Sender(client.input_sender()));
            let run = client.run();
            tokio::pin!(run);
            let mut connected = false;
            let mut failed_early = None;
            let mut run_done = false;
            loop {
                let ev = if run_done {
                    match tokio::time::timeout(std::time::Duration::from_millis(500), out_rx.recv()).await {
                        Ok(Some(ev)) => ev,
                        _ => break,
                    }
                } else {
                    tokio::select! {
                        _ = &mut run => { run_done = true; continue; }
                        ev = out_rx.recv() => match ev { Some(ev) => ev, None => { run_done = true; continue; } },
                    }
                };
                match &ev {
                    RdpOutputEvent::Connected | RdpOutputEvent::Image { .. } | RdpOutputEvent::DesktopUpdate(_) => connected = true,
                    RdpOutputEvent::ConnectionFailure(e)
                        if !connected && (attempt == 0 || (p.clipboard && format!("{e:#}").contains("clipboard"))) =>
                    {
                        failed_early = Some(format!("{e:#}"));
                        continue;
                    }
                    // The fallback without NLA was refused because the PC requires NLA: the real
                    // reason is why the NLA sign-in failed, so report that instead.
                    RdpOutputEvent::ConnectionFailure(e) if !connected && attempt == 1 && needs_nla(&format!("{e:#}")) => {
                        let why = first_error.clone().unwrap_or_else(|| format!("{e:#}"));
                        send(Msg::Done(Some(friendly_error(&why))));
                        return;
                    }
                    _ => {}
                }
                send(Msg::Out(ev));
            }
            match failed_early {
                // The local clipboard couldn't be shared: go on without it rather than fail.
                Some(e) if p.clipboard && e.contains("clipboard") => {
                    tracing::warn!("clipboard sharing failed, retrying without it: {e}");
                    p.clipboard = false;
                    continue;
                }
                Some(e) if attempt == 0 => {
                    tracing::info!("first attempt failed: {e}");
                    // Only a server that can't do NLA is worth a second try without it; a
                    // refused password or code is final.
                    if is_sign_in_refusal(&e) {
                        send(Msg::Done(Some(friendly_error(&e))));
                        return;
                    }
                    first_error = Some(e);
                    attempt += 1;
                    continue;
                }
                _ => {
                    send(Msg::Done(None));
                    return;
                }
            }
        }
        send(Msg::Done(None));
    });
}

fn build_config(p: &RdpParams, addr: &str, credssp: bool) -> anyhow::Result<ironrdp_client::config::Config> {
    let host = if addr.contains(':') && !addr.starts_with('[') { format!("[{addr}]") } else { addr.to_string() };
    let mut b = ConfigBuilder::new()
        .with_destination(Destination::new(format!("{host}:{}", p.port))?)
        .with_username(p.username.clone())
        .with_password(p.password.as_str())
        .with_desktop_width(p.width.max(640))
        .with_desktop_height(p.height.max(480))
        .with_credssp(credssp)
        .with_autologon(!p.password.is_empty())
        .with_clipboard(if p.clipboard { ClipboardType::Enable } else { ClipboardType::Disable });
    b = apply_speed(b, p.speed);
    if !p.domain.trim().is_empty() {
        b = b.with_domain(p.domain.trim());
    }
    for field in b.missing() {
        b = match field {
            MissingField::ClientBuild => b.with_client_build(1),
            MissingField::ClientDir => b.with_client_dir("C:\\Windows\\System32\\mstscax.dll"),
            MissingField::Platform => b.with_platform(if cfg!(windows) {
                ironrdp::pdu::rdp::capability_sets::MajorPlatformType::WINDOWS
            } else {
                ironrdp::pdu::rdp::capability_sets::MajorPlatformType::UNIX
            }),
            MissingField::ClientName => b.with_client_name(client_name()),
            MissingField::Username => b.with_username(""),
            MissingField::Password => b.with_password(""),
            other => anyhow::bail!("missing {other:?}"),
        };
    }
    b.build()
}

/// Compression, effects and colours for the chosen speed. Bulk compression matters most on
/// links like Tailscale: without it every screen change travels uncompressed.
fn apply_speed(b: ConfigBuilder, speed: crate::model::RdpSpeed) -> ConfigBuilder {
    use crate::model::RdpSpeed;
    use ironrdp_pdu::gcc::ConnectionType;
    use ironrdp_pdu::rdp::client_info::{CompressionType, PerformanceFlags as F};
    let lean = F::DISABLE_WALLPAPER | F::DISABLE_FULLWINDOWDRAG | F::DISABLE_MENUANIMATIONS | F::DISABLE_CURSOR_SHADOW;
    match speed {
        RdpSpeed::Best => b
            .with_compression(true)
            .with_compression_type(Some(CompressionType::Rdp61))
            .with_performance_flags(F::DISABLE_FULLWINDOWDRAG | F::DISABLE_MENUANIMATIONS | F::ENABLE_FONT_SMOOTHING | F::ENABLE_DESKTOP_COMPOSITION)
            .with_connection_type(ConnectionType::Lan),
        RdpSpeed::Balanced => b
            .with_compression(true)
            .with_compression_type(Some(CompressionType::Rdp61))
            .with_performance_flags(lean | F::ENABLE_FONT_SMOOTHING)
            .with_connection_type(ConnectionType::BroadbandHigh),
        RdpSpeed::Fastest => b
            .with_compression(true)
            .with_compression_type(Some(CompressionType::Rdp61))
            .with_performance_flags(lean | F::DISABLE_THEMING)
            .with_color_depth(16)
            .with_connection_type(ConnectionType::BroadbandLow),
    }
}

fn client_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "RemoteRust".into())
        .chars()
        .take(15)
        .collect()
}

#[allow(dead_code)]
fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scancodes_cover_letters_and_arrows() {
        assert_eq!(scancode(Key::A).unwrap().as_u16(), Scancode::from_u8(false, 0x1E).as_u16());
        assert_eq!(scancode(Key::ArrowUp).unwrap().as_u16(), Scancode::from_u8(true, 0x48).as_u16());
        assert!(scancode(Key::Enter).is_some());
    }

    #[test]
    fn no_answer_is_explained() {
        let refused = explain_no_answer(3389, &[("192.168.10.30".into(), 3389, Dial::Refused), ("192.168.10.30".into(), 3390, Dial::Refused)]);
        assert!(refused.contains("is on and answered"), "{refused}");
        assert!(refused.contains("3389 and 3390"));
        assert!(refused.contains("Share this PC"));
        let timed = explain_no_answer(3389, &[("192.168.10.30".into(), 3389, Dial::TimedOut)]);
        assert!(timed.contains("didn't answer"), "{timed}");
        assert!(timed.contains("sudo ufw allow 3389/tcp"), "{timed}");
        assert!(!timed.contains("is on and answered"));
    }

    #[test]
    fn credssp_errors_read_clearly() {
        let raw = "[negotiation failure @ /root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ironrdp-connector-0.13.0/src/connection.rs:1730] negotiation failure: server requires Enhanced RDP Security with CredSSP";
        let f = friendly_error(raw);
        assert!(f.contains("secure sign-in (NLA)"), "{f}");
        assert!(!f.contains(".cargo") && !f.contains("connection.rs"), "{f}");
        assert!(f.contains("server requires Enhanced RDP Security with CredSSP"), "{f}");
        assert!(needs_nla(raw));
        assert!(!is_sign_in_refusal(raw));
    }

    #[test]
    fn friendly_errors() {
        assert!(friendly_error("connection refused (os error 111)").contains("nothing is listening"));
        assert!(friendly_error("operation timed out").contains("Tailscale"));
    }

    #[test]
    fn pixel_conversion() {
        let img = to_image(&[0x00FF8000, 0x000000FF], 2, 1);
        assert_eq!(img.pixels()[0], Color32::from_rgb(255, 128, 0));
        assert_eq!(img.pixels()[1], Color32::from_rgb(0, 0, 255));
    }

    #[test]
    fn config_builds_for_xrdp() {
        let p = RdpParams {
            label: "pi".into(),
            addresses: vec!["100.83.17.201".into()],
            port: 3389,
            username: "pi".into(),
            password: Zeroizing::new("x".into()),
            domain: String::new(),
            width: 1600,
            height: 900,
            scaling: RdpScaling::FitToWindow,
            clipboard: true,
            speed: Default::default(),
        };
        build_config(&p, "100.83.17.201", false).unwrap();
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Runs only when RR_TEST_RDP="host:port:user:password" points at a real RDP server
    /// (xrdp or Windows). Signs in and waits for real desktop pixels.
    #[test]
    fn live_rdp_signs_in_and_draws() {
        let Ok(spec) = std::env::var("RR_TEST_RDP") else { return };
        let parts: Vec<&str> = spec.splitn(4, ':').collect();
        let (host, port, user, pass) = (parts[0], parts[1].parse().unwrap(), parts[2], parts[3]);
        let params = RdpParams {
            label: "test".into(),
            addresses: vec![host.into()],
            port,
            username: user.into(),
            password: Zeroizing::new(pass.into()),
            domain: String::new(),
            width: 1024,
            height: 768,
            scaling: crate::model::RdpScaling::FitToWindow,
            clipboard: false,
            speed: match std::env::var("RR_TEST_SPEED").as_deref() {
                Ok("best") => crate::model::RdpSpeed::Best,
                Ok("fastest") => crate::model::RdpSpeed::Fastest,
                _ => crate::model::RdpSpeed::Balanced,
            },
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run_thread(params, tx, Arc::new(|| {})));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut log = Vec::new();
        let mut painted_px = 0usize;
        let mut nonblack = 0usize;
        let mut input: Option<RdpInputSender> = None;
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(std::time::Duration::from_millis(300)) {
                Ok(Msg::Status(s)) => log.push(s),
                Ok(Msg::Address(a)) => log.push(format!("address {a}")),
                Ok(Msg::Port(p)) => log.push(format!("port {p}")),
                Ok(Msg::Sender(s)) => input = Some(s),
                Ok(Msg::Done(e)) => panic!("session ended: {e:?}\n{log:#?}"),
                Ok(Msg::Out(ev)) => match ev {
                    RdpOutputEvent::Image { buffer, width, height } => {
                        painted_px += width.get() as usize * height.get() as usize;
                        nonblack += buffer.iter().filter(|p| **p & 0xFFFFFF != 0).count();
                    }
                    RdpOutputEvent::DesktopUpdate(u) => {
                        let (buf, _, _, _) = u.into_parts();
                        painted_px += buf.len();
                        nonblack += buf.iter().filter(|p| **p & 0xFFFFFF != 0).count();
                    }
                    RdpOutputEvent::ConnectionFailure(e) => log.push(format!("failure {e:#}")),
                    RdpOutputEvent::Connected => log.push("connected".into()),
                    _ => {}
                },
                Err(_) => {}
            }
            if painted_px > 200_000 && nonblack > 1000 {
                break;
            }
        }
        eprintln!("rdp log: {log:#?}\npainted {painted_px} px, {nonblack} not black");
        if let Some(i) = input {
            let _ = i.request_close();
        }
        assert!(painted_px > 200_000 && nonblack > 1000, "no desktop drawn");
    }

    /// Connect by ID end to end: "Share this PC" with the relay on, and our own client reaching it
    /// through the relay by ID. Needs RR_TEST_HOST=1, DISPLAY and RR_TEST_RELAY (a relay running
    /// with `npx wrangler dev` in relay/, e.g. http://127.0.0.1:8787).
    #[test]
    fn live_hosting_by_id() {
        let Ok(relay_url) = std::env::var("RR_TEST_RELAY") else { return };
        if std::env::var("RR_TEST_HOST").is_err() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        use crate::host::{self, HostCmd, HostEvent};
        let _keep = host::paint_x_screen(0x3366CC);
        let mut s = crate::model::HostSettings::default();
        s.port = 33991;
        s.reach = crate::model::HostReach::Tailscale;
        s.code = "relay-code-7hq3".into();
        s.ask_each_time = true;
        s.relay = true;
        s.relay_id = crate::relay::new_id();
        s.relay_key = crate::relay::new_key();
        host::ensure_certificate(&mut s).unwrap();
        let h = host::spawn(host::HostConfig { settings: s.clone(), relay_url: Some(relay_url.clone()) }, Arc::new(|| {}));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut online = false;
        while std::time::Instant::now() < deadline && !online {
            match h.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(HostEvent::Relay(crate::relay::RelayStatus::Online)) => online = true,
                Ok(HostEvent::Failed(e)) => panic!("host failed: {e}"),
                Ok(HostEvent::Relay(crate::relay::RelayStatus::Offline { why, .. })) => panic!("relay offline: {why}"),
                _ => {}
            }
        }
        assert!(online, "sharing PC never got online on the relay");

        let bridge = crate::relay::start_client(&relay_url, &crate::relay::format_id(&s.relay_id)).unwrap();
        let (tx, rx) = mpsc::channel();
        let p = RdpParams {
            label: "by-id".into(),
            addresses: vec!["127.0.0.1".into()],
            port: bridge.port,
            username: "remoterust".into(),
            password: Zeroizing::new("relay-code-7hq3".into()),
            domain: String::new(),
            width: 1024,
            height: 768,
            scaling: crate::model::RdpScaling::FitToWindow,
            clipboard: false,
            speed: Default::default(),
        };
        std::thread::spawn(move || run_thread(p, tx, Arc::new(|| {})));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let (mut asked_peer, mut connected, mut blue) = (String::new(), false, 0usize);
        let mut input: Option<RdpInputSender> = None;
        while std::time::Instant::now() < deadline {
            while let Ok(ev) = h.rx.try_recv() {
                match ev {
                    HostEvent::Ask { id, peer, .. } => {
                        asked_peer = peer;
                        h.tx.send(HostCmd::Answer { id, allow: true }).unwrap();
                    }
                    HostEvent::Connected { .. } => connected = true,
                    _ => {}
                }
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::Sender(s)) => input = Some(s),
                Ok(Msg::Done(e)) => panic!("session ended: {e:?} relay: {:?}", bridge.error.lock()),
                Ok(Msg::Out(RdpOutputEvent::Image { buffer, .. })) => blue = blue.max(buffer.iter().filter(|p| **p & 0xFFFFFF == 0x3366CC).count()),
                Ok(Msg::Out(RdpOutputEvent::DesktopUpdate(u))) => {
                    let (buf, _, _, _) = u.into_parts();
                    blue += buf.iter().filter(|p| **p & 0xFFFFFF == 0x3366CC).count();
                }
                _ => {}
            }
            if blue > 100_000 && connected {
                break;
            }
        }
        eprintln!("asked from {asked_peer:?}, blue {blue}");
        assert!(asked_peer.contains("relay") || asked_peer.starts_with("127."), "ask came from {asked_peer:?}");
        assert!(connected && blue > 100_000, "desktop didn't arrive through the relay (blue {blue})");
        if let Some(i) = input {
            let _ = i.request_close();
        }
        h.tx.send(HostCmd::Stop).unwrap();
    }

    /// Runs only when RR_TEST_HOST=1 and DISPLAY points at an X desktop (Xvfb is fine), which gets
    /// painted #3366CC by the test. Starts "Share this PC" on that desktop,
    /// checks a wrong code is refused, then signs in with our own client, approves the
    /// ask-first prompt, checks the colour arrives and that the guest's mouse moves the pointer.
    #[test]
    fn live_hosting_round_trip() {
        if std::env::var("RR_TEST_HOST").is_err() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        use crate::host::{self, HostCmd, HostEvent};
        let _ = tracing_subscriber::fmt()
            .with_env_filter(std::env::var("RR_TEST_LOG").unwrap_or_else(|_| "warn".into()))
            .with_test_writer()
            .try_init();
        let _keep = host::paint_x_screen(0x3366CC);
        let mut s = crate::model::HostSettings::default();
        s.port = 33990;
        s.reach = crate::model::HostReach::ThisPc;
        s.code = "test-code-9fk2".into();
        s.ask_each_time = true;
        host::ensure_certificate(&mut s).unwrap();
        let h = host::spawn(host::HostConfig { settings: s.clone(), relay_url: None }, Arc::new(|| {}));
        match h.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            HostEvent::Listening { port, .. } => assert_eq!(port, 33990),
            other => panic!("host didn't start: {other:?}"),
        }
        let params = |pass: &str| RdpParams {
            label: "host-test".into(),
            addresses: vec!["127.0.0.1".into()],
            port: 33990,
            username: "remoterust".into(),
            password: Zeroizing::new(pass.into()),
            domain: String::new(),
            width: 1024,
            height: 768,
            scaling: crate::model::RdpScaling::FitToWindow,
            clipboard: false,
            speed: Default::default(),
        };

        // 1. A wrong code is refused and reported.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn({
            let p = params("wrong-code-000");
            move || run_thread(p, tx, Arc::new(|| {}))
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(40);
        let mut refused = false;
        let mut ended = false;
        while std::time::Instant::now() < deadline && !(refused && ended) {
            if let Ok(HostEvent::Refused { why, .. }) = h.rx.try_recv() {
                eprintln!("refused: {why}");
                refused = true;
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::Done(e)) => {
                    eprintln!("wrong code ends with: {e:?}");
                    if let Some(e) = &e {
                        assert!(e.contains("sign-in"), "a wrong code should read as a refused sign-in: {e}");
                        assert!(!e.contains(".rs:"), "no library paths: {e}");
                    }
                    ended = true
                }
                Ok(Msg::Out(RdpOutputEvent::ConnectionFailure(e))) => eprintln!("wrong code failure event: {e:#}"),
                Ok(Msg::Out(RdpOutputEvent::Image { .. })) => panic!("wrong code got a picture"),
                _ => {}
            }
        }
        assert!(refused, "wrong code wasn't reported as refused");

        // 2. The right code, approved when asked.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn({
            let p = params("test-code-9fk2");
            move || run_thread(p, tx, Arc::new(|| {}))
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut asked = false;
        let mut connected = false;
        let mut blue = 0usize;
        let mut input: Option<RdpInputSender> = None;
        let mut log = Vec::new();
        while std::time::Instant::now() < deadline {
            while let Ok(ev) = h.rx.try_recv() {
                log.push(format!("host: {ev:?}"));
                match ev {
                    HostEvent::Ask { id, .. } => {
                        asked = true;
                        h.tx.send(HostCmd::Answer { id, allow: true }).unwrap();
                    }
                    HostEvent::Connected { .. } => connected = true,
                    _ => {}
                }
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Msg::Sender(s)) => input = Some(s),
                Ok(Msg::Done(e)) => panic!("session ended: {e:?}\n{log:#?}"),
                Ok(Msg::Out(RdpOutputEvent::Image { buffer, .. })) => {
                    blue = blue.max(buffer.iter().filter(|p| **p & 0xFFFFFF == 0x3366CC).count());
                }
                Ok(Msg::Out(RdpOutputEvent::DesktopUpdate(u))) => {
                    let (buf, _, _, _) = u.into_parts();
                    let sample: Vec<String> = buf.iter().take(3).map(|p| format!("{p:08X}")).collect();
                    if log.len() < 40 {
                        log.push(format!("update {} px, first {sample:?}", buf.len()));
                    }
                    blue += buf.iter().filter(|p| **p & 0xFFFFFF == 0x3366CC).count();
                }
                Ok(Msg::Out(other)) => {
                    if log.len() < 40 {
                        log.push(format!("client event {}", format!("{other:?}").chars().take(80).collect::<String>()));
                    }
                }
                Ok(Msg::Out(RdpOutputEvent::ConnectionFailure(e))) => log.push(format!("client: {e:#}")),
                _ => {}
            }
            if blue > 100_000 && connected {
                break;
            }
        }
        eprintln!("{log:#?}\nblue pixels: {blue}");
        assert!(asked, "ask-first prompt didn't come");
        assert!(connected, "host never reported the guest");
        assert!(blue > 100_000, "desktop colour didn't arrive (blue px {blue})");

        // 3. The guest's mouse moves this PC's pointer.
        let input = input.expect("input sender");
        let mut db = Database::new();
        let ev = db.apply([Operation::MouseMove(MousePosition { x: 321, y: 234 })]);
        input.try_send(RdpInputEvent::FastPath(ev)).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let pos = {
            use x11rb::connection::Connection;
            use x11rb::protocol::xproto::ConnectionExt;
            let (c, n) = x11rb::connect(None).unwrap();
            let root = c.setup().roots[n].root;
            let r = c.query_pointer(root).unwrap().reply().unwrap();
            (r.root_x, r.root_y)
        };
        eprintln!("pointer now at {pos:?}");
        assert_eq!(pos, (321, 234), "guest mouse didn't reach this PC");

        // 4. Disconnect from this PC, then stop sharing.
        h.tx.send(HostCmd::Disconnect).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut gone = false;
        while std::time::Instant::now() < deadline && !gone {
            if let Ok(HostEvent::Disconnected { .. }) = h.rx.recv_timeout(Duration::from_millis(200)) {
                gone = true;
            }
        }
        assert!(gone, "Disconnect didn't end the guest's session");
        let _ = input.request_close();
        h.tx.send(HostCmd::Stop).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut stopped = false;
        while std::time::Instant::now() < deadline && !stopped {
            if let Ok(HostEvent::Stopped) = h.rx.recv_timeout(Duration::from_millis(200)) {
                stopped = true;
            }
        }
        assert!(stopped, "sharing didn't stop");
    }
}
