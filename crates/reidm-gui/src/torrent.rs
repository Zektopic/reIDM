//! *Tasks › Add torrent…*: a magnet link, a `.torrent` address or `.torrent` files, and the
//! files in each to download. Several `.torrent` files (chosen together, or dropped on the
//! window) are offered one after another.

use crate::api::Client;
use crate::i18n::tr;
use crate::model::size_human;
use crate::theme::Palette;
use egui::{RichText, Vec2};
use reidm_core::TorrentInfo;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct TorrentWindow {
    pub open: bool,
    /// A magnet link or a `.torrent` address.
    url: String,
    /// A `.torrent` file chosen from disk: its name, and its bytes base64.
    file: Option<(String, String)>,
    inspecting: Option<Receiver<Result<TorrentInfo, String>>>,
    info: Option<TorrentInfo>,
    picked: Vec<bool>,
    ticks: crate::ticks::Ticks,
    /// How many files the settings' patterns left unticked.
    left_out: usize,
    /// Peers to try first, `address:port`, separated by spaces or commas.
    peers: String,
    /// The `.torrent` files still to come after this one, and how many there were in all.
    pending: std::collections::VecDeque<std::path::PathBuf>,
    batch: usize,
    added: usize,
    error: Option<String>,
    sending: Option<Receiver<Result<(), String>>>,
    picker: crate::picker::Picker<()>,
    /// Opened by another program or a web page: from when its buttons work.
    pub works_from: Option<Instant>,
}

/// Do a dialog's buttons work yet, when they do from `from`?
pub fn works(ui: &egui::Ui, from: Option<Instant>) -> bool {
    let left = from.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
    if !left.is_zero() {
        ui.request_repaint_after(left);
    }
    left.is_zero()
}

impl TorrentWindow {
    /// Waiting on the service, so the window must keep drawing to notice the answer.
    pub fn busy(&self) -> bool {
        self.inspecting.is_some() || self.sending.is_some() || self.picker.busy()
    }
}

impl TorrentWindow {
    pub fn open_with(&mut self, url: Option<String>) {
        *self = TorrentWindow { open: true, url: url.unwrap_or_default(), ..Default::default() };
    }

    /// The clipboard's magnet link, which arrives after the window has opened: into the empty box.
    pub fn offer(&mut self, link: &str) {
        if self.open && self.url.is_empty() && self.batch == 0 {
            self.url = link.to_string();
        }
    }

    /// Draw the window. Returns a message for the status bar once the torrent is added.
    /// `room`: bytes free in the download folder, and how many of them reIDM leaves.
    pub fn show(&mut self, ctx: &egui::Context, api: &Client, p: &Palette, room: Option<(u64, u64)>) -> Option<String> {
        if !self.open {
            return None;
        }
        if let Some(rx) = &self.inspecting {
            if let Ok(r) = rx.try_recv() {
                self.inspecting = None;
                match r {
                    Ok(i) => {
                        // The service unticks the files Options › Torrents leaves out.
                        self.picked = i.files.iter().map(|f| f.selected).collect();
                        self.ticks = Default::default();
                        self.left_out = self.picked.iter().filter(|p| !**p).count();
                        self.info = Some(i);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if let Some(((), paths)) = self.picker.poll_all() {
            self.use_files(paths, api);
        }
        let mut done = None;
        if let Some(rx) = &self.sending {
            if let Ok(r) = rx.try_recv() {
                self.sending = None;
                match r {
                    Ok(()) => {
                        self.added += 1;
                        let name = self.info.as_ref().map(|i| i.name.clone()).unwrap_or_else(|| "The torrent".into());
                        if !self.next_file(api) {
                            self.open = false;
                            done = Some(if self.added > 1 { format!("{} torrents added to reIDM", self.added) } else { format!("{name} added to reIDM") });
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }

        let mut open = true;
        let mut send: Option<bool> = None;
        let mut skip = false;
        egui::Window::new("Add torrent").open(&mut open).collapsible(false).resizable(true).default_size(Vec2::new(720.0, 480.0)).show(ctx, |ui| {
            let idle = works(ui, self.works_from) && self.sending.is_none();
            if self.batch > 1 {
                ui.horizontal(|ui| {
                    let at = self.batch - self.pending.len();
                    ui.label(RichText::new(format!("Torrent {at} of {}", self.batch)).color(p.text_dim));
                    if !self.pending.is_empty() && ui.add_enabled(self.sending.is_none(), egui::Button::new("Skip this one")).clicked() {
                        skip = true;
                    }
                });
            }
            ui.horizontal(|ui| {
                let hint = "magnet:?xt=urn:btih:…, an info hash, or the address of a .torrent file";
                match &self.file {
                    Some((name, _)) => {
                        ui.label(RichText::new(format!("File: {name}")).strong());
                        if ui.button("Use a link instead").clicked() {
                            self.file = None;
                            self.info = None;
                        }
                    }
                    None => {
                        if ui.add(egui::TextEdit::singleline(&mut self.url).hint_text(hint).desired_width(480.0)).changed() {
                            // The files listed, and the ticks on them, are another torrent's.
                            self.info = None;
                            self.inspecting = None;
                        }
                        if ui.button("Browse .torrent…").on_hover_text("Choose one or several").clicked() {
                            self.picker.open(ctx, (), crate::picker::Ask::OpenMany { title: "Add torrents", filter: ("Torrent", &["torrent"]) });
                        }
                    }
                }
                let can = self.inspecting.is_none() && (self.file.is_some() || !self.url.trim().is_empty());
                if ui.add_enabled(can, egui::Button::new("Show files")).clicked() {
                    self.start_inspect(api);
                }
            });
            if self.inspecting.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if self.file.is_none() && (self.url.trim_start().starts_with("magnet:") || reidm_core::torrent::magnet_of_hash(&self.url).is_some()) {
                        "Asking peers for the torrent's contents… (for a magnet link this can take a minute)"
                    } else {
                        "Reading the torrent…"
                    });
                });
            }
            if let Some(e) = &self.error {
                ui.label(RichText::new(e).color(p.err));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Peers to try first").color(p.text_dim));
                ui.add(egui::TextEdit::singleline(&mut self.peers).hint_text("optional: 192.168.1.20:6881, …").desired_width(320.0))
                    .on_hover_text("Computers known to share this torrent — one on your network, say — as address:port. Others are still found as usual.");
            });
            let Some(info) = &self.info else {
                ui.add_space(6.0);
                ui.label(RichText::new("Or add it straight away — reIDM downloads every file, but those Options › Torrents leaves out.").color(p.text_dim).size(12.0));
                ui.horizontal(|ui| {
                    let can = self.file.is_some() || !self.url.trim().is_empty();
                    if ui.add_enabled(can && idle, egui::Button::new(tr("Download all"))).clicked() {
                        send = Some(false);
                    }
                });
                return;
            };
            ui.add_space(4.0);
            let chosen: u64 = info.files.iter().zip(&self.picked).filter(|(_, on)| **on).map(|(f, _)| f.size).sum();
            ui.horizontal(|ui| {
                ui.label(RichText::new(&info.name).strong().size(15.0));
                ui.label(RichText::new(format!("{} file{} · {} of {} selected", info.files.len(), if info.files.len() == 1 { "" } else { "s" }, size_human(chosen), size_human(info.size))).color(p.text_dim));
            });
            let shown = self.ticks.shown(info.files.len(), |i| (&info.files[i].path, Some(info.files[i].size)));
            ui.horizontal(|ui| {
                if let Some(change) = self.ticks.bar(ui) {
                    shown.iter().for_each(|&i| self.picked[i] = change(self.picked[i]));
                }
                if self.left_out > 0 {
                    ui.label(RichText::new(format!("{} unticked by the names Options › Torrents leaves out", self.left_out)).color(p.text_dim).size(12.0));
                }
            });
            ui.separator();
            // Only the files in view are laid out: a torrent can hold tens of thousands.
            egui::ScrollArea::vertical().max_height((ui.available_height() - 50.0).max(120.0)).auto_shrink([false, false]).show_rows(ui, 22.0, shown.len(), |ui, range| {
                egui::Grid::new("torrent-pick").num_columns(2).striped(true).spacing(Vec2::new(10.0, 4.0)).min_row_height(18.0).show(ui, |ui| {
                    for &i in &shown[range] {
                        let f = &info.files[i];
                        self.ticks.tick(ui, &shown, (i, self.picked[i]), &f.path, &f.path, |j, on| self.picked[j] = on);
                        ui.label(RichText::new(size_human(f.size)).color(p.text_dim).size(12.0));
                        ui.end_row();
                    }
                });
            });
            ui.separator();
            ui.horizontal(|ui| {
                let any = self.picked.iter().any(|b| *b);
                if ui.add_enabled(any && idle, egui::Button::new(RichText::new(tr("Download")).strong())).clicked() {
                    send = Some(false);
                }
                if ui.add_enabled(any && idle, egui::Button::new(tr("Download later"))).clicked() {
                    send = Some(true);
                }
                if self.sending.is_some() {
                    ui.spinner();
                }
                if let Some(why) = room.and_then(|(free, keep)| crate::room::too_big(chosen, free, keep)) {
                    ui.label(RichText::new(why).color(p.warn).size(12.0));
                }
            });
        });
        if skip {
            self.next_file(api);
        }
        if let Some(later) = send {
            self.error = None;
            let files = self.info.as_ref().and_then(|_| (!self.picked.iter().all(|b| *b)).then(|| self.picked.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect::<Vec<_>>()));
            let data = self.file.as_ref().map(|(_, d)| d.clone());
            let peers: Vec<String> = self.peers.split([',', ' ', ';']).map(str::trim).filter(|p| !p.is_empty()).map(String::from).collect();
            self.sending = Some(api.add_torrent_async(self.url.trim(), data, files, peers, later));
        }
        if !open {
            self.open = false;
        }
        done
    }

    /// Open on `.torrent` files (dropped on the window): the first is listed, the others follow.
    pub fn open_with_files(&mut self, paths: Vec<std::path::PathBuf>, api: &Client) {
        *self = TorrentWindow { open: true, ..Default::default() };
        self.use_files(paths, api);
    }

    /// Take these `.torrent` files in turn, starting with the first.
    fn use_files(&mut self, paths: Vec<std::path::PathBuf>, api: &Client) {
        self.batch = paths.len();
        self.added = 0;
        self.pending = paths.into();
        self.next_file(api);
    }

    /// On to the next `.torrent` file waiting, if there is one.
    fn next_file(&mut self, api: &Client) -> bool {
        let Some(path) = self.pending.pop_front() else { return false };
        self.info = None;
        self.file = None; // or one that can't be read would add the last one again
        self.picked.clear();
        self.left_out = 0;
        self.use_file(&path, api);
        true
    }

    fn use_file(&mut self, path: &std::path::Path, api: &Client) {
        match std::fs::read(path) {
            Ok(b) => {
                use base64::Engine;
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.file = Some((name, base64::engine::general_purpose::STANDARD.encode(b)));
                self.info = None;
                self.start_inspect(api);
            }
            Err(e) => {
                self.file = None;
                self.info = None;
                self.error = Some(format!("cannot read {}: {e}", path.display()));
            }
        }
    }

    fn start_inspect(&mut self, api: &Client) {
        self.error = None;
        let data = self.file.as_ref().map(|(_, d)| d.clone());
        let url = (!self.url.trim().is_empty() && data.is_none()).then(|| self.url.trim().to_string());
        self.inspecting = Some(api.torrent_inspect_async(url, data));
    }
}
