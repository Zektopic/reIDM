//! *Back up…* and *Restore…*: what goes into the file, or comes out of it, asked in one small window.
//! Either can take minutes with unfinished downloads in it, so it runs on a thread of its own.

use super::*;
use reidm_core::backup::{BackupReport, RestoreReport};

pub(super) enum Asked {
    Save { unfinished: bool },
    Restore { path: std::path::PathBuf, options: bool },
}

#[derive(Default)]
pub(super) struct BackupState {
    asked: Option<Asked>,
    /// One under way, and what to say when it is over.
    running: Option<Receiver<String>>,
}

impl App {
    pub(super) fn ask_backup(&mut self) {
        self.backup.asked = Some(Asked::Save { unfinished: false });
    }

    pub(super) fn ask_restore(&mut self) {
        self.picker.open(&self.ctx, PickFor::Restore, Ask::Open { title: "Restore a backup of reIDM", filter: ("Backups", &["zip"]) });
    }

    pub(super) fn restore_picked(&mut self, path: std::path::PathBuf) {
        self.backup.asked = Some(Asked::Restore { path, options: true });
    }

    pub(super) fn backup_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if let Some(said) = self.backup.running.as_ref().and_then(|r| r.try_recv().ok()) {
            self.backup.running = None;
            self.toast(said);
        }
        let Some(mut asked) = self.backup.asked.take() else { return };
        let (mut open, mut go, mut cancelled) = (true, false, false);
        let title = if matches!(asked, Asked::Save { .. }) { "Back up reIDM" } else { "Restore a backup" };
        window(title).open(&mut open).show(ctx, |ui| {
            ui.set_min_width(440.0);
            match &mut asked {
                Asked::Save { unfinished } => {
                    ui.label("The list, the options, queues, rules and feeds, in one file.");
                    let bytes: u64 = self.snap.items.iter().filter(|i| i.status != Status::Done && i.torrent.is_none() && i.request.media.is_none()).map(|i| i.downloaded).sum();
                    ui.checkbox(unfinished, format!("What unfinished downloads have so far, too ({})", size_human(bytes)));
                    label(ui, p, "Without it they start again from the beginning elsewhere, as videos and torrents do in any case.");
                    ui.add_space(4.0);
                    ui.label(RichText::new("Passwords, tokens and cookies are left out: enter those again on the other computer. So are the proxy, remote control and aria2 options. Finished files are not in it either: copy them yourself.").color(p.text_dim));
                }
                Asked::Restore { path, options } => {
                    ui.label(path.display().to_string());
                    label(ui, p, "Its downloads are added to the list, those that aren't finished paused. Nothing in the list is replaced.");
                    ui.checkbox(options, "The options too: they replace those here; queues, rules and feeds are added");
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let what = if matches!(asked, Asked::Save { .. }) { "Choose the file…" } else { "Restore" };
                go = ui.add_enabled(self.backup.running.is_none(), egui::Button::new(RichText::new(what).strong())).clicked();
                if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancelled = true;
                }
            });
        });
        if !go {
            if open && !cancelled {
                self.backup.asked = Some(asked);
            }
            return;
        }
        match asked {
            Asked::Save { unfinished } => {
                let name = format!("reidm-backup-{}.zip", chrono::Local::now().format("%Y-%m-%d"));
                self.picker.open(&self.ctx, PickFor::Backup { unfinished }, Ask::Save { title: "Back up reIDM", name, filter: ("Backups", &["zip"]) });
            }
            Asked::Restore { path, options } => self.in_background("Restoring…", "/api/restore", serde_json::json!({ "path": path, "options": options }), |r: RestoreReport| {
                let mut said = format!("Restored: {} finished, {} paused to download, {} of them with what they had, {} already in the list", r.list.finished, r.list.paused, r.carried_on, r.list.already);
                if let Some(why) = r.list.failed.first() {
                    said.push_str(&format!("; {} couldn't be added ({why})", r.list.failed.len()));
                }
                said
            }),
        }
    }

    pub(super) fn backup_to(&mut self, path: std::path::PathBuf, unfinished: bool) {
        // The system's own window has asked about a file that is there.
        let body = serde_json::json!({ "path": path, "unfinished": unfinished, "replace": true });
        self.in_background("Backing up…", "/api/backup", body, move |r: BackupReport| {
            let mut said = format!("Backed up {} download(s) to {}", r.downloads, path.display());
            if unfinished {
                said.push_str(&format!(", with the data of {}", r.parts));
            }
            if r.passwords_left_out > 0 {
                said.push_str(&format!("; the password in {} address(es) is left out", r.passwords_left_out));
            }
            said
        });
    }

    fn in_background<T: serde::de::DeserializeOwned>(&mut self, now: &str, path: &'static str, body: serde_json::Value, say: impl FnOnce(T) -> String + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (client, ctx) = (self.client.with_timeout(Duration::from_secs(6 * 3600)), self.ctx.clone());
        std::thread::spawn(move || {
            let said = client.post_json::<T>(path, body).map_or_else(|e| e, say);
            let _ = tx.send(said);
            ctx.request_repaint();
        });
        self.backup.running = Some(rx);
        self.toast(now);
    }
}
