//! The *Download complete* window.

use super::*;

impl App {
    /// The "Download complete" window, one finished download at a time.
    pub(super) fn complete_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(&id) = self.completed.first() else { return };
        let Some(it) = self.item(id).cloned() else {
            self.completed.remove(0);
            return;
        };
        let mut close = false;
        let mut action: Option<&'static str> = None;
        let (mut never, mut extract, mut props) = (false, false, false);
        egui::Window::new("Download complete")
            .id(egui::Id::unique(("complete", id)))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -40.0))
            .show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                    icons::file_card(ui.painter(), r, self.vm.types().category(&it), self.prefs.dark);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(it.file_name()).strong());
                        let folder = it.torrent.as_ref().and_then(|t| t.folder.clone()).or_else(|| it.path.parent().map(|d| d.to_path_buf()));
                        ui.label(RichText::new(format!("{} · {}", it.size.map(size_human).unwrap_or_default(), folder.map(|d| d.display().to_string()).unwrap_or_default())).color(p.text_dim).size(12.0));
                    });
                });
                if let Some(t) = it.time_taken() {
                    ui.label(RichText::new(format!("Took {t}")).color(p.text_dim).size(12.0));
                }
                if self.completed.len() > 1 {
                    ui.label(RichText::new(format!("and {} more finished", self.completed.len() - 1)).color(p.text_dim).size(12.0));
                }
                use reidm_core::extract::{kind_of, volume_of, Extraction};
                match &it.extracted {
                    Some(Extraction::Running) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            label(ui, p, "extracting…");
                        });
                    }
                    Some(Extraction::Done { folder, files, .. }) => {
                        ui.label(RichText::new(format!("Extracted: {files} file(s) in {}", folder.display())).color(p.ok).size(12.0));
                    }
                    Some(Extraction::Failed { error }) => {
                        ui.label(RichText::new(format!("Not extracted: {error}")).color(p.err).size(12.0));
                    }
                    None => {}
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(tr("Open")).strong()).clicked() {
                        action = Some("open");
                    }
                    if ui.button(tr("Open folder")).clicked() {
                        action = Some("folder");
                    }
                    let archive = it.torrent.is_none() && it.request.media.is_none() && (kind_of(&it.path).is_some() || volume_of(&it.path).is_some());
                    let failed = match &it.extracted {
                        Some(Extraction::Failed { error }) => Some(error.as_str()),
                        _ => None,
                    };
                    if failed.is_some_and(|e| e.contains("password")) {
                        // Asked for there.
                        props = ui.button(tr("Properties…")).clicked();
                    } else if archive && (it.extracted.is_none() || failed.is_some()) {
                        extract = ui.button(tr("Extract")).on_hover_text("Into a folder beside it, named after it").clicked();
                    }
                    if ui.button(tr("Close")).clicked() {
                        close = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Don't show again").clicked() {
                            never = true;
                        }
                    });
                });
            });
        // The window stays, and says how it goes.
        if extract {
            self.action(id, "extract");
        }
        if props {
            self.open_props(id);
            close = true;
        }
        if let Some(a) = action {
            self.action(id, a);
            close = true;
        }
        if never {
            self.prefs.on_finish = Some(crate::notify::OnFinish::Nothing);
            self.prefs.save();
            self.completed.clear();
            self.toast("Turn it back on in Options › General");
        } else if close {
            self.completed.retain(|x| *x != id);
        }
    }
}
