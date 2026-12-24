//! The state each dialog keeps between frames.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;
use reidm_core::update::{Release, Way};
use crate::model::{Detail, Found};

/// A release the updater found, plus whether the user has dismissed the banner.
pub(super) struct UpdateOffer {
    pub(super) version: String,
    /// The release itself, once one is found.
    pub(super) release: Option<Release>,
    /// Whether reIDM can fetch and open its installer, or how else this copy is updated.
    pub(super) way: Way,
    pub(super) installer: Installer,
    pub(super) dismissed: bool,
    pub(super) checking: bool,
    pub(super) error: Option<String>,
}

/// How far the new version's installer has got. It is fetched when the user asks, and opened when they
/// ask again.
#[derive(Default)]
pub(super) enum Installer {
    #[default]
    NotAsked,
    Coming {
        done: Receiver<Result<PathBuf, String>>,
        stop: Arc<AtomicBool>,
        /// Where it arrives; as long as what has come so far.
        part: PathBuf,
    },
    /// In reIDM's own folder, checked.
    Ready(PathBuf),
    Failed(String),
}

/// What a file or folder picker was opened for.
pub(super) enum PickFor {
    AddDir,
    BatchDir,
    GrabDir,
    DownloadDir,
    CategoryDir(&'static str),
    /// A rule's, by its place in the list.
    RuleDir(usize),
    /// A category of the user's own, by its place in the list.
    OwnDir(usize),
    TempDir,
    /// Options › Advanced: the program run after each download.
    Program,
    /// Where to move these downloads.
    MoveTo(Vec<u64>),
    /// Options › Torrents' own folder.
    TorrentDir,
    /// Options › Torrents' watched folder.
    WatchDir,
    Import,
    Backup { unfinished: bool },
    Restore,
    Export,
    /// The whole list, as JSON.
    ExportWhole,
    ExportFound(Vec<String>),
    /// The download folder, from the first-run welcome: saved at once.
    WelcomeDir,
    /// The sound for a finished download, or for a failed one.
    Sound { failed: bool },
}

/// The folder a dialog saves into.
#[derive(Default, Clone)]
pub(super) struct SaveTo {
    pub(super) dir: String,
    /// The download folder `dir` was filled in with.
    default: String,
}

impl SaveTo {
    /// On opening the dialog: a folder nobody changed follows Options.
    pub(super) fn follow(&mut self, default_dir: Option<&str>) {
        if let Some(d) = default_dir.filter(|_| self.dir.trim().is_empty() || self.dir == self.default) {
            (self.dir, self.default) = (d.to_string(), d.to_string());
        }
    }

    /// The folder to ask the service for: none for the download folder, where each type of file
    /// has its own.
    pub(super) fn chosen(&self) -> Option<String> {
        Some(self.dir.trim()).filter(|d| !d.is_empty() && *d != self.default).map(str::to_string)
    }
}

/// The Add URL dialog.
#[derive(Default, Clone)]
pub(super) struct AddState {
    pub(super) open: bool,
    pub(super) urls: String,
    /// Another program or a web page filled in the addresses; from when its buttons work.
    pub(super) outside: Option<Instant>,
    pub(super) name: String,
    pub(super) folder: SaveTo,
    /// The text `count` was worked out for: parsing ten thousand pasted lines on every frame
    /// would make typing crawl.
    pub(super) parsed: String,
    pub(super) count: usize,
    /// *More options › Expected checksum*, as typed.
    pub(super) checksum: String,
    /// The addresses are one file on several servers, not several files.
    pub(super) same_file: bool,
    /// When a file of that name is there already: which of the dialog's choices.
    pub(super) if_exists: usize,
}

/// The addresses in `text`, one a line: files and pages, magnet links, and torrents by their info hash.
pub(super) fn addresses(text: &str) -> Vec<String> {
    let one = |l: &str| {
        let magnet = l.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("magnet:?")).then(|| l.to_string());
        magnet.or_else(|| reidm_core::torrent::magnet_of_hash(l)).map_or_else(|| reidm_core::grabber::parse_url_list(l), |m| vec![m])
    };
    text.lines().map(str::trim).flat_map(one).collect()
}

impl AddState {
    /// How many addresses the text holds.
    pub(super) fn count(&mut self) -> usize {
        if self.parsed != self.urls {
            self.count = addresses(&self.urls).len();
            self.parsed = self.urls.clone();
        }
        self.count
    }
}

/// The most addresses one batch pattern may make, as the service caps a batch.
pub(super) const MAX_BATCH: u64 = 10_000;

/// What a batch preview depends on: the pattern, from, to and padding.
pub(super) type BatchKey = (String, String, String, usize);

/// *Add batch download*: an address with one `*` and a range.
pub(super) struct BatchState {
    pub(super) open: bool,
    pub(super) pattern: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) width: usize,
    pub(super) folder: SaveTo,
    /// The addresses for `(pattern, from, to, width)`, worked out when one of them changes.
    pub(super) preview: Option<(BatchKey, Result<Vec<String>, String>)>,
}

impl Default for BatchState {
    fn default() -> Self {
        Self { open: false, pattern: String::new(), from: "1".into(), to: "10".into(), width: 0, folder: SaveTo::default(), preview: None }
    }
}

impl BatchState {
    /// The addresses the pattern makes, or why it makes none.
    pub(super) fn expand(&mut self) -> Result<Vec<String>, String> {
        let key = (self.pattern.clone(), self.from.clone(), self.to.clone(), self.width);
        if let Some((k, r)) = &self.preview {
            if *k == key {
                return r.clone();
            }
        }
        let r = expand_batch(&self.pattern, &self.from, &self.to, self.width);
        self.preview = Some((key, r.clone()));
        r
    }
}

/// Expand an *Add batch download* pattern. The range is checked before anything is built, so a
/// typo like `0` to `99999999999` is an error at once instead of a window that stops responding.
pub(super) fn expand_batch(pattern: &str, from: &str, to: &str, width: usize) -> Result<Vec<String>, String> {
    use reidm_core::lists::{expand_pattern, Sequence};
    let seq = match (from.trim().parse::<u64>(), to.trim().parse::<u64>()) {
        (Ok(from), Ok(to)) => {
            let n = to.checked_sub(from).and_then(|d| d.checked_add(1)).ok_or("To must not be less than From")?;
            if n > MAX_BATCH {
                return Err(format!("That is {n} addresses; one batch can hold at most {MAX_BATCH}"));
            }
            Sequence::Numbers { from, to, width: width.min(20) }
        }
        _ => {
            let one = |s: &str| {
                let mut c = s.trim().chars();
                match (c.next(), c.next()) {
                    (Some(ch), None) if ch.is_ascii_alphabetic() => Some(ch),
                    _ => None,
                }
            };
            match (one(from), one(to)) {
                (Some(from), Some(to)) => Sequence::Letters { from, to },
                _ => return Err("From and To must both be numbers, or both be single letters".to_string()),
            }
        }
    };
    expand_pattern(pattern, &seq).map_err(|e| e.to_string())
}

/// *Refresh download address* for one download.
pub(super) struct RefreshState {
    pub(super) id: u64,
    pub(super) url: String,
    pub(super) busy: Option<Receiver<Result<(), String>>>,
    pub(super) error: Option<String>,
    /// Waiting for the browser to supply the address.
    pub(super) capturing: bool,
    /// The service has been seen waiting for this one: once it no longer is, that is over. Until
    /// then the list on screen may simply be older than the request.
    pub(super) armed: bool,
    /// The address when capturing started, to tell a refresh from a timeout.
    pub(super) old_url: String,
}

/// One queue as the Queues window edits it.
#[derive(Clone)]
pub(super) struct QueueForm {
    /// 1 is *Download Later*.
    pub(super) id: u32,
    pub(super) name: String,
    pub(super) enabled: bool,
    pub(super) start: String,
    pub(super) use_stop: bool,
    pub(super) stop: String,
    pub(super) days: [bool; 7],
    pub(super) limit_on: bool,
    pub(super) limit_kb: u32,
    /// 0: only the overall "downloads at the same time".
    pub(super) at_once: usize,
}

impl QueueForm {
    pub(super) fn new(id: u32, name: &str, enabled: bool, start: Option<&str>, stop: Option<&str>, days: &[u8]) -> Self {
        let mut on = [days.is_empty(); 7];
        for d in days {
            if let Some(slot) = on.get_mut(*d as usize) {
                *slot = true;
            }
        }
        QueueForm {
            id,
            name: name.to_string(),
            enabled,
            start: start.unwrap_or("02:00").to_string(),
            use_stop: stop.is_some(),
            stop: stop.unwrap_or("07:00").to_string(),
            days: on,
            limit_on: false,
            limit_kb: 512,
            at_once: 0,
        }
    }

    /// The schedule as the service takes it.
    pub(super) fn schedule(&self) -> serde_json::Value {
        let days: Vec<u8> = if self.days.iter().all(|d| *d) { vec![] } else { (0..7u8).filter(|d| self.days[*d as usize]).collect() };
        serde_json::json!({
            "enabled": self.enabled,
            "start": Some(self.start.trim()).filter(|t| !t.is_empty()),
            "stop": if self.use_stop { Some(self.stop.trim()).filter(|t| !t.is_empty()) } else { None },
            "days": days,
        })
    }
}

/// The Queues window's edit state: *Download Later* first, then each named queue.
#[derive(Default)]
pub(super) struct SchedEdit {
    pub(super) open: bool,
    pub(super) forms: Vec<QueueForm>,
    /// Which of `forms` is shown.
    pub(super) sel: usize,
    pub(super) error: Option<String>,
    /// The number the next new queue gets. Never one deleted a moment ago in this dialog: its
    /// downloads are still in the service's queue of that number, and would be in the new one.
    pub(super) next_id: u32,
}

#[derive(Default)]
pub(super) struct LimiterEdit {
    pub(super) open: bool,
    pub(super) on: bool,
    pub(super) kb: u32,
}

/// The properties window of one download.
pub(super) struct PropsState {
    pub(super) id: u64,
    pub(super) limit_on: bool,
    pub(super) limit_kb: u32,
    /// Every field of the download (its segments, a torrent's files), which list rows leave
    /// out; refreshed about once a second while the window is open. Shared rather than cloned:
    /// the window draws many frames between refreshes, and a torrent's file list can be long.
    pub(super) detail: Option<std::sync::Arc<Detail>>,
    pub(super) fetched: Option<Instant>,
    pub(super) fetching: bool,
    /// *Integrity*: the algorithm to compute, a value to compare with, and the computation
    /// running or its result.
    pub(super) algo: crate::checksum::Algo,
    pub(super) expected: String,
    pub(super) verifying: Option<(crate::checksum::Algo, Receiver<Result<String, String>>)>,
    pub(super) verified: Option<(crate::checksum::Algo, Result<String, String>)>,
    /// A torrent's files as ticked in the window, once the user changes one; `None` shows the
    /// service's choice.
    pub(super) ticks: Option<Vec<bool>>,
    /// The certificate its server was refused for, once asked: `None` while waiting.
    pub(super) certificate: Option<Option<Result<serde_json::Value, String>>>,
    /// The archive's password, being typed, and whether to save it.
    pub(super) password: String,
    pub(super) remember: bool,
    pub(super) pick: crate::ticks::Ticks,
    /// The number of connections being chosen for it; `None` until the window first shows it.
    pub(super) conn: Option<usize>,
}

/// The site-grabber window's state. Every field defaults to empty/off.
#[derive(Default)]
pub(super) struct GrabState {
    pub(super) url: String,
    pub(super) depth: u32,
    /// Comma-separated; empty means the built-in list of common file types.
    pub(super) types: String,
    pub(super) same_host: bool,
    pub(super) include: String,
    pub(super) exclude: String,
    pub(super) sizes: bool,
    /// All the files of a folder, in the folders they are in there.
    pub(super) whole: bool,
    /// What was left out of the folder, and why.
    pub(super) note: Option<String>,
    pub(super) folder: SaveTo,
    pub(super) scanning: bool,
    pub(super) error: Option<String>,
    pub(super) found: Vec<Found>,
    /// Parallel to `found`.
    pub(super) selected: Vec<bool>,
    pub(super) pick: crate::ticks::Ticks,
    /// A scan runs on its own thread because it is network-bound and can take a while.
    pub(super) rx: Option<Receiver<crate::api::Grabbed>>,
}
