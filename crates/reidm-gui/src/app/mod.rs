//! The reIDM desktop window.
//!
//! Laid out like a classic download-manager window: a menu bar, a toolbar of icon-over-label
//! buttons, a category tree down the left, the download table in the middle, and a status
//! bar. Every feature the window shows is implemented; anything reIDM does not have is left
//! out rather than shown as a dead button.

mod about;
mod add;
mod backup;
mod banners;
mod browser_links;
mod commands;
mod complete;
mod confirm;
mod debrid;
mod existing;
mod feeds;
mod galleries;
mod look;
mod stats;
mod grabber;
#[cfg(test)]
mod headless;
mod headers;
mod intake;
mod integration;
mod lifecycle;
mod menu;
mod models;
mod options_dialog;
mod props;
mod refresh;
mod scheduler;
mod sidebar;
mod state;
mod status_bar;
mod table;
mod toolbar;
mod tools;
mod welcome;
mod when_done;
mod widgets;

use crate::api::{open_external, BatchResult, Client, Pace, Poller, Snapshot};
use crate::icons;
use crate::model::{date_full, date_short, duration_human, eta_human, now_secs, rate_human, since_human, size_human, Category, GrabOptions, Item, Status, View, CATEGORIES};
use crate::options::OptionsForm;
use crate::prefs::{Prefs, Sound, ThemeChoice, TrayLook};
use crate::theme::{self, Palette};
use crate::view::{SortKey, ViewModel};
use crate::worker::{Reply, Worker};
use egui::{Align, Layout, RichText, Vec2};
use egui_extras::{Column, TableBuilder};
use std::collections::{HashMap, HashSet};
use crate::i18n::tr;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use crate::picker::{Ask, Picker};
use state::*;
use widgets::{later_buttons, accessible, folder_row, list_height, room_line, label, segment_map, window};

/// A reply from the command thread: what to do in the window with a command's result.
fn reply(f: impl FnOnce(&mut App) + Send + 'static) -> Option<Reply<App>> {
    Some(Box::new(f))
}

/// A confirmation the window is waiting for before doing something that can't be undone.
enum Confirm {
    /// Remove these from the list, and maybe delete their files.
    Remove(Vec<u64>),
    /// Start these again from the first byte.
    Restart(Vec<u64>),
    /// Remove every finished download from the list.
    ClearCompleted(Vec<u64>),
    /// The window is closing for the first time: say that downloads carry on, in the tray or
    /// without the window.
    Close { tray: bool },
    /// Quit everything while this many downloads are running (or none, to say what starts it again).
    Quit(usize),
    /// Forget the statistics, which a data quota counts by.
    ClearStatistics,
}

struct Toast {
    text: String,
    until: Instant,
    /// News that nobody asked for: its time runs only while somebody can see it.
    waits: bool,
}

pub struct App {
    poller: Poller,
    /// Quick commands, one at a time, off the window's thread.
    cmd: Worker<App>,
    /// For calls that take long enough to need a thread of their own.
    client: Client,
    snap: Snapshot,
    /// The visible rows and the counts, rebuilt only when the list or the view changes.
    vm: ViewModel,
    view: View,
    selected: HashSet<u64>,
    /// The row last clicked: what Properties, Open and Enter act on.
    focus: Option<u64>,
    /// A row the list should scroll to, once (after moving with the keyboard).
    scroll_to: Option<u64>,
    /// A row whose menu the keyboard asked for: it opens where the row is drawn.
    menu_for: Option<u64>,
    anchor: Option<u64>,
    search: String,
    sort: SortKey,
    desc: bool,
    prefs: Prefs,
    applied_theme: Option<(bool, Option<[u8; 3]>)>,
    toast: Option<Toast>,
    /// Something new in the window asks for the user: see [`App::ask_for_attention`].
    attention: bool,

    // dialogs
    add: AddState,
    batch: BatchState,
    options: options_dialog::OptionsDialog,
    confirm: Option<Confirm>,
    /// *Remove*'s "Delete for good, not to the Trash", while the dialog is open.
    delete_for_good: bool,
    /// The box in the question about quitting: *Not until I open it*.
    until_opened: bool,
    about: bool,
    refresh: Option<RefreshState>,
    sched: SchedEdit,
    limiter: LimiterEdit,
    props: Option<PropsState>,
    headers: Option<headers::HeadersState>,
    show_integration: bool,

    ctx: egui::Context,
    // "Download complete" windows, oldest first, and what each download was last seen doing.
    completed: Vec<u64>,
    watch: crate::notify::Watch,
    backup: backup::BackupState,
    /// Whether finished files are still there.
    files: crate::presence::Files,
    /// Ticked in their Properties to open when they finish.
    open_when_done: HashSet<u64>,
    /// Notifications on their way, with what to show instead if they can't be.
    notifying: Vec<(crate::notify::Message, Receiver<Result<(), String>>)>,
    /// The snapshot `note_completions` last looked at.
    noted_rev: u64,

    // the tray
    tray: Option<crate::tray::Tray>,
    /// Looking for somewhere to show a tray icon; then whether there is.
    tray_probe: Option<Receiver<bool>>,
    tray_available: Option<bool>,
    /// The icon couldn't be made: don't try every frame.
    tray_failed: bool,
    /// Hidden in the tray.
    hidden: bool,
    /// The window can't be hidden: Wayland has no way to, and ignores being asked.
    stays_put: bool,
    was_minimized: bool,
    /// Windows: frames until the window, shown again, is asked to come to the front.
    #[cfg_attr(not(windows), allow(dead_code))]
    forward: u8,
    /// The window as Windows or macOS knows it, to hide it and bring it up by their own calls.
    front: Option<crate::front::Front>,
    /// Until what the window is drawn with has proved to work.
    drawing: crate::drawing::Trial,
    /// The window's button in the taskbar or dock, which shows the progress as well.
    taskbar: Option<crate::taskbar::Taskbar>,
    /// The title last given to the window.
    title: String,
    /// Whether the desktop is dark, asked for on Linux, where the window system doesn't say.
    desktop_dark: Option<bool>,
    desktop_dark_rx: Option<Receiver<Option<bool>>>,
    was_focused: bool,
    /// A text field had the keyboard at the end of the last frame: egui takes it away on Esc
    /// before anything here can ask.
    typing: bool,
    /// Closing for real, not into the tray.
    quitting: bool,
    /// The *When done* countdown the user cancelled, and the one last brought to the front
    /// (by when each ends).
    countdown_cancelled: Option<u64>,
    countdown_seen: Option<u64>,

    /// How much room there is in the folders the dialogs save to.
    rooms: crate::room::Rooms,
    /// The file or folder picker open, if any.
    picker: Picker<PickFor>,

    /// The clipboard, and files copied to it for as long as they may be pasted.
    clip: Option<crate::clip::Clip<App>>,

    // watching the clipboard
    clip_on: bool,
    clip_priming: bool,
    clip_seen: crate::dropped::ClipboardSeen,
    /// Copied links waiting for *Download this link?*, oldest first.
    clip_offers: std::collections::VecDeque<String>,
    /// Questions about files of the same name that were just answered, until the list shows it;
    /// whether the answer is for all of them; and how many were open last.
    there_answered: HashSet<u64>,
    there_all: bool,
    there_seen: usize,
    /// What dropping rows in the list last asked of the service.
    #[cfg(test)]
    moved_beside: Option<(Vec<u64>, u64, bool)>,

    /// Links and files another program asked reIDM to open, waiting for their dialog.
    outside: std::collections::VecDeque<crate::opened::Opened>,
    /// The service's `show` counter when that was last looked for.
    outside_seen: Option<u64>,

    // updates
    update: Option<UpdateOffer>,
    update_rx: Option<Receiver<Result<Option<reidm_core::update::Release>, String>>>,
    /// The "Categories > All Downloads" node is collapsible; start open.
    cats_open: bool,
    downloads_open: bool,
    /// An update check is kicked off once, a moment after startup.
    checked_on_start: bool,

    // site grabber
    show_grabber: bool,
    playlist: crate::playlist::PlaylistWindow,
    torrent: crate::torrent::TorrentWindow,
    grab: GrabState,
    /// *Links from the browser*: lists of links waiting to be picked from.
    links: browser_links::BrowserLinks,
    /// *Add AI model…*.
    models: models::ModelsWindow,
    feeds: feeds::FeedsWindow,
    gallery: galleries::GalleryWindow,
    debrid: debrid::DebridWindow,
    stats: stats::StatsWindow,
    show_columns: bool,
    show_look: bool,
    /// Each running download's speed, a sample a second, for its graph in Properties.
    speed_hist: HashMap<u64, std::collections::VecDeque<f32>>,
    speed_sampled: Option<std::time::Instant>,
    /// The remote control password being typed in Help › Browser integration.
    remote_password: String,
}

/// Is this window a Wayland one? Asked of the window rather than of the environment: under
/// XWayland, or with a Wayland session it couldn't join, it is an X11 one.
fn on_wayland(_cc: &eframe::CreationContext<'_>) -> bool {
    #[cfg(target_os = "linux")]
    {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        return _cc.display_handle().is_ok_and(|h| matches!(h.as_raw(), RawDisplayHandle::Wayland(_)));
    }
    #[allow(unreachable_code)]
    false
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, force_dark: bool, opened: Vec<String>, drawn: crate::drawing::Drawn) -> Self {
        let mut prefs = Prefs::load();
        if force_dark {
            prefs.set_theme(ThemeChoice::Dark);
        }
        prefs.dark = prefs.theme() == ThemeChoice::Dark || prefs.dark && prefs.theme() == ThemeChoice::System;
        theme::apply(&cc.egui_ctx, prefs.dark, prefs.accent);
        // The language chosen, else the system's.
        crate::i18n::set(prefs.language.as_deref().or(crate::i18n::system_language()).unwrap_or("en"));
        let mut app = Self::with(&cc.egui_ctx, prefs, Poller::start(Some(cc.egui_ctx.clone())));
        app.stays_put = on_wayland(cc);
        app.front = crate::front::Front::of(cc);
        app.taskbar = crate::taskbar::Taskbar::of(cc);
        app.asked_to_open(opened);
        app.drawing = drawn.trial;
        if let Some(word) = drawn.word {
            app.news(word);
        }
        app.tray_probe = Some(crate::tray::probe(&cc.egui_ctx));
        app
    }

    /// The window's state over any source of snapshots: without a tray icon, and touching nothing
    /// of the desktop's by itself, so that the tests can run the whole window.
    fn with(ctx: &egui::Context, prefs: Prefs, poller: Poller) -> Self {
        let cmd = {
            let (ctx, poke) = (ctx.clone(), poller.poke.clone());
            Worker::start(poller.client.clone(), move || {
                // Show the command's effect now rather than at the next poll.
                let _ = poke.send(());
                ctx.request_repaint();
            })
        };
        Self {
            client: poller.client.clone(),
            poller,
            cmd,
            snap: Snapshot::default(),
            vm: ViewModel::default(),
            view: View::Category(Category::All),
            selected: HashSet::new(),
            focus: None,
            scroll_to: None,
            menu_for: None,
            anchor: None,
            search: String::new(),
            sort: SortKey::Name,
            desc: false,
            prefs,
            applied_theme: None,
            toast: None,
            attention: false,
            add: AddState::default(),
            batch: BatchState::default(),
            options: Default::default(),
            confirm: None,
            about: false,
            refresh: None,
            sched: SchedEdit::default(),
            limiter: LimiterEdit::default(),
            props: None,
            headers: None,
            show_integration: false,
            ctx: ctx.clone(),
            completed: Vec::new(),
            watch: Default::default(),
            backup: Default::default(),
            files: crate::presence::Files::start(ctx.clone()),
            open_when_done: HashSet::new(),
            notifying: Vec::new(),
            noted_rev: 0,
            tray: None,
            tray_probe: None,
            tray_available: None,
            tray_failed: false,
            hidden: false,
            stays_put: false,
            was_minimized: false,
            forward: 0,
            front: None,
            drawing: Default::default(),
            taskbar: None,
            title: "reIDM".into(),
            desktop_dark: None,
            desktop_dark_rx: None,
            was_focused: false,
            typing: false,
            quitting: false,
            countdown_cancelled: None,
            countdown_seen: None,
            rooms: Default::default(),
            picker: Picker::default(),
            clip: None,
            clip_on: false,
            clip_priming: false,
            clip_seen: Default::default(),
            clip_offers: Default::default(),
            there_answered: Default::default(),
            there_all: false,
            there_seen: 0,
            #[cfg(test)]
            moved_beside: None,
            outside: Default::default(),
            outside_seen: None,
            update: None,
            update_rx: None,
            cats_open: true,
            downloads_open: true,
            checked_on_start: false,
            show_grabber: false,
            playlist: Default::default(),
            torrent: Default::default(),
            delete_for_good: false,
            until_opened: false,
            grab: GrabState::default(),
            links: Default::default(),
            models: Default::default(),
            feeds: Default::default(),
            gallery: Default::default(),
            debrid: Default::default(),
            stats: Default::default(),
            show_columns: false,
            show_look: false,
            speed_hist: HashMap::new(),
            speed_sampled: None,
            remote_password: String::new(),
        }
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), until: Instant::now() + Duration::from_secs(5), waits: false });
    }

    /// A message about something that happened by itself. It stays until the window is looked at.
    fn news(&mut self, text: String) {
        let text = match self.toast.take().filter(|t| t.waits) {
            Some(t) if t.text.lines().count() < 6 => format!("{}\n{text}", t.text),
            _ => text,
        };
        self.toast = Some(Toast { text, until: Instant::now() + Duration::from_secs(10), waits: true });
        self.attention = true;
    }

    /// Something in the window asks for the user, who is in another one: its button in the taskbar
    /// flashes, or its icon in the dock jumps. Never by taking the keyboard from what they type.
    fn ask_for_attention(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.attention) && !Self::focused(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
    }

    fn focused(ctx: &egui::Context) -> bool {
        ctx.input(|i| i.viewport().focused.unwrap_or(true))
    }

    /// Waiting for an answer that arrives on a channel the window has to look at.
    fn waiting(&self) -> bool {
        self.update_rx.is_some()
            || self.grab.rx.is_some()
            || self.refresh.as_ref().is_some_and(|r| r.busy.is_some() || r.capturing)
            || self.props.is_some()
            || self.playlist.busy()
            || self.torrent.busy()
    }

    fn item(&self, id: u64) -> Option<&Item> {
        self.snap.item(id)
    }

    // ── selection ────────────────────────────────────────────────────────

    fn select_only(&mut self, id: u64) {
        self.selected.clear();
        self.selected.insert(id);
        self.anchor = Some(id);
        self.focus = Some(id);
    }

    fn toggle_select(&mut self, id: u64) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
            self.anchor = Some(id);
            self.focus = Some(id);
        }
    }

    fn select_range(&mut self, id: u64) {
        let Some(a) = self.anchor else { return self.select_only(id) };
        let ordered: Vec<u64> = self.vm.ids(&self.snap).collect();
        let (Some(i), Some(j)) = (ordered.iter().position(|x| *x == a), ordered.iter().position(|x| *x == id)) else {
            return self.select_only(id);
        };
        let (lo, hi) = if i <= j { (i, j) } else { (j, i) };
        self.selected = ordered[lo..=hi].iter().copied().collect();
        self.focus = Some(id);
    }

    /// The selected downloads, in list order.
    fn selected_items(&self) -> Vec<&Item> {
        let mut v: Vec<&Item> = self.selected.iter().filter_map(|id| self.item(*id)).collect();
        v.sort_by_key(|i| i.id);
        v
    }

    fn selected_ids(&self) -> Vec<u64> {
        self.selected_items().iter().map(|i| i.id).collect()
    }

    /// Esc closes the dialog on top; says whether there was one. The confirmation and the
    /// countdown handle their own. The windows opened from others come first.
    fn escape(&mut self) -> bool {
        if self.confirm.is_some() || self.snap.service.when_done.is_some_and(|w| w.fires_at.is_some_and(|at| self.countdown_cancelled != Some(at))) {
            return true;
        }
        if self.refresh.as_ref().is_some_and(|r| !r.capturing) {
            self.refresh = None;
        } else if self.debrid.open {
            self.debrid.open = false;
        } else if self.stats.open {
            self.stats.open = false;
        } else if self.feeds.open {
            self.feeds.open = false;
        } else if self.gallery.open {
            self.gallery.open = false;
        } else if self.models.open {
            self.models.open = false;
        } else if self.show_columns {
            self.show_columns = false;
        } else if self.show_look {
            self.show_look = false;
        } else if self.batch.open {
            self.batch.open = false;
        } else if self.sched.open {
            self.sched.open = false;
        } else if self.limiter.open {
            self.limiter.open = false;
        } else if self.options.open {
            self.cancel_options();
        } else if self.add.open {
            self.add.open = false;
        } else if self.headers.is_some() {
            self.headers = None;
        } else if self.props.is_some() {
            self.props = None;
        } else if self.show_integration {
            self.show_integration = false;
        } else if self.about {
            self.about = false;
        } else if self.show_grabber {
            self.show_grabber = false;
        } else if self.torrent.open {
            self.torrent.open = false;
        } else if self.playlist.open {
            self.playlist.open = false;
        } else if !self.prefs.welcomed {
            self.prefs.welcomed = true;
            self.prefs.save();
        } else {
            return self.clip_offers.pop_front().is_some();
        }
        true
    }

    /// Cmd+W on a Mac: the dialog in front closes; with none open, the window does — into the
    /// menu bar when reIDM's icon is there, as the close button does.
    #[cfg(target_os = "macos")]
    fn close_command(&mut self, ctx: &egui::Context) {
        if !self.escape() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Move the focus through the list, selecting as it goes (Shift extends the selection).
    fn navigate(&mut self, nav: crate::view::Nav, extend: bool) {
        let ids: Vec<u64> = self.vm.ids(&self.snap).collect();
        let from = self.focus.and_then(|f| ids.iter().position(|x| *x == f));
        let Some(to) = crate::view::step(ids.len(), from, nav) else { return };
        let id = ids[to];
        if extend {
            self.select_range(id);
        } else {
            self.select_only(id);
        }
        self.scroll_to = Some(id);
    }

    /// Keyboard shortcuts for the list. Ignored while a text field has the keyboard.
    ///
    /// Each key is read with the modifiers it was pressed with, not those held when the frame
    /// is drawn: a quick Ctrl+↑ can be over by then.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use crate::view::Nav;
        use egui::Key;
        // Esc first closes an open drop-down, and in Options leaves a text field: taken for the
        // dialog's own, it threw away everything changed there.
        let inside = egui::Popup::is_any_open(ctx) || self.options.open && self.typing;
        if ctx.input(|i| i.key_pressed(Key::Escape)) && !inside {
            self.escape();
        }
        // Cmd+W, as every Mac app has it, even while typing in a dialog.
        #[cfg(target_os = "macos")]
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::W)) {
            self.close_command(ctx);
        }
        // A question on screen has the keys to itself: Enter there answers it, and opened the
        // finished file under it as well.
        if ctx.egui_wants_keyboard_input() || self.confirm.is_some() {
            return;
        }
        // Nor does the list take the arrows and Enter from its own menu.
        if table::menu_is_open(ctx) {
            return;
        }
        let (keys, copy, paste) = ctx.input(|i| {
            let keys: Vec<(Key, egui::Modifiers)> = i.events.iter().filter_map(|e| if let egui::Event::Key { key, pressed: true, modifiers, .. } = e { Some((*key, *modifiers)) } else { None }).collect();
            (keys, i.events.contains(&egui::Event::Copy), i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))))
        });
        // Text marked in a dialog is what a copy means there; egui does that one itself.
        if copy && !ctx.with_plugin(|marked: &mut egui::text_selection::LabelSelectionState| marked.has_selection()).unwrap_or(false) {
            self.copy_selected(ctx);
        }
        for (key, m) in keys {
            let plain = !m.command && !m.alt;
            let nav = match key {
                Key::ArrowUp => Some(Nav::Up),
                Key::ArrowDown => Some(Nav::Down),
                Key::PageUp => Some(Nav::PageUp),
                Key::PageDown => Some(Nav::PageDown),
                Key::Home => Some(Nav::Home),
                Key::End => Some(Nav::End),
                _ => None,
            };
            match (key, nav) {
                (Key::ArrowUp | Key::ArrowDown, _) if m.command => {
                    if self.vm.counts.ordered {
                        self.move_selected(if key == Key::ArrowUp { crate::queue::To::Up } else { crate::queue::To::Down });
                    }
                }
                (_, Some(n)) if plain => {
                    // The arrows mean the list here, not egui's moving the focus between widgets.
                    ctx.memory_mut(|mem| {
                        if let Some(f) = mem.focused() {
                            mem.surrender_focus(f);
                        }
                    });
                    self.navigate(n, m.shift);
                }
                (Key::Space, _) if plain && ctx.memory(|mem| mem.focused().is_none()) => {
                    if let Some(id) = self.focus {
                        self.toggle_select(id);
                    }
                }
                (Key::F2, _) => self.props_of_focus(),
                (Key::Enter, _) if m.alt => self.props_of_focus(),
                (Key::Enter, _) => {
                    if let Some(id) = self.focus.filter(|id| self.selected.contains(id)) {
                        if self.item(id).is_some_and(|i| i.status == Status::Done) {
                            self.open_id(id, false);
                        } else {
                            self.open_props(id);
                        }
                    }
                }
                // Backspace is the key marked "delete" on a Mac.
                (Key::Delete, _) if !self.selected.is_empty() => self.ask_remove(),
                (Key::Backspace, _) if cfg!(target_os = "macos") && !self.selected.is_empty() => self.ask_remove(),
                (Key::Menu, _) | (Key::F10, _) if key == Key::Menu || m.shift => {
                    if let Some(id) = self.focus.filter(|id| self.selected.contains(id)) {
                        (self.scroll_to, self.menu_for) = (Some(id), Some(id));
                    }
                }
                (Key::F, _) if m.command => ctx.memory_mut(|mem| mem.request_focus(toolbar::search_field())),
                (Key::A, _) if m.command => self.selected = self.vm.ids(&self.snap).collect(),
                (Key::N, _) if m.command => self.open_add(),
                (Key::Insert, _) => self.open_add(),
                _ => {}
            }
        }
        if paste && !self.add.open {
            self.open_add();
        }
    }

    fn props_of_focus(&mut self) {
        if let Some(id) = self.focus.filter(|id| self.selected.contains(id)) {
            self.open_props(id);
        }
    }
}

impl App {
    /// Which theme *Like the system* comes to. The window system says on Windows and macOS; on
    /// Linux the desktop is asked, at the start and whenever the window comes to the front.
    fn follow_theme(&mut self, ctx: &egui::Context) {
        if let Some(Ok(d)) = self.desktop_dark_rx.as_ref().map(|rx| rx.try_recv()) {
            self.desktop_dark = d;
            self.desktop_dark_rx = None;
        }
        #[cfg(target_os = "linux")]
        {
            let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
            if focused && !self.was_focused && self.desktop_dark_rx.is_none() && self.prefs.theme() == ThemeChoice::System {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::tray::desktop_is_dark());
                    ctx.request_repaint();
                });
                self.desktop_dark_rx = Some(rx);
            }
            self.was_focused = focused;
        }
        match self.prefs.theme() {
            ThemeChoice::Dark => self.prefs.dark = true,
            ThemeChoice::Light => self.prefs.dark = false,
            ThemeChoice::System => {
                // Until something answers, as it was the last time.
                if let Some(dark) = self.desktop_dark.or(ctx.system_theme().map(|t| t == egui::Theme::Dark)) {
                    self.prefs.dark = dark;
                }
            }
        }
    }

    /// The choice of theme, as radio buttons, for the View menu and Options.
    fn theme_choice(&mut self, ui: &mut egui::Ui) -> bool {
        let mut picked = false;
        for t in ThemeChoice::ALL {
            if ui.radio(self.prefs.theme() == t, t.label()).clicked() {
                self.prefs.set_theme(t);
                self.was_focused = false;
                picked = true;
            }
        }
        picked
    }

    /// The choice of language, for the View menu and Options; kept at once.
    fn language_choice(&mut self, ui: &mut egui::Ui) -> bool {
        use crate::i18n::{set, system_language, LANGUAGES};
        let mut pick: Option<Option<String>> = None;
        let sys = system_language().and_then(|c| LANGUAGES.iter().find(|(l, _)| *l == c)).map_or("English", |(_, n)| *n);
        if ui.radio(self.prefs.language.is_none(), format!("{} ({sys})", tr("System language"))).clicked() {
            pick = Some(None);
        }
        ui.separator();
        for (code, name) in LANGUAGES {
            if ui.radio(self.prefs.language.as_deref() == Some(code), name).clicked() {
                pick = Some(Some(code.to_string()));
            }
        }
        let Some(choice) = pick else { return false };
        set(choice.as_deref().or(system_language()).unwrap_or("en"));
        self.prefs.language = choice;
        // Its menu is made once, in the language of that moment: made again, in this one.
        self.tray = None;
        self.prefs.save();
        true
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.run_logic(ctx);
    }

    /// Here, since Cmd+Q on a Mac ends the program without going back to `main`.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.drawing.end();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.refresh_props();
        self.follow_theme(&ctx);
        if self.applied_theme != Some((self.prefs.dark, self.prefs.accent)) {
            theme::apply(&ctx, self.prefs.dark, self.prefs.accent);
            if self.applied_theme.is_some() {
                self.prefs.save();
            }
            self.applied_theme = Some((self.prefs.dark, self.prefs.accent));
        }
        let p = theme::palette_with(self.prefs.dark, self.prefs.accent);
        self.sample_speeds();
        self.shortcuts(&ctx);

        // Panel order matters: outermost first, central panel last.
        if !self.snap.service.warnings.is_empty() || self.snap.service.hold.is_some() {
            self.warnings_banner(ui, &p);
        }
        if self.update.as_ref().is_some_and(|u| !u.version.is_empty() && !u.dismissed) {
            self.update_banner(ui, &p);
        }
        self.menu_bar(ui, &p);
        self.toolbar(ui, &p);
        self.status_bar(ui, &p);
        if self.prefs.sidebar {
            self.sidebar(ui, &p);
        }
        self.table(ui, &p);

        self.add_dialog(&ctx, &p);
        self.batch_dialog(&ctx, &p);
        self.options_dialog(&ctx, &p);
        if let Some(msg) = self.playlist.show(&ctx, &self.client, &p) {
            self.toast(msg);
        }
        let room = if self.torrent.open { self.room_in(&ctx, None) } else { None };
        if let Some(msg) = self.torrent.show(&ctx, &self.client, &p, room) {
            self.toast(msg);
        }
        self.about_dialog(&ctx, &p);
        self.confirm_dialog(&ctx, &p);
        self.backup_window(&ctx, &p);
        self.grabber_window(&ctx, &p);
        self.browser_links_window(&ctx, &p);
        self.models_window(&ctx, &p);
        self.feeds_window(&ctx, &p);
        self.gallery_window(&ctx, &p);
        self.debrid_window(&ctx, &p);
        self.stats_window(&ctx, &p);
        self.columns_window(&ctx, &p);
        self.look_window(&ctx, &p);
        self.mini_window(&ctx, &p);
        self.props_window(&ctx, &p);
        self.headers_window(&ctx, &p);
        self.refresh_window(&ctx, &p);
        self.scheduler_window(&ctx, &p);
        self.limiter_window(&ctx, &p);
        self.integration_window(&ctx, &p);
        self.complete_window(&ctx, &p);
        self.existing_window(&ctx, &p);
        self.countdown_window(&ctx, &p);
        self.welcome_window(&ctx, &p);
        self.clipboard_prompt(&ctx, &p);
        self.drops(&ctx, &p);
        self.typing = ctx.text_edit_focused();

        // Draw again only when something will have changed. A new snapshot and a command's
        // answer each ask for a frame themselves; what is left is time passing.
        let mut next = Duration::from_secs(30); // "Last Try" says "2 min ago"
        if let Some(t) = &mut self.toast {
            if t.waits && !Self::focused(&ctx) {
                t.until = Instant::now() + Duration::from_secs(10);
            }
            let left = t.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.toast = None;
            } else {
                egui::Area::new(egui::Id::unique("toast"))
                    .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -48.0))
                    .order(egui::Order::Tooltip)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_max_width(640.0);
                            ui.label(RichText::new(&t.text).color(p.text));
                        });
                    });
                next = next.min(left);
            }
        }
        if self.waiting() {
            // An answer arriving on a channel of our own doesn't wake the window.
            next = next.min(Duration::from_millis(250));
        }
        ctx.request_repaint_after(next);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::palette_for(self.prefs.dark).bg.to_normalized_gamma_f32()
    }
}
