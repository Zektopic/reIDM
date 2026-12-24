//! Hiding the window, and bringing it up again without taking the keyboard, by the system's own calls.
//!
//! The toolkit has one way to show a window, and on Windows and macOS that also hands it the
//! keyboard: a link copied while somebody types, or the countdown to a shutdown, took the next
//! letters, and a space pressed a button. So there the window is hidden and shown from here, and
//! the toolkit isn't told. It looks at the window itself when it wants to know (`IsWindowVisible`,
//! `isVisible`), and what it keeps for itself, that the window is one that shows, is true whenever
//! there is a window to be seen.
//!
//! Elsewhere it is the window manager that says who gets the keyboard, and the toolkit's way stays.

use eframe::CreationContext;

pub struct Front {
    window: Option<imp::Window>,
    /// What was asked for, for the tests, which have no window.
    #[cfg(test)]
    pub asked: std::cell::RefCell<Vec<&'static str>>,
}

impl Front {
    /// The window being made; `None` where the system leaves nothing to do here.
    pub fn of(cc: &CreationContext<'_>) -> Option<Front> {
        Some(Front {
            window: Some(imp::Window::of(cc)?),
            #[cfg(test)]
            asked: Default::default(),
        })
    }

    #[cfg(test)]
    pub fn without_a_window() -> Front {
        Front { window: None, asked: Default::default() }
    }

    fn window(&self, _what: &'static str) -> Option<&imp::Window> {
        #[cfg(test)]
        self.asked.borrow_mut().push(_what);
        self.window.as_ref()
    }

    pub fn hide(&self) {
        if let Some(w) = self.window("hide") {
            w.hide();
        }
    }

    /// In front of the other windows, while the keyboard stays with the one that has it.
    pub fn show_quietly(&self) {
        if let Some(w) = self.window("show quietly") {
            w.show_quietly();
        }
    }

    /// As the user asked for it: to be brought forward next.
    pub fn show(&self) {
        if let Some(w) = self.window("show") {
            w.show();
        }
    }

    /// To the front, with the keyboard. False where Windows doesn't let this program.
    #[cfg(windows)]
    pub fn come_forward(&self) -> bool {
        self.window("come forward").is_some_and(|w| w.come_forward())
    }
}

#[cfg(windows)]
mod imp {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA, SW_SHOWNOACTIVATE,
    };

    // SAFETY, for every call below: plain calls on the window's own thread. The window lives as long
    // as the program does, and a handle that has gone is refused, not followed.
    pub struct Window(HWND);

    impl Window {
        pub fn of(cc: &super::CreationContext<'_>) -> Option<Window> {
            let RawWindowHandle::Win32(h) = cc.window_handle().ok()?.as_raw() else { return None };
            Some(Window(HWND(h.hwnd.get() as *mut _)))
        }

        fn minimised(&self) -> bool {
            unsafe { IsIconic(self.0) }.as_bool()
        }

        pub fn hide(&self) {
            let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
        }

        pub fn show_quietly(&self) {
            // SW_SHOWNOACTIVATE brings a minimised window back, but takes a maximised one down to
            // its former size; SW_SHOWNA leaves either as it is.
            let _ = unsafe { ShowWindow(self.0, if self.minimised() { SW_SHOWNOACTIVATE } else { SW_SHOWNA }) };
            // Above the others without being made active: on top of all for a moment, and then an
            // ordinary window again, which stays where it was put.
            for place in [HWND_TOPMOST, HWND_NOTOPMOST] {
                let _ = unsafe { SetWindowPos(self.0, Some(place), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
            }
        }

        pub fn show(&self) {
            let _ = unsafe { ShowWindow(self.0, if self.minimised() { SW_RESTORE } else { SW_SHOW }) };
        }

        pub fn come_forward(&self) -> bool {
            unsafe { SetForegroundWindow(self.0) }.as_bool()
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSView, NSWindow};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub struct Window(Retained<NSWindow>);

    impl Window {
        pub fn of(cc: &super::CreationContext<'_>) -> Option<Window> {
            let RawWindowHandle::AppKit(h) = cc.window_handle().ok()?.as_raw() else { return None };
            // SAFETY: the toolkit's own view, alive while its handle is borrowed, on the main thread,
            // where the program's windows are made.
            let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
            view.window().map(Window)
        }

        pub fn hide(&self) {
            self.0.orderOut(None);
        }

        pub fn show_quietly(&self) {
            if self.0.isMiniaturized() {
                self.0.deminiaturize(None);
            }
            self.0.orderFrontRegardless();
        }

        pub fn show(&self) {
            self.0.makeKeyAndOrderFront(None);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub enum Window {}

    impl Window {
        pub fn of(_cc: &super::CreationContext<'_>) -> Option<Window> {
            None
        }

        pub fn hide(&self) {}

        pub fn show_quietly(&self) {}

        pub fn show(&self) {}
    }
}
