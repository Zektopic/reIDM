//! The menu bar.

use super::*;

impl App {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Panel::top("menu")
            .frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::symmetric(8, 4)))
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    // The classic download manager's menu order.
                    ui.menu_button(tr("Tasks"), |ui| {
                        if ui.button(tr("Add URL…")).clicked() {
                            self.open_add();
                            ui.close();
                        }
                        if ui.button(tr("Add torrent…")).clicked() {
                            let clip = arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()).map(|t| t.trim().to_string()).filter(|t| t.starts_with("magnet:"));
                            self.torrent.open_with(clip);
                            ui.close();
                        }
                        if ui.button(tr("Add YouTube playlist…")).clicked() {
                            self.open_playlist();
                            ui.close();
                        }
                        if ui.button(tr("Add AI model…")).on_hover_text("A model from Hugging Face, checked against its SHA-256").clicked() {
                            self.models.open = true;
                            ui.close();
                        }
                        if ui.button(tr("Add image gallery…")).on_hover_text("Every image of a gallery, album or profile, through gallery-dl").clicked() {
                            self.open_gallery();
                            ui.close();
                        }
                        if ui.button(tr("Debrid accounts…")).on_hover_text("File hosts' links through Real-Debrid, AllDebrid, Premiumize or TorBox").clicked() {
                            self.open_debrid();
                            ui.close();
                        }
                        if ui.button(tr("Statistics…")).on_hover_text("What was downloaded each day, and from where").clicked() {
                            self.open_stats();
                            ui.close();
                        }
                        if ui.button(tr("RSS feeds…")).on_hover_text("Download new episodes and releases as their feeds list them").clicked() {
                            self.open_feeds();
                            ui.close();
                        }
                        if ui.button(tr("Add batch download…")).clicked() {
                            self.batch.open = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Import a list…")).clicked() {
                            self.import_from_file();
                            ui.close();
                        }
                        if ui.button(tr("Export as a URL list (.txt)…")).clicked() {
                            self.export_download_list();
                            ui.close();
                        }
                        if ui.button(tr("Export the whole list (.json)…")).clicked() {
                            self.export_whole_list();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Site Grabber…")).clicked() {
                            self.show_grabber = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Exit")).on_hover_text("Close the window; downloads carry on in the background").clicked() {
                            self.close_window(ui.ctx());
                        }
                    });
                    ui.menu_button(tr("File"), |ui| {
                        if ui.button(tr("Open download")).clicked() {
                            self.open_selected(false);
                            ui.close();
                        }
                        if ui.button(tr("Open containing folder")).clicked() {
                            self.open_selected(true);
                            ui.close();
                        }
                        if ui.button(tr("Properties…")).clicked() {
                            if let Some(id) = self.focus.filter(|id| self.selected.contains(id)) {
                                self.open_props(id);
                            }
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Remove…")).clicked() {
                            self.ask_remove();
                            ui.close();
                        }
                        if ui.button(tr("Remove completed…")).clicked() {
                            self.delete_completed();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Quit reIDM completely (stops downloads)")).clicked() {
                            self.ask_quit(ui.ctx());
                            ui.close();
                        }
                    });
                    ui.menu_button(tr("Downloads"), |ui| {
                        if ui.button(tr("Resume")).clicked() {
                            self.start_selected();
                            ui.close();
                        }
                        if ui.button(tr("Pause")).clicked() {
                            self.stop_selected();
                            ui.close();
                        }
                        if ui.button(tr("Resume all")).clicked() {
                            self.start_all();
                            ui.close();
                        }
                        if ui.button(tr("Pause all")).clicked() {
                            self.stop_all();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Restart from the beginning…")).clicked() {
                            self.restart_selected();
                            ui.close();
                        }
                        if ui.button(tr("Refresh download address…")).clicked() {
                            match self.focus.filter(|id| self.selected.contains(id)) {
                                Some(id) => self.open_refresh(id),
                                None => self.toast("Select the download whose address expired"),
                            }
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Start queue")).clicked() {
                            self.queue_now(true);
                            ui.close();
                        }
                        if ui.button(tr("Stop queue")).clicked() {
                            self.queue_now(false);
                            ui.close();
                        }
                        if ui.button(tr("Queues and schedules…")).clicked() {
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
                        if ui.button(tr("Speed limiter settings…")).clicked() {
                            self.open_limiter();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr("Options…")).clicked() {
                            self.open_options();
                            ui.close();
                        }
                    });
                    ui.menu_button(tr("View"), |ui| {
                        ui.checkbox(&mut self.prefs.dark, tr("Dark theme"));
                        ui.checkbox(&mut self.cats_open, tr("Show categories"));
                        if ui
                            .add_enabled(self.vm.counts.ordered, egui::Checkbox::new(&mut self.prefs.queue_column, "Show each download's place in the queue (#)"))
                            .on_disabled_hover_text("The download service running keeps no queue order; restart reIDM after updating.")
                            .changed()
                        {
                            self.prefs.save();
                        }
                        ui.menu_button(tr("Sidebar"), |ui| {
                            let mut changed = ui.checkbox(&mut self.prefs.sidebar, tr("Show the sidebar")).changed();
                            ui.add_enabled_ui(self.prefs.sidebar, |ui| {
                                changed |= ui.checkbox(&mut self.prefs.side_categories, tr("Categories")).changed();
                                changed |= ui.checkbox(&mut self.prefs.side_queues, tr("Queues")).changed();
                                changed |= ui.checkbox(&mut self.prefs.side_grabber, tr("Grabber")).changed();
                            });
                            if changed {
                                self.prefs.save();
                            }
                        });
                        if ui.button(tr("Columns…")).on_hover_text("Choose the list's columns and their order").clicked() {
                            self.show_columns = true;
                            ui.close();
                        }
                        if ui.button(tr("Colours and sounds…")).clicked() {
                            self.show_look = true;
                            ui.close();
                        }
                        ui.menu_button(tr("Language"), |ui| {
                            let mut pick: Option<Option<String>> = None;
                            let sys = crate::i18n::system_language().and_then(|c| crate::i18n::LANGUAGES.iter().find(|(l, _)| *l == c)).map_or("English", |(_, n)| *n);
                            if ui.radio(self.prefs.language.is_none(), format!("{} ({sys})", tr("System language"))).clicked() {
                                pick = Some(None);
                            }
                            ui.separator();
                            for (code, name) in crate::i18n::LANGUAGES {
                                if ui.radio(self.prefs.language.as_deref() == Some(code), name).clicked() {
                                    pick = Some(Some(code.to_string()));
                                }
                            }
                            if let Some(choice) = pick {
                                let code = choice.as_deref().or(crate::i18n::system_language()).unwrap_or("en");
                                let lang = crate::i18n::set(code);
                                if !crate::i18n::apply_fonts(ui.ctx(), lang) {
                                    self.toast("This language needs a font with its characters (Noto Sans CJK): install one, and restart reIDM");
                                }
                                self.prefs.language = choice;
                                self.prefs.save();
                                ui.close();
                            }
                        });
                        if ui.checkbox(&mut self.prefs.mini, tr("Mini window")).on_hover_text("A small window, always on top, with the speed and what is downloading").changed() {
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
                        if ui.button(tr("Browser integration…")).clicked() {
                            self.show_integration = true;
                            ui.close();
                        }
                    });
                    ui.menu_button(tr("Help"), |ui| {
                        if ui.button(tr("Browser integration…")).clicked() {
                            self.show_integration = true;
                            ui.close();
                        }
                        if ui.button(tr("Welcome…")).on_hover_text("Where downloads go, and connecting the browser").clicked() {
                            self.prefs.welcomed = false;
                            ui.close();
                        }
                        if ui.button(tr("Check for updates")).clicked() {
                            self.check_for_updates();
                            ui.close();
                        }
                        if ui.button(tr("About reIDM")).clicked() {
                            self.about = true;
                            ui.close();
                        }
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (txt, col) = if self.snap.connected { (tr("Ready"), p.ok) } else { (tr("Background service not running"), p.err) };
                        ui.label(RichText::new(txt).color(col).size(12.0));
                        // Painted: the bundled font has no reliable bullet glyph.
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        icons::dot(ui.painter(), r, col);
                    });
                });
            });
    }
}
