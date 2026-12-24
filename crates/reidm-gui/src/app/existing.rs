//! *A file of that name is there already*: which of the two to keep.

use super::*;

impl App {
    /// Asked for one download at a time. It goes on meanwhile, and both files are kept until somebody
    /// answers, so nothing is lost by leaving this open.
    pub(super) fn existing_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let asked = &self.vm.there;
        self.there_answered.retain(|id| asked.contains(id));
        let open: Vec<u64> = asked.iter().copied().filter(|id| !self.there_answered.contains(id)).collect();
        if open.len() > self.there_seen {
            self.attention = true;
        }
        self.there_seen = open.len();
        let Some((id, name, there)) = open.first().and_then(|id| self.item(*id)).and_then(|it| Some((it.id, it.file_name().to_string(), it.there.clone()?))) else { return };
        let mut answer = None;
        window("A file of that name is there already").id(egui::Id::unique("existing")).collapsible(false).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label(RichText::new(there.path.file_name().unwrap_or_default().to_string_lossy()).strong());
            label(ui, p, &format!("{} · changed {} · in {}", size_human(there.size), since_human(there.modified, now_secs()), there.path.parent().map(|d| d.display().to_string()).unwrap_or_default()));
            ui.add_space(4.0);
            label(ui, p, &format!("The new one is saved as {name} until you decide."));
            if open.len() > 1 {
                ui.checkbox(&mut self.there_all, format!("The same for the {} others that are waiting", open.len() - 1));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(tr("Keep both")).strong()).clicked() {
                    answer = Some("keep");
                }
                if ui.button(tr("Replace")).on_hover_text("The old file is deleted once the new one is whole").clicked() {
                    answer = Some("replace");
                }
                if ui.button(tr("Skip")).on_hover_text("The old file stays, and this download goes").clicked() {
                    answer = Some("skip");
                }
            });
        });
        let Some(answer) = answer else { return };
        let ids = if std::mem::take(&mut self.there_all) { open } else { vec![id] };
        self.there_answered.extend(ids.iter().copied());
        self.cmd.run(move |c| {
            let failed: Vec<(u64, String)> = ids.iter().filter_map(|id| Some((*id, c.post(&format!("/api/downloads/{id}/existing"), serde_json::json!({ "answer": answer })).err()?))).collect();
            let (_, e) = failed.last().cloned()?;
            reply(move |app: &mut App| {
                // Those still open are asked about again.
                failed.iter().for_each(|(id, _)| _ = app.there_answered.remove(id));
                app.toast(format!("Both files are kept: {e}"));
            })
        });
    }
}
