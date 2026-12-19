//! Phones: the screens and controls built for a finger and a small portrait screen.
//! A list of devices with big buttons, a short welcome, full-screen sessions with a back
//! button, an on-screen keyboard button and a row of the keys phones don't have.

use super::*;

/// Height of the bar at the top of a session on a phone.
const BAR: f32 = 52.0;

impl RemoteRust {
    /// How much of each edge (left, top, right, bottom) the phone covers, in points: the status
    /// bar, the navigation bar and the on-screen keyboard. RR_SAFE="top,bottom" fakes it for tests.
    pub(super) fn covered_points(&self, ctx: &egui::Context) -> [f32; 4] {
        if let Ok(v) = std::env::var("RR_SAFE") {
            let mut it = v.split(',').map(|x| x.trim().parse::<f32>().unwrap_or(0.0));
            let (t, b) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
            return [0.0, t, 0.0, b];
        }
        match crate::platform::covered_px() {
            Some(px) => {
                let ppp = ctx.pixels_per_point();
                px.map(|v| v / ppp)
            }
            None => [0.0; 4],
        }
    }

    /// The phone's back button (or gesture): close what's on top, one step at a time.
    pub(super) fn phone_back_key(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.key_pressed(egui::Key::BrowserBack)) {
            return;
        }
        if self.editor.is_some() {
            self.editor = None;
        } else if self.connect_id.is_some() {
            self.connect_id = None;
        } else if self.confirm_delete.is_some() || self.confirm_close.is_some() {
            self.confirm_delete = None;
            self.confirm_close = None;
        } else if self.phone_welcome {
            self.phone_welcome = false;
        } else if self.active.is_some() {
            self.active = None;
            if self.soft_kb {
                crate::platform::keyboard(false);
            }
            self.soft_kb = false;
        } else if !matches!(self.view, View::All) {
            self.view = View::All;
        }
    }

    /// First start on a phone: what the app does, and two ways to begin.
    pub(super) fn ui_phone_welcome(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.pal();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let h = ui.available_height();
            ui.add_space((h * 0.06).clamp(8.0, 48.0));
            ui.vertical_centered(|ui| {
                if let Some(l) = &self.logo {
                    ui.add(egui::Image::new(l).fit_to_exact_size(vec2(84.0, 84.0)));
                }
                ui.add_space(14.0);
                ui.label(RichText::new("Welcome to RemoteRust").font(theme::semi(26.0)).color(p.text));
                ui.add_space(2.0);
                ui.label(RichText::new("Your computers, from your phone.").size(16.0).color(p.sub));
            });
            ui.add_space(26.0);
            for (icon, title, sub) in [
                (icons::DESKTOP, "Use a PC's screen", "Tap to click, hold for a right-click, two fingers to scroll."),
                (icons::TERMINAL, "Run commands", "Servers and Raspberry Pis, with the keys a phone lacks."),
                (icons::FOLDER, "Move files", "Send files to a computer and get them back."),
            ] {
                card_frame(&p).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                        ui.painter().rect_filled(r, CornerRadius::same(12), ACCENT.gamma_multiply(0.14));
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(22.0), ACCENT);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(title).font(theme::semi(16.0)).color(p.text));
                            ui.label(RichText::new(sub).size(13.5).color(p.sub));
                        });
                    });
                });
                ui.add_space(4.0);
            }
            ui.add_space(22.0);
            if big_button(ui, &format!("{}  Add a computer", icons::PLUS), true).clicked() {
                self.phone_welcome = false;
                actions.push(Action::NewDevice(None));
            }
            ui.add_space(4.0);
            if big_button(ui, &format!("{}  I have an ID and a code", icons::GLOBE), false).clicked() {
                self.phone_welcome = false;
                self.connect_id = Some(ConnectById::new("", "", "", Some(self.repaint.clone())));
            }
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                if ui.add(egui::Button::new(RichText::new("Not now").size(15.0).color(p.sub)).frame(false).min_size(vec2(120.0, 44.0))).clicked() {
                    self.phone_welcome = false;
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Passwords stay encrypted on this phone.").size(12.5).color(p.faint));
            });
        });
    }

    /// Phones: the sessions that are open, so one tap goes back to each.
    pub(super) fn ui_phone_open_sessions(&mut self, ui: &mut Ui) {
        if self.tabs.is_empty() {
            return;
        }
        let p = self.pal();
        section_label(ui, &p, "Open now");
        for i in 0..self.tabs.len() {
            let (title, kind, c) = tab_summary(&self.tabs[i]);
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
            let bg = if resp.is_pointer_button_down_on() { p.card_hover } else { p.card };
            ui.painter().rect(rect, CornerRadius::same(14), bg, Stroke::new(1.0, c.gamma_multiply(0.5)), egui::StrokeKind::Inside);
            ui.painter().circle_filled(pos2(rect.left() + 20.0, rect.center().y), 5.0, c);
            ui.painter().text(pos2(rect.left() + 36.0, rect.center().y - 9.0), egui::Align2::LEFT_CENTER, &title, theme::semi(15.5), p.text);
            ui.painter().text(pos2(rect.left() + 36.0, rect.center().y + 11.0), egui::Align2::LEFT_CENTER, kind, egui::FontId::proportional(12.5), p.sub);
            ui.painter().text(rect.right_center() - vec2(16.0, 0.0), egui::Align2::RIGHT_CENTER, icons::CARET_RIGHT, egui::FontId::proportional(18.0), p.sub);
            if resp.clicked() {
                self.active = Some(i);
            }
            ui.add_space(2.0);
        }
        ui.add_space(6.0);
    }

    /// A session on a phone: a bar with back, the name and status, the keyboard button and a
    /// menu; the session fills the rest. Terminals get a row of extra keys.
    pub(super) fn ui_phone_session(&mut self, ui: &mut Ui, i: usize, actions: &mut Vec<Action>) {
        let p = self.pal();
        let dark = p.dark;
        let copy_on_select = self.db.settings.copy_on_select;
        let snippets = self.db.snippets.clone();
        let downloads = self.db.settings.downloads();
        let mut font = self.db.settings.terminal_font_size;
        let mut back = false;
        let mut soft_kb = self.soft_kb;
        let mut sticky_ctrl = self.sticky_ctrl;
        let mut sticky_alt = self.sticky_alt;
        let mut set_auto_sudo: Option<(Uuid, bool)> = None;
        let mut copied: Option<String> = None;
        let Some(tab) = self.tabs.get_mut(i) else { return };
        let (title, kind_label, color) = tab_summary(tab);
        let is_files = matches!(tab.kind, TabKind::Files(_));

        // ---- top bar ----
        egui::Panel::top("phone-session-bar")
            .exact_size(BAR)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin { left: 4, right: 6, top: 4, bottom: 4 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if icon_button(ui, icons::CARET_LEFT, false).clicked() {
                        back = true;
                    }
                    let status = match &tab.kind {
                        TabKind::Ssh(s) => match &s.status {
                            SshStatus::Connected(_) => "Connected".to_string(),
                            SshStatus::Connecting(m) => m.clone(),
                            SshStatus::Closed(_) => "Disconnected".to_string(),
                        },
                        TabKind::Files(f) => match &f.status {
                            SshStatus::Connected(_) => "Files".to_string(),
                            SshStatus::Connecting(m) => m.clone(),
                            SshStatus::Closed(_) => "Disconnected".to_string(),
                        },
                        TabKind::Rdp(r) => match &r.session.state {
                            RdpState::Connected => "Connected".to_string(),
                            RdpState::Connecting(m) => m.clone(),
                            RdpState::Reconnecting(a, m) => format!("Reconnecting {a} of {m}"),
                            RdpState::Failed(_) => "Couldn't connect".to_string(),
                            RdpState::Closed(_) => "Disconnected".to_string(),
                        },
                    };
                    let right_w = if is_files { 48.0 } else { 100.0 };
                    let text_w = (ui.available_width() - right_w).max(60.0);
                    ui.allocate_ui_with_layout(vec2(text_w, BAR - 8.0), Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(&title).font(theme::semi(16.0)).color(p.text)).truncate());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.5, color);
                            ui.add(egui::Label::new(RichText::new(format!("{kind_label} · {status}")).size(12.5).color(p.sub)).truncate());
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let menu = ui.add(egui::Button::new(RichText::new(icons::MORE).size(22.0).color(p.text)).frame(false).min_size(vec2(44.0, 44.0)));
                        egui::Popup::menu(&menu).show(|ui| {
                            ui.set_min_width(230.0);
                            match &mut tab.kind {
                                TabKind::Ssh(s) => {
                                    let mut auto = s.auto_sudo;
                                    if check(ui, &mut auto, "Type sudo passwords for me").changed() {
                                        s.auto_sudo = auto;
                                        let _ = s.handle.tx.send(SshCmd::SetAutoSudo(auto));
                                        set_auto_sudo = Some((s.device, auto));
                                    }
                                    ui.menu_button(format!("{}  Snippets", icons::CODE), |ui| {
                                        if snippets.is_empty() {
                                            ui.label("No snippets yet");
                                        }
                                        for sn in &snippets {
                                            if ui.button(&sn.name).clicked() {
                                                let mut bytes = sn.command.clone().into_bytes();
                                                bytes.push(b'\r');
                                                let _ = s.handle.tx.send(SshCmd::Data(bytes));
                                                ui.close();
                                            }
                                        }
                                    });
                                    if ui.button(format!("{}  Files", icons::FOLDER)).clicked() {
                                        actions.push(Action::OpenFiles(s.device));
                                        ui.close();
                                    }
                                    if ui.button(format!("{}  Paste", icons::CLIPBOARD)).clicked() {
                                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                                        s.term.want_focus = true;
                                        ui.close();
                                    }
                                    if ui.button(format!("{}  Bigger text", icons::PLUS)).clicked() {
                                        font = (font + 1.0).min(24.0);
                                    }
                                    if ui.button("A  Smaller text").clicked() {
                                        font = (font - 1.0).max(8.0);
                                    }
                                }
                                TabKind::Rdp(r) => {
                                    if ui.button(format!("{}  Start menu (Windows key)", icons::WINDOWS)).clicked() {
                                        r.session.send_windows_key();
                                        ui.close();
                                    }
                                    if ui.button(format!("{}  Ctrl+Alt+Del", icons::KEYBOARD)).clicked() {
                                        r.session.send_ctrl_alt_del();
                                        ui.close();
                                    }
                                }
                                TabKind::Files(_) => {}
                            }
                            ui.separator();
                            if ui.button(format!("{}  Reconnect", icons::REFRESH)).clicked() {
                                actions.push(Action::Reconnect(i));
                                ui.close();
                            }
                            if ui.button(RichText::new(format!("{}  Disconnect", icons::POWER)).color(BAD)).clicked() {
                                actions.push(Action::CloseTab(i));
                                ui.close();
                            }
                        });
                        if !is_files && icon_button(ui, icons::KEYBOARD, soft_kb).clicked() {
                            soft_kb = !soft_kb;
                            if let TabKind::Ssh(s) = &mut tab.kind {
                                s.term.want_focus = soft_kb;
                            }
                        }
                    });
                });
            });

        match &mut tab.kind {
            TabKind::Ssh(s) => {
                // ---- extra keys, above the on-screen keyboard ----
                let mut send: Vec<u8> = Vec::new();
                let app_cursor = s.term.parser.screen().application_cursor();
                egui::Panel::bottom("phone-keys")
                    .exact_size(54.0)
                    .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(6, 6)))
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        egui::ScrollArea::horizontal().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let arrow = |c: u8| if app_cursor { vec![0x1b, b'O', c] } else { vec![0x1b, b'[', c] };
                                if key_cap(ui, &p, "Esc", false).clicked() {
                                    send.push(0x1b);
                                }
                                if key_cap(ui, &p, "Tab", false).clicked() {
                                    send.push(b'\t');
                                }
                                if key_cap(ui, &p, "Ctrl", sticky_ctrl).clicked() {
                                    sticky_ctrl = !sticky_ctrl;
                                }
                                if key_cap(ui, &p, "Alt", sticky_alt).clicked() {
                                    sticky_alt = !sticky_alt;
                                }
                                for (label, c) in [(icons::ARROW_LEFT, b'D'), (icons::ARROW_UP, b'A'), (icons::ARROW_DOWN, b'B'), (icons::ARROW_RIGHT, b'C')] {
                                    if key_cap(ui, &p, label, false).clicked() {
                                        send.extend(arrow(c));
                                    }
                                }
                                for (label, bytes) in [
                                    ("|", &b"|"[..]),
                                    ("/", b"/"),
                                    ("-", b"-"),
                                    ("~", b"~"),
                                    ("Home", b"\x1b[H"),
                                    ("End", b"\x1b[F"),
                                    ("PgUp", b"\x1b[5~"),
                                    ("PgDn", b"\x1b[6~"),
                                ] {
                                    if key_cap(ui, &p, label, false).clicked() {
                                        send.extend_from_slice(bytes);
                                    }
                                }
                            });
                        });
                    });
                egui::CentralPanel::default().frame(Frame::new().fill(theme::terminal_palette(dark).bg)).show(ui, |ui| {
                    // Two fingers pinch to make the text bigger or smaller.
                    if let Some(z) = ui.input(|i| i.multi_touch().map(|t| t.zoom_delta)) {
                        if (z - 1.0).abs() > 0.002 {
                            font = (font * z).clamp(8.0, 24.0);
                        }
                    }
                    let out = s.term.ui(ui, font.round(), dark, copy_on_select);
                    if out.tapped {
                        soft_kb = true;
                    }
                    if soft_kb && s.term.has_focus {
                        ui.ctx().output_mut(|o| {
                            o.ime = Some(egui::output::IMEOutput {
                                purpose: egui::IMEPurpose::Terminal,
                                rect: out.rect,
                                cursor_rect: out.cursor,
                                should_interrupt_composition: false,
                            })
                        });
                    }
                    let mut typed = out.input;
                    if !typed.is_empty() && (sticky_ctrl || sticky_alt) {
                        if sticky_ctrl {
                            if let Some(b) = typed.first_mut() {
                                if b.is_ascii_alphabetic() || (b'@'..=b'_').contains(b) {
                                    *b = b.to_ascii_uppercase() & 0x1f;
                                } else if *b == b' ' {
                                    *b = 0;
                                }
                            }
                        }
                        if sticky_alt {
                            typed.insert(0, 0x1b);
                        }
                        sticky_ctrl = false;
                        sticky_alt = false;
                    }
                    if !send.is_empty() {
                        if sticky_alt {
                            send.insert(0, 0x1b);
                        }
                        sticky_ctrl = false;
                        sticky_alt = false;
                        s.term.want_focus = true;
                        typed.extend(send);
                    }
                    if !typed.is_empty() && matches!(s.status, SshStatus::Connected(_)) {
                        let _ = s.handle.tx.send(SshCmd::Data(typed));
                    }
                    if let Some((c, r)) = out.resized.or(if s.sent_size == (0, 0) { Some((s.term.cols, s.term.rows)) } else { None }) {
                        if (c, r) != s.sent_size {
                            let _ = s.handle.tx.send(SshCmd::Resize(c, r));
                            s.sent_size = (c, r);
                        }
                    }
                    copied = out.copied;
                });
            }
            TabKind::Files(f) => files_ui(ui, &p, f, i, &downloads, actions),
            TabKind::Rdp(r) => {
                if !r.session.touch_mode {
                    // Phones: let the PC match the phone's screen, so nothing is tiny.
                    r.session.touch_mode = true;
                    r.session.grab_keys = false;
                    r.session.scaling = RdpScaling::FitToWindow;
                }
                if soft_kb {
                    egui::Panel::bottom("phone-rdp-keys")
                        .exact_size(54.0)
                        .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(6, 6)))
                        .show_separator_line(false)
                        .show(ui, |ui| {
                            egui::ScrollArea::horizontal().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    // (label, extended, scancode)
                                    for (label, ext, code) in [
                                        ("Esc", false, 0x01u8),
                                        ("Tab", false, 0x0F),
                                        ("Win", true, 0x5B),
                                        (icons::ARROW_LEFT, true, 0x4B),
                                        (icons::ARROW_UP, true, 0x48),
                                        (icons::ARROW_DOWN, true, 0x50),
                                        (icons::ARROW_RIGHT, true, 0x4D),
                                        ("Del", true, 0x53),
                                        ("Home", true, 0x47),
                                        ("End", true, 0x4F),
                                    ] {
                                        if key_cap(ui, &p, label, false).clicked() {
                                            r.session.tap_key(ext, code);
                                        }
                                    }
                                    if key_cap(ui, &p, "Ctrl+Alt+Del", false).clicked() {
                                        r.session.send_ctrl_alt_del();
                                    }
                                });
                            });
                        });
                }
                egui::CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ui, |ui| {
                    r.session.ui(ui);
                    if soft_kb && r.session.focused {
                        let rect = r.session.view_rect;
                        ui.ctx().output_mut(|o| {
                            o.ime = Some(egui::output::IMEOutput {
                                purpose: egui::IMEPurpose::Normal,
                                rect,
                                cursor_rect: egui::Rect::from_min_size(rect.center_bottom() - vec2(0.0, 20.0), vec2(2.0, 16.0)),
                                should_interrupt_composition: false,
                            })
                        });
                    }
                });
            }
        }

        if let Some(t) = copied {
            ui.ctx().copy_text(t);
        }
        if (font - self.db.settings.terminal_font_size).abs() > 0.01 {
            self.db.settings.terminal_font_size = font;
            self.mark_dirty();
        }
        if let Some((id, v)) = set_auto_sudo {
            if let Some(d) = self.db.device_mut(id) {
                d.auto_sudo = v;
            }
            self.mark_dirty();
        }
        self.sticky_ctrl = sticky_ctrl;
        self.sticky_alt = sticky_alt;
        if back {
            self.active = None;
            soft_kb = false;
        }
        if soft_kb != self.soft_kb {
            crate::platform::keyboard(soft_kb);
        }
        self.soft_kb = soft_kb;
    }

    /// Phones: one device as a row you can reach with a thumb.
    pub(super) fn phone_device_row(ui: &mut Ui, p: &Palette, d: &Device, reach: Reach, actions: &mut Vec<Action>) {
        let h = 76.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        let pressed = resp.is_pointer_button_down_on();
        ui.painter().rect(rect, CornerRadius::same(16), if pressed { p.card_hover } else { p.card }, Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
        mark(ui.ctx(), &format!("card:{}", d.display_name()), rect);

        // Device picture with a status dot.
        let badge = egui::Rect::from_min_size(pos2(rect.left() + 14.0, rect.center().y - 22.0), vec2(44.0, 44.0));
        paint_os_badge(ui.painter(), badge, d.os);
        let dot = match reach {
            Reach::Up { .. } => GOOD,
            Reach::Down => BAD,
            Reach::Checking => WARN,
            Reach::Unknown => Color32::GRAY,
        };
        ui.painter().circle(badge.right_bottom() - vec2(3.0, 3.0), 6.5, dot, Stroke::new(2.5, p.card));

        // Buttons on the right: the main way in, then the other, then the menu.
        let mut ways: Vec<(&str, Action)> = Vec::new();
        let rdp_first = d.rdp_enabled && (d.os.prefers_rdp() || !d.ssh_enabled);
        if rdp_first {
            ways.push((icons::DESKTOP, Action::OpenRdp(d.id)));
        }
        if d.ssh_enabled {
            ways.push((icons::TERMINAL, Action::OpenSsh(d.id)));
        }
        if d.rdp_enabled && !rdp_first {
            ways.push((icons::DESKTOP, Action::OpenRdp(d.id)));
        }
        let btn = 44.0;
        let gap = 8.0;
        let menu_w = 34.0;
        let buttons_w = ways.len() as f32 * (btn + gap) + menu_w;
        let mut x = rect.right() - 8.0 - menu_w;
        let menu_rect = egui::Rect::from_min_size(pos2(x, rect.center().y - 22.0), vec2(menu_w, 44.0));
        let mut first_action: Option<Action> = None;
        for (k, (icon, action)) in ways.iter().enumerate().rev() {
            x -= btn + gap;
            let r = egui::Rect::from_min_size(pos2(x + gap / 2.0, rect.center().y - btn / 2.0), vec2(btn, btn));
            let main = k == 0;
            let b = ui.interact(r, resp.id.with(("way", k)), Sense::click());
            let fill = if main { ACCENT } else { p.field };
            let fill = if b.is_pointer_button_down_on() { fill.gamma_multiply(0.8) } else { fill };
            ui.painter().rect(r, CornerRadius::same(14), fill, if main { Stroke::NONE } else { Stroke::new(1.0, p.line) }, egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(21.0), if main { Color32::WHITE } else { p.text });
            let label = if matches!(action, Action::OpenRdp(_)) { "desktop" } else { "terminal" };
            mark(ui.ctx(), &format!("card:{}:{label}", d.display_name()), r);
            if b.clicked() {
                actions.push(action.clone());
            }
            if main {
                first_action = Some(action.clone());
            }
        }
        let menu = ui.interact(menu_rect, resp.id.with("menu"), Sense::click());
        if menu.is_pointer_button_down_on() {
            ui.painter().rect_filled(menu_rect, CornerRadius::same(10), p.card_hover);
        }
        ui.painter().text(menu_rect.center(), egui::Align2::CENTER_CENTER, icons::MORE, egui::FontId::proportional(20.0), p.sub);
        egui::Popup::menu(&menu).show(|ui| {
            ui.set_min_width(220.0);
            device_menu(ui, d, actions)
        });

        // Name and status line.
        let text_left = badge.right() + 14.0;
        let text_w = (x - text_left - 4.0).max(40.0).min(rect.width() - buttons_w - 80.0).max(40.0);
        let name = ui.painter().layout(d.display_name().to_string(), theme::semi(16.5), p.text, f32::INFINITY);
        let name = fit_galley(ui, name, &d.display_name(), theme::semi(16.5), p.text, text_w - if d.favorite { 20.0 } else { 0.0 });
        let name_w = name.size().x;
        ui.painter().galley(pos2(text_left, rect.center().y - 21.0), name, p.text);
        if d.favorite {
            ui.painter().text(pos2(text_left + name_w + 6.0, rect.center().y - 11.0), egui::Align2::LEFT_CENTER, icons::STAR, egui::FontId::proportional(13.0), WARN);
        }
        let state = match reach {
            Reach::Up { ms } => format!("Online · {ms} ms"),
            Reach::Down => "Offline".to_string(),
            Reach::Checking => "Checking…".to_string(),
            Reach::Unknown => d.os.label().to_string(),
        };
        let addr = match crate::relay::clean_id(&d.relay_id) {
            Some(id) if d.dial_address().is_empty() => format!("ID {}", crate::relay::format_id(&id)),
            _ => d.dial_address(),
        };
        let sub = format!("{state}  ·  {addr}");
        let g = ui.painter().layout_no_wrap(sub.clone(), egui::FontId::proportional(13.0), p.sub);
        let g = fit_galley(ui, g, &sub, egui::FontId::proportional(13.0), p.sub, text_w);
        ui.painter().galley(pos2(text_left, rect.center().y + 4.0), g, p.sub);

        // Tap the row: the main way in. Hold: the menu.
        if resp.clicked() {
            match first_action {
                Some(a) => actions.push(a),
                None => actions.push(Action::Edit(d.id)),
            }
        }
        resp.context_menu(|ui| device_menu(ui, d, actions));
    }

    /// Phones: the round "+" button over the bottom right of the device list.
    pub(super) fn phone_fab(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let area = ui.max_rect();
        let size = 58.0;
        let pos = area.right_bottom() - vec2(size + 6.0, size + 8.0);
        let r = egui::Rect::from_min_size(pos, vec2(size, size));
        let resp = ui.interact(r, ui.id().with("fab"), Sense::click());
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, ui.id().with("fab-layer")));
        painter.add(egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) }.as_shape(r, CornerRadius::same(20)));
        let fill = if resp.is_pointer_button_down_on() { ACCENT.gamma_multiply(0.85) } else { ACCENT };
        painter.rect_filled(r, CornerRadius::same(20), fill);
        painter.text(r.center(), egui::Align2::CENTER_CENTER, icons::PLUS, egui::FontId::proportional(26.0), Color32::WHITE);
        mark(ui.ctx(), "btn:new-device", r);
        if resp.clicked() {
            let mut d = Device::default();
            if let View::Group(g) = &self.view {
                d.group = g.clone();
            }
            actions.push(Action::NewDevice(Some(d)));
        }
    }
}

/// A tab's name, what kind of session it is, and its status colour.
fn tab_summary(t: &Tab) -> (String, &'static str, Color32) {
    let (kind, c) = match &t.kind {
        TabKind::Ssh(s) => (
            "Terminal",
            match s.status {
                SshStatus::Connected(_) => GOOD,
                SshStatus::Connecting(_) => WARN,
                SshStatus::Closed(_) => BAD,
            },
        ),
        TabKind::Files(f) => (
            "Files",
            match f.status {
                SshStatus::Connected(_) => GOOD,
                SshStatus::Connecting(_) => WARN,
                SshStatus::Closed(_) => BAD,
            },
        ),
        TabKind::Rdp(r) => (
            "Desktop",
            match r.session.state {
                RdpState::Connected => GOOD,
                RdpState::Connecting(_) | RdpState::Reconnecting(..) => WARN,
                _ => BAD,
            },
        ),
    };
    (t.title.clone(), kind, c)
}

/// Shortens text with "…" until it fits.
fn fit_galley(ui: &Ui, g: Arc<egui::Galley>, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> Arc<egui::Galley> {
    if g.size().x <= max_w {
        return g;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let t: String = chars[..n].iter().collect::<String>() + "…";
        let g = ui.painter().layout_no_wrap(t, font.clone(), color);
        if g.size().x <= max_w {
            return g;
        }
    }
    ui.painter().layout_no_wrap("…".into(), font, color)
}

/// A full-width button, 52 points tall.
pub(super) fn big_button(ui: &mut Ui, text: &str, main: bool) -> egui::Response {
    let p = theme::palette(ui.visuals().dark_mode);
    let mut b = egui::Button::new(RichText::new(text).font(theme::semi(16.0)).color(if main { Color32::WHITE } else { p.text }))
        .corner_radius(CornerRadius::same(16))
        .min_size(vec2(ui.available_width(), 52.0));
    b = if main { b.fill(ACCENT) } else { b.fill(p.field).stroke(Stroke::new(1.0, p.line)) };
    ui.add(b)
}

/// A square 44-point button with one icon; `on` shows it highlighted.
fn icon_button(ui: &mut Ui, icon: &str, on: bool) -> egui::Response {
    let p = theme::palette(ui.visuals().dark_mode);
    let (r, resp) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
    if on {
        ui.painter().rect_filled(r, CornerRadius::same(12), ACCENT.gamma_multiply(0.22));
    } else if resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(r, CornerRadius::same(12), p.card_hover);
    }
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(22.0), if on { ACCENT } else { p.text });
    resp
}

/// One key of the extra keys row.
fn key_cap(ui: &mut Ui, p: &Palette, label: &str, on: bool) -> egui::Response {
    let font = if label.chars().count() == 1 { egui::FontId::proportional(18.0) } else { theme::semi(14.0) };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, if on { Color32::WHITE } else { p.text });
    let w = (g.size().x + 26.0).max(46.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 42.0), Sense::click());
    let fill = if on {
        ACCENT
    } else if resp.is_pointer_button_down_on() {
        p.card_hover
    } else {
        p.field
    };
    ui.painter().rect(r, CornerRadius::same(10), fill, Stroke::new(1.0, if on { ACCENT } else { p.line }), egui::StrokeKind::Inside);
    let color = if on { Color32::WHITE } else { p.text };
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    resp
}

/// What a device's menu offers (the "…" button, or a long press on phones).
pub(super) fn device_menu(ui: &mut Ui, d: &Device, actions: &mut Vec<Action>) {
    if ui.button(format!("{}  Edit", icons::PENCIL)).clicked() {
        actions.push(Action::Edit(d.id));
        ui.close();
    }
    if ui.button(format!("{}  {}", icons::STAR, if d.favorite { "Remove from favorites" } else { "Add to favorites" })).clicked() {
        actions.push(Action::ToggleFavorite(d.id));
        ui.close();
    }
    if d.ssh_enabled && ui.button(format!("{}  Browse files", icons::FOLDER)).clicked() {
        actions.push(Action::OpenFiles(d.id));
        ui.close();
    }
    if d.ssh_enabled && ui.button(format!("{}  Port forwarding", icons::PLUGS)).clicked() {
        actions.push(Action::AddTunnel(d.id));
        ui.close();
    }
    if ui.button(format!("{}  Duplicate", icons::STACK)).clicked() {
        actions.push(Action::Duplicate(d.id));
        ui.close();
    }
    if ui.button(format!("{}  Copy address", icons::COPY)).clicked() {
        actions.push(Action::Copy(d.dial_address()));
        ui.close();
    }
    if !d.username.is_empty() && ui.button(format!("{}  Copy ssh command", icons::TERMINAL)).clicked() {
        let port = if d.ssh_port == 22 { String::new() } else { format!(" -p {}", d.ssh_port) };
        actions.push(Action::Copy(format!("ssh {}@{}{port}", d.username, d.dial_address())));
        ui.close();
    }
    if (!d.thumb.is_empty() || !d.preview.is_empty()) && ui.button(format!("{}  Clear preview", icons::TRASH)).clicked() {
        actions.push(Action::ClearPreview(d.id));
        ui.close();
    }
    ui.separator();
    if ui.button(RichText::new(format!("{}  Delete", icons::TRASH)).color(BAD)).clicked() {
        actions.push(Action::Delete(d.id));
        ui.close();
    }
}
