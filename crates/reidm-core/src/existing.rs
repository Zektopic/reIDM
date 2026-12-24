//! A file of the name a download would have is there already.
//!
//! The download never waits for an answer and never touches that file while it runs: it gets the next
//! free name (`report (1).pdf`), as always. What the user chose is carried out when it is done and
//! its checksum is right: only then does it take the other file's place, in one step, so that at every
//! moment one whole file has that name. Nor does it when that file isn't the one that was there before.

use crate::{extract, Item, Manager, Status};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What to do then.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IfExists {
    /// Keep both: the new one gets a number.
    #[default]
    Number,
    /// Keep both, and let the user say; see [`Manager::answer_existing`].
    Ask,
    /// The new one takes the place of the old one once it is whole.
    Replace,
    /// Don't download it. Not a setting, only for one request.
    Skip,
}

impl IfExists {
    pub(crate) fn is_number(&self) -> bool {
        *self == IfExists::Number
    }

    pub fn from_name(s: &str) -> Option<IfExists> {
        serde_json::from_value(s.trim().to_ascii_lowercase().into()).ok()
    }
}

/// The file that was there, as it was then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Existing {
    pub path: PathBuf,
    pub size: u64,
    /// When it was last changed, as unix seconds.
    pub modified: u64,
    /// The download is to take its place. Without it, nobody has said yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
}

impl Existing {
    /// The plain file at `path`, if there is one. A link is not one: what it leads to would stay,
    /// and nobody would know that it is no longer in use.
    pub(crate) fn at(path: &Path) -> Option<Existing> {
        let m = path.symlink_metadata().ok().filter(|m| m.is_file())?;
        let modified = m.modified().ok()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Some(Existing { path: path.to_path_buf(), size: m.len(), modified, replace: false })
    }

    /// Under this policy: what the download remembers of it.
    pub(crate) fn under(self, p: IfExists) -> Option<Existing> {
        match p {
            IfExists::Number | IfExists::Skip => None,
            IfExists::Ask => Some(self),
            IfExists::Replace => Some(Existing { replace: true, ..self }),
        }
    }
}

/// The user's answer for one download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Keep,
    Replace,
    /// The old file stays, and the new one goes.
    Skip,
}

impl Manager {
    /// What to do about the file whose name download `id` would have had.
    pub fn answer_existing(&self, id: u64, answer: Answer) -> Result<()> {
        let done = {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            let there = it.there.as_mut().context("there is nothing to decide about this download: no other file had its name, or it was decided")?;
            match answer {
                Answer::Keep => it.there = None,
                Answer::Replace => there.replace = true,
                Answer::Skip => {}
            }
            it.status == Status::Done
        };
        match answer {
            // Finished already: into the Trash, as it is the user's by now.
            Answer::Skip => self.remove_with(id, if done { crate::Delete::Trash } else { crate::Delete::Keep }),
            Answer::Replace if done => {
                self.save_now();
                return self.take_the_place(id);
            }
            _ => self.save_now(),
        }
        Ok(())
    }

    /// Put finished download `id` in the place of the file it is to replace, if there is one.
    /// Where that can't be, both stay, and the error says why.
    pub(crate) fn take_the_place(&self, id: u64) -> Result<()> {
        // Another one that takes the same place at that moment waits, and then finds another file.
        let _one = self.0.replacing.lock().unwrap();
        let (from, there, others) = {
            let mut db = self.0.db.lock().unwrap();
            let Some(it) = db.items.get(&id).filter(|i| i.there.as_ref().is_some_and(|t| t.replace) && i.owns_its_file()) else { return Ok(()) };
            let (from, there) = (it.path.clone(), it.there.clone().expect("looked at above"));
            let others: Vec<Item> = db.items.values().filter(|i| i.id != id && i.path == there.path).map(|i| (**i).clone()).collect();
            if let Some(it) = db.items.get_mut(&id) {
                it.there = None;
            }
            (from, there, others)
        };
        let r = self.swap(&from, &there, &others);
        match &r {
            Ok(()) => {
                let mut db = self.0.db.lock().unwrap();
                if let Some(it) = db.items.get_mut(&id) {
                    it.path = there.path.clone();
                }
                // Finished downloads whose file that was: they have none any more, and must not
                // stand for the new one, which removing them could delete.
                for o in &others {
                    db.remove(o.id);
                }
                tracing::info!("download {id}: it took the place of the {} that was there", there.path.display());
            }
            Err(e) => tracing::warn!("download {id}: both files are kept, this one as {}: {e:#}", from.display()),
        }
        self.save_now();
        r
    }

    fn swap(&self, from: &Path, there: &Existing, others: &[Item]) -> Result<()> {
        let busy = |i: &Item| i.status != Status::Done || i.torrent.is_some() || i.is_moving() || matches!(i.extracted, Some(extract::Extraction::Running));
        if let Some(o) = others.iter().find(|i| busy(i)) {
            bail!("download {} is using {}", o.id, there.path.display());
        }
        if self.runs_after().is_some_and(|(p, _)| p == there.path) {
            bail!("{} is the program that is run after each download, which no download may replace", there.path.display());
        }
        match Existing::at(&there.path) {
            Some(now) if (now.size, now.modified) == (there.size, there.modified) => std::fs::rename(from, &there.path),
            // Moved or deleted meanwhile: the name is free, unless something else takes it now.
            None => crate::disk::rename_noreplace(from, &there.path),
            Some(_) => bail!("{} is no longer the file that was there: it was changed since", there.path.display()),
        }
        .with_context(|| format!("cannot replace {}: is it open in a program?", there.path.display()))
    }
}
