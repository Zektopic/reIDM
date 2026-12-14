//! Visual style: a modernised classic download-manager window — light chrome, blue selection,
//! a dense bordered table. Colours are defined once here so the whole app stays consistent.

use egui::{Color32, CornerRadius, Stroke, Visuals};

#[derive(Clone)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub panel_alt: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    /// Fills: the selection, the primary button, progress bars.
    pub accent: Color32,
    /// The accent as text on the window's backgrounds, light enough to read in the dark theme.
    pub accent_fg: Color32,
    pub accent_text: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub err: Color32,
    pub row_alt: Color32,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            bg: Color32::from_rgb(0xF0, 0xF0, 0xF0),
            panel: Color32::from_rgb(0xFA, 0xFA, 0xFA),
            panel_alt: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            border: Color32::from_rgb(0xC8, 0xC8, 0xC8),
            text: Color32::from_rgb(0x1A, 0x1A, 0x1A),
            text_dim: Color32::from_rgb(0x6C, 0x6C, 0x6C),
            accent: Color32::from_rgb(0x0A, 0x60, 0xC8),
            accent_fg: Color32::from_rgb(0x0A, 0x60, 0xC8),
            accent_text: Color32::WHITE,
            // #188038 was 4.4:1 on the window background.
            ok: Color32::from_rgb(0x15, 0x7A, 0x34),
            // Darker than the old #B06A00, which was 4.1:1 on the panel.
            warn: Color32::from_rgb(0x8A, 0x53, 0x00),
            err: Color32::from_rgb(0xC0, 0x28, 0x28),
            row_alt: Color32::from_rgb(0xFA, 0xFC, 0xFF),
        }
    }

    pub fn dark() -> Self {
        Self {
            bg: Color32::from_rgb(0x1E, 0x1E, 0x1E),
            panel: Color32::from_rgb(0x25, 0x25, 0x26),
            panel_alt: Color32::from_rgb(0x2D, 0x2D, 0x30),
            border: Color32::from_rgb(0x3C, 0x3C, 0x3C),
            text: Color32::from_rgb(0xE6, 0xE6, 0xE6),
            text_dim: Color32::from_rgb(0x9A, 0x9A, 0x9A),
            // Darker than #2A84E0, under which the primary button's white label was 3.8:1.
            accent: Color32::from_rgb(0x22, 0x72, 0xCC),
            // The fill colour is too dim for text on the dark panels.
            accent_fg: Color32::from_rgb(0x5A, 0xA2, 0xF0),
            accent_text: Color32::WHITE,
            ok: Color32::from_rgb(0x4C, 0xC0, 0x6A),
            warn: Color32::from_rgb(0xE0, 0xA0, 0x40),
            err: Color32::from_rgb(0xF0, 0x6A, 0x6A),
            row_alt: Color32::from_rgb(0x2A, 0x2A, 0x2E),
        }
    }

    pub fn status_color(&self, s: &crate::model::Status) -> Color32 {
        use crate::model::Status::*;
        match s {
            Running => self.accent_fg,
            Done => self.ok,
            Paused => self.warn,
            Failed(_) => self.err,
            Queued => self.text_dim,
        }
    }
}

/// WCAG 2 relative contrast of two colours, 1 to 21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let ch = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let (x, y) = (lum(a) + 0.05, lum(b) + 0.05);
    x.max(y) / x.min(y)
}

fn shade(c: Color32, f: f32) -> Color32 {
    Color32::from_rgb((c.r() as f32 * f) as u8, (c.g() as f32 * f) as u8, (c.b() as f32 * f) as u8)
}

fn tint(c: Color32, t: f32) -> Color32 {
    let m = |v: u8| (v as f32 + (255.0 - v as f32) * t) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

/// The palette with the user's accent colour, when they chose one: as close to it as stays
/// readable — darkened until a white label on it reads (4.5:1), and as text on the window's
/// backgrounds darkened (light theme) or lightened (dark theme) until it reads there too.
pub fn palette_with(dark: bool, accent: Option<[u8; 3]>) -> Palette {
    let mut p = palette_for(dark);
    let Some([r, g, b]) = accent else { return p };
    let base = Color32::from_rgb(r, g, b);
    let mut fill = base;
    for _ in 0..60 {
        if contrast(p.accent_text, fill) >= 4.6 {
            break;
        }
        fill = shade(fill, 0.93);
    }
    let backs = [p.bg, p.panel, p.panel_alt];
    let mut fg = base;
    for _ in 0..60 {
        if backs.iter().all(|b| contrast(fg, *b) >= 4.6) {
            break;
        }
        fg = if dark { tint(fg, 0.1) } else { shade(fg, 0.93) };
    }
    p.accent = fill;
    p.accent_fg = fg;
    p
}

/// The accents offered by name; any colour can be picked besides.
pub const ACCENTS: [(&str, [u8; 3]); 7] = [
    ("Blue", [0x0A, 0x60, 0xC8]),
    ("Teal", [0x00, 0x80, 0x80]),
    ("Green", [0x2E, 0x7D, 0x32]),
    ("Purple", [0x6A, 0x3D, 0xB8]),
    ("Pink", [0xC2, 0x18, 0x5B]),
    ("Orange", [0xE0, 0x6C, 0x00]),
    ("Graphite", [0x4A, 0x4A, 0x52]),
];

/// The palette for an explicit light/dark choice.
///
/// The app tracks its own theme flag rather than reading `Context::theme()`: on a platform whose
/// system-theme report can change underneath us, egui may resolve back to light and leave the
/// window half-restyled.
pub fn palette_for(dark: bool) -> Palette {
    if dark {
        Palette::dark()
    } else {
        Palette::light()
    }
}

fn visuals(p: &Palette, dark: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.dark_mode = dark;
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.panel_alt;
    v.faint_bg_color = p.row_alt;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    // A slider's rail is drawn in the inactive fill, which is almost the panel's colour; fill
    // the chosen part with the selection colour so its value can be seen at a glance.
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.inactive.bg_fill = p.panel_alt;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.hovered.bg_fill = p.accent.gamma_multiply(0.18);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.active.bg_fill = p.accent.gamma_multiply(0.30);
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    // Not `accent_text`: egui resolves `RichText::strong()` to `widgets.active.fg_stroke`, so a
    // white value here silently paints every strong label white-on-white.
    v.widgets.active.fg_stroke = Stroke::new(1.0, p.text);
    v.window_corner_radius = CornerRadius::same(6);
    v
}

/// Apply the app-wide egui style. Called once at startup, and again whenever the theme toggles.
///
/// The same visuals are installed under *both* theme slots, so whichever one egui selects the
/// window keeps the look the user asked for.
pub fn apply(ctx: &egui::Context, dark: bool, accent: Option<[u8; 3]>) {
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    let v = visuals(&palette_with(dark, accent), dark);
    ctx.all_styles_mut(|style| {
        style.visuals = v.clone();
        style.spacing.item_spacing = egui::vec2(6.0, 5.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.menu_margin = egui::Margin::same(6);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_readable_on_every_background() {
        for (name, p) in [("light", Palette::light()), ("dark", Palette::dark())] {
            for (what, fg) in [("text", p.text), ("text_dim", p.text_dim), ("accent_fg", p.accent_fg), ("ok", p.ok), ("warn", p.warn), ("err", p.err)] {
                for (on, bg) in [("bg", p.bg), ("panel", p.panel), ("panel_alt", p.panel_alt)] {
                    let c = contrast(fg, bg);
                    assert!(c >= 4.5, "{name}: {what} on {on} is {c:.2}:1, under WCAG AA's 4.5:1");
                }
            }
            assert!(contrast(p.accent_text, p.accent) >= 4.5, "{name}: the primary button's label");
        }
    }

    #[test]
    fn any_accent_stays_readable() {
        let picks = ACCENTS.iter().map(|(_, c)| *c).chain([[255, 255, 0], [255, 255, 255], [0, 0, 0], [0, 255, 255], [255, 200, 220], [20, 20, 30]]);
        for c in picks {
            for dark in [false, true] {
                let p = palette_with(dark, Some(c));
                assert!(contrast(p.accent_text, p.accent) >= 4.5, "{c:?} dark={dark}: the label on the accent");
                for (on, bg) in [("bg", p.bg), ("panel", p.panel), ("panel_alt", p.panel_alt)] {
                    assert!(contrast(p.accent_fg, bg) >= 4.5, "{c:?} dark={dark}: accent text on {on}");
                }
            }
        }
        assert_eq!(palette_with(false, None).accent, Palette::light().accent, "no choice: the theme's own");
    }
}
