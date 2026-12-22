//! *Statistics*: what was downloaded today, this month and in all, a bar a day for the last 30
//! days, and the sites most downloaded from.

use super::*;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub(super) struct Day {
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    files: u64,
    #[serde(default)]
    failed: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct DayShown {
    date: String,
    #[serde(flatten)]
    day: Day,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct HostShown {
    host: String,
    bytes: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct Summary {
    today: Day,
    month: Day,
    total: Day,
    days: Vec<DayShown>,
    hosts: Vec<HostShown>,
}

#[derive(Default)]
pub(super) struct StatsWindow {
    pub(super) open: bool,
    summary: Option<Summary>,
    loading: Option<Receiver<Result<Summary, String>>>,
    loaded_at: Option<std::time::Instant>,
    error: Option<String>,
}

impl App {
    pub(super) fn open_stats(&mut self) {
        self.stats = StatsWindow { open: true, ..Default::default() };
        self.load_stats();
    }

    fn load_stats(&mut self) {
        let c = self.client.with_timeout(Duration::from_secs(10));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(c.get("/api/stats").and_then(|t| serde_json::from_str::<Summary>(&t).map_err(|e| e.to_string())));
        });
        self.stats.loading = Some(rx);
        self.stats.loaded_at = Some(std::time::Instant::now());
    }

    pub(super) fn stats_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.stats.open {
            return;
        }
        if let Some(Ok(r)) = self.stats.loading.as_ref().map(|rx| rx.try_recv()) {
            self.stats.loading = None;
            match r {
                Ok(s) => self.stats.summary = Some(s),
                Err(e) => self.stats.error = Some(e),
            }
        }
        // Fresh every ten seconds while open.
        if self.stats.loading.is_none() && self.stats.loaded_at.is_some_and(|t| t.elapsed() > Duration::from_secs(10)) {
            self.load_stats();
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        let mut open = true;
        let mut clear = false;
        let w = &self.stats;
        window("Statistics").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(560.0);
            let Some(s) = &w.summary else {
                if let Some(e) = &w.error {
                    ui.label(RichText::new(e).color(p.err));
                } else {
                    ui.spinner();
                }
                return;
            };
            let line = |d: &Day| format!("{} · {} file(s){}", size_human(d.bytes), d.files, if d.failed > 0 { format!(", {} failed", d.failed) } else { String::new() });
            egui::Grid::new("stats-totals").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                label(ui, p, "Today");
                ui.label(RichText::new(line(&s.today)).strong());
                ui.end_row();
                label(ui, p, "This month");
                ui.label(line(&s.month));
                ui.end_row();
                label(ui, p, "In all");
                ui.label(line(&s.total));
                ui.end_row();
            });
            ui.add_space(8.0);
            // A bar a day, the last 30 days, today on the right.
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(560.0), 120.0), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 3.0, p.panel_alt);
            let peak = s.days.iter().map(|d| d.day.bytes).max().unwrap_or(0).max(1) as f32;
            let n = s.days.len().max(1) as f32;
            let slot = rect.width() / n;
            let mut hovered = None;
            for (i, d) in s.days.iter().enumerate() {
                let h = (rect.height() - 20.0) * d.day.bytes as f32 / peak;
                let x = rect.left() + slot * i as f32;
                let bar = egui::Rect::from_min_max(egui::pos2(x + slot * 0.15, rect.bottom() - 4.0 - h), egui::pos2(x + slot * 0.85, rect.bottom() - 4.0));
                let over = resp.hover_pos().is_some_and(|q| q.x >= x && q.x < x + slot);
                painter.rect_filled(bar, 1.5, if over { p.accent_fg } else { p.accent.gamma_multiply(0.75) });
                if over {
                    hovered = Some(d);
                }
            }
            painter.text(rect.left_top() + Vec2::new(6.0, 3.0), egui::Align2::LEFT_TOP, format!("peak {}", size_human(peak as u64)), egui::FontId::proportional(11.0), p.text_dim);
            painter.text(rect.right_top() + Vec2::new(-6.0, 3.0), egui::Align2::RIGHT_TOP, "last 30 days", egui::FontId::proportional(11.0), p.text_dim);
            if let Some(d) = hovered {
                resp.on_hover_text(format!("{}: {}", d.date, line(&d.day)));
            }
            if !s.hosts.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Sites downloaded from most").strong());
                egui::Grid::new("stats-hosts").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
                    for h in &s.hosts {
                        ui.label(RichText::new(size_human(h.bytes)).color(p.text_dim));
                        ui.label(&h.host);
                        ui.end_row();
                    }
                });
            }
            ui.add_space(8.0);
            if ui.button("Clear statistics…").on_hover_text("Forget what was downloaded; a data quota starts counting again").clicked() {
                clear = true;
            }
        });
        if clear {
            self.confirm = Some(Confirm::ClearStatistics);
        }
        if !open {
            self.stats.open = false;
        }
    }

    pub(super) fn clear_statistics(&mut self) {
        self.cmd.run(move |c| {
            let r = c.request("DELETE", "/api/stats", None, &[]).and_then(|r| r.into_result());
            reply(move |app: &mut App| match r {
                Ok(_) => {
                    app.toast("Statistics cleared");
                    app.load_stats();
                }
                Err(e) => app.toast(format!("Could not clear the statistics: {e}")),
            })
        });
    }
}
