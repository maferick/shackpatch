//! Colours and type. A light grey panel or its dark counterpart, brass jacks, cloth-covered cords.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, IconData, Stroke, Theme,
    ThemePreference,
};

use crate::app::config::{COLORS, Look};

const fn hex(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub struct Palette {
    pub panel: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub row: Color32,
    pub hover: Color32,
    pub edge: Color32,
    /// A lamp segment that is off, and the ring of a jack whose device is gone.
    pub off: Color32,
    pub good_text: Color32,
    pub warn_text: Color32,
    pub red_text: Color32,
    pub notice: Color32,
    pub notice_edge: Color32,
}

static LIGHT: Palette = Palette {
    panel: hex(0xE4E6E3),
    ink: hex(0x1F2A30),
    muted: hex(0x566165),
    row: hex(0xF4F5F2),
    hover: hex(0xFFFFFF),
    edge: hex(0xC9CDC8),
    off: hex(0xC3C8C2),
    good_text: hex(0x257A3C),
    warn_text: hex(0x8A5200),
    red_text: hex(0x9E2A22),
    notice: hex(0xF6E7C4),
    notice_edge: hex(0xDCC48A),
};

static DARK: Palette = Palette {
    panel: hex(0x161C1F),
    ink: hex(0xE9ECE8),
    muted: hex(0x9DA9AA),
    row: hex(0x222B2F),
    hover: hex(0x2B363B),
    edge: hex(0x37444A),
    off: hex(0x3C484D),
    good_text: hex(0x6CCB83),
    warn_text: hex(0xF0B45A),
    red_text: hex(0xFF9A8E),
    notice: hex(0x3B3220),
    notice_edge: hex(0x5E4F2E),
};

/// The strip for the line to the other PC is dark in both looks.
pub static STRIP: Palette = Palette {
    panel: hex(0x27343B),
    ink: hex(0xF1F3EF),
    muted: hex(0xAEB8B6),
    row: hex(0x33434B),
    hover: hex(0x3C4E57),
    edge: hex(0x465A64),
    off: hex(0x52656E),
    good_text: hex(0x6CCB83),
    warn_text: hex(0xF0B45A),
    red_text: hex(0xFF9A8E),
    notice: hex(0x33434B),
    notice_edge: hex(0x465A64),
};

pub const RING: Color32 = hex(0xB08D3C);
pub const HOLE: Color32 = hex(0x1B2327);
pub const LAMP: Color32 = hex(0x3FAE5A);
pub const AMBER: Color32 = hex(0xE39A1B);
/// Only for transmit.
pub const RED: Color32 = hex(0xC8372D);

/// Both PCs number colours by this list, so it can grow but not change order.
const CORDS: [Color32; COLORS as usize] = [
    hex(0x2F6DB5), // blue
    hex(0xC99700), // yellow
    hex(0x12968A), // teal
    hex(0x8250B4), // violet
    hex(0xD4609C), // pink
    hex(0x6E8F1E), // olive
];
pub const CORD_NAMES: [&str; COLORS as usize] = ["Blue", "Yellow", "Teal", "Violet", "Pink", "Olive"];

pub fn cord_color(c: Option<u8>) -> Color32 {
    c.map_or(hex(0x7C888C), |c| CORDS[(c % COLORS) as usize])
}

pub fn pal(ctx: &egui::Context) -> &'static Palette {
    match ctx.theme() {
        Theme::Light => &LIGHT,
        Theme::Dark => &DARK,
    }
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let medium = include_bytes!("../../assets/fonts/BarlowSemiCondensed-Medium.ttf");
    let regular = include_bytes!("../../assets/fonts/BarlowSemiCondensed-Regular.ttf");
    f.font_data.insert("barlow".into(), Arc::new(FontData::from_static(regular)));
    f.font_data.insert("barlow-medium".into(), Arc::new(FontData::from_static(medium)));
    let fallback = f.families[&FontFamily::Proportional].clone();
    for (family, first) in [(FontFamily::Proportional, "barlow"), (FontFamily::Name("strong".into()), "barlow-medium")] {
        let chain = std::iter::once(first.to_string()).chain(fallback.iter().cloned()).collect();
        f.families.insert(family, chain);
    }
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    if let Some(chain) = f.families.get_mut(&FontFamily::Name("strong".into())) {
        chain.insert(1, "phosphor".into());
    }
    f
}

pub fn set_look(ctx: &egui::Context, look: Look) {
    ctx.set_theme(match look {
        Look::Windows => ThemePreference::System,
        Look::Light => ThemePreference::Light,
        Look::Dark => ThemePreference::Dark,
    });
    // The title bar follows along.
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(match look {
        Look::Windows => egui::SystemTheme::SystemDefault,
        Look::Light => egui::SystemTheme::Light,
        Look::Dark => egui::SystemTheme::Dark,
    }));
}

pub fn colors(v: &mut egui::Visuals, p: &Palette) {
    v.panel_fill = p.panel;
    v.window_fill = p.row;
    v.window_stroke = Stroke::new(1.0, p.edge);
    v.extreme_bg_color = p.hover;
    v.text_edit_bg_color = Some(p.hover);
    v.override_text_color = None;
    v.weak_text_color = Some(p.muted);
    v.selection.bg_fill = RING.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.ink);
    v.hyperlink_color = p.ink;
    for (w, fill, edge) in [
        (&mut v.widgets.noninteractive, p.panel, p.edge),
        (&mut v.widgets.inactive, p.row, p.off),
        (&mut v.widgets.hovered, p.hover, RING),
        (&mut v.widgets.active, p.hover, RING),
        (&mut v.widgets.open, p.hover, RING),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, edge);
        w.fg_stroke = Stroke::new(1.5, p.ink);
        w.corner_radius = CornerRadius::same(6);
        w.expansion = 0.0;
    }
    // The empty part of a slider and an unticked box have to stand out from the panel.
    v.widgets.inactive.bg_fill = p.off;
}

/// Shows tick boxes or radio buttons. Unticked ones are open with a clear edge, because filled
/// with grey they look switched off for good.
pub fn ticks<R>(ui: &mut egui::Ui, show: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let c = pal(ui.ctx());
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_fill = c.hover;
        w.inactive.bg_stroke = Stroke::new(1.0, c.muted);
        show(ui)
    })
    .inner
}

pub fn apply(ctx: &egui::Context, look: Look) {
    ctx.set_fonts(fonts());
    for (theme, palette) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        ctx.style_mut_of(theme, |s| {
            use egui::TextStyle::*;
            s.text_styles = [
                (Heading, strong(20.0)),
                (Body, body(15.0)),
                (Button, body(15.0)),
                (Small, body(13.0)),
                (Monospace, FontId::monospace(13.0)),
            ]
            .into();
            s.spacing.item_spacing = egui::vec2(8.0, 8.0);
            s.spacing.button_padding = egui::vec2(11.0, 5.0);
            s.spacing.slider_width = 130.0;
            // A bar with its own space, so it never covers a row.
            s.spacing.scroll = egui::style::ScrollStyle { bar_width: 8.0, ..egui::style::ScrollStyle::solid() };
            s.interaction.selectable_labels = false;
            s.interaction.tooltip_delay = 0.4;
            colors(&mut s.visuals, palette);
        });
    }
    set_look(ctx, look);
}

/// A jack with a blue plug in it, drawn rather than shipped as a file.
pub fn icon() -> IconData {
    const N: usize = 64;
    let mut rgba = Vec::with_capacity(N * N * 4);
    for i in 0..N * N {
        let (x, y) = ((i % N) as f32 - 31.5, (i / N) as f32 - 31.5);
        let r = x.hypot(y);
        let c = match r {
            r if r < 11.0 => CORDS[0],
            r if r < 22.0 => RING,
            _ => STRIP.panel,
        };
        let alpha = ((31.5 - r).clamp(0.0, 1.0) * 255.0) as u8;
        rgba.extend([c.r(), c.g(), c.b(), alpha]);
    }
    IconData { rgba, width: N as u32, height: N as u32 }
}
