//! "Keyboard & mouse" screen: one keyboard and mouse for two PCs (like Barrier), and the sign
//! shown while another PC's keyboard and mouse are using this one. The work lives in `crate::kvm`.

use super::*;
use crate::kvm::{self, MainEvent, MainHandle, UsedEvent, UsedHandle};
use crate::model::ScreenSide;

pub(super) struct KvmMain {
    pub handle: MainHandle,
    pub address: String,
    /// Set once the other PC answered: its name and screen size.
    pub other: Option<(String, i32, i32)>,
    pub on_other: bool,
}

pub(super) struct KvmUsed {
    pub handle: UsedHandle,
    pub port: Option<u16>,
    /// Who is using this PC now: their name, address and since when.
    pub guest: Option<(String, String, Instant)>,
    pub log: Vec<(i64, String, Color32)>,
    pub _lan: Option<crate::lan::Announcer>,
    pub firewall: Option<crate::firewall::Advice>,
}

impl KvmUsed {
    fn note(&mut self, text: impl Into<String>, c: Color32) {
        self.log.insert(0, (now_unix(), text.into(), c));
        self.log.truncate(30);
    }
}

fn side_words(s: ScreenSide) -> &'static str {
    match s {
        ScreenSide::Left => "left",
        ScreenSide::Right => "right",
        ScreenSide::Above => "top",
        ScreenSide::Below => "bottom",
    }
}

impl RemoteRust {
    /// Runs every frame: events from both sides, and the sign while this PC is being used.
    pub(super) fn ui_kvm_overlay(&mut self, ctx: &egui::Context) {
        self.pump_kvm();
        let Some(u) = &self.kvm_used else { return };
        let Some((name, _, since)) = u.guest.clone() else { return };
        if self.demo && std::env::var("RR_SHARE_BAR_INLINE").is_ok() {
            return;
        }
        let size = vec2(620.0, 52.0);
        let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
        let builder = egui::ViewportBuilder::default()
            .with_title("RemoteRust: keyboard and mouse sharing")
            .with_inner_size(size)
            .with_position(pos2(((monitor.x - size.x) / 2.0).max(0.0), 70.0))
            .with_always_on_top()
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false);
        let mut disconnect = false;
        let mut stop = false;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("rr-kvm-bar"), builder, |ui, class| {
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            let p = self.pal();
            let frame = Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, BAD.gamma_multiply(0.5)))
                .corner_radius(CornerRadius::same(if class == egui::ViewportClass::EmbeddedWindow { 14 } else { 0 }))
                .inner_margin(Margin::symmetric(12, 8));
            egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                let (d, s) = kvm_sign(ui, &p, &name, since);
                disconnect |= d;
                stop |= s;
            });
        });
        self.kvm_sign_actions(disconnect, stop);
    }

    /// The same sign across the top of the main window, so it shows even where an
    /// always-on-top window can't.
    pub(super) fn ui_kvm_banner(&mut self, ui: &mut Ui) {
        let Some((name, _, since)) = self.kvm_used.as_ref().and_then(|u| u.guest.clone()) else { return };
        let p = self.pal();
        let mut disconnect = false;
        let mut stop = false;
        egui::Panel::top("kvm-banner")
            .frame(Frame::new().fill(p.window).inner_margin(Margin { left: 16, right: 16, top: 8, bottom: 4 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, BAD.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let (d, s) = kvm_sign(ui, &p, &name, since);
                        disconnect |= d;
                        stop |= s;
                    });
            });
        self.kvm_sign_actions(disconnect, stop);
    }

    fn kvm_sign_actions(&mut self, disconnect: bool, stop: bool) {
        if stop {
            self.kvm_used = None;
            self.toast("Keyboard and mouse sharing is off", Color32::GRAY);
        } else if disconnect {
            if let Some(u) = &self.kvm_used {
                u.handle.disconnect();
            }
        }
    }

    fn pump_kvm(&mut self) {
        let mut toasts: Vec<(String, Color32)> = Vec::new();
        let mut main_ended: Option<String> = None;
        if let Some(m) = &mut self.kvm_main {
            while let Ok(e) = m.handle.rx.try_recv() {
                match e {
                    MainEvent::Connected { name, w, h } => {
                        toasts.push((format!("Connected to {name}"), GOOD));
                        m.other = Some((name, w, h));
                    }
                    MainEvent::OnOther(b) => m.on_other = b,
                    MainEvent::Failed(why) => main_ended = Some(why),
                    MainEvent::Closed(why) => {
                        toasts.push((why, Color32::GRAY));
                        main_ended = Some(String::new());
                    }
                }
            }
            m.on_other = m.handle.on_other();
        }
        if let Some(why) = main_ended {
            self.kvm_main = None;
            self.kvm_error = (!why.is_empty()).then_some(why);
        }
        let mut used_ended = false;
        if let Some(u) = &mut self.kvm_used {
            while let Ok(e) = u.handle.rx.try_recv() {
                match e {
                    UsedEvent::Listening(port) => {
                        u.port = Some(port);
                        u.note(format!("Waiting for another PC on port {port}"), GOOD);
                    }
                    UsedEvent::Connected { name, peer } => {
                        u.note(format!("{name} ({peer}) connected its keyboard and mouse"), BAD);
                        toasts.push((format!("{name}'s keyboard and mouse can now use this PC"), WARN));
                        u.guest = Some((name, peer, Instant::now()));
                    }
                    UsedEvent::Disconnected(why) => {
                        if let Some((name, _, _)) = u.guest.take() {
                            u.note(format!("{name} disconnected ({why})"), Color32::GRAY);
                        }
                    }
                    UsedEvent::WrongCode(peer) => u.note(format!("Wrong code from {peer}"), WARN),
                    UsedEvent::Failed(why) => {
                        toasts.push((why.clone(), BAD));
                        self.kvm_error_used = Some(why);
                        used_ended = true;
                    }
                }
            }
        }
        if used_ended {
            self.kvm_used = None;
        }
        for (t, c) in toasts {
            self.toast(t, c);
        }
    }

    fn start_kvm_used(&mut self, repaint: Arc<dyn Fn() + Send + Sync>) {
        if kvm::clean_code(&self.db.kvm.code).len() < 8 {
            self.db.kvm.code = crate::model::new_access_code();
            self.mark_dirty();
        }
        self.kvm_error_used = None;
        let name = crate::host::this_pc_name();
        let handle = kvm::start_used(self.db.kvm.code.clone(), name.clone(), kvm::PORT, repaint);
        let lan = crate::lan::announce_kvm(name, kvm::PORT).ok();
        let firewall = crate::firewall::check(kvm::PORT);
        self.kvm_used = Some(KvmUsed { handle, port: None, guest: None, log: Vec::new(), _lan: lan, firewall });
    }

    fn start_kvm_main(&mut self, repaint: Arc<dyn Fn() + Send + Sync>) {
        let addr = self.db.kvm.address.trim().to_string();
        if let Err(e) = kvm::parse_address(&addr) {
            self.kvm_error = Some(format!("{e}"));
            return;
        }
        if kvm::clean_code(&self.kvm_code_in).len() < 4 {
            self.kvm_error = Some("Type the code the other PC shows.".into());
            return;
        }
        self.kvm_error = None;
        self.mark_dirty();
        let handle = kvm::start_main(addr.clone(), self.kvm_code_in.clone(), crate::host::this_pc_name(), self.db.kvm.side, self.db.kvm.share_clipboard, repaint);
        self.kvm_main = Some(KvmMain { handle, address: addr, other: None, on_other: false });
    }

    pub(super) fn ui_kvm(&mut self, ui: &mut Ui) {
        let p = self.pal();
        let ctx = ui.ctx().clone();
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
        if self.kvm_finder.is_none() && !self.demo {
            self.kvm_finder = crate::lan::Finder::start(repaint.clone()).ok();
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Keyboard & mouse").font(theme::semi(24.0)));
            if let Some(m) = &self.kvm_main {
                match (&m.other, m.on_other) {
                    (Some((n, _, _)), true) => pill(ui, &format!("On {n} now"), ACCENT),
                    (Some((n, _, _)), false) => pill(ui, &format!("Linked to {n}"), GOOD),
                    (None, _) => pill(ui, "Connecting\u{2026}", WARN),
                }
            }
            if let Some(u) = &self.kvm_used {
                match &u.guest {
                    Some((n, _, _)) => pill(ui, &format!("{n} is using this PC"), BAD),
                    None => pill(ui, "Others can use this PC", GOOD),
                }
            }
        });
        ui.label(
            RichText::new("Use one keyboard and mouse on two PCs, like Barrier. Move the mouse off the edge of this screen and it carries on on the other PC, with your keys. Text you copy goes across too.")
                .color(p.sub),
        );
        ui.add_space(12.0);

        let mut connect = false;
        let mut disconnect = false;
        let mut start_used = false;
        let mut stop_used = false;
        let mut copy: Option<String> = None;
        let mut changed = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut cols = Columns::new(ui, 0.55);
            {
                let ui = &mut cols.left;
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Use this keyboard and mouse on another PC");
                    let linked = self.kvm_main.as_ref().and_then(|m| m.other.clone());
                    let side = self.db.kvm.side;
                    if let Some(m) = &self.kvm_main {
                        let (name, w, h): (String, i32, i32) = linked.clone().unwrap_or_else(|| (m.address.clone(), 0, 0));
                        layout_picture(ui, &p, side, &name, m.on_other);
                        ui.add_space(8.0);
                        if linked.is_some() {
                            ui.label(RichText::new(format!("Move the mouse off the {} edge of this screen to use {name}.", side_words(side))).size(14.0));
                            ui.label(RichText::new("Press Scroll Lock to bring the keyboard and mouse back at any time.").size(13.0).color(p.sub));
                            if w > 0 {
                                ui.label(RichText::new(format!("{name}'s screen: {w} \u{d7} {h}")).size(12.0).color(p.faint));
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(format!("Connecting to {}\u{2026}", m.address)).color(p.sub));
                            });
                        }
                        ui.add_space(10.0);
                        let b = egui::Button::new(RichText::new(format!("{}  Disconnect", icons::POWER)).color(Color32::WHITE).font(theme::semi(13.5)))
                            .fill(BAD)
                            .corner_radius(CornerRadius::same(9))
                            .min_size(vec2(0.0, 32.0));
                        if ui.add(b).clicked() {
                            disconnect = true;
                        }
                        return;
                    }
                    let nearby: Vec<crate::lan::Nearby> = match &self.kvm_finder {
                        Some(f) => f.list().into_iter().filter(|n| n.kvm != 0).collect(),
                        None if self.demo => demo_kvm_nearby(),
                        None => Vec::new(),
                    };
                    if !nearby.is_empty() {
                        ui.label(RichText::new(format!("{}  On this Wi-Fi or hotspot", icons::WIFI)).size(12.0).color(p.faint));
                        ui.horizontal_wrapped(|ui| {
                            for n in &nearby {
                                let on = self.db.kvm.address.trim() == n.ip.to_string();
                                let b = egui::Button::new(RichText::new(format!("{}  {}", icons::MONITOR, n.name)).color(if on { Color32::WHITE } else { p.text }))
                                    .fill(if on { ACCENT2 } else { p.field })
                                    .corner_radius(CornerRadius::same(9));
                                if ui.add(b).on_hover_text(n.ip.to_string()).clicked() {
                                    self.db.kvm.address = n.ip.to_string();
                                    changed = true;
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                    egui::Grid::new("kvm-main").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
                        ui.label("Other PC");
                        changed |= ui
                            .add(egui::TextEdit::singleline(&mut self.db.kvm.address).hint_text("Its address, like 192.168.1.20").desired_width(260.0))
                            .changed();
                        ui.end_row();
                        ui.label("Its code");
                        ui.add(egui::TextEdit::singleline(&mut self.kvm_code_in).password(true).hint_text("Shown on the other PC").desired_width(260.0));
                        ui.end_row();
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Where is the other PC's screen?").size(13.0).color(p.sub));
                    layout_picture(ui, &p, side, "Other PC", false);
                    ui.horizontal(|ui| {
                        for s in ScreenSide::ALL {
                            let on = self.db.kvm.side == s;
                            let b = egui::Button::new(RichText::new(s.label()).color(if on { Color32::WHITE } else { p.text }))
                                .fill(if on { ACCENT2 } else { p.field })
                                .corner_radius(CornerRadius::same(9))
                                .min_size(vec2(64.0, 28.0));
                            if ui.add(b).clicked() {
                                self.db.kvm.side = s;
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    changed |= check(ui, &mut self.db.kvm.share_clipboard, "Share copied text both ways").changed();
                    if let Some(e) = &self.kvm_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("{}  {e}", icons::WARNING)).color(BAD));
                    }
                    ui.add_space(10.0);
                    if primary_button(ui, &format!("{}  Connect", icons::KEYBOARD)).clicked() {
                        connect = true;
                    }
                });
            }
            {
                let ui = cols.right();
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Let another PC's keyboard and mouse use this one");
                    let Some(u) = &self.kvm_used else {
                        ui.label(
                            RichText::new("Turn this on here, on the PC you want to control. It shows a code to type on the PC with the keyboard and mouse. It stays on only while you want it, with a sign on screen while someone is using it.")
                                .size(13.0)
                                .color(p.sub),
                        );
                        if let Some(e) = &self.kvm_error_used {
                            ui.label(RichText::new(format!("{}  {e}", icons::WARNING)).color(BAD));
                        }
                        ui.add_space(10.0);
                        if primary_button(ui, &format!("{}  Turn on", icons::MONITOR)).clicked() {
                            start_used = true;
                        }
                        return;
                    };
                    let mut addrs: Vec<(String, &str)> = Vec::new();
                    if let Some(ip) = crate::host::lan_ip() {
                        addrs.push((ip.to_string(), "this network"));
                    }
                    if let Some(ip) = self.this_pc_tailscale_ip() {
                        addrs.push((ip, "Tailscale"));
                    }
                    if self.demo {
                        addrs = vec![("192.168.50.12".into(), "this network")];
                    }
                    for (ip, kind) in &addrs {
                        ui.label(RichText::new(format!("Address ({kind})")).size(12.0).color(p.faint));
                        ui.horizontal(|ui| {
                            Frame::new().fill(p.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
                                ui.set_min_width(200.0);
                                ui.label(RichText::new(ip).monospace().size(16.0));
                            });
                            if soft_button(ui, icons::COPY).on_hover_text("Copy").clicked() {
                                copy = Some(ip.clone());
                            }
                        });
                    }
                    ui.label(RichText::new("Code").size(12.0).color(p.faint));
                    let code = self.db.kvm.code.clone();
                    ui.horizontal(|ui| {
                        Frame::new().fill(p.field).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
                            ui.set_min_width(200.0);
                            let shown = if self.kvm_show_code { code.clone() } else { "\u{2022}".repeat(14) };
                            ui.label(RichText::new(shown).monospace().size(16.0));
                        });
                        if soft_button(ui, if self.kvm_show_code { icons::EYE_SLASH } else { icons::EYE }).clicked() {
                            self.kvm_show_code = !self.kvm_show_code;
                        }
                        if soft_button(ui, icons::COPY).on_hover_text("Copy the code").clicked() {
                            copy = Some(code.clone());
                        }
                    });
                    if let Some(a) = &u.firewall {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("{}  The {} firewall is on. If the other PC can't connect, run:", icons::WARNING, a.firewall)).size(12.5).color(WARN));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&a.command).monospace().size(12.5));
                            if ui.small_button(icons::COPY).clicked() {
                                copy = Some(a.command.clone());
                            }
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "PCs with RemoteRust on this Wi-Fi see this one as \u{201c}{}\u{201d}.",
                            if self.demo { "office-pc".to_string() } else { crate::host::this_pc_name() }
                        ))
                            .size(12.5)
                            .color(p.sub),
                    );
                    ui.add_space(8.0);
                    for (at, text, c) in u.log.iter().take(5) {
                        ui.horizontal_wrapped(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, *c);
                            ui.label(RichText::new(format!("{}  {text}", super::share_ui::short_time(*at))).size(12.5).color(p.sub));
                        });
                    }
                    ui.add_space(8.0);
                    let b = egui::Button::new(RichText::new(format!("{}  Turn off", icons::POWER)).color(Color32::WHITE).font(theme::semi(13.5)))
                        .fill(BAD)
                        .corner_radius(CornerRadius::same(9))
                        .min_size(vec2(0.0, 32.0));
                    if ui.add(b).clicked() {
                        stop_used = true;
                    }
                });
                ui.add_space(14.0);
                card_frame(&p).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_label(ui, &p, "Good to know");
                    for line in [
                        "Both PCs need RemoteRust 0.7 or newer. Windows and Linux work together.",
                        "On Linux it needs an X11 session (on Ubuntu, \u{201c}Ubuntu on Xorg\u{201d}). Wayland doesn't let apps do this yet.",
                        "Windows doesn't let any app press Ctrl+Alt+Del or click in admin prompts and the lock screen of the other PC.",
                        "The first time, Windows Firewall asks about RemoteRust on the other PC. Allow it on private networks.",
                        "Everything between the two PCs is encrypted with a key made from the code.",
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
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.toast("Copied", GOOD);
        }
        if changed {
            self.mark_dirty();
        }
        if connect {
            self.start_kvm_main(repaint.clone());
        }
        if disconnect {
            self.kvm_main = None;
        }
        if start_used {
            self.start_kvm_used(repaint);
        }
        if stop_used {
            self.kvm_used = None;
        }
    }
}

/// The sign's contents. Returns (disconnect, stop) presses.
fn kvm_sign(ui: &mut Ui, p: &Palette, name: &str, since: Instant) -> (bool, bool) {
    let mut d = false;
    let mut s = false;
    ui.horizontal(|ui| {
        let t = ui.ctx().input(|i| i.time) as f32;
        let (dot, _) = ui.allocate_exact_size(vec2(18.0, 30.0), Sense::hover());
        let pulse = 0.5 + 0.5 * (t * 3.0).sin();
        ui.painter().circle_filled(dot.center(), 5.0, BAD);
        ui.painter().circle_stroke(dot.center(), 6.0 + 3.0 * pulse, Stroke::new(1.5, BAD.gamma_multiply(0.5 * (1.0 - pulse))));
        ui.ctx().request_repaint_after(Duration::from_millis(60));
        let mins = since.elapsed().as_secs() / 60;
        ui.label(RichText::new(format!("{}  {name}'s keyboard and mouse are using this PC", icons::KEYBOARD)).font(theme::semi(13.5)).color(p.text));
        ui.label(RichText::new(format!("{mins} min")).size(12.0).color(p.faint));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new(format!("{}  Turn off", icons::POWER)).color(Color32::WHITE)).fill(BAD).corner_radius(CornerRadius::same(8))).clicked() {
                s = true;
            }
            if soft_button(ui, "Disconnect").clicked() {
                d = true;
            }
        });
    });
    (d, s)
}

/// Two little screens showing where the other PC sits.
fn layout_picture(ui: &mut Ui, p: &Palette, side: ScreenSide, other: &str, on_other: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(360.0), 128.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let mon = vec2(108.0, 66.0);
    let gap = 8.0;
    let c = rect.center();
    let (a, b) = match side {
        ScreenSide::Right => (c - vec2(mon.x / 2.0 + gap / 2.0, 0.0), c + vec2(mon.x / 2.0 + gap / 2.0, 0.0)),
        ScreenSide::Left => (c + vec2(mon.x / 2.0 + gap / 2.0, 0.0), c - vec2(mon.x / 2.0 + gap / 2.0, 0.0)),
        ScreenSide::Above => (c + vec2(0.0, (mon.y * 0.8) / 2.0 + gap / 2.0), c - vec2(0.0, (mon.y * 0.8) / 2.0 + gap / 2.0)),
        ScreenSide::Below => (c - vec2(0.0, (mon.y * 0.8) / 2.0 + gap / 2.0), c + vec2(0.0, (mon.y * 0.8) / 2.0 + gap / 2.0)),
    };
    let size = if matches!(side, ScreenSide::Above | ScreenSide::Below) { vec2(mon.x, mon.y * 0.8) } else { mon };
    let draw = |center: egui::Pos2, label: &str, active: bool, accent: Color32| {
        let r = egui::Rect::from_center_size(center, size);
        painter.rect_filled(r, CornerRadius::same(8), if active { accent.gamma_multiply(0.28) } else { p.field });
        painter.rect_stroke(r, CornerRadius::same(8), Stroke::new(if active { 2.0 } else { 1.0 }, if active { accent } else { p.line }), egui::StrokeKind::Inside);
        let name: String = label.chars().take(16).collect();
        painter.text(r.center(), egui::Align2::CENTER_CENTER, name, theme::semi(12.0), p.text);
    };
    draw(a, "This PC", !on_other, ACCENT2);
    draw(b, other, on_other, ACCENT);
    // The edge the mouse crosses.
    let ra = egui::Rect::from_center_size(a, size);
    let (p1, p2) = match side {
        ScreenSide::Right => (ra.right_top(), ra.right_bottom()),
        ScreenSide::Left => (ra.left_top(), ra.left_bottom()),
        ScreenSide::Above => (ra.left_top(), ra.right_top()),
        ScreenSide::Below => (ra.left_bottom(), ra.right_bottom()),
    };
    painter.line_segment([p1, p2], Stroke::new(3.0, ACCENT));
}


pub(super) fn demo_kvm_nearby() -> Vec<crate::lan::Nearby> {
    let now = Instant::now();
    vec![
        crate::lan::Nearby { name: "studio-win11".into(), id: String::new(), ip: std::net::Ipv4Addr::new(192, 168, 50, 12), port: 0, kvm: kvm::PORT, seen: now },
        crate::lan::Nearby { name: "kali-lab".into(), id: String::new(), ip: std::net::Ipv4Addr::new(192, 168, 50, 31), port: 0, kvm: kvm::PORT, seen: now },
    ]
}

impl RemoteRust {
    /// Demo screens (made-up names only): "kvm", "kvm-setup", "kvm-used".
    pub(super) fn demo_kvm(&mut self, which: &str) {
        self.view = View::Kvm;
        self.db.kvm.code = "w4rt-8kcp-qz2m".into();
        self.db.kvm.address = "192.168.50.12".into();
        let mut used = KvmUsed { handle: UsedHandle::demo(), port: Some(kvm::PORT), guest: None, log: Vec::new(), _lan: None, firewall: None };
        used.note(format!("Waiting for another PC on port {}", kvm::PORT), GOOD);
        match which {
            "kvm" => {
                self.kvm_main = Some(KvmMain { handle: MainHandle::demo(), address: "192.168.50.12".into(), other: Some(("studio-win11".into(), 2560, 1440)), on_other: false });
                self.kvm_used = Some(used);
            }
            "kvm-used" => {
                used.note("laptop-pro (192.168.50.23) connected its keyboard and mouse", BAD);
                used.guest = Some(("laptop-pro".into(), "192.168.50.23".into(), Instant::now() - Duration::from_secs(185)));
                self.kvm_used = Some(used);
            }
            _ => {
                self.kvm_code_in = "w4rt-8kcp-qz2m".into();
            }
        }
    }
}
