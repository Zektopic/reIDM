//! *Add image gallery…*: a gallery's, album's or profile's page, listed through gallery-dl with
//! every file ticked, then each ticked file downloaded into `Images/<site>/<gallery>/`.

use super::*;

#[derive(Default)]
pub(super) struct GalleryWindow {
    pub(super) open: bool,
    url: String,
    list: Option<reidm_core::gallery::Gallery>,
    ticks: Vec<bool>,
    pick: crate::ticks::Ticks,
    error: Option<String>,
    loading: Option<Receiver<Result<reidm_core::gallery::Gallery, String>>>,
    sending: Option<Receiver<Result<serde_json::Value, String>>>,
}

impl App {
    pub(super) fn open_gallery(&mut self) {
        if !self.gallery.open {
            self.gallery = GalleryWindow { open: true, ..Default::default() };
            // A gallery's address on the clipboard is most likely why this was opened.
            self.clip().text(|app, t| {
                let t = t.trim();
                if app.gallery.open && app.gallery.url.is_empty() && t.starts_with("http") && !t.contains(char::is_whitespace) {
                    app.gallery.url = t.to_string();
                }
            });
        }
    }

    pub(super) fn gallery_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.gallery.open {
            return;
        }
        if let Some(Ok(r)) = self.gallery.loading.as_ref().map(|rx| rx.try_recv()) {
            self.gallery.loading = None;
            match r {
                Ok(g) => {
                    self.gallery.ticks = vec![true; g.files.len()];
                    self.gallery.pick = Default::default();
                    self.gallery.list = Some(g);
                    self.gallery.error = None;
                }
                Err(e) => self.gallery.error = Some(e),
            }
        }
        if let Some(Ok(r)) = self.gallery.sending.as_ref().map(|rx| rx.try_recv()) {
            self.gallery.sending = None;
            match r {
                Ok(v) => {
                    let n = v["results"].as_array().map(|r| r.iter().filter(|x| x["error"].is_null()).count()).unwrap_or(0);
                    self.toast(format!("{n} file(s) of {} added", v["title"].as_str().unwrap_or("the gallery")));
                    self.gallery = GalleryWindow::default();
                }
                Err(e) => self.gallery.error = Some(e),
            }
        }
        if self.gallery.loading.is_some() || self.gallery.sending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let named = self.named_queues();
        let mut open = true;
        let mut list_files = false;
        let mut send: Option<(bool, Option<u32>)> = None;
        let mut w = std::mem::take(&mut self.gallery);
        window("Add image gallery").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(560.0);
            label(ui, p, "A gallery's, album's or profile's page on Imgur, Reddit, Pixiv, DeviantArt, Flickr, Tumblr or the many other sites gallery-dl knows.");
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut w.url).desired_width(400.0).hint_text("https://…"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add_enabled(w.loading.is_none() && !w.url.trim().is_empty(), egui::Button::new("List files")).clicked() || enter && !w.url.trim().is_empty() {
                    list_files = true;
                }
                if w.loading.is_some() {
                    ui.spinner();
                }
            });
            if w.loading.is_some() {
                label(ui, p, "Asking gallery-dl (the first time, reIDM fetches it). A big profile can take a while.");
            }
            if let Some(g) = &w.list {
                ui.separator();
                let picked = w.ticks.iter().filter(|t| **t).count();
                ui.label(RichText::new(format!("{} — {picked} of {} file(s)", g.title, g.files.len())).strong());
                label(ui, p, &format!("Into Images/{}", g.folder));
                let shown = w.pick.shown(g.files.len(), |i| (&g.files[i].name, None));
                ui.horizontal(|ui| {
                    if let Some(change) = w.pick.bar(ui) {
                        shown.iter().for_each(|&i| w.ticks[i] = change(w.ticks[i]));
                    }
                });
                egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.45).max(260.0)).show_rows(ui, 20.0, shown.len(), |ui, rows| {
                    for &i in &shown[rows] {
                        let f = &g.files[i];
                        let text = if f.video { format!("{}  (video)", f.name) } else { f.name.clone() };
                        w.pick.tick(ui, &shown, (i, w.ticks[i]), &text, &text, |j, on| w.ticks[j] = on);
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let ready = picked > 0 && w.sending.is_none();
                    if ui.add_enabled(ready, egui::Button::new(RichText::new(tr("Download")).strong())).clicked() {
                        send = Some((false, None));
                    }
                    if named.is_empty() {
                        if ui.add_enabled(ready, egui::Button::new(tr("Download later"))).clicked() {
                            send = Some((true, None));
                        }
                    } else {
                        ui.add_enabled_ui(ready, |ui| {
                            ui.menu_button(tr("Download later…"), |ui| {
                                if ui.button(tr("Download Later")).clicked() {
                                    send = Some((true, None));
                                    ui.close();
                                }
                                for (q, name) in &named {
                                    if ui.button(name).clicked() {
                                        send = Some((true, Some(*q)));
                                        ui.close();
                                    }
                                }
                            });
                        });
                    }
                    if w.sending.is_some() {
                        ui.spinner();
                    }
                });
            }
            if let Some(e) = &w.error {
                ui.label(RichText::new(e).color(p.err).size(12.0));
            }
        });
        if list_files {
            w.error = None;
            w.list = None;
            let body = serde_json::json!({ "url": w.url.trim(), "list": true });
            let c = self.client.with_timeout(Duration::from_secs(900));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(c.post_json::<reidm_core::gallery::Gallery>("/api/galleries", body));
            });
            w.loading = Some(rx);
        }
        if let (Some((later, queue)), Some(g)) = (send, &w.list) {
            let all = w.ticks.iter().all(|t| *t);
            let indices: Option<Vec<usize>> = (!all).then(|| w.ticks.iter().enumerate().filter(|(_, t)| **t).map(|(i, _)| i).collect());
            let body = serde_json::json!({ "url": g.url, "indices": indices, "later": later, "queue": queue });
            let c = self.client.with_timeout(Duration::from_secs(900));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(c.post_json::<serde_json::Value>("/api/galleries", body));
            });
            w.sending = Some(rx);
        }
        if !open {
            w.open = false;
        }
        self.gallery = w;
    }
}
