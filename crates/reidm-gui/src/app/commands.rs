//! What the window asks the service to do, and the bookkeeping around it.

use super::*;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

impl App {
    // ── update checking ──────────────────────────────────────────────────

    /// Kick off a check on a worker thread: it talks to the network and must not block a frame.
    pub(super) fn check_for_updates(&mut self) {
        if self.update_rx.is_some() {
            return;
        }
        if let Some(u) = &mut self.update {
            u.checking = true;
            u.error = None;
        } else {
            self.update = Some(UpdateOffer {
                version: String::new(),
                release: None,
                way: reidm_core::update::way(),
                installer: Installer::NotAsked,
                dismissed: false,
                checking: true,
                error: None,
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let token = reidm_core::update::token_from_env();
            let r = reidm_core::update::check(reidm_core::update::REPO, env!("CARGO_PKG_VERSION"), token.as_deref(), &reidm_core::saved_settings(&crate::prefs::data_dir()))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(r);
        });
    }

    pub(super) fn poll_update(&mut self) {
        if let Some(u) = &mut self.update {
            if let Installer::Coming { done, .. } = &u.installer {
                if let Ok(r) = done.try_recv() {
                    u.installer = r.map_or_else(Installer::Failed, Installer::Ready);
                }
            }
        }
        let Some(rx) = &self.update_rx else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.update_rx = None;
        match result {
            Ok(Some(rel)) => {
                if let Some(u) = &mut self.update {
                    // Another version than the one fetched: that one is no use any more.
                    if u.version != rel.version() {
                        u.installer = Installer::NotAsked;
                    }
                    u.version = rel.version().to_string();
                    u.release = Some(rel);
                    u.checking = false;
                    u.dismissed = false;
                }
            }
            Ok(None) => {
                self.update = None;
                self.toast(format!("reIDM {} is up to date", env!("CARGO_PKG_VERSION")));
            }
            Err(e) => {
                if let Some(u) = &mut self.update {
                    u.checking = false;
                    u.error = Some(e);
                }
            }
        }
    }

    /// Fetch the new version's installer, on a thread of its own.
    pub(super) fn fetch_update(&mut self) {
        let Some(u) = &mut self.update else { return };
        let Some(rel) = u.release.clone() else { return };
        let data = crate::prefs::data_dir();
        let os = std::env::consts::OS;
        let part = match reidm_core::update::place(&rel, os, &data) {
            Ok(p) => PathBuf::from(format!("{}.part", p.display())),
            Err(e) => {
                u.installer = Installer::Failed(format!("{e:#}"));
                return;
            }
        };
        let (tx, done) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        u.installer = Installer::Coming { done, stop: stop.clone(), part };
        std::thread::spawn(move || {
            let _ = tx.send(reidm_core::update::fetch(&rel, os, &data, &stop, &reidm_core::saved_settings(&data)).map_err(|e| format!("{e:#}")));
        });
    }

    /// Open the installer that was fetched, if it is still what it was: as a double click on it would, so
    /// that the system's own installer asks for whatever rights it needs. reIDM never does.
    pub(super) fn open_installer(&mut self) {
        let Some(u) = &mut self.update else { return };
        let Installer::Ready(path) = &u.installer else { return };
        let sum = u.release.as_ref().and_then(|r| r.asset_for(std::env::consts::OS)).and_then(|a| a.sha256());
        if !sum.is_some_and(|s| reidm_core::update::matches(path, &s)) {
            u.installer = Installer::Failed("the installer has changed since it was downloaded, so it isn't opened; download it again".into());
            return;
        }
        // Run directly on Windows: it is a program, and handing one to the shell's file handler can end
        // in the browser.
        #[cfg(windows)]
        if let Err(e) = std::process::Command::new(path).spawn() {
            u.installer = Installer::Failed(format!("Windows would not start the installer: {e}"));
        }
        #[cfg(not(windows))]
        open_external(&path.to_string_lossy());
    }

    // ── commands ─────────────────────────────────────────────────────────
    //
    // Each runs on the command thread; its result comes back as a toast.

    /// One action on many downloads, in one request.
    pub(super) fn bulk(&mut self, ids: Vec<u64>, action: &'static str, done: impl FnOnce(usize) -> String + Send + 'static) {
        if ids.is_empty() {
            return;
        }
        self.cmd.run(move |c| {
            let r = c.bulk(&ids, action);
            reply(move |app: &mut App| match r {
                Ok((n, None)) => app.toast(done(n)),
                Ok((0, Some(e))) => app.toast(format!("Could not {}: {e}", action.replace('-', " "))),
                Ok((n, Some(e))) => app.toast(format!("{} — {e}", done(n))),
                Err(e) => app.toast(format!("Could not {}: {e}", action.replace('-', " "))),
            })
        });
    }

    /// A single action whose failure is worth saying (open, seed…).
    pub(super) fn action(&self, id: u64, what: &'static str) {
        self.cmd.run(move |c| {
            let r = c.post(&format!("/api/downloads/{id}/{what}"), serde_json::json!({}));
            r.err().and_then(|e| reply(move |app: &mut App| app.toast(format!("Could not {}: {e}", what.replace('-', " ")))))
        });
    }

    pub(super) fn start_selected(&mut self) {
        let ids: Vec<u64> = self.selected_items().iter().filter(|i| i.status.is_stopped()).map(|i| i.id).collect();
        if ids.is_empty() {
            return self.toast("Select a paused or failed download to resume");
        }
        self.bulk(ids, "resume", |n| format!("Resumed {n} download(s)"));
    }

    pub(super) fn stop_selected(&mut self) {
        let ids: Vec<u64> = self.selected_items().iter().filter(|i| i.can_pause()).map(|i| i.id).collect();
        if ids.is_empty() {
            return self.toast("Select a running download to pause");
        }
        self.bulk(ids, "pause", |n| format!("Paused {n} download(s)"));
    }

    /// End the selected live recordings, each of them kept as a finished file.
    pub(super) fn keep_selected(&mut self) {
        let ids: Vec<u64> = self.selected_items().iter().filter(|i| i.recording).map(|i| i.id).collect();
        self.bulk(ids, "keep", |n| format!("Finishing {n} recording(s)"));
    }

    pub(super) fn stop_all(&mut self) {
        let ids: Vec<u64> = self.snap.items.iter().filter(|i| i.can_pause()).map(|i| i.id).collect();
        if ids.is_empty() {
            return self.toast("Nothing is downloading");
        }
        self.bulk(ids, "pause", |n| format!("Paused {n} download(s)"));
    }

    pub(super) fn start_all(&mut self) {
        let ids: Vec<u64> = self.snap.items.iter().filter(|i| i.status.is_stopped()).map(|i| i.id).collect();
        if ids.is_empty() {
            return self.toast("Nothing is paused");
        }
        self.bulk(ids, "resume", |n| format!("Resumed {n} download(s)"));
    }

    /// Ask first: restarting throws away what has arrived, and for a finished download replaces
    /// the file.
    pub(super) fn restart_selected(&mut self) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return self.toast("Select a download to restart");
        }
        self.confirm = Some(Confirm::Restart(ids));
    }

    pub(super) fn set_queued(&mut self, queued: bool) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return self.toast("Select a download first");
        }
        self.bulk(ids, if queued { "schedule" } else { "unschedule" }, move |n| match (queued, n) {
            (true, 0) => "Finished downloads can't be added to the scheduled queue".to_string(),
            (true, n) => format!("{n} added to the scheduled queue"),
            (false, n) => format!("{n} removed from the scheduled queue"),
        });
    }

    pub(super) fn queue_now(&mut self, start: bool) {
        self.cmd.run(move |c| {
            let r = c.post(&format!("/api/queue/{}", if start { "start" } else { "stop" }), serde_json::json!({}));
            let r = r.map(|t| serde_json::from_str::<serde_json::Value>(&t).ok().and_then(|v| v["count"].as_u64()).unwrap_or(0));
            reply(move |app: &mut App| match r {
                Ok(0) if start => app.toast("Nothing in the scheduled queue is waiting to start"),
                Ok(0) => app.toast("Nothing in the scheduled queue is running"),
                Ok(n) => app.toast(if start { format!("Started the queue: {n} download(s)") } else { format!("Stopped the queue: {n} download(s)") }),
                Err(e) => app.toast(format!("Could not {} the queue: {e}", if start { "start" } else { "stop" })),
            })
        });
    }

    /// Move the selected unfinished downloads in the queue, as one block in their own order.
    pub(super) fn move_selected(&mut self, to: crate::queue::To) {
        let picked: HashSet<u64> = self.selected.iter().copied().filter(|id| self.vm.places.contains_key(id)).collect();
        if picked.is_empty() {
            return self.toast("Select a download that hasn't finished: only those wait in the queue");
        }
        if !crate::queue::can_move(&self.vm.queue, &picked, to) {
            return;
        }
        let ids: Vec<u64> = self.vm.queue.iter().copied().filter(|id| picked.contains(id)).collect();
        self.cmd.run(move |c| {
            let r: Result<serde_json::Value, String> = c.post_json("/api/downloads/bulk", serde_json::json!({ "action": "move", "to": to.wire(), "ids": ids }));
            let refused = r.as_ref().ok().and_then(|v| v["results"].as_array().into_iter().flatten().find_map(|r| r["error"].as_str().map(str::to_string)));
            match (r, refused) {
                (Err(e), _) | (Ok(_), Some(e)) => reply(move |app: &mut App| app.toast(format!("Could not move them: {e}"))),
                _ => None,
            }
        });
    }

    /// Ask first, with the count: this empties the history, with no undo.
    /// Dropped in the list, sorted by the queue: right before or after another one.
    pub(super) fn move_beside(&mut self, ids: Vec<u64>, target: u64, after: bool) {
        let ids: Vec<u64> = self.vm.queue.iter().copied().filter(|id| ids.contains(id)).collect();
        if ids.is_empty() || ids.contains(&target) {
            return;
        }
        #[cfg(test)]
        {
            self.moved_beside = Some((ids.clone(), target, after));
        }
        self.cmd.run(move |c| {
            let to = if after { "after" } else { "before" };
            let r: Result<serde_json::Value, String> = c.post_json("/api/downloads/bulk", serde_json::json!({ "action": "move", "to": to, "target": target, "ids": ids }));
            r.err().and_then(|e| reply(move |app: &mut App| app.toast(format!("Could not move them: {e}"))))
        });
    }

    pub(super) fn delete_completed(&mut self) {
        let done: Vec<u64> = self.snap.items.iter().filter(|i| i.status == Status::Done).map(|i| i.id).collect();
        if done.is_empty() {
            return self.toast("There are no completed downloads");
        }
        self.confirm = Some(Confirm::ClearCompleted(done));
    }

    pub(super) fn pick_new_folder(&mut self) {
        let start = self.selected_items().first().and_then(|i| i.path.parent()).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        self.picker.open(&self.ctx, PickFor::MoveTo(self.selected_ids()), Ask::Folder { start });
    }

    fn move_to_folder(&mut self, ids: Vec<u64>, dir: String) {
        self.cmd.run(move |c| {
            let r = c.bulk_with(&ids, serde_json::json!({ "action": "relocate", "dir": dir }));
            reply(move |app: &mut App| {
                app.toast(match r {
                    Ok((n, None)) => format!("Moving {n} download(s) to {dir}"),
                    Ok((0, Some(e))) => format!("Not moved: {e}"),
                    Ok((n, Some(e))) => format!("Moving {n} download(s) to {dir}. Not all of them: {e}"),
                    Err(e) => format!("Not moved: {e}"),
                })
            })
        });
    }

    pub(super) fn ask_remove(&mut self) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return self.toast("Select the downloads to remove");
        }
        self.confirm = Some(Confirm::Remove(ids));
    }

    /// Right-click › *Remove from list*: at once when only entries go, with the question first
    /// when an unfinished download's data would go with them.
    pub(super) fn remove_or_ask(&mut self) {
        if self.selected_items().iter().any(|i| i.status != Status::Done && i.downloaded > 0) {
            return self.ask_remove();
        }
        let ids = self.selected_ids();
        self.remove_ids(&ids, "remove");
    }

    /// Stop the background service too, and close the window. Downloads carry on from where
    /// they stopped the next time reIDM starts.
    pub(super) fn quit_completely(&mut self, ctx: &egui::Context) {
        self.prefs.close_explained = true;
        self.prefs.save();
        let (ctx, until_opened) = (ctx.clone(), self.prefs.quit_until_opened);
        self.cmd.run(move |c| {
            let r = c.post("/api/shutdown", serde_json::json!({ "until_opened": until_opened }));
            reply(move |app: &mut App| match r {
                Ok(_) => app.close_window(&ctx),
                // Stopped already, which is what was asked for.
                Err(_) if !app.snap.connected => app.close_window(&ctx),
                Err(e) => app.toast(format!("Could not stop the background service: {e}")),
            })
        });
    }

    /// `how`: `remove` (the files stay), `purge` (to the Trash) or `purge-for-good`.
    pub(super) fn remove_ids(&mut self, ids: &[u64], how: &'static str) {
        for id in ids {
            self.selected.remove(id);
        }
        self.bulk(ids.to_vec(), how, move |n| match (how, n) {
            ("purge", 1) => "Download removed, its file moved to the Trash".to_string(),
            ("purge", n) => format!("{n} downloads removed, their files moved to the Trash"),
            ("purge-for-good", 1) => "Download and file deleted".to_string(),
            ("purge-for-good", n) => format!("{n} downloads and their files deleted"),
            (_, 1) => "Download removed from the list".to_string(),
            (_, n) => format!("{n} downloads removed from the list"),
        });
    }

    /// Set the service's settings, then say how it went.
    pub(super) fn save_settings(&self, patch: serde_json::Value, done: impl FnOnce(&mut App, Result<(), String>) + Send + 'static) {
        self.cmd.run(move |c| {
            let r = c.post("/api/settings", patch).map(|_| ());
            reply(move |app: &mut App| done(app, r))
        });
    }

    pub(super) fn report_batch(&mut self, results: Result<Vec<BatchResult>, String>, later: bool) {
        match results {
            Ok(results) => {
                let count = |k: &str| results.iter().filter(|r| r.outcome.as_deref() == Some(k)).count();
                let new = count("new");
                let resumed = count("existing");
                let have = count("already_complete");
                let failed = results.iter().filter(|r| r.error.is_some()).count();
                let mut parts = Vec::new();
                if new > 0 {
                    parts.push(if later { format!("{new} added to the queue") } else { format!("{new} queued") });
                }
                if resumed > 0 {
                    parts.push(format!("{resumed} {}", if later { "already listed" } else { "resumed" }));
                }
                if have > 0 {
                    parts.push(format!("{have} already downloaded"));
                }
                if failed > 0 {
                    parts.push(format!("{failed} failed"));
                }
                if let Some(first) = results.iter().find(|r| r.error.is_some()) {
                    parts.push(format!("— {}: {}", first.url, first.error.clone().unwrap_or_default()));
                }
                self.toast(if parts.is_empty() { "Nothing to add".to_string() } else { parts.join(", ") });
            }
            Err(e) => self.toast(format!("could not queue: {e}")),
        }
    }

    /// Queue every URL in a line- or file-shaped list, and say what happened.
    pub(super) fn queue_urls(&mut self, urls: Vec<String>, later: bool, into: Option<u32>, dir: Option<String>) {
        if urls.is_empty() {
            return self.toast("No URLs to add");
        }
        self.queue_batch(serde_json::json!({ "urls": urls, "dir": dir, "later": later, "queue": into }), later, None);
    }

    /// Files of a whole folder, each into its folder.
    pub(super) fn queue_files(&mut self, files: Vec<(String, String, String)>, later: bool, into: Option<u32>, dir: Option<String>) {
        let items: Vec<serde_json::Value> = files.into_iter().map(|(url, folder, name)| serde_json::json!({ "url": url, "folder": folder, "filename": name })).collect();
        self.queue_batch(serde_json::json!({ "items": items, "dir": dir, "later": later, "queue": into }), later, None);
    }

    /// `typed`: the Add URL dialog this came from, to go back to if the service refuses it all.
    pub(super) fn queue_batch(&mut self, body: serde_json::Value, later: bool, typed: Option<AddState>) {
        self.toast("Adding…");
        let dir = body["dir"].as_str().map(str::to_string);
        self.cmd.run(move |c| {
            // A big batch can keep the service busy for a while.
            let r = c.with_timeout(Duration::from_secs(600)).batch(body);
            reply(move |app: &mut App| {
                let refused = r.is_err();
                if r.as_ref().is_ok_and(|all| all.iter().any(|one| one.error.is_none())) {
                    app.saved_into(dir);
                }
                app.report_batch(r, later);
                if let (true, Some(t)) = (refused, typed) {
                    app.add_again(t);
                }
            })
        });
    }

    /// *Download later* offers this queue first from now on.
    pub(super) fn remember_queue(&mut self, into: Option<u32>) {
        if into.is_some() && into != self.prefs.later_queue {
            self.prefs.later_queue = into;
            self.prefs.save();
        }
    }

    /// The service took downloads into this folder: it is offered again.
    pub(super) fn saved_into(&mut self, dir: Option<String>) {
        if dir.is_some_and(|d| self.prefs.saved_into(&d)) {
            self.prefs.save();
        }
    }

    fn default_dir(&self) -> Option<&str> {
        self.snap.service.settings.as_ref().map(|s| s.default_dir.as_str())
    }

    /// Bytes free, and how many of them reIDM leaves, in `dir` or the download folder.
    pub(super) fn room_in(&mut self, ctx: &egui::Context, dir: Option<&str>) -> Option<(u64, u64)> {
        let s = self.snap.service.settings.as_ref()?;
        let keep = s.min_free_space_mib.unwrap_or(0).saturating_mul(1 << 20);
        Some((self.rooms.free(ctx, dir.unwrap_or(&s.default_dir))?, keep))
    }

    pub(super) fn open_batch(&mut self) {
        let mut folder = std::mem::take(&mut self.batch.folder);
        folder.follow(self.default_dir());
        (self.batch.folder, self.batch.open) = (folder, true);
    }

    pub(super) fn open_grabber(&mut self) {
        let mut folder = std::mem::take(&mut self.grab.folder);
        folder.follow(self.default_dir());
        (self.grab.folder, self.show_grabber) = (folder, true);
    }

    /// Open the Add URL dialog, with whatever links are on the clipboard.
    pub(super) fn open_add(&mut self) {
        if self.add.urls.trim().is_empty() && self.prefs.clipboard {
            // The dialog doesn't wait for them, and they give way to what was typed meanwhile.
            self.clip().text(|app, text| {
                if app.add.open && app.add.urls.trim().is_empty() {
                    app.add.urls = reidm_core::grabber::parse_url_list(&text).join("\n");
                }
            });
        }
        let mut folder = std::mem::take(&mut self.add.folder);
        folder.follow(self.default_dir());
        (self.add.folder, self.add.open) = (folder, true);
    }

    /// Read URLs from a text file.
    pub(super) fn import_from_file(&mut self) {
        self.picker.open(&self.ctx, PickFor::Import, Ask::Open { title: "Import downloads", filter: ("Lists", &["txt", "list", "csv", "json", "meta4", "metalink"]) });
    }

    /// Queue the downloads in a URL list.
    pub(super) fn import_path(&mut self, path: &std::path::Path) {
        let path = path.to_path_buf();
        // Read and taken apart on the command thread: it may be large, or on a slow drive.
        self.cmd.run(move |c| {
            let text = match list_text(&path) {
                Ok(t) => t,
                Err(e) => return reply(move |app: &mut App| app.toast(format!("could not read {}: {e}", path.display()))),
            };
            // A whole list (File › Export the whole list): back as it was.
            if let Ok(list) = serde_json::from_str::<reidm_core::listfile::ListFile>(&text) {
                let body = serde_json::to_value(&list).unwrap_or_default();
                let r: Result<reidm_core::listfile::ImportReport, String> = c.with_timeout(Duration::from_secs(300)).post_json("/api/import", body);
                return reply(move |app: &mut App| match r {
                    Ok(r) => {
                        let mut msg = format!("Imported: {} finished, {} paused to download, {} already in the list", r.finished, r.paused, r.already);
                        if !r.failed.is_empty() {
                            msg.push_str(&format!("; {} couldn't be added ({})", r.failed.len(), r.failed[0]));
                        }
                        app.toast(msg);
                    }
                    Err(e) => app.toast(format!("Could not import the list: {e}")),
                });
            }
            if reidm_core::metalink::is_metalink(&text) {
                return reply(move |app: &mut App| app.queue_batch(serde_json::json!({ "data": text }), false, None));
            }
            let urls = reidm_core::grabber::parse_url_list(&text);
            reply(move |app: &mut App| app.queue_urls(urls, false, None, None))
        });
    }

    /// Write the download list as plain URLs: first, where.
    pub(super) fn export_download_list(&mut self) {
        if self.snap.items.is_empty() {
            return self.toast("There is nothing to export");
        }
        self.picker.open(&self.ctx, PickFor::Export, Ask::Save { title: "Export the download list", name: "reidm-downloads.txt".into(), filter: ("URL list", &["txt"]) });
    }

    /// Write the whole list — where each download is, whether it finished — for File › Import
    /// on this computer or another.
    pub(super) fn export_whole_list(&mut self) {
        if self.snap.items.is_empty() {
            return self.toast("There is nothing to export");
        }
        self.picker.open(&self.ctx, PickFor::ExportWhole, Ask::Save { title: "Export the whole list", name: "reidm-list.json".into(), filter: ("reIDM list", &["json"]) });
    }

    /// What an export says it did without: the passwords in addresses.
    fn left_out_note(&self) -> String {
        match self.snap.items.iter().filter(|i| reidm_core::listfile::without_password(&i.request.url).is_some()).count() {
            0 => String::new(),
            n => format!(", without the password in {n} address(es) (reidm export --with-passwords keeps them)"),
        }
    }

    fn export_whole_to(&mut self, path: std::path::PathBuf) {
        let (n, note) = (self.snap.items.len(), self.left_out_note());
        self.cmd.run(move |c| {
            let r = c.with_timeout(Duration::from_secs(120)).get("/api/export?format=reidm").and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()));
            reply(move |app: &mut App| match r {
                Ok(()) => app.toast(format!("Exported all {n} download(s) to {}{note}", path.display())),
                Err(e) => app.toast(format!("Could not export: {e}")),
            })
        });
    }

    fn export_list_to(&mut self, path: std::path::PathBuf) {
        let (n, note) = (self.snap.items.len(), self.left_out_note());
        self.cmd.run(move |c| {
            let r = c.with_timeout(Duration::from_secs(120)).get("/api/export").and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()));
            reply(move |app: &mut App| match r {
                Ok(()) => app.toast(format!("Exported {n} download(s) to {}{note}", path.display())),
                Err(e) => app.toast(format!("Could not export: {e}")),
            })
        });
    }

    /// Export just the grabber's results as a URL list.
    pub(super) fn export_found(&mut self, urls: Vec<String>) {
        self.picker.open(&self.ctx, PickFor::ExportFound(urls), Ask::Save { title: "Export the files found", name: "grabbed-urls.txt".into(), filter: ("URL list", &["txt"]) });
    }

    /// A picker closed with a path: do what it was opened for.
    pub(super) fn poll_picker(&mut self) {
        let Some((purpose, path)) = self.picker.poll() else { return };
        let dir = path.to_string_lossy().into_owned();
        match purpose {
            PickFor::AddDir => self.add.folder.dir = dir,
            PickFor::BatchDir => self.batch.folder.dir = dir,
            PickFor::GrabDir => self.grab.folder.dir = dir,
            PickFor::DownloadDir => self.options.form.dir = dir,
            PickFor::CategoryDir(name) => {
                if let Some((_, d)) = self.options.form.folders.iter_mut().find(|(n, _)| *n == name) {
                    *d = dir;
                }
            }
            PickFor::OwnDir(i) => {
                if let Some(c) = self.options.form.own.as_mut().and_then(|l| l.get_mut(i)) {
                    c.folder = dir;
                }
            }
            PickFor::RuleDir(i) => {
                if let Some(r) = self.options.form.rules.as_mut().and_then(|l| l.get_mut(i)) {
                    r.folder = dir;
                }
            }
            PickFor::MoveTo(ids) => self.move_to_folder(ids, dir),
            PickFor::TempDir => self.options.form.temp = dir,
            PickFor::Program => {
                if let Some(t) = self.options.form.more_text("run_after") {
                    *t = dir;
                }
            }
            PickFor::TorrentDir => {
                if let Some(d) = self.options.form.more_text("torrent_dir") {
                    *d = dir;
                }
            }
            PickFor::WatchDir => self.options.form.watch_dir = Some(dir),
            PickFor::WelcomeDir => self.save_settings(serde_json::json!({ "default_dir": dir }), |app, r| {
                if let Err(e) = r {
                    app.toast(format!("Could not change the download folder: {e}"));
                }
            }),
            PickFor::Sound { failed } => {
                let s = Sound::File(path);
                if failed {
                    self.prefs.sound_failed = s;
                } else {
                    self.prefs.sound_done = s;
                }
                self.prefs.save();
            }
            PickFor::Backup { unfinished } => self.backup_to(path, unfinished),
            PickFor::Restore => self.restore_picked(path),
            PickFor::Import => self.import_path(&path),
            PickFor::Export => self.export_list_to(path),
            PickFor::ExportWhole => self.export_whole_to(path),
            PickFor::ExportFound(urls) => match std::fs::write(&path, reidm_core::grabber::url_list_text(&urls)) {
                Ok(()) => self.toast(format!("Exported {} URL(s)", urls.len())),
                Err(e) => self.toast(format!("could not write {}: {e}", path.display())),
            },
        }
    }

    // ── site grabber ─────────────────────────────────────────────────────

    pub(super) fn start_grab(&mut self) {
        let url = self.grab.url.trim().to_string();
        let ftp = reidm_core::ftp::is_ftp(&url);
        let folder = ftp || reidm_core::shared::drive_folder(&url).is_some();
        if !url.starts_with("http://") && !url.starts_with("https://") && !ftp {
            self.grab.error = Some("Enter an http or https page address, or an ftp folder".into());
            return;
        }
        // An FTP server has no pages, only folders; nor is Google Drive's a page with links in it.
        self.grab.whole |= folder;
        self.grab.note = None;
        if self.grab.whole {
            self.grab.rx = Some(self.client.folder_async(&url));
            (self.grab.scanning, self.grab.error) = (true, None);
            return;
        }
        let opts = GrabOptions {
            depth: self.grab.depth,
            types: self.grab.types.split(',').map(|t| t.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|t| !t.is_empty()).collect(),
            same_host_only: self.grab.same_host,
            include: self.grab.include.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            exclude: self.grab.exclude.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            sizes: self.grab.sizes,
        };
        self.grab.rx = Some(self.client.grab_async(&url, &opts));
        self.grab.scanning = true;
        self.grab.error = None;
    }

    pub(super) fn poll_grab(&mut self) {
        let Some(rx) = &self.grab.rx else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.grab.rx = None;
        self.grab.scanning = false;
        match result {
            Ok((files, note)) => {
                self.grab.note = note;
                self.grab.selected = vec![true; files.len()];
                self.grab.pick = Default::default();
                self.grab.found = files;
                if self.grab.found.is_empty() {
                    self.grab.error = Some(if self.grab.whole { "There are no files in that folder" } else { "No downloadable files found on that page" }.into());
                }
            }
            Err(e) => {
                self.grab.found.clear();
                self.grab.selected.clear();
                self.grab.error = Some(e);
            }
        }
    }

    pub(super) fn poll_refresh(&mut self) {
        let mut done: Option<Result<(), String>> = None;
        if let Some(r) = &mut self.refresh {
            if let Some(rx) = &r.busy {
                if let Ok(res) = rx.try_recv() {
                    r.busy = None;
                    done = Some(res);
                }
            }
        }
        match done {
            Some(Ok(())) => {
                self.refresh = None;
                self.toast("New address accepted — the download carries on from where it was");
            }
            Some(Err(e)) => {
                if let Some(r) = &mut self.refresh {
                    r.error = Some(e);
                }
            }
            None => {}
        }
        // Capturing from the browser: it ends when the daemon stops waiting.
        let armed = self.snap.service.refresh_armed;
        if let Some(r) = self.refresh.as_mut().filter(|r| r.capturing && armed == Some(r.id)) {
            r.armed = true;
        }
        if self.refresh.as_ref().is_some_and(|r| r.capturing && self.item(r.id).is_none()) {
            self.refresh = None;
            self.toast("That download is no longer in the list");
        }
        let finished = self.refresh.as_ref().filter(|r| r.capturing).and_then(|r| {
            let still_armed = armed == Some(r.id) || !r.armed;
            let now_url = self.item(r.id).map(|i| i.request.url.clone()).unwrap_or_default();
            if now_url != r.old_url {
                Some(true)
            } else if !still_armed && self.snap.connected {
                Some(false)
            } else {
                None
            }
        });
        match finished {
            Some(true) => {
                self.refresh = None;
                self.toast("The browser's link is in — the download carries on from where it was");
            }
            Some(false) => {
                if let Some(r) = &mut self.refresh {
                    r.capturing = false;
                    r.error = Some("Stopped waiting for the browser (it waits three minutes). Try again, or paste the address.".into());
                }
            }
            None => {}
        }
    }

    pub(super) fn open_selected(&mut self, reveal: bool) {
        // The row last clicked, or the only one selected (the focus may be on one just unselected).
        let only = self.selected.iter().copied().next().filter(|_| self.selected.len() == 1);
        let Some(id) = self.focus.filter(|id| self.selected.contains(id)).or(only) else {
            return self.toast("Select a download first");
        };
        self.open_id(id, reveal);
    }

    /// Open a film or a song that is still being downloaded in the system's player.
    pub(super) fn play(&mut self, id: u64) {
        self.toast("Opening the player…");
        self.cmd.run(move |c| {
            // The service may have to ask the server first how large the file is.
            let r = c.with_timeout(Duration::from_secs(30)).post(&format!("/api/downloads/{id}/play"), serde_json::json!({ "open": true }));
            r.err().and_then(|e| reply(move |app: &mut App| app.toast(format!("Could not play it: {e}"))))
        });
    }

    /// The user knows that a file which *changed on the server* is the same one, on another of the
    /// site's servers: the service compares, and carries on.
    pub(super) fn same_file(&mut self, id: u64) {
        self.toast("Comparing what is here with what the server has…");
        self.cmd.run(move |c| {
            let r = c.with_timeout(Duration::from_secs(120)).post(&format!("/api/downloads/{id}/same-file"), serde_json::json!({}));
            r.err().and_then(|e| reply(move |app: &mut App| app.toast(e)))
        });
    }

    /// Fetch a finished download whose file has gone once more.
    pub(super) fn download_again(&mut self, id: u64) {
        self.files.forget(id);
        self.action(id, "restart");
    }

    pub(super) fn open_id(&mut self, id: u64, reveal: bool) {
        let Some(it) = self.item(id) else { return };
        if !matches!(it.status, Status::Done) && !reveal {
            return self.toast("That download has not finished yet");
        }
        self.action(id, if reveal { "folder" } else { "open" });
    }

    /// Copy: the finished files of the selection, to paste into a folder, a chat or a mail; with
    /// none finished, the addresses.
    pub(super) fn copy_selected(&mut self, ctx: &egui::Context) {
        let items = self.selected_items();
        let mut files: Vec<std::path::PathBuf> = items.iter().filter(|i| i.status == Status::Done).map(|i| i.on_disk().to_path_buf()).collect();
        if files.is_empty() {
            let urls: Vec<&str> = items.iter().map(|i| i.request.url.as_str()).collect();
            let (n, text) = (urls.len(), urls.join("\n"));
            if n > 0 {
                self.copy_text(ctx, text);
                self.toast(if n == 1 { "Address copied".to_string() } else { format!("{n} addresses copied") });
            }
            return;
        }
        // Looking for the files can wait on a network drive: not on the window's thread.
        self.cmd.run(move |_| {
            let wanted = files.len();
            files.retain(|f| f.exists());
            reply(move |app: &mut App| app.copy_files(files, wanted))
        });
    }

    fn copy_files(&mut self, files: Vec<std::path::PathBuf>, wanted: usize) {
        let gone = match wanted - files.len() {
            0 => String::new(),
            1 if wanted == 1 => return self.toast("That file is no longer where it was saved"),
            n if n == wanted => return self.toast("Those files are no longer where they were saved"),
            n => format!("; {n} are no longer where they were saved"),
        };
        let n = files.len();
        self.clip().put_files(files, move |app, r| {
            app.toast(match (r, n) {
                (Ok(()), 1) => format!("File copied: paste it into a folder, a chat or a mail{gone}"),
                (Ok(()), n) => format!("{n} files copied: paste them into a folder, a chat or a mail{gone}"),
                (Err(e), _) => format!("This desktop doesn't let reIDM copy files ({e}). Open containing folder shows them"),
            })
        });
    }

    pub(super) fn open_props(&mut self, id: u64) {
        let limit = self.item(id).and_then(|i| i.speed_limit);
        self.props = Some(PropsState { id, limit_on: limit.is_some(), limit_kb: limit.map(|l| (l / 1024) as u32).unwrap_or(512).max(1), detail: None, fetched: None, fetching: false, algo: crate::checksum::Algo::Sha256, expected: String::new(), verifying: None, verified: None, ticks: None, certificate: None, password: String::new(), remember: false, pick: Default::default(), conn: None });
    }

    /// Keep Properties' full copy of its download fresh: about once a second, and never more
    /// than one request at a time.
    pub(super) fn refresh_props(&mut self) {
        let Some(st) = &mut self.props else { return };
        if st.fetching || st.fetched.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        st.fetching = true;
        let id = st.id;
        self.cmd.run(move |c| {
            let d = c.detail(id).ok();
            reply(move |app: &mut App| {
                if let Some(st) = app.props.as_mut().filter(|st| st.id == id) {
                    st.fetching = false;
                    st.fetched = Some(Instant::now());
                    if d.is_some() {
                        st.detail = d.map(std::sync::Arc::new);
                    }
                }
            })
        });
    }

    pub(super) fn open_refresh(&mut self, id: u64) {
        if self.item(id).is_some_and(|i| i.request.media.is_some()) {
            self.toast("A video download finds its own address each time it starts: there is nothing to refresh. Start it again.");
            return;
        }
        let old_url = self.item(id).map(|i| i.request.url.clone()).unwrap_or_default();
        self.refresh = Some(RefreshState { id, url: String::new(), busy: None, error: None, capturing: false, armed: false, old_url });
    }

    /// The service's settings as last polled (at most a few seconds old), or why there are none.
    pub(super) fn known_settings(&self) -> Option<crate::model::Settings> {
        self.snap.service.settings.clone()
    }

    pub(super) fn open_scheduler(&mut self) {
        if self.sched.open {
            return; // half-made queues would go
        }
        let Some(s) = self.known_settings() else {
            return self.toast("The scheduler's settings haven't loaded yet: is the download service running?");
        };
        let d = &s.schedule;
        let mut forms = vec![QueueForm::new(1, "Download Later", d.enabled, d.start.as_deref(), d.stop.as_deref(), &d.days)];
        for q in &s.queues {
            let mut f = QueueForm::new(q.id, &q.name, q.schedule.enabled, q.schedule.start.as_deref(), q.schedule.stop.as_deref(), &q.schedule.days);
            f.limit_on = q.speed_limit > 0;
            if q.speed_limit > 0 {
                f.limit_kb = (q.speed_limit / 1024).max(1) as u32;
            }
            f.at_once = q.max_concurrent;
            forms.push(f);
        }
        // The queue on show in the list, if it is a named one.
        let sel = match self.view {
            View::Named(q) => forms.iter().position(|f| f.id == q).unwrap_or(0),
            _ => 0,
        };
        let next_id = forms.iter().map(|f| f.id).max().unwrap_or(1) + 1;
        self.sched = SchedEdit { open: true, forms, sel, error: None, next_id };
    }

    /// The named queues, by number and name, for menus and the sidebar.
    pub(super) fn named_queues(&self) -> Vec<(u32, String)> {
        self.snap.service.settings.as_ref().map(|s| s.queues.iter().map(|q| (q.id, q.name.clone())).collect()).unwrap_or_default()
    }

    /// Move the selected unfinished downloads into queue `queue` (1 is Download Later).
    pub(super) fn move_to_queue(&mut self, queue: u32, name: String) {
        let ids: Vec<u64> = self.selected_items().iter().map(|i| i.id).collect();
        self.move_ids_to_queue(ids, queue, name);
    }

    /// Move these downloads (those not finished) into a queue: 1 is *Download Later*.
    pub(super) fn move_ids_to_queue(&mut self, ids: Vec<u64>, queue: u32, name: String) {
        let ids: Vec<u64> = ids.into_iter().filter(|id| self.item(*id).is_some_and(|i| i.status != Status::Done)).collect();
        if ids.is_empty() {
            return self.toast("Select a download that hasn't finished");
        }
        self.cmd.run(move |c| {
            let mut moved = 0;
            let mut err = None;
            for id in &ids {
                match c.post(&format!("/api/downloads/{id}/queue"), serde_json::json!({ "queue": queue })) {
                    Ok(_) => moved += 1,
                    Err(e) => err = Some(e),
                }
            }
            reply(move |app: &mut App| match err {
                Some(e) if moved == 0 => app.toast(format!("Could not move to {name}: {e}")),
                _ => app.toast(format!("{moved} moved to {name}")),
            })
        });
    }

    /// Start or stop one queue now.
    pub(super) fn queue_id_now(&mut self, queue: u32, name: String, start: bool) {
        if queue == 1 {
            return self.queue_now(start);
        }
        self.cmd.run(move |c| {
            let r = c.post(&format!("/api/queues/{queue}/{}", if start { "start" } else { "stop" }), serde_json::json!({}));
            let r = r.map(|t| serde_json::from_str::<serde_json::Value>(&t).ok().and_then(|v| v["count"].as_u64()).unwrap_or(0));
            reply(move |app: &mut App| match r {
                Ok(0) if start => app.toast(format!("Nothing in {name} is waiting to start")),
                Ok(0) => app.toast(format!("Nothing in {name} is running")),
                Ok(n) => app.toast(format!("{} {name}: {n} download(s)", if start { "Started" } else { "Stopped" })),
                Err(e) => app.toast(format!("Could not {} {name}: {e} (save a new queue first)", if start { "start" } else { "stop" })),
            })
        });
    }

    pub(super) fn open_limiter(&mut self) {
        let Some(s) = self.known_settings() else {
            return self.toast("The speed limiter's settings haven't loaded yet: is the download service running?");
        };
        self.limiter = LimiterEdit { open: true, on: s.limit_enabled, kb: if s.speed_limit > 0 { (s.speed_limit / 1024) as u32 } else { 1024 } };
    }

    /// Turn the limiter on or off from the menu. With no rate chosen yet, "on" would limit
    /// nothing, so that opens the limiter's settings instead.
    pub(super) fn toggle_limiter(&mut self) {
        let Some(s) = self.known_settings() else { return self.open_limiter() };
        if !s.limit_enabled && s.speed_limit == 0 {
            return self.open_limiter();
        }
        let on = !s.limit_enabled;
        self.save_settings(serde_json::json!({ "limit_enabled": on }), move |app, r| match r {
            Ok(()) => app.toast(if on { "Speed limiter on" } else { "Speed limiter off" }),
            Err(e) => app.toast(format!("Could not change the speed limiter: {e}")),
        });
    }

    /// *Add YouTube playlist*, with a playlist link from the clipboard already filled in.
    pub(super) fn open_playlist(&mut self) {
        let s = self.known_settings().unwrap_or_default();
        let dir = |n: &str| s.folders.dirs.get(n).cloned().unwrap_or_else(|| s.default_dir.clone());
        let (video, music) = if s.folders.sort { (dir("Video"), dir("Music")) } else { (s.default_dir.clone(), s.default_dir.clone()) };
        self.playlist.open_with(None, video, music, s.video_name());
        let was = self.playlist.address().to_string();
        self.clip().text(move |app, t| {
            let t = t.trim();
            if t.starts_with("http") && (t.contains("list=") || t.contains("/@") || t.contains("/channel/")) {
                app.playlist.offer(t.to_string(), &was);
            }
        });
    }
}

/// The largest list that is read: one of a million links.
const MAX_LIST: u64 = 64 << 20;

/// What a file with a list says.
fn list_text(path: &std::path::Path) -> Result<String, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_LIST {
        return Err(format!("it is {}, and no list of links is larger than {}", size_human(len), size_human(MAX_LIST)));
    }
    Ok(reidm_core::text::decode(&std::fs::read(path).map_err(|e| e.to_string())?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_far_too_large_for_a_list_is_refused_unread() {
        let p = std::env::temp_dir().join(format!("reidm-huge-list-{}", std::process::id()));
        std::fs::File::create(&p).unwrap().set_len(5 << 30).unwrap();
        assert!(super::list_text(&p).unwrap_err().contains("no list of links"), "{:?}", super::list_text(&p));
        std::fs::write(&p, b"\xff\xfeh\0i\0").unwrap();
        assert_eq!(super::list_text(&p).unwrap(), "hi", "UTF-16, as Windows writes it");
        let _ = std::fs::remove_file(&p);
    }
}
