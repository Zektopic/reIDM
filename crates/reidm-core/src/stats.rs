//! Download statistics: how much was downloaded each day and from which sites, how many files
//! finished and failed. Kept in `stats.json` beside the list; what this computer downloaded, so
//! also what a data quota counts against.
//!
//! Bytes are counted as they arrive — every few seconds, each running download's progress since
//! the last look — so a download that is half done counts its half, whatever kind it is (a file, a
//! video, a torrent).

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Days kept.
const DAYS_KEPT: usize = 400;
/// Sites kept, by most bytes.
const HOSTS_KEPT: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    pub bytes: u64,
    pub files: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Data {
    /// By local date, `YYYY-MM-DD`.
    #[serde(default)]
    pub days: BTreeMap<String, Day>,
    /// Bytes by site.
    #[serde(default)]
    pub hosts: BTreeMap<String, u64>,
}

impl Data {
    pub fn add_bytes(&mut self, date: NaiveDate, host: Option<&str>, n: u64) {
        if n == 0 {
            return;
        }
        self.days.entry(date.to_string()).or_default().bytes += n;
        if let Some(h) = host {
            *self.hosts.entry(h.trim_start_matches("www.").to_string()).or_default() += n;
        }
        self.trim();
    }

    fn trim(&mut self) {
        while self.days.len() > DAYS_KEPT {
            let first = self.days.keys().next().cloned().unwrap_or_default();
            self.days.remove(&first);
        }
        if self.hosts.len() > HOSTS_KEPT * 2 {
            let mut v: Vec<(String, u64)> = std::mem::take(&mut self.hosts).into_iter().collect();
            v.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
            v.truncate(HOSTS_KEPT);
            self.hosts = v.into_iter().collect();
        }
    }

    /// Bytes on `date`.
    pub fn day(&self, date: NaiveDate) -> Day {
        self.days.get(&date.to_string()).copied().unwrap_or_default()
    }

    /// Bytes in the calendar month of `date`.
    pub fn month(&self, date: NaiveDate) -> Day {
        let prefix = format!("{:04}-{:02}-", date.year(), date.month());
        self.days.iter().filter(|(d, _)| d.starts_with(&prefix)).fold(Day::default(), |a, (_, d)| Day { bytes: a.bytes + d.bytes, files: a.files + d.files, failed: a.failed + d.failed })
    }

    pub fn total(&self) -> Day {
        self.days.values().fold(Day::default(), |a, d| Day { bytes: a.bytes + d.bytes, files: a.files + d.files, failed: a.failed + d.failed })
    }

    /// The sites most downloaded from, most first.
    pub fn top_hosts(&self, n: usize) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = self.hosts.iter().map(|(h, b)| (h.clone(), *b)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(n);
        v
    }
}

/// One day of the last ones, for showing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DayShown {
    pub date: String,
    #[serde(flatten)]
    pub day: Day,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostShown {
    pub host: String,
    pub bytes: u64,
}

/// What the statistics window and `reidm stats` show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub today: Day,
    pub month: Day,
    pub total: Day,
    /// The last days, oldest first, today last.
    pub days: Vec<DayShown>,
    pub hosts: Vec<HostShown>,
}

impl Data {
    pub fn summary(&self, days: i64, hosts: usize) -> Summary {
        let today = today();
        Summary {
            today: self.day(today),
            month: self.month(today),
            total: self.total(),
            days: (0..days).rev().map(|back| today - chrono::Duration::days(back)).map(|d| DayShown { date: d.to_string(), day: self.day(d) }).collect(),
            hosts: self.top_hosts(hosts).into_iter().map(|(host, bytes)| HostShown { host, bytes }).collect(),
        }
    }
}

/// The statistics, and what each running download had when last looked at.
pub(crate) struct Stats {
    file: PathBuf,
    pub(crate) data: Mutex<Data>,
    seen: Mutex<HashMap<u64, u64>>,
    /// Something changed since the last save. Not a lock: taken while `data` was held in one place
    /// and the other way round in another, two could wait for each other for ever.
    dirty: AtomicBool,
    /// Held while the file is written, by one at a time.
    saving: Mutex<()>,
    /// Keep a record (the setting `keep_statistics`). Without one, nothing is written and no
    /// site is named; each day's total is still counted in memory, since the data quota is.
    keep: AtomicBool,
}

pub(crate) fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

impl Stats {
    pub(crate) fn load(data_dir: &Path) -> Stats {
        let file = data_dir.join("stats.json");
        let data = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Stats { file, data: Mutex::new(data), seen: Mutex::default(), dirty: AtomicBool::new(false), saving: Mutex::default(), keep: AtomicBool::new(true) }
    }

    /// Keep a record, or stop: turned off, the record there is goes — the file, and the sites —
    /// leaving only the totals the data quota needs, in memory.
    pub(crate) fn set_keep(&self, keep: bool) {
        if self.keep.swap(keep, Ordering::SeqCst) == keep || keep {
            return;
        }
        self.data.lock().unwrap().hosts.clear();
        self.dirty.store(false, Ordering::SeqCst);
        if let Err(e) = std::fs::remove_file(&self.file) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("cannot delete the statistics: {e}");
            }
        }
    }

    fn keeping(&self) -> bool {
        self.keep.load(Ordering::SeqCst)
    }

    /// Running downloads' progress now, by id with their host: what arrived since the last look
    /// is added to today. A download whose count went down (restarted) starts again from there.
    pub(crate) fn sample(&self, now: &[(u64, u64, Option<String>)]) {
        let mut seen = self.seen.lock().unwrap();
        let mut data = self.data.lock().unwrap();
        let date = today();
        let mut added = false;
        for (id, bytes, host) in now {
            let before = seen.insert(*id, *bytes);
            if let Some(b) = before.filter(|b| bytes > b) {
                data.add_bytes(date, host.as_deref().filter(|_| self.keeping()), bytes - b);
                added = true;
            }
        }
        // Forget downloads no longer running: a later run is looked at afresh.
        let ids: std::collections::HashSet<u64> = now.iter().map(|(id, _, _)| *id).collect();
        seen.retain(|id, _| ids.contains(id));
        if added {
            self.dirty.store(true, Ordering::SeqCst);
        }
    }

    /// A run starts with `bytes` already done: what arrives from here on counts.
    pub(crate) fn begin(&self, id: u64, bytes: u64) {
        self.seen.lock().unwrap().insert(id, bytes);
    }

    /// A run ended with `bytes` done: what arrived since the last look counts, and the download
    /// is forgotten until its next run.
    pub(crate) fn end(&self, id: u64, bytes: u64, host: Option<&str>) {
        let before = self.seen.lock().unwrap().remove(&id);
        if let Some(b) = before.filter(|b| bytes > *b) {
            self.data.lock().unwrap().add_bytes(today(), host.filter(|_| self.keeping()), bytes - b);
            self.dirty.store(true, Ordering::SeqCst);
        }
    }

    pub(crate) fn finished(&self, ok: bool) {
        let mut data = self.data.lock().unwrap();
        let d = data.days.entry(today().to_string()).or_default();
        if ok {
            d.files += 1;
        } else {
            d.failed += 1;
        }
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Write `stats.json` when something changed.
    pub(crate) fn save(&self) {
        let _one = self.saving.lock().unwrap();
        // Cleared before the figures are read: a change after that is for the next save.
        if !self.keeping() || !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let bytes = serde_json::to_vec_pretty(&*self.data.lock().unwrap());
        if let Ok(b) = bytes {
            if let Err(e) = crate::store::write_atomic(&self.file, &b) {
                self.dirty.store(true, Ordering::SeqCst);
                tracing::warn!("cannot save the statistics: {e:#}");
            }
        }
    }

    pub(crate) fn clear(&self) {
        *self.data.lock().unwrap() = Data::default();
        self.dirty.store(true, Ordering::SeqCst);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_record_kept_nothing_is_written_and_no_site_named_but_the_quota_still_counts() {
        let dir = std::env::temp_dir().join(format!("reidm-stats-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = Stats::load(&dir);
        s.begin(1, 0);
        s.end(1, 1000, Some("example.com"));
        s.save();
        assert!(dir.join("stats.json").exists());
        s.set_keep(false);
        assert!(!dir.join("stats.json").exists(), "the record there was goes");
        assert!(s.data.lock().unwrap().hosts.is_empty());
        s.begin(2, 0);
        s.end(2, 500, Some("example.org"));
        s.finished(true);
        s.save();
        assert!(!dir.join("stats.json").exists(), "and none is written");
        assert!(s.data.lock().unwrap().hosts.is_empty(), "no site is named");
        assert_eq!(s.data.lock().unwrap().day(today()).bytes, 1500, "today's total, for the data quota");
        s.set_keep(true);
        s.finished(true);
        s.save();
        assert!(dir.join("stats.json").exists(), "kept again from now on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_ending_as_the_statistics_are_saved_does_not_stop_everything() {
        let dir = std::env::temp_dir().join(format!("reidm-stats-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = std::sync::Arc::new(Stats::load(&dir));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let (tx, rx) = std::sync::mpsc::channel();
        for t in 0..4u64 {
            let (s, tx) = (s.clone(), tx.clone());
            std::thread::spawn(move || {
                let mut n = 0;
                while std::time::Instant::now() < until {
                    n += 1000;
                    match t {
                        0 => s.finished(true),
                        1 => s.sample(&[(1, n, None)]),
                        _ => s.save(),
                    }
                }
                let _ = tx.send(t);
            });
        }
        for _ in 0..4 {
            assert!(rx.recv_timeout(std::time::Duration::from_secs(10)).is_ok(), "two of them wait for each other");
        }
        s.save();
        let saved = Stats::load(&dir);
        assert_eq!(*saved.data.lock().unwrap(), *s.data.lock().unwrap(), "and what was counted last is saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bytes_add_up_by_day_month_and_site() {
        let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let mut data = Data::default();
        data.add_bytes(d("2026-11-30"), Some("www.example.com"), 100);
        data.add_bytes(d("2026-12-01"), Some("example.com"), 50);
        data.add_bytes(d("2026-12-12"), Some("cdn.other.org"), 25);
        data.add_bytes(d("2026-12-12"), None, 5);
        assert_eq!(data.day(d("2026-12-12")).bytes, 30);
        assert_eq!(data.month(d("2026-12-31")).bytes, 80, "December only");
        assert_eq!(data.total().bytes, 180);
        assert_eq!(data.top_hosts(5), vec![("example.com".to_string(), 150), ("cdn.other.org".to_string(), 25)], "www. counts as the site");
    }

    #[test]
    fn progress_is_counted_once_and_a_restart_isnt_negative() {
        let dir = std::env::temp_dir().join(format!("reidm-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = Stats::load(&dir);
        let h = Some("example.com".to_string());
        s.begin(1, 0);
        s.sample(&[(1, 1000, h.clone())]);
        s.sample(&[(1, 4000, h.clone())]);
        s.sample(&[(1, 4000, h.clone())]);
        s.sample(&[(1, 500, h.clone())]); // restarted from the beginning
        s.sample(&[(1, 900, h.clone())]);
        assert_eq!(s.data.lock().unwrap().day(today()).bytes, 1000 + 3000 + 400, "from the run's start");
        s.finished(true);
        s.finished(false);
        s.save();
        let again = Stats::load(&dir);
        let day = again.data.lock().unwrap().day(today());
        assert_eq!((day.bytes, day.files, day.failed), (4400, 1, 1));
        // A run that ends between looks still counts its last bytes.
        let s = Stats::load(&dir);
        s.begin(2, 0);
        s.end(2, 700, Some("example.com"));
        assert_eq!(s.data.lock().unwrap().day(today()).bytes, 4400 + 700);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
