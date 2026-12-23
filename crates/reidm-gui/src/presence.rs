//! Whether the files of finished downloads are still there. Looked at when their rows are on
//! screen, now and then, on a thread of its own: a network drive that doesn't answer holds up only
//! that thread, and the rows then say what they said.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

const AGAIN: Duration = Duration::from_secs(30);
/// A file that is taken away as it arrives is a security program's doing more often than not, so
/// one that has just finished is looked at more often.
const JUST_FINISHED: Duration = Duration::from_secs(10);
const JUST: u64 = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// Deleted, moved or renamed.
    Later,
    /// Within a minute of finishing.
    AtOnce,
}

impl Gone {
    pub fn why(self) -> &'static str {
        match self {
            Gone::Later => "The file was moved, renamed or deleted. Download again fetches it once more.",
            Gone::AtOnce if cfg!(windows) => "The file went away within a minute of finishing. A security program may have removed it: look in Windows Security › Protection history, or in your antivirus, before you download it again.",
            Gone::AtOnce => "The file went away within a minute of finishing. If you didn't move it, a security program may have removed it: look there before you download it again.",
        }
    }
}

struct Seen {
    path: PathBuf,
    /// When it was last looked at; `None` while the answer is awaited.
    at: Option<Instant>,
    gone: Option<Gone>,
}

pub struct Files {
    seen: HashMap<u64, Seen>,
    ask: Sender<(u64, PathBuf)>,
    answers: Receiver<(u64, PathBuf, bool)>,
}

/// Whether the file is missing for certain. With its folder missing too, its drive is most
/// likely not connected, and nothing is said.
pub fn missing(path: &Path) -> bool {
    let not_there = |p: &Path| p.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    not_there(path) && path.parent().is_some_and(Path::is_dir)
}

impl Files {
    pub fn start(ctx: egui::Context) -> Files {
        let (ask, asked) = std::sync::mpsc::channel::<(u64, PathBuf)>();
        let (tx, answers) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("reidm-files".into()).spawn(move || {
            for (id, path) in asked {
                let gone = missing(&path);
                if tx.send((id, path, gone)).is_err() {
                    return;
                }
                if gone {
                    ctx.request_repaint();
                }
            }
        });
        Files { seen: HashMap::new(), ask, answers }
    }

    /// Whether the finished download `id`, saved as `path`, has lost its file, as far as is known;
    /// and look again when it is time.
    pub fn gone(&mut self, ctx: &egui::Context, id: u64, path: &Path, finished_at: Option<u64>, now: u64) -> Option<Gone> {
        let just = finished_at.is_some_and(|t| now.saturating_sub(t) < JUST);
        for (id, path, gone) in self.answers.try_iter() {
            if let Some(s) = self.seen.get_mut(&id).filter(|s| s.path == path) {
                s.at = Some(Instant::now());
                // What was noticed first stays true, however long ago that was.
                s.gone = gone.then(|| s.gone.unwrap_or(Gone::Later));
            }
        }
        if just {
            ctx.request_repaint_after(JUST_FINISHED);
        }
        let every = if just { JUST_FINISHED } else { AGAIN };
        match self.seen.get_mut(&id).filter(|s| s.path == path) {
            Some(s) => {
                if s.gone == Some(Gone::Later) && just {
                    s.gone = Some(Gone::AtOnce);
                }
                if s.at.is_some_and(|t| t.elapsed() >= every) {
                    s.at = None;
                    let _ = self.ask.send((id, path.to_path_buf()));
                }
                s.gone
            }
            None => {
                self.seen.insert(id, Seen { path: path.to_path_buf(), at: None, gone: None });
                let _ = self.ask.send((id, path.to_path_buf()));
                None
            }
        }
    }

    /// What is known of `id`, without looking.
    pub fn known(&self, id: u64) -> Option<Gone> {
        self.seen.get(&id)?.gone
    }

    /// It is being downloaded again, or off the list: what was known no longer counts.
    pub fn forget(&mut self, id: u64) {
        self.seen.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_missing_only_when_its_folder_is_there() {
        let d = std::env::temp_dir().join(format!("reidm-gone-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (f, ctx) = (d.join("a.zip"), egui::Context::default());
        std::fs::write(&f, b"x").unwrap();
        assert!(!missing(&f));
        let mut files = Files::start(ctx.clone());
        let mut look = |finished: u64| {
            files.forget(1);
            files.gone(&ctx, 1, &f, Some(finished), 1000);
            std::thread::sleep(Duration::from_millis(300));
            files.gone(&ctx, 1, &f, Some(finished), 1000)
        };
        assert_eq!(look(10), None);
        std::fs::remove_file(&f).unwrap();
        assert_eq!(look(10), Some(Gone::Later));
        assert_eq!(look(990), Some(Gone::AtOnce));
        std::fs::remove_dir(&d).unwrap();
        assert_eq!(look(10), None, "its drive isn't there, for all we know");
    }
}
