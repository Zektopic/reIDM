//! *Refresh download address*.

use super::*;

/// The page a download came from, to click its link again. Not the file's own address, which some
/// downloads give as their page: that is the one that no longer works.
fn page_to_open(it: &Item) -> Option<String> {
    let page = it.request.referer.as_deref()?.trim();
    let web = page.starts_with("http://") || page.starts_with("https://");
    (web && reidm_core::link_key(page) != reidm_core::link_key(&it.request.url)).then(|| page.to_string())
}

impl App {
    pub(super) fn refresh_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(r) = &mut self.refresh else { return };
        let id = r.id;
        let item = self.snap.item(id);
        let name = item.map(|i| i.file_name().to_string()).unwrap_or_default();
        let page = item.and_then(page_to_open);
        let mut open = true;
        let mut submit = false;
        let mut capture = false;
        let mut open_page = None;
        let mut cancel_capture = false;
        window("Refresh download address").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(540.0);
            ui.label(RichText::new(&name).strong());
            ui.add_space(4.0);
            label(ui, p, "When a link expires, give the download the file's new address and it carries on where it stopped. reIDM checks it is the same file (the same size) first.");
            ui.add_space(8.0);
            if r.capturing {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Waiting for the browser: on the download page, click the link again. The browser's download comes here instead of starting anew.");
                });
                if ui.button("Stop waiting").clicked() {
                    cancel_capture = true;
                }
            } else {
                if let Some(page) = &page {
                    if ui.add_enabled(r.busy.is_none(), egui::Button::new(RichText::new("Open the download page").strong())).on_hover_text("In your browser. The link you click there becomes this download's address").clicked() {
                        open_page = Some(page.clone());
                    }
                    ui.add(egui::Label::new(RichText::new(page).color(p.text_dim).size(12.0)).truncate()).on_hover_text(page);
                    ui.add_space(8.0);
                }
                label(ui, p, "New address");
                ui.add_sized(Vec2::new(520.0, 26.0), egui::TextEdit::singleline(&mut r.url).hint_text("https://…"));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let busy = r.busy.is_some();
                    if ui.add_enabled(!busy && r.url.trim().starts_with("http"), egui::Button::new(RichText::new("Use this address").strong())).clicked() {
                        submit = true;
                    }
                    if busy {
                        ui.spinner();
                        label(ui, p, "checking the new address…");
                    }
                    ui.separator();
                    if ui.add_enabled(!busy, egui::Button::new("Capture it from the browser…")).on_hover_text("The next download the browser hands over becomes this download's address").clicked() {
                        capture = true;
                    }
                });
            }
            if let Some(e) = &r.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(p.err).size(12.0));
            }
        });
        if submit {
            r.error = None;
            r.busy = Some(self.client.refresh_async(id, r.url.trim()));
        }
        if capture || open_page.is_some() {
            r.error = None;
            r.capturing = true;
            r.armed = false;
            self.cmd.run(move |c| {
                let res = c.post(&format!("/api/downloads/{id}/refresh-capture"), serde_json::json!({}));
                // Only once reIDM is waiting for the link: a quick click would be a new download.
                if let (Ok(_), Some(page)) = (&res, open_page) {
                    open_external(&page);
                }
                res.err().and_then(|e| {
                    reply(move |app: &mut App| {
                        if let Some(r) = app.refresh.as_mut().filter(|r| r.id == id) {
                            r.capturing = false;
                            r.error = Some(e);
                        }
                    })
                })
            });
        }
        let cancel = cancel_capture || (!open && self.refresh.as_ref().is_some_and(|r| r.capturing));
        if cancel_capture {
            if let Some(r) = &mut self.refresh {
                r.capturing = false;
            }
        }
        if cancel {
            self.cmd.run(|c| {
                let r = c.post("/api/refresh-capture/cancel", serde_json::json!({}));
                r.err().and_then(|e| reply(move |app: &mut App| app.toast(format!("Could not stop waiting for the browser: {e}"))))
            });
        }
        if !open {
            self.refresh = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_to_open_is_where_the_link_was() {
        let from = |referer: Option<&str>| {
            let mut it = crate::view::tests::row(1, "a.zip", "Paused", 400);
            it.request.url = "https://cdn.example/a.zip?token=1#x".into();
            it.request.referer = referer.map(Into::into);
            page_to_open(&it)
        };
        assert_eq!(from(Some("https://example.com/download?id=5")).as_deref(), Some("https://example.com/download?id=5"));
        for none in [None, Some(""), Some("https://cdn.example/a.zip?token=1"), Some("file:///etc/passwd"), Some("javascript:alert(1)")] {
            assert_eq!(from(none), None, "{none:?}");
        }
    }
}
