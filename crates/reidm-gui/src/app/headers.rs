//! *Headers*: what a download is asked with, to change and to paste from the browser.

use super::*;
use reidm_core::headers::Shown;

/// The headers of one download as being edited.
pub(super) struct HeadersState {
    pub(super) id: u64,
    /// As the service has them, and as edited: `None` for a secret one that is left alone.
    pub(super) list: Option<Vec<Shown>>,
    pub(super) pasted: String,
    pub(super) error: Option<String>,
}

impl App {
    pub(super) fn open_headers(&mut self, id: u64) {
        self.headers = Some(HeadersState { id, list: None, pasted: String::new(), error: None });
        self.load_headers(id);
    }

    fn load_headers(&mut self, id: u64) {
        self.cmd.run(move |c| {
            let r = c.get(&format!("/api/downloads/{id}/headers")).and_then(|t| serde_json::from_str::<Vec<Shown>>(&t).map_err(|e| e.to_string()));
            reply(move |app: &mut App| {
                let Some(st) = app.headers.as_mut().filter(|st| st.id == id) else { return };
                match r {
                    Ok(l) => st.list = Some(l),
                    Err(e) => st.error = Some(e),
                }
            })
        });
    }

    /// Send a change; `then` when the service took it.
    fn send_headers(&mut self, id: u64, body: serde_json::Value, then: impl FnOnce(&mut App) + Send + 'static) {
        self.cmd.run(move |c| {
            let r = c.post(&format!("/api/downloads/{id}/headers"), body);
            reply(move |app: &mut App| match r {
                Ok(_) => then(app),
                Err(e) => {
                    if let Some(st) = app.headers.as_mut().filter(|st| st.id == id) {
                        st.error = Some(e);
                    }
                }
            })
        });
    }

    pub(super) fn headers_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(st) = &mut self.headers else { return };
        let id = st.id;
        let mut open = true;
        let (mut save, mut paste, mut cancel) = (false, false, false);
        window("Headers").open(&mut open).show(ctx, |ui| {
            ui.set_width(560.0);
            label(ui, p, "What reIDM says when it asks for this file. They go to the address's own host and nowhere else, and are forgotten when the download gets an address on another host.");
            ui.add_space(6.0);
            if let Some(list) = &mut st.list {
                let mut gone = None;
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    egui::Grid::new("headers").num_columns(3).spacing(Vec2::new(8.0, 4.0)).show(ui, |ui| {
                        for (i, h) in list.iter_mut().enumerate() {
                            ui.add(egui::TextEdit::singleline(&mut h.name).desired_width(140.0));
                            let mut text = h.value.clone().unwrap_or_default();
                            let hint = if h.secret && h.value.is_none() { "secret: kept as it is" } else { "" };
                            if ui.add(egui::TextEdit::singleline(&mut text).password(h.secret).hint_text(hint).desired_width(350.0)).changed() {
                                h.value = Some(text).filter(|t| !(h.secret && t.is_empty()));
                            }
                            if ui.button("Remove").clicked() {
                                gone = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                });
                if let Some(i) = gone {
                    list.remove(i);
                }
                if ui.button("Add a header").clicked() {
                    list.push(Shown { name: String::new(), value: Some(String::new()), secret: false });
                }
            } else if st.error.is_none() {
                ui.spinner();
            }
            ui.add_space(6.0);
            label(ui, p, "Or paste them: \u{201c}Name: value\u{201d} lines, or the request copied as cURL in the browser's developer tools (Network, right-click the request)");
            ui.add(egui::TextEdit::multiline(&mut st.pasted).desired_rows(3).desired_width(540.0));
            if let Some(e) = &st.error {
                ui.label(RichText::new(e).color(p.err).size(12.0));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                save = ui.add_enabled(st.list.is_some(), egui::Button::new(RichText::new(tr("Save")).strong())).clicked();
                paste = ui.add_enabled(!st.pasted.trim().is_empty(), egui::Button::new("Put the pasted ones in")).clicked();
                cancel = ui.button(tr("Cancel")).clicked();
            });
        });
        if save || paste {
            st.error = None;
        }
        if save {
            let list: Vec<&Shown> = st.list.iter().flatten().filter(|h| !h.name.trim().is_empty()).collect();
            let body = serde_json::json!({ "headers": list });
            self.send_headers(id, body, |app| {
                app.headers = None;
                app.toast("Headers saved: the next request has them");
            });
        } else if paste {
            let body = serde_json::json!({ "paste": st.pasted });
            self.send_headers(id, body, move |app| {
                if let Some(st) = app.headers.as_mut().filter(|st| st.id == id) {
                    (st.pasted, st.list) = (String::new(), None);
                }
                app.load_headers(id);
            });
        }
        if !open || cancel {
            self.headers = None;
        }
    }
}
