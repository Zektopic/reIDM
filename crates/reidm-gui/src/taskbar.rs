//! How far the downloads are, on the program's button in the taskbar or dock: Windows' taskbar,
//! and on Linux the docks that listen for Unity's launcher signal (Ubuntu's, KDE's, Dash to
//! Dock). macOS has the window's title only.

use crate::model::Item;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Nothing is downloading.
    Nothing,
    /// Something is, of a size nobody knows.
    Unknown,
    Percent(u8),
}

/// How far the running downloads are, all together: of those whose size is known.
pub fn progress(running: &[&Item]) -> Progress {
    if running.is_empty() {
        return Progress::Nothing;
    }
    let (done, size) = running.iter().filter_map(|i| i.size.map(|s| (i.downloaded.min(s), s))).fold((0u64, 0u64), |a, b| (a.0 + b.0, a.1 + b.1));
    // Whole percents, rounded down: it changes a hundred times at most, and never says 100
    // while there is something left.
    if size > 0 { Progress::Percent((done as f64 * 100.0 / size as f64) as u8) } else { Progress::Unknown }
}

pub struct Taskbar(imp::Button);

impl Taskbar {
    /// The button of the window being made; `None` where there is nothing to show it on.
    pub fn of(cc: &eframe::CreationContext<'_>) -> Option<Taskbar> {
        imp::Button::of(cc).map(Taskbar)
    }

    pub fn show(&mut self, p: Progress) {
        self.0.show(p);
    }

    /// Bring the window to the front, on Windows. False where it doesn't let this program.
    #[cfg(windows)]
    pub fn come_forward(&self) -> bool {
        self.0.come_forward()
    }
}

/// This program was just started by the user, and hands over to the window that is open already: Windows
/// lets that one come to the front only when this one, which could, says so.
pub fn let_others_come_forward() {
    #[cfg(windows)]
    // SAFETY: takes a number, and changes nothing but that permission.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY) };
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Progress;
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, Sender};
    use zbus::zvariant::Value;

    /// A thread that keeps the connection: a dock forgets what a program that has gone said, so
    /// the progress goes with the window.
    pub struct Button {
        to: Sender<Progress>,
        shown: Progress,
    }

    impl Button {
        pub fn of(_cc: &eframe::CreationContext<'_>) -> Option<Button> {
            let (to, from) = std::sync::mpsc::channel();
            std::thread::Builder::new().name("reidm-dock".into()).spawn(move || say(from)).ok()?;
            Some(Button { to, shown: Progress::Nothing })
        }

        pub fn show(&mut self, p: Progress) {
            if self.shown != p {
                self.shown = p;
                let _ = self.to.send(p); // the thread ends where there is no session bus
            }
        }
    }

    fn say(from: Receiver<Progress>) -> Option<()> {
        let mut conn: Option<zbus::blocking::Connection> = None;
        while let Ok(p) = from.recv() {
            let conn = match &mut conn {
                Some(c) => c,
                none => none.insert(zbus::blocking::Connection::session().ok()?),
            };
            let (part, visible) = match p {
                Progress::Percent(n) => (f64::from(n) / 100.0, true),
                _ => (0.0, false),
            };
            let what = HashMap::from([("progress", Value::from(part)), ("progress-visible", Value::from(visible))]);
            // The program by its desktop entry's name, as the .deb installs it.
            let _ = conn.emit_signal(None::<&str>, "/com/canonical/unity/launcherentry/reidm", "com.canonical.Unity.LauncherEntry", "Update", &("application://reidm.desktop", what));
        }
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::Progress;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL};

    pub struct Button {
        list: ITaskbarList3,
        window: HWND,
    }

    impl Button {
        pub fn of(cc: &eframe::CreationContext<'_>) -> Option<Button> {
            let RawWindowHandle::Win32(h) = cc.window_handle().ok()?.as_raw() else { return None };
            // SAFETY: on the window's own thread, where winit has started COM to take dropped
            // files; without that the call fails and there is no progress.
            let list: ITaskbarList3 = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }.ok()?;
            // SAFETY: the interface just made, on the thread it was made on.
            unsafe { list.HrInit() }.ok()?;
            Some(Button { list, window: HWND(h.hwnd.get() as *mut _) })
        }

        pub fn come_forward(&self) -> bool {
            // SAFETY: as in `show`.
            unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.window) }.as_bool()
        }

        /// Said again each time, changed or not: a window that comes back from the notification
        /// area has a new button, which knows nothing of it.
        pub fn show(&mut self, p: Progress) {
            let state = match p {
                Progress::Nothing => TBPF_NOPROGRESS,
                Progress::Unknown => TBPF_INDETERMINATE,
                Progress::Percent(_) => TBPF_NORMAL,
            };
            // SAFETY: the window lives as long as the program does, and a handle that has gone
            // is refused, not followed.
            unsafe {
                let _ = self.list.SetProgressState(self.window, state);
                if let Progress::Percent(n) = p {
                    let _ = self.list.SetProgressValue(self.window, n.into(), 100);
                }
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub enum Button {}

    impl Button {
        pub fn of(_cc: &eframe::CreationContext<'_>) -> Option<Button> {
            None
        }

        pub fn show(&mut self, _p: super::Progress) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::row;

    #[test]
    fn progress_is_of_what_has_a_size() {
        let (a, mut b) = (row(1, "a", "Running", 999), row(2, "b", "Running", 0));
        assert_eq!(progress(&[]), Progress::Nothing);
        assert_eq!(progress(&[&a]), Progress::Percent(99), "not 100 before it is");
        assert_eq!(progress(&[&a, &b]), Progress::Percent(49));
        b.size = None;
        assert_eq!((progress(&[&a, &b]), progress(&[&b])), (Progress::Percent(99), Progress::Unknown));
        b.size = Some(0);
        assert_eq!(progress(&[&b]), Progress::Unknown, "an empty file");
    }
}
