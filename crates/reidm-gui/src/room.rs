//! How much room there is where a download would go, and whether it fits, said before it starts.
//! reIDM never fills a drive: a download that doesn't fit waits for room. But that is better
//! known before a 60 GB one is started than a moment after.

use crate::model::size_human;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// How long an answer is good for: other programs write to the drive too.
const FRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Rooms {
    known: HashMap<PathBuf, (Instant, Option<u64>)>,
    asking: Option<(PathBuf, Receiver<Option<u64>>)>,
}

impl Rooms {
    /// Bytes free on the drive that `dir` is, or would be, on; `None` until that is known. Asked
    /// on a thread of its own: a network drive can take seconds to answer.
    pub fn free(&mut self, ctx: &egui::Context, dir: &str) -> Option<u64> {
        if let Some((d, rx)) = &self.asking {
            if let Ok(free) = rx.try_recv() {
                // While a folder is typed, every letter makes another one.
                if self.known.len() > 50 {
                    self.known.clear();
                }
                self.known.insert(d.clone(), (Instant::now(), free));
                self.asking = None;
            }
        }
        let dir = Path::new(dir.trim());
        if !dir.is_absolute() {
            return None;
        }
        let known = self.known.get(dir);
        if known.is_none_or(|(at, _)| at.elapsed() > FRESH) && self.asking.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let (of, ctx) = (dir.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                // The folder may not be there yet: what counts is the drive it will be on.
                let _ = tx.send(of.ancestors().find(|p| p.exists()).and_then(free_on));
                ctx.request_repaint();
            });
            self.asking = Some((dir.to_path_buf(), rx));
        }
        known.and_then(|(_, free)| *free)
    }
}

#[cfg(unix)]
fn free_on(p: &Path) -> Option<u64> {
    let st = rustix::fs::statvfs(p).ok()?;
    // Blocks free to an ordinary user, not the ones kept for root.
    Some(st.f_bavail.saturating_mul(st.f_frsize))
}

#[cfg(windows)]
fn free_on(p: &Path) -> Option<u64> {
    let mut free = 0u64;
    // SAFETY: a zero-terminated path and one out-pointer to a local, both alive for the call.
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&windows::core::HSTRING::from(p), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// Why `needs` bytes don't fit where `free` are free and reIDM leaves `keep` of them; `None` when
/// they do.
pub fn too_big(needs: u64, free: u64, keep: u64) -> Option<String> {
    (needs.saturating_add(keep) > free).then(|| {
        let more = needs.saturating_add(keep) - free;
        format!("Doesn't fit: {} more has to be free there. It would wait for room.", size_human(more))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_fits_when_what_is_kept_free_stays_free() {
        assert_eq!(too_big(800, 1000, 200), None, "to the last byte");
        assert_eq!(too_big(3_000_000_000, 1_000_000_000, 500_000_000).as_deref(), Some("Doesn't fit: 2.5 GB more has to be free there. It would wait for room."));
        assert!(too_big(u64::MAX, 1, 1).is_some());
    }

    #[test]
    fn the_room_is_that_of_the_drive_the_folder_will_be_on() {
        let ctx = egui::Context::default();
        let mut rooms = Rooms::default();
        let there = std::env::temp_dir().join("reidm-not-there/yet").to_string_lossy().into_owned();
        let end = Instant::now() + Duration::from_secs(20);
        while rooms.free(&ctx, &there).is_none() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(rooms.free(&ctx, "Downloads"), None, "of where?");
        assert!(rooms.asking.is_none(), "and nobody was asked");
    }
}
