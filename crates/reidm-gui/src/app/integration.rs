//! How to connect a browser.

use super::*;

impl App {
    /// How to connect a browser, with what is known about the connection right now.
    pub(super) fn integration_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.show_integration {
            return;
        }
        let mut open = true;
        let svc = self.snap.service.clone();
        let mut copy: Option<String> = None;
        let mut set_password: Option<String> = None;
        egui::Window::new("Browser integration")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(560.0);
                match svc.extension.clone().filter(|e| e.seconds_ago < 180) {
                    Some(e) => {
                        ui.label(RichText::new(format!("Connected — reIDM extension {} in {}", e.version, if e.browser.is_empty() { "your browser" } else { &e.browser })).color(p.ok).strong());
                        label(ui, p, "Downloads you start in that browser are taken over by reIDM. Hold Alt while clicking a link to let the browser have it.");
                    }
                    None => {
                        ui.label(RichText::new("The reIDM extension has not connected yet").color(p.warn).strong());
                        label(ui, p, "Install it once in each browser you use (Chrome, Edge, Brave, Vivaldi, Opera, Chromium):");
                    }
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Install").strong());
                for (n, step) in [
                    "Open the browser's extensions page: chrome://extensions, edge://extensions or brave://extensions.",
                    "Turn on Developer mode (top right, or bottom left in Edge).",
                    "Choose Load unpacked and select the folder below.",
                ]
                .iter()
                .enumerate()
                {
                    ui.label(format!("{}. {step}", n + 1));
                }
                ui.add_space(6.0);
                match &svc.extension_dir {
                    Some(dir) => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(dir).monospace().color(p.text)).truncate());
                        });
                        ui.horizontal(|ui| {
                            if ui.button("Open the folder").clicked() {
                                open_external(dir);
                            }
                            if ui.button("Copy the path").clicked() {
                                copy = Some(dir.clone());
                            }
                        });
                        label(ui, p, "reIDM keeps this folder up to date, so the extension updates itself the next time the browser starts.");
                    }
                    None => {
                        ui.label(RichText::new("This installation does not include the extension folder. Run `reidm extension` from a terminal, or download reidm-extension.zip from the release page.").color(p.warn));
                    }
                }
                ui.add_space(8.0);
                ui.label(RichText::new("What it does").strong());
                label(ui, p, "• Takes over every browser download before the browser saves anything — the browser shows nothing and keeps nothing.\n\
                              • Checks reIDM can fetch the file (with your cookies) first; if not, the browser keeps it.\n\
                              • Starts reIDM if it is not running.\n\
                              • Finds video and audio, offers each quality, and grabs every resource on a page.");
                ui.add_space(8.0);
                ui.label(RichText::new("Other download managers' extensions").strong());
                label(ui, p, "Prism's, Mister Download Manager's and Awesome Downloader's extensions send their downloads to reIDM where those apps aren't installed (Options › Advanced).");
                ui.add_space(8.0);
                ui.label(RichText::new("aria2 RPC").strong());
                let s = svc.settings.clone().unwrap_or_default();
                let l = &svc.listeners;
                match (s.aria2_rpc, l["aria2"]["address"].as_str(), l["aria2"]["error"].as_str()) {
                    (Some(true), Some(addr), _) => {
                        label(ui, p, "Give AriaNg, an aria2 add-on or a script this address and secret:");
                        let secret = s.aria2_secret.clone().unwrap_or_default();
                        for (what, value) in [("Address", addr.to_string()), ("Secret", secret)] {
                            ui.horizontal(|ui| {
                                ui.label(format!("{what}:"));
                                ui.add(egui::Label::new(RichText::new(&value).monospace().color(p.text)).truncate());
                                if ui.small_button(tr("Copy")).clicked() {
                                    copy = Some(value.clone());
                                }
                            });
                        }
                    }
                    (Some(true), _, Some(e)) => {
                        ui.label(RichText::new(e).color(p.warn));
                    }
                    _ => label(ui, p, "Off. Options › Advanced › Answer aria2 RPC calls."),
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Remote control from a phone").strong());
                match (s.remote_access, l["remote"]["addresses"].as_array(), l["remote"]["error"].as_str()) {
                    (Some(true), Some(addrs), _) if !addrs.is_empty() => {
                        label(ui, p, "On a phone or computer on this network, open:");
                        for a in addrs.iter().filter_map(|a| a.as_str()) {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(a).monospace().color(p.text)));
                                if ui.small_button(tr("Copy")).clicked() {
                                    copy = Some(a.to_string());
                                }
                            });
                        }
                    }
                    (Some(true), _, Some(e)) => {
                        ui.label(RichText::new(e).color(p.warn));
                    }
                    (Some(true), _, None) => label(ui, p, "On; this computer's network address wasn't found."),
                    _ => label(ui, p, "Off. Options › Advanced › Remote control from the local network."),
                }
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.remote_password).password(true).hint_text(if s.remote_password_set == Some(true) { "new password" } else { "password, 8 characters or more" }).desired_width(220.0));
                    let ok = self.remote_password.chars().count() >= 8;
                    if ui.add_enabled(ok, egui::Button::new("Set password")).clicked() {
                        set_password = Some(std::mem::take(&mut self.remote_password));
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Click'n'Load").strong());
                match (s.click_n_load, l["click_n_load"]["error"].as_str()) {
                    (Some(true), Some(e)) => {
                        ui.label(RichText::new(e).color(p.warn));
                    }
                    (Some(true), None) => label(ui, p, "On, port 9666. The links a site sends wait in Links from the browser for you to pick."),
                    _ => label(ui, p, "Off. Options › Advanced › Answer Click'n'Load."),
                }
            });
        if let Some(pw) = set_password {
            self.cmd.run(move |c| {
                let r = c.post("/api/settings", serde_json::json!({ "remote_password": pw }));
                reply(move |app: &mut App| match r {
                    Ok(_) => app.toast("Password set. Devices signed in before must sign in again."),
                    Err(e) => app.toast(format!("The password wasn't set: {e}")),
                })
            });
        }
        if let Some(c) = copy {
            self.copy_text(ctx, c);
            self.toast("Copied");
        }
        if !open {
            self.show_integration = false;
        }
    }
}
