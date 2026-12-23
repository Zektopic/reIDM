//! *Debrid accounts…*: a token per service (Real-Debrid, AllDebrid, Premiumize, TorBox, Debrid-Link), each
//! account turned on or off and checked. Tokens are never shown again once saved: the field is
//! empty, and an empty field keeps the saved token.

use super::*;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct ServiceShown {
    service: String,
    name: String,
    token_page: String,
    configured: bool,
    enabled: bool,
}

#[derive(Default)]
pub(super) struct DebridWindow {
    pub(super) open: bool,
    services: Vec<ServiceShown>,
    /// A new token typed per service; empty keeps the saved one.
    tokens: Vec<String>,
    /// What the last check of each service said.
    checked: Vec<Option<Result<String, String>>>,
    loading: Option<Receiver<Result<Vec<ServiceShown>, String>>>,
    checking: Option<(usize, Receiver<Result<serde_json::Value, String>>)>,
    error: Option<String>,
}

impl App {
    pub(super) fn open_debrid(&mut self) {
        if self.debrid.open {
            return;
        }
        self.debrid = DebridWindow { open: true, ..Default::default() };
        let c = self.client.with_timeout(Duration::from_secs(10));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(c.get("/api/debrid").and_then(|t| serde_json::from_str::<Vec<ServiceShown>>(&t).map_err(|e| e.to_string())));
        });
        self.debrid.loading = Some(rx);
    }

    pub(super) fn debrid_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.debrid.open {
            return;
        }
        if let Some(Ok(r)) = self.debrid.loading.as_ref().map(|rx| rx.try_recv()) {
            self.debrid.loading = None;
            match r {
                Ok(list) => {
                    self.debrid.tokens = vec![String::new(); list.len()];
                    self.debrid.checked = vec![None; list.len()];
                    self.debrid.services = list;
                }
                Err(e) => self.debrid.error = Some(e),
            }
        }
        if let Some((i, Ok(r))) = self.debrid.checking.as_ref().map(|(i, rx)| (*i, rx.try_recv())) {
            self.debrid.checking = None;
            let said = r.map(|v| {
                let user = v["user"].as_str().unwrap_or("?");
                let until = v["expires"].as_str().map(|e| format!(", until {e}")).unwrap_or_default();
                if v["premium"].as_bool() == Some(true) {
                    format!("Signed in as {user}, premium{until}")
                } else {
                    format!("Signed in as {user}, not premium: file hosts need a premium account")
                }
            });
            if let Some(slot) = self.debrid.checked.get_mut(i) {
                *slot = Some(said);
            }
        }
        if self.debrid.loading.is_some() || self.debrid.checking.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let mut open = true;
        let (mut save, mut check) = (false, None::<usize>);
        let mut w = std::mem::take(&mut self.debrid);
        window("Debrid accounts").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(600.0);
            label(ui, p, "Links of file hosts (1fichier, Rapidgator and hundreds more) download at full speed through your own debrid account. reIDM asks the account for a direct link each time such a download starts; the list keeps the host's link.");
            ui.add_space(6.0);
            if w.loading.is_some() {
                ui.spinner();
            }
            egui::Grid::new("debrid-grid").num_columns(4).spacing([10.0, 8.0]).show(ui, |ui| {
                for (i, s) in w.services.iter_mut().enumerate() {
                    ui.label(RichText::new(&s.name).strong());
                    ui.add_sized(Vec2::new(230.0, 22.0), egui::TextEdit::singleline(&mut w.tokens[i]).password(true).hint_text(if s.configured { "saved — paste to replace" } else { "paste your API token" }));
                    ui.add_enabled(s.configured || !w.tokens[i].trim().is_empty(), egui::Checkbox::new(&mut s.enabled, "On"));
                    ui.horizontal(|ui| {
                        ui.hyperlink_to("Get token", &s.token_page);
                        if ui.add_enabled(s.configured && w.checking.is_none(), egui::Button::new("Check")).on_hover_text("Ask the service whether the saved token works").clicked() {
                            check = Some(i);
                        }
                    });
                    ui.end_row();
                    if let Some(Some(said)) = w.checked.get(i) {
                        ui.label("");
                        match said {
                            Ok(t) => ui.label(RichText::new(t).color(p.text_dim).size(12.0)),
                            Err(e) => ui.label(RichText::new(e).color(p.err).size(12.0)),
                        };
                        ui.end_row();
                    }
                }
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
        if let Some(i) = check {
            let service = w.services[i].service.clone();
            let c = self.client.with_timeout(Duration::from_secs(40));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(c.post_json::<serde_json::Value>("/api/debrid/check", serde_json::json!({ "service": service })));
            });
            w.checking = Some((i, rx));
        }
        if save {
            // Every service with a saved or a new token; an empty field keeps the saved token.
            let list: Vec<serde_json::Value> = w
                .services
                .iter()
                .zip(&w.tokens)
                .filter(|(s, t)| s.configured || !t.trim().is_empty())
                .map(|(s, t)| {
                    let mut a = serde_json::json!({ "service": s.service, "enabled": s.enabled || !s.configured });
                    if !t.trim().is_empty() {
                        a["token"] = serde_json::json!(t.trim());
                    }
                    a
                })
                .collect();
            w.error = None;
            self.save_settings(serde_json::json!({ "debrid": list }), move |app, r| match r {
                Ok(()) => {
                    app.toast("Debrid accounts saved");
                    app.open_debrid();
                }
                Err(e) => app.debrid.error = Some(e),
            });
        }
        if !open {
            w.open = false;
        }
        self.debrid = w;
    }
}
