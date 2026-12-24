//! The whole window, run without a screen: real frames, real clicks, a list made up here. What
//! only shows when the parts meet is caught here — until 0.31 a right-click froze the window
//! for good, and every test there was passed.
//!
//! egui panics in a debug build when its lock isn't free within ten seconds, so a frame that
//! would freeze the window fails its test.

use super::*;
use crate::prefs::Col;
use crate::view::tests::{row, snap};
use std::sync::Arc;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};

struct Window {
    app: App,
    ctx: egui::Context,
    list: std::sync::mpsc::Sender<Snapshot>,
    time: f64,
    rev: u64,
    size: Vec2,
    /// What the last frame drew, and what it asked of the window.
    texts: Vec<(String, egui::Rect)>,
    commands: Vec<egui::ViewportCommand>,
    /// The text last put on the clipboard.
    copied: Option<String>,
    /// Whether the window has the keyboard; `None` when the system doesn't say.
    focused: Option<bool>,
}

fn four() -> Vec<Item> {
    vec![row(1, "a.zip", "Done", 1000), row(2, "b.zip", "Paused", 400), row(3, "c.iso", "Done", 1000), row(4, "d.mp4", "Paused", 0)]
}

impl Window {
    fn new(items: Vec<Item>) -> Window {
        Self::sized(items, Vec2::new(1280.0, 800.0))
    }

    fn sized(items: Vec<Item>, size: Vec2) -> Window {
        let ctx = egui::Context::default();
        let (list, rx) = std::sync::mpsc::channel();
        let mut prefs = Prefs::default();
        (prefs.welcomed, prefs.close_explained, prefs.clipboard) = (true, true, false);
        let mut app = App::with(&ctx, prefs, Poller::of(rx));
        app.checked_on_start = true; // or it asks GitHub for a new version
        let mut w = Window { app, ctx, list, time: 0.0, rev: 0, size, texts: Vec::new(), commands: Vec::new(), copied: None, focused: None };
        w.show(items);
        w
    }

    /// A new list from the service.
    fn show(&mut self, items: Vec<Item>) {
        self.rev += 1;
        let mut s = snap(items, self.rev);
        s.connected = true;
        let settings = crate::options::tests::loaded_08();
        s.service = Arc::new(crate::api::Service { version: "0".into(), settings: Some(settings), ..Default::default() });
        self.list.send(s).unwrap();
        self.settle();
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let root = egui::ViewportInfo { focused: self.focused, ..Default::default() };
        let input = egui::RawInput {
            viewports: std::iter::once((egui::ViewportId::ROOT, root)).collect(),
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            focused: true,
            ..Default::default()
        };
        let mut f = eframe::Frame::_new_kittest();
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut f);
            eframe::App::ui(app, ui, &mut f);
        });
        out.textures_delta.clear(); // there is no screen to put them on
        self.commands = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default();
        if let Some(t) = out.platform_output.commands.iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }) {
            self.copied = Some(t);
        }
        self.texts.clear();
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                _ => {}
            }
        }
        out.shapes.iter().for_each(|s| walk(&s.shape, &mut self.texts));
    }

    /// A few frames with nothing happening: windows find their size on the second.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    /// Frames until the command thread's answer has put `text` on screen.
    fn wait_for(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.shows(text) {
            assert!(Instant::now() < end, "{text:?} never came: {:?}", self.texts);
            std::thread::sleep(Duration::from_millis(20));
            self.settle();
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t.contains(text))
    }

    /// The middle of the topmost text that is exactly this.
    fn at(&self, text: &str) -> Pos2 {
        let r = self.texts.iter().rev().find(|(t, _)| t == text);
        r.unwrap_or_else(|| panic!("{text:?} isn't on screen, but {:?}", self.texts.iter().map(|t| &t.0).collect::<Vec<_>>())).1.center()
    }

    fn press(&mut self, pos: Pos2, button: PointerButton, modifiers: Modifiers) {
        self.frame(vec![Event::PointerMoved(pos), Event::ModifiersChanged(modifiers)]);
        self.frame(vec![Event::PointerButton { pos, button, pressed: true, modifiers }]);
        self.frame(vec![Event::PointerButton { pos, button, pressed: false, modifiers }]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle();
        self.time += 1.0; // the next click is not half of a double one
    }

    fn click(&mut self, pos: Pos2) {
        self.press(pos, PointerButton::Primary, Modifiers::NONE);
    }

    fn right_click(&mut self, pos: Pos2) {
        self.press(pos, PointerButton::Secondary, Modifiers::NONE);
    }

    fn key(&mut self, key: Key) {
        self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        self.frame(vec![Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }]);
        self.settle();
    }

    fn key_with(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.settle();
    }

    /// Right of the file name, in the row it is in: over its Status or Size.
    fn beside(&self, name: &str, column: &str) -> Pos2 {
        Pos2::new(self.at(column).x, self.at(name).y + 8.0)
    }

    fn selected(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.app.selected.iter().copied().collect();
        v.sort_unstable();
        v
    }
}

#[test]
fn a_right_click_opens_the_menu_anywhere_on_a_row_and_means_that_row() {
    let mut w = Window::new(four());
    assert!(w.shows("a.zip") && w.shows("4 total"), "{:?}", w.texts);
    w.right_click(w.at("a.zip"));
    assert!(w.shows("Open file"), "the menu of a finished download");
    assert_eq!((w.selected(), w.app.focus), (vec![1], Some(1)));
    w.key(Key::Escape);
    assert!(!w.shows("Open file"));

    // Two rows picked, the menu opened on the first of them, in another column.
    w.click(w.beside("a.zip", "Status"));
    assert_eq!(w.selected(), [1], "a click beside the name selects the row");
    let c = w.beside("c.iso", "Size");
    w.press(c, PointerButton::Primary, Modifiers::COMMAND);
    assert_eq!((w.selected(), w.app.focus), (vec![1, 3], Some(3)));
    w.right_click(w.beside("a.zip", "Status"));
    assert!(w.shows("Open file"));
    assert_eq!((w.selected(), w.app.focus), (vec![1, 3], Some(1)), "Open and Properties are for the row under the menu");
    w.click(w.at("Properties…"));
    assert_eq!(w.app.props.as_ref().map(|p| p.id), Some(1));
}

#[test]
fn removing_asks_only_when_data_goes_and_enter_never_deletes_it() {
    let mut w = Window::new(four());
    w.click(w.at("b.zip"));
    w.right_click(w.at("b.zip"));
    w.click(w.at("Remove from list"));
    assert!(matches!(&w.app.confirm, Some(Confirm::Remove(ids)) if ids == &[2]), "400 bytes of it are there");
    assert!(w.shows("will be deleted"), "{:?}", w.texts);
    w.key(Key::Enter);
    assert!(w.app.confirm.is_some(), "Enter doesn't take a button that loses something");
    w.key(Key::Escape);
    assert!(w.app.confirm.is_none());

    // A finished one: Enter takes its entry off the list, and doesn't open the file as well.
    w.click(w.at("a.zip"));
    w.key(Key::Delete);
    assert!(w.app.confirm.is_some() && !w.shows("will be deleted"));
    w.key(Key::Enter);
    assert!(w.app.confirm.is_none() && w.app.props.is_none());
    assert!(!w.selected().contains(&1), "removed: {:?}", w.selected());
}

#[test]
fn what_the_search_hides_is_no_longer_selected() {
    let mut w = Window::new(four());
    w.app.selected = [1, 2, 3, 4].into();
    w.app.search = "zip".into();
    w.settle();
    assert_eq!(w.selected(), [1, 2]);
    w.app.search.clear();
    w.app.view = View::Category(Category::Video);
    w.settle();
    assert_eq!(w.selected(), [] as [u64; 0]);
}

#[test]
fn every_window_opens_in_both_themes_and_escape_closes_it() {
    type Open = fn(&mut App);
    type IsOpen = fn(&App) -> bool;
    let windows: &[(&str, Open, IsOpen)] = &[
        ("Add URL", |a| a.open_add(), |a| a.add.open),
        ("batch", |a| a.open_batch(), |a| a.batch.open),
        ("Options", |a| a.open_options(), |a| a.options.open),
        ("scheduler", |a| a.open_scheduler(), |a| a.sched.open),
        ("limiter", |a| a.open_limiter(), |a| a.limiter.open),
        ("Properties", |a| a.open_props(2), |a| a.props.is_some()),
        ("headers", |a| a.open_headers(2), |a| a.headers.is_some()),
        ("refresh", |a| a.open_refresh(2), |a| a.refresh.is_some()),
        ("feeds", |a| a.open_feeds(), |a| a.feeds.open),
        ("gallery", |a| a.open_gallery(), |a| a.gallery.open),
        ("debrid", |a| a.open_debrid(), |a| a.debrid.open),
        ("statistics", |a| a.open_stats(), |a| a.stats.open),
        ("models", |a| a.models.open = true, |a| a.models.open),
        ("columns", |a| a.show_columns = true, |a| a.show_columns),
        ("look", |a| a.show_look = true, |a| a.show_look),
        ("integration", |a| a.show_integration = true, |a| a.show_integration),
        ("about", |a| a.about = true, |a| a.about),
        ("grabber", |a| a.open_grabber(), |a| a.show_grabber),
        ("torrent", |a| a.torrent.open_with(None), |a| a.torrent.open),
        ("playlist", |a| a.open_playlist(), |a| a.playlist.open),
    ];
    for theme in [ThemeChoice::Light, ThemeChoice::Dark] {
        let mut w = Window::new(four());
        w.app.prefs.set_theme(theme);
        for (name, open, is_open) in windows {
            let before = w.texts.len();
            open(&mut w.app);
            assert!(is_open(&w.app), "{name} opens");
            w.settle();
            assert!(w.texts.len() > before, "{name} shows something");
            w.key(Key::Escape);
            assert!(!is_open(&w.app), "Esc closes {name}");
        }
        assert_eq!(w.app.prefs.dark, theme == ThemeChoice::Dark);
    }
}

#[test]
fn every_tab_of_options_is_drawn_and_cancel_keeps_the_language() {
    let mut w = Window::new(four());
    w.app.prefs.advanced_settings = true;
    w.app.open_options();
    w.settle();
    for tab in ["Folders", "Downloads", "Network", "Torrents", "Advanced", "General"] {
        w.click(w.at(tab));
        assert!(w.app.options.open && w.shows("Save"), "{tab}");
    }
    // Esc in a text field leaves the field: it used to throw away every change in the dialog.
    w.click(w.at("Folders"));
    w.click(w.at("/home/me/Downloads"));
    w.key(Key::Escape);
    assert!(w.app.options.open);
    w.app.prefs.speed_in_bits = true;
    w.app.prefs.mini = true;
    w.click(w.at("Cancel"));
    assert!(!w.app.options.open && !w.app.prefs.speed_in_bits && w.app.prefs.mini, "only what Options shows goes back");
}

#[test]
fn a_refused_address_comes_back_to_the_dialog() {
    let mut w = Window::new(four());
    w.app.open_add();
    w.app.add.urls = "https://example.com/x.zip".into();
    w.app.add.name = "mine.zip".into();
    w.settle();
    w.click(w.at("Start download"));
    // Nobody answers at the address the test's client has.
    let end = Instant::now() + Duration::from_secs(20);
    while !w.app.add.open && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        w.settle();
    }
    assert!(w.app.add.open, "back, instead of losing what was typed");
    assert_eq!((w.app.add.urls.as_str(), w.app.add.name.as_str()), ("https://example.com/x.zip", "mine.zip"));
}

#[test]
fn the_title_says_what_is_downloading_and_nothing_is_asked_for_twice() {
    let mut w = Window::new(vec![row(1, "a.zip", "Running", 370)]);
    assert_eq!(w.app.title, "37% a.zip - reIDM");
    assert!(w.commands.is_empty(), "an unchanged frame asks nothing of the window: {:?}", w.commands);
    w.show(vec![row(1, "a.zip", "Done", 1000)]);
    assert_eq!(w.app.title, "reIDM");
}

#[test]
fn no_column_title_runs_into_the_next_one_in_any_language() {
    for (code, _) in crate::i18n::LANGUAGES {
        crate::i18n::set(code);
        let mut w = Window::new(four());
        for cols in [Col::USUAL.to_vec(), Col::ALL.to_vec()] {
            w.app.prefs.columns = cols.clone();
            w.settle();
            let titles: Vec<egui::Rect> = cols.iter().map(|c| w.texts.iter().filter(|(t, r)| t == c.title() && r.top() > 80.0).map(|(_, r)| *r).min_by(|a, b| a.top().total_cmp(&b.top())).unwrap_or_else(|| panic!("{code}: {c:?} isn't there"))).collect();
            for (i, pair) in titles.windows(2).enumerate() {
                assert!(pair[0].right() + 8.0 <= pair[1].left(), "{code}: {:?} runs into {:?}: {pair:?}", cols[i].title(), cols[i + 1].title());
            }
        }
    }
    crate::i18n::set("en");
}

#[test]
fn a_right_click_on_the_header_chooses_the_columns() {
    let mut w = Window::new(four());
    w.right_click(w.at("Size"));
    assert!(w.shows("Completed") && w.shows("Columns…"));
    w.click(w.at("Completed"));
    assert_eq!(w.app.prefs.columns().last(), Some(&Col::Finished));
    assert!(!w.shows("Columns…") && w.shows("Completed"), "the menu is gone, the column there");
    assert!(w.at("Completed").x < w.size.x, "a column just chosen is in view: {:?}", w.at("Completed"));
    w.click(w.at("Completed"));
    assert_eq!(w.app.sort, SortKey::Finished);
    w.right_click(w.at("Status"));
    w.click(w.at("Columns…"));
    assert!(w.app.show_columns);
}

#[test]
fn columns_that_do_not_fit_are_reached_sideways() {
    let mut w = Window::new(four());
    w.size.x = 720.0;
    w.app.prefs.columns = Col::ALL.to_vec();
    w.settle();
    assert!(w.at("Average speed").x > 720.0);
    // The usual ones fit a window of the usual size.
    let mut big = row(1, "a.zip", "Paused", 234_500_000);
    big.size = Some(567_800_000);
    let small = Window::sized(vec![big], Vec2::new(1080.0, 640.0));
    let address = small.texts.iter().find(|(t, r)| t == "Address" && r.top() > 80.0).unwrap().1;
    assert!(address.left() + 110.0 <= 1080.0, "{address:?}");
    let over = w.at("a.zip");
    for _ in 0..40 {
        w.frame(vec![Event::PointerMoved(over), Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(-100.0, 0.0), modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Trackpad }]);
    }
    w.settle();
    assert!(w.at("Average speed").x < 720.0, "{:?}", w.at("Average speed"));
}

#[test]
fn the_status_bar_says_what_is_left_and_how_big_the_selection_is() {
    // 1000 bytes each: b has 400 of them, d none.
    let mut w = Window::new(four());
    assert!(w.shows("4 total") && w.shows("1.6 KB left"), "{:?}", w.texts);
    w.click(w.at("a.zip"));
    assert!(w.shows("4 total"), "one is no selection to add up");
    w.press(w.at("b.zip"), PointerButton::Primary, Modifiers::COMMAND);
    assert!(w.shows("2 selected  ·  2.0 KB  ·  600 B left") && !w.shows("4 total"), "{:?}", w.texts);
}

#[test]
fn what_comes_from_outside_waits_in_a_dialog_of_its_own() {
    let mut w = Window::new(four());
    // The user is adding something: a web page's link doesn't get in among it.
    w.app.open_add();
    w.app.add.urls = "https://mine.example/a.zip".into();
    w.app.asked_to_open(vec!["reidm://add?url=https%3A%2F%2Fsite.example%2Fb.zip&dir=%2Fetc".into(), "http://site.example/c.zip".into(), "MAGNET:?xt=urn:btih:abc".into(), "/tmp/list.txt".into()]);
    w.settle();
    assert_eq!((w.app.add.urls.as_str(), w.app.add.outside), ("https://mine.example/a.zip", None));
    assert!(w.shows("reIDM can't add /tmp/list.txt"));
    w.key(Key::Escape);
    assert!(w.app.add.open && w.app.add.outside.is_some() && w.shows("Nothing is downloaded unless you start it here"));
    assert_eq!((w.app.add.urls.as_str(), w.app.add.folder.chosen()), ("https://site.example/b.zip\nhttp://site.example/c.zip", None));
    assert!(!w.app.torrent.open, "one at a time");
    // It came up by itself, perhaps under a click meant for something else.
    w.click(w.at("Start all"));
    assert!(w.app.add.open, "the buttons don't work at once");
    w.key(Key::Escape);
    assert!(!w.app.add.open && w.app.torrent.open);
    w.click(w.at("Download all"));
    assert!(!w.shows("service is not running"), "nothing was sent");
    w.app.torrent.works_from = Some(Instant::now()); // set, not waited for: a slow machine's frames take longer
    w.settle();
    w.click(w.at("Download all"));
    w.wait_for("service is not running"); // a moment later they do
    w.key(Key::Escape);
    assert!(!w.app.add.open && !w.app.torrent.open && w.app.outside.is_empty(), "nothing left");
}

#[test]
fn a_second_start_gives_its_links_to_the_open_window() {
    let mut w = Window::new(four());
    crate::opened::hand_over(&crate::prefs::data_dir(), &["https://example.com/a.zip".into()]).unwrap();
    w.settle();
    assert!(!w.app.add.open, "not looked for on every frame");
    let mut s = w.app.snap.clone();
    s.service = Arc::new(crate::api::Service { show: 1, ..(*s.service).clone() });
    w.list.send(s).unwrap();
    w.settle();
    assert_eq!(w.app.add.urls, "https://example.com/a.zip");
}

#[test]
fn the_row_menu_and_the_search_are_reached_from_the_keyboard() {
    let mut w = Window::new(four());
    w.key_with(Key::F10, Modifiers::SHIFT);
    assert!(!w.shows("Open containing folder"), "no row to open it for");
    w.key(Key::ArrowDown);
    w.key(Key::ArrowDown);
    assert_eq!(w.selected(), [2]);
    w.key_with(Key::F10, Modifiers::SHIFT);
    assert!(w.shows("Open containing folder"));
    let (menu, row) = (w.at("Open containing folder"), w.at("b.zip"));
    assert!(menu.y > row.y && menu.y < row.y + 60.0, "at its row: {menu:?}, {row:?}");
    // The arrows walk the menu, not the list under it: Resume, then Restart…
    w.key(Key::ArrowDown);
    w.key(Key::ArrowDown);
    w.key(Key::Enter);
    assert_eq!(w.selected(), [2]);
    assert!(!w.shows("Open containing folder"));
    assert!(matches!(&w.app.confirm, Some(Confirm::Restart(ids)) if ids == &[2]));
    w.key(Key::Escape);
    w.key(Key::Menu);
    assert!(w.shows("Open containing folder"));
    w.key(Key::Escape);
    assert!(!w.shows("Open containing folder"));

    w.key_with(Key::F, Modifiers::COMMAND);
    w.frame(vec![Event::Text("iso".into())]);
    w.settle();
    assert_eq!(w.app.search, "iso");
}

#[test]
fn the_menus_and_statuses_follow_the_language() {
    crate::i18n::set("de");
    let mut torrent = row(1, "a.zip", "Running", 370);
    torrent.torrent = Some(crate::model::TorrentRow { peers: 3, ..Default::default() });
    let mut full = row(2, "b.zip", "Paused", 1);
    full.waiting_for_space = true;
    let mut w = Window::new(vec![torrent, full]);
    assert!(w.shows("Wird geladen · 3 Peers") && w.shows("Wartet auf Speicherplatz") && w.shows("370 B von 1.0 KB"), "{:?}", w.texts);
    w.app.open_add();
    w.settle();
    assert!(w.shows("Durchsuchen…") && w.shows("Download starten"));
}

#[test]
fn a_long_list_is_ticked_by_the_range_and_filtered() {
    let mut w = Window::new(four());
    w.app.open_grabber();
    let file = |i: usize| crate::model::Found { url: format!("https://h/{i}"), filename: format!("song {i}.{}", if [0, 2, 4, 6].contains(&i) { "flac" } else { "jpg" }), ext: String::new(), size: None, found_on: String::new(), folder: String::new() };
    (w.app.grab.found, w.app.grab.selected) = ((0..8).map(file).collect(), vec![true; 8]);
    w.settle();
    w.click(w.at("song 1.jpg"));
    w.press(w.at("song 4.flac"), PointerButton::Primary, Modifiers::SHIFT);
    assert_eq!(w.app.grab.selected, [true, false, false, false, false, true, true, true]);
    // The filter: Invert is for the four it shows.
    w.click(w.at("Filter"));
    w.frame(vec![Event::Text("*.flac".into())]);
    w.settle();
    assert!(w.shows("song 2.flac") && !w.shows("song 1.jpg"));
    w.click(w.at("Invert"));
    assert_eq!(w.app.grab.selected, [false, false, true, false, true, true, false, true]);
}

#[test]
fn a_whole_folder_shows_where_each_file_goes_and_what_was_left_out() {
    let mut w = Window::new(four());
    w.app.open_grabber();
    let file = |folder: &str| crate::model::Found { url: "https://h/pub/a.zip".into(), filename: "a.zip".into(), ext: "zip".into(), size: Some(5), found_on: String::new(), folder: folder.into() };
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(Ok((vec![file("pub"), file("pub/old")], Some("2 folder(s) could not be read".to_string())))).unwrap();
    (w.app.grab.rx, w.app.grab.whole) = (Some(rx), true);
    w.settle();
    assert!(w.shows("pub/a.zip") && w.shows("pub/old/a.zip") && w.shows("2 folder(s) could not be read"));
    assert_eq!(w.app.grab.selected, [true, true]);
}

#[test]
fn a_file_of_the_same_name_is_asked_about_once_and_answered_for_all() {
    let there = |id: u64, name: &str| {
        let mut it = row(id, &name.replace('.', " (1)."), "Running", 10);
        it.there = Some(reidm_core::Existing { path: format!("/dl/{name}").into(), size: 3 << 20, modified: 1, replace: false });
        it
    };
    let items = || vec![there(1, "a.zip"), there(2, "b.zip"), row(3, "c.zip", "Paused", 0)];
    let mut w = Window::new(items());
    assert!(w.shows("A file of that name is there already") && w.shows("a.zip") && w.shows("Keep both"));
    // Answered, and not in the list any more: the next one.
    w.show(items().split_off(1));
    assert!(w.shows("The new one is saved as b (1).zip until you decide."));
    // No service here takes the answer, so it is asked again, for both.
    w.show(items());
    w.app.there_all = true;
    w.click(w.at("Replace"));
    w.wait_for("Both files are kept");
    assert!(w.shows("Keep both") && w.app.there_answered.is_empty() && !w.app.there_all);
    w.app.there_answered = HashSet::from([1, 2]);
    w.settle();
    assert!(!w.shows("Keep both"), "not while the service works on it");
    w.show(vec![row(3, "c.zip", "Paused", 0)]);
    assert!(w.app.there_answered.is_empty());
}

#[test]
fn a_row_dropped_between_two_others_asks_for_that_place_when_sorted_by_the_queue() {
    let mut items = vec![row(1, "a.zip", "Paused", 0), row(2, "b.zip", "Paused", 0), row(3, "c.zip", "Paused", 0), row(4, "d.zip", "Done", 1000)];
    for (it, o) in items.iter_mut().zip([10, 20, 30, 5]) {
        it.order = Some(o);
    }
    let mut w = Window::new(items);
    let drag = |w: &mut Window, from: &str, to: &str, dy: f32| {
        let (a, b) = (w.at(from), w.at(to) + Vec2::new(0.0, dy));
        w.frame(vec![Event::PointerMoved(a), Event::PointerButton { pos: a, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        for i in 1..=4 {
            w.frame(vec![Event::PointerMoved(a + (b - a) * (i as f32 / 4.0))]);
        }
        let hint = w.texts.iter().find(|(t, _)| t.contains("drop it")).map(|(t, _)| t.clone()).unwrap_or_default();
        w.app.toast = None;
        w.frame(vec![Event::PointerButton { pos: b, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        hint
    };
    // By name, a place in the list says nothing of the queue: nothing is asked of the service.
    let hint = drag(&mut w, "a.zip", "c.zip", 20.0);
    assert!(hint.contains("Sort by #"), "{hint}");
    assert!(w.app.moved_beside.is_none());
    (w.app.sort, w.app.desc) = (SortKey::Queue, false);
    w.settle();
    let hint = drag(&mut w, "a.zip", "c.zip", 20.0);
    assert!(hint.contains("between two others"), "{hint}");
    assert_eq!(w.app.moved_beside.take(), Some((vec![1], 3, true)));
    drag(&mut w, "c.zip", "a.zip", -4.0);
    assert_eq!(w.app.moved_beside.take(), Some((vec![3], 1, false)));
    // Upside down, below means earlier.
    w.app.desc = true;
    w.settle();
    drag(&mut w, "c.zip", "a.zip", 20.0);
    assert_eq!(w.app.moved_beside.take(), Some((vec![3], 1, false)));
}

#[test]
fn download_later_offers_the_queue_chosen_last() {
    let mut w = Window::new(four());
    w.app.prefs.later_queue = Some(7);
    let with = |w: &mut Window, queues: serde_json::Value| {
        let mut s = w.app.snap.clone();
        let mut service = crate::api::Service { version: "0".into(), settings: s.service.settings.clone(), ..Default::default() };
        service.settings.as_mut().unwrap().queues = serde_json::from_value(queues).unwrap();
        s.service = Arc::new(service);
        w.app.snap = s;
        w.settle();
    };
    w.app.add.open = true;
    w.settle();
    assert!(w.shows("Download later") && !w.shows("Download later: "), "no queues, one button");
    with(&mut w, serde_json::json!([{ "id": 2, "name": "Night" }, { "id": 7, "name": "Weekend" }]));
    assert!(w.shows("Download later: Weekend"));
    with(&mut w, serde_json::json!([{ "id": 2, "name": "Night" }]));
    assert!(w.shows("Download later: Download Later"), "that queue is gone");
}

#[test]
fn categories_of_ones_own_are_in_the_sidebar_and_in_options() {
    let mut w = Window::new(four());
    let mut s = w.app.snap.clone();
    let mut service = crate::api::Service { version: "0".into(), settings: s.service.settings.clone(), ..Default::default() };
    let settings = service.settings.as_mut().unwrap();
    settings.categories = Some(serde_json::from_value(serde_json::json!([{ "name": "Disc images", "extensions": ["iso"] }])).unwrap());
    settings.category_types = Some(Default::default());
    settings.rules = Some(serde_json::from_value(serde_json::json!([{ "site": "cad.example", "category": "Disc images" }])).unwrap());
    s.service = Arc::new(service);
    w.app.snap = s;
    w.settle();
    w.click(w.at("Disc images"));
    w.settle();
    assert_eq!(w.app.vm.ids(&w.app.snap).collect::<Vec<_>>(), [3], "c.iso");
    w.app.open_options();
    w.app.options.tab = options_dialog::OptTab::Folders;
    w.settle();
    assert!(w.shows("Your own categories") && w.shows("Add a category…"));
    // It goes, and what was shown is everything again.
    let mut s = w.app.snap.clone();
    s.service = Arc::new(crate::api::Service { version: "0".into(), settings: Some(crate::options::tests::loaded_08()), ..Default::default() });
    w.app.snap = s;
    w.settle();
    assert_eq!(w.app.view, View::Category(Category::All));
}

#[test]
fn download_complete_offers_to_extract_and_says_how_it_went() {
    let mut it = row(1, "a.part2.rar", "Done", 1000);
    let mut w = Window::new(vec![it.clone(), row(2, "b.pdf", "Done", 1000)]);
    w.app.completed = vec![2];
    w.settle();
    assert!(w.shows("Download complete") && !w.shows("Extract"), "a document");
    w.app.completed = vec![1];
    w.settle();
    w.click(w.at("Extract"));
    assert_eq!(w.app.completed, [1], "it stays to say how it goes");
    it.extracted = Some(reidm_core::extract::Extraction::Done { folder: "/dl/a".into(), files: 7, trashed: false });
    w.show(vec![it.clone()]);
    assert!(w.shows("Extracted: 7 file(s) in /dl/a"));
    it.extracted = Some(reidm_core::extract::Extraction::Failed { error: "the archive is protected by a password".into() });
    w.show(vec![it]);
    w.click(w.at("Properties…"));
    assert!(w.app.props.is_some() && w.app.completed.is_empty());
}

#[test]
fn the_dialogs_say_how_much_room_there_is_and_what_does_not_fit() {
    let mut w = Window::new(four());
    w.app.open_add();
    w.app.add.folder.dir = std::env::temp_dir().to_string_lossy().into_owned();
    w.wait_for(" free");
    w.key(Key::Escape);
    w.app.open_grabber();
    w.app.grab.folder.dir = std::env::temp_dir().to_string_lossy().into_owned();
    let file = |size| crate::model::Found { url: "https://h/a.iso".into(), filename: "a.iso".into(), ext: "iso".into(), size, found_on: String::new(), folder: String::new() };
    (w.app.grab.found, w.app.grab.selected) = (vec![file(Some(u64::MAX / 4)), file(None)], vec![true, true]);
    w.wait_for("Doesn't fit");
    w.app.grab.selected[0] = false;
    w.settle();
    assert!(!w.shows("Doesn't fit") && w.shows(" free"));
}

#[test]
fn a_folder_is_asked_for_only_when_changed_and_is_offered_again() {
    let mut w = Window::new(four());
    w.app.open_batch();
    w.settle();
    assert_eq!((w.app.batch.folder.dir.as_str(), w.app.batch.folder.chosen()), ("/home/me/Downloads", None), "the download folder sorts by type");
    assert!(!w.shows("Recent"), "nothing to offer yet");
    w.app.saved_into(Some("/mnt/photos".into()));
    w.app.saved_into(None);
    w.settle();
    w.click(w.at("Recent"));
    w.click(w.at("/mnt/photos"));
    assert_eq!(w.app.batch.folder.chosen().as_deref(), Some("/mnt/photos"));
    // Kept when the window is opened again; one nobody changed follows Options.
    w.app.open_batch();
    assert_eq!(w.app.batch.folder.dir, "/mnt/photos");
    w.app.batch.folder.dir = " ".into();
    w.app.open_batch();
    assert_eq!(w.app.batch.folder.dir, "/home/me/Downloads");
}

#[test]
fn a_download_ticked_to_open_opens_once_it_has_finished() {
    let mut w = Window::new(vec![row(1, "a.pdf", "Running", 500), row(2, "b.exe", "Running", 500)]);
    w.app.open_props(2);
    w.settle();
    assert!(!w.shows("Open when it finishes"), "never offered for a program");
    w.app.open_props(1);
    w.settle();
    w.click(w.at("Open when it finishes"));
    assert!(w.app.open_when_done.contains(&1));
    w.key(Key::Escape);
    w.show(vec![row(1, "a.pdf", "Done", 1000), row(2, "b.exe", "Done", 1000)]);
    assert!(w.app.open_when_done.is_empty(), "it was opened");
    // The service is asked to; nobody answers here.
    w.wait_for("Could not open");
}

#[test]
fn copy_takes_finished_files_and_else_the_addresses() {
    let mut w = Window::new(four());
    w.frame(vec![Event::Copy]);
    assert_eq!(w.copied, None, "nothing selected");
    w.click(w.at("b.zip"));
    w.press(w.at("d.mp4"), PointerButton::Primary, Modifiers::COMMAND);
    w.frame(vec![Event::Copy]);
    assert_eq!(w.copied.take().as_deref(), Some("https://example.com/b.zip\nhttps://example.com/d.mp4"), "neither has finished");
    // A finished one among them: files are meant. This one is no longer there.
    w.press(w.at("a.zip"), PointerButton::Primary, Modifiers::COMMAND);
    w.frame(vec![Event::Copy]);
    w.wait_for("That file is no longer where it was saved");
    assert_eq!(w.copied, None);
    w.right_click(w.at("a.zip"));
    assert!(w.shows("Copy file") && !w.shows("Copy files"));
    w.key(Key::Escape);
    w.press(w.at("c.iso"), PointerButton::Primary, Modifiers::COMMAND);
    w.right_click(w.at("a.zip"));
    assert!(w.shows("Copy files"), "two finished ones");
}

#[test]
fn a_long_file_name_ends_where_its_column_does() {
    let name = format!("{}.zip", "a very long file name ".repeat(12));
    let w = Window::new(vec![row(1, &name, "Paused", 400)]);
    let size = w.texts.iter().find(|(t, _)| t == "Size").unwrap().1;
    // What is drawn, not the text it was laid out from.
    let (_, drawn) = w.texts.iter().find(|(t, _)| t.starts_with("a very long")).expect("the name is there");
    assert!(drawn.right() <= size.left(), "the name reaches {} and the next column begins at {}", drawn.right(), size.left());
}

/// On Windows the toolkit's way to the front is a press of Alt that every program sees.
#[test]
fn coming_back_from_the_tray_presses_no_key() {
    let mut w = Window::new(four());
    w.app.hidden = true;
    let ctx = w.ctx.clone();
    w.app.show_window(&ctx);
    w.frame(Vec::new());
    assert!(w.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Visible(true))));
    assert_eq!(w.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Focus)), !cfg!(windows));
}

/// What comes up by itself leaves the keyboard where it is; the toolkit's own way to show a window
/// takes it, on Windows and macOS, and isn't used there.
#[test]
fn coming_up_by_itself_leaves_the_keyboard_alone() {
    let native = |w: &mut Window, hidden: bool| {
        (w.app.front, w.app.hidden, w.focused) = (Some(crate::front::Front::without_a_window()), hidden, Some(false));
    };
    let shows = |w: &Window| w.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Visible(_) | egui::ViewportCommand::Focus));
    let asked = |w: &Window| w.app.front.as_ref().unwrap().asked.borrow().clone();

    // A copied link, while the window is in the notification area.
    let mut w = Window::new(four());
    native(&mut w, true);
    w.app.clipboard_changed(Some("https://example.com/new.zip".into()));
    w.frame(Vec::new());
    assert_eq!((asked(&w), shows(&w), w.app.hidden), (vec!["show quietly"], false, false), "{:?}", w.commands);
    assert!(w.commands.iter().any(|c| matches!(c, egui::ViewportCommand::RequestUserAttention(_))), "and says that it is there");

    // The countdown to a shutdown, whose Cancel has the window's own keyboard: also when the window is
    // only behind others, and once.
    for hidden in [true, false] {
        let mut w = Window::new(four());
        native(&mut w, hidden);
        let mut s = w.app.snap.clone();
        let mut service = (*s.service).clone();
        service.when_done = Some(serde_json::from_value(serde_json::json!({ "action": "shutdown", "fires_at": now_secs() + 60 })).unwrap());
        s.service = Arc::new(service);
        s.rev += 1;
        w.list.send(s).unwrap();
        w.settle();
        assert_eq!((asked(&w), shows(&w)), (vec!["show quietly"], false), "{:?}", w.commands);
        assert!(w.shows("All downloads are done"));
    }

    // Asked for by the user, it comes with the keyboard.
    let mut w = Window::new(four());
    native(&mut w, true);
    let ctx = w.ctx.clone();
    w.app.show_window(&ctx);
    assert_eq!(asked(&w), ["show"]);
}

/// A clipboard whose program answers when it is let.
struct Slow(&'static str, Arc<Gate>);

#[derive(Default)]
struct Gate {
    open: std::sync::atomic::AtomicBool,
    answered: std::sync::atomic::AtomicUsize,
}

impl crate::clip::Board for Slow {
    fn text(&mut self) -> Option<String> {
        while !self.1.open.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.1.answered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(self.0.into())
    }
    fn put_files(&mut self, _: &[std::path::PathBuf]) -> Result<(), String> {
        Err("no".into())
    }
}

#[test]
fn a_slow_clipboard_holds_no_dialog_up_and_takes_nothing_typed_away() {
    use std::sync::atomic::Ordering::SeqCst;
    let mut w = Window::new(four());
    w.app.prefs.clipboard = true;
    let gate = Arc::new(Gate::default());
    let clip = |w: &mut Window, text| w.app.clip = Some(crate::clip::Clip::start(Slow(text, gate.clone()), || ()));
    clip(&mut w, "https://a.example/from-the-clipboard.zip");
    w.app.open_add();
    w.settle();
    assert!(w.app.add.open && w.app.add.urls.is_empty() && gate.answered.load(SeqCst) == 0, "open before the clipboard has answered");
    // Let it answer once more, and the window hear of it.
    let later = |w: &mut Window| {
        let before = gate.answered.load(SeqCst);
        gate.open.store(true, SeqCst);
        let end = Instant::now() + Duration::from_secs(30);
        while gate.answered.load(SeqCst) == before {
            assert!(Instant::now() < end, "nobody asked the clipboard");
            std::thread::sleep(Duration::from_millis(5));
        }
        gate.open.store(false, SeqCst);
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(30));
            w.settle();
        }
    };
    later(&mut w);
    assert_eq!(w.app.add.urls, "https://a.example/from-the-clipboard.zip");
    w.app.add.urls.clear();
    w.app.open_add();
    w.app.add.urls = "https://b.example/typed".into();
    later(&mut w);
    assert_eq!(w.app.add.urls, "https://b.example/typed");
    // Watched: what is there when that is switched on is no news, and is read once.
    w.app.add.open = false;
    w.app.prefs.watch_clipboard = true;
    w.settle();
    later(&mut w);
    assert!(w.app.clip_offers.is_empty() && !w.app.clip_priming);
    clip(&mut w, "https://a.example/another.zip");
    w.app.clip_on = false;
    w.app.clipboard_logic();
    w.app.clip_priming = false;
    later(&mut w);
    assert_eq!(w.app.clip_offers.len(), 1);
}

#[test]
fn a_pasted_video_page_is_offered_as_the_video_and_its_playlist() {
    let mut w = Window::new(four());
    w.app.open_add();
    w.app.add.urls = "https://example.com/file.zip".into();
    w.settle();
    assert!(!w.shows("This is a video"));
    w.app.add.urls = "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLabc".into();
    w.settle();
    assert!(w.shows("This is a video: download it, not the web page") && w.shows("Choose videos from the playlist…"), "{:?}", w.texts);
    w.click(w.at("Choose videos from the playlist…"));
    assert!(w.app.playlist.open && !w.app.add.open);
}

#[test]
fn an_expired_link_can_be_looked_for_on_its_page() {
    let mut items = four();
    items[1].request.referer = Some("https://example.com/downloads".into());
    let mut w = Window::new(items);
    w.app.open_refresh(2);
    w.settle();
    assert!(w.shows("Open the download page"), "{:?}", w.texts);
}

#[test]
fn quitting_says_once_that_the_browser_starts_reidm_again() {
    let mut w = Window::new(four());
    let mut s = w.app.snap.clone();
    s.rev = 99;
    s.service = Arc::new(crate::api::Service { extension: Some(Default::default()), ..(*s.service).clone() });
    w.list.send(s).unwrap();
    w.settle();
    let ctx = w.ctx.clone();
    w.app.ask_quit(&ctx);
    w.settle();
    assert!(w.shows("The next download in the browser starts reIDM again"));
    let not = "Not until I open it: until then, downloads stay with the browser";
    w.click(w.at(not));
    w.click(w.at("Cancel"));
    assert!(!w.app.prefs.quit_until_opened, "the box belongs to the answer");
    w.app.ask_quit(&ctx);
    w.settle();
    w.click(w.at(not));
    w.click(w.at("Quit"));
    assert!(w.app.prefs.quit_until_opened && w.app.prefs.quit_explained);
    assert!(w.app.confirm.is_none());
    // Said once: nothing is running, so nothing is asked.
    w.app.ask_quit(&ctx);
    assert!(w.app.confirm.is_none());
}

#[test]
fn no_look_for_a_new_version_when_it_is_off() {
    let mut w = Window::new(four());
    (w.app.checked_on_start, w.app.prefs.look_for_updates) = (false, false);
    w.settle();
    assert!(w.app.checked_on_start && w.app.update_rx.is_none() && w.app.update.is_none());
}

#[test]
fn a_finished_file_that_has_gone_says_so_and_offers_to_fetch_it_again() {
    let d = std::env::temp_dir().join(format!("reidm-headless-gone-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.zip"), b"x").unwrap();
    let mut rows = vec![row(1, "a.zip", "Done", 1000), row(2, "b.zip", "Done", 1000)];
    rows[0].path = d.join("a.zip");
    rows[1].path = d.join("b.zip");
    let mut w = Window::new(rows);
    w.wait_for("File missing");
    assert_eq!(w.texts.iter().filter(|(t, _)| t == "File missing").count(), 1, "only the one that has gone");
    let at = w.at("b.zip");
    w.right_click(at);
    w.settle();
    assert!(!w.shows("Open file"));
    w.click(w.at("Download again"));
    assert!(w.app.confirm.is_none(), "there is nothing to lose by it");
    let _ = std::fs::remove_dir_all(&d);
}

/// A question of the window's stays behind the others unseen, unless something says that it is there;
/// and it must not take the keyboard from what the user is typing elsewhere.
#[test]
fn news_flashes_the_taskbar_and_never_takes_the_keyboard() {
    let failed = || crate::notify::Message { title: "Download failed".into(), body: "a.zip\nthe disk is full".into(), failed: true, ids: vec![1] };
    let done = || crate::notify::Message { title: "Download complete".into(), body: "a.zip".into(), failed: false, ids: vec![1] };
    let mut w = Window::new(four());
    w.focused = Some(false);
    for m in [failed(), done()] {
        w.app.fall_back(m);
        w.frame(Vec::new());
        let asks = w.commands.iter().filter(|c| matches!(c, egui::ViewportCommand::RequestUserAttention(_))).count();
        assert_eq!(asks, 1, "{:?}", w.commands);
        assert!(!w.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Focus)), "{:?}", w.commands);
        w.frame(Vec::new());
        assert!(w.commands.is_empty(), "once: {:?}", w.commands);
    }
    // The failure waits for somebody to read it.
    w.app.toast.as_mut().unwrap().until = Instant::now();
    w.settle();
    assert!(w.shows("the disk is full"));
    w.focused = Some(true);
    w.app.fall_back(done());
    w.settle();
    assert!(w.shows("the disk is full"), "and can be read then");
    w.app.toast.as_mut().unwrap().until = Instant::now();
    w.settle();
    assert!(!w.shows("the disk is full"));
}

#[test]
fn a_file_on_its_way_to_another_folder_says_how_far_it_is_and_can_be_stopped() {
    let mut w = Window::new(four());
    let mut items = four();
    let done = items.iter_mut().find(|i| i.status == Status::Done).expect("one of them is finished");
    done.moving = Some(reidm_core::Relocation::Running { to: "/media/disk".into(), percent: 40 });
    let name = done.file_name().to_string();
    w.show(items.clone());
    assert!(w.shows("Moving (40%)"));
    w.right_click(w.at(&name));
    assert!(w.shows("Stop moving") && !w.shows("Move to folder…"));
    w.key(Key::Escape);
    items.iter_mut().find(|i| i.moving.is_some()).unwrap().moving = Some(reidm_core::Relocation::Failed { error: "the disk is full".into() });
    w.show(items);
    assert!(w.shows("Not moved"));
    w.right_click(w.at(&name));
    assert!(w.shows("Move to folder…"));
}

#[test]
fn a_refused_certificate_is_shown_before_it_can_be_allowed() {
    let mut items = four();
    items[0].status = Status::Failed("the certificate of nas.lan has expired: the connection would not be safe".into());
    let id = items[0].id;
    let mut w = Window::new(items);
    w.app.open_props(id);
    w.settle();
    assert!(w.shows("Look at it…") && !w.shows("Allow this certificate for nas.lan"));
    w.app.props.as_mut().unwrap().certificate = Some(Some(Ok(serde_json::json!({ "host": "nas.lan", "sha256": "ab".repeat(32), "why": "has expired", "changed": false }))));
    w.settle();
    assert!(w.shows("Allow this certificate for nas.lan") && w.shows(&["ab"; 16].join(":")));
}

#[test]
fn a_new_version_is_fetched_and_opened_only_when_asked_and_only_when_it_can_be_checked() {
    use reidm_core::update::Way;
    let mut w = Window::new(four());
    // One file for whichever system this runs on.
    let name = if cfg!(windows) { "reIDM-setup-99.0.0.exe" } else if cfg!(target_os = "macos") { "reIDM-99.0.0-universal.dmg" } else { "reidm_99.0.0_amd64.deb" };
    let found = |digest: Option<String>| -> reidm_core::update::Release {
        serde_json::from_value(serde_json::json!({ "tag_name": "v99.0.0", "html_url": "https://example.invalid/r", "assets": [
            { "name": name, "browser_download_url": format!("https://example.invalid/{name}"), "size": 1000, "digest": digest } ] })).unwrap()
    };
    let offer = |way, digest: Option<String>, installer| UpdateOffer { version: "99.0.0".into(), release: Some(found(digest)), way, installer, dismissed: false, checking: false, error: None };
    let sum = || Some(format!("sha256:{}", "0".repeat(64)));

    w.app.update = Some(offer(Way::Installer, None, Installer::NotAsked));
    w.settle();
    assert!(w.shows("reIDM 99.0.0 is available") && w.shows("can't check this release's installer") && !w.shows("Download ("));
    w.app.update = Some(offer(Way::ByHand("Do it so."), sum(), Installer::NotAsked));
    w.settle();
    assert!(w.shows("Do it so.") && !w.shows("Download (") && w.shows("Release notes"));

    // The button fetches: from an address that isn't this project's, which is refused, and said.
    w.app.update = Some(offer(Way::Installer, sum(), Installer::NotAsked));
    w.settle();
    w.click(w.at("Download (1.0 KB)"));
    w.wait_for("not where this project's releases are");

    // Fetched, and changed since: not opened.
    let path = std::env::temp_dir().join(format!("reidm-installer-{}", std::process::id()));
    std::fs::write(&path, "something else").unwrap();
    w.app.update = Some(offer(Way::Installer, sum(), Installer::Ready(path.clone())));
    w.settle();
    assert!(w.shows("Downloaded and checked."));
    w.app.open_installer();
    w.settle();
    assert!(w.shows("has changed since"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_name_for_videos_is_shown_by_an_example() {
    let mut w = Window::new(four());
    w.app.open_options();
    w.settle();
    let s = serde_json::from_value(serde_json::json!({ "default_dir": "/d", "connections": 8, "video_name": "{artist} - {title}" })).unwrap();
    w.app.options.form = crate::options::OptionsForm::from_settings(&s);
    w.app.prefs.advanced_settings = true;
    w.app.options.tab = options_dialog::OptTab::Advanced;
    w.settle();
    assert!(w.shows("Such as: Blender Studio - Big Buck Bunny.mp4"), "{:?}", w.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    *w.app.options.form.more_text("video_name").unwrap() = "{artiste}".into();
    w.settle();
    assert!(w.shows("there is no {artiste}"));
}

#[test]
fn options_shows_the_video_tools_and_updates_them() {
    let mut w = Window::new(four());
    w.app.open_options();
    let tool = |name: &str, own: bool| serde_json::json!({ "name": name, "purpose": "", "own": own, "path": "/x", "version": "2026.12.12", "checked": 1_790_000_000, "error": own.then_some("GitHub did not answer") });
    w.settle();
    w.app.options.videos = serde_json::from_value(serde_json::json!({ "video_default": { "height": 0, "codec": "Any", "container": "" }, "video_metadata": true })).ok();
    w.app.options.tools.answer = serde_json::from_value(serde_json::json!({ "updating": false, "tools": [tool("yt-dlp", true), tool("ffmpeg", false)] })).ok();
    w.app.options.tab = options_dialog::OptTab::Downloads;
    w.settle();
    // Further down than the dialog is tall.
    w.frame(vec![Event::PointerMoved(w.at("Speed"))]);
    w.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, -400.0), modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Trackpad }]);
    for _ in 0..10 {
        w.settle();
    }
    assert!(w.shows("yt-dlp 2026.12.12 · looked for a newer one") && w.shows("ffmpeg 2026.12.12 · this computer's own"), "{:?}", w.texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    assert!(w.shows("yt-dlp: GitHub did not answer"));
    assert!(!w.shows("Getting the newest versions"));
    w.click(w.at("Update now"));
    assert!(w.shows("Getting the newest versions"));
}
