//! Links that arrive other than through Add URL: dropped on the window, or copied while
//! *Watch the clipboard* is on, or handed over by another program.

use super::*;
use crate::dropped::{classify, Dropped};
use crate::opened::{self, Opened};

/// How long the buttons of a dialog that something outside opened do nothing: it comes up by
/// itself, perhaps right under a click that was meant for something else.
const LOOK_FIRST: Duration = Duration::from_millis(if cfg!(test) { 600_000 } else { 800 });

impl App {
    /// Put text on the clipboard, and remember it was the window's own, so watching the
    /// clipboard doesn't offer it back.
    pub(super) fn copy_text(&mut self, ctx: &egui::Context, text: String) {
        self.clip_seen.copied_here(&text);
        if let Some(c) = &self.clip {
            c.leave();
        }
        ctx.copy_text(text);
    }

    /// The thread that has the clipboard, started at its first use.
    pub(super) fn clip(&mut self) -> &crate::clip::Clip<App> {
        let ctx = self.ctx.clone();
        self.clip.get_or_insert_with(|| crate::clip::Clip::start(crate::clip::System::default(), move || ctx.request_repaint()))
    }

    /// Follow Options › General's *Watch the clipboard*, and take in what the watcher saw.
    pub(super) fn clipboard_logic(&mut self) {
        let want = self.prefs.watch_clipboard;
        if want != self.clip_on {
            self.clip_on = want;
            self.clip().watch(want.then_some(App::clipboard_changed));
            // The first text after switching on is what was there already: not news.
            self.clip_priming = want;
        }
        for r in self.clip.as_ref().map(|c| c.replies()).unwrap_or_default() {
            r(self);
        }
    }

    /// Another text is on the clipboard than before.
    fn clipboard_changed(&mut self, text: Option<String>) {
        if self.clip_priming {
            self.clip_priming = false;
            return self.clip_seen.prime(text);
        }
        let Some(link) = text.as_deref().and_then(|t| self.clip_seen.offer(t)) else { return };
        // One already in the list, by the same reckoning the service uses (the order of a
        // query's parameters, a fragment), isn't offered again.
        let key = reidm_core::link_key(&link);
        if key.is_some() && self.snap.items.iter().any(|i| reidm_core::link_key(&i.request.url) == key) {
            return;
        }
        if self.hidden {
            // Shown, but not taking the keyboard from what the user is doing.
            self.hidden = false;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        self.clip_offers.push_back(link);
        self.attention = true;
    }

    /// *Download this link?* for the oldest link copied, with Download, Later and Dismiss.
    pub(super) fn clipboard_prompt(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(link) = self.clip_offers.front().cloned() else { return };
        let mut answer: Option<&str> = None;
        egui::Area::new(egui::Id::unique("clipboard-offer"))
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -40.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.label(RichText::new("Download this link?").strong());
                    ui.add(egui::Label::new(RichText::new(&link).color(p.text_dim)).truncate()).on_hover_text(&link);
                    if self.clip_offers.len() > 1 {
                        label(ui, p, &format!("and {} more copied", self.clip_offers.len() - 1));
                    }
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(tr("Download")).strong()).clicked() {
                            answer = Some("now");
                        }
                        if ui.button("Later").on_hover_text("Into the scheduled queue").clicked() {
                            answer = Some("later");
                        }
                        if ui.button(tr("Dismiss")).clicked() {
                            answer = Some("dismiss");
                        }
                    });
                });
            });
        let Some(answer) = answer else { return };
        self.clip_offers.pop_front();
        if answer == "dismiss" {
            return;
        }
        if link.to_ascii_lowercase().starts_with("magnet:") {
            // A torrent's files are chosen in Add torrent.
            self.torrent.open_with(Some(link));
            return;
        }
        let later = answer == "later";
        self.cmd.run(move |c| {
            let r = c.post("/api/downloads", serde_json::json!({ "url": link, "later": later }));
            reply(move |app: &mut App| match r {
                Ok(_) => app.toast(if later { "Added to the scheduled queue" } else { "Download started" }),
                Err(e) => app.toast(format!("Could not add it: {e}")),
            })
        });
    }

    /// Take in what another program asked reIDM to open: links and `.torrent` files.
    pub(super) fn asked_to_open(&mut self, args: Vec<String>) {
        let mut refused = Vec::new();
        for a in args {
            match opened::read(&a) {
                Some(found) => self.outside.extend(found),
                None => refused.push(a.chars().take(60).collect::<String>()),
            }
        }
        if !refused.is_empty() {
            self.toast(format!("reIDM can't add {}: it opens http, https, ftp and magnet links, and .torrent files", refused.join(", ")));
        }
    }

    /// Show what was asked for from outside in the dialog that adds it, for the user to decide.
    /// One dialog at a time, and never into one the user is filling in: a web page could slip an
    /// address between theirs.
    pub(super) fn outside_logic(&mut self) {
        if !self.snap.connected {
            return;
        }
        // Another reIDM started meanwhile, left what it was given, and asked for this window.
        let show = self.snap.service.show;
        if self.outside_seen != Some(show) {
            self.outside_seen = Some(show);
            self.asked_to_open(opened::take(&crate::prefs::data_dir()));
        }
        if self.add.open || self.torrent.open || !self.prefs.welcomed {
            return;
        }
        let works_from = Some(Instant::now() + LOOK_FIRST);
        match self.outside.pop_front() {
            None => {}
            Some(Opened::Link(first)) => {
                let mut urls = first;
                while let Some(Opened::Link(next)) = self.outside.front() {
                    urls.push('\n');
                    urls.push_str(next);
                    self.outside.pop_front();
                }
                self.add = AddState { urls, outside: works_from, ..Default::default() };
                self.open_add();
            }
            Some(Opened::Magnet(link)) => {
                self.torrent.open_with(Some(link));
                self.torrent.works_from = works_from;
            }
            Some(Opened::Torrent(first)) => {
                let mut files = vec![first];
                while let Some(Opened::Torrent(next)) = self.outside.front() {
                    files.push(next.clone());
                    self.outside.pop_front();
                }
                self.torrent.open_with_files(files, &self.client);
                self.torrent.works_from = works_from;
            }
        }
    }

    /// Files dropped on the window, and a hint while they are dragged over it.
    pub(super) fn drops(&mut self, ctx: &egui::Context, p: &Palette) {
        let (hovering, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect::<Vec<_>>()));
        if hovering {
            let rect = ctx.content_rect();
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-hint"));
            let painter = ctx.layer_painter(layer);
            painter.rect_filled(rect, 0.0, p.bg.gamma_multiply(0.85));
            painter.rect_stroke(rect.shrink(12.0), 8.0, egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Drop links, .torrent files or download lists to add them", egui::FontId::proportional(18.0), p.text);
        }
        if dropped.is_empty() {
            return;
        }
        let mut torrents = Vec::new();
        let mut refused = Vec::new();
        for d in classify(&dropped, |path| {
            // Shortcut files are a few hundred bytes; anything big isn't one.
            let meta = std::fs::metadata(path).ok()?;
            (meta.len() < 64 * 1024).then(|| std::fs::read(path).ok()).flatten().map(|b| reidm_core::text::decode(&b))
        }) {
            match d {
                Dropped::Urls(urls) => {
                    let mut text = self.add.urls.trim_end().to_string();
                    for u in urls {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&u);
                    }
                    self.add.urls = text;
                    self.open_add();
                }
                Dropped::Torrent(path) => torrents.push(path),
                Dropped::Import(path) => self.import_path(&path),
                Dropped::Unsupported(name) => refused.push(name),
            }
        }
        // Several: Add torrent offers them one after another.
        if !torrents.is_empty() {
            self.torrent.open_with_files(torrents, &self.client);
        }
        if !refused.is_empty() {
            self.toast(format!("reIDM can't add {}: drop links, .torrent files, or .txt lists", refused.join(", ")));
        }
    }
}
