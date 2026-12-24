//! The Options dialog: five plain tabs, each option with a line saying what it does, and an
//! *Advanced settings* switch at the bottom left that adds a sixth tab — a grid of everything
//! else, each with its unit and a way back to the default (qBittorrent's split, from the
//! October competitor review).
//!
//! What the service doesn't report is left out (an older service has no proxy, presets or
//! timeouts), and Save sends only what changed (`crate::options`).

use super::*;
use crate::model::{Performance, ProxyKind, ProxyMode};
use crate::notify::OnFinish;
use crate::options::{AdvValue, Kind, Videos, ADVANCED};
use reidm_core::media::VideoCodec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum OptTab {
    General,
    Folders,
    Downloads,
    Network,
    Torrents,
    Advanced,
}

pub(super) struct OptionsDialog {
    pub(super) open: bool,
    pub(super) tab: OptTab,
    /// The service's settings as edited.
    pub(super) form: OptionsForm,
    /// The settings Options was opened with, to send only what changed; `None` until they have
    /// loaded, and Save is not offered until then.
    pub(super) base: Option<OptionsForm>,
    /// The window's own preferences when the dialog opened, for Cancel to put back (the theme
    /// changes the moment it is ticked).
    prefs_before: Option<Prefs>,
    /// Starting at sign-in, as edited and as found; `None` where it can't be told.
    autostart: Option<bool>,
    autostart_before: Option<bool>,
    /// The videos' settings, as edited and as found; `None` until they have loaded.
    pub(super) videos: Option<Videos>,
    videos_before: Option<Videos>,
    /// What videos are fetched with; asked for when the Downloads tab is looked at.
    pub(super) tools: super::tools::ToolsShown,
    /// The same for opening magnet links, `.torrent` files and `reidm://` links.
    links: Option<bool>,
    links_before: Option<bool>,
}

impl Default for OptionsDialog {
    fn default() -> Self {
        OptionsDialog {
            open: false,
            tab: OptTab::General,
            form: OptionsForm::from_settings(&Default::default()),
            base: None,
            prefs_before: None,
            autostart: None,
            autostart_before: None,
            videos: None,
            videos_before: None,
            tools: Default::default(),
            links: None,
            links_before: None,
        }
    }
}

/// The quality, codec and container of a video nobody chose them for.
fn videos_row(ui: &mut egui::Ui, v: &mut Videos) {
    let q = &mut v.quality;
    let height = |h: u32| if h == 0 { "Best quality".to_string() } else { format!("Up to {h}p") };
    let kept_in = |c: &str| if c.is_empty() { "As it comes".to_string() } else { c.to_uppercase() };
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("video-height").selected_text(height(q.height)).show_ui(ui, |ui| {
            for h in [0, 2160, 1440, 1080, 720, 480, 360] {
                ui.selectable_value(&mut q.height, h, height(h));
            }
        });
        let codec = |c: VideoCodec| if c == VideoCodec::Any { "Any codec" } else { c.label() };
        egui::ComboBox::from_id_salt("video-codec").selected_text(codec(q.codec)).show_ui(ui, |ui| {
            for c in VideoCodec::ALL {
                ui.selectable_value(&mut q.codec, c, codec(c));
            }
        });
        egui::ComboBox::from_id_salt("video-container").selected_text(kept_in(&q.container)).show_ui(ui, |ui| {
            for c in std::iter::once("").chain(reidm_core::media::CONTAINERS) {
                ui.selectable_value(&mut q.container, c.to_string(), kept_in(c));
            }
        });
        if ui.add_enabled(*q != Videos::plays_anywhere(), egui::Button::new("Plays anywhere")).on_hover_text("1080p, H.264, MP4: what nearly every phone, TV and editor plays").clicked() {
            *q = Videos::plays_anywhere();
        }
    });
}

/// What a tab asks for that the dialog does after drawing.
#[derive(Default)]
struct Asked {
    integration: bool,
    scheduler: bool,
    debrid: bool,
    check_updates: bool,
}

/// The line under an option that says what it does.
fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    // In line with the text of the checkbox or radio button above it.
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, ..Default::default() }).show(ui, |ui| label(ui, p, text));
    ui.add_space(6.0);
}

fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).strong());
    ui.add_space(2.0);
}

impl App {
    /// Options opens on the settings last polled, and fetches them again: Save sends only what
    /// changed against those, and is offered only once they are known.
    pub(super) fn open_options(&mut self) {
        if self.options.open {
            return;
        }
        let base = self.known_settings().map(|s| OptionsForm::from_settings(&s));
        let o = &mut self.options;
        if let Some(b) = &base {
            o.form = b.clone();
        }
        o.base = base;
        o.prefs_before = Some(self.prefs.clone());
        o.autostart = crate::autostart::enabled();
        o.autostart_before = o.autostart;
        (o.videos, o.videos_before) = (None, None);
        o.tools = Default::default();
        o.links = crate::links::enabled();
        o.links_before = o.links;
        o.tab = OptTab::General;
        o.open = true;
        self.cmd.run(|c| {
            let s = c.settings();
            let videos = c.get("/api/settings").ok().and_then(|t| serde_json::from_str::<Videos>(&t).ok());
            reply(move |app: &mut App| {
                let Ok(s) = s else { return };
                let fresh = OptionsForm::from_settings(&s);
                let o = &mut app.options;
                if o.videos == o.videos_before {
                    (o.videos, o.videos_before) = (videos.clone(), videos);
                }
                // Unless the user has started editing, show the very latest.
                if o.base.as_ref().is_none_or(|b| *b == o.form) {
                    o.form = fresh.clone();
                    o.base = Some(fresh);
                }
            })
        });
    }

    /// Where a category goes when the user hasn't chosen: under the download folder.
    pub(super) fn default_folder(&self, name: &str) -> String {
        let base = std::path::Path::new(&self.options.form.dir);
        if name == reidm_core::Category::General.name() { base.to_string_lossy().into_owned() } else { base.join(name).to_string_lossy().into_owned() }
    }

    pub(super) fn options_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.options.open {
            return;
        }
        // A tab can go away under the user: Advanced unticked, or a service without a proxy.
        let tabs: Vec<(OptTab, &str)> = [
            (OptTab::General, "General"),
            (OptTab::Folders, "Folders"),
            (OptTab::Downloads, "Downloads"),
            (OptTab::Network, "Network"),
            (OptTab::Torrents, "Torrents"),
            (OptTab::Advanced, "Advanced"),
        ]
        .into_iter()
        .filter(|(t, _)| match t {
            OptTab::Network => self.options.form.proxy.is_some(),
            OptTab::Advanced => self.prefs.advanced_settings,
            _ => true,
        })
        .collect();
        if !tabs.iter().any(|(t, _)| *t == self.options.tab) {
            self.options.tab = OptTab::General;
        }
        // Opened before the service answered: the settings have come with the list since.
        if self.options.base.is_none() {
            if let Some(b) = self.known_settings().map(|s| OptionsForm::from_settings(&s)) {
                self.options.form = b.clone();
                self.options.base = Some(b);
            }
        }
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        let mut asked = Asked::default();
        window("Options").open(&mut open).max_width(680.0).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.horizontal(|ui| {
                for (t, name) in &tabs {
                    ui.selectable_value(&mut self.options.tab, *t, *name);
                }
            });
            ui.separator();
            // The same height on every tab, so switching doesn't make the window jump: as much
            // of the main window as is left around the dialog's title, tabs and buttons. Where a
            // tab is still taller, a solid scroll bar (not egui's hover-only one) says there is
            // more, so a caption cut at the bottom doesn't read as a mistake.
            let body = (ctx.content_rect().height() - 230.0).clamp(240.0, 560.0);
            // The handle in the text's colour: a solid bar otherwise uses the widgets' fill,
            // which in the light theme is nearly the panel's own colour.
            ui.style_mut().spacing.scroll = egui::style::ScrollStyle { foreground_color: true, ..egui::style::ScrollStyle::solid() };
            egui::ScrollArea::vertical()
                .max_height(body)
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| match self.options.tab {
                OptTab::General => self.general_tab(ui, p, &mut asked),
                OptTab::Folders => self.folders_tab(ui, p),
                OptTab::Downloads => self.downloads_tab(ui, p, &mut asked),
                OptTab::Network => self.network_tab(ui, p),
                OptTab::Torrents => self.torrents_tab(ui, p),
                OptTab::Advanced => self.advanced_tab(ui, p),
            });
            ui.separator();
            let loaded = self.options.base.is_some();
            if !loaded {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Loading the service's settings… they can be saved once they have loaded.").color(p.warn));
                });
            }
            // On a line of its own (in the row of buttons a long reason widened the window), and
            // always there, empty or not, so the dialog doesn't jump when one appears.
            let problem = self.options.form.problem();
            ui.label(RichText::new(problem.unwrap_or(" ")).color(p.err));
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.prefs.advanced_settings, "Advanced settings").on_hover_text("Adds a tab with every setting, for fine-tuning");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Cancel"))).clicked() {
                        cancel = true;
                    }
                    // Without the settings as they are, Save would have nothing to compare with
                    // and could only write the defaults shown over the user's own.
                    if ui.add_enabled(loaded && problem.is_none(), egui::Button::new(RichText::new(tr("Save")).strong()).min_size(Vec2::new(90.0, 28.0))).clicked() {
                        save = true;
                    }
                });
            });
        });
        if asked.integration {
            self.show_integration = true;
        }
        if asked.debrid {
            self.open_debrid();
        }
        if asked.scheduler {
            self.open_scheduler();
        }
        if asked.check_updates {
            self.check_for_updates();
        }
        if save {
            self.save_options();
        } else if cancel || !open {
            self.cancel_options();
        }
    }

    /// Close Options without saving: the window's own preferences go back too, except the
    /// Advanced switch, which is a choice of view rather than a setting.
    pub(super) fn cancel_options(&mut self) {
        if let Some(before) = self.options.prefs_before.take() {
            self.prefs.undo_options(&before);
            if self.prefs.advanced_settings != before.advanced_settings {
                self.prefs.save();
            }
        }
        self.options.open = false;
    }

    fn save_options(&mut self) {
        // The window's own preferences save at once; the service's, only what changed.
        self.prefs.save();
        let o = &mut self.options;
        o.open = false;
        o.prefs_before = None;
        // The address as it will be used, even if its field still has the keyboard.
        if let Some(px) = &mut o.form.proxy {
            px.tidy_host();
        }
        let autostart = match (o.autostart, o.autostart != o.autostart_before) {
            (Some(on), true) => crate::autostart::set(on).err().map(|e| format!("Options saved, but starting at sign-in could not be changed: {e}")),
            _ => None,
        };
        let links = match (o.links, o.links != o.links_before) {
            (Some(on), true) => {
                let r = crate::links::set(on);
                // Windows leaves the choice of program to its own settings.
                #[cfg(windows)]
                if on && r.is_ok() {
                    open_external("ms-settings:defaultapps?registeredAppUser=reIDM");
                }
                r.err().map(|e| format!("Options saved, but which program opens magnet links could not be changed: {e}"))
            }
            _ => None,
        };
        let saved = autostart.or(links).unwrap_or_else(|| "Options saved".into());
        let mut patch = self.options.base.as_ref().map(|b| self.options.form.changes(b)).unwrap_or_default();
        if let (Some(v), Some(b)) = (&self.options.videos, &self.options.videos_before) {
            patch.extend(v.changes(b));
        }
        if patch.is_empty() {
            self.toast(saved);
            return;
        }
        self.save_settings(serde_json::Value::Object(patch), move |app, r| match r {
            Ok(()) => app.toast(saved),
            Err(e) => {
                // Back to the dialog, as edited, to put it right.
                app.options.open = true;
                app.toast(format!("Could not save: {e}"));
            }
        });
    }

    /// Options › General: how reIDM starts and behaves, and the browser.
    fn general_tab(&mut self, ui: &mut egui::Ui, p: &Palette, asked: &mut Asked) {
        let o = &mut self.options;
        if let Some(on) = &mut o.autostart {
            ui.checkbox(on, "Start reIDM when you sign in");
            caption(ui, p, "Starts the download service in the background, so downloads from the browser are caught before you open this window.");
        }
        if let Some(on) = &mut o.links {
            ui.checkbox(on, "Open magnet links, .torrent files and reidm:// links with reIDM");
            caption(ui, p, if cfg!(windows) {
                "Clicked in a browser or another program, they open Add URL or Add torrent here; nothing is downloaded until you start it. Windows' settings open next, to choose reIDM there."
            } else {
                "Clicked in a browser or another program, they open Add URL or Add torrent here; nothing is downloaded until you start it."
            });
        }
        if let Some(on) = &mut o.form.keep_awake {
            ui.checkbox(on, "Keep the computer awake while downloading");
            caption(ui, p, "The computer doesn't go to sleep until downloads finish. It can still be put to sleep by hand.");
        }
        if self.tray_available == Some(true) {
            ui.checkbox(&mut self.prefs.tray, "Show reIDM's icon in the notification area");
            caption(ui, p, "Its menu adds links, pauses or resumes everything, and says what to do when the downloads are done.");
            ui.add_enabled_ui(self.prefs.tray && !self.stays_put, |ui| {
                ui.checkbox(&mut self.prefs.close_to_tray, "Closing the window keeps reIDM in the notification area");
                caption(ui, p, if self.stays_put {
                    "Not on Wayland, where a program can't hide its window: closing it closes reIDM's window and icon, and downloads carry on in the background."
                } else {
                    "Downloads carry on either way; the icon brings the window back."
                });
            });
        }

        section(ui, "When a download finishes");
        let tray = self.prefs.tray && self.tray_available == Some(true);
        let current = self.prefs.on_finish(tray);
        for (choice, text) in [
            (OnFinish::Notification, "Show a notification"),
            (OnFinish::Dialog, "Show the Download complete window"),
            (OnFinish::Nothing, "Nothing"),
        ] {
            if ui.radio(current == choice, text).clicked() {
                self.prefs.on_finish = Some(choice);
            }
        }
        caption(ui, p, match current {
            OnFinish::Notification => "A notification from the desktop. Where they are switched off, the Download complete window shows instead.",
            OnFinish::Dialog => "The small Download complete window, with buttons to open the file or its folder.",
            OnFinish::Nothing => "The list still shows it as complete.",
        });
        ui.horizontal(|ui| {
            ui.label("Open these types of file by themselves");
            ui.add(egui::TextEdit::singleline(&mut self.prefs.open_types).hint_text("none — for example pdf, epub, mp3").desired_width(280.0));
        });
        match crate::opens::refused(&self.prefs.open_types).as_slice() {
            [] => caption(ui, p, "As soon as they have finished, while reIDM's window or icon is there. Only documents, pictures, music and videos: never a program, a script or an archive."),
            never => {
                ui.label(RichText::new(format!("Never opened by itself: {}. Only documents, pictures, music and videos are.", never.join(", "))).color(p.warn).size(12.0));
                ui.add_space(6.0);
            }
        }

        section(ui, "Look");
        ui.horizontal(|ui| {
            ui.label(tr("Theme"));
            self.theme_choice(ui);
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Size of everything in the window");
            // Applied on letting go: while it is dragged, the slider would move under the pointer.
            let now = (ui.ctx().zoom_factor() * 100.0).round() as u32;
            let id = egui::Id::unique("options-zoom");
            let mut z = ui.data(|d| d.get_temp::<u32>(id)).unwrap_or(now);
            let r = ui.add(egui::Slider::new(&mut z, 70..=200).step_by(5.0).suffix(" %"));
            if r.dragged() {
                ui.data_mut(|d| d.insert_temp(id, z));
            } else {
                ui.data_mut(|d| d.remove::<u32>(id));
                if z != now {
                    ui.ctx().set_zoom_factor(z as f32 / 100.0);
                }
            }
        });
        caption(ui, p, "Also with Ctrl and + or −, and Ctrl+0 for the normal size (Cmd on a Mac).");
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            ui.checkbox(&mut self.prefs.software_drawing, "Draw the window without the graphics card");
            caption(ui, p, "For a graphics driver that draws reIDM wrong, or not at all. Slower to draw; from the next start. Once only: reidm-gui --software.");
        }
        ui.checkbox(&mut self.prefs.speed_in_bits, "Show speeds in bits per second");
        caption(ui, p, "Mbit/s, as internet plans are sold (8 bits make a byte), instead of MB/s. Speed limits are still set in KB/s.");

        section(ui, "Links you copy");
        ui.checkbox(&mut self.prefs.clipboard, "Fill Add URL with links from the clipboard");
        caption(ui, p, "Links you copied are already in Add URL when it opens.");
        ui.checkbox(&mut self.prefs.watch_clipboard, "Watch the clipboard for download links");
        caption(ui, p, "When you copy a link to a file or a magnet link, reIDM offers to download it, once. It looks about once a second while this is on.");

        section(ui, "Browser");
        ui.horizontal(|ui| {
            match self.snap.service.extension.clone().filter(|e| e.seconds_ago < 180) {
                Some(e) => ui.label(RichText::new(format!("Connected: reIDM extension {} in {}", e.version, e.browser)).color(p.ok)),
                None => ui.label(RichText::new("reIDM's extension is not connected").color(p.warn)),
            };
            if ui.button("Set up…").clicked() {
                asked.integration = true;
            }
        });
        caption(ui, p, "The extension hands the browser's downloads to reIDM.");
        let mut starts = !self.prefs.quit_until_opened;
        ui.checkbox(&mut starts, "A download in the browser starts reIDM again after I quit it");
        self.prefs.quit_until_opened = !starts;
        caption(ui, p, "Off: once quit, reIDM stays closed until you open it, and downloads stay with the browser.");

        section(ui, "Updates");
        ui.horizontal(|ui| {
            if ui.button("Check now").clicked() {
                asked.check_updates = true;
            }
        });
        ui.checkbox(&mut self.prefs.look_for_updates, "Look for a new version when reIDM opens");
        caption(ui, p, "Asks GitHub for the newest release; nothing is downloaded or installed by itself.");

        section(ui, tr("Language"));
        let shown = self.prefs.language.as_deref().and_then(|c| crate::i18n::LANGUAGES.iter().find(|(l, _)| *l == c)).map_or(tr("System language"), |(_, n)| *n);
        egui::ComboBox::from_id_salt("language").selected_text(shown).width(220.0).show_ui(ui, |ui| self.language_choice(ui));
        caption(ui, p, "The menus, the list and the common buttons; the rest is in English. Kept at once.");
    }

    /// Options › Folders: where downloads go, and where each type of file goes.
    fn folders_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        section(ui, "Download folder");
        ui.horizontal(|ui| {
            ui.add_sized(Vec2::new(440.0, 24.0), egui::TextEdit::singleline(&mut self.options.form.dir));
            if ui.button(tr("Browse…")).clicked() {
                self.picker.open(&self.ctx, PickFor::DownloadDir, Ask::Folder { start: self.options.form.dir.clone() });
            }
        });
        caption(ui, p, "Where finished downloads go, unless one is given a folder of its own.");

        ui.checkbox(&mut self.options.form.sort, "Save each download in the folder for its type");
        caption(ui, p, "By type: videos in Video, archives in Compressed, installers in Programs… A folder left empty is the one under the download folder shown in grey.");
        let defaults: Vec<String> = self.options.form.folders.iter().map(|(n, _)| self.default_folder(n)).collect();
        let sort = self.options.form.sort;
        let mut pick: Option<(&'static str, String)> = None;
        let further = &mut self.options.form.further;
        egui::Grid::new("folders").num_columns(5).spacing(Vec2::new(8.0, 6.0)).show(ui, |ui| {
            for ((name, dir), default) in self.options.form.folders.iter_mut().zip(&defaults) {
                let name: &'static str = name;
                let on = sort || name == "General";
                ui.add_enabled_ui(on, |ui| ui.label(if name == "General" { "Everything else" } else { name }));
                let width = if further.is_some() { 230.0 } else { 330.0 };
                ui.add_enabled_ui(on, |ui| ui.add_sized(Vec2::new(width, 22.0), egui::TextEdit::singleline(dir).hint_text(default.as_str())));
                if ui.add_enabled(on, egui::Button::new(tr("Browse…"))).clicked() {
                    let start = if dir.is_empty() { default.clone() } else { dir.clone() };
                    pick = Some((name, start));
                }
                if ui.add_enabled(!dir.is_empty(), egui::Button::new(tr("Default"))).on_hover_text("Back to the folder under the download folder").clicked() {
                    dir.clear();
                }
                if let (Some((_, types)), Some(c)) = (further.iter_mut().flatten().find(|(n, _)| *n == name), reidm_core::category::ALL.iter().find(|c| c.name() == name)) {
                    ui.add_sized(Vec2::new(100.0, 22.0), egui::TextEdit::singleline(types).hint_text("further types")).on_hover_text(format!("Filed here besides: {}", c.extensions().join(", ")));
                }
                ui.end_row();
            }
        });
        if let Some((name, start)) = pick {
            self.picker.open(&self.ctx, PickFor::CategoryDir(name), Ask::Folder { start });
        }
        self.own_categories_part(ui, p);
        self.rules_part(ui, p);
    }

    /// The user's own categories.
    fn own_categories_part(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let start = self.options.form.dir.clone();
        let base = std::path::PathBuf::from(&start);
        let Some(list) = &mut self.options.form.own else { return };
        section(ui, "Your own categories");
        let (mut drop, mut pick, mut renamed) = (None, None, None);
        if !list.is_empty() {
            egui::Grid::new("own-categories").num_columns(4).spacing(Vec2::new(6.0, 6.0)).show(ui, |ui| {
                for (i, c) in list.iter_mut().enumerate() {
                    let old = c.name.clone();
                    if ui.add_sized(Vec2::new(110.0, 22.0), egui::TextEdit::singleline(&mut c.name).hint_text("name")).changed() {
                        renamed = Some((old, c.name.clone()));
                    }
                    ui.add_sized(Vec2::new(170.0, 22.0), egui::TextEdit::singleline(&mut c.types).hint_text("types: step, iges, stl"));
                    let default = base.join(c.name.trim()).display().to_string();
                    ui.add_sized(Vec2::new(200.0, 22.0), egui::TextEdit::singleline(&mut c.folder).hint_text(default));
                    ui.horizontal(|ui| {
                        if ui.button("…").on_hover_text("Choose the folder").clicked() {
                            pick = Some((i, if c.folder.is_empty() { start.clone() } else { c.folder.clone() }));
                        }
                        if ui.button(tr("Remove")).clicked() {
                            drop = Some(i);
                        }
                    });
                    ui.end_row();
                }
            });
        }
        if let Some(i) = drop {
            list.remove(i);
        }
        if ui.button("Add a category…").clicked() {
            list.push(Default::default());
        }
        caption(ui, p, "Shown in the sidebar with the others. A type listed here is taken from the category that had it. Files downloaded already stay where they are.");
        if let Some((old, new)) = renamed {
            self.options.form.renamed(&old, &new);
        }
        if let Some((i, start)) = pick {
            self.picker.open(&self.ctx, PickFor::OwnDir(i), Ask::Folder { start });
        }
    }

    /// Folders and queues by site and name.
    fn rules_part(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (queues, start) = (self.named_queues(), self.options.form.dir.clone());
        let categories = if self.options.form.own.is_some() { self.options.form.category_names() } else { Vec::new() };
        let Some(list) = &mut self.options.form.rules else { return };
        section(ui, "Rules by site and name");
        let (mut drop, mut up, mut pick) = (None, None, None);
        if !list.is_empty() {
            egui::Grid::new("rules").num_columns(6).spacing(Vec2::new(6.0, 6.0)).show(ui, |ui| {
                for (i, r) in list.iter_mut().enumerate() {
                    ui.add_sized(Vec2::new(110.0, 22.0), egui::TextEdit::singleline(&mut r.site).hint_text("any site"));
                    ui.add_sized(Vec2::new(100.0, 22.0), egui::TextEdit::singleline(&mut r.name).hint_text("any name"));
                    ui.add_sized(Vec2::new(150.0, 22.0), egui::TextEdit::singleline(&mut r.folder).hint_text("folder by type")).on_hover_text("A folder, or a category's name");
                    ui.menu_button("…", |ui| {
                        if ui.button("Choose the folder…").clicked() {
                            let own = r.folder.is_empty() || categories.contains(&r.folder);
                            pick = Some((i, if own { start.clone() } else { r.folder.clone() }));
                            ui.close();
                        }
                        for c in &categories {
                            if ui.button(c).clicked() {
                                r.folder = c.clone();
                                ui.close();
                            }
                        }
                    });
                    let name = |q: u32| if q == 1 { tr("Download Later").to_string() } else { queues.iter().find(|(id, _)| *id == q).map_or_else(|| format!("queue {q}"), |(_, n)| n.clone()) };
                    egui::ComboBox::from_id_salt(("rule-queue", i)).width(100.0).selected_text(r.queue.map_or("at once".into(), name)).show_ui(ui, |ui| {
                        ui.selectable_value(&mut r.queue, None, "at once");
                        for q in std::iter::once(1).chain(queues.iter().map(|(id, _)| *id)) {
                            ui.selectable_value(&mut r.queue, Some(q), name(q));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(i > 0, egui::Button::new("Up")).on_hover_text("Before the rule above it").clicked() {
                            up = Some(i);
                        }
                        if ui.button(tr("Remove")).clicked() {
                            drop = Some(i);
                        }
                    });
                    ui.end_row();
                }
            });
        }
        if let Some(i) = up {
            list.swap(i, i - 1);
        }
        if let Some(i) = drop {
            list.remove(i);
        }
        if ui.button("Add a rule…").clicked() {
            list.push(Default::default());
        }
        caption(ui, p, "The first rule that fits a new download decides, before sorting by type. Site: example.com, its subdomains included; where the file is, or the page it came from. Name: *S??E??* or a word in it. A queue makes it wait there. One with neither folder nor queue is an exception to those below. Instead of a folder, … offers a category, whose folder it then is.");
        if let Some((i, start)) = pick {
            self.picker.open(&self.ctx, PickFor::RuleDir(i), Ask::Folder { start });
        }
    }

    /// Options › Downloads: how hard reIDM works, and how fast.
    fn downloads_tab(&mut self, ui: &mut egui::Ui, p: &Palette, asked: &mut Asked) {
        let f = &mut self.options.form;
        if let Some(cur) = f.performance() {
            section(ui, "Performance");
            ui.horizontal(|ui| {
                for preset in Performance::PRESETS {
                    if ui.radio(cur == preset, preset.label()).clicked() {
                        f.set_performance(preset);
                    }
                }
                if cur == Performance::Custom {
                    ui.add_enabled(false, egui::RadioButton::new(true, Performance::Custom.label()));
                }
            });
            caption(ui, p, cur.caption());
        }

        section(ui, "Downloads at the same time");
        // Logarithmic: most people want 2 to 8, and on a straight 1–64 scale those share the
        // first tenth of the rail.
        if ui.add(egui::Slider::new(&mut f.max, crate::options::AT_ONCE).logarithmic(true)).changed() {
            f.knob_changed();
        }
        caption(ui, p, "The rest wait their turn. Torrents that are only sharing don't count.");

        section(ui, "Speed");
        ui.horizontal(|ui| {
            ui.checkbox(&mut f.limit_on, "Limit the total download speed to");
            ui.add_enabled(f.limit_on, egui::DragValue::new(&mut f.limit_kb).range(1..=10_000_000).suffix(" KB/s"));
        });
        caption(ui, p, "Shared by every download, and applied at once. One download can have a lower limit of its own in its Properties.");

        if let Some(v) = &mut self.options.videos {
            section(ui, "Videos");
            videos_row(ui, v);
            caption(ui, p, "For links you paste, the browser's popup and right-click menu, and feeds. Where a video has no such format it comes in the nearest. A quality picked from a list is the one you get.");
            ui.checkbox(&mut v.metadata, "Put the title and chapters into videos and music, and the cover into music");
            self.options.tools.show(ui, p, &self.client);
        }

        section(ui, "File hosts");
        if ui.button(tr("Debrid accounts…")).clicked() {
            asked.debrid = true;
        }
        caption(ui, p, "Real-Debrid, AllDebrid, Premiumize, TorBox or Debrid-Link: file hosts' links at full speed through your own account.");

        section(ui, "Schedule");
        if ui.button(tr("Queues and schedules…")).clicked() {
            asked.scheduler = true;
        }
        caption(ui, p, "Starts and stops Download later, and any queue you make, at set times such as overnight. A queue you make can have a speed limit of its own.");

        section(ui, "Asking before each download");
        label(ui, p, "Whether the browser asks before handing a download to reIDM (the extension's Download file info dialog) is set in the reIDM extension's options.");
    }

    /// Options › Network: the proxy.
    fn network_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(px) = &mut self.options.form.proxy else { return };
        section(ui, "Proxy");
        ui.radio_value(&mut px.mode, ProxyMode::System, "Use the computer's proxy settings");
        caption(ui, p, if cfg!(windows) {
            "As Windows is set, a proxy script (PAC) it names included. A script it is to find by itself (“Automatically detect settings”) isn't followed: enter the proxy below."
        } else if cfg!(target_os = "macos") {
            "The proxies in System Settings, a proxy script (automatic proxy configuration, PAC) included. “Auto proxy discovery” isn't followed: enter the proxy below."
        } else {
            "The http_proxy, https_proxy and no_proxy variables. The desktop's own proxy settings and proxy scripts (PAC) aren't followed: enter the proxy below."
        });
        ui.radio_value(&mut px.mode, ProxyMode::None, "No proxy");
        caption(ui, p, "Connect to every server directly.");
        ui.radio_value(&mut px.mode, ProxyMode::Manual, "Use this proxy:");
        ui.add_enabled_ui(px.mode == ProxyMode::Manual, |ui| {
            ui.indent("proxy", |ui| {
                egui::Grid::new("proxy-grid").num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
                    ui.label("Type");
                    let name = |k: ProxyKind| match k {
                        ProxyKind::Http => "HTTP",
                        ProxyKind::Https => "HTTPS",
                        ProxyKind::Socks5 => "SOCKS5",
                    };
                    egui::ComboBox::from_id_salt("proxy-kind").selected_text(name(px.kind)).show_ui(ui, |ui| {
                        for k in [ProxyKind::Http, ProxyKind::Https, ProxyKind::Socks5] {
                            ui.selectable_value(&mut px.kind, k, name(k));
                        }
                    });
                    ui.end_row();
                    ui.label("Address");
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut px.host).hint_text("proxy.example.com").desired_width(300.0));
                        if r.lost_focus() {
                            px.tidy_host();
                        }
                        ui.label("Port");
                        ui.add(egui::DragValue::new(&mut px.port).range(0..=65535));
                    });
                    ui.end_row();
                    ui.label("User name");
                    ui.add(egui::TextEdit::singleline(&mut px.username).hint_text("if the proxy asks for one").desired_width(300.0));
                    ui.end_row();
                    ui.label("Password");
                    ui.horizontal(|ui| {
                        let hint = if px.password_set { "saved; type to replace it" } else { "if the proxy asks for one" };
                        ui.add(egui::TextEdit::singleline(&mut px.password).password(true).hint_text(hint).desired_width(300.0));
                        if px.password_set && ui.button("Forget it").clicked() {
                            px.password_set = false;
                            px.password.clear();
                        }
                    });
                    ui.end_row();
                    ui.label("Not for");
                    ui.add(egui::TextEdit::multiline(&mut px.bypass).hint_text("*.lan\n192.168.0.0/16").desired_rows(2).desired_width(300.0));
                    ui.end_row();
                    if let Some(only) = &mut px.only {
                        ui.label("Only for");
                        ui.add(egui::TextEdit::multiline(only).hint_text("every site").desired_rows(2).desired_width(300.0));
                        ui.end_row();
                    }
                });
                label(ui, p, "Not for: servers to reach directly, one per line. Only for: the only sites to use the proxy for, with their subdomains; a video goes by its page's site. The password is kept by the service and never shown again.");
                if px.kind != ProxyKind::Socks5 {
                    label(ui, p, "Torrents can only use a SOCKS5 proxy; with this one they connect directly.");
                }
            });
        });
        let Some(list) = &mut self.options.form.sign_ins else { return };
        section(ui, "Site logins");
        let mut forget = None;
        if !list.is_empty() {
            egui::Grid::new("sign-ins").num_columns(4).spacing(Vec2::new(8.0, 6.0)).show(ui, |ui| {
                for (i, s) in list.iter_mut().enumerate() {
                    ui.add_sized(Vec2::new(240.0, 22.0), egui::TextEdit::singleline(&mut s.site).hint_text("https://nas.example.com"));
                    ui.add_sized(Vec2::new(120.0, 22.0), egui::TextEdit::singleline(&mut s.user).hint_text("user name"));
                    let hint = if s.has_saved() { "saved" } else { "password" };
                    ui.add_sized(Vec2::new(130.0, 22.0), egui::TextEdit::singleline(&mut s.password).password(true).hint_text(hint));
                    if ui.button("Forget it").clicked() {
                        forget = Some(i);
                    }
                    ui.end_row();
                }
            });
        }
        if let Some(i) = forget {
            list.remove(i);
        }
        if ui.button("Add a site…").clicked() {
            list.push(Default::default());
        }
        caption(ui, p, "For a server that asks for a user name and password, as a NAS does, and for FTP. Each password goes to that very site only, and one given for https:// never over http://. A sign-in page is something else: start such downloads in the browser.");
        let Some(certs) = self.options.form.certificates.as_mut().filter(|l| !l.is_empty()) else { return };
        section(ui, "Certificates you allowed");
        let mut forget = None;
        for (i, c) in certs.iter().enumerate() {
            ui.horizontal(|ui| {
                let sum = c["sha256"].as_str().unwrap_or_default();
                ui.label(c["host"].as_str().unwrap_or_default());
                ui.label(RichText::new(format!("{}…", sum.get(..16).unwrap_or(sum))).monospace().color(p.text_dim)).on_hover_text(sum);
                if ui.button("Forget it").clicked() {
                    forget = Some(i);
                }
            });
        }
        if let Some(i) = forget {
            certs.remove(i);
        }
        caption(ui, p, "Servers whose certificate nobody vouches for, each allowed with that one certificate from a download's Properties. Forgotten, the server is refused again.");
    }

    /// Options › Torrents: how long to share, and how fast.
    fn torrents_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let f = &mut self.options.form;
        if let Some(AdvValue::Flag(mut on)) = f.more("torrents") {
            if ui.checkbox(&mut on, "Use torrents and magnet links").changed() {
                f.set_more("torrents", AdvValue::Flag(on));
            }
            caption(ui, p, "Off, reIDM's torrent engine doesn't run: it connects to nobody, listens to nobody and shares nothing. Torrents under way pause, and new ones are refused.");
            if !on {
                ui.disable();
            }
        }
        section(ui, "When a torrent is complete");
        let seed_label = |r: f64| if r == 0.0 { "Stop: don't share it".to_string() } else if r < 0.0 { "Share it for as long as reIDM runs".into() } else { format!("Share it until it has sent {r}× its size") };
        egui::ComboBox::from_id_salt("seed").width(330.0).selected_text(seed_label(f.seed)).show_ui(ui, |ui| {
            for r in [0.0, 0.5, 1.0, 2.0, 5.0, -1.0] {
                ui.selectable_value(&mut f.seed, r, seed_label(r));
            }
        });
        caption(ui, p, "Sharing (seeding) what you downloaded with others is how torrents work. Stop or restart it for one torrent from its right-click menu.");
        section(ui, "Upload limit");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut f.up_kb).range(0..=10_000_000).suffix(" KB/s"));
            label(ui, p, if f.up_kb == 0 { "(none)" } else { "" });
        });
        caption(ui, p, "How fast torrents may send. Their download speed follows the speed limit in Downloads.");
        let mut pick_dir = None;
        if let Some(dir) = f.more_text("torrent_dir") {
            section(ui, "Folder for torrents");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(dir).hint_text("with the other downloads").desired_width(400.0));
                if ui.button(tr("Browse…")).clicked() {
                    pick_dir = Some(dir.clone());
                }
                if ui.add_enabled(!dir.is_empty(), egui::Button::new(tr("Default")).small()).on_hover_text("With the other downloads").clicked() {
                    dir.clear();
                }
            });
            caption(ui, p, "New torrents go here instead, into a folder for their type if Folders says so. A folder chosen for one torrent, and rules, still win.");
        }
        let mut pick_watch = None;
        if let Some(dir) = f.watch_dir.as_mut() {
            section(ui, "Watched folder");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(dir).hint_text("none").desired_width(400.0));
                if ui.button(tr("Browse…")).clicked() {
                    pick_watch = Some(dir.clone());
                }
                if ui.add_enabled(!dir.is_empty(), egui::Button::new("None").small()).on_hover_text("Watch no folder").clicked() {
                    dir.clear();
                }
            });
            caption(ui, p, "Each .torrent file put in this folder is added and starts, then renamed to “….torrent.added” so it is added once. Several can be put there at a time.");
        }
        if let Some(pats) = f.leave_out.as_mut() {
            section(ui, "Files to leave out");
            ui.add(egui::TextEdit::multiline(pats).hint_text("*.nfo\nsample*\n*.txt").desired_rows(3).desired_width(400.0));
            caption(ui, p, "One name a line; * stands for any letters. A torrent's files with these names come unticked in Add torrent, and aren't downloaded from feeds, the watched folder or the browser unless ticked later in Properties.");
        }
        if self.prefs.advanced_settings {
            if let Some(list) = f.more_text("torrent_trackers") {
                section(ui, "Extra trackers");
                ui.add(egui::TextEdit::multiline(list).hint_text("udp://tracker.example.org:1337/announce").desired_rows(3).desired_width(400.0));
                caption(ui, p, "One a line, for torrents whose own trackers find nobody. New torrents are announced to them too, and those who run them learn your address; private torrents never are.");
            }
        }
        if let Some(start) = pick_dir {
            self.picker.open(&self.ctx, PickFor::TorrentDir, Ask::Folder { start });
        }
        if let Some(start) = pick_watch {
            self.picker.open(&self.ctx, PickFor::WatchDir, Ask::Folder { start });
        }
        if !self.prefs.advanced_settings {
            label(ui, p, "The listening port and DHT are under Advanced settings.");
        }
    }

    /// Options › Advanced: every other setting, as name | value | unit | default.
    fn advanced_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        label(ui, p, "For fine-tuning. The defaults suit most people, and Default puts one back. Settings that say “requires restart” apply the next time reIDM starts.");
        ui.add_space(6.0);
        let f = &mut self.options.form;
        egui::Grid::new("advanced").num_columns(4).striped(true).spacing(Vec2::new(10.0, 4.0)).show(ui, |ui| {
            for a in ADVANCED {
                let Some(v) = a.get(f) else { continue };
                let on = a.applies(f);
                // A fixed width, so the grid is the same on every screen; the rest of a long
                // name is in the tooltip with the explanation.
                ui.allocate_ui_with_layout(Vec2::new(330.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_width(330.0);
                    ui.add_enabled(on, egui::Label::new(a.label).truncate()).on_hover_text(a.hint);
                });
                let changed = match (v, a.kind) {
                    (AdvValue::Num(mut n), Kind::Num { min, max, .. }) => {
                        let r = ui.add_enabled(on, egui::DragValue::new(&mut n).range(min..=max));
                        r.changed().then_some(AdvValue::Num(n))
                    }
                    (AdvValue::Flag(mut b), _) => {
                        let r = ui.add_enabled(on, egui::Checkbox::without_text(&mut b));
                        r.changed().then_some(AdvValue::Flag(b))
                    }
                    (AdvValue::Text(mut t), Kind::Choice(of)) => {
                        let was = t.clone();
                        let shown = of.iter().find(|(k, _)| *k == t).map_or(t.as_str(), |(_, name)| name).to_string();
                        ui.add_enabled_ui(on, |ui| {
                            egui::ComboBox::from_id_salt(a.key).selected_text(shown).width(150.0).show_ui(ui, |ui| {
                                for (k, name) in of {
                                    ui.selectable_value(&mut t, k.to_string(), *name);
                                }
                            })
                        });
                        (t != was).then_some(AdvValue::Text(t))
                    }
                    (AdvValue::Text(mut t), Kind::Text { hint, .. }) => {
                        let r = ui.add_enabled(on, egui::TextEdit::singleline(&mut t).hint_text(hint).desired_width(140.0));
                        r.changed().then_some(AdvValue::Text(t))
                    }
                    _ => None,
                };
                if let Some(v) = changed {
                    a.set(f, v);
                }
                ui.label(RichText::new(a.unit).color(p.text_dim));
                let default = match a.default() {
                    AdvValue::Text(t) if matches!(a.kind, Kind::Choice(_)) => match a.kind {
                        Kind::Choice(of) => of[0].1.to_string(),
                        _ => t,
                    },
                    AdvValue::Num(n) => n.to_string(),
                    AdvValue::Flag(b) => if b { "on" } else { "off" }.to_string(),
                    AdvValue::Text(t) if t.is_empty() => "none".to_string(),
                    AdvValue::Text(t) => t,
                };
                // Ids by setting rather than by position: rows come and go with the service.
                let reset = ui.push_id(a.key, |ui| ui.add_enabled(on && !a.is_default(f), egui::Button::new(tr("Default")).small()).on_hover_text(format!("Back to {default}")));
                if reset.inner.clicked() {
                    a.set(f, a.default());
                }
                ui.end_row();
            }
        });
        if let Some(name) = f.more_text("video_name") {
            section(ui, "Names of videos");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(name).hint_text("title, id and quality").desired_width(400.0))
                    .on_hover_text("Text, with any of {title}, {artist}, {channel}, {track}, {album}, {date}, {quality}, {site} and {id} in it. For videos you give no name yourself.");
                if ui.add_enabled(!name.is_empty(), egui::Button::new(tr("Default")).small()).on_hover_text("Back to the title, id and quality").clicked() {
                    name.clear();
                }
            });
            match reidm_core::media::name_preview(if name.trim().is_empty() { "{title} [{id}] {quality}" } else { name }) {
                Ok(n) => label(ui, p, &format!("Such as: {n}")),
                Err(e) => {
                    ui.label(RichText::new(e.to_string()).color(p.err).size(12.0));
                }
            }
        }
        section(ui, "This window");
        if self.tray_available == Some(true) {
            ui.add_enabled_ui(self.prefs.tray, |ui| {
                ui.checkbox(&mut self.prefs.minimize_to_tray, "Minimising the window hides it in the notification area too");
                ui.horizontal(|ui| {
                    ui.label("Icon in the notification area");
                    let shown = TrayLook::ALL.iter().find(|(l, _)| *l == self.prefs.tray_look).map_or("In colour", |(_, n)| n);
                    egui::ComboBox::from_id_salt("tray-look").selected_text(shown).width(220.0).show_ui(ui, |ui| {
                        for (l, name) in TrayLook::ALL {
                            ui.selectable_value(&mut self.prefs.tray_look, l, name);
                        }
                    });
                });
            });
        }
        if crate::drawing::WAYS.len() > 1 {
            ui.horizontal(|ui| {
                ui.label("Draw the window with");
                egui::ComboBox::from_id_salt("draw-with").selected_text(self.prefs.draw_with.label()).width(220.0).show_ui(ui, |ui| {
                    for w in crate::drawing::WAYS {
                        ui.selectable_value(&mut self.prefs.draw_with, *w, w.label());
                    }
                });
            });
            caption(ui, p, "From the next start. For a graphics driver that draws reIDM wrong, or slowly. When a way fails, reIDM takes the next by itself.");
        }
        ui.checkbox(&mut self.prefs.notify_failures, "Say so when a download fails, as when one finishes");
        let mut pick_program = false;
        if f.more("run_after").is_some() {
            section(ui, "A program after each download");
            ui.horizontal(|ui| {
                if let Some(t) = f.more_text("run_after") {
                    ui.add(egui::TextEdit::singleline(t).hint_text("none").desired_width(400.0));
                }
                pick_program = ui.button(tr("Browse…")).clicked();
            });
            if let Some(t) = f.more_text("run_after_args") {
                ui.add(egui::TextEdit::multiline(t).hint_text("arguments, one a line; {file} stands for the file").desired_rows(2).desired_width(400.0));
            }
            label(ui, p, "Started for every finished download, a virus scanner for example, with the file as its last argument or where {file} stands. No shell is involved. It may take ten minutes; when it ends with another code than 0, the download says Problem reported and is not extracted by itself, and what the program said is in the log. Choose only a program you trust: it gets files from anywhere, with names their sites chose.");
        }
        section(ui, "Temporary folder");
        let mut pick_temp = None;
        let temp_default = reidm_core::default_data_dir().join("parts").to_string_lossy().into_owned();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut f.temp).hint_text("on the drive each download is for").desired_width(400.0));
            if ui.button(tr("Browse…")).clicked() {
                let start = if f.temp.is_empty() { temp_default.clone() } else { f.temp.clone() };
                pick_temp = Some(start);
            }
            if ui.add_enabled(!f.temp.is_empty(), egui::Button::new(tr("Default")).small()).on_hover_text("Back to the drive each download is for").clicked() {
                f.temp.clear();
            }
        });
        label(ui, p, "Unfinished downloads wait here and move to their folder when complete, so the download folder only ever holds finished files. With none chosen, they wait in reIDM's data folder, or for another drive in a hidden folder there, and are never copied. From a folder chosen here to another drive, the move is a copy.");
        if pick_program {
            self.picker.open(&self.ctx, PickFor::Program, Ask::Any { title: "The program to run after each download" });
        }
        if let Some(start) = pick_temp {
            self.picker.open(&self.ctx, PickFor::TempDir, Ask::Folder { start });
        }
    }
}
