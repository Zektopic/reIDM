//! Options › Downloads › *Videos*: the programs videos and galleries are fetched with, their versions, and
//! *Update now*.

use super::*;
use reidm_core::tools::Tool;
use serde::Deserialize;

/// `GET /api/tools`.
#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct ToolsAnswer {
    pub(super) updating: bool,
    pub(super) tools: Vec<Tool>,
}

#[derive(Default)]
pub(super) struct ToolsShown {
    pub(super) answer: Option<ToolsAnswer>,
    asked: Option<Receiver<Result<ToolsAnswer, String>>>,
    asked_at: Option<Instant>,
}

/// One program's line: "yt-dlp 2026.12.12 · looked for a newer one: Today 10:20".
fn line(t: &Tool, now: u64) -> String {
    let Some(_) = &t.path else { return format!("{}: none yet; fetched when it is needed, or installed by you", t.name) };
    let version = t.version.as_deref().unwrap_or("(version unknown)");
    match (t.own, t.checked) {
        (true, Some(at)) => format!("{} {version} · looked for a newer one: {}", t.name, crate::model::date_short(at, now)),
        (true, None) => format!("{} {version}", t.name),
        (false, _) => format!("{} {version} · this computer's own, updated with it", t.name),
    }
}

impl ToolsShown {
    /// Ask the service again, or first tell it to update them. On a thread of its own: a program's version
    /// can take seconds.
    fn ask(&mut self, c: &Client, update: bool) {
        let c = c.with_timeout(Duration::from_secs(150));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let asked = if update { c.post("/api/tools/update", serde_json::json!({})).map(drop) } else { Ok(()) };
            let _ = tx.send(asked.and_then(|_| c.get("/api/tools")).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())));
        });
        self.asked = Some(rx);
        self.asked_at = Some(Instant::now());
    }

    /// The section's lines. Nothing at all from a service that knows nothing of it.
    pub(super) fn show(&mut self, ui: &mut egui::Ui, p: &Palette, c: &Client) {
        if let Some(Ok(r)) = self.asked.as_ref().map(|rx| rx.try_recv()) {
            self.asked = None;
            if let Ok(a) = r {
                self.answer = Some(a);
            }
        }
        let updating = self.answer.as_ref().is_some_and(|a| a.updating);
        if self.asked.is_none() && self.asked_at.is_none_or(|t| updating && t.elapsed() > Duration::from_secs(2)) {
            self.ask(c, false);
        }
        if self.asked.is_some() || updating {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        let Some(a) = &self.answer else { return };
        let now = crate::model::now_secs();
        ui.add_space(4.0);
        for t in &a.tools {
            let r = ui.label(RichText::new(line(t, now)).color(p.text_dim));
            if let Some(path) = &t.path {
                r.on_hover_text(format!("{}: {}", t.purpose, path.display()));
            }
            if let Some(e) = &t.error {
                ui.label(RichText::new(format!("{}: {e}", t.name)).color(p.err));
            }
        }
        let mut update = false;
        ui.horizontal(|ui| {
            update = ui.add_enabled(!updating, egui::Button::new("Update now")).on_hover_text("When videos of a site stop working, a newer yt-dlp is usually the cure. Each is checked against its published SHA-256, and takes the old one's place only once it runs.").clicked();
            if updating {
                ui.spinner();
                ui.label("Getting the newest versions…");
            }
        });
        if update {
            if let Some(a) = &mut self.answer {
                a.updating = true;
            }
            self.ask(c, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_says_whose_program_it_is_and_how_new() {
        let t = Tool { name: "yt-dlp".into(), purpose: "finds the videos".into(), own: true, path: Some("/x/yt-dlp".into()), version: Some("2026.12.12".into()), checked: Some(1_000_000), error: None };
        assert!(line(&t, 1_000_100).starts_with("yt-dlp 2026.12.12 · looked for a newer one: "));
        assert_eq!(line(&Tool { own: false, version: None, ..t.clone() }, 0), "yt-dlp (version unknown) · this computer's own, updated with it");
        assert!(line(&Tool { path: None, ..t }, 0).contains("none yet"));
    }
}
