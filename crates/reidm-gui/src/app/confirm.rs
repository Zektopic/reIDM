//! Confirmations before what can't be undone.

use super::*;

impl App {
    /// Ask before what can't be undone. Esc or closing the dialog cancels; Enter takes the
    /// harmless choice, never the one that deletes.
    pub(super) fn confirm_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(c) = &self.confirm else { return };
        let name = |ids: &[u64]| match ids {
            [one] => format!("“{}”", self.item(*one).map(|i| i.file_name().to_string()).unwrap_or_default()),
            many => format!("{} downloads", many.len()),
        };
        // What an unfinished download has so far goes with its entry, whichever button is taken.
        let lost: Vec<u64> = match c {
            Confirm::Remove(ids) => ids.iter().filter_map(|id| self.item(*id)).filter(|i| i.status != Status::Done && i.downloaded > 0).map(|i| i.downloaded).collect(),
            _ => Vec::new(),
        };
        let (title, text, detail) = match c {
            Confirm::Remove(ids) => {
                let mut d = match lost.len() {
                    0 => String::new(),
                    _ if ids.len() == 1 => format!("It isn't finished: the {} it has so far will be deleted. ", size_human(lost[0])),
                    n => format!("{n} of them {} finished: the {} already downloaded will be deleted. ", if n == 1 { "isn't" } else { "aren't" }, size_human(lost.iter().sum())),
                };
                if ids.iter().any(|id| self.item(*id).is_some_and(|i| i.status == Status::Done)) {
                    d.push_str(if self.delete_for_good { "Removing from the list keeps finished files. Deleting them for good can't be undone." } else { "Removing from the list keeps finished files. Deleted files go to the Trash (the Recycle Bin), where you can get them back." });
                }
                ("Remove", format!("Remove {} from the list?", name(ids)), d)
            }
            Confirm::Restart(ids) => {
                let done = ids.iter().filter(|id| self.item(**id).is_some_and(|i| i.status == Status::Done)).count();
                let got: u64 = ids.iter().filter_map(|id| self.item(*id)).filter(|i| i.status != Status::Done).map(|i| i.downloaded).sum();
                let mut d = String::new();
                if got > 0 {
                    d.push_str(&format!("The {} already downloaded will be thrown away. ", size_human(got)));
                }
                if done > 0 {
                    d.push_str("A finished download is fetched again and replaces its file on disk.");
                }
                ("Restart", format!("Start {} again from the beginning?", name(ids)), d)
            }
            Confirm::ClearCompleted(ids) => ("Remove completed", format!("Remove all {} completed downloads from the list?", ids.len()), "The files stay where they are; only the list entries go. This can't be undone.".to_string()),
            Confirm::Close { tray: true } => (
                "reIDM keeps downloading",
                "reIDM is still running in the notification area.".to_string(),
                "Downloads carry on, and the browser keeps handing them to reIDM. Click reIDM's icon to open this window again, or right-click it to quit.".to_string(),
            ),
            Confirm::Close { tray: false } => (
                "reIDM keeps downloading",
                "Downloads carry on in the background when this window is closed.".to_string(),
                "The browser keeps handing downloads to reIDM, and opening reIDM again shows them. To stop everything, choose Quit reIDM completely (also in the File menu).".to_string(),
            ),
            Confirm::Quit(n) => (
                "Quit reIDM",
                match n {
                    0 => "Quit reIDM?".to_string(),
                    1 => "Quit reIDM while a download is running?".to_string(),
                    n => format!("Quit reIDM while {n} downloads are running?"),
                },
                format!(
                    "{}The next download in the browser starts reIDM again, unless you tick the box below.",
                    if *n > 0 { "What is running stops now, and carries on from there the next time reIDM starts. " } else { "" }
                ),
            ),
            Confirm::ClearStatistics => ("Clear statistics", "Forget everything that was counted?".to_string(), "A data quota starts counting again from nothing, so downloads it holds back carry on. This can't be undone.".to_string()),
        };
        let (esc, enter) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Enter)));
        let mut open = true;
        let mut choice: Option<&'static str> = None;
        let mut for_good = self.delete_for_good;
        let mut until_opened = self.until_opened;
        window(title).open(&mut open).show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.label(RichText::new(&text).strong());
            if !detail.is_empty() {
                ui.add_space(4.0);
                label(ui, p, &detail);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let danger = |t: &str| egui::Button::new(RichText::new(t).color(egui::Color32::WHITE)).fill(p.err);
                match c {
                    Confirm::Remove(_) => {
                        // Enter takes it only where it loses nothing.
                        if ui.button(RichText::new(tr("Remove from list")).strong()).clicked() || enter && lost.is_empty() {
                            choice = Some("remove");
                        }
                        if ui.add(danger(if for_good { "Remove and delete the files for good" } else { "Remove and delete the files" })).clicked() {
                            choice = Some(if for_good { "purge-for-good" } else { "purge" });
                        }
                    }
                    Confirm::Restart(_) => {
                        if ui.add(danger("Restart")).clicked() {
                            choice = Some("restart");
                        }
                    }
                    Confirm::ClearCompleted(_) => {
                        if ui.add(danger("Remove them")).clicked() {
                            choice = Some("clear");
                        }
                    }
                    Confirm::Close { tray } => {
                        if ui.button(RichText::new(if *tray { "OK" } else { "Keep downloading in the background" }).strong()).clicked() || enter {
                            choice = Some("close");
                        }
                        if ui.add(danger("Quit reIDM completely")).clicked() {
                            choice = Some("quit");
                        }
                    }
                    Confirm::Quit(_) => {
                        if ui.add(danger("Quit")).clicked() {
                            choice = Some("quit");
                        }
                    }
                    Confirm::ClearStatistics => {
                        if ui.add(danger("Clear them")).clicked() {
                            choice = Some("clear-statistics");
                        }
                    }
                }
                if ui.button(tr("Cancel")).clicked() || esc {
                    choice = Some("cancel");
                }
            });
            if matches!(c, Confirm::Quit(_)) {
                ui.add_space(4.0);
                ui.checkbox(&mut until_opened, "Not until I open it: until then, downloads stay with the browser");
            }
            if matches!(c, Confirm::Remove(_)) {
                ui.add_space(4.0);
                ui.checkbox(&mut for_good, "Delete for good, not to the Trash");
            }
        });
        self.delete_for_good = for_good;
        self.until_opened = until_opened;
        if !open {
            choice = Some("cancel");
        }
        let Some(choice) = choice else { return };
        let Some(c) = self.confirm.take() else { return };
        match (c, choice) {
            (Confirm::Remove(ids), how @ ("remove" | "purge" | "purge-for-good")) => {
                // Each time, the Trash again: deleting for good is chosen one removal at a time.
                self.delete_for_good = false;
                self.remove_ids(&ids, how);
            }
            (Confirm::Restart(ids), "restart") => self.bulk(ids, "restart", |n| format!("Restarted {n} download(s) from the beginning")),
            (Confirm::ClearCompleted(ids), "clear") => {
                for id in &ids {
                    self.selected.remove(id);
                }
                self.bulk(ids, "remove", |n| format!("Removed {n} completed download(s) from the list"));
            }
            (Confirm::Close { tray }, "close") => self.closed_explained(ctx, tray),
            (Confirm::ClearStatistics, "clear-statistics") => self.clear_statistics(),
            (Confirm::Close { .. }, "quit") if self.quit_unexplained() => self.confirm_quit(),
            (Confirm::Close { .. }, "quit") => self.quit_completely(ctx),
            (Confirm::Quit(_), "quit") => {
                (self.prefs.quit_explained, self.prefs.quit_until_opened) = (true, until_opened);
                self.quit_completely(ctx);
            }
            _ => {}
        }
    }
}
