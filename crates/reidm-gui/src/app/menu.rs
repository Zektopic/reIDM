//! The menu bar.

use super::*;

impl App {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Panel::top("menu")
            .frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::symmetric(8, 4)))
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    // The classic download manager's menu order.
                    ui.menu_button("Tasks", |ui| {
                        if ui.button("Add URL…").clicked() {
                            self.open_add();
                            ui.close();
                        }
                        if ui.button("Add torrent…").clicked() {
                            let clip = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()).map(|t| t.trim().to_string()).filter(|t| t.starts_with("magnet:"));
                            self.torrent.open_with(clip);
                            ui.close();
                        }
                        if ui.button("Add YouTube playlist…").clicked() {
                            self.open_playlist();
                            ui.close();
                        }
                        if ui.button("Add AI model…").on_hover_text("A model from Hugging Face, checked against its SHA-256").clicked() {
                            self.models.open = true;
                            ui.close();
                        }
                        if ui.button("Add image gallery…").on_hover_text("Every image of a gallery, album or profile, through gallery-dl").clicked() {
                            self.open_gallery();
                            ui.close();
                        }
                        if ui.button("Debrid accounts…").on_hover_text("File hosts' links through Real-Debrid, AllDebrid, Premiumize or TorBox").clicked() {
                            self.open_debrid();
                            ui.close();
                        }
                        if ui.button("Statistics…").on_hover_text("What was downloaded each day, and from where").clicked() {
                            self.open_stats();
                            ui.close();
                        }
                        if ui.button("RSS feeds…").on_hover_text("Download new episodes and releases as their feeds list them").clicked() {
                            self.open_feeds();
                            ui.close();
                        }
                        if ui.button("Add batch download…").clicked() {
                            self.batch.open = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Import a URL list…").clicked() {
                            self.import_from_file();
                            ui.close();
                        }
                        if ui.button("Export as a URL list (.txt)…").clicked() {
                            self.export_download_list();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Site Grabber…").clicked() {
                            self.show_grabber = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Exit").on_hover_text("Close the window; downloads carry on in the background").clicked() {
                            self.close_window(ui.ctx());
                        }
                    });
                    ui.menu_button("File", |ui| {
                        if ui.button("Open download").clicked() {
                            self.open_selected(false);
                            ui.close();
                        }
                        if ui.button("Open containing folder").clicked() {
                            self.open_selected(true);
                            ui.close();
                        }
                        if ui.button("Properties…").clicked() {
                            if let Some(id) = self.focus.filter(|id| self.selected.contains(id)) {
                                self.open_props(id);
                            }
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Remove…").clicked() {
                            self.ask_remove();
                            ui.close();
                        }
                        if ui.button("Remove completed…").clicked() {
                            self.delete_completed();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Quit reIDM completely (stops downloads)").clicked() {
                            self.ask_quit(ui.ctx());
                            ui.close();
                        }
                    });
                    ui.menu_button("Downloads", |ui| {
                        if ui.button("Resume").clicked() {
                            self.start_selected();
                            ui.close();
                        }
                        if ui.button("Pause").clicked() {
                            self.stop_selected();
                            ui.close();
                        }
                        if ui.button("Resume all").clicked() {
                            self.start_all();
                            ui.close();
                        }
                        if ui.button("Pause all").clicked() {
                            self.stop_all();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Restart from the beginning…").clicked() {
                            self.restart_selected();
                            ui.close();
                        }
                        if ui.button("Refresh download address…").clicked() {
                            match self.focus.filter(|id| self.selected.contains(id)) {
                                Some(id) => self.open_refresh(id),
                                None => self.toast("Select the download whose address expired"),
                            }
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Start queue").clicked() {
                            self.queue_now(true);
                            ui.close();
                        }
                        if ui.button("Stop queue").clicked() {
                            self.queue_now(false);
                            ui.close();
                        }
                        if ui.button("Queues and schedules…").clicked() {
                            self.open_scheduler();
                            ui.close();
                        }
                        self.when_done_menu(ui);
                        ui.separator();
                        let on = self.snap.service.settings.as_ref().is_some_and(|s| s.limit_enabled);
                        if ui.button(if on { "Speed limiter: turn off" } else { "Speed limiter: turn on" }).clicked() {
                            self.toggle_limiter();
                            ui.close();
                        }
                        if ui.button("Speed limiter settings…").clicked() {
                            self.open_limiter();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Options…").clicked() {
                            self.open_options();
                            ui.close();
                        }
                    });
                    ui.menu_button("View", |ui| {
                        ui.checkbox(&mut self.prefs.dark, "Dark theme");
                        ui.checkbox(&mut self.cats_open, "Show categories");
                        if ui
                            .add_enabled(self.vm.counts.ordered, egui::Checkbox::new(&mut self.prefs.queue_column, "Show each download's place in the queue (#)"))
                            .on_disabled_hover_text("The download service running keeps no queue order; restart reIDM after updating.")
                            .changed()
                        {
                            self.prefs.save();
                        }
                        ui.menu_button("Sidebar", |ui| {
                            let mut changed = ui.checkbox(&mut self.prefs.sidebar, "Show the sidebar").changed();
                            ui.add_enabled_ui(self.prefs.sidebar, |ui| {
                                changed |= ui.checkbox(&mut self.prefs.side_categories, "Categories").changed();
                                changed |= ui.checkbox(&mut self.prefs.side_queues, "Queues").changed();
                                changed |= ui.checkbox(&mut self.prefs.side_grabber, "Grabber").changed();
                            });
                            if changed {
                                self.prefs.save();
                            }
                        });
                        if ui.button("Columns…").on_hover_text("Choose the list's columns and their order").clicked() {
                            self.show_columns = true;
                            ui.close();
                        }
                        if ui.button("Colours and sounds…").clicked() {
                            self.show_look = true;
                            ui.close();
                        }
                        if ui.checkbox(&mut self.prefs.mini, "Mini window").on_hover_text("A small window, always on top, with the speed and what is downloading").changed() {
                            self.prefs.save();
                        }
                        ui.separator();
                        for v in [View::Category(Category::All), View::Unfinished, View::Finished, View::Queue] {
                            if ui.button(v.label()).clicked() {
                                self.view = v;
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("Browser integration…").clicked() {
                            self.show_integration = true;
                            ui.close();
                        }
                    });
                    ui.menu_button("Help", |ui| {
                        if ui.button("Browser integration…").clicked() {
                            self.show_integration = true;
                            ui.close();
                        }
                        if ui.button("Welcome…").on_hover_text("Where downloads go, and connecting the browser").clicked() {
                            self.prefs.welcomed = false;
                            ui.close();
                        }
                        if ui.button("Check for updates").clicked() {
                            self.check_for_updates();
                            ui.close();
                        }
                        if ui.button("About reIDM").clicked() {
                            self.about = true;
                            ui.close();
                        }
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (txt, col) = if self.snap.connected { ("Ready", p.ok) } else { ("Background service not running", p.err) };
                        ui.label(RichText::new(txt).color(col).size(12.0));
                        // Painted: the bundled font has no reliable bullet glyph.
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        icons::dot(ui.painter(), r, col);
                    });
                });
            });
    }
}
