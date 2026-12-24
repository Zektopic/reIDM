//! The clipboard, on a thread of its own.
//!
//! Reading it waits for the program that put something there, which may be busy, or have yet to make
//! what it offered: the window must not stand still for that. And one thread for all of it: on Windows a
//! second one in the same program can have the clipboard opened as well, and what one of them empties the
//! other is still copying.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub use crate::worker::Reply;

/// How often the clipboard is looked at while it is watched.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How long the window waits, on its way out, for what was copied to be handed on to the desktop.
const HAND_OVER: Duration = Duration::from_millis(500);

/// What the thread works with; the tests have another.
pub trait Board: Send + 'static {
    fn text(&mut self) -> Option<String>;
    fn put_files(&mut self, files: &[PathBuf]) -> Result<(), String>;
    /// Whether something may have been copied since this was last asked.
    fn changed(&mut self) -> bool {
        true
    }
}

/// The system's clipboard, connected to at the first use. Kept from then on: on X11 the program that copied
/// serves every paste.
#[derive(Default)]
pub struct System {
    clip: Option<arboard::Clipboard>,
    #[cfg(windows)]
    seen: Option<u32>,
}

impl System {
    fn clip(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.clip.is_none() {
            self.clip = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        self.clip.as_mut().ok_or_else(|| "no clipboard".into())
    }
}

impl Board for System {
    fn text(&mut self) -> Option<String> {
        self.clip().ok()?.get_text().ok()
    }

    fn put_files(&mut self, files: &[PathBuf]) -> Result<(), String> {
        self.clip()?.set().file_list(files).map_err(|e| e.to_string())
    }

    /// Windows counts the changes, which can be read without opening the clipboard: the window's own copying
    /// and pasting (egui's, on its thread) then has it to itself nearly always.
    #[cfg(windows)]
    fn changed(&mut self) -> bool {
        // SAFETY: takes nothing, and returns a number.
        let now = unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        // 0: not allowed to know.
        self.seen.replace(now) != Some(now) || now == 0
    }
}

/// What the window does with an answer.
type Then<T, A> = Box<dyn FnOnce(&mut T, A) + Send>;

enum Ask<T> {
    Text(Then<T, String>),
    Files(Vec<PathBuf>, Then<T, Result<(), String>>),
    Watch(Option<fn(&mut T, Option<String>)>),
    Leave,
}

pub struct Clip<T> {
    asks: Option<Sender<Ask<T>>>,
    replies: Receiver<Reply<T>>,
    /// Closed when the thread has ended.
    ended: Receiver<()>,
}

impl<T: 'static> Clip<T> {
    /// `after` runs on the thread after each answer: to wake the window.
    pub fn start(mut board: impl Board, after: impl Fn() + Send + 'static) -> Clip<T> {
        let (asks, rx) = std::sync::mpsc::channel::<Ask<T>>();
        let (tx, replies) = std::sync::mpsc::channel::<Reply<T>>();
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let run = move || {
            let _end = end;
            let mut watching: Option<fn(&mut T, Option<String>)> = None;
            let mut last: Option<Option<String>> = None;
            let mut not_before = Instant::now();
            loop {
                let ask = match watching {
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    Some(_) => rx.recv_timeout(LOOK_EVERY),
                };
                let reply: Reply<T> = match ask {
                    Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Ask::Text(then)) => match board.text() {
                        Some(t) => Box::new(move |app: &mut T| then(app, t)),
                        None => continue,
                    },
                    Ok(Ask::Files(files, then)) => {
                        let r = board.put_files(&files);
                        Box::new(move |app: &mut T| then(app, r))
                    }
                    Ok(Ask::Leave) => {
                        not_before = Instant::now() + LOOK_EVERY;
                        continue;
                    }
                    Ok(Ask::Watch(w)) if w.is_none() || watching.is_some() => {
                        (watching, last) = (w, None);
                        continue;
                    }
                    look => {
                        if let Ok(Ask::Watch(w)) = look {
                            watching = w;
                        }
                        let (Some(tell), true) = (watching, Instant::now() >= not_before) else { continue };
                        if !board.changed() && last.is_some() {
                            continue;
                        }
                        let text = board.text();
                        if last.as_ref() == Some(&text) {
                            continue;
                        }
                        last = Some(text.clone());
                        Box::new(move |app: &mut T| tell(app, text))
                    }
                };
                if tx.send(reply).is_err() {
                    return;
                }
                after();
            }
        };
        let started = std::thread::Builder::new().name("reidm-clipboard".into()).spawn(run).is_ok();
        Clip { asks: started.then_some(asks), replies, ended }
    }

    fn ask(&self, a: Ask<T>) {
        if let Some(s) = &self.asks {
            let _ = s.send(a);
        }
    }

    /// The text on the clipboard, given to `then` at a later frame; not when there is none.
    pub fn text(&self, then: impl FnOnce(&mut T, String) + Send + 'static) {
        self.ask(Ask::Text(Box::new(then)));
    }

    /// Put `files` on the clipboard.
    pub fn put_files(&self, files: Vec<PathBuf>, then: impl FnOnce(&mut T, Result<(), String>) + Send + 'static) {
        self.ask(Ask::Files(files, Box::new(then)));
    }

    /// Have `tell` told what is on the clipboard, now and whenever that changes; `None` ends it.
    pub fn watch(&self, tell: Option<fn(&mut T, Option<String>)>) {
        self.ask(Ask::Watch(tell));
    }

    /// The window is about to copy something itself: leave the clipboard to it for a moment.
    pub fn leave(&self) {
        self.ask(Ask::Leave);
    }

    pub fn replies(&self) -> Vec<Reply<T>> {
        self.replies.try_iter().collect()
    }
}

impl<T> Drop for Clip<T> {
    fn drop(&mut self) {
        self.asks = None;
        let _ = self.ended.recv_timeout(HAND_OVER);
    }
}
