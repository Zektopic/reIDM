//! Carrying on after a restart: what was running or waiting when reIDM stopped, for whatever
//! reason, goes on by itself when it starts again. What the user paused stays paused.

use crate::{Manager, Status};
use std::time::Duration;

/// Counts the starts that did not last. It goes once reIDM has run for [`SETTLED`], or was
/// stopped on purpose.
const STARTS: &str = "starts";
/// A service that has run for this long is not crashing over and over.
const SETTLED: Duration = Duration::from_secs(5 * 60);
/// After so many starts in a row that ended in a crash, one of the downloads may be the cause:
/// they are left for the user to start.
const CRASHES: u32 = 3;

impl Manager {
    /// Put what was interrupted by the last stop back in line. For the service, once, before
    /// [`Manager::spawn_scheduler`], which starts it as soon as it knows that downloads may run.
    /// Returns how many there are.
    pub fn carry_on(&self) -> usize {
        let ids = std::mem::take(&mut *self.0.interrupted.lock().unwrap());
        let crashes = self.count_start();
        let s = self.settings();
        if !s.continue_at_start || crashes >= CRASHES {
            self.forget_retries();
        }
        if ids.is_empty() || !s.continue_at_start {
            return 0;
        }
        if crashes >= CRASHES {
            let msg = format!(
                "reIDM ended unexpectedly {crashes} times in a row soon after it started, so it did not carry on with your unfinished downloads: one of them may be the cause. Resume them one at a time to find it; the end of {} may say more",
                self.data_dir().join("reidm.log").display()
            );
            tracing::warn!("{msg}");
            self.0.warnings.lock().unwrap().push(msg);
            return 0;
        }
        let mut n = 0;
        {
            let mut db = self.0.db.lock().unwrap();
            for id in ids {
                let Some(it) = db.items.get(&id) else { continue };
                // Outside the hours of its queue it waits for the next start, as it would have if
                // reIDM had been running.
                if !Self::in_its_hours(&s, it) {
                    continue;
                }
                if let Some(it) = db.items.get_mut(&id) {
                    it.status = Status::Queued;
                    n += 1;
                }
            }
        }
        if n > 0 {
            tracing::info!("carrying on with {n} download(s) from last time");
        }
        n
    }

    /// Note that reIDM starts, and return how many starts before this one ended in a crash.
    fn count_start(&self) -> u32 {
        let file = self.data_dir().join(STARTS);
        let crashes = std::fs::read_to_string(&file).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        if let Err(e) = std::fs::write(&file, (crashes + 1).to_string()) {
            tracing::warn!("cannot write {}: {e}", file.display());
        }
        let me = std::sync::Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep(SETTLED).await;
            if let Some(m) = me.upgrade() {
                Manager(m).stopped_well();
            }
        });
        crashes
    }

    /// This start is not one that ended in a crash.
    pub(crate) fn stopped_well(&self) {
        let _ = std::fs::remove_file(self.data_dir().join(STARTS));
    }
}
