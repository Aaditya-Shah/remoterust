//! Terminal view: a vt100 screen drawn with egui, plus keyboard, mouse, selection and scrollback.

use egui::{pos2, vec2, Color32, FontId, Key, Rect, Sense, Stroke, Ui};

use crate::theme;

pub struct Terminal {
    pub parser: vt100::Parser,
    pub cols: u16,
    pub rows: u16,
    /// Selection in screen cells (row, col), inclusive start, exclusive end, as seen at the
    /// current scrollback offset.
    selection: Option<((u16, u16), (u16, u16))>,
    drag_anchor: Option<(u16, u16)>,
    pub title: Option<String>,
    pub has_focus: bool,
    /// Set to give the terminal the keyboard on the next frame (phones: the keyboard button).
    pub want_focus: bool,
    wheel_accum: f32,
}

pub struct TermOutput {
    /// Bytes to send to the remote side.
    pub input: Vec<u8>,
    /// New size in cells when the view size changed.
    pub resized: Option<(u16, u16)>,
    pub copied: Option<String>,
    /// The terminal was tapped or clicked (phones open the keyboard then).
    pub tapped: bool,
    /// Where the terminal is on screen, and where its cursor is (for the on-screen keyboard).
    pub rect: egui::Rect,
    pub cursor: egui::Rect,
}

impl Terminal {
    pub fn new(scrollback: usize) -> Self {
        let rows = std::num::NonZeroU16::new(24).unwrap();
        let cols = std::num::NonZeroU16::new(80).unwrap();
        Self {
            parser: vt100::Parser::new(rows, cols, scrollback),
            cols: 80,
            rows: 24,
            selection: None,
            drag_anchor: None,
            title: None,
            has_focus: false,
            want_focus: false,
            wheel_accum: 0.0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        // New output keeps the view at the bottom unless the person scrolled up on purpose.
        if self.parser.screen().scrollback() == 0 {
            self.selection = self.selection.take();
        }
    }

    pub fn clear_scrollback(&mut self) {
        self.parser.screen_mut().clear_scrollback();
    }

    /// Everything shown on the screen now, as text.
    fn screen_text(&self) -> String {
        let screen = self.parser.screen();
        let mut lines: Vec<String> = (0..self.rows).map(|r| screen.contents_between(r, 0, r, self.cols).trim_end().to_string()).collect();
        while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        lines.join("\n")
    }

    fn selected_text(&self) -> Option<String> {
        let ((r0, c0), (r1, c1)) = self.selection?;
        let screen = self.parser.screen();
        let text = screen.contents_between(r0, c0, r1, c1);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Draw the terminal in the remaining space and collect input.
    pub fn ui(&mut self, ui: &mut Ui, font_size: f32, dark: bool, copy_on_select: bool) -> TermOutput {
        let mut out = TermOutput {
            input: Vec::new(),
            resized: None,
            copied: None,
            tapped: false,
            rect: egui::Rect::NOTHING,
            cursor: egui::Rect::NOTHING,
        };
        let font = FontId::new(font_size, egui::FontFamily::Monospace);
        let (cw, rh) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let cw = cw.max(1.0);
        let rh = (rh * 1.12).round().max(1.0);
        let pad = 10.0;

        let avail = ui.available_rect_before_wrap();
        let (rect, response) = ui.allocate_exact_size(avail.size(), Sense::click_and_drag());
        let id = response.id;
        let inner = rect.shrink(pad);
        let cols = ((inner.width() / cw).floor() as u16).clamp(10, 1000);
        let rows = ((inner.height() / rh).floor() as u16).clamp(3, 500);
        if cols != self.cols || rows != self.rows {
            self.cols = cols;
            self.rows = rows;
            if let (Some(r), Some(c)) = (std::num::NonZeroU16::new(rows), std::num::NonZeroU16::new(cols)) {
                self.parser.screen_mut().set_size(r, c);
            }
            out.resized = Some((cols, rows));
        }

        // A finger drags to scroll; a mouse drags to select.
        let touch = ui.input(|i| i.any_touches());
        out.rect = rect;
        out.tapped = response.clicked();
        if response.clicked() || response.drag_started() || self.want_focus {
            response.request_focus();
            self.want_focus = false;
        }
        let focused = response.has_focus();
        self.has_focus = focused;
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
        }

        let cell_at = |p: egui::Pos2| -> (u16, u16) {
            let c = ((p.x - inner.left()) / cw).floor().clamp(0.0, (cols - 1) as f32) as u16;
            let r = ((p.y - inner.top()) / rh).floor().clamp(0.0, (rows - 1) as f32) as u16;
            (r, c)
        };

        // ---- mouse: selection, wheel, context menu ----
        if response.drag_started() && !touch {
            if let Some(p) = response.interact_pointer_pos() {
                let c = cell_at(p);
                self.drag_anchor = Some(c);
                self.selection = None;
            }
        }
        if response.dragged() && !touch {
            if let (Some(a), Some(p)) = (self.drag_anchor, response.interact_pointer_pos()) {
                let b = cell_at(p);
                let (s, mut e) = if (b.0, b.1) < (a.0, a.1) { (b, a) } else { (a, b) };
                e.1 = (e.1 + 1).min(cols);
                self.selection = Some((s, e));
            }
        }
        if response.drag_stopped() {
            self.drag_anchor = None;
            if copy_on_select {
                if let Some(t) = self.selected_text() {
                    out.copied = Some(t);
                }
            }
        }
        if response.double_clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let (r, c) = cell_at(p);
                if let Some((s, e)) = word_bounds(self.parser.screen(), r, c, cols) {
                    self.selection = Some(((r, s), (r, e)));
                    if copy_on_select {
                        out.copied = self.selected_text();
                    }
                }
            }
        } else if response.clicked() {
            self.selection = None;
        }

        if response.hovered() || (touch && response.dragged()) {
            let scroll = if touch && response.dragged() { response.drag_delta().y } else { ui.input(|i| i.smooth_scroll_delta.y) };
            if scroll.abs() > 0.0 {
                self.wheel_accum += scroll / rh;
                let lines = self.wheel_accum.trunc() as i32;
                if lines != 0 {
                    self.wheel_accum -= lines as f32;
                    let screen = self.parser.screen();
                    if screen.alternate_screen() {
                        // Full-screen apps (less, vim, htop): send arrow keys.
                        let seq: &[u8] = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
                        let app = screen.application_cursor();
                        for _ in 0..lines.unsigned_abs().min(10) * 3 {
                            if app {
                                out.input.extend_from_slice(if lines > 0 { b"\x1bOA" } else { b"\x1bOB" });
                            } else {
                                out.input.extend_from_slice(seq);
                            }
                        }
                    } else {
                        let cur = screen.scrollback() as i64;
                        let next = (cur + lines as i64 * 3).max(0) as usize;
                        self.parser.screen_mut().set_scrollback(next);
                    }
                }
            }
        }

        let selected = self.selected_text();
        response.context_menu(|ui| {
            if ui.add_enabled(selected.is_some(), egui::Button::new("Copy")).clicked() {
                out.copied = selected.clone();
                ui.close();
            }
            if ui.button("Copy screen").clicked() {
                out.copied = Some(self.screen_text());
                ui.close();
            }
            if ui.button("Paste").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                response.request_focus();
                ui.close();
            }
            ui.separator();
            if ui.button("Clear scrollback").clicked() {
                self.clear_scrollback();
                ui.close();
            }
            if ui.button("Scroll to bottom").clicked() {
                self.parser.screen_mut().set_scrollback(0);
                ui.close();
            }
        });

        // ---- keyboard ----
        if focused {
            let events = ui.input(|i| i.events.clone());
            for ev in events {
                match ev {
                    egui::Event::Text(t) => {
                        out.input.extend_from_slice(t.as_bytes());
                    }
                    egui::Event::Paste(t) => {
                        let t = t.replace("\r\n", "\n").replace('\n', "\r");
                        if self.parser.screen().bracketed_paste() {
                            out.input.extend_from_slice(b"\x1b[200~");
                            out.input.extend_from_slice(t.as_bytes());
                            out.input.extend_from_slice(b"\x1b[201~");
                        } else {
                            out.input.extend_from_slice(t.as_bytes());
                        }
                    }
                    egui::Event::Copy => {
                        // Ctrl+C: copy when text is selected, otherwise interrupt.
                        if let Some(t) = self.selected_text() {
                            out.copied = Some(t);
                            self.selection = None;
                        } else {
                            out.input.push(0x03);
                        }
                    }
                    egui::Event::Cut => out.input.push(0x18),
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if let Some(bytes) = key_bytes(key, modifiers, self.parser.screen().application_cursor()) {
                            out.input.extend_from_slice(&bytes);
                        }
                    }
                    _ => {}
                }
            }
            if !out.input.is_empty() {
                self.parser.screen_mut().set_scrollback(0);
                self.selection = None;
            }
        }

        // ---- paint ----
        let painter = ui.painter_at(rect);
        let pal = theme::terminal_palette(dark);
        painter.rect_filled(rect, 0.0, pal.bg);
        let screen = self.parser.screen();
        let (cur_r, cur_c) = screen.cursor_position();
        out.cursor = egui::Rect::from_min_size(egui::pos2(inner.left() + cur_c as f32 * cw, inner.top() + cur_r as f32 * rh), egui::vec2(2.0, rh));
        let sel = self.selection;
        let in_sel = |r: u16, c: u16| -> bool {
            match sel {
                Some(((r0, c0), (r1, c1))) => (r, c) >= (r0, c0) && (r, c) < (r1, c1) && !(r == r1 && c >= c1),
                None => false,
            }
        };

        for r in 0..rows {
            let y = inner.top() + r as f32 * rh;
            let mut c = 0u16;
            while c < cols {
                let Some(cell) = screen.cell(r, c) else {
                    c += 1;
                    continue;
                };
                if cell.is_wide_continuation() {
                    c += 1;
                    continue;
                }
                let width = if cell.is_wide() { 2 } else { 1 };
                let mut fg = color(cell.fgcolor(), &pal, true);
                let mut bg = color(cell.bgcolor(), &pal, false);
                if cell.bold() {
                    fg = brighten(fg, cell.fgcolor(), &pal);
                }
                if cell.dim() {
                    fg = fg.gamma_multiply(0.6);
                }
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                    if bg == Color32::TRANSPARENT {
                        bg = pal.fg;
                    }
                    if fg == Color32::TRANSPARENT {
                        fg = pal.bg;
                    }
                }
                if in_sel(r, c) {
                    bg = pal.selection;
                }
                let x = inner.left() + c as f32 * cw;
                let cell_rect = Rect::from_min_size(pos2(x, y), vec2(cw * width as f32, rh));
                if bg != Color32::TRANSPARENT {
                    painter.rect_filled(cell_rect.expand(0.3), 0.0, bg);
                }
                let text = cell.contents();
                if !text.is_empty() && text != " " {
                    let fid = if cell.bold() {
                        FontId::new(font_size, egui::FontFamily::Name("mono-bold".into()))
                    } else {
                        font.clone()
                    };
                    painter.text(
                        pos2(x, y + (rh - font_size * 1.2) * 0.5),
                        egui::Align2::LEFT_TOP,
                        text,
                        fid,
                        if fg == Color32::TRANSPARENT { pal.fg } else { fg },
                    );
                }
                if cell.underline() {
                    painter.line_segment(
                        [pos2(x, y + rh - 2.0), pos2(x + cw * width as f32, y + rh - 2.0)],
                        Stroke::new(1.0, if fg == Color32::TRANSPARENT { pal.fg } else { fg }),
                    );
                }
                c += width;
            }
        }

        if !screen.hide_cursor() && screen.scrollback() == 0 {
            let x = inner.left() + cur_c as f32 * cw;
            let y = inner.top() + cur_r as f32 * rh;
            let cr = Rect::from_min_size(pos2(x, y), vec2(cw, rh));
            if focused {
                painter.rect_filled(cr, 2.0, pal.cursor.gamma_multiply(0.85));
                if let Some(cell) = screen.cell(cur_r, cur_c) {
                    let t = cell.contents();
                    if !t.is_empty() {
                        painter.text(
                            pos2(x, y + (rh - font_size * 1.2) * 0.5),
                            egui::Align2::LEFT_TOP,
                            t,
                            font.clone(),
                            pal.bg,
                        );
                    }
                }
            } else {
                painter.rect_stroke(cr.shrink(0.5), 2.0, Stroke::new(1.2, pal.cursor), egui::StrokeKind::Inside);
            }
        }

        if screen.scrollback() > 0 {
            let label = format!("↑ {} lines up · scroll down or type to return", screen.scrollback());
            let g = painter.layout_no_wrap(label, FontId::proportional(12.0), pal.fg);
            let br = Rect::from_min_size(
                pos2(rect.right() - g.size().x - 28.0, rect.top() + 10.0),
                g.size() + vec2(16.0, 8.0),
            );
            painter.rect_filled(br, 8.0, pal.selection);
            painter.galley(br.min + vec2(8.0, 4.0), g, pal.fg);
        }

        out
    }
}

fn word_bounds(screen: &vt100::Screen, r: u16, c: u16, cols: u16) -> Option<(u16, u16)> {
    let is_word = |c: u16| -> bool {
        screen
            .cell(r, c)
            .map(|cell| {
                let t = cell.contents();
                !t.is_empty() && t.chars().all(|ch| ch.is_alphanumeric() || "-_./~:@%+=".contains(ch))
            })
            .unwrap_or(false)
    };
    if !is_word(c) {
        return None;
    }
    let mut s = c;
    while s > 0 && is_word(s - 1) {
        s -= 1;
    }
    let mut e = c + 1;
    while e < cols && is_word(e) {
        e += 1;
    }
    Some((s, e))
}

fn key_bytes(key: Key, m: egui::Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let arrow = |c: char| -> Vec<u8> {
        let mods = modifier_param(m);
        if mods > 1 {
            format!("\x1b[1;{mods}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let b = match key {
        Key::Enter => b"\r".to_vec(),
        Key::Backspace => {
            if m.ctrl {
                vec![0x08]
            } else if m.alt {
                b"\x1b\x7f".to_vec()
            } else {
                vec![0x7f]
            }
        }
        Key::Tab => {
            if m.shift {
                csi("Z")
            } else {
                b"\t".to_vec()
            }
        }
        Key::Escape => vec![0x1b],
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => {
            if app_cursor {
                b"\x1bOH".to_vec()
            } else {
                csi("H")
            }
        }
        Key::End => {
            if app_cursor {
                b"\x1bOF".to_vec()
            } else {
                csi("F")
            }
        }
        Key::PageUp => csi("5~"),
        Key::PageDown => csi("6~"),
        Key::Insert => csi("2~"),
        Key::Delete => csi("3~"),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => csi("15~"),
        Key::F6 => csi("17~"),
        Key::F7 => csi("18~"),
        Key::F8 => csi("19~"),
        Key::F9 => csi("20~"),
        Key::F10 => csi("21~"),
        Key::F11 => csi("23~"),
        Key::F12 => csi("24~"),
        _ => {
            // Ctrl+letter and friends. (Ctrl+C/X/V arrive as Copy/Cut/Paste events.)
            let name = key.name();
            if m.ctrl && !m.alt {
                if name.len() == 1 {
                    let ch = name.chars().next()?.to_ascii_lowercase();
                    if ch.is_ascii_lowercase() {
                        return Some(vec![(ch as u8) & 0x1f]);
                    }
                }
                return match key {
                    Key::OpenBracket => Some(vec![0x1b]),
                    Key::Backslash => Some(vec![0x1c]),
                    Key::CloseBracket => Some(vec![0x1d]),
                    Key::Space => Some(vec![0x00]),
                    Key::Slash => Some(vec![0x1f]),
                    _ => None,
                };
            }
            if m.alt && !m.ctrl && name.len() == 1 {
                let ch = name.chars().next()?;
                let ch = if m.shift { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() };
                return Some(vec![0x1b, ch as u8]);
            }
            return None;
        }
    };
    Some(b)
}

fn modifier_param(m: egui::Modifiers) -> u8 {
    1 + (m.shift as u8) + 2 * (m.alt as u8) + 4 * (m.ctrl as u8)
}

fn color(c: vt100::Color, pal: &theme::TermPalette, _fg: bool) -> Color32 {
    match c {
        vt100::Color::Default => Color32::TRANSPARENT,
        vt100::Color::Idx(i) => idx_color(i, pal),
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

fn brighten(c: Color32, src: vt100::Color, pal: &theme::TermPalette) -> Color32 {
    match src {
        vt100::Color::Idx(i) if i < 8 => pal.ansi[(i + 8) as usize],
        _ => c,
    }
}

fn idx_color(i: u8, pal: &theme::TermPalette) -> Color32 {
    match i {
        0..=15 => pal.ansi[i as usize],
        16..=231 => {
            let i = i - 16;
            let lv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(lv(i / 36), lv((i / 6) % 6), lv(i % 6))
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            Color32::from_rgb(v, v, v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_keys_map_to_control_codes() {
        let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
        assert_eq!(key_bytes(Key::D, ctrl, false), Some(vec![4]));
        assert_eq!(key_bytes(Key::L, ctrl, false), Some(vec![12]));
        assert_eq!(key_bytes(Key::ArrowUp, Default::default(), false), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes(Key::ArrowUp, Default::default(), true), Some(b"\x1bOA".to_vec()));
        assert_eq!(key_bytes(Key::ArrowLeft, ctrl, false), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(key_bytes(Key::Enter, Default::default(), false), Some(b"\r".to_vec()));
        assert_eq!(key_bytes(Key::A, Default::default(), false), None, "plain letters come as Text");
    }

    #[test]
    fn palette_cube() {
        let pal = theme::terminal_palette(true);
        assert_eq!(idx_color(16, &pal), Color32::from_rgb(0, 0, 0));
        assert_eq!(idx_color(231, &pal), Color32::from_rgb(255, 255, 255));
        assert_eq!(idx_color(232, &pal), Color32::from_rgb(8, 8, 8));
    }

    #[test]
    fn parser_tracks_text() {
        let mut t = Terminal::new(100);
        t.feed(b"hello \x1b[31mred\x1b[0m");
        assert!(t.parser.screen().contents().contains("hello red"));
    }
}
