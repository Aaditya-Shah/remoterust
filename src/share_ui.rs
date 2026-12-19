//! "Share this PC" screen, the Allow / Deny prompt, the always-on-top sign shown while
//! sharing, and the chat box. The server itself lives in `crate::host`.

use super::*;
use crate::host::{self, HostCmd, HostEvent, HostHandle};
use crate::model::HostReach;
use std::sync::atomic::Ordering;

pub(super) struct ShareState {
    pub handle: HostHandle,
    pub status: ShareStatus,
    pub guest: Option<Guest>,
    pub ask: Option<AskReq>,
    pub log: Vec<(i64, String, Color32)>,
    pub chat: Vec<ChatLine>,
    pub chat_input: String,
    pub chat_open: bool,
    /// Set when the chat field was focused last frame (to put the cursor back after sending).
    pub chat_refocus: bool,
    /// Connect by ID through the relay; `None` when that's off.
    pub relay: Option<crate::relay::RelayStatus>,
    /// Answers RemoteRust on the same Wi-Fi or hotspot while sharing.
    pub lan: Option<crate::lan::Announcer>,
    /// True while this PC answers on the Wi-Fi (also set by the demo).
    pub nearby_on: bool,
    /// A firewall on this PC that may keep other devices out, and the command to open the port.
    pub firewall: Option<crate::firewall::Advice>,
}

#[derive(Clone, PartialEq)]
pub(super) enum ShareStatus {
    Starting,
    Listening(u16),
}

pub(super) struct Guest {
    pub peer: String,
    pub client: String,
    pub since: Instant,
}

pub(super) struct AskReq {
    pub id: u64,
    pub peer: String,
    pub user: String,
    pub at: Instant,
}

pub(super) struct ChatLine {
    pub guest: bool,
    pub text: String,
    pub at: i64,
}

impl ShareState {
    pub fn new_for_demo(handle: HostHandle) -> Self {
        let mut s = Self::new(handle);
        s.note("Sharing turned on", GOOD);
        s.relay = Some(crate::relay::RelayStatus::Online);
        s
    }

    fn new(handle: HostHandle) -> Self {
        Self {
            handle,
            status: ShareStatus::Starting,
            guest: None,
            ask: None,
            log: Vec::new(),
            chat: Vec::new(),
            chat_input: String::new(),
            chat_open: false,
            chat_refocus: false,
            relay: None,
            lan: None,
            nearby_on: false,
            firewall: None,
        }
    }

    fn note(&mut self, text: impl Into<String>, color: Color32) {
        self.log.push((now_unix(), text.into(), color));
        if self.log.len() > 60 {
            self.log.remove(0);
        }
    }
}

fn mmss(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl RemoteRust {
    pub(super) fn this_pc_tailscale_ip(&self) -> Option<String> {
        match &self.ts {
            Some(Ok(s)) => s.peers.iter().find(|p| p.is_self).map(|p| p.ip.clone()).filter(|ip| !ip.is_empty()),
            _ => None,
        }
    }

    pub(super) fn start_sharing(&mut self) {
        if self.share.is_some() {
            return;
        }
        let h = &mut self.db.host;
        if h.code.trim().len() < 8 {
            h.code = crate::model::new_access_code();
        }
        if h.user.trim().is_empty() {
            h.user = "remoterust".into();
        }
        match host::ensure_certificate(h) {
            Ok(true) => self.mark_dirty(),
            Ok(false) => {}
            Err(e) => {
                self.share_error = Some(format!("Couldn't make this PC's certificate: {e:#}"));
                return;
            }
        }
        let h = &mut self.db.host;
        let relay_url = (h.relay && !self.db.settings.relay_url.trim().is_empty()).then(|| self.db.settings.relay_url.clone());
        if relay_url.is_some() || h.nearby {
            if crate::relay::clean_id(&h.relay_id).is_none() {
                h.relay_id = crate::relay::new_id();
            }
            if h.relay_key.len() < 32 {
                h.relay_key = crate::relay::new_key();
            }
        }
        self.mark_dirty();
        self.share_error = None;
        let with_relay = relay_url.is_some();
        let handle = host::spawn(host::HostConfig { settings: self.db.host.clone(), relay_url }, self.repaint.clone());
        let mut st = ShareState::new(handle);
        st.note("Sharing turned on", GOOD);
        if self.db.host.reach != HostReach::ThisPc {
            if let Some(a) = crate::firewall::check(self.db.host.port) {
                st.note(format!("This PC's firewall ({}) may keep other devices out of port {}", a.firewall, self.db.host.port), WARN);
                st.firewall = Some(a);
            }
        }
        if with_relay {
            st.relay = Some(crate::relay::RelayStatus::Connecting);
        }
        if self.db.host.nearby {
            match crate::lan::announce(host::this_pc_name(), self.db.host.relay_id.clone(), self.db.host.port) {
                Ok(a) => {
                    st.lan = Some(a);
                    st.nearby_on = true;
                    st.note("Devices on this Wi-Fi or hotspot can find this PC", GOOD);
                }
                Err(e) => st.note(format!("Couldn't announce on this network: {e}"), WARN),
            }
        }
        self.share = Some(st);
    }

    pub(super) fn stop_sharing(&mut self) {
        if let Some(s) = &self.share {
            let _ = s.handle.tx.send(HostCmd::Stop);
        }
        self.share = None;
    }

    fn pump_share(&mut self, ctx: &egui::Context) {
        let Some(s) = &mut self.share else { return };
        let mut ended: Option<Option<String>> = None;
        let mut toasts: Vec<(String, Color32)> = Vec::new();
        let mut attention = false;
        let mut records: Vec<crate::model::ShareRecord> = Vec::new();
        while let Ok(ev) = s.handle.rx.try_recv() {
            match ev {
                HostEvent::Listening { port, width, height } => {
                    s.status = ShareStatus::Listening(port);
                    s.note(format!("Waiting for connections on port {port} (screen {width}\u{d7}{height})"), GOOD);
                }
                HostEvent::Failed(e) => ended = Some(Some(e)),
                HostEvent::Stopped => {
                    if ended.is_none() {
                        ended = Some(None);
                    }
                }
                HostEvent::Ask { id, peer, user } => {
                    s.note(format!("{peer} asked to connect as \u{201c}{user}\u{201d}"), WARN);
                    s.ask = Some(AskReq { id, peer, user, at: Instant::now() });
                    attention = true;
                }
                HostEvent::Connected { peer, client } => {
                    let who = if client.trim().is_empty() { peer.clone() } else { format!("{client} ({peer})") };
                    s.note(format!("{who} connected"), GOOD);
                    toasts.push((format!("{who} is now using this PC"), GOOD));
                    s.guest = Some(Guest { peer, client, since: Instant::now() });
                    s.ask = None;
                }
                HostEvent::Disconnected { peer, note } => {
                    let extra = note.map(|n| format!(" ({})", crate::rdp::friendly_error(&n))).unwrap_or_default();
                    s.note(format!("{peer} disconnected{extra}"), Color32::GRAY);
                    toasts.push((format!("{peer} disconnected"), Color32::GRAY));
                    if let Some(g) = s.guest.take() {
                        let secs = g.since.elapsed().as_secs();
                        records.push(crate::model::ShareRecord { at: now_unix() - secs as i64, peer: g.peer, client: g.client, seconds: secs });
                    }
                }
                HostEvent::Relay(r) => {
                    use crate::relay::RelayStatus;
                    match &r {
                        RelayStatus::Online if s.relay != Some(RelayStatus::Online) => {
                            s.note(format!("Reachable by ID {} through your relay", crate::relay::format_id(&self.db.host.relay_id)), GOOD)
                        }
                        RelayStatus::Offline { why, .. } => s.note(format!("Relay: {why}"), WARN),
                        _ => {}
                    }
                    s.relay = Some(r);
                }
                HostEvent::Refused { peer, why } => {
                    s.note(format!("Refused {peer}: {why}"), BAD);
                    if s.ask.as_ref().map(|a| a.peer == peer).unwrap_or(false) {
                        s.ask = None;
                    }
                }
            }
        }
        if let Some(a) = &s.ask {
            if a.at.elapsed() > Duration::from_secs(host::ASK_SECONDS + 1) {
                s.note(format!("No answer for {}, so it was refused", a.peer), BAD);
                s.ask = None;
            }
        }
        if s.ask.is_some() || s.guest.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if attention {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
        if !records.is_empty() && !self.demo {
            self.db.host.history.extend(records);
            let n = self.db.host.history.len();
            if n > 50 {
                self.db.host.history.drain(..n - 50);
            }
            self.mark_dirty();
        }
        if let Some(err) = ended {
            if let Some(e) = &err {
                toasts.push((format!("Sharing stopped: {e}"), BAD));
            }
            self.share_error = err;
            self.share = None;
        }
        for (t, c) in toasts {
            self.toast(t, c);
        }
    }

    /// Runs every frame, also while RemoteRust is locked: events, the sign on screen, the prompt.
    pub(super) fn ui_share_overlay(&mut self, ctx: &egui::Context) {
        self.pump_share(ctx);
        if self.share.is_none() {
            return;
        }
        self.ui_share_ask(ctx);
        let inline_only = self.demo && std::env::var("RR_SHARE_BAR_INLINE").is_ok();
        // While someone is connected the sign is also a banner inside the main window
        // (see `ui_share_banner`), so it shows even where a separate always-on-top window can't.
        if inline_only {
            return;
        }
        let chat_open = self.share.as_ref().map(|s| s.chat_open).unwrap_or(false);
        let size = if chat_open { vec2(700.0, 330.0) } else { vec2(700.0, 52.0) };
        let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
        let builder = egui::ViewportBuilder::default()
            .with_title("RemoteRust: sharing this PC")
            .with_inner_size(size)
            .with_position(pos2(((monitor.x - size.x) / 2.0).max(0.0), 10.0))
            .with_always_on_top()
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false);
        let mut close_asked = false;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("rr-share-bar"), builder, |ui, class| {
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                // The sign stays while sharing is on; Stop sharing is the way to close it.
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
                close_asked = true;
            }
            let p = self.pal();
            let frame = Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.line))
                .corner_radius(CornerRadius::same(if class == egui::ViewportClass::EmbeddedWindow { 14 } else { 0 }))
                .inner_margin(Margin::symmetric(12, 8));
            egui::CentralPanel::default().frame(frame).show(ui, |ui| self.share_bar_contents(ui));
        });
        let _ = close_asked;
    }

    /// The sign as a banner across the top of the main window while someone is connected.
    /// It takes its own space, so it never covers the page.
    pub(super) fn ui_share_banner(&mut self, ui: &mut Ui) {
        let inline_only = self.demo && std::env::var("RR_SHARE_BAR_INLINE").is_ok();
        let someone_here = self.share.as_ref().map(|s| s.guest.is_some()).unwrap_or(false);
        if self.share.is_none() || !(someone_here || inline_only) {
            return;
        }
        let p = self.pal();
        egui::Panel::top("share-banner")
            .frame(Frame::new().fill(p.window).inner_margin(Margin { left: 16, right: 16, top: 10, bottom: 6 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, BAD.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.share_bar_contents(ui);
                    });
            });
    }

    fn share_bar_contents(&mut self, ui: &mut Ui) {
        let p = self.pal();
        let Some(s) = &mut self.share else { return };
        let mut stop = false;
        let mut disconnect = false;
        ui.horizontal(|ui| {
            // Drag the sign by its left part.
            let (dot_rect, drag) = ui.allocate_exact_size(vec2(18.0, 30.0), Sense::click_and_drag());
            if drag.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            let t = ui.ctx().input(|i| i.time) as f32;
            let live = s.guest.is_some();
            let c = if live { BAD } else { GOOD };
            let pulse = 0.5 + 0.5 * (t * 3.0).sin();
            ui.painter().circle_filled(dot_rect.center(), 5.0, c);
            ui.painter().circle_stroke(dot_rect.center(), 6.0 + 3.0 * pulse, Stroke::new(1.5, c.gamma_multiply(0.5 * (1.0 - pulse))));
            if live {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            let text_w = (ui.available_width() - 440.0).max(120.0);
            ui.allocate_ui_with_layout(vec2(text_w, 34.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 0.0;
                match &s.guest {
                    Some(g) => {
                        let who = if g.client.trim().is_empty() { g.peer.clone() } else { g.client.clone() };
                        ui.add(egui::Label::new(RichText::new(format!("{who} is connected")).font(theme::semi(13.5))).truncate());
                        let mode = if s.handle.live.control.load(Ordering::Relaxed) { "full control" } else { "view only" };
                        ui.add(egui::Label::new(RichText::new(format!("{} \u{b7} {} \u{b7} {mode}", g.peer, mmss(g.since.elapsed()))).size(11.5).color(p.sub)).truncate());
                    }
                    None => {
                        let line = match s.status {
                            ShareStatus::Starting => "Starting to share\u{2026}".to_string(),
                            ShareStatus::Listening(port) => format!("Sharing is on \u{b7} port {port}"),
                        };
                        ui.add(egui::Label::new(RichText::new(line).font(theme::semi(13.5))).truncate());
                        ui.add(egui::Label::new(RichText::new("Waiting for someone to connect").size(11.5).color(p.sub)).truncate());
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let stop_btn = egui::Button::new(RichText::new(format!("{}  Stop", icons::POWER)).color(Color32::WHITE).font(theme::semi(12.5)))
                    .fill(BAD)
                    .corner_radius(CornerRadius::same(8));
                if ui.add(stop_btn).clicked() {
                    stop = true;
                }
                if s.guest.is_some() && soft_button(ui, &format!("{}  Disconnect", icons::SIGN_OUT)).clicked() {
                    disconnect = true;
                }
                let control = s.handle.live.control.load(Ordering::Relaxed);
                let label = if control { format!("{}  View only", icons::EYE) } else { format!("{}  Allow control", icons::KEYBOARD) };
                if soft_button(ui, &label)
                    .on_hover_text(if control { "Stop the guest's mouse and keyboard; they can still watch" } else { "Let the guest use the mouse and keyboard" })
                    .clicked()
                {
                    s.handle.live.control.store(!control, Ordering::Relaxed);
                    s.note(if control { "Switched to view only" } else { "Guest may use the mouse and keyboard" }, WARN);
                }
                let unread = s.chat.len();
                let chat_label = if s.chat_open { format!("{}  Hide chat", icons::CHAT) } else if unread > 0 { format!("{}  Chat ({unread})", icons::CHAT) } else { format!("{}  Chat", icons::CHAT) };
                if soft_button(ui, &chat_label).clicked() {
                    s.chat_open = !s.chat_open;
                    s.chat_refocus = s.chat_open;
                }
            });
        });
        if s.chat_open {
            ui.add_space(6.0);
            ui.separator();
            ui.label(
                RichText::new("The other person sees this box on your screen and can type in it with their own keyboard.")
                    .size(11.0)
                    .color(p.faint),
            );
            egui::ScrollArea::vertical().max_height(196.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
                if s.chat.is_empty() {
                    ui.label(RichText::new("No messages yet.").color(p.faint));
                }
                for line in &s.chat {
                    ui.horizontal_wrapped(|ui| {
                        let (who, c) = if line.guest { ("Guest", ACCENT2) } else { ("You", GOOD) };
                        ui.label(RichText::new(who).font(theme::semi(12.5)).color(c));
                        ui.label(RichText::new(short_time(line.at)).size(11.0).color(p.faint));
                        ui.label(RichText::new(&line.text).size(13.0));
                    });
                }
            });
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut s.chat_input)
                        .hint_text("Type a message and press Enter")
                        .desired_width(ui.available_width() - 70.0),
                );
                mark(ui.ctx(), "share:chat", resp.rect);
                if std::mem::take(&mut s.chat_refocus) {
                    resp.request_focus();
                }
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (primary_button(ui, &format!("{}", icons::SEND)).clicked() || enter) && !s.chat_input.trim().is_empty() {
                    // Typed by the guest when their keys arrived just before this.
                    let last = s.handle.live.last_guest_input_ms.load(Ordering::Relaxed);
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let guest = s.guest.is_some() && last > 0 && now_ms.saturating_sub(last) < 1500;
                    s.chat.push(ChatLine { guest, text: std::mem::take(&mut s.chat_input).trim().to_string(), at: now_unix() });
                    s.chat_refocus = true;
                }
            });
        }
        if disconnect {
            let _ = s.handle.tx.send(HostCmd::Disconnect);
            s.note("You disconnected the guest", WARN);
        }
        if stop {
            self.stop_sharing();
            self.toast("Sharing stopped", Color32::GRAY);
        }
    }

    fn ui_share_ask(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some(s) = &mut self.share else { return };
        let Some(a) = &s.ask else { return };
        let left = host::ASK_SECONDS.saturating_sub(a.at.elapsed().as_secs());
        let (id, peer, user) = (a.id, a.peer.clone(), a.user.clone());
        let mut answer: Option<bool> = None;
        dialog("share-ask", &p).show(ctx, |ui| {
            ui.set_width(fit_width(ui, 460.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::SHIELD).size(26.0).color(WARN));
                ui.vertical(|ui| {
                    ui.label(RichText::new("Someone wants to use this PC").font(theme::semi(18.0)));
                    ui.label(RichText::new(format!("{left} s left to answer")).size(12.0).color(p.sub));
                });
            });
            ui.add_space(8.0);
            card_frame(&p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                field_row(ui, &p, "From", |ui| {
                    ui.label(RichText::new(&peer).monospace());
                });
                field_row(ui, &p, "Signed in as", |ui| {
                    ui.label(&user);
                });
                field_row(ui, &p, "They'll be able to", |ui| {
                    let control = s.handle.live.control.load(Ordering::Relaxed);
                    ui.label(if control { "see your screen and use your mouse and keyboard" } else { "see your screen (view only)" });
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new("They typed the right access code. Allow only if you know who this is.").size(12.0).color(p.sub));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ab = primary_button(ui, &format!("{}  Allow", icons::CHECK));
                mark(ui.ctx(), "share:allow", ab.rect);
                if ab.clicked() {
                    answer = Some(true);
                }
                if soft_button(ui, &format!("{}  Deny", icons::X)).clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(allow) = answer {
            let _ = s.handle.tx.send(HostCmd::Answer { id, allow });
            s.note(if allow { format!("You allowed {peer}") } else { format!("You denied {peer}") }, if allow { GOOD } else { BAD });
            s.ask = None;
        }
    }

    pub(super) fn ui_share(&mut self, ui: &mut Ui) {
        let p = self.pal();
        if self.ts.is_none() && self.ts_rx.is_none() && !self.demo {
            self.start_tailscale_refresh();
        }
        if self.db.host.code.trim().len() < 8 {
            self.db.host.code = crate::model::new_access_code();
            self.mark_dirty();
        }
        let running = self.share.is_some();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Share this PC").font(theme::semi(24.0)));
            if let Some(s) = &self.share {
                match (&s.guest, &s.status) {
                    (Some(g), _) => pill(ui, &format!("{} connected", g.peer), BAD),
                    (None, ShareStatus::Listening(port)) => pill(ui, &format!("On \u{b7} port {port}"), GOOD),
                    (None, ShareStatus::Starting) => pill(ui, "Starting\u{2026}", WARN),
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if running {
                    let b = egui::Button::new(RichText::new(format!("{}  Stop sharing", icons::POWER)).color(Color32::WHITE).font(theme::semi(13.5)))
                        .fill(BAD)
                        .corner_radius(CornerRadius::same(9))
                        .min_size(vec2(0.0, 32.0));
                    if ui.add(b).clicked() {
                        self.stop_sharing();
                        self.toast("Sharing stopped", Color32::GRAY);
                    }
                } else {
                    let sb = primary_button(ui, &format!("{}  Start sharing", icons::SHARE));
                    mark(ui.ctx(), "share:start", sb.rect);
                    if sb.clicked() {
                        self.start_sharing();
                    }
                }
            });
        });
        ui.label(
            RichText::new("Let another device use this PC with Windows Remote Desktop, the Windows App or Remote Desktop app on a phone, or RemoteRust. It only runs while you have it on, and it stops when you close RemoteRust.")
                .color(p.sub),
        );
        if let Some(e) = &self.share_error {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("{}  {e}", icons::WARNING)).color(BAD));
        }
        ui.add_space(12.0);

        let ts_ip = self.this_pc_tailscale_ip();
        let port = self.db.host.port;
        let addrs = host::reach_addresses(self.db.host.reach, ts_ip.clone());
        let mut copy: Option<String> = None;
        let mut new_code = false;
        let mut changed = false;

        let mut disconnect_now = false;
        let mut clear_history = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut cols = Columns::new(ui, 0.58);
            let first = addrs.first().map(|(ip, _)| format!("{ip}:{port}")).unwrap_or_else(|| format!("this-pc:{port}"));
            {
                let ui = &mut cols.left;
                if let Some(a) = self.share.as_ref().and_then(|s| s.firewall.clone()) {
                    card_frame(&p).stroke(Stroke::new(1.0, WARN.gamma_multiply(0.6))).inner_margin(Margin::same(16)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(format!("{}  This PC's firewall may block other devices", icons::WARNING)).font(theme::semi(14.0)).color(WARN));
                        ui.label(
                            RichText::new(format!("The {} firewall is on. If other devices can't connect, run this in a terminal on this PC, then try again:", a.firewall))
                                .size(12.5)
                                .color(p.sub),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            Frame::new().fill(p.field).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.label(RichText::new(&a.command).monospace().size(13.0));
                            });
                            if soft_button(ui, &format!("{}  Copy", icons::COPY)).clicked() {
                                copy = Some(a.command.clone());
                            }
                        });
                    });
                    ui.add_space(14.0);
                }
                // ---- what they type
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "What they type");
                    if addrs.is_empty() {
                        ui.label(
                            RichText::new("No Tailscale address found for this PC. Install Tailscale and sign in, or choose \u{201c}Tailscale and my home network\u{201d} below.")
                                .color(WARN),
                        );
                    }
                    let big = |ui: &mut Ui, label: &str, value: &str, copy_to: &mut Option<String>, extra: &mut dyn FnMut(&mut Ui)| {
                        ui.add_space(2.0);
                        ui.label(RichText::new(label).size(12.0).color(p.faint));
                        ui.horizontal(|ui| {
                            Frame::new().fill(p.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                                ui.set_min_width(260.0);
                                ui.label(RichText::new(value).monospace().size(17.0).color(p.text));
                            });
                            if soft_button(ui, icons::COPY).on_hover_text("Copy").clicked() {
                                *copy_to = Some(value.to_string());
                            }
                            extra(ui);
                        });
                    };
                    for (ip, kind) in &addrs {
                        let full = format!("{ip}:{port}");
                        big(ui, &format!("PC address ({kind})"), &full, &mut copy, &mut |_| {});
                    }
                    let user = self.db.host.user.clone();
                    big(ui, "User name", &user, &mut copy, &mut |_| {});
                    let shown = if self.share_show_code { self.db.host.code.clone() } else { "\u{2022}".repeat(14) };
                    let code = self.db.host.code.clone();
                    let mut toggle_show = false;
                    let show = self.share_show_code;
                    big(ui, "Access code", &shown, &mut None, &mut |ui| {
                        if soft_button(ui, if show { icons::EYE_SLASH } else { icons::EYE }).on_hover_text(if show { "Hide" } else { "Show" }).clicked() {
                            toggle_show = true;
                        }
                        if ui
                            .add_enabled(!running, egui::Button::new(format!("{}  New code", icons::REFRESH)))
                            .on_hover_text("Make a new code. The old one stops working. (Stop sharing first.)")
                            .clicked()
                        {
                            new_code = true;
                        }
                    });
                    if toggle_show {
                        self.share_show_code = !self.share_show_code;
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, &format!("{}  Copy invite", icons::CLIPBOARD))
                            .on_hover_text("Copies a short message with the address, user name and code, ready to paste into a chat")
                            .clicked()
                        {
                            let by_id = match crate::relay::clean_id(&self.db.host.relay_id) {
                                Some(id) if self.db.host.relay && !self.db.settings.relay_url.trim().is_empty() => format!(
                                    "\nOr with RemoteRust from anywhere: Connect by ID {} (relay address: {})",
                                    crate::relay::format_id(&id),
                                    self.db.settings.relay_url.trim()
                                ),
                                _ => String::new(),
                            };
                            copy = Some(format!(
                                "Connect to my PC with Remote Desktop (Windows Remote Desktop, or the Windows App on a phone or Mac):\nAddress: {first}\nUser name: {user}\nAccess code: {code}{by_id}\nI'll approve the connection when it comes in."
                            ));
                        }
                        if soft_button(ui, &format!("{}  Copy code", icons::COPY)).clicked() {
                            copy = Some(code.clone());
                        }
                    });
                    ui.add_space(8.0);
                    if let Some((sha256, sha1)) = host::fingerprints(&self.db.host) {
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}  Certificate thumbprint", icons::SHIELD)).size(12.5).color(p.sub));
                            let short: String = sha1.chars().take(29).collect();
                            ui.label(RichText::new(format!("{short}\u{2026}")).monospace().size(12.0).color(p.sub))
                                .on_hover_text(format!("SHA-256  {sha256}\nSHA-1 (\u{201c}thumbprint\u{201d})  {sha1}"));
                            if ui.small_button(icons::COPY).on_hover_text("Copy the full fingerprints").clicked() {
                                copy = Some(format!("SHA-256 {sha256}\nSHA-1 {sha1}"));
                            }
                        });
                        ui.label(
                            RichText::new("The first time, their app warns that it can't verify this PC's certificate. That's expected for a PC's own certificate: check that the thumbprint it shows matches this one, then continue.")
                                .size(12.0)
                                .color(p.faint),
                        );
                    } else {
                        ui.label(RichText::new("This PC's certificate is made when you first start sharing.").size(12.0).color(p.faint));
                    }
                });
                ui.add_space(14.0);

                // ---- connect by ID through the person's own relay
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Connect by ID");
                    ui.label(RichText::new("RemoteRust on another device types this PC's ID, the user name and the code.").size(12.5).color(p.sub));
                    ui.add_space(6.0);
                    let mut want_nearby = self.db.host.nearby;
                    let mut want_relay = self.db.host.relay;
                    ui.add_enabled_ui(!running, |ui| {
                        if check(ui, &mut want_nearby, &format!("{}  On the same Wi-Fi or phone hotspot (no internet needed)", icons::WIFI)).changed() {
                            self.db.host.nearby = want_nearby;
                            // Devices on the Wi-Fi need to be allowed in, too.
                            if want_nearby && matches!(self.db.host.reach, HostReach::Tailscale | HostReach::ThisPc) {
                                self.db.host.reach = HostReach::HomeNetwork;
                            }
                            changed = true;
                        }
                        let relay_ok = !self.db.settings.relay_url.trim().is_empty();
                        ui.add_enabled_ui(relay_ok, |ui| {
                            if check(ui, &mut want_relay, &format!("{}  From any network, through my Cloudflare relay", icons::CLOUD)).changed() {
                                self.db.host.relay = want_relay;
                                changed = true;
                            }
                        });
                        if !relay_ok {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Any network needs your relay first.").size(12.0).color(p.faint));
                                if ui.link(RichText::new("Set it up").size(12.0).color(ACCENT2)).clicked() {
                                    self.view = View::Settings;
                                }
                            });
                        }
                    });
                    if !(self.db.host.nearby || self.db.host.relay) {
                        return;
                    }
                    let id = crate::relay::clean_id(&self.db.host.relay_id);
                    ui.add_space(8.0);
                    ui.label(RichText::new("This PC's ID").size(12.0).color(p.faint));
                    ui.horizontal(|ui| {
                        Frame::new().fill(p.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                            ui.set_min_width(200.0);
                            match &id {
                                Some(id) => ui.label(RichText::new(crate::relay::format_id(id)).monospace().size(22.0).color(p.text)),
                                None => ui.label(RichText::new("Made when you start sharing").color(p.faint)),
                            };
                        });
                        if let Some(id) = &id {
                            if soft_button(ui, icons::COPY).on_hover_text("Copy the ID").clicked() {
                                copy = Some(id.clone());
                            }
                            if ui
                                .add_enabled(!running, egui::Button::new(format!("{}  New ID", icons::REFRESH)))
                                .on_hover_text("Get a new ID. The old one stops working. (Stop sharing first.)")
                                .clicked()
                            {
                                self.db.host.relay_id.clear();
                                self.db.host.relay_key.clear();
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    let dot = |ui: &mut Ui, c: Color32, text: String| {
                        ui.horizontal_wrapped(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.5, c);
                            ui.label(RichText::new(text).size(12.5).color(p.sub));
                        });
                    };
                    if self.db.host.nearby {
                        match self.share.as_ref() {
                            Some(s) if s.nearby_on => dot(ui, GOOD, "Wi-Fi and hotspot: devices on this network can find this PC.".into()),
                            Some(_) => dot(ui, Color32::GRAY, "Wi-Fi and hotspot: start sharing again to turn this on.".into()),
                            None => dot(ui, Color32::GRAY, "Wi-Fi and hotspot: on while you share.".into()),
                        }
                    }
                    if self.db.host.relay {
                        use crate::relay::RelayStatus;
                        let (c, text) = match self.share.as_ref().and_then(|s| s.relay.clone()) {
                            None if running => (Color32::GRAY, "Any network: start sharing again to turn this on.".to_string()),
                            None => (Color32::GRAY, "Any network: on while you share.".to_string()),
                            Some(RelayStatus::Connecting) => (WARN, "Any network: connecting to your relay\u{2026}".to_string()),
                            Some(RelayStatus::Online) => (GOOD, "Any network: online through your relay.".to_string()),
                            Some(RelayStatus::Offline { why, .. }) => (BAD, format!("Any network: {why}")),
                        };
                        dot(ui, c, text);
                    }
                });
                ui.add_space(14.0);

                // ---- rules
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Who may connect");
                    ui.add_enabled_ui(!running, |ui| {
                        for r in [HostReach::Tailscale, HostReach::HomeNetwork, HostReach::ThisPc, HostReach::Anyone] {
                            changed |= radio(ui, &mut self.db.host.reach, r, r.label()).changed();
                        }
                        if self.db.host.reach == HostReach::Anyone {
                            ui.label(
                                RichText::new("Only pick this when you know why: anyone who reaches the port can try codes. Five wrong tries block that address for ten minutes.")
                                    .size(12.0)
                                    .color(WARN),
                            );
                        }
                        ui.add_space(8.0);
                        field_row(ui, &p, "Port", |ui| {
                            changed |= ui.add(egui::DragValue::new(&mut self.db.host.port).range(1025..=65535)).changed();
                            ui.label(RichText::new("3389 is Windows' own Remote Desktop").size(12.0).color(p.faint));
                        });
                        field_row(ui, &p, "User name", |ui| {
                            changed |= ui.add(egui::TextEdit::singleline(&mut self.db.host.user).desired_width(200.0)).changed();
                        });
                        field_row(ui, &p, "Ask me each time", |ui| {
                            changed |= check(ui, &mut self.db.host.ask_each_time, "Show Allow or Deny before anyone connects").changed();
                        });
                    });
                    field_row(ui, &p, "Mouse and keyboard", |ui| {
                        let mut c = self.db.host.allow_control;
                        if check(ui, &mut c, "Let them use them (off means view only)").changed() {
                            self.db.host.allow_control = c;
                            changed = true;
                            if let Some(s) = &self.share {
                                s.handle.live.control.store(c, Ordering::Relaxed);
                            }
                        }
                    });
                    if running {
                        ui.label(RichText::new("Stop sharing to change the other rules.").size(12.0).color(p.faint));
                    }
                });
            }
            {
                let ui = cols.right();
                // ---- live status
                let t = ui.input(|i| i.time) as f32;
                let (color, title, sub, icon) = match &self.share {
                    None => (Color32::GRAY, "Sharing is off".to_string(), "Nothing on this PC is listening. Start sharing when someone needs it.".to_string(), icons::POWER),
                    Some(s) => match (&s.guest, &s.status) {
                        (Some(g), _) => {
                            let secs = g.since.elapsed().as_secs();
                            let who = if g.client.trim().is_empty() { g.peer.clone() } else { g.client.clone() };
                            (BAD, format!("{who} is connected"), format!("{} \u{b7} {:02}:{:02} \u{b7} {}", g.peer, secs / 60, secs % 60, if s.handle.live.control.load(Ordering::Relaxed) { "full control" } else { "view only" }), icons::USERS)
                        }
                        (None, ShareStatus::Listening(port)) => (GOOD, "Waiting for someone".to_string(), format!("Listening on port {port}. You'll be asked before anyone gets in."), icons::BROADCAST),
                        (None, ShareStatus::Starting) => (WARN, "Starting\u{2026}".to_string(), "Getting the screen and the port ready.".to_string(), icons::BROADCAST),
                    },
                };
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                        let pulse = if running { 0.5 + 0.5 * (t * 2.4).sin() } else { 0.0 };
                        ui.painter().circle_filled(r.center(), 26.0 + pulse * 3.0, color.gamma_multiply(0.12 + 0.08 * pulse));
                        ui.painter().circle_filled(r.center(), 20.0, color.gamma_multiply(0.22));
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(20.0), color);
                        if running {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                        }
                        ui.vertical(|ui| {
                            ui.add_space(6.0);
                            ui.label(RichText::new(title).font(theme::semi(17.0)));
                            ui.label(RichText::new(sub).size(12.5).color(p.sub));
                        });
                    });
                    if self.share.as_ref().map(|s| s.guest.is_some()).unwrap_or(false) {
                        ui.add_space(10.0);
                        if soft_button(ui, &format!("{}  Disconnect them", icons::SIGN_OUT)).clicked() {
                            disconnect_now = true;
                        }
                    }
                });
                ui.add_space(14.0);

                // ---- how to connect, one device kind at a time
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Connect from");
                    ui.horizontal_wrapped(|ui| {
                        for (k, (icon, label)) in [(icons::WINDOWS, "Windows"), (icons::ANDROID, "Phone or Mac"), (icons::DESKTOP, "RemoteRust")].iter().enumerate() {
                            let on = self.share_help_tab == k;
                            let b = egui::Button::new(RichText::new(format!("{icon}  {label}")).color(if on { Color32::WHITE } else { p.text }))
                                .fill(if on { ACCENT2 } else { p.field })
                                .corner_radius(CornerRadius::same(9));
                            if ui.add(b).clicked() {
                                self.share_help_tab = k;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    let user = self.db.host.user.clone();
                    let steps: Vec<String> = match self.share_help_tab {
                        0 => vec![
                            "Press Windows+R, type mstsc and press Enter.".into(),
                            format!("Type {first} as the computer and press Connect."),
                            format!("Choose More choices, then Use a different account. Type {user} and the access code."),
                        ],
                        1 => vec![
                            "Install Microsoft's Windows App (called Remote Desktop on older phones).".into(),
                            format!("Add a PC with the address {first}."),
                            format!("Add a user account with {user} and the access code, then tap the PC."),
                        ],
                        _ if self.db.host.nearby && !self.db.host.relay && crate::relay::clean_id(&self.db.host.relay_id).is_some() => vec![
                            "Join the same Wi-Fi or phone hotspot as this PC.".into(),
                            format!("Press Connect by ID. This PC shows up under Nearby; tap it, or type {}.", crate::relay::format_id(&self.db.host.relay_id)),
                            format!("Type the user name {user} and the access code, then press Connect."),
                        ],
                        _ if self.db.host.relay && crate::relay::clean_id(&self.db.host.relay_id).is_some() && !self.db.settings.relay_url.trim().is_empty() => vec![
                            format!("From any network: press Connect by ID and type {}.", crate::relay::format_id(&self.db.host.relay_id)),
                            format!("Type the user name {user} and the access code. Their Settings need your relay address."),
                            "On the same Wi-Fi with Nearby on, the dialog finds this PC by itself.".into(),
                            format!("On your network or Tailscale they can also add a device with {first} instead."),
                        ],
                        _ => vec![
                            format!("Add a device with the address {}.", first.rsplit_once(':').map(|x| x.0).unwrap_or(&first)),
                            format!("On its Remote desktop tab, set the port to {port}, the user name to {user} and the password to the access code."),
                            "Press Desktop on its card.".into(),
                        ],
                    };
                    for (n, text) in steps.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 10.0, ACCENT2.gamma_multiply(0.3));
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, (n + 1).to_string(), theme::semi(12.0), p.text);
                            ui.label(RichText::new(text).size(13.5));
                        });
                        ui.add_space(2.0);
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("The first time you start sharing, Windows may ask whether RemoteRust may use networks. Allow it on private networks, or other devices can't reach this PC.")
                            .size(12.0)
                            .color(p.faint),
                    );
                    if cfg!(windows) {
                        let cmd = crate::firewall::windows_command(port);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Missed it? Run this as administrator:").size(12.0).color(p.faint));
                            if ui.small_button(format!("{}  Copy command", icons::COPY)).on_hover_text(&cmd).clicked() {
                                copy = Some(cmd.clone());
                            }
                        });
                    }
                });
                ui.add_space(14.0);

                // ---- activity now, or past connections
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let dot_line = |ui: &mut Ui, c: Color32, when: String, text: String| {
                        ui.horizontal_wrapped(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.5, c);
                            ui.label(RichText::new(when).size(11.5).color(p.faint));
                            ui.label(RichText::new(text).size(13.0));
                        });
                    };
                    if let Some(s) = &self.share {
                        section_label(ui, &p, "Activity");
                        for (at, text, c) in s.log.iter().rev().take(8) {
                            dot_line(ui, *c, short_time(*at), text.clone());
                        }
                    } else {
                        ui.horizontal(|ui| {
                            section_label(ui, &p, "Recent connections");
                            if !self.db.host.history.is_empty() {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button("Clear").clicked() {
                                        clear_history = true;
                                    }
                                });
                            }
                        });
                        if self.db.host.history.is_empty() {
                            ui.label(RichText::new("Nobody has connected yet. Each visit shows up here with who it was and how long they stayed.").size(12.5).color(p.sub));
                        }
                        for r in self.db.host.history.iter().rev().take(6) {
                            let who = if r.client.trim().is_empty() { r.peer.clone() } else { format!("{} ({})", r.client, r.peer) };
                            let mins = (r.seconds + 59) / 60;
                            dot_line(ui, ACCENT2, ago(r.at), format!("{who} \u{b7} {mins} min"));
                        }
                    }
                });
                ui.add_space(14.0);

                // ---- limits, said plainly
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Good to know");
                    for line in [
                        "One person at a time. A second person is turned away while someone is connected.",
                        "They see your main screen. Windows hides the lock screen and admin (UAC) prompts from apps, so those show as a frozen picture.",
                        "Chat is a box on your screen, because Remote Desktop apps have no chat of their own.",
                        "Sound and file copy aren't shared yet.",
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("\u{2022}").color(p.faint));
                            ui.label(RichText::new(line).size(12.5).color(p.sub));
                        });
                    }
                });
            }
            cols.finish(ui);
        });
        if disconnect_now {
            if let Some(s) = &self.share {
                let _ = s.handle.tx.send(HostCmd::Disconnect);
            }
        }
        if clear_history {
            self.db.host.history.clear();
            changed = true;
        }

        if new_code {
            self.db.host.code = crate::model::new_access_code();
            self.share_show_code = true;
            changed = true;
            self.toast("New access code made", GOOD);
        }
        if changed {
            if self.db.host.user.trim().is_empty() {
                self.db.host.user = "remoterust".into();
            }
            self.mark_dirty();
        }
        if let Some(c) = copy {
            ui.ctx().copy_text(c);
            self.toast("Copied", GOOD);
        }
    }
}

pub(super) fn short_time(ts: i64) -> String {
    let (_, _, _, h, m) = civil(ts + local_offset_secs());
    format!("{h:02}:{m:02}")
}
