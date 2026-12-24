//! The window's own preferences. Kept apart from the daemon's settings: they describe this
//! user's window, not the download service, and the service runs fine without them.

use crate::notify::OnFinish;
use serde::{Deserialize, Serialize};
use std::sync::mpsc::Sender;
use std::sync::LazyLock;

fn yes() -> bool {
    true
}

/// A column of the download list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Col {
    Name,
    Size,
    Status,
    TimeLeft,
    Rate,
    LastTry,
    Address,
    Folder,
    Added,
    Finished,
    /// How long a finished download took, and its average speed over that time.
    Taken,
    Average,
}

impl Col {
    /// Every column there is, in the usual order.
    pub const ALL: [Col; 12] =
        [Col::Name, Col::Size, Col::Status, Col::TimeLeft, Col::Rate, Col::LastTry, Col::Address, Col::Folder, Col::Added, Col::Finished, Col::Taken, Col::Average];
    /// The ones a new list shows; the others are there for whoever ticks them.
    pub const USUAL: [Col; 7] = [Col::Name, Col::Size, Col::Status, Col::TimeLeft, Col::Rate, Col::LastTry, Col::Address];

    pub fn title(self) -> &'static str {
        match self {
            Col::Name => crate::i18n::tr("File Name"),
            Col::Size => crate::i18n::tr("Size"),
            Col::Status => crate::i18n::tr("Status"),
            Col::TimeLeft => crate::i18n::tr("Time Left"),
            Col::Rate => crate::i18n::tr("Transfer Rate"),
            Col::LastTry => crate::i18n::tr("Last Try"),
            Col::Address => crate::i18n::tr("Address"),
            Col::Folder => crate::i18n::tr("Saved to"),
            Col::Added => crate::i18n::tr("Added"),
            Col::Finished => crate::i18n::tr("Completed"),
            Col::Taken => crate::i18n::tr("Time taken"),
            Col::Average => crate::i18n::tr("Average speed"),
        }
    }
}

/// How many recent folders are kept.
const RECENT: usize = 8;

fn usual_columns() -> Vec<Col> {
    Col::USUAL.to_vec()
}

/// The columns this version knows: one that a newer version added is passed over, rather than
/// costing the whole file.
fn known_columns<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Col>, D::Error> {
    let names = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(names.into_iter().filter_map(|n| serde_json::from_value(n).ok()).collect())
}

/// A sound for a finished or failed download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Sound {
    #[default]
    Off,
    /// reIDM's own chime.
    Chime,
    /// A sound file of the user's (WAV everywhere; what the system plays elsewhere).
    File(std::path::PathBuf),
}

/// Light or dark, or whichever the system is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => crate::i18n::tr("Like the system"),
            ThemeChoice::Light => crate::i18n::tr("Light"),
            ThemeChoice::Dark => crate::i18n::tr("Dark"),
        }
    }
}

/// reIDM's icon in the notification area: its own, or one plain shape as the system's own icons
/// there are. Which of the two shows depends on the bar's colour, which no desktop tells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayLook {
    #[default]
    Colour,
    White,
    Black,
}

impl TrayLook {
    /// macOS colours a plain icon itself.
    #[cfg(target_os = "macos")]
    pub const ALL: [(TrayLook, &'static str); 2] = [(TrayLook::Colour, "In colour"), (TrayLook::White, "One colour, as the menu bar's")];
    #[cfg(not(target_os = "macos"))]
    pub const ALL: [(TrayLook, &'static str); 3] = [(TrayLook::Colour, "In colour"), (TrayLook::White, "White, for a dark bar"), (TrayLook::Black, "Black, for a light bar")];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    /// The theme on screen: what `theme` comes to at the moment.
    #[serde(default)]
    pub dark: bool,
    /// `None` in a `gui.json` from before 0.31, whose `dark` was the choice.
    #[serde(default)]
    theme: Option<ThemeChoice>,
    /// 0.7's "Show a window when a download completes", read once into `on_finish`.
    #[serde(default = "yes", skip_serializing)]
    notify_complete: bool,
    /// Fill the Add URL dialog with the links on the clipboard.
    #[serde(default = "yes")]
    pub clipboard: bool,
    /// The user has been told, on closing the window once, that downloads carry on in the
    /// background.
    #[serde(default)]
    pub close_explained: bool,
    /// Options shows its *Advanced* tab.
    #[serde(default)]
    pub advanced_settings: bool,
    /// Show an icon in the notification area.
    #[serde(default = "yes")]
    pub tray: bool,
    #[serde(default)]
    pub tray_look: TrayLook,
    /// Ask GitHub for a newer reIDM once each time the window opens.
    #[serde(default = "yes")]
    pub look_for_updates: bool,
    /// After *Quit reIDM*, a download in the browser doesn't start it again: opening it does.
    #[serde(default)]
    pub quit_until_opened: bool,
    /// The user has been told, on quitting, that the browser starts reIDM again.
    #[serde(default)]
    pub quit_explained: bool,
    /// Closing the window hides it in the notification area.
    #[serde(default = "yes")]
    pub close_to_tray: bool,
    /// Minimising the window hides it in the notification area too.
    #[serde(default)]
    pub minimize_to_tray: bool,
    /// The user has been told, once, that reIDM is still running in the notification area.
    #[serde(default)]
    pub tray_notified: bool,
    /// What a finished download does; `None` until chosen, which means a notification where
    /// there is a tray and the *Download complete* window where there isn't.
    #[serde(default)]
    pub on_finish: Option<OnFinish>,
    /// Types of file that open by themselves when they finish, as typed: `pdf, epub`.
    #[serde(default)]
    pub open_types: String,
    /// Say so when a download fails, the same way.
    #[serde(default = "yes")]
    pub notify_failures: bool,
    /// Offer links copied to the clipboard as downloads.
    #[serde(default)]
    pub watch_clipboard: bool,
    /// Speeds in bits per second (Mbit/s), as internet plans are sold, rather than bytes.
    #[serde(default)]
    pub speed_in_bits: bool,
    /// Draw the window without the graphics card (Linux: Mesa's software renderer), for drivers
    /// that draw it wrong or not at all. From the next start.
    #[serde(default)]
    pub software_drawing: bool,
    /// What the window is drawn with, from the next start: the way chosen, or found to work.
    #[serde(default)]
    pub draw_with: crate::drawing::Way,
    /// The list shows each download's place in the queue.
    #[serde(default)]
    pub queue_column: bool,
    /// The queue *Download later* last put something into; 1 is *Download Later*.
    #[serde(default)]
    pub later_queue: Option<u32>,
    /// The folders last saved into, newest first, for the *Recent* button beside a folder.
    #[serde(default)]
    pub recent_dirs: Vec<String>,
    /// The welcome has been seen (or skipped). A `gui.json` from before it existed means
    /// reIDM has been used already, so it reads as seen.
    #[serde(default = "yes")]
    pub welcomed: bool,
    /// The list's columns, in order; the ones left out are hidden. *File Name* is always there.
    #[serde(default = "usual_columns", deserialize_with = "known_columns")]
    pub columns: Vec<Col>,
    /// The sidebar's sections shown: categories, queues, grabber.
    #[serde(default = "yes")]
    pub side_categories: bool,
    #[serde(default = "yes")]
    pub side_queues: bool,
    #[serde(default = "yes")]
    pub side_grabber: bool,
    /// The whole sidebar.
    #[serde(default = "yes")]
    pub sidebar: bool,
    /// The accent colour, when not the theme's own blue.
    #[serde(default)]
    pub accent: Option<[u8; 3]>,
    #[serde(default)]
    pub sound_done: Sound,
    #[serde(default)]
    pub sound_failed: Sound,
    /// The mini window (speed and what's downloading, always on top) is shown.
    #[serde(default)]
    pub mini: bool,
    /// The window's language (`de`, `pt-BR`…); `None` follows the system.
    #[serde(default)]
    pub language: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            dark: false,
            theme: Some(ThemeChoice::System),
            notify_complete: true,
            clipboard: true,
            close_explained: false,
            advanced_settings: false,
            tray: true,
            tray_look: TrayLook::Colour,
            look_for_updates: true,
            quit_until_opened: false,
            quit_explained: false,
            close_to_tray: true,
            minimize_to_tray: false,
            tray_notified: false,
            on_finish: None,
            open_types: String::new(),
            notify_failures: true,
            watch_clipboard: false,
            speed_in_bits: false,
            software_drawing: false,
            draw_with: Default::default(),
            queue_column: false,
            later_queue: None,
            recent_dirs: Vec::new(),
            // Only when there is no gui.json at all: a first run.
            welcomed: false,
            columns: usual_columns(),
            side_categories: true,
            side_queues: true,
            side_grabber: true,
            sidebar: true,
            accent: None,
            sound_done: Sound::Off,
            sound_failed: Sound::Off,
            mini: false,
            language: None,
        }
    }
}

/// The data folder; each test has its own, never that of whoever runs them.
pub fn data_dir() -> std::path::PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("reidm-gui-test").join(format!("{}-{:?}", std::process::id(), std::thread::current().id()));
    }
    reidm_core::default_data_dir()
}

fn path() -> std::path::PathBuf {
    data_dir().join("gui.json")
}

/// Where eframe keeps the window's size and place, the zoom and the column widths: beside
/// `gui.json`, so a portable copy takes them along.
pub fn window_state_path() -> std::path::PathBuf {
    reidm_core::default_data_dir().join("window.ron")
}

impl Prefs {
    pub fn load() -> Self {
        let p: Prefs = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        p.migrated()
    }

    /// A 0.7 file's "Don't show again" on the *Download complete* window means nothing at all
    /// when a download finishes.
    fn migrated(mut self) -> Self {
        if self.on_finish.is_none() && !self.notify_complete {
            self.on_finish = Some(OnFinish::Nothing);
        }
        self.theme = Some(self.theme());
        self
    }

    pub fn theme(&self) -> ThemeChoice {
        self.theme.unwrap_or(if self.dark { ThemeChoice::Dark } else { ThemeChoice::Light })
    }

    pub fn set_theme(&mut self, t: ThemeChoice) {
        self.theme = Some(t);
    }

    /// Undo what the Options dialog changes, back to `before`; not what was chosen elsewhere
    /// (the columns, the language, an accent colour) while it was open.
    pub fn undo_options(&mut self, before: &Prefs) {
        self.theme = before.theme;
        self.tray = before.tray;
        self.close_to_tray = before.close_to_tray;
        self.minimize_to_tray = before.minimize_to_tray;
        self.on_finish = before.on_finish;
        self.notify_failures = before.notify_failures;
        self.open_types = before.open_types.clone();
        self.software_drawing = before.software_drawing;
        self.draw_with = before.draw_with;
        self.speed_in_bits = before.speed_in_bits;
        self.clipboard = before.clipboard;
        self.watch_clipboard = before.watch_clipboard;
    }

    /// The columns to show, in order: each once, *File Name* always.
    pub fn columns(&self) -> Vec<Col> {
        let mut out: Vec<Col> = Vec::new();
        for c in &self.columns {
            if !out.contains(c) {
                out.push(*c);
            }
        }
        if !out.contains(&Col::Name) {
            out.insert(0, Col::Name);
        }
        out
    }

    /// Downloads were saved into `dir`: first of the recent folders. Says whether that changed them.
    pub fn saved_into(&mut self, dir: &str) -> bool {
        if self.recent_dirs.first().is_some_and(|d| d == dir) {
            return false;
        }
        self.recent_dirs.retain(|d| d != dir);
        self.recent_dirs.insert(0, dir.to_string());
        self.recent_dirs.truncate(RECENT);
        true
    }

    /// Show a hidden column, after the one it usually follows, or hide a shown one.
    pub fn toggle_column(&mut self, c: Col) {
        let mut cols = self.columns();
        if cols.contains(&c) {
            cols.retain(|x| *x != c);
        } else {
            let usual = Col::ALL.iter().position(|x| *x == c).unwrap_or(0);
            let after = Col::ALL[..usual].iter().rev().find_map(|x| cols.iter().position(|y| y == x));
            cols.insert(after.map_or(cols.len(), |i| i + 1), c);
        }
        self.columns = cols;
    }

    /// What a finished download does.
    pub fn on_finish(&self, tray: bool) -> OnFinish {
        self.on_finish.unwrap_or(if tray { OnFinish::Notification } else { OnFinish::Dialog })
    }

    /// Written by a thread of its own: a slow disk must not hold the window up. In the order given, and
    /// into place only once it is whole.
    pub fn save(&self) {
        let Ok(b) = serde_json::to_vec_pretty(self) else { return };
        if let Err(std::sync::mpsc::SendError(Write::File(p, b))) = WRITER.send(Write::File(path(), b)) {
            write_whole(&p, &b);
        }
    }
}

enum Write {
    File(std::path::PathBuf, Vec<u8>),
    /// Say when all before it is written.
    Done(Sender<()>),
}

static WRITER: LazyLock<Sender<Write>> = LazyLock::new(|| {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("reidm-prefs".into()).spawn(move || {
        while let Ok(w) = rx.recv() {
            match w {
                Write::File(p, b) => write_whole(&p, &b),
                Write::Done(tx) => drop(tx),
            }
        }
    });
    tx
});

fn write_whole(p: &std::path::Path, b: &[u8]) {
    let part = p.with_extension("json.part");
    let r = p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        let mut f = std::fs::File::create(&part)?;
        std::io::Write::write_all(&mut f, b)?;
        // Or a power cut a moment later leaves the new name and nothing in it.
        f.sync_all()
    });
    if let Err(e) = r.and_then(|()| std::fs::rename(&part, p)) {
        eprintln!("reIDM: the window's settings could not be saved to {}: {e}", p.display());
    }
}

/// Wait for what was last saved to be on the disk, on the way out; not for ever.
pub fn flush() {
    let (tx, rx) = std::sync::mpsc::channel();
    if WRITER.send(Write::Done(tx)).is_ok() {
        let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_saved_last_is_there_whole() {
        for i in 0..50 {
            Prefs { recent_dirs: vec![format!("/dl/{i}"), "x".repeat(20_000)], ..Prefs::default() }.save();
        }
        flush();
        assert_eq!(Prefs::load().recent_dirs[0], "/dl/49");
        assert!(!path().with_extension("json.part").exists());
    }

    #[test]
    fn the_columns_keep_each_once_and_always_the_name() {
        let mut p = Prefs { columns: vec![Col::Rate, Col::Size, Col::Rate], ..Prefs::default() };
        assert_eq!(p.columns(), vec![Col::Name, Col::Rate, Col::Size], "File Name can't be hidden; duplicates go");
        p.columns = vec![Col::Address, Col::Name];
        assert_eq!(p.columns(), vec![Col::Address, Col::Name], "but it can move");
        let old: Prefs = serde_json::from_str("{\"dark\":true}").unwrap();
        assert_eq!(old.columns(), Col::USUAL.to_vec(), "a gui.json from before shows the usual ones");
        assert!(old.sidebar && old.side_queues && old.accent.is_none() && old.sound_done == Sound::Off);
    }

    #[test]
    fn a_column_comes_back_where_it_usually_is_and_one_nobody_knows_costs_nothing() {
        let mut p = Prefs { columns: vec![Col::Address, Col::Name, Col::Status], ..Prefs::default() };
        p.toggle_column(Col::Size);
        assert_eq!(p.columns, vec![Col::Address, Col::Name, Col::Size, Col::Status], "after File Name");
        p.toggle_column(Col::Added);
        assert_eq!(p.columns, vec![Col::Address, Col::Added, Col::Name, Col::Size, Col::Status], "after the nearest one shown");
        p.toggle_column(Col::Status);
        p.toggle_column(Col::Name);
        assert_eq!(p.columns(), vec![Col::Name, Col::Address, Col::Added, Col::Size], "File Name stays");
        let newer: Prefs = serde_json::from_str(r#"{"dark":true,"columns":["Name","Mood","Finished"]}"#).unwrap();
        assert!(newer.dark);
        assert_eq!(newer.columns, vec![Col::Name, Col::Finished]);
    }

    #[test]
    fn recent_folders_are_kept_newest_first_each_once() {
        let mut p = Prefs::default();
        for i in 0..10 {
            assert!(p.saved_into(&format!("/dl/{i}")));
        }
        assert_eq!((p.recent_dirs.len(), p.recent_dirs[0].as_str()), (8, "/dl/9"));
        assert!(p.saved_into("/dl/5") && !p.saved_into("/dl/5"), "nothing to write the second time");
        assert_eq!(p.recent_dirs, ["/dl/5", "/dl/9", "/dl/8", "/dl/7", "/dl/6", "/dl/4", "/dl/3", "/dl/2"]);
    }

    #[test]
    fn the_theme_follows_the_system_only_where_nobody_chose_one() {
        assert_eq!(Prefs::default().theme(), ThemeChoice::System, "a first run");
        for (dark, theme) in [(true, ThemeChoice::Dark), (false, ThemeChoice::Light)] {
            let old: Prefs = serde_json::from_str(&format!("{{\"dark\":{dark}}}")).unwrap();
            let mut p = old.migrated();
            assert_eq!(p.theme(), theme, "a gui.json from before keeps its look");
            p.set_theme(ThemeChoice::System);
            let again: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
            assert_eq!(again.migrated().theme(), ThemeChoice::System);
        }
    }

    #[test]
    fn cancelling_options_leaves_what_was_chosen_elsewhere() {
        let before = Prefs::default();
        let mut p = before.clone();
        p.speed_in_bits = true;
        p.set_theme(ThemeChoice::Dark);
        p.language = Some("de".into());
        p.columns = vec![Col::Name, Col::Size];
        p.undo_options(&before);
        assert!(!p.speed_in_bits && p.theme() == ThemeChoice::System);
        assert_eq!((p.language.as_deref(), p.columns.len()), (Some("de"), 2));
    }

    #[test]
    fn a_07_file_keeps_its_meaning() {
        let p: Prefs = serde_json::from_str(r#"{"dark":true,"notify_complete":false,"clipboard":true,"close_explained":true}"#).unwrap();
        let p = p.migrated();
        assert_eq!(p.on_finish(true), OnFinish::Nothing, "\"Don't show again\" stays off");
        assert!(p.tray && p.close_to_tray && !p.minimize_to_tray && p.notify_failures, "new choices start at their defaults");
        let p: Prefs = serde_json::from_str(r#"{"notify_complete":true}"#).unwrap();
        let p = p.migrated();
        assert_eq!((p.on_finish(true), p.on_finish(false)), (OnFinish::Notification, OnFinish::Dialog), "the default follows the tray");
        assert!(!serde_json::to_string(&p).unwrap().contains("notify_complete"), "not written back");
        assert!(p.welcomed, "someone who used 0.7 doesn't get the first-run welcome");
        assert!(!Prefs::default().welcomed, "a first run does");
    }
}
