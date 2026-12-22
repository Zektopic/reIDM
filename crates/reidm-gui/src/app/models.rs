//! *Add AI model…*: a model from Hugging Face by name or link, its files listed with reIDM's
//! pick ticked (one GGUF quantization, or the weights in one format), each downloaded and checked
//! against its SHA-256.

use super::*;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ModelFile {
    path: String,
    size: u64,
    #[serde(default)]
    picked: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ModelList {
    model: String,
    revision: String,
    files: Vec<ModelFile>,
}

#[derive(Default)]
pub(super) struct ModelsWindow {
    pub(super) open: bool,
    model: String,
    lm_studio: bool,
    list: Option<ModelList>,
    ticks: Vec<bool>,
    pick: crate::ticks::Ticks,
    error: Option<String>,
    loading: Option<Receiver<Result<ModelList, String>>>,
    sending: Option<Receiver<Result<serde_json::Value, String>>>,
}

/// The token for gated models, from the environment the window was started in.
fn token() -> Option<String> {
    std::env::var("HF_TOKEN").ok().or_else(|| std::env::var("HUGGING_FACE_HUB_TOKEN").ok()).filter(|t| !t.trim().is_empty())
}

impl App {
    pub(super) fn models_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.models.open {
            return;
        }
        // Answers on their way.
        if let Some(rx) = &self.models.loading {
            if let Ok(r) = rx.try_recv() {
                self.models.loading = None;
                match r {
                    Ok(l) => {
                        self.models.pick = Default::default();
                        self.models.ticks = l.files.iter().map(|f| f.picked).collect();
                        self.models.list = Some(l);
                        self.models.error = None;
                    }
                    Err(e) => self.models.error = Some(e),
                }
            }
        }
        if let Some(rx) = &self.models.sending {
            if let Ok(r) = rx.try_recv() {
                self.models.sending = None;
                match r {
                    Ok(v) => {
                        let n = v["results"].as_array().map(|r| r.iter().filter(|x| x["error"].is_null()).count()).unwrap_or(0);
                        self.toast(format!("{n} file(s) of {} added", self.models.model.trim()));
                        self.models.open = false;
                        self.models.list = None;
                    }
                    Err(e) => self.models.error = Some(e),
                }
            }
        }
        if self.models.loading.is_some() || self.models.sending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        let mut open = true;
        let (mut list_files, mut download) = (false, false);
        // LM Studio's own folder may be on another drive.
        let room = if self.models.lm_studio { None } else { self.room_in(ctx, None) };
        let mut m = std::mem::take(&mut self.models);
        egui::Window::new("Add AI model")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(620.0, 420.0))
            .default_pos(ctx.content_rect().center() - Vec2::new(310.0, 220.0))
            .show(ctx, |ui| {
                label(ui, p, "A model from Hugging Face: its name (organisation/model) or its page's address.");
                ui.horizontal(|ui| {
                    let r = ui.add_sized(Vec2::new(420.0, 26.0), egui::TextEdit::singleline(&mut m.model).hint_text("TheBloke/Llama-2-7B-GGUF"));
                    if r.changed() {
                        m.list = None; // of another model
                    }
                    if (ui.add_enabled(m.loading.is_none() && !m.model.trim().is_empty(), egui::Button::new("List files")).clicked()
                        || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                        && !m.model.trim().is_empty()
                    {
                        list_files = true;
                    }
                    if m.loading.is_some() {
                        ui.spinner();
                    }
                });
                ui.checkbox(&mut m.lm_studio, "Into LM Studio's model folder");
                if token().is_none() {
                    label(ui, p, "Gated or private models need your Hugging Face token in HF_TOKEN when reIDM starts.");
                }
                if let Some(e) = &m.error {
                    ui.label(RichText::new(e).color(p.err));
                }
                if let Some(l) = &m.list {
                    ui.separator();
                    label(ui, p, &format!("{} ({}) — ticked: what reIDM picks; tick others to add them.", l.model, l.revision));
                    let shown = m.pick.shown(l.files.len(), |i| (&l.files[i].path, Some(l.files[i].size)));
                    ui.horizontal(|ui| {
                        if let Some(change) = m.pick.bar(ui) {
                            shown.iter().for_each(|&i| m.ticks[i] = change(m.ticks[i]));
                        }
                    });
                    egui::ScrollArea::vertical().max_height(list_height(ui, 34.0)).auto_shrink([false, false]).show(ui, |ui| {
                        for &i in shown.iter() {
                            let f = &l.files[i];
                            ui.horizontal(|ui| {
                                m.pick.tick(ui, &shown, (i, m.ticks[i]), RichText::new(&f.path).size(12.0).color(p.text), &f.path, |j, on| m.ticks[j] = on);
                                ui.label(RichText::new(size_human(f.size)).size(12.0).color(p.text_dim));
                            });
                        }
                    });
                    let n = m.ticks.iter().filter(|t| **t).count();
                    let total: u64 = l.files.iter().zip(&m.ticks).filter(|(_, t)| **t).map(|(f, _)| f.size).sum();
                    ui.horizontal(|ui| {
                        if ui.add_enabled(n > 0 && m.sending.is_none(), egui::Button::new(format!("Download {n} file(s), {}", size_human(total)))).clicked() {
                            download = true;
                        }
                        if m.sending.is_some() {
                            ui.spinner();
                        }
                        room_line(ui, p, room, total);
                    });
                }
            });
        if list_files {
            m.error = None;
            m.list = None;
            let body = serde_json::json!({ "model": m.model.trim(), "list": true, "token": token(), "endpoint": std::env::var("HF_ENDPOINT").ok() });
            let c = self.client.with_timeout(Duration::from_secs(60));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(c.post_json::<ModelList>("/api/models/huggingface", body));
            });
            m.loading = Some(rx);
        }
        if download {
            if let Some(l) = &m.list {
                // The ticked files by their exact paths: patterns with nothing wild in them.
                let include: Vec<&str> = l.files.iter().zip(&m.ticks).filter(|(_, t)| **t).map(|(f, _)| f.path.as_str()).collect();
                let body = serde_json::json!({ "model": m.model.trim(), "include": include, "lm_studio": m.lm_studio, "token": token(), "endpoint": std::env::var("HF_ENDPOINT").ok() });
                let c = self.client.with_timeout(Duration::from_secs(120));
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(c.post_json::<serde_json::Value>("/api/models/huggingface", body));
                });
                m.sending = Some(rx);
            }
        }
        if !open {
            m.open = false;
        }
        self.models = m;
    }
}
