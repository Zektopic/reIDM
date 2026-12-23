//! The bars across the top of the window: storage warnings and a new release.

use super::*;
use reidm_core::update::Way;

impl App {
    /// What the service says is wrong with the download list's storage (a damaged list restored
    /// from its backup, saves failing). Stays until the service stops reporting it.
    pub(super) fn warnings_banner(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut warnings = self.snap.service.warnings.clone();
        if let Some(h) = &self.snap.service.hold {
            warnings.insert(0, format!("Downloads are waiting: {h}. Options › Advanced changes this."));
        }
        egui::Panel::top("warnings")
            .frame(egui::Frame::NONE.fill(p.warn.gamma_multiply(0.18)).inner_margin(egui::Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                for w in &warnings {
                    ui.horizontal(|ui| {
                        icons::dot(ui.painter(), egui::Rect::from_center_size(ui.cursor().min + Vec2::new(5.0, 8.0), Vec2::splat(10.0)), p.warn);
                        ui.add_space(14.0);
                        ui.label(RichText::new(w).color(p.text));
                    });
                }
            });
    }

    pub(super) fn update_banner(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(u) = &self.update else { return };
        enum Do {
            Dismiss,
            Notes,
            Fetch,
            Stop,
            Install,
        }
        let mut asked = None;
        let (installs, says) = INSTALLS;
        let asset = u.release.as_ref().and_then(|r| r.asset_for(std::env::consts::OS));
        // Without a digest there is nothing to check it against: only the release's page is offered.
        let by_hand = match u.way {
            Way::ByHand(how) => Some(how),
            Way::Installer if asset.is_none_or(|a| a.sha256().is_none()) => Some("reIDM can't check this release's installer, so it doesn't fetch it: see the release notes."),
            Way::Installer => None,
        };

        egui::Panel::top("update")
            .frame(egui::Frame::NONE.fill(p.accent.gamma_multiply(0.16)).inner_margin(egui::Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    icons::dot(ui.painter(), egui::Rect::from_center_size(ui.cursor().min + Vec2::new(5.0, 8.0), Vec2::splat(10.0)), p.accent);
                    ui.add_space(14.0);
                    ui.label(RichText::new(format!("reIDM {} is available — you have {}", u.version, env!("CARGO_PKG_VERSION"))).color(p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(tr("Dismiss")).clicked() {
                            asked = Some(Do::Dismiss);
                        }
                        if ui.small_button("Release notes").clicked() {
                            asked = Some(Do::Notes);
                        }
                        match (&u.installer, asset) {
                            (Installer::Coming { part, .. }, Some(a)) => {
                                if ui.small_button(tr("Cancel")).clicked() {
                                    asked = Some(Do::Stop);
                                }
                                let got = std::fs::metadata(part).map_or(0, |m| m.len());
                                let far = (got * 100).checked_div(a.size).map_or_else(|| size_human(got), |p| format!("{}%", p.min(100)));
                                ui.label(RichText::new(format!("Downloading {}: {far}", a.name)).color(p.text_dim).size(12.0));
                                ui.ctx().request_repaint_after(Duration::from_millis(300));
                            }
                            (Installer::Ready(_), _) => {
                                if ui.small_button(RichText::new(installs).strong()).on_hover_text(says).clicked() {
                                    asked = Some(Do::Install);
                                }
                            }
                            (_, Some(a)) if by_hand.is_none() => {
                                let size = if a.size > 0 { format!(" ({})", size_human(a.size)) } else { String::new() };
                                let tip = format!("{}, from reIDM's releases on GitHub, into reIDM's own folder. It is checked against the SHA-256 that GitHub gives for it. Nothing is installed yet.", a.name);
                                if ui.small_button(format!("{}{size}", tr("Download"))).on_hover_text(tip).clicked() {
                                    asked = Some(Do::Fetch);
                                }
                            }
                            _ => {}
                        }
                    });
                });
                // What happens next, or what went wrong, on a line of its own.
                let more = match (&u.installer, by_hand) {
                    (Installer::Ready(_), _) => Some((says.to_string(), p.text_dim)),
                    (Installer::Failed(e), _) => Some((format!("The new version was not downloaded: {e}"), p.err)),
                    (_, Some(how)) => Some((how.to_string(), p.text_dim)),
                    _ => None,
                };
                if let Some((text, color)) = more {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(24.0);
                        ui.label(RichText::new(text).color(color).size(12.0));
                    });
                }
            });

        match asked {
            Some(Do::Fetch) => self.fetch_update(),
            Some(Do::Install) => self.open_installer(),
            Some(Do::Dismiss) => {
                if let Some(u) = &mut self.update {
                    u.dismissed = true;
                }
            }
            Some(Do::Stop) => {
                if let Some(u) = &mut self.update {
                    if let Installer::Coming { stop, .. } = &u.installer {
                        stop.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    u.installer = Installer::NotAsked;
                }
            }
            Some(Do::Notes) => {
                let url = u.release.as_ref().map(|r| r.html_url.clone()).unwrap_or_default();
                self.about = false;
                open_external(&url);
            }
            None => {}
        }
    }
}

/// The button that opens the installer, and what then happens.
const INSTALLS: (&str, &str) = if cfg!(windows) {
    ("Close reIDM and install", "Downloaded and checked. Its installer opens and asks what to do; when you go on, it closes reIDM, replaces it and starts it again. Downloads carry on from where they were.")
} else if cfg!(target_os = "macos") {
    ("Open the disk image", "Downloaded and checked. The disk image opens: quit reIDM, then drag the new one to Applications in place of this one. Downloads carry on from where they were.")
} else {
    ("Open in the system's installer", "Downloaded and checked. The package opens in this system's own installer, which shows it and asks for your password. Afterwards, close reIDM's window and open it again.")
};
