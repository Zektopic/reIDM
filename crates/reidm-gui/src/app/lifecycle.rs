//! What the window does whether or not it is showing: take in the service's news, tell the
//! user about finished and failed downloads, run the tray icon, follow *When done*, and decide
//! what closing the window means.
//!
//! eframe calls `App::logic` before every frame and also while the window is hidden in the
//! tray (when something asks for a repaint), so all of this lives there rather than in `ui`.

use super::*;
use crate::notify::{self, OnFinish};
use crate::taskbar;
use crate::tray::{self, Tray};

impl App {
    pub(super) fn run_logic(&mut self, ctx: &egui::Context) {
        self.drawing.drawn(ctx);
        if let Some(s) = self.poller.rx.try_iter().last() {
            self.snap = s;
            self.note_completions();
            if let Some(b) = &mut self.taskbar {
                b.show(taskbar::progress(&running(&self.snap)));
            }
        }
        for r in self.cmd.replies() {
            r(self);
        }
        if let Some(s) = &self.snap.service.settings {
            self.vm.sort_as(s);
            if matches!(self.view, View::Category(Category::Own(i)) if i >= self.vm.types().own().count()) {
                self.view = View::Category(Category::All);
            }
        }
        // Here rather than in `ui`: the tray's tooltip needs the counts while the window is
        // hidden. It costs a comparison when nothing changed.
        if self.vm.update(&self.snap, self.view, &self.search, self.sort, self.desc) && !self.selected.is_empty() {
            // What the category or the search no longer shows is no longer selected: Remove would
            // take downloads along that nobody sees.
            let shown: HashSet<u64> = self.vm.ids(&self.snap).collect();
            self.selected.retain(|id| shown.contains(id));
        }
        self.show_title(ctx);
        self.poll_update();
        self.poll_grab();
        self.poll_refresh();
        self.poll_notifications();
        self.poll_picker();
        // One check shortly after launch, so a new release is noticed without the user going
        // looking. It is a single GET to api.github.com and reports nothing back to us.
        if !self.checked_on_start && self.snap.connected {
            self.checked_on_start = true;
            // The installer this version came with, if reIDM fetched it.
            std::thread::spawn(|| reidm_core::update::clean(&crate::prefs::data_dir(), env!("CARGO_PKG_VERSION")));
            if self.prefs.look_for_updates {
                self.check_for_updates();
            }
        }
        self.tray_logic(ctx);
        self.when_done_logic(ctx);
        self.browser_links_logic(ctx);
        self.outside_logic();
        self.clipboard_logic();
        #[cfg(windows)]
        self.come_forward(ctx);
        self.ask_for_attention(ctx);
        crate::model::RATE_IN_BITS.store(self.prefs.speed_in_bits, std::sync::atomic::Ordering::Relaxed);
        self.handle_close(ctx);

        // Poll as often as what is on screen deserves.
        let (focused, minimized) = ctx.input(|i| (i.viewport().focused.unwrap_or(true), i.viewport().minimized.unwrap_or(false)));
        let busy = self.vm.counts.running > 0 || self.snap.total_rate > 0.0;
        self.poller.pace.set(Pace::for_window(busy, focused, minimized || self.hidden));
    }

    // ── the tray ─────────────────────────────────────────────────────────

    fn tray_logic(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.tray_probe {
            if let Ok(found) = rx.try_recv() {
                self.tray_available = Some(found);
                self.tray_probe = None;
            }
        }
        // The icon follows Options › General, at once.
        let want = self.prefs.tray && self.tray_available == Some(true);
        if want && self.tray.is_none() && !self.tray_failed {
            match Tray::new(ctx, self.prefs.tray_look) {
                Ok(t) => self.tray = Some(t),
                Err(e) => {
                    // Carry on without one; closing then closes, as with no tray at all.
                    self.tray_failed = true;
                    self.toast(format!("Could not show reIDM's icon in the notification area: {e}"));
                }
            }
        } else if self.tray.as_ref().is_some_and(|t| !want || t.look != self.prefs.tray_look) {
            // Another look is another icon, made at the next frame.
            self.tray = None;
            if self.hidden {
                self.show_window(ctx);
            }
        }
        let Some(t) = &self.tray else { return };
        let commands = t.commands();
        for c in commands {
            match c {
                tray::Command::Show => self.show_window(ctx),
                tray::Command::AddUrl => {
                    self.show_window(ctx);
                    self.open_add();
                }
                tray::Command::PauseAll => self.stop_all(),
                tray::Command::ResumeAll => self.start_all(),
                tray::Command::ToggleLimiter => {
                    // With no rate chosen yet this opens the limiter, which has to be seen.
                    if self.known_settings().is_none_or(|s| !s.limit_enabled && s.speed_limit == 0) {
                        self.show_window(ctx);
                    }
                    self.toggle_limiter();
                }
                tray::Command::WhenDone(a) => self.set_when_done(a),
                tray::Command::Quit => self.ask_quit(ctx),
            }
        }
        let c = &self.vm.counts;
        let state = tray::State {
            // The speed is in the window as well: only without one is it worth a new text every few seconds.
            tooltip: tray::tooltip(c.running, &if self.hidden { rate_human(self.snap.total_rate) } else { String::new() }),
            limiter: self.snap.service.settings.as_ref().map(|s| (s.limit_enabled, if s.speed_limit > 0 { rate_human(s.speed_limit as f64) } else { String::new() })),
            when_done: self.snap.service.when_done.map(|w| w.action),
            can_pause: c.running + c.waiting > 0,
            can_resume: c.paused + c.failed > 0,
        };
        if let Some(later) = self.tray.as_mut().and_then(|t| t.show_state(&state)) {
            ctx.request_repaint_after(later);
        }
    }

    /// What is downloading, in the window's title: on the taskbar and in Alt+Tab.
    fn show_title(&mut self, ctx: &egui::Context) {
        let title = window_title(&running(&self.snap));
        if title != self.title {
            self.title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// Hide the window in the notification area.
    fn hide_window(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        match &self.front {
            Some(f) => f.hide(),
            None => ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)),
        }
    }

    /// The window comes up by itself, with something the user should see: in front of the others, but
    /// without the keyboard, which stays with what they are typing in.
    pub(super) fn come_up_by_itself(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        self.attention = true;
        match &self.front {
            Some(f) => {
                f.show_quietly();
                ctx.request_repaint();
            }
            None => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            }
        }
    }

    /// Bring the window back from the tray, or from being minimised, to the front.
    pub(super) fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        match &self.front {
            Some(f) => f.show(),
            None => ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true)),
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        // On Windows that command is a press of Alt made up for every program to see, which others take
        // for a push-to-talk or mute key. It is asked for by its own call there, once the window is shown.
        if cfg!(windows) {
            self.forward = 2;
            ctx.request_repaint();
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    /// Windows: the window has been shown again, and is to be in front.
    #[cfg(windows)]
    fn come_forward(&mut self, ctx: &egui::Context) {
        if self.forward == 0 {
            return;
        }
        self.forward -= 1;
        ctx.request_repaint();
        if self.forward == 0 && !Self::focused(ctx) && !self.front.as_ref().is_some_and(|f| f.come_forward()) {
            self.attention = true;
        }
    }

    /// What closing (or minimising) the window means: into the tray when there is one, else
    /// closed, with a word the first time that downloads carry on.
    fn handle_close(&mut self, ctx: &egui::Context) {
        let (close, minimized) = ctx.input(|i| (i.viewport().close_requested(), i.viewport().minimized.unwrap_or(false)));
        if close && !self.quitting {
            if self.tray.is_some() && self.prefs.close_to_tray && !self.stays_put {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.prefs.tray_notified {
                    self.hide_window(ctx);
                } else {
                    self.confirm = Some(Confirm::Close { tray: true });
                }
            } else if !self.prefs.close_explained && self.snap.connected {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm = Some(Confirm::Close { tray: false });
            }
        }
        // On being minimised, not while it is: the frame that brings the window back still finds
        // it minimised, and hid it again.
        let now_minimized = minimized && !self.was_minimized;
        self.was_minimized = minimized;
        if now_minimized && !self.hidden && self.tray.is_some() && self.prefs.minimize_to_tray && !self.stays_put {
            self.hide_window(ctx);
        }
    }

    /// *Quit*: everything, the service too. Asks first when that stops downloads, and the first
    /// time also says that the browser starts reIDM again, where it does.
    pub(super) fn ask_quit(&mut self, ctx: &egui::Context) {
        let running = self.vm.counts.running;
        if running == 0 && !self.quit_unexplained() {
            return self.quit_completely(ctx);
        }
        self.show_window(ctx);
        self.confirm_quit();
    }

    pub(super) fn confirm_quit(&mut self) {
        self.until_opened = self.prefs.quit_until_opened;
        self.confirm = Some(Confirm::Quit(self.vm.counts.running));
    }

    pub(super) fn quit_unexplained(&self) -> bool {
        !self.prefs.quit_explained && self.snap.service.extension.is_some()
    }

    /// Close the window itself, even with a tray to close into.
    pub(super) fn close_window(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// The one-time word on closing, answered: into the tray, or closed.
    pub(super) fn closed_explained(&mut self, ctx: &egui::Context, tray: bool) {
        self.prefs.close_explained = true;
        if tray {
            self.prefs.tray_notified = true;
            self.prefs.save();
            self.hide_window(ctx);
        } else {
            self.prefs.save();
            self.close_window(ctx);
        }
    }

    // ── finished and failed downloads ────────────────────────────────────

    /// Notice downloads that have just finished or failed, and say so the way Options › General
    /// asks.
    fn note_completions(&mut self) {
        if !self.snap.connected || self.snap.rev == self.noted_rev {
            return;
        }
        self.noted_rev = self.snap.rev;
        let snap = self.snap.clone();
        let mut events = self.watch.update(snap.items.iter().map(|a| a.as_ref()), now_secs());
        let finished = events.iter().filter_map(|e| if let notify::Event::Finished(id) = e { snap.item(*id) } else { None });
        for id in crate::opens::now(finished, &self.prefs.open_types, |id| self.open_when_done.contains(&id)) {
            self.open_when_done.remove(&id);
            self.action(id, "open");
        }
        self.open_when_done.retain(|id| snap.index.contains_key(id));
        // A sound: one for the batch, a failure's when any failed.
        if events.iter().any(|e| matches!(e, notify::Event::Failed(_))) {
            crate::sound::play(&self.prefs.sound_failed, true);
        } else if !events.is_empty() {
            crate::sound::play(&self.prefs.sound_done, false);
        }
        self.completed.retain(|id| snap.index.contains_key(id));
        self.selected.retain(|id| snap.index.contains_key(id));
        if !self.prefs.notify_failures {
            events.retain(|e| matches!(e, notify::Event::Finished(_)));
        }
        if events.is_empty() {
            return;
        }
        let name = |id: u64| snap.item(id).map(|i| i.file_name().to_string());
        let why = |id: u64| match snap.item(id).map(|i| &i.status) {
            Some(Status::Failed(e)) => Some(e.clone()),
            _ => None,
        };
        match self.prefs.on_finish(self.tray.is_some()) {
            OnFinish::Nothing => {}
            OnFinish::Dialog => {
                for m in notify::messages(&events, name, why) {
                    self.fall_back(m);
                }
            }
            OnFinish::Notification => {
                for m in notify::messages(&events, name, why) {
                    // A D-Bus or WinRT round trip: not on the window's thread. The answer
                    // comes back to `poll_notifications`.
                    let (tx, rx) = std::sync::mpsc::channel();
                    let (msg, ctx) = (m.clone(), self.ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(notify::show(&msg));
                        ctx.request_repaint();
                    });
                    self.notifying.push((m, rx));
                }
            }
        }
    }

    /// A notification that couldn't be shown is said in the window instead: the *Download
    /// complete* window for finished downloads, a message for failed ones.
    pub(super) fn fall_back(&mut self, m: notify::Message) {
        if m.failed {
            self.news(format!("{}: {}", m.title, m.body.replace('\n', " — ")));
        } else {
            for id in m.ids {
                if !self.completed.contains(&id) {
                    self.completed.push(id);
                    self.attention = true;
                }
            }
        }
    }

    fn poll_notifications(&mut self) {
        let mut i = 0;
        while i < self.notifying.len() {
            match self.notifying[i].1.try_recv() {
                Ok(Ok(())) => {
                    self.notifying.swap_remove(i);
                }
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let (m, _) = self.notifying.swap_remove(i);
                    self.fall_back(m);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => i += 1,
            }
        }
    }
}

fn running(snap: &Snapshot) -> Vec<&Item> {
    snap.items.iter().filter(|i| i.status == Status::Running).map(|i| i.as_ref()).collect()
}

/// `37% ubuntu.iso - reIDM`, `3 downloading, 41% - reIDM`, or the name alone.
fn window_title(running: &[&Item]) -> String {
    let part = if let taskbar::Progress::Percent(n) = taskbar::progress(running) { Some(format!("{n}%")) } else { None };
    let downloading = |n: usize| crate::i18n::trf("{n} downloading", &[("n", &n.to_string())]);
    match (running, part) {
        ([], _) => "reIDM".into(),
        ([one], Some(p)) => format!("{p} {} - reIDM", one.file_name()),
        ([one], None) => format!("{} - reIDM", one.file_name()),
        (many, Some(p)) => format!("{}, {p} - reIDM", downloading(many.len())),
        (many, None) => format!("{} - reIDM", downloading(many.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::row;

    #[test]
    fn the_title_says_how_far_the_downloads_are() {
        let (a, mut b) = (row(1, "ubuntu.iso", "Running", 379), row(2, "b.zip", "Running", 999));
        assert_eq!(window_title(&[]), "reIDM");
        assert_eq!(window_title(&[&a]), "37% ubuntu.iso - reIDM");
        assert_eq!(window_title(&[&a, &b]), "2 downloading, 68% - reIDM", "never rounded up to a 100% that isn't true");
        b.size = None;
        assert_eq!(window_title(&[&b]), "b.zip - reIDM", "a size nobody knows");
        assert_eq!(window_title(&[&a, &b]), "2 downloading, 37% - reIDM");
    }
}
