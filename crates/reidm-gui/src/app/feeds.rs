//! *RSS feeds…*: feeds reIDM watches, each with a filter for which new entries to download and
//! where they go (a queue, or started at once). *Preview* shows a feed's entries with the ones the
//! filter takes ticked, before anything is saved.

use super::*;
use serde::Deserialize;

/// One feed as the window edits it.
#[derive(Clone)]
pub(super) struct FeedForm {
    id: u32,
    name: String,
    url: String,
    enabled: bool,
    every: u32,
    include: String,
    exclude: String,
    /// `None`: start at once; `Some(1)`: Download Later.
    queue: Option<u32>,
    dir: String,
    take_existing: bool,
}

/// What the service says a feed last did.
#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct FeedShown {
    id: u32,
    #[serde(default)]
    title: String,
    #[serde(default)]
    checked: Option<u64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    taken: Vec<TakenShown>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct TakenShown {
    title: String,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct PreviewEntry {
    title: String,
    #[serde(default)]
    matches: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct PreviewList {
    title: String,
    entries: Vec<PreviewEntry>,
}

#[derive(Default)]
pub(super) struct FeedsWindow {
    pub(super) open: bool,
    forms: Vec<FeedForm>,
    sel: usize,
    shown: Vec<FeedShown>,
    preview: Option<PreviewList>,
    error: Option<String>,
    loading: Option<Receiver<Result<Vec<FeedShown>, String>>>,
    previewing: Option<Receiver<Result<PreviewList, String>>>,
    checking: Option<Receiver<Result<serde_json::Value, String>>>,
}

impl App {
    pub(super) fn open_feeds(&mut self) {
        if self.feeds.open {
            return;
        }
        let Some(s) = self.known_settings() else {
            return self.toast("The feeds haven't loaded yet: is the download service running?");
        };
        let forms = s
            .feeds
            .iter()
            .map(|f| FeedForm {
                id: f.id,
                name: f.name.clone(),
                url: f.url.clone(),
                enabled: f.enabled,
                every: f.every_mins,
                include: f.include.clone(),
                exclude: f.exclude.clone(),
                queue: f.queue,
                dir: f.dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default(),
                take_existing: f.take_existing,
            })
            .collect();
        self.feeds = FeedsWindow { open: true, forms, ..Default::default() };
        self.load_feed_states();
    }

    fn load_feed_states(&mut self) {
        let c = self.client.with_timeout(Duration::from_secs(10));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(c.get("/api/feeds").and_then(|t| serde_json::from_str::<Vec<FeedShown>>(&t).map_err(|e| e.to_string())));
        });
        self.feeds.loading = Some(rx);
    }

    pub(super) fn feeds_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.feeds.open {
            return;
        }
        if let Some(Ok(r)) = self.feeds.loading.as_ref().map(|rx| rx.try_recv()) {
            self.feeds.loading = None;
            if let Ok(list) = r {
                self.feeds.shown = list;
            }
        }
        if let Some(Ok(r)) = self.feeds.previewing.as_ref().map(|rx| rx.try_recv()) {
            self.feeds.previewing = None;
            match r {
                Ok(l) => {
                    self.feeds.preview = Some(l);
                    self.feeds.error = None;
                }
                Err(e) => self.feeds.error = Some(e),
            }
        }
        if let Some(Ok(r)) = self.feeds.checking.as_ref().map(|rx| rx.try_recv()) {
            self.feeds.checking = None;
            match r {
                Ok(v) if v["first"].as_bool() == Some(true) && v["added"].as_u64() == Some(0) => self.toast(format!("First check: {} entries remembered; new ones are taken from now on", v["entries"])),
                Ok(v) => self.toast(format!("{} new, {} added", v["new"], v["added"])),
                Err(e) => self.feeds.error = Some(e),
            }
            self.load_feed_states();
        }
        if self.feeds.loading.is_some() || self.feeds.previewing.is_some() || self.feeds.checking.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        let queues: Vec<(Option<u32>, String)> = std::iter::once((None, "Start at once".to_string())).chain(std::iter::once((Some(1), "Download Later".to_string()))).chain(self.named_queues().into_iter().map(|(id, n)| (Some(id), n))).collect();
        let saved: Vec<u32> = self.known_settings().map(|s| s.feeds.iter().map(|f| f.id).collect()).unwrap_or_default();
        let mut open = true;
        let (mut save, mut preview, mut check) = (false, false, None::<u32>);
        let mut w = std::mem::take(&mut self.feeds);
        window("RSS feeds").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(680.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    for (i, f) in w.forms.iter().enumerate() {
                        let label = if f.enabled { f.name.clone() } else { format!("{} (off)", f.name) };
                        if ui.selectable_label(w.sel == i, label).clicked() && w.sel != i {
                            w.sel = i;
                            w.preview = None;
                        }
                    }
                    if w.forms.is_empty() {
                        label(ui, p, "No feeds yet.");
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("New feed").clicked() {
                            let id = w.forms.iter().map(|f| f.id).max().unwrap_or(0) + 1;
                            w.forms.push(FeedForm { id, name: format!("Feed {id}"), url: String::new(), enabled: true, every: 30, include: String::new(), exclude: String::new(), queue: Some(1), dir: String::new(), take_existing: false });
                            w.sel = w.forms.len() - 1;
                            w.preview = None;
                        }
                        if ui.add_enabled(!w.forms.is_empty(), egui::Button::new(tr("Delete"))).on_hover_text("What it added stays in the list").clicked() {
                            w.forms.remove(w.sel);
                            w.sel = w.sel.saturating_sub(1);
                            w.preview = None;
                        }
                    });
                });
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    let Some(f) = w.forms.get_mut(w.sel) else {
                        label(ui, p, "A feed lists new episodes, releases or files as they come out. reIDM checks it every so often and downloads the new entries whose titles match.");
                        return;
                    };
                    egui::Grid::new("feed-form").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        label(ui, p, "Name");
                        ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(320.0).char_limit(80));
                        ui.end_row();
                        label(ui, p, "Address");
                        ui.add(egui::TextEdit::singleline(&mut f.url).desired_width(320.0).hint_text("https://example.com/feed.xml"));
                        ui.end_row();
                        label(ui, p, "Titles with");
                        ui.add(egui::TextEdit::singleline(&mut f.include).desired_width(320.0).hint_text("every word, comma-separated; a|b for either"));
                        ui.end_row();
                        label(ui, p, "But not");
                        ui.add(egui::TextEdit::singleline(&mut f.exclude).desired_width(320.0).hint_text("trailer, cam"));
                        ui.end_row();
                        label(ui, p, "New entries");
                        let current = queues.iter().find(|(q, _)| *q == f.queue).map(|(_, n)| n.clone()).unwrap_or_else(|| "Download Later".into());
                        egui::ComboBox::from_id_salt("feed-queue").selected_text(current).show_ui(ui, |ui| {
                            for (q, n) in &queues {
                                ui.selectable_value(&mut f.queue, *q, n);
                            }
                        });
                        ui.end_row();
                        label(ui, p, "Check every");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut f.every).range(5..=10080).suffix(" min"));
                            ui.checkbox(&mut f.enabled, "Checking");
                        });
                        ui.end_row();
                        label(ui, p, "Folder");
                        ui.add(egui::TextEdit::singleline(&mut f.dir).desired_width(320.0).hint_text("by category when empty"));
                        ui.end_row();
                    });
                    ui.checkbox(&mut f.take_existing, "On the first check, also take what is already there");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(w.previewing.is_none() && !f.url.trim().is_empty(), egui::Button::new("Preview")).on_hover_text("Show the feed's entries, with the ones this filter takes ticked").clicked() {
                            preview = true;
                        }
                        if ui.add_enabled(w.checking.is_none() && saved.contains(&f.id), egui::Button::new("Check now")).on_hover_text("Save first; then download what is new and matches").clicked() {
                            check = Some(f.id);
                        }
                        if w.previewing.is_some() || w.checking.is_some() {
                            ui.spinner();
                        }
                    });
                    if let Some(s) = w.shown.iter().find(|s| s.id == f.id) {
                        let when = s.checked.map_or("Not checked yet".to_string(), |t| format!("Checked {}", since_human(t, now_secs())));
                        label(ui, p, &if s.title.is_empty() { when } else { format!("{when} · {}", s.title) });
                        if let Some(e) = &s.error {
                            ui.label(RichText::new(e).color(p.err).size(12.0));
                        }
                        for t in s.taken.iter().take(5) {
                            label(ui, p, &format!("Took {}{}", t.title, t.error.as_deref().map(|e| format!(" — {e}")).unwrap_or_default()));
                        }
                    }
                    if let Some(l) = &w.preview {
                        ui.separator();
                        let n = l.entries.iter().filter(|e| e.matches).count();
                        label(ui, p, &format!("{} — {n} of {} entries match", l.title, l.entries.len()));
                        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.3).max(180.0)).show(ui, |ui| {
                            for e in &l.entries {
                                ui.label(RichText::new(format!("{}  {}", if e.matches { "✔" } else { "·" }, e.title)).color(if e.matches { p.text } else { p.text_dim }));
                            }
                        });
                    }
                });
            });
            if let Some(e) = &w.error {
                ui.label(RichText::new(e).color(p.err).size(12.0));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Save"))).clicked() {
                    save = true;
                }
                if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Close"))).clicked() {
                    w.open = false;
                }
            });
        });
        if preview {
            if let Some(f) = w.forms.get(w.sel) {
                let body = serde_json::json!({ "url": f.url.trim(), "include": f.include, "exclude": f.exclude });
                let c = self.client.with_timeout(Duration::from_secs(40));
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(c.post_json::<PreviewList>("/api/feeds/preview", body));
                });
                w.previewing = Some(rx);
            }
        }
        if let Some(id) = check {
            let c = self.client.with_timeout(Duration::from_secs(120));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(c.post_json::<serde_json::Value>(&format!("/api/feeds/{id}/check"), serde_json::json!({})));
            });
            w.checking = Some(rx);
        }
        if save {
            let feeds: Vec<serde_json::Value> = w
                .forms
                .iter()
                .map(|f| {
                    serde_json::json!({
                        "id": f.id,
                        "name": f.name.trim(),
                        "url": f.url.trim(),
                        "enabled": f.enabled,
                        "every_mins": f.every,
                        "include": f.include.trim(),
                        "exclude": f.exclude.trim(),
                        "queue": f.queue,
                        "dir": Some(f.dir.trim()).filter(|d| !d.is_empty()),
                        "take_existing": f.take_existing,
                    })
                })
                .collect();
            w.error = None;
            self.save_settings(serde_json::json!({ "feeds": feeds }), move |app, r| match r {
                Ok(()) => {
                    app.toast("Feeds saved");
                    app.load_feed_states();
                }
                Err(e) => app.feeds.error = Some(e),
            });
        }
        if !open {
            w.open = false;
        }
        self.feeds = w;
    }
}
