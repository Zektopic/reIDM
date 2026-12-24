//! The notification-area icon: reIDM keeps running there when the window is closed.
//!
//! Its menu: Show reIDM, Add URL…, Pause all, Resume all, the speed limiter, *When done ›*, and
//! Quit. The tooltip says what is downloading. A click on the icon shows the window (on macOS a
//! click opens the menu, as everywhere there).
//!
//! On Linux the icon is a StatusNotifierItem on D-Bus. Desktops without a host for those (GNOME
//! without the AppIndicator extension) show nothing at all, and a window that hid itself there
//! could not be found again, so reIDM looks for a host first and, without one, goes on as if it
//! had no tray: closing the window closes it.
//!
//! The menu's events arrive on another thread; they are passed to the window over a channel,
//! with a request to draw, so the window wakes up for them — even while hidden, when eframe still
//! runs `App::logic`. Hovering over the icon doesn't wake it.

use crate::i18n::{tr, trf};
use crate::prefs::TrayLook;
use crate::when_done::Action;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Show,
    AddUrl,
    PauseAll,
    ResumeAll,
    ToggleLimiter,
    WhenDone(Action),
    Quit,
}

impl Command {
    fn id(self) -> String {
        match self {
            Command::Show => "show".into(),
            Command::AddUrl => "add".into(),
            Command::PauseAll => "pause-all".into(),
            Command::ResumeAll => "resume-all".into(),
            Command::ToggleLimiter => "limiter".into(),
            Command::WhenDone(a) => format!("when-done-{}", a.wire()),
            Command::Quit => "quit".into(),
        }
    }

    fn from_id(id: &str) -> Option<Command> {
        Some(match id {
            "show" => Command::Show,
            "add" => Command::AddUrl,
            "pause-all" => Command::PauseAll,
            "resume-all" => Command::ResumeAll,
            "limiter" => Command::ToggleLimiter,
            "quit" => Command::Quit,
            _ => Command::WhenDone(Action::ALL.into_iter().find(|a| id.strip_prefix("when-done-") == Some(a.wire()))?),
        })
    }
}

/// What the icon's tooltip and menu show. The tray is only touched when this changes: on Linux
/// each change is a D-Bus message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub tooltip: String,
    /// The speed limiter: on, and the rate; `None` until the settings are known.
    pub limiter: Option<(bool, String)>,
    /// The *When done* choice; `None` when the service can't do it.
    pub when_done: Option<Action>,
    pub can_pause: bool,
    pub can_resume: bool,
}

/// The tooltip: what reIDM is doing, at a glance.
pub fn tooltip(running: usize, rate: &str) -> String {
    let downloading = trf("{n} downloading", &[("n", &running.to_string())]);
    match (running, rate) {
        (0, _) => "reIDM".into(),
        (_, "") => format!("reIDM — {downloading}"),
        _ => format!("reIDM — {downloading}, {rate}"),
    }
}

/// Whether this desktop can show a tray icon at all, found on a thread of its own (on Linux it
/// is a D-Bus round trip). The answer comes over the channel, with a request to draw.
pub fn probe(ctx: &egui::Context) -> Receiver<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    std::thread::Builder::new()
        .name("reidm-tray-probe".into())
        .spawn(move || {
            let _ = tx.send(host_present());
            ctx.request_repaint();
        })
        .ok();
    rx
}

/// Whether the desktop is set to dark: on Linux neither X11 nor Wayland says, but the desktop's
/// portal does. `None` when it doesn't answer or has no preference.
#[cfg(target_os = "linux")]
pub fn desktop_is_dark() -> Option<bool> {
    let conn = zbus::blocking::Connection::session().ok()?;
    let portal = zbus::blocking::Proxy::new(&conn, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings").ok()?;
    let v: zbus::zvariant::OwnedValue = portal.call("Read", &("org.freedesktop.appearance", "color-scheme")).ok()?;
    // A variant in a variant; 1 is dark, 2 is light, 0 no preference.
    let mut v: &zbus::zvariant::Value = &v;
    while let zbus::zvariant::Value::Value(inner) = v {
        v = inner;
    }
    match v {
        zbus::zvariant::Value::U32(1) => Some(true),
        zbus::zvariant::Value::U32(2) => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn host_present() -> bool {
    let ask = || -> zbus::Result<bool> {
        let conn = zbus::blocking::Connection::session()?;
        let watcher = zbus::blocking::Proxy::new(&conn, "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher")?;
        watcher.get_property::<bool>("IsStatusNotifierHostRegistered")
    };
    ask().unwrap_or(false)
}

#[cfg(any(windows, target_os = "macos"))]
fn host_present() -> bool {
    true
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn host_present() -> bool {
    false
}

pub struct Tray {
    _icon: TrayIcon,
    limiter: CheckMenuItem,
    when_menu: Submenu,
    when: Vec<(Action, CheckMenuItem)>,
    pause: MenuItem,
    resume: MenuItem,
    commands: Receiver<Command>,
    shown: Option<State>,
    /// When the tooltip was last set.
    tip_at: Option<Instant>,
    pub look: TrayLook,
}

/// An arrow into a tray, in one colour on nothing: `size` pixels each way, as RGBA.
fn plain(size: u32, colour: u8) -> Vec<u8> {
    let inside = |x: f32, y: f32| {
        let off = (x - 0.5).abs();
        let shaft = off < 0.085 && (0.06..0.5).contains(&y);
        let head = (0.40..0.70).contains(&y) && off < 0.29 * (0.70 - y) / 0.30;
        let tray = off < 0.42 && (0.82..0.94).contains(&y) || (0.30..0.42).contains(&off) && (0.62..0.94).contains(&y);
        shaft || head || tray
    };
    // Sixteen looks at each pixel make its edge.
    let at = |p: u32, k: u32| (p as f32 + (k as f32 + 0.5) / 4.0) / size as f32;
    (0..size * size)
        .flat_map(|i| {
            let hits = (0..16).filter(|k| inside(at(i % size, k % 4), at(i / size, k / 4))).count();
            [colour, colour, colour, (hits * 255 / 16) as u8]
        })
        .collect()
}

/// The icon for the notification area: small, as it is drawn small.
fn icon(look: TrayLook) -> Result<tray_icon::Icon, String> {
    if look != TrayLook::Colour {
        let size = if cfg!(windows) { 32 } else { 64 };
        return tray_icon::Icon::from_rgba(plain(size, if look == TrayLook::White { 255 } else { 0 }), size, size).map_err(|e| e.to_string());
    }
    #[cfg(windows)]
    const PNG: &[u8] = include_bytes!("../../../packaging/icon/reidm-32.png");
    #[cfg(not(windows))]
    const PNG: &[u8] = include_bytes!("../../../packaging/icon/reidm-64.png");
    let (rgba, w, h) = crate::decode_png(PNG).ok_or("the tray icon image is damaged")?;
    tray_icon::Icon::from_rgba(rgba, w, h).map_err(|e| e.to_string())
}

impl Tray {
    /// Put the icon in the notification area. Call on the window's thread (macOS requires it).
    pub fn new(ctx: &egui::Context, look: TrayLook) -> Result<Tray, String> {
        let item = |c: Command, text: &str| MenuItem::with_id(c.id(), text, true, None);
        let show = item(Command::Show, tr("Show reIDM"));
        let add = item(Command::AddUrl, tr("Add URL…"));
        let pause = item(Command::PauseAll, tr("Pause all"));
        let resume = item(Command::ResumeAll, tr("Resume all"));
        let limiter = CheckMenuItem::with_id(Command::ToggleLimiter.id(), tr("Speed limiter"), true, false, None);
        let when: Vec<(Action, CheckMenuItem)> = Action::ALL.into_iter().map(|a| (a, CheckMenuItem::with_id(Command::WhenDone(a).id(), a.label(), true, a == Action::None, None))).collect();
        let when_menu = Submenu::new(tr("When done"), false);
        for (_, c) in &when {
            when_menu.append(c).map_err(|e| e.to_string())?;
        }
        let quit = item(Command::Quit, tr("Quit reIDM"));
        let menu = Menu::new();
        menu.append_items(&[&show, &add, &PredefinedMenuItem::separator(), &pause, &resume, &limiter, &when_menu, &PredefinedMenuItem::separator(), &quit]).map_err(|e| e.to_string())?;

        let (tx, commands) = std::sync::mpsc::channel();
        install_handlers(tx, ctx.clone());
        // A name of its own: the library's default holds the process number, and KDE, which
        // remembers "always hidden" and "always shown" by it, forgot the choice at every start.
        let image = icon(look)?;
        let icon = TrayIconBuilder::new()
            .with_id("reidm")
            .with_menu(Box::new(menu))
            .with_tooltip("reIDM")
            .with_menu_on_left_click(cfg!(target_os = "macos"));
        // macOS draws a plain one in the menu bar's own colour.
        #[cfg(target_os = "macos")]
        let icon = if look == TrayLook::Colour { icon.with_icon(image) } else { icon.with_icon_templated(image) };
        #[cfg(not(target_os = "macos"))]
        let icon = icon.with_icon(image);
        let icon = icon.build().map_err(|e| e.to_string())?;
        Ok(Tray { _icon: icon, limiter, when_menu, when, pause, resume, commands, shown: None, tip_at: None, look })
    }

    /// What was chosen in the menu since the last look.
    pub fn commands(&self) -> Vec<Command> {
        self.commands.try_iter().collect()
    }

    /// Bring the tooltip and menu up to date; nothing happens when nothing changed. How long until the rest
    /// can follow, when the tooltip is too new to be set again: on Windows Explorer answers for each, and a
    /// busy one holds the window up.
    pub fn show_state(&mut self, s: &State) -> Option<Duration> {
        let mut s = s.clone();
        let old = self.shown.as_ref().map(|o| o.tooltip.clone());
        let wait = tip_waits(self.tip_at, Instant::now()).filter(|_| old.as_ref().is_some_and(|o| *o != s.tooltip));
        if let (Some(_), Some(old)) = (wait, &old) {
            s.tooltip.clone_from(old);
        }
        if self.shown.as_ref() == Some(&s) {
            return wait;
        }
        if old.as_ref() != Some(&s.tooltip) {
            let _ = self._icon.set_tooltip(Some(&s.tooltip));
            self.tip_at = Some(Instant::now());
        }
        match &s.limiter {
            Some((on, rate)) => {
                self.limiter.set_enabled(true);
                self.limiter.set_checked(*on);
                self.limiter.set_text(if rate.is_empty() { tr("Speed limiter").to_string() } else { trf("Speed limiter ({rate})", &[("rate", rate)]) });
            }
            None => self.limiter.set_enabled(false),
        }
        self.when_menu.set_enabled(s.when_done.is_some());
        for (a, item) in &self.when {
            item.set_checked(s.when_done == Some(*a));
        }
        self.pause.set_enabled(s.can_pause);
        self.resume.set_enabled(s.can_resume);
        self.shown = Some(s);
        wait
    }
}

/// How often the tooltip is set at most.
const TIP_EVERY: Duration = Duration::from_secs(5);

fn tip_waits(last: Option<Instant>, now: Instant) -> Option<Duration> {
    last.and_then(|t| (t + TIP_EVERY).checked_duration_since(now)).filter(|d| !d.is_zero())
}

impl Drop for Tray {
    fn drop(&mut self) {
        // The handlers hold the window's context; they go with the icon.
        MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    }
}

fn install_handlers(tx: Sender<Command>, ctx: egui::Context) {
    let (tx2, ctx2) = (tx.clone(), ctx.clone());
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if let Some(c) = Command::from_id(&e.id.0) {
            let _ = tx.send(c);
            ctx.request_repaint();
        }
    }));
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        let show = match e {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => !cfg!(target_os = "macos"),
            TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => true,
            // Hovering: nothing to do, so no reason to wake the window.
            _ => false,
        };
        if show {
            let _ = tx2.send(Command::Show);
            ctx2.request_repaint();
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tooltip_is_set_every_five_seconds_at_most() {
        let t = Instant::now();
        assert_eq!(tip_waits(None, t), None);
        assert_eq!(tip_waits(Some(t), t + Duration::from_secs(2)), Some(Duration::from_secs(3)));
        assert_eq!(tip_waits(Some(t), t + Duration::from_secs(5)), None);
    }

    #[test]
    fn every_command_survives_its_menu_id() {
        let mut all = vec![Command::Show, Command::AddUrl, Command::PauseAll, Command::ResumeAll, Command::ToggleLimiter, Command::Quit];
        all.extend(Action::ALL.map(Command::WhenDone));
        for c in all {
            assert_eq!(Command::from_id(&c.id()), Some(c), "{}", c.id());
        }
        assert_eq!(Command::from_id("when-done-reboot"), None);
        assert_eq!(Command::from_id("something else"), None);
    }

    #[test]
    fn the_plain_icon_is_a_shape_in_one_colour() {
        let i = plain(32, 255);
        assert_eq!(i.len(), 32 * 32 * 4);
        let alpha = |x: usize, y: usize| i[(y * 32 + x) * 4 + 3];
        assert_eq!((alpha(16, 6), alpha(16, 28), alpha(1, 1), alpha(6, 8)), (255, 255, 0, 0), "the arrow, the tray, and nothing around them");
        assert!(i.chunks(4).all(|p| p[..3] == [255; 3]));
    }

    #[test]
    fn the_tooltip_says_what_is_going_on() {
        assert_eq!(tooltip(0, ""), "reIDM");
        assert_eq!(tooltip(1, ""), "reIDM — 1 downloading");
        assert_eq!(tooltip(3, "2.4 MB/s"), "reIDM — 3 downloading, 2.4 MB/s");
    }
}
