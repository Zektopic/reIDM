//! The site grabber window.

use super::*;

impl App {
    /// The site-grabber window: scan a page, pick what you want, queue it.
    pub(super) fn grabber_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.show_grabber {
            return;
        }
        let mut open = true;
        let mut scan = false;
        let mut export = false;
        let mut import = false;
        /// Addresses, each with its folder, and the queue they wait in if they do.
        type Picked = (Vec<(String, String, String)>, Option<u32>);
        let mut queue: Option<Picked> = None;
        let (named, last) = (self.named_queues(), self.prefs.later_queue);
        let found = std::mem::take(&mut self.grab.found);
        let mut selected = std::mem::take(&mut self.grab.selected);
        let dir = self.grab.folder.dir.clone();
        let room = self.room_in(ctx, Some(&dir));

        egui::Window::new("Site Grabber")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(760.0, 520.0))
            .default_pos(ctx.content_rect().center() - Vec2::new(380.0, 270.0))
            .show(ctx, |ui| {
                label(ui, p, "Page address");
                ui.horizontal(|ui| {
                    let r = ui.add_sized(Vec2::new(430.0, 26.0), egui::TextEdit::singleline(&mut self.grab.url).hint_text("https://example.com/downloads/"));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.add_enabled(!self.grab.scanning, egui::Button::new("Scan")).clicked() || enter) && !self.grab.scanning {
                        scan = true;
                    }
                    if self.grab.scanning {
                        ui.spinner();
                    }
                });
                ui.checkbox(&mut self.grab.whole, "The whole folder: every file in it and in its folders, saved in the same folders")
                    .on_hover_text("For a server's list of a folder (a page called \u{201c}Index of \u{2026}\u{201d}), for ftp:// folders, and for a Google Drive folder that is shared with everybody. Nothing above the folder is looked at.");
                label(ui, p, "For pages that build their links with script, or need you signed in, use the browser extension's Resource grabber instead.");

                ui.add_space(6.0);
                ui.add_enabled_ui(!self.grab.whole, |ui| egui::CollapsingHeader::new("Filters").default_open(false).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        label(ui, p, "Follow links");
                        ui.add(egui::DragValue::new(&mut self.grab.depth).range(0..=3));
                        label(ui, p, if self.grab.depth == 0 { "this page only" } else { "levels deep" });
                        ui.separator();
                        ui.checkbox(&mut self.grab.same_host, "Same host only");
                        ui.checkbox(&mut self.grab.sizes, "Ask for file sizes (slower)");
                    });
                    ui.horizontal(|ui| {
                        label(ui, p, "Types");
                        ui.add_sized(Vec2::new(300.0, 22.0), egui::TextEdit::singleline(&mut self.grab.types).hint_text("zip, iso, mp4 … (blank = all common file types)"));
                    });
                    ui.horizontal(|ui| {
                        label(ui, p, "Include");
                        ui.add_sized(Vec2::new(230.0, 22.0), egui::TextEdit::singleline(&mut self.grab.include).hint_text("/pub/"));
                        label(ui, p, "Exclude");
                        ui.add_sized(Vec2::new(230.0, 22.0), egui::TextEdit::singleline(&mut self.grab.exclude).hint_text("sample"));
                    });
                }));

                if let Some(e) = &self.grab.error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(e).color(p.err).size(12.0));
                }
                if let Some(n) = &self.grab.note {
                    ui.add_space(6.0);
                    ui.label(RichText::new(n).color(p.warn).size(12.0));
                }

                ui.add_space(8.0);
                ui.separator();

                if found.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.label(RichText::new("Scan a page to list the files it links to.\nNothing is downloaded until you say so.").color(p.text_dim));
                    });
                } else {
                    let pick = &mut self.grab.pick;
                    let shown = pick.shown(found.len(), |i| (&found[i].filename, found[i].size));
                    ui.horizontal(|ui| {
                        ui.label(format!("{} files found", found.len()));
                        if let Some(change) = pick.bar(ui) {
                            shown.iter().for_each(|&i| selected[i] = change(selected[i]));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Export list…").clicked() {
                                export = true;
                            }
                            if ui.button("Import list…").clicked() {
                                import = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    // Only the rows in view are laid out: a deep scan can find thousands.
                    egui::ScrollArea::vertical().max_height(list_height(ui, 84.0)).auto_shrink([false, false]).show_rows(ui, 22.0, shown.len(), |ui, range| {
                        for &i in &shown[range] {
                            let f = &found[i];
                            ui.horizontal(|ui| {
                                let icon_rect = egui::Rect::from_min_size(ui.cursor().min, Vec2::splat(16.0));
                                let cat = Category::of(&f.ext.to_ascii_uppercase());
                                icons::file_card(ui.painter(), icon_rect, cat, self.prefs.dark);
                                ui.add_space(20.0);
                                let name = if f.folder.is_empty() { f.filename.clone() } else { format!("{}/{}", f.folder, f.filename) };
                                pick.tick(ui, &shown, (i, selected[i]), RichText::new(&name).size(12.0).color(p.text), &name, |j, on| selected[j] = on)
                                    .on_hover_text(if f.found_on.is_empty() { f.url.clone() } else { format!("{}\nfound on {}", f.url, f.found_on) });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(&f.ext).size(12.0).color(p.text_dim));
                                    if let Some(sz) = f.size {
                                        ui.label(RichText::new(size_human(sz)).size(12.0).color(p.text_dim));
                                    }
                                });
                            });
                        }
                    });
                }

                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    label(ui, p, tr("Save to"));
                    if folder_row(ui, 340.0, &mut self.grab.folder, &self.prefs.recent_dirs) {
                        self.picker.open(ctx, PickFor::GrabDir, Ask::Folder { start: self.grab.folder.dir.clone() });
                    }
                    let needs = found.iter().zip(&selected).filter(|(_, on)| **on).filter_map(|(f, _)| f.size).sum();
                    room_line(ui, p, room, needs);
                });
                ui.horizontal(|ui| {
                    // Counted each frame, collected only when used.
                    let n = selected.iter().filter(|s| **s).count();
                    let chosen = || found.iter().zip(selected.iter()).filter(|(_, s)| **s).map(|(f, _)| (f.url.clone(), f.folder.clone(), f.filename.clone())).collect::<Vec<_>>();
                    if ui.add_enabled(n > 0, egui::Button::new(format!("Download {n} selected"))).clicked() {
                        queue = Some((chosen(), None));
                    }
                    ui.add_enabled_ui(n > 0, |ui| {
                        if let Some(q) = later_buttons(ui, &named, last) {
                            queue = Some((chosen(), Some(q)));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(tr("Close")).clicked() {
                            self.show_grabber = false;
                        }
                    });
                });
            });

        if export {
            let all_urls: Vec<String> = found.iter().map(|f| f.url.clone()).collect();
            self.export_found(all_urls);
        }
        self.grab.found = found;
        self.grab.selected = selected;
        if scan {
            self.start_grab();
        }
        if let Some((files, into)) = queue {
            let later = into.is_some();
            self.remember_queue(into);
            let dir = self.grab.folder.chosen();
            if files.iter().any(|(_, folder, _)| !folder.is_empty()) {
                self.queue_files(files, later, into, dir);
            } else {
                self.queue_urls(files.into_iter().map(|(url, ..)| url).collect(), later, into, dir);
            }
        }
        if import {
            self.import_from_file();
        }
        if !open {
            self.show_grabber = false;
        }
    }
}
