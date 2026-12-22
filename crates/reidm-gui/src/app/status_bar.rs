//! The status bar.

use super::*;

impl App {
    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Panel::bottom("status")
            .frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::symmetric(10, 5)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let c = &self.vm.counts;
                    let (active, done, failed, queued) = (c.running, c.done, c.failed, c.queued + c.named.values().sum::<usize>());

                    let mut parts = vec![crate::i18n::trf("{n} total", &[("n", &c.total.to_string())])];
                    if active > 0 {
                        parts.push(crate::i18n::trf("{n} downloading", &[("n", &active.to_string())]));
                    }
                    if done > 0 {
                        parts.push(crate::i18n::trf("{n} complete", &[("n", &done.to_string())]));
                    }
                    if failed > 0 {
                        parts.push(crate::i18n::trf("{n} failed", &[("n", &failed.to_string())]));
                    }
                    if queued > 0 {
                        parts.push(crate::i18n::trf("{n} in queue", &[("n", &queued.to_string())]));
                    }
                    let (mut left, mut unknown) = (c.left, c.left_unknown);
                    // Several selected: how much they are, in place of the counts.
                    if self.selected.len() > 1 {
                        let picked = self.selected.iter().filter_map(|id| self.item(*id));
                        let size: u64 = picked.clone().filter_map(|i| i.size).sum();
                        (left, unknown) = picked.fold((0, 0), |(n, u), i| i.left().map_or((n, u + 1), |l| (n + l, u)));
                        parts = vec![crate::i18n::trf("{n} selected", &[("n", &self.selected.len().to_string())]), size_human(size)];
                    }
                    if left > 0 {
                        parts.push(crate::i18n::trf("{size} left", &[("size", &size_human(left))]));
                    }
                    let counts = ui.label(RichText::new(parts.join("  ·  ")).color(p.text_dim).size(12.0));
                    if unknown > 0 {
                        counts.on_hover_text(format!("and {unknown} whose size isn't known yet"));
                    }

                    // Browser capture: the one thing users most need to know is working.
                    ui.separator();
                    let ext = self.snap.service.extension.clone().filter(|e| e.seconds_ago < 180);
                    let (txt, col, tip) = match &ext {
                        Some(e) => (
                            crate::i18n::trf("Browser: {name}", &[("name", if e.browser.is_empty() { tr("connected") } else { &e.browser })]),
                            p.ok,
                            format!("reIDM's extension {} checked in {}s ago. Downloads started in the browser come here.", e.version, e.seconds_ago),
                        ),
                        None => (
                            tr("Browser: extension not connected").to_string(),
                            p.warn,
                            "reIDM's browser extension has not been seen. Click to set it up.".to_string(),
                        ),
                    };
                    if ui.add(egui::Label::new(RichText::new(txt).color(col).size(12.0)).sense(egui::Sense::click())).on_hover_text(tip).clicked() {
                        self.show_integration = true;
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.snap.total_rate > 0.0 {
                            ui.label(RichText::new(rate_human(self.snap.total_rate)).color(p.accent_fg).size(12.0).strong());
                            ui.label(RichText::new(tr("Total rate:")).color(p.text_dim).size(12.0));
                            ui.separator();
                        }
                        if let Some(free) = &self.snap.service.free_space {
                            let dir = self.snap.service.settings.as_ref().map(|s| s.default_dir.as_str());
                            if let Some((text, tip, low)) = crate::model::free_space_line(free, dir) {
                                ui.label(RichText::new(text).color(if low { p.warn } else { p.text_dim }).size(12.0)).on_hover_text(tip);
                                ui.separator();
                            }
                        }
                        if let Some(s) = &self.snap.service.settings {
                            let txt = if s.limit_enabled && s.speed_limit > 0 { crate::i18n::trf("Speed limit: {rate}", &[("rate", &rate_human(s.speed_limit as f64))]) } else { tr("Speed limit: off").into() };
                            let col = if s.limit_enabled { p.warn } else { p.text_dim };
                            if ui.add(egui::Label::new(RichText::new(txt).color(col).size(12.0)).sense(egui::Sense::click())).on_hover_text("Click to change").clicked() {
                                self.open_limiter();
                            }
                            ui.separator();
                        }
                        if let Some(u) = &self.update {
                            if u.checking {
                                ui.label(RichText::new(tr("Checking for updates…")).color(p.text_dim).size(12.0));
                            } else if let Some(e) = &u.error {
                                ui.label(RichText::new(tr("Update check failed")).color(p.warn).size(12.0)).on_hover_text(e);
                            }
                        }
                    });
                });
            });
    }
}
