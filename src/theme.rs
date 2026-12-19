//! Colours, fonts and the egui style: calm, rounded, macOS-like.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle};
use std::sync::Arc;

pub const ACCENT: Color32 = Color32::from_rgb(0xF0, 0x6A, 0x2F); // rust orange
pub const ACCENT2: Color32 = Color32::from_rgb(0x6C, 0x5C, 0xE7); // indigo
pub const GOOD: Color32 = Color32::from_rgb(0x34, 0xC7, 0x59);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0x9F, 0x0A);
pub const BAD: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub field: Color32,
    pub line: Color32,
    pub text: Color32,
    pub sub: Color32,
    pub faint: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            dark,
            window: Color32::from_rgb(0x16, 0x17, 0x1B),
            sidebar: Color32::from_rgb(0x1D, 0x1E, 0x23),
            card: Color32::from_rgb(0x22, 0x24, 0x2A),
            card_hover: Color32::from_rgb(0x2A, 0x2C, 0x34),
            field: Color32::from_rgb(0x2B, 0x2D, 0x34),
            line: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            text: Color32::from_rgb(0xEE, 0xEE, 0xF0),
            sub: Color32::from_rgb(0xA6, 0xA8, 0xB0),
            faint: Color32::from_rgb(0x6E, 0x71, 0x7A),
        }
    } else {
        Palette {
            dark,
            window: Color32::from_rgb(0xF6, 0xF6, 0xF8),
            sidebar: Color32::from_rgb(0xEC, 0xEC, 0xF0),
            card: Color32::WHITE,
            card_hover: Color32::from_rgb(0xF9, 0xF9, 0xFB),
            field: Color32::from_rgb(0xF0, 0xF0, 0xF3),
            line: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
            text: Color32::from_rgb(0x1C, 0x1C, 0x1E),
            sub: Color32::from_rgb(0x5E, 0x60, 0x68),
            faint: Color32::from_rgb(0x9A, 0x9C, 0xA4),
        }
    }
}

pub struct TermPalette {
    pub bg: Color32,
    pub fg: Color32,
    pub cursor: Color32,
    pub selection: Color32,
    pub ansi: [Color32; 16],
}

pub fn terminal_palette(dark: bool) -> TermPalette {
    let c = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
    if dark {
        TermPalette {
            bg: c(0x111216),
            fg: c(0xE6E6E8),
            cursor: c(0xF06A2F),
            selection: Color32::from_rgba_unmultiplied(108, 92, 231, 110),
            ansi: [
                c(0x2A2C33), c(0xFF5F57), c(0x5AD176), c(0xF5C451), c(0x5FA8FF), c(0xC792EA), c(0x5FD4D4), c(0xD5D6DB),
                c(0x6E717A), c(0xFF7B72), c(0x7EE29A), c(0xFFD875), c(0x86BEFF), c(0xDDB1F5), c(0x87E6E6), c(0xFFFFFF),
            ],
        }
    } else {
        TermPalette {
            bg: c(0xFBFBFC),
            fg: c(0x1E1F24),
            cursor: c(0xE0571C),
            selection: Color32::from_rgba_unmultiplied(108, 92, 231, 70),
            ansi: [
                c(0x1E1F24), c(0xD12F2F), c(0x1F8A3E), c(0x9A6A00), c(0x2463D1), c(0x8B3FC2), c(0x10808A), c(0xB8B9BF),
                c(0x5E6068), c(0xE5484D), c(0x2BA14F), c(0xB88600), c(0x3B7BF0), c(0xA35BD8), c(0x1597A3), c(0x8E9098),
            ],
        }
    }
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "inter", include_bytes!("../assets/fonts/Inter-Regular.ttf"));
    add(&mut fonts, "inter-semi", include_bytes!("../assets/fonts/Inter-SemiBold.ttf"));
    add(&mut fonts, "mono", include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"));
    add(&mut fonts, "mono-bold", include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"));
    add(&mut fonts, "icons", include_bytes!("../assets/fonts/Phosphor.ttf"));

    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "inter".to_owned());
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(1, "icons".to_owned());
    fonts
        .families
        .get_mut(&FontFamily::Monospace)
        .unwrap()
        .insert(0, "mono".to_owned());
    fonts.families.get_mut(&FontFamily::Monospace).unwrap().push("icons".to_owned());
    // Keep egui's default fonts after ours as fallbacks for symbols and emoji.
    let prop_fallback = fonts.families[&FontFamily::Proportional].clone();
    let mono_fallback = fonts.families[&FontFamily::Monospace].clone();
    let mut semi = vec!["inter-semi".to_owned()];
    semi.extend(prop_fallback.into_iter().filter(|f| f != "inter"));
    fonts.families.insert(FontFamily::Name("semi".into()), semi);
    let mut mb = vec!["mono-bold".to_owned()];
    mb.extend(mono_fallback.into_iter().filter(|f| f != "mono"));
    fonts.families.insert(FontFamily::Name("mono-bold".into()), mb);
    ctx.set_fonts(fonts);
}

pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}

pub fn apply(ctx: &egui::Context, dark: bool, scale: f32) {
    let p = palette(dark);
    let mut visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = p.window;
    visuals.window_fill = p.card;
    visuals.extreme_bg_color = p.field;
    visuals.faint_bg_color = p.card_hover;
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0, p.line);
    visuals.selection.bg_fill = ACCENT2.gamma_multiply(if dark { 0.55 } else { 0.35 });
    visuals.selection.stroke = Stroke::new(1.0, ACCENT2);
    visuals.hyperlink_color = ACCENT;
    visuals.override_text_color = None;
    let r = CornerRadius::same(8);
    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = r;
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.inactive.bg_fill = p.field;
    visuals.widgets.inactive.weak_bg_fill = p.field;
    // A hairline so fields, radio circles and buttons stay visible on cards.
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.line);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.hovered.bg_fill = p.card_hover;
    visuals.widgets.hovered.weak_bg_fill = p.card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.line);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.active.bg_fill = ACCENT2.gamma_multiply(0.4);
    visuals.widgets.active.weak_bg_fill = ACCENT2.gamma_multiply(0.4);
    visuals.text_cursor.stroke = Stroke::new(2.0, ACCENT);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.interact_size.y = 30.0;
    style.spacing.text_edit_width = 260.0;
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Heading, semi(20.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    ctx.set_global_style(style);
    ctx.set_zoom_factor(scale.clamp(0.75, 2.0));
}

/// Phones: bigger text and finger-sized controls (about 44 points tall, as phone guidelines ask).
pub fn phone_sizes(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    style.spacing.button_padding = egui::vec2(16.0, 11.0);
    style.spacing.interact_size = egui::vec2(44.0, 44.0);
    style.spacing.icon_width = 22.0;
    style.spacing.icon_width_inner = 12.0;
    style.spacing.icon_spacing = 10.0;
    style.spacing.combo_height = 320.0;
    style.spacing.scroll.bar_width = 4.0;
    style.spacing.scroll.floating = true;
    style.spacing.menu_margin = Margin::same(10);
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(12.5)),
        (TextStyle::Body, FontId::proportional(15.5)),
        (TextStyle::Button, FontId::proportional(15.0)),
        (TextStyle::Heading, semi(22.0)),
        (TextStyle::Monospace, FontId::monospace(13.5)),
    ]
    .into();
    let mut visuals = ctx.global_style().visuals.clone();
    visuals.handle_shape = egui::style::HandleShape::Circle;
    style.visuals = visuals;
    // A finger drags a list; it doesn't select text in it.
    style.interaction.selectable_labels = false;
    ctx.set_global_style(style);
}
