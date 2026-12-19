//! The About page (the story, who made it, credits) and the animated first-run tour.

use super::*;

pub(super) const LINKEDIN: &str = "https://www.linkedin.com/in/skillaaditya/";
pub(super) const GITHUB: &str = "https://github.com/Aaditya-Shah";

/// One page of the tour.
struct Step {
    title: &'static str,
    body: &'static str,
}

const STEPS: [Step; 6] = [
    Step {
        title: "Welcome to RemoteRust",
        body: "Every PC, server, Raspberry Pi and phone you own, one click away. Remote desktop, SSH, files and tunnels in one fast app written in Rust.",
    },
    Step {
        title: "Add your devices once",
        body: "Press New device, or bring in every machine from Tailscale in one click. Passwords, sudo and root passwords stay in an encrypted vault on this PC.",
    },
    Step {
        title: "Click to connect",
        body: "Terminal opens SSH, Desktop opens remote desktop, each in its own tab. Cards show a picture of the last session, whether the device answers, and how fast.",
    },
    Step {
        title: "sudo, handled",
        body: "Turn on auto sudo for a device and RemoteRust types the saved password when a command asks for it. If the password is wrong it stops and lets you type.",
    },
    Step {
        title: "Files and tunnels",
        body: "Drag files onto the window to upload, double-click to download. Port forwarding opens a device's web page or database as if it ran on this PC.",
    },
    Step {
        title: "Share this PC",
        body: "Let a phone or another computer use this PC with the standard Remote Desktop apps. You approve each connection, see who's on, chat, and disconnect in one click.",
    },
];

pub(super) struct Tour {
    pub step: usize,
    /// When the current step started, for its animation.
    pub since: f64,
}

impl RemoteRust {
    pub(super) fn ui_about(&mut self, ui: &mut Ui) {
        let p = self.pal();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Header
            ui.horizontal(|ui| {
                if let Some(l) = &self.logo {
                    ui.add(egui::Image::new(l).fit_to_exact_size(vec2(84.0, 84.0)).corner_radius(CornerRadius::same(18)));
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new("RemoteRust").font(theme::semi(28.0)));
                    ui.label(RichText::new(format!("Version {} · written in Rust · free", env!("CARGO_PKG_VERSION"))).color(p.sub));
                    ui.add_space(4.0);
                    let phone = phone_layout(ui.ctx());
                    if phone && primary_button(ui, &format!("{}  Show the welcome", icons::SPARKLE)).clicked() {
                        self.phone_welcome = true;
                    }
                    // The demo and tour are made for a big screen.
                    if !phone { ui.horizontal(|ui| {
                        if primary_button(ui, &format!("{}  Watch the demo", icons::PLAY)).clicked() {
                            if self.share.is_some() {
                                self.toast("Stop sharing first, then watch the demo", WARN);
                            } else {
                                self.start_showcase(ui.ctx());
                            }
                        }
                        if soft_button(ui, &format!("{}  Show the tour", icons::SPARKLE)).clicked() {
                            self.tour = Some(Tour { step: 0, since: ui.input(|i| i.time) });
                        }
                    }); }
                });
            });
            ui.add_space(16.0);
            let mut cols = Columns::new(ui, 0.56);
            {
            let ui = &mut cols.left;
            card_frame(&p).inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "The story");
                let para = |ui: &mut Ui, t: &str| {
                    ui.label(RichText::new(t).size(14.0).color(p.text));
                    ui.add_space(6.0);
                };
                para(
                    ui,
                    "RemoteRust started with a remote desktop that didn't work. I was connecting from Windows to my Linux server over Tailscale, and the app I used looked cheap, kept getting stuck, and didn't have the features I needed.",
                );
                para(
                    ui,
                    "So I set out to build the one I wanted: a single app where every device I own is a card I can click, whether it's a Windows PC, a Linux server, a Raspberry Pi or my phone. SSH and remote desktop open in tabs. Files, port forwarding and SSH keys are a click away. Passwords live in an encrypted vault, and sudo gets typed for me when I ask for it.",
                );
                para(
                    ui,
                    "Then it grew: this PC can now be shared with any standard Remote Desktop app, with an approval prompt, a clear sign while someone is connected, and a chat box. It's written in Rust so it starts fast and stays light.",
                );
                para(ui, "Every feature is free. There's no account, no subscription and no tracking.");
            });
            ui.add_space(14.0);

            card_frame(&p).inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "Made by");
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 24.0, ACCENT2.gamma_multiply(0.35));
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "AS", theme::semi(17.0), p.text);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Aaditya Shah").font(theme::semi(16.0)));
                        ui.label(RichText::new("Creator of RemoteRust").color(p.sub));
                    });
                    if !phone_layout(ui.ctx()) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if soft_button(ui, &format!("{}  GitHub", icons::CODE)).on_hover_text(GITHUB).clicked() {
                                super::open_browser(GITHUB);
                            }
                            if soft_button(ui, &format!("{}  LinkedIn", icons::USER)).on_hover_text(LINKEDIN).clicked() {
                                super::open_browser(LINKEDIN);
                            }
                        });
                    }
                });
                if phone_layout(ui.ctx()) {
                    // Phones: the buttons on their own line, under the name.
                    ui.horizontal(|ui| {
                        if soft_button(ui, &format!("{}  LinkedIn", icons::USER)).clicked() {
                            super::open_browser(LINKEDIN);
                        }
                        if soft_button(ui, &format!("{}  GitHub", icons::CODE)).clicked() {
                            super::open_browser(GITHUB);
                        }
                    });
                }
            });
            }
            {
            let ui = cols.right();
            card_frame(&p).inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "What's inside");
                let items = [
                    (icons::DESKTOP, "Remote desktop", "Windows and Linux (xrdp), full screen, clipboard, system keys"),
                    (icons::TERMINAL, "SSH terminal", "Tabs, colours, auto sudo, snippets, type in all"),
                    (icons::FOLDER, "Files", "Browse, upload, download and drag and drop over SFTP"),
                    (icons::PLUGS, "Port forwarding", "Local tunnels and a SOCKS proxy through any device"),
                    (icons::KEY, "SSH keys", "Make a key and put it on a device in one click"),
                    (icons::SHARE, "Share this PC", "Standard RDP server with approval, sign and chat"),
                    (icons::GLOBE, "Tailscale", "Import your tailnet, see direct or relayed links"),
                    (icons::WIFI, "Connect by ID", "Same Wi-Fi or hotspot with no setup, or any network through your relay"),
                    (icons::KEYBOARD, "Keyboard & mouse", "One keyboard and mouse for two PCs, like Barrier, with shared copy and paste"),
                    (icons::SHIELD, "Vault", "XChaCha20-Poly1305 with Argon2id and Windows sign-in"),
                ];
                for (icon, title, sub) in items.iter() {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                        ui.painter().rect_filled(r, CornerRadius::same(9), ACCENT.gamma_multiply(0.14));
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(17.0), ACCENT);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(*title).font(theme::semi(13.5)));
                            ui.add(egui::Label::new(RichText::new(*sub).size(12.0).color(p.sub)).wrap());
                        });
                    });
                    ui.add_space(6.0);
                }
            });
            ui.add_space(14.0);

            card_frame(&p).inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                section_label(ui, &p, "Credits");
                ui.label(
                    RichText::new("Remote desktop and hosting by IronRDP, SSH by russh, interface by egui. Fonts: Inter and JetBrains Mono (SIL Open Font License), icons: Phosphor (MIT). Licence texts are in the licenses folder next to the app.")
                        .color(p.sub)
                        .size(12.5),
                );
                ui.label(RichText::new(format!("Data folder: {}", self.data_dir.display())).color(p.faint).size(11.5));
            });
            }
            cols.finish(ui);
            ui.add_space(20.0);
        });
    }

    /// The tour, drawn over everything. Shown once on first launch and from About.
    pub(super) fn ui_tour(&mut self, ctx: &egui::Context) {
        let Some(tour) = &mut self.tour else { return };
        let p = theme::palette(self.db.settings.theme == ThemeChoice::Dark);
        let now = ctx.input(|i| i.time);
        let t = (now - tour.since) as f32;
        let step = tour.step.min(STEPS.len() - 1);
        let mut next = false;
        let mut back = false;
        let mut close = false;
        ctx.request_repaint();
        let modal = egui::Modal::new(egui::Id::new("tour"))
            .backdrop_color(Color32::from_black_alpha(if p.dark { 185 } else { 120 }))
            .frame(Frame::new().fill(p.card).corner_radius(CornerRadius::same(22)).inner_margin(Margin::same(0)).stroke(Stroke::new(1.0, p.line)))
            .show(ctx, |ui| {
                ui.set_width(fit_width(ui, 680.0));
                // Illustration
                let (rect, _) = ui.allocate_exact_size(vec2(680.0, 300.0), Sense::hover());
                let painter = ui.painter_at(rect);
                paint_scene(&painter, rect, step, t, &p, self.logo.as_ref());
                // Text
                Frame::new().inner_margin(Margin { left: 28, right: 28, top: 18, bottom: 22 }).show(ui, |ui| {
                    // Slide the text in.
                    let k = ease((t / 0.45).clamp(0.0, 1.0));
                    ui.add_space((1.0 - k) * 8.0);
                    ui.label(RichText::new(STEPS[step].title).font(theme::semi(22.0)).color(p.text.gamma_multiply(0.4 + 0.6 * k)));
                    ui.add_space(6.0);
                    ui.label(RichText::new(STEPS[step].body).size(14.5).color(p.sub));
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        // Progress dots
                        for i in 0..STEPS.len() {
                            let (r, resp) = ui.allocate_exact_size(vec2(if i == step { 22.0 } else { 8.0 }, 8.0), Sense::click());
                            ui.painter().rect_filled(r, CornerRadius::same(4), if i == step { ACCENT } else { p.line });
                            if resp.clicked() && i != step {
                                self.tour_jump = Some(i);
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let last = step + 1 == STEPS.len();
                            if primary_button(ui, if last { "Start using RemoteRust" } else { "Next" }).clicked() {
                                if last {
                                    close = true;
                                } else {
                                    next = true;
                                }
                            }
                            if step > 0 && soft_button(ui, "Back").clicked() {
                                back = true;
                            }
                            if !last && ui.add(egui::Button::new(RichText::new("Skip").color(p.faint)).frame(false)).clicked() {
                                close = true;
                            }
                        });
                    });
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            next = step + 1 < STEPS.len();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            back = step > 0;
        }
        if modal.should_close() {
            close = true;
        }
        let jump = self.tour_jump.take();
        if close {
            self.tour = None;
            if !self.db.settings.tour_done {
                self.db.settings.tour_done = true;
                self.mark_dirty();
            }
            return;
        }
        if let Some(tour) = &mut self.tour {
            let to = if let Some(j) = jump {
                Some(j)
            } else if next {
                Some(step + 1)
            } else if back {
                Some(step.saturating_sub(1))
            } else {
                None
            };
            if let Some(to) = to {
                tour.step = to.min(STEPS.len() - 1);
                tour.since = now;
            }
        }
    }
}

fn ease(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}

fn lerp_c(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Draw the animated picture for one tour step. `t` is seconds since the step began.
fn paint_scene(painter: &egui::Painter, rect: egui::Rect, step: usize, t: f32, p: &Palette, logo: Option<&egui::TextureHandle>) {
    // Backdrop: a slow, soft gradient.
    let c1 = Color32::from_rgb(0x2A, 0x1B, 0x6E);
    let c2 = Color32::from_rgb(0x0D, 0x0A, 0x22);
    let wob = (t * 0.6).sin() * 0.5 + 0.5;
    let tl = lerp_c(c1, Color32::from_rgb(0x3A, 0x22, 0x8A), wob * 0.5);
    let tr = lerp_c(c1, c2, 0.5);
    let br = lerp_c(c2, Color32::from_rgb(0x5A, 0x22, 0x20), 0.35 + 0.15 * wob);
    let bl = c2;
    painter.add(rounded_gradient(rect, 22.0, [tl, tr, br, bl]));
    // Drifting dots
    for i in 0..18 {
        let fi = i as f32;
        let x = rect.left() + ((fi * 97.0 + t * (6.0 + fi)) % rect.width());
        let y = rect.top() + ((fi * 53.0) % rect.height());
        painter.circle_filled(pos2(x, y), 1.4 + (fi % 3.0) * 0.5, Color32::from_white_alpha(18 + (i % 4) as u8 * 10));
    }
    let c = rect.center();
    let ink = Color32::from_rgb(0xF4, 0xF1, 0xFF);
    let faint = Color32::from_white_alpha(70);
    let card_bg = Color32::from_rgb(0x22, 0x1C, 0x46);
    let pop = |d: f32| ease(((t - d) / 0.5).clamp(0.0, 1.0));
    match step {
        0 => {
            // Logo with a breathing glow and orbiting device dots.
            let glow = 0.5 + 0.5 * (t * 2.2).sin();
            for k in 0..3 {
                painter.circle_filled(c, 70.0 + k as f32 * 18.0 + glow * 6.0, Color32::from_rgba_unmultiplied(0xFF, 0x6A, 0x2B, (26 - k * 8) as u8));
            }
            let s = 120.0 * (0.85 + 0.15 * pop(0.0));
            if let Some(l) = logo {
                painter.image(l.id(), egui::Rect::from_center_size(c, vec2(s, s)), egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            let glyphs = [icons::WINDOWS, icons::LINUX, icons::ANDROID, icons::SERVER, icons::APPLE];
            for (k, g) in glyphs.iter().enumerate() {
                let a = t * 0.7 + k as f32 * std::f32::consts::TAU / glyphs.len() as f32;
                let pos = c + vec2(a.cos() * 190.0, a.sin() * 105.0);
                painter.circle_filled(pos, 22.0, card_bg);
                painter.circle_stroke(pos, 22.0, Stroke::new(1.0, faint));
                painter.text(pos, egui::Align2::CENTER_CENTER, *g, egui::FontId::proportional(18.0), ink);
            }
        }
        1 => {
            // Cards dropping into a grid, one after another, plus a Tailscale import pill.
            let names = ["studio-win11", "home-server", "ubuntu-dev", "pixel-8"];
            let osg = [icons::WINDOWS, icons::LINUX, icons::LINUX, icons::ANDROID];
            for k in 0..4 {
                let k_t = pop(0.25 + k as f32 * 0.3);
                let col = (k % 2) as f32;
                let row = (k / 2) as f32;
                let target = pos2(c.x - 170.0 + col * 180.0, rect.top() + 60.0 + row * 100.0);
                let r = egui::Rect::from_min_size(target + vec2(0.0, (1.0 - k_t) * -30.0), vec2(160.0, 80.0));
                let a = (k_t * 255.0) as u8;
                painter.rect_filled(r, CornerRadius::same(12), Color32::from_rgba_unmultiplied(card_bg.r(), card_bg.g(), card_bg.b(), a));
                painter.rect_stroke(r, CornerRadius::same(12), Stroke::new(1.0, Color32::from_white_alpha(a / 5)), egui::StrokeKind::Inside);
                painter.text(r.min + vec2(14.0, 16.0), egui::Align2::LEFT_TOP, osg[k], egui::FontId::proportional(18.0), Color32::from_white_alpha(a));
                painter.text(r.min + vec2(40.0, 18.0), egui::Align2::LEFT_TOP, names[k], egui::FontId::proportional(12.0), Color32::from_white_alpha(a));
                painter.circle_filled(r.min + vec2(18.0, 58.0), 3.5, Color32::from_rgba_unmultiplied(0x5B, 0xE0, 0x8F, a));
                painter.text(r.min + vec2(28.0, 58.0), egui::Align2::LEFT_CENTER, "Online", egui::FontId::proportional(11.0), Color32::from_white_alpha(a / 2 + 40));
            }
            let pill_r = egui::Rect::from_center_size(pos2(c.x + 230.0, rect.top() + 110.0), vec2(150.0, 36.0));
            let pulse = 0.5 + 0.5 * (t * 3.0).sin();
            painter.rect_filled(pill_r.expand(pulse * 4.0), CornerRadius::same(22), Color32::from_rgba_unmultiplied(0xFF, 0x6A, 0x2B, 40));
            painter.rect_filled(pill_r, CornerRadius::same(18), ACCENT);
            painter.text(pill_r.center(), egui::Align2::CENTER_CENTER, format!("{}  From Tailscale", icons::GLOBE), egui::FontId::proportional(13.0), Color32::WHITE);
            let lock = egui::Rect::from_center_size(pos2(c.x + 230.0, rect.top() + 190.0), vec2(150.0, 36.0));
            painter.rect_filled(lock, CornerRadius::same(18), card_bg);
            painter.text(lock.center(), egui::Align2::CENTER_CENTER, format!("{}  Encrypted vault", icons::LOCK), egui::FontId::proportional(13.0), ink);
        }
        2 => {
            // A card, a click, then a terminal tab typing.
            let card = egui::Rect::from_min_size(pos2(rect.left() + 50.0, c.y - 70.0), vec2(200.0, 140.0));
            painter.rect_filled(card, CornerRadius::same(14), card_bg);
            painter.rect_filled(egui::Rect::from_min_size(card.min + vec2(8.0, 8.0), vec2(184.0, 70.0)), CornerRadius::same(9), Color32::from_rgb(0x3A, 0x1E, 0x10));
            painter.text(card.min + vec2(14.0, 88.0), egui::Align2::LEFT_TOP, "home-server", egui::FontId::proportional(13.0), ink);
            let btn = egui::Rect::from_min_size(card.min + vec2(14.0, 108.0), vec2(80.0, 24.0));
            let press = ((t - 0.7) / 0.25).clamp(0.0, 1.0);
            let pressed = press > 0.0 && press < 1.0;
            painter.rect_filled(if pressed { btn.shrink(1.5) } else { btn }, CornerRadius::same(7), ACCENT);
            painter.text(btn.center(), egui::Align2::CENTER_CENTER, "Terminal", egui::FontId::proportional(11.5), Color32::WHITE);
            // Pointer moving to the button.
            let m = ease((t / 0.7).clamp(0.0, 1.0));
            let ptr = pos2(card.right() + 60.0, card.top() - 10.0) + (btn.center() - pos2(card.right() + 60.0, card.top() - 10.0)) * m;
            let arrow = vec![ptr, ptr + vec2(0.0, 16.0), ptr + vec2(4.5, 12.0), ptr + vec2(11.0, 12.0)];
            painter.add(egui::Shape::convex_polygon(arrow, Color32::WHITE, Stroke::new(1.0, Color32::BLACK)));
            // Terminal window
            let k = pop(1.0);
            let term = egui::Rect::from_min_size(pos2(rect.left() + 300.0 + (1.0 - k) * 30.0, rect.top() + 40.0), vec2(330.0, 220.0));
            let a = (k * 255.0) as u8;
            painter.rect_filled(term, CornerRadius::same(12), Color32::from_rgba_unmultiplied(0x0E, 0x10, 0x14, a));
            painter.rect_filled(egui::Rect::from_min_size(term.min, vec2(term.width(), 26.0)), CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 }, Color32::from_rgba_unmultiplied(0x22, 0x24, 0x2A, a));
            for (j, col) in [Color32::from_rgb(0xFF, 0x6A, 0x6A), Color32::from_rgb(0xFF, 0xC2, 0x4A), Color32::from_rgb(0x5B, 0xE0, 0x8F)].iter().enumerate() {
                painter.circle_filled(term.min + vec2(16.0 + j as f32 * 14.0, 13.0), 4.0, col.gamma_multiply(k));
            }
            let lines = ["admin@home-server:~$ uptime", " up 12 days, load average: 0.18", "admin@home-server:~$ df -h /", "/dev/sda2  117G   38G   74G  34% /", "admin@home-server:~$ _"];
            typewriter(painter, term.min + vec2(12.0, 38.0), &lines, t - 1.3, Color32::from_rgb(0x8E, 0xE3, 0xA5).gamma_multiply(k));
        }
        3 => {
            // sudo prompt filled by itself.
            let term = egui::Rect::from_center_size(c, vec2(470.0, 200.0));
            painter.rect_filled(term, CornerRadius::same(14), Color32::from_rgb(0x0E, 0x10, 0x14));
            let mono = egui::FontId::monospace(14.0);
            let green = Color32::from_rgb(0x8E, 0xE3, 0xA5);
            typewriter(painter, term.min + vec2(18.0, 22.0), &["admin@server:~$ sudo apt upgrade"], t, green);
            let mut prompt_end = term.min.x + 18.0;
            if t > 1.4 {
                let r = painter.text(term.min + vec2(18.0, 52.0), egui::Align2::LEFT_TOP, "[sudo] password for admin:", mono.clone(), Color32::from_gray(210));
                prompt_end = r.right();
            }
            if t > 2.0 {
                let n = (((t - 2.0) / 0.08) as usize).min(10);
                painter.text(pos2(prompt_end + 9.0, term.min.y + 52.0), egui::Align2::LEFT_TOP, "•".repeat(n), mono.clone(), ACCENT);
            }
            if t > 3.0 {
                let k = pop(3.0);
                let badge = egui::Rect::from_min_size(pos2(term.right() - 190.0, term.top() - 18.0 + (1.0 - k) * 10.0), vec2(176.0, 34.0));
                painter.rect_filled(badge, CornerRadius::same(17), ACCENT.gamma_multiply(k));
                painter.text(badge.center(), egui::Align2::CENTER_CENTER, format!("{}  Typed by auto sudo", icons::BOLT), egui::FontId::proportional(12.5), Color32::WHITE.gamma_multiply(k));
                painter.text(term.min + vec2(18.0, 84.0), egui::Align2::LEFT_TOP, "Reading package lists... Done", mono.clone(), Color32::from_gray(200).gamma_multiply(k));
                painter.text(term.min + vec2(18.0, 106.0), egui::Align2::LEFT_TOP, "0 upgraded, 0 newly installed.", mono, Color32::from_gray(200).gamma_multiply(k));
            }
        }
        4 => {
            // Files flying from this PC to a server, and a tunnel line.
            let pc = egui::Rect::from_center_size(pos2(rect.left() + 130.0, c.y), vec2(150.0, 110.0));
            let srv = egui::Rect::from_center_size(pos2(rect.right() - 130.0, c.y), vec2(150.0, 110.0));
            for (r, label, g) in [(pc, "This PC", icons::DESKTOP), (srv, "home-server", icons::SERVER)] {
                painter.rect_filled(r, CornerRadius::same(16), card_bg);
                painter.text(r.center() - vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, g, egui::FontId::proportional(34.0), ink);
                painter.text(r.center() + vec2(0.0, 30.0), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(12.0), Color32::from_gray(200));
            }
            for k in 0..4 {
                let ph = ((t * 0.6 + k as f32 * 0.25) % 1.0).clamp(0.0, 1.0);
                let x = pc.right() + (srv.left() - pc.right()) * ease(ph);
                let y = c.y - 30.0 - (ph * std::f32::consts::PI).sin() * 40.0;
                let a = ((1.0 - (ph - 0.5).abs() * 2.0) * 255.0) as u8;
                painter.text(pos2(x, y), egui::Align2::CENTER_CENTER, icons::FILE, egui::FontId::proportional(20.0), Color32::from_rgba_unmultiplied(0xFF, 0xB0, 0x4A, a));
            }
            // Tunnel
            let y = c.y + 40.0;
            painter.line_segment([pos2(pc.right(), y), pos2(srv.left(), y)], Stroke::new(2.0, faint));
            for k in 0..6 {
                let ph = (t * 0.8 + k as f32 / 6.0) % 1.0;
                let x = srv.left() + (pc.right() - srv.left()) * ph;
                painter.circle_filled(pos2(x, y), 3.0, Color32::from_rgb(0x8C, 0x6B, 0xFF));
            }
            let tag = egui::Rect::from_center_size(pos2(c.x, y + 26.0), vec2(190.0, 26.0));
            painter.rect_filled(tag, CornerRadius::same(13), Color32::from_black_alpha(120));
            painter.text(tag.center(), egui::Align2::CENTER_CENTER, "localhost:8123 → Home Assistant", egui::FontId::proportional(11.5), ink);
        }
        _ => {
            // A phone connecting to this PC, an approval, then a live sign.
            let pc = egui::Rect::from_center_size(pos2(c.x + 120.0, c.y), vec2(250.0, 160.0));
            painter.rect_filled(pc, CornerRadius::same(14), card_bg);
            painter.rect_filled(pc.shrink(10.0), CornerRadius::same(8), Color32::from_rgb(0x1E, 0x5B, 0xC6));
            let phone = egui::Rect::from_center_size(pos2(rect.left() + 120.0, c.y), vec2(70.0, 130.0));
            painter.rect_filled(phone, CornerRadius::same(14), card_bg);
            painter.rect_filled(phone.shrink(6.0), CornerRadius::same(9), Color32::from_rgb(0x2E, 0x9E, 0x5B));
            let connected = t > 2.6;
            for k in 0..5 {
                let ph = (t * 1.2 + k as f32 / 5.0) % 1.0;
                let x = phone.right() + (pc.left() - phone.right()) * ph;
                painter.circle_filled(pos2(x, c.y), 3.0, if connected { Color32::from_rgb(0x5B, 0xE0, 0x8F) } else { faint });
            }
            if t > 0.8 && t < 2.6 {
                let k = pop(0.8);
                let dlg = egui::Rect::from_center_size(pc.center(), vec2(200.0 * (0.9 + 0.1 * k), 96.0));
                painter.rect_filled(dlg, CornerRadius::same(12), p.card.gamma_multiply(k.max(0.2)));
                painter.text(dlg.min + vec2(14.0, 14.0), egui::Align2::LEFT_TOP, "Someone wants to connect", egui::FontId::proportional(12.5), ink);
                let allow = egui::Rect::from_min_size(dlg.min + vec2(14.0, 58.0), vec2(80.0, 26.0));
                let hot = t > 2.1;
                painter.rect_filled(if hot { allow.shrink(1.5) } else { allow }, CornerRadius::same(7), ACCENT);
                painter.text(allow.center(), egui::Align2::CENTER_CENTER, "Allow", egui::FontId::proportional(12.0), Color32::WHITE);
                let deny = egui::Rect::from_min_size(dlg.min + vec2(104.0, 58.0), vec2(80.0, 26.0));
                painter.rect_filled(deny, CornerRadius::same(7), Color32::from_white_alpha(25));
                painter.text(deny.center(), egui::Align2::CENTER_CENTER, "Deny", egui::FontId::proportional(12.0), ink);
            }
            if connected {
                let k = pop(2.6);
                let sign = egui::Rect::from_center_size(pos2(c.x, rect.top() + 30.0 + (1.0 - k) * -20.0), vec2(300.0, 34.0));
                painter.rect_filled(sign, CornerRadius::same(17), p.card);
                painter.circle_filled(sign.left_center() + vec2(18.0, 0.0), 5.0 + (t * 4.0).sin().abs() * 1.5, Color32::from_rgb(0xFF, 0x4D, 0x4D));
                painter.text(sign.left_center() + vec2(32.0, 0.0), egui::Align2::LEFT_CENTER, "pixel-8 is connected", egui::FontId::proportional(12.5), p.text);
                let d = egui::Rect::from_min_size(sign.right_center() + vec2(-92.0, -12.0), vec2(84.0, 24.0));
                painter.rect_filled(d, CornerRadius::same(7), Color32::from_rgb(0xE5, 0x48, 0x4D));
                painter.text(d.center(), egui::Align2::CENTER_CENTER, "Disconnect", egui::FontId::proportional(11.5), Color32::WHITE);
            }
        }
    }
}

/// A rectangle with rounded top corners, filled with a four-corner gradient
/// (top-left, top-right, bottom-right, bottom-left).
fn rounded_gradient(rect: egui::Rect, radius: f32, c: [Color32; 4]) -> egui::Shape {
    let color_at = |p: egui::Pos2| {
        let u = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let v = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        lerp_c(lerp_c(c[0], c[1], u), lerp_c(c[3], c[2], u), v)
    };
    let mut pts = Vec::new();
    let arc = |pts: &mut Vec<egui::Pos2>, center: egui::Pos2, a0: f32, a1: f32| {
        for i in 0..=10 {
            let a = a0 + (a1 - a0) * i as f32 / 10.0;
            pts.push(center + vec2(a.cos(), a.sin()) * radius);
        }
    };
    use std::f32::consts::PI;
    arc(&mut pts, rect.left_top() + vec2(radius, radius), PI, 1.5 * PI);
    arc(&mut pts, rect.right_top() + vec2(-radius, radius), 1.5 * PI, 2.0 * PI);
    pts.push(rect.right_bottom());
    pts.push(rect.left_bottom());
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center()));
    for p in &pts {
        mesh.colored_vertex(*p, color_at(*p));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    egui::Shape::mesh(mesh)
}

/// Lines appear one character at a time, starting `t` seconds from now (t may be negative).
fn typewriter(painter: &egui::Painter, at: egui::Pos2, lines: &[&str], t: f32, color: Color32) {
    if t <= 0.0 {
        return;
    }
    let mut budget = (t / 0.035) as usize;
    let font = egui::FontId::monospace(13.0);
    for (k, line) in lines.iter().enumerate() {
        if budget == 0 {
            break;
        }
        let n = line.chars().count().min(budget);
        budget -= n;
        let shown: String = line.chars().take(n).collect();
        painter.text(at + vec2(0.0, k as f32 * 20.0), egui::Align2::LEFT_TOP, shown, font.clone(), if k % 2 == 0 { color } else { Color32::from_gray(200) });
        // Pause a little after each line.
        budget = budget.saturating_sub(8);
    }
}
