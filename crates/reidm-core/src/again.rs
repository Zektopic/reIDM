//! Trying again without being asked, when what went wrong may pass: a busy server, a line that is
//! down for a while. The first request of a run is repeated within the run, as every later one is;
//! a download that has used up those tries gives up its place and is started again later, a few
//! times, further and further apart. What the user paused is never started here.

use crate::trouble::{self, Trouble};
use crate::{hosts, nap, now_secs, Item, Live, Manager, Settings, Status, DEFAULT_QUEUE};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How long after each failure a download is started again, in minutes; after the last it has
/// failed. Few and far apart: nobody is there to see that a server doesn't want it.
const WAITS: [u64; 5] = [1, 5, 15, 30, 60];
/// How long a server may ask a running download to wait (`Retry-After`): it keeps its place.
const IN_PLACE: Duration = Duration::from_secs(5 * 60);
/// ...and one that has given up its place.
const LONGEST: u64 = 6 * 3600;
/// How often to look for downloads whose time has come.
const LOOK_EVERY: Duration = Duration::from_secs(15);

/// A stopped download that is started again by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    /// When, as unix seconds.
    pub at: u64,
    /// How many times in a row it has failed without getting any further.
    pub tries: u32,
    /// What it had when it failed.
    #[serde(default)]
    had: u64,
}

/// `at` (unix seconds) as the time of day here.
fn clock(at: u64) -> String {
    chrono::DateTime::from_timestamp(at as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

/// How long to wait before try number `attempt` of the same request.
pub(crate) fn wait(opts: &Settings, attempt: u32, e: &anyhow::Error) -> Duration {
    let asked = e.downcast_ref::<Trouble>().and_then(Trouble::after).unwrap_or_default().min(IN_PLACE);
    opts.retry_wait(attempt).max(asked)
}

impl Item {
    /// When it is started again by itself, if it is waiting for that.
    pub fn retry_at(&self) -> Option<u64> {
        self.retry.filter(|_| self.status == Status::Paused).map(|r| r.at)
    }
}

impl Manager {
    /// Make a run's first request, again while it fails for a reason that may pass: a server that
    /// is busy, or a Wi-Fi that isn't up yet, in the first second is no worse than one an hour
    /// later. `None` when the download was stopped meanwhile.
    pub(crate) async fn patiently<T, F: std::future::Future<Output = Result<T>>>(&self, id: u64, live: &Live, mut ask: impl FnMut() -> F) -> Result<Option<T>> {
        let opts = self.settings();
        let mut attempt = 0;
        loop {
            let e = tokio::select! {
                r = ask() => match r {
                    Ok(v) => {
                        if attempt > 0 {
                            self.set_note(id, None);
                        }
                        return Ok(Some(v));
                    }
                    Err(e) => e,
                },
                _ = live.cancel.cancelled() => return Ok(None),
            };
            attempt += 1;
            if self.makes_way(id, live, &e) {
                return Err(e);
            }
            if !trouble::may_pass(&e) || opts.out_of_retries(attempt) {
                return Err(e);
            }
            let wait = wait(&opts, attempt, &e);
            tracing::debug!("download {id}: first request, try {attempt}: {e:#}");
            self.set_note(id, Some(&format!("{}; trying again in {} s", trouble::what(&e, &opts.proxy), wait.as_secs())));
            nap(wait, &live.cancel).await;
        }
    }

    /// Whether the server refused download `id` (with `e`) because it is serving others of the user's: then
    /// this one's run ends, and it waits in the queue until they are done. It hasn't failed: the server only
    /// said how many at once, and trying again meanwhile would say the same.
    pub(crate) fn makes_way(&self, id: u64, live: &Live, e: &anyhow::Error) -> bool {
        // A long wait it asks for itself is about something else.
        if !trouble::is_busy(e) || matches!(e.downcast_ref(), Some(Trouble::NoParts)) || e.downcast_ref::<Trouble>().and_then(Trouble::after).is_some_and(|d| d > IN_PLACE) {
            return false;
        }
        let (host, others) = {
            let db = self.0.db.lock().unwrap();
            let host = |id: &u64| db.items.get(id).and_then(|i| hosts::host_of(&i.request.url));
            let Some(mine) = host(&id) else { return false };
            let lives = self.0.live.lock().unwrap();
            let others = lives.iter().filter(|(o, l)| **o != id && host(o).as_ref() == Some(&mine) && l.plan.lock().unwrap().served > 0).count();
            (mine, others)
        };
        if others == 0 {
            return false;
        }
        self.0.hosts.crowded(&host, others);
        live.makes_way.store(true, Ordering::SeqCst);
        true
    }

    /// When download `id`, which has just failed with `e`, is started again, and what its row
    /// says until then; `None` when it isn't.
    pub(crate) fn next_try(&self, id: u64, e: &anyhow::Error) -> Option<(Retry, String)> {
        let s = self.settings();
        // Without the service's watch nobody would start it again.
        if !s.retry_failed || !self.0.watching.load(Ordering::SeqCst) {
            return None;
        }
        let it = self.get(id)?;
        let passes = trouble::may_pass(e) || it.downloaded > 0 && trouble::unheard_of(e);
        if !passes {
            return None;
        }
        // Getting further starts the count again; a server that can't resume always gets "further".
        let before = it.retry.filter(|r| !it.resumable || it.downloaded <= r.had).map_or(0, |r| r.tries);
        let mins = WAITS.get(before as usize)?;
        let asked = e.downcast_ref::<Trouble>().and_then(Trouble::after).map_or(0, |d| d.as_secs());
        let at = now_secs() + (mins * 60).max(asked.min(LONGEST));
        let note = format!("{}; trying again at {}", trouble::what(e, &s.proxy), clock(at));
        Some((Retry { at, tries: before + 1, had: it.downloaded }, note))
    }

    /// Whether the queue `it` is in, if any, runs its downloads at this hour.
    pub(crate) fn in_its_hours(s: &Settings, it: &Item) -> bool {
        let now = chrono::Local::now().naive_local();
        match it.queue.unwrap_or(DEFAULT_QUEUE) {
            _ if !it.scheduled => true,
            DEFAULT_QUEUE => s.schedule.open_at(now),
            q => s.queues.iter().find(|d| d.id == q).is_none_or(|d| d.schedule.open_at(now)),
        }
    }

    /// Start again the downloads whose time has come by `now` (unix seconds). Returns how many.
    pub fn retry_due(&self, now: u64) -> usize {
        // A time beyond the longest wait is a clock that was set back.
        let due = |it: &Item| it.retry_at().is_some_and(|at| at <= now || at > now + LONGEST);
        let mut n = 0;
        {
            let mut db = self.0.db.lock().unwrap();
            let ids: Vec<u64> = db.items.values().filter(|it| due(it)).map(|it| it.id).collect();
            if ids.is_empty() {
                return 0;
            }
            let s = self.settings();
            for id in ids {
                let Some(it) = db.items.get_mut(&id) else { continue };
                it.note = None;
                if Self::in_its_hours(&s, it) {
                    it.status = Status::Queued;
                    n += 1;
                } else {
                    // The queue starts it with the rest.
                    it.retry = None;
                }
            }
        }
        tracing::info!("trying {n} failed download(s) again");
        self.save_now();
        self.pump();
        n
    }

    /// Leave the downloads that would be tried again to the user, as paused.
    pub(crate) fn forget_retries(&self) {
        let mut db = self.0.db.lock().unwrap();
        let ids: Vec<u64> = db.items.values().filter(|it| it.retry_at().is_some()).map(|it| it.id).collect();
        for id in ids {
            if let Some(it) = db.items.get_mut(&id) {
                it.retry = None;
                it.note = None;
            }
        }
    }

    pub(crate) fn spawn_retry_watch(&self) {
        self.0.watching.store(true, Ordering::SeqCst);
        let me = std::sync::Arc::downgrade(&self.0);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(LOOK_EVERY).await;
                let Some(inner) = me.upgrade() else { return };
                Manager(inner).retry_due(now_secs());
            }
        });
    }
}
