//! Moving downloads to another folder: *Move to folder*.
//!
//! An unfinished download only changes where it will go: its data is in the temporary folder and
//! stays there. A finished file is moved. On the same drive that is a rename; to another one it is
//! copied under a temporary name, written out, read back and compared, given its name (never over a
//! file that is there), recorded in the list, and only then is the original deleted: whenever it is
//! cut short, there is a whole file where the list says it is.
//!
//! Copies wait for each other: two at once make a hard disk seek, and take longer than in turn.

use crate::{disk, free_names, unique_path, Extracting, Item, Manager, Status};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A finished file on its way to another folder, or why it didn't get there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Relocation {
    /// `percent` of the work, reading the copy back included.
    Running { to: PathBuf, percent: u8 },
    Failed { error: String },
}

impl Relocation {
    /// What a move cut off by the end of reIDM is, once it runs again.
    pub(crate) fn cut_off() -> Relocation {
        Relocation::Failed { error: "reIDM was closed while it was being moved; the file is in the folder shown here".into() }
    }
}

/// The copies to other drives, in turn.
#[derive(Default)]
pub(crate) struct Moves {
    waiting: VecDeque<(u64, Job)>,
    /// A thread is working through them.
    busy: bool,
}

struct Job {
    from: PathBuf,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Item {
    /// Its file is being moved to another folder.
    pub fn is_moving(&self) -> bool {
        matches!(self.moving, Some(Relocation::Running { .. }))
    }
}

/// Copy `from` to `to`, which it makes, and compare what arrived with what was read. `tell` hears
/// how much is done, in percent; `Ok(false)` when `stop` was set first.
fn copy_checked(from: &Path, to: &Path, stop: &AtomicBool, mut tell: impl FnMut(u8)) -> Result<bool> {
    let mut src = std::fs::File::open(from).with_context(|| format!("cannot read {}", from.display()))?;
    let meta = src.metadata()?;
    let whole = (meta.len() * 2).max(1);
    let mut dst = std::fs::File::create(to).with_context(|| format!("cannot write to {}", to.parent().unwrap_or(to).display()))?;
    let (mut buf, mut done, mut shown) = (vec![0u8; 1 << 20], 0u64, 0);
    // Reads `f` to its end, giving each piece to `each`; the digest of it all.
    let mut through = |f: &mut std::fs::File, each: &mut dyn FnMut(&[u8]) -> std::io::Result<()>| -> Result<Option<Vec<u8>>> {
        let mut sum = Sha256::new();
        loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let n = match f.read(&mut buf) {
                Ok(0) => return Ok(Some(sum.finalize().to_vec())),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            sum.update(&buf[..n]);
            each(&buf[..n])?;
            done += n as u64;
            let percent = (done * 100 / whole).min(99) as u8;
            if percent != shown {
                shown = percent;
                tell(percent);
            }
        }
    };
    let Some(read) = through(&mut src, &mut |b| dst.write_all(b)).with_context(|| format!("copying to {}", to.parent().unwrap_or(to).display()))? else { return Ok(false) };
    dst.sync_all()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // So that what is read back comes from the drive, not from memory.
        // SAFETY: a call on a file this function holds open; it touches no memory of ours.
        unsafe { libc::posix_fadvise(dst.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    drop(dst);
    let mut copy = std::fs::File::open(to)?;
    let Some(arrived) = through(&mut copy, &mut |_| Ok(())).context("reading the copy back")? else { return Ok(false) };
    if arrived != read {
        bail!("the copy is not the same as the original: check the drive it was going to");
    }
    drop(copy);
    if let Ok(at) = meta.modified() {
        let _ = disk::set_date(to, at);
    }
    // Last: a read-only file can't be dated.
    let _ = std::fs::set_permissions(to, meta.permissions());
    Ok(true)
}

impl Manager {
    /// Move download `id` to the folder `dir`: at once for an unfinished one, or on the same drive;
    /// in the background to another drive, where [`Item::moving`] says how far it is and what went
    /// wrong. Refused for what other engines hold: torrents, and videos being fetched.
    pub fn relocate(&self, id: u64, dir: &Path) -> Result<()> {
        if !dir.is_absolute() {
            bail!("the folder must be a full path, not {}", dir.display());
        }
        std::fs::create_dir_all(dir).with_context(|| format!("cannot use {} as the folder", dir.display()))?;
        let it = self.get(id).ok_or_else(|| anyhow!("there is no download #{id}"))?;
        if it.torrent.is_some() || it.request.torrent.is_some() {
            bail!("a torrent's files stay where its download began: they are shared from there");
        }
        if it.is_moving() {
            bail!("it is being moved already");
        }
        if it.path.parent() == Some(dir) {
            return Ok(());
        }
        // Finished, or in place with a checksum that doesn't match.
        if it.status == Status::Done || it.placed || it.checksum_ok == Some(false) {
            return self.move_file(&it, dir);
        }
        let begun = self.begun(&it);
        let name = it.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
        let free = free_names(dir, &name, 8);
        {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap().contains_key(&id);
            let claimed: HashSet<PathBuf> = db.items.values().filter(|i| i.id != id).map(|i| i.path.clone()).collect();
            let slot = db.items.get_mut(&id).ok_or_else(|| anyhow!("download #{id} was removed"))?;
            if live && slot.request.media.is_some() {
                bail!("a video can't change folders while it is being fetched: pause it first");
            }
            if live && slot.segments.is_empty() {
                bail!("it is only starting: try again in a moment");
            }
            if slot.status == Status::Done || slot.placed {
                bail!("it has just finished: move it again");
            }
            slot.path = free.into_iter().find(|p| !claimed.contains(p)).unwrap_or_else(|| unique_path(dir, &name, |p| claimed.contains(p)));
            slot.request.dir = Some(dir.to_path_buf());
            // An old list's part file is found by the path that has just changed.
            slot.part = slot.part.take().or(begun);
            // The earlier copy this one was to replace stays where it is; nothing at the new path
            // is this download's to replace.
            slot.replace = false;
            slot.there = None;
        }
        self.save_now();
        Ok(())
    }

    /// Give up on moving `id`'s file: it stays where it is.
    pub fn stop_moving(&self, id: u64) {
        let was_waiting = {
            let mut m = self.0.moves.lock().unwrap();
            match m.waiting.iter().position(|(i, _)| *i == id) {
                // The one at the front is being copied; its thread takes it off.
                Some(at) if at > 0 || !m.busy => m.waiting.remove(at).is_some(),
                Some(at) => {
                    m.waiting[at].1.stop.store(true, Ordering::SeqCst);
                    false
                }
                None => false,
            }
        };
        if was_waiting {
            self.moved(id, None);
        }
    }

    /// Record how `id`'s move stands.
    fn moved(&self, id: u64, state: Option<Relocation>) {
        if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
            it.moving = state;
        }
        self.save();
    }

    fn move_file(&self, it: &Item, dir: &Path) -> Result<()> {
        let from = it.path.clone();
        if !from.is_file() {
            bail!("{} is no longer there", from.display());
        }
        {
            // Said first, so that nothing else (Extract, Restart, a second move) starts on the file.
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap().contains_key(&it.id);
            let slot = db.items.get_mut(&it.id).ok_or_else(|| anyhow!("download #{} was removed", it.id))?;
            if live || matches!(slot.extracted, Some(crate::extract::Extraction::Running)) {
                bail!("the file is in use (being checked or extracted): try again when that is over");
            }
            if slot.is_moving() || slot.path != from {
                bail!("it is being moved already");
            }
            slot.moving = Some(Relocation::Running { to: dir.to_path_buf(), percent: 0 });
            slot.there = None;
        }
        let r = match self.put_into(it.id, &from, &from, dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::CrossesDevices) => self.enough_room(&from, dir),
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            self.moved(it.id, None);
            return Err(e);
        }
        let start = {
            let mut m = self.0.moves.lock().unwrap();
            m.waiting.push_back((it.id, Job { from, dir: dir.to_path_buf(), stop: Arc::default() }));
            !std::mem::replace(&mut m.busy, true)
        };
        if start {
            // Counted like an extraction: the computer isn't put to sleep in the middle of it.
            let (me, under_way) = (self.clone(), Extracting::begin(self));
            std::thread::spawn(move || {
                let _under_way = under_way;
                me.work_through_moves();
            });
        }
        Ok(())
    }

    fn enough_room(&self, from: &Path, dir: &Path) -> Result<()> {
        let keep = self.settings().min_free_space_mib << 20;
        if let (Ok(size), Ok(free)) = (from.metadata().map(|m| m.len()), disk::free_space(dir)) {
            if free < size.saturating_add(keep) {
                bail!("not enough space on {}: the file is {}, {} free (reIDM keeps {} free)", dir.display(), crate::human(size), crate::human(free), crate::human(keep));
            }
        }
        Ok(())
    }

    /// Give `file` — the download's own, or the finished copy of it — a free name in `dir`, and
    /// record that as the download's path, unless that is no longer `from`.
    fn put_into(&self, id: u64, from: &Path, file: &Path, dir: &Path) -> Result<()> {
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
        let to = loop {
            let claimed: HashSet<PathBuf> = self.0.db.lock().unwrap().items.values().filter(|i| i.id != id).map(|i| i.path.clone()).collect();
            let to = unique_path(dir, &name, |p| claimed.contains(p));
            match disk::rename_noreplace(file, &to) {
                Ok(()) => break to,
                // Somebody took the name in this very moment: the next one, then.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(anyhow::Error::new(e).context(format!("cannot move {} to {}", from.display(), dir.display()))),
            }
        };
        let recorded = {
            let mut db = self.0.db.lock().unwrap();
            match db.items.get_mut(&id).filter(|it| it.path == from) {
                Some(it) => {
                    it.path = to.clone();
                    it.request.dir = Some(dir.to_path_buf());
                    // A copy is not over until the original has gone.
                    if file == from {
                        it.moving = None;
                    }
                    true
                }
                None => false,
            }
        };
        // Removed from the list meanwhile, and its file dealt with as the user said: a copy is
        // one too many. (The file itself is no copy, and is never deleted here.)
        if !recorded && file != from {
            let _ = std::fs::remove_file(&to);
            bail!("the download was removed from the list");
        }
        self.save_now();
        Ok(())
    }

    /// Copy what waits to be copied, one after the other.
    fn work_through_moves(&self) {
        loop {
            let (id, from, dir, stop) = {
                let mut m = self.0.moves.lock().unwrap();
                match m.waiting.front() {
                    Some((id, j)) => (*id, j.from.clone(), j.dir.clone(), j.stop.clone()),
                    None => {
                        m.busy = false;
                        return;
                    }
                }
            };
            let r = self.copy_away(id, &from, &dir, &stop);
            self.0.moves.lock().unwrap().waiting.pop_front();
            match r {
                // Moved, or stopped.
                Ok(_) => self.moved(id, None),
                Err(e) => {
                    tracing::warn!("download {id}: moving it to {}: {e:#}", dir.display());
                    self.moved(id, Some(Relocation::Failed { error: format!("{e:#}") }));
                }
            }
        }
    }

    /// Stopped, it leaves the file where it was.
    fn copy_away(&self, id: u64, from: &Path, dir: &Path, stop: &AtomicBool) -> Result<()> {
        let staging = dir.join(format!(".{id}.reidm-move"));
        let copied = copy_checked(from, &staging, stop, |percent| {
            match self.0.db.lock().unwrap().items.get_mut(&id) {
                Some(it) => it.moving = Some(Relocation::Running { to: dir.to_path_buf(), percent }),
                // Removed from the list: nobody wants the copy any more.
                None => stop.store(true, Ordering::SeqCst),
            }
        });
        let there = match copied {
            Ok(true) => self.put_into(id, from, &staging, dir).map(|_| true),
            r => r,
        };
        // Not there any more once it has its name.
        let _ = std::fs::remove_file(&staging);
        if !there? {
            return Ok(());
        }
        let Some(it) = self.get(id).filter(|it| it.path != from) else { return Ok(()) };
        if self.settings().mark_downloads {
            disk::mark_from_internet(&it.path, &it.request.url, it.request.referer.as_deref());
        }
        // The list names the copy, on the disk too, before the original goes.
        let saved = self.0.db.request_save(true);
        if !self.0.db.wait(saved, std::time::Duration::from_secs(10)) {
            bail!("it was copied to {}, but the list could not be saved, so the original was kept at {}", it.path.display(), from.display());
        }
        tracing::info!("download {id}: moved from {} to {}", from.display(), it.path.display());
        std::fs::remove_file(from).with_context(|| format!("it was copied to {}, but the original could not be deleted: delete {} yourself", it.path.display(), from.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_that_is_stopped_or_fails_leaves_the_original() {
        let d = std::env::temp_dir().join(format!("reidm-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a"), d.join("b"));
        let data: Vec<u8> = (0..5u32 << 20).map(|i| (i % 251) as u8).collect();
        std::fs::write(&a, &data).unwrap();
        // Stopped at half way, which is when it is all written and about to be read back.
        let stop = AtomicBool::new(false);
        assert!(!copy_checked(&a, &b, &stop, |p| if p >= 50 { stop.store(true, Ordering::SeqCst) }).unwrap());
        // Damaged on the way: noticed.
        let err = copy_checked(&a, &b, &AtomicBool::new(false), |p| {
            if p == 50 {
                std::fs::write(&b, vec![0u8; data.len()]).unwrap();
            }
        });
        assert!(err.unwrap_err().to_string().contains("not the same"));
        assert_eq!(std::fs::read(&a).unwrap(), data);
        let mut last = 0;
        assert!(copy_checked(&a, &b, &AtomicBool::new(false), |p| last = p).unwrap());
        assert_eq!((std::fs::read(&b).unwrap() == data, last), (true, 99));
        let _ = std::fs::remove_dir_all(&d);
    }
}
