//! The window's own look: which columns the list shows and in what order, the accent colour,
//! sounds when a download finishes or fails, the mini window, and each download's speed history
//! (drawn as a graph in Properties).

use super::*;
use crate::prefs::{Col, Sound};
use std::sync::Arc;

/// Speed samples kept per download: five minutes, one a second.
const HISTORY: usize = 300;

impl App {
    /// Note each running download's speed, once a second.
    pub(super) fn sample_speeds(&mut self) {
        if self.speed_sampled.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.speed_sampled = Some(std::time::Instant::now());
        let running: Vec<u64> = self.snap.items.iter().filter(|i| i.status == Status::Running).map(|i| i.id).collect();
        for id in &running {
            let r = self.snap.rates.get(id).copied().unwrap_or(0.0) as f32;
            let h = self.speed_hist.entry(*id).or_default();
            h.push_back(r);
            while h.len() > HISTORY {
                h.pop_front();
            }
        }
        // Gone from the list: forget.
        let snap = &self.snap;
        self.speed_hist.retain(|id, _| snap.index.contains_key(id));
    }

    pub(super) fn columns_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.show_columns {
            return;
        }
        let mut open = true;
        let mut cols = self.prefs.columns();
        let mut changed = false;
        window("Columns").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(320.0);
            label(ui, p, "Tick the columns to show; Up and Down set their order. File Name is always shown.");
            ui.add_space(4.0);
            let shown = cols.clone();
            // Every column, the shown ones first in their order, then the hidden ones.
            let mut all: Vec<(Col, bool)> = shown.iter().map(|c| (*c, true)).collect();
            all.extend(Col::ALL.iter().filter(|c| !shown.contains(c)).map(|c| (*c, false)));
            egui::Grid::new("cols").num_columns(3).spacing([10.0, 4.0]).show(ui, |ui| {
                for (i, (c, on)) in all.iter().enumerate() {
                    let mut ticked = *on;
                    if ui.add_enabled(*c != Col::Name, egui::Checkbox::new(&mut ticked, c.title())).changed() {
                        if ticked {
                            cols.push(*c);
                        } else {
                            cols.retain(|x| x != c);
                        }
                        changed = true;
                    }
                    if *on {
                        if ui.add_enabled(i > 0, egui::Button::new("Up").small()).clicked() {
                            cols.swap(i, i - 1);
                            changed = true;
                        }
                        if ui.add_enabled(i + 1 < shown.len(), egui::Button::new("Down").small()).clicked() {
                            cols.swap(i, i + 1);
                            changed = true;
                        }
                    } else {
                        ui.label("");
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            if ui.button("Reset").on_hover_text("Every column, in the usual order").clicked() {
                cols = Col::ALL.to_vec();
                changed = true;
            }
        });
        if changed {
            self.prefs.columns = cols;
            self.prefs.save();
        }
        if !open {
            self.show_columns = false;
        }
    }

    pub(super) fn look_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.show_look {
            return;
        }
        let mut open = true;
        let mut changed = false;
        let mut test: Option<(Sound, bool)> = None;
        let mut pick: Option<bool> = None;
        let prefs = &mut self.prefs;
        window("Colours and sounds").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(460.0);
            ui.label(RichText::new("Accent colour").strong());
            ui.horizontal_wrapped(|ui| {
                for (name, c) in theme::ACCENTS {
                    let col = egui::Color32::from_rgb(c[0], c[1], c[2]);
                    let chosen = prefs.accent.unwrap_or(theme::ACCENTS[0].1) == c;
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
                    ui.painter().circle_filled(r.center(), 11.0, col);
                    if chosen {
                        ui.painter().circle_stroke(r.center(), 12.5, egui::Stroke::new(2.0, p.text));
                    }
                    accessible(ui, &resp, p, egui::WidgetType::RadioButton, name, Some(chosen));
                    if resp.on_hover_text(name).clicked() {
                        prefs.accent = if c == theme::ACCENTS[0].1 { None } else { Some(c) };
                        changed = true;
                    }
                }
                let mut own = prefs.accent.unwrap_or(theme::ACCENTS[0].1);
                if ui.color_edit_button_srgb(&mut own).on_hover_text("Any colour").changed() {
                    prefs.accent = Some(own);
                    changed = true;
                }
            });
            label(ui, p, "A light colour is darkened just enough that text on it, and in it, stays readable.");
            ui.add_space(10.0);
            ui.label(RichText::new("Sounds").strong());
            egui::Grid::new("sounds").num_columns(3).spacing([10.0, 6.0]).show(ui, |ui| {
                for (failed, what) in [(false, "When a download finishes"), (true, "When a download fails")] {
                    let s = if failed { &mut prefs.sound_failed } else { &mut prefs.sound_done };
                    label(ui, p, what);
                    let shown = match s {
                        Sound::Off => "None".to_string(),
                        Sound::Chime => "reIDM's chime".to_string(),
                        Sound::File(f) => f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    };
                    egui::ComboBox::from_id_salt(("sound", failed)).selected_text(shown).width(200.0).show_ui(ui, |ui| {
                        if ui.selectable_label(*s == Sound::Off, "None").clicked() {
                            *s = Sound::Off;
                            changed = true;
                        }
                        if ui.selectable_label(*s == Sound::Chime, "reIDM's chime").clicked() {
                            *s = Sound::Chime;
                            changed = true;
                        }
                        if ui.button("A sound file…").clicked() {
                            pick = Some(failed);
                        }
                    });
                    if ui.add_enabled(*s != Sound::Off, egui::Button::new("Play")).clicked() {
                        test = Some((s.clone(), failed));
                    }
                    ui.end_row();
                }
            });
            label(ui, p, "A WAV file plays everywhere; others where the system's player knows them.");
        });
        if let Some(failed) = pick {
            if let Some(f) = rfd::FileDialog::new().add_filter("Sound", &["wav", "ogg", "mp3", "flac", "aiff", "m4a"]).pick_file() {
                if failed {
                    self.prefs.sound_failed = Sound::File(f);
                } else {
                    self.prefs.sound_done = Sound::File(f);
                }
                changed = true;
            }
        }
        if let Some((s, failed)) = test {
            crate::sound::play(&s, failed);
        }
        if changed {
            self.prefs.save();
        }
        if !open {
            self.show_look = false;
        }
    }

    /// The mini window: the speed and what is downloading, always on top, in a corner.
    pub(super) fn mini_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.prefs.mini {
            return;
        }
        let running: Vec<Arc<Item>> = self.snap.items.iter().filter(|i| i.status == Status::Running).cloned().collect();
        let waiting = self.snap.items.iter().filter(|i| i.status == Status::Queued).count();
        let down: f64 = running.iter().filter_map(|i| self.snap.rates.get(&i.id)).sum();
        let up: f64 = self.snap.up_rates.values().sum();
        let mut close = false;
        let mut show_main = false;
        let p = p.clone();
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("reidm-mini"),
            egui::ViewportBuilder::default().with_title("reIDM").with_inner_size([300.0, 150.0]).with_min_inner_size([220.0, 90.0]).with_always_on_top(),
            |ctx, _class| {
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::same(8))).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        // Words, not arrows: the window's font has no arrow glyphs.
                        let down_txt = if down > 1.0 { rate_human(down) } else { "0 B/s".to_string() };
                        ui.label(RichText::new(down_txt).strong().size(16.0).color(p.accent_fg));
                        if up > 1.0 {
                            ui.label(RichText::new(format!("up {}", rate_human(up))).size(13.0).color(p.text_dim));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Open").on_hover_text("Show reIDM's window").clicked() {
                                show_main = true;
                            }
                        });
                    });
                    if running.is_empty() {
                        ui.label(RichText::new(if waiting > 0 { format!("{waiting} waiting") } else { "Nothing downloading".to_string() }).color(p.text_dim));
                    }
                    for it in running.iter().take(4) {
                        let f = it.fraction().unwrap_or(0.0);
                        ui.label(RichText::new(it.file_name()).size(12.0)).on_hover_text(format!("{:.0}%", f * 100.0));
                        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), egui::Sense::hover());
                        icons::progress_bar(ui.painter(), r, f, p.accent, p.border);
                    }
                    if running.len() > 4 {
                        ui.label(RichText::new(format!("and {} more", running.len() - 4)).size(12.0).color(p.text_dim));
                    }
                });
                if ctx.input(|i| i.viewport().close_requested()) {
                    close = true;
                }
            },
        );
        if close {
            self.prefs.mini = false;
            self.prefs.save();
        }
        if show_main {
            self.show_window(ctx);
        }
    }
}

/// A download's speed over the last minutes, as a filled line; the peak written in the corner.
pub(super) fn speed_graph(ui: &mut egui::Ui, p: &Palette, samples: &std::collections::VecDeque<f32>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(520.0), 70.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, p.panel_alt);
    painter.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    if samples.len() < 2 {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "The speed shows here while it downloads", egui::FontId::proportional(12.0), p.text_dim);
        return;
    }
    let peak = samples.iter().copied().fold(1.0_f32, f32::max);
    let n = (HISTORY - 1) as f32;
    let start = HISTORY - samples.len();
    let pts: Vec<egui::Pos2> = samples.iter().enumerate().map(|(i, v)| egui::pos2(rect.left() + rect.width() * (start + i) as f32 / n, rect.bottom() - 4.0 - (rect.height() - 18.0) * (v / peak))).collect();
    // A light wash under the line, a strip per sample (the whole shape isn't convex).
    for pair in pts.windows(2) {
        let quad = vec![pair[0], pair[1], egui::pos2(pair[1].x, rect.bottom()), egui::pos2(pair[0].x, rect.bottom())];
        painter.add(egui::Shape::convex_polygon(quad, p.accent.gamma_multiply(0.18), egui::Stroke::NONE));
    }
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, p.accent_fg)));
    painter.text(rect.left_top() + Vec2::new(6.0, 3.0), egui::Align2::LEFT_TOP, format!("peak {}", rate_human(peak as f64)), egui::FontId::proportional(11.0), p.text_dim);
    painter.text(rect.right_top() + Vec2::new(-6.0, 3.0), egui::Align2::RIGHT_TOP, "last 5 minutes", egui::FontId::proportional(11.0), p.text_dim);
}
