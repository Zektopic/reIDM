//! *Add URL* and *Add batch download*.

use super::*;

impl App {
    pub(super) fn add_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.add.open {
            return;
        }
        let mut open = true;
        let mut submit: Option<bool> = None; // Some(later)
        // With named queues, Download later offers each of them.
        let named = self.named_queues();
        let mut into: Option<u32> = None;
        let dir = self.add.folder.dir.clone();
        let room = self.room_in(ctx, Some(&dir));
        window("Add a download").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(540.0);
            if self.add.outside.is_some() {
                ui.label(RichText::new("Sent by another program or a web page. Nothing is downloaded unless you start it here.").color(p.accent_fg));
                ui.add_space(4.0);
            }
            label(ui, p, "Addresses — one per line, so you can paste a whole batch");
            ui.add_sized(
                Vec2::new(520.0, 96.0),
                egui::TextEdit::multiline(&mut self.add.urls).hint_text("https://example.com/file.zip\nhttps://example.com/another.iso").desired_rows(4),
            );
            let count = self.add.count();
            if count > 1 {
                ui.label(RichText::new(format!("{count} URLs")).color(p.accent_fg).size(12.0));
            }
            ui.add_space(6.0);
            label(ui, p, "Save as (single URL only)");
            ui.add_sized(Vec2::new(520.0, 26.0), egui::TextEdit::singleline(&mut self.add.name).hint_text("(leave blank to use the name from the server)"));
            ui.add_space(6.0);
            label(ui, p, tr("Save to"));
            if folder_row(ui, 380.0, &mut self.add.folder, &self.prefs.recent_dirs) {
                self.picker.open(ctx, PickFor::AddDir, Ask::Folder { start: self.add.folder.dir.clone() });
            }
            room_line(ui, p, room, 0);
            if self.vm.counts.checksums {
                ui.add_space(4.0);
                egui::CollapsingHeader::new("More options").id_salt("add-more").default_open(!self.add.checksum.is_empty()).show(ui, |ui| {
                    label(ui, p, "Expected checksum (single URL only)");
                    ui.add_enabled(count <= 1, egui::TextEdit::singleline(&mut self.add.checksum).hint_text("sha256:9f86d0…  or just the hex").desired_width(500.0));
                    match crate::checksum::parse(&self.add.checksum) {
                        Err(e) => {
                            ui.label(RichText::new(e).color(p.err).size(12.0));
                        }
                        Ok(Some(c)) => label(ui, p, &format!("The finished file is checked against this {} checksum; a mismatch marks the download failed and keeps the file.", c.algo.label())),
                        Ok(None) => label(ui, p, "From the download page, if it gives one (MD5, SHA-1, SHA-256 or SHA-512)."),
                    }
                });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Import list…").clicked() {
                    self.import_from_file();
                }
                if ui.button("Batch with a pattern…").clicked() {
                    self.batch.folder = self.add.folder.clone();
                    self.open_batch();
                }
                label(ui, p, "or paste links — the clipboard is read when this opens");
            });
            ui.add_space(10.0);
            let works = crate::torrent::works(ui, self.add.outside);
            ui.horizontal(|ui| {
                if !works {
                    ui.disable();
                }
                if ui.add_sized(Vec2::new(150.0, 28.0), egui::Button::new(RichText::new(if count > 1 { tr("Start all") } else { tr("Start download") }).strong())).clicked() {
                    submit = Some(false);
                }
                if named.is_empty() {
                    if ui.add_sized(Vec2::new(130.0, 28.0), egui::Button::new(tr("Download later"))).on_hover_text("Add to the scheduled queue without starting").clicked() {
                        submit = Some(true);
                    }
                } else {
                    ui.menu_button(tr("Download later…"), |ui| {
                        if ui.button(tr("Download Later")).clicked() {
                            submit = Some(true);
                            ui.close();
                        }
                        for (q, name) in &named {
                            if ui.button(name).clicked() {
                                submit = Some(true);
                                into = Some(*q);
                                ui.close();
                            }
                        }
                    });
                }
                if ui.add_sized(Vec2::new(80.0, 28.0), egui::Button::new(tr("Cancel"))).clicked() {
                    self.add.open = false;
                }
            });
        });
        if let Some(later) = submit {
            let urls = reidm_core::grabber::parse_url_list(&self.add.urls);
            let dir = self.add.folder.chosen();
            if urls.is_empty() {
                self.toast("Enter an http or https address first");
            } else if urls.len() == 1 {
                let name = Some(self.add.name.trim().to_string()).filter(|n| !n.is_empty());
                let checksum = match crate::checksum::parse(&self.add.checksum) {
                    Ok(c) => c.map(|c| c.json()),
                    Err(e) => return self.toast(format!("The expected checksum: {e}")),
                };
                let mut body = serde_json::json!({ "url": urls[0], "filename": name, "dir": dir, "later": later, "queue": into });
                if let Some(c) = checksum {
                    body["checksum"] = c;
                }
                let typed = std::mem::take(&mut self.add);
                self.cmd.run(move |c| {
                    let r = c.post("/api/downloads", body);
                    reply(move |app: &mut App| match r {
                        Ok(_) => {
                            app.toast(if later { "Added to the scheduled queue" } else { "Download started" });
                            app.saved_into(dir);
                        }
                        Err(e) => {
                            app.toast(format!("Could not add it: {e}"));
                            app.add_again(typed);
                        }
                    })
                });
            } else {
                let typed = std::mem::take(&mut self.add);
                self.queue_batch(serde_json::json!({ "urls": urls, "dir": dir, "later": later, "queue": into }), later, Some(typed));
            }
        }
        if !open {
            self.add.open = false;
        }
    }

    /// Back to the dialog, as it was filled in, after the service refused it.
    pub(super) fn add_again(&mut self, typed: AddState) {
        if !self.add.open {
            self.add = AddState { open: true, ..typed };
        }
    }

    pub(super) fn batch_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.batch.open {
            return;
        }
        let preview = self.batch.expand();
        let dir = self.batch.folder.dir.clone();
        let room = self.room_in(ctx, Some(&dir));
        let mut open = true;
        let mut submit: Option<bool> = None;
        window("Add batch download").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(560.0);
            label(ui, p, "Address with an asterisk (*) where the number or letter goes");
            ui.add_sized(Vec2::new(540.0, 26.0), egui::TextEdit::singleline(&mut self.batch.pattern).hint_text("https://example.com/photos/img*.jpg"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                label(ui, p, "Replace * from");
                ui.add_sized(Vec2::new(70.0, 24.0), egui::TextEdit::singleline(&mut self.batch.from));
                label(ui, p, "to");
                ui.add_sized(Vec2::new(70.0, 24.0), egui::TextEdit::singleline(&mut self.batch.to));
                label(ui, p, "zero-pad to");
                ui.add(egui::DragValue::new(&mut self.batch.width).range(0..=8));
                label(ui, p, "digits");
            });
            label(ui, p, "Numbers (1 to 50) or letters (a to z). Zero-padding to 3 digits gives 001, 002 …");
            ui.add_space(8.0);
            match &preview {
                Ok(urls) if !urls.is_empty() => {
                    ui.label(RichText::new(format!("{} addresses", urls.len())).color(p.accent_fg));
                    ui.label(RichText::new(&urls[0]).size(12.0).color(p.text_dim));
                    if urls.len() > 2 {
                        ui.label(RichText::new("…").size(12.0).color(p.text_dim));
                    }
                    if urls.len() > 1 {
                        ui.label(RichText::new(urls.last().unwrap()).size(12.0).color(p.text_dim));
                    }
                }
                Ok(_) => {}
                Err(e) if !self.batch.pattern.is_empty() => {
                    ui.label(RichText::new(e).color(p.err).size(12.0));
                }
                Err(_) => {}
            }
            ui.add_space(6.0);
            label(ui, p, tr("Save to"));
            if folder_row(ui, 400.0, &mut self.batch.folder, &self.prefs.recent_dirs) {
                self.picker.open(ctx, PickFor::BatchDir, Ask::Folder { start: self.batch.folder.dir.clone() });
            }
            room_line(ui, p, room, 0);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = preview.as_ref().is_ok_and(|u| !u.is_empty());
                if ui.add_enabled(ok, egui::Button::new(RichText::new(tr("Start all")).strong())).clicked() {
                    submit = Some(false);
                }
                if ui.add_enabled(ok, egui::Button::new(tr("Download later"))).clicked() {
                    submit = Some(true);
                }
                if ui.button(tr("Cancel")).clicked() {
                    self.batch.open = false;
                }
            });
        });
        if let (Some(later), Ok(urls)) = (submit, preview) {
            self.queue_urls(urls, later, self.batch.folder.chosen());
            self.batch = BatchState::default();
        }
        if !open {
            self.batch.open = false;
        }
    }
}
