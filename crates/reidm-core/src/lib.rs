//! Segmented, resumable download engine used by the reIDM daemon and CLI.
//!
//! A download is fetched over several connections, each owning a byte range (a *segment*).
//! When a connection finishes its range early it takes over half of the largest range another
//! connection is still working on — dynamic segmentation — so one slow connection does
//! not decide how long the whole file takes.

mod after;
mod again;
pub mod backup;
mod carry_on;
pub mod category;
mod certs;
pub mod checksum;
pub mod cut;
pub mod debrid;
mod dial;
mod disk;
mod encoding;
pub mod existing;
pub mod extract;
pub mod feeds;
mod follow;
mod forget;
pub mod headers;
pub mod ftp;
pub mod gallery;
pub mod grabber;
pub mod hf;
pub mod hosts;
mod limiter;
pub mod listfile;
pub mod listing;
pub mod lists;
pub mod media;
pub mod metalink;
mod meter;
mod mirrors;
pub mod network;
pub mod pages;
pub mod play;
pub mod power;
pub mod queue;
mod recording;
mod relocate;
pub mod rules;
pub mod schedule;
pub mod shared;
pub mod stats;
mod settings;
pub mod signin;
mod space;
mod store;
mod sysproxy;
pub mod text;
pub mod tools;
pub mod torrent;
mod trouble;
pub mod update;
mod webseed;

pub use again::Retry;
pub use category::Category;
pub use certs::{AllowedCertificate, RefusedCertificate};
pub use checksum::Checksum;
pub use disk::raise_open_files;
pub use existing::{Existing, IfExists};
pub use follow::SiteCookie;
pub use power::WhenDone;
pub use queue::Move;
pub use relocate::Relocation;
pub use limiter::Limiter;
pub use media::{valid_format, Media};
pub use signin::SignIn;
pub use settings::{CookieMode, CookiePolicy, Performance, Profile, Proxy, ProxyKind, ProxyMode, QueueDef, QuotaPer, Settings, SettingsPatch, VideoDefault, DEFAULT_QUEUE};
pub use torrent::{TorrentFile, TorrentInfo, TorrentRequest, TorrentStatus};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{FutureExt, StreamExt};
use reqwest::header::{self, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use store::{Db, DbCell};
use trouble::{accepted, is_busy, is_forbidden, is_gone, Trouble};

const MIN_SPLIT: u64 = 1 << 20; // don't split files under 1 MiB
/// Dynamic segmentation never hands a connection less than this: below it, the cost of a new
/// request is more than the time the extra connection would save.
const MIN_PIECE: u64 = 256 << 10;
// How long a server may stay silent or take to answer, how often a connection retries, and how
// much it collects before writing (256 KiB by default: writing every 8-16 KiB network read cost a
// thread hand-off each, about a core at 1 GB/s, and many small interleaved writes make a hard
// disk seek) are settings: see `Settings::idle_timeout_secs`, `connect_timeout_secs`, `retries`
// and `write_buffer_kib`. A request that is never answered must time out at all: one sent over a
// connection that died (a Wi-Fi switch, a NAT timeout) otherwise waits for the system to give up
// on it, which takes a quarter of an hour.
/// A connection writes what it holds after this long, however little: a slow download should
/// still show progress.
const WRITE_AT_LEAST_EVERY: Duration = Duration::from_secs(1);
/// How long a connection's pace is measured over.
const PACE_OVER: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(5) };
/// How long what the other connections brought still says what the server and the line can do.
const PACE_HOLDS: Duration = Duration::from_secs(30);
/// Slower than this a connection may be crawling, in bytes per second; at more it never is.
const CRAWLS: u64 = 100 << 10;
/// How many of those are replaced in one run of a download.
const MOST_REPLACED: u32 = 3;
/// How long the server may take to answer in place of one.
const REPLACE_WITHIN: Duration = Duration::from_secs(10);
/// How often a running download's progress is made durable and recorded.
const CHECKPOINT_EVERY: Duration = Duration::from_secs(3);
/// How often a download that has lost connections (a flaky line, a server that refused one
/// for a while) tries to get back up to its full number.
const TOP_UP_EVERY: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// How long to wait for a download to stop before changing what it is.
const STOP_LIMIT: Duration = Duration::from_secs(15);
/// The longest file name reIDM gives a download, in bytes. File systems allow 255, and the part
/// file adds its id and `.reidm` to the name.
const MAX_NAME_BYTES: usize = 200;
/// How long "use the next link the browser sends as this download's new address" stays armed.
const REFRESH_WINDOW: Duration = Duration::from_secs(180);
/// How often downloads stopped for want of space look again.
const SPACE_RETRY_EVERY: Duration = Duration::from_secs(30);
/// How often a video or torrent download (whose writes reIDM doesn't see) checks the space left.
const SPACE_CHECK_EVERY: Duration = Duration::from_secs(10);
/// How often a connection that met another version of the file asks again, and how soon. The
/// machines behind one address may each name the same file their own way; the one whose name the
/// download began with answers one in so many times.
const ASK_AGAIN: u32 = 8;
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(200);
/// How long the browser reIDM names itself after may be quiet before another one takes its place.
const AGENT_KEPT: Duration = Duration::from_secs(3600);
/// Queue positions start here, so that *Move to top* has room below them for a very long time
/// before the list has to be numbered again.
const ORDER_BASE: u64 = 1 << 32;
/// How long a browser hand-off may spend checking the address. The browser is holding its own
/// copy meanwhile, so an answer has to come back promptly either way.
const PROBE_LIMIT: Duration = Duration::from_secs(12);

/// What the user (or browser extension) asks us to fetch.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Request {
    pub url: String,
    pub referer: Option<String>,
    pub cookie: Option<String>,
    pub user_agent: Option<String>,
    /// That is what the browser calls itself, as its extension said, and nobody's choice: a server that
    /// doesn't believe it of reIDM may hear another name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_of_browser: bool,
    /// Suggested file name (e.g. from the browser). Sanitised before use.
    pub filename: Option<String>,
    pub dir: Option<PathBuf>,
    /// Fetch through yt-dlp: `url` is then the page with the video, and this says which
    /// format. See [`media`](crate::media).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    /// A torrent: `url` is then a magnet link or the address of a `.torrent` file. See
    /// [`torrent`](crate::torrent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent: Option<TorrentRequest>,
    /// What the finished file's checksum should be. Checked once it is in place; a file that
    /// differs is kept, and the download fails saying so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<Checksum>,
    /// An `Authorization` header (a Hugging Face token for a gated model). Kept like the
    /// cookies, and like them never shown back by the API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization: Option<String>,
    /// Those of the cookies that are for a whole domain, so that a server which sends the request
    /// on to another of its machines finds them there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub site_cookies: Vec<SiteCookie>,
    /// Where the browser started from, when redirects led it to `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Other addresses of the same file, for when this one gives up: see [`mirrors`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    /// Any other header to ask with, for the address's own host only; see [`headers`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<headers::Header>,
}

/// The address a link on a page had, before the server sent the browser on to one that may be
/// good for a minute only: asked again, it gives a new one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Origin {
    pub url: String,
    #[serde(default)]
    pub cookie: Option<String>,
    #[serde(default)]
    pub referer: Option<String>,
}

impl Request {
    /// Take out what signs somebody in, before the request is shown to anybody.
    pub fn hide_secrets(&mut self) {
        self.cookie = None;
        self.authorization = None;
        self.site_cookies.clear();
        self.origin = None;
        self.headers.clear();
    }
}

/// How to add a download, beyond what to fetch.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct AddOptions {
    /// Put it in the list without starting it — *Download Later*. It joins the scheduled
    /// queue, which the scheduler (or *Start queue*) starts.
    #[serde(default)]
    pub later: bool,
    /// For [`Manager::add_checked`]: refuse an address that answers with a web page. A link
    /// that looked like a file but leads to a login wall or a "your download will start" page
    /// is something for the browser to open, not for reIDM to save.
    #[serde(default)]
    pub refuse_html: bool,
    /// Into this named queue (implies `later`); `None` or 1 is *Download Later*.
    #[serde(default)]
    pub queue: Option<u32>,
    /// For [`Manager::add_checked`]: how many bytes the file has, as whoever holds the download
    /// now knows it. An address that answers with another number is refused: it is a different
    /// file, or a page saying that the link was used already.
    #[serde(default)]
    pub expect_size: Option<u64>,
    /// For [`Manager::add_checked`]: refuse when the check takes longer than this, in milliseconds.
    /// Only the check: once it is over, the download is taken, and refusing it then would leave
    /// two copies being fetched.
    #[serde(default)]
    pub within_ms: Option<u64>,
    /// When a file of its name is there already; `None` does as [`Settings::if_exists`] says.
    #[serde(default)]
    pub if_exists: Option<IfExists>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", content = "error")]
pub enum Status {
    Queued,
    Running,
    Paused,
    Done,
    Failed(String),
}

/// What `add` did with a URL that was already known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A new entry was created.
    New,
    /// The URL was already listed; nothing new was created. If it had stopped, it is running again.
    Existing,
    /// The URL was already downloaded and the file is still on disk.
    AlreadyComplete,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AddOutcome {
    pub id: u64,
    pub outcome: Outcome,
}

/// The file behind the address is not the one this download started with. Resuming would splice
/// two different files together, so it is never retried; the download has to start again.
///
/// With `alike`, it is as long as before and only named differently, which is also how the same
/// file looks on another of a site's servers. Nobody but the user can tell: see
/// [`Manager::same_file_after_all`].
#[derive(Debug)]
pub struct ChangedOnServer {
    why: String,
    alike: bool,
}

impl ChangedOnServer {
    fn new(why: impl Into<String>) -> Self {
        ChangedOnServer { why: why.into(), alike: false }
    }
}

impl std::fmt::Display for ChangedOnServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the file changed on the server since this download began ({}); restart the download to fetch the new version", self.why)?;
        if self.alike {
            write!(f, ". It is as long as before, though: if you know that it is the same, on another of the site's servers, right-click the download and choose Same file: check and carry on")?;
        }
        Ok(())
    }
}

impl std::error::Error for ChangedOnServer {}

/// An answer of another version than the one this download began with, though just as long: the
/// file has changed, or another of the server's machines answered. Its bytes are never used.
#[derive(Debug)]
struct OtherVersion(String);

impl std::fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server offers another version of the file ({})", self.0)
    }
}

impl std::error::Error for OtherVersion {}

/// What removing a download does with what it downloaded. Its unfinished data, reIDM's own
/// scratch space, always goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delete {
    /// The files stay where they are.
    #[default]
    Keep,
    /// To the Trash (the Recycle Bin on Windows), where the user can get them back. One that
    /// can't go there stays where it is.
    Trash,
    /// Deleted for good.
    ForGood,
}

/// A connection that stopped because its download's number of connections was lowered. Not a
/// failure: its range is handed back for the others.
#[derive(Debug)]
struct Shed;

impl std::fmt::Display for Shed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a connection stopped: fewer were asked for")
    }
}

impl std::error::Error for Shed {}

/// A stable identity for a URL, used to recognise a link we have already been given.
///
/// The fragment is dropped (it is not sent to the server) and the query's parameters are sorted
/// by name, so `?b=2&a=1` and `?a=1&b=2` are the same download. Everything else is kept: two
/// URLs that differ in host, path or query values really are different files. Repeated
/// parameters keep their order (`?id=2&id=1` is not `?id=1&id=2`), and values are encoded again
/// after decoding, so an encoded `&` in a value can't pass for a separator.
/// [`url_key`] of a link given as text; `None` when it isn't one.
pub fn link_key(link: &str) -> Option<String> {
    url::Url::parse(link.trim()).ok().map(|u| url_key(&u))
}

pub fn url_key(u: &url::Url) -> String {
    // A magnet link is its torrent, whatever trackers and name ride along.
    if u.scheme() == "magnet" {
        if let Some((_, xt)) = u.query_pairs().find(|(k, _)| k == "xt") {
            // Hex or base32, the same hash is the same torrent.
            return torrent::btih_hex(&xt).map_or_else(|| format!("magnet:{}", xt.to_ascii_lowercase()), |h| format!("magnet:urn:btih:{h}"));
        }
    }
    let mut q: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    q.sort_by(|a, b| a.0.cmp(&b.0));
    let query = if q.is_empty() { String::new() } else { format!("?{}", url::form_urlencoded::Serializer::new(String::new()).extend_pairs(q).finish()) };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    format!("{}{host}{port}{}{query}", u.scheme(), u.path())
}

/// Why a checked download wasn't added: its server answered 403, which some do to anybody but the browser.
#[derive(Debug)]
pub struct Forbidden(String);

impl std::fmt::Display for Forbidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Forbidden {}

/// Whether `i`, already known to have the right address, is the download `media` describes.
/// The same page in two formats, or two parts of its video, are two downloads.
fn same_media(i: &Item, media: Option<&Media>) -> bool {
    match (&i.request.media, media) {
        (Some(a), Some(b)) => a.same_as(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

fn url_key_of(raw: &str) -> Option<String> {
    url::Url::parse(raw).ok().map(|u| url_key(&u))
}

/// One byte range of a download.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segment {
    pub start: u64,
    /// Inclusive; `u64::MAX` when the length is unknown.
    pub end: u64,
    pub done: u64,
    #[serde(default)]
    pub finished: bool,
    /// A connection is transferring this range right now. Only meaningful while the download
    /// runs; it is cleared whenever the list is loaded.
    #[serde(default)]
    pub active: bool,
    /// Bytes promised to a write that is in flight, just past `done`. A split must not hand
    /// these to another connection.
    #[serde(skip)]
    claimed: u64,
}

impl Segment {
    fn new(start: u64, end: u64) -> Self {
        Segment { start, end, done: 0, finished: false, active: false, claimed: 0 }
    }

    pub fn complete(&self) -> bool {
        self.finished || (self.end != u64::MAX && self.done > self.end - self.start)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub request: Request,
    pub path: PathBuf,
    pub size: Option<u64>,
    pub downloaded: u64,
    pub status: Status,
    segments: Vec<Segment>,
    resumable: bool,
    /// When the download was queued, as unix seconds.
    #[serde(default)]
    pub added: u64,
    /// When a transfer last ran, as unix seconds. Shown as the "Last Try" column.
    #[serde(default)]
    pub last_try: Option<u64>,
    /// When the download completed, as unix seconds.
    #[serde(default)]
    pub finished_at: Option<u64>,
    /// The server's strong `ETag` from the first request. Sent as `If-Range` when resuming, so a
    /// file that changed in the meantime is noticed instead of being stitched onto the old bytes.
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    /// This download's own speed cap in bytes per second, on top of the global one.
    #[serde(default)]
    pub speed_limit: Option<u64>,
    /// This download's own number of connections, set while it runs or before; `None` follows
    /// the setting (and what each server has been seen to allow).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<usize>,
    /// Seconds spent downloading, over every run: what *Time taken* and the average speed are
    /// worked out from. Paused and queued time doesn't count.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active_secs: u64,
    /// Part of the scheduled queue (*Download Later*).
    #[serde(default)]
    pub scheduled: bool,
    /// With `scheduled`: which named queue, when not *Download Later* (queue 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<u32>,
    /// What a running download is busy with when its progress can't say it: a video download
    /// fetching yt-dlp, looking up the video, joining video and audio. Cleared when it stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A torrent's name, files, peers and what it has shared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent: Option<TorrentStatus>,
    /// A finished archive's extraction, when there has been one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted: Option<extract::Extraction>,
    /// The finished file is on its way to another folder, or didn't get there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<Relocation>,
    /// Where the unfinished data is, once there is some. Recorded rather than worked out again
    /// each time, so that changing the temporary folder (or losing the settings) does not start
    /// every unfinished download again from nothing and leave its old data behind. Lists from
    /// before 0.8 don't have it; their downloads find their part file where it always was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<PathBuf>,
    /// How the server packs the file for the way (`Content-Encoding`): unpacked at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    encoding: Option<String>,
    /// The file at `path` is this download's own earlier copy, which finishing may replace:
    /// set when a finished download is downloaded again. Anything else already at `path` when a
    /// download finishes is kept, and the download takes another name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    replace: bool,
    /// Where that earlier copy waits while yt-dlp fetches the video again: it goes once the new
    /// one is there, and back to its place when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    old_copy: Option<PathBuf>,
    /// The file at `path` is this download, whole, though it is not `Done` yet: its checksum is
    /// still being worked out, say. Only a file known to be the download's own is ever deleted
    /// with it, and one in place is never fetched again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    placed: bool,
    /// Its place in the queue: of the downloads waiting, the lowest starts first. Lists from
    /// before 0.8 have none; they are given one in id order when loaded.
    #[serde(default)]
    pub order: u64,
    /// Whether the finished file matched [`Request::checksum`]; `None` when there was none to
    /// check, or it has not been checked yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_ok: Option<bool>,
    /// Stopped because the disk was too full to carry on; started again by itself once there
    /// is room (see [`Manager::spawn_space_watch`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting_for_space: bool,
    /// It failed for a reason that may pass: when it is started again by itself, and how often it
    /// was. Kept while it runs, to count; see [`Item::retry_at`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// What to do when a file of its name is there already: asked again when the server gives it
    /// another name.
    #[serde(default, skip_serializing_if = "IfExists::is_number")]
    if_exists: IfExists,
    /// The file that had the name it was to have, until that is settled: see [`existing`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub there: Option<Existing>,
    /// What the user's program had against the finished file; see [`after`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_said: Option<String>,
    /// It records something live; see [`Item::is_recording`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    recording: bool,
}

impl Item {
    /// The byte ranges and how far each has got, for a segment map.
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Whether the file at `path` is this download's, and not one that was put there by something
    /// else while the download was unfinished (the browser's own copy, most often).
    fn owns_its_file(&self) -> bool {
        self.status == Status::Done || self.placed || self.replace || self.checksum_ok == Some(false)
    }

    /// When the server says the file was last changed, as unix seconds: its `Last-Modified`, or
    /// what an FTP server answers. Not a date that can only be a mistake: from before files had
    /// any (servers without a clock say 1970), or still to come.
    pub fn server_date(&self) -> Option<u64> {
        let s = self.last_modified.as_deref()?;
        let at = chrono::DateTime::parse_from_rfc2822(s).map(|t| t.timestamp()).or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").map(|t| t.and_utc().timestamp()));
        const YEAR_1980: u64 = 315_532_800;
        at.ok().and_then(|t| u64::try_from(t).ok()).filter(|t| (YEAR_1980..now_secs() + 86_400).contains(t))
    }

    /// Whether the server serves byte ranges, i.e. whether this download can be resumed.
    pub fn resumable(&self) -> bool {
        self.resumable
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Move a removed download's file (or a torrent's folder) to the Trash. One that can't go there
/// is left where it is and logged, rather than deleted for good.
fn trash_or_keep(path: &Path) {
    if path.symlink_metadata().is_err() {
        return;
    }
    if let Err(e) = disk::to_trash(path) {
        tracing::warn!("{} could not be moved to the Trash ({e}); it is left where it is", path.display());
    }
}

/// A connection that was turned away and leaves its range to the others, with the reason. Two may
/// leave at the same moment, each for the other: the last one then stays.
#[derive(Debug)]
struct Yielded(anyhow::Error);

impl std::fmt::Display for Yielded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "left to the other connections: {:#}", self.0)
    }
}

impl std::error::Error for Yielded {}

/// The shared state of one running download: which ranges exist, and how many connections are
/// still working on them.
#[derive(Default)]
struct Plan {
    segs: Vec<Segment>,
    /// Connections still running. The last one standing reports a failure instead of handing
    /// its range back, because there is nobody left to hand it to.
    workers: usize,
    /// How many there should be. More are added when it is raised; when it is lowered, the
    /// connections over it stop where they are, handing their ranges back.
    target: usize,
    /// Of `workers`, those told to stop that still have what they hold to write. They count as
    /// working until then: their range is theirs, so if the others finish first, one stays.
    leaving: usize,
    /// The server has just refused a connection, with this many left. That is its limit only if it
    /// goes on serving those: when it was too busy for anyone, they are refused as well.
    refused: Option<usize>,
    /// Connections whose request the server has accepted, and is answering now.
    served: usize,
    /// Another version of the file was offered in this run.
    other: bool,
    /// ...and the one this download has after it: both are there, on different machines.
    both: bool,
    /// Where a player waits for bytes that nobody has fetched yet (see `play`).
    wanted: Option<u64>,
    /// What connections have brought lately, in bytes per second: when, for which range, how much.
    paces: Vec<(Instant, usize, u64)>,
    /// The fastest any was in this run, over [`PACE_OVER`].
    best: u64,
    /// Crawling connections replaced in this run.
    replaced: u32,
}

/// How fast a connection brings its bytes, by the time spent waiting for the server and nothing else.
/// The speed limit and a slow disk hold a connection up just the same, and a new one wouldn't help.
#[derive(Default)]
struct Pace {
    waited: Duration,
    got: u64,
    /// How many times in a row it was slow.
    slow: u32,
}

impl Pace {
    fn rate(&self) -> u64 {
        (self.got as f64 / self.waited.as_secs_f64().max(0.001)) as u64
    }

    /// Its bytes per second, once it was waited for long enough to say.
    fn add(&mut self, waited: Duration, got: u64) -> Option<u64> {
        self.waited += waited;
        self.got += got;
        (self.waited >= PACE_OVER).then(|| {
            let r = self.rate();
            (self.waited, self.got) = (Duration::ZERO, 0);
            r
        })
    }
}

/// One connection being served, counted in its [`Plan`] until dropped.
struct Served<'a>(&'a Mutex<Plan>);

impl<'a> Served<'a> {
    fn begin(plan: &'a Mutex<Plan>) -> Self {
        plan.lock().unwrap().served += 1;
        Served(plan)
    }
}

impl Drop for Served<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).served -= 1;
    }
}

/// An extraction under way, counted until dropped.
struct Extracting(Arc<Inner>);

impl Extracting {
    fn begin(m: &Manager) -> Self {
        m.0.extracting.fetch_add(1, Ordering::SeqCst);
        Extracting(m.0.clone())
    }
}

impl Drop for Extracting {
    fn drop(&mut self) {
        self.0.extracting.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Plan {
    /// Whether the server has sent nothing yet but the beginning of the file.
    fn nothing_further_on(&self) -> bool {
        self.segs.iter().all(|s| s.start == 0 || s.done == 0)
    }

    /// Whether one more connection is to stop, those already stopping aside.
    fn one_too_many(&self) -> bool {
        self.workers.saturating_sub(self.leaving) > self.target.max(1)
    }

    /// Note that the connection with range `idx` brings `rate` bytes per second.
    fn paced(&mut self, idx: usize, rate: u64) {
        self.paces.retain(|(at, i, _)| *i != idx && at.elapsed() < PACE_HOLDS);
        self.paces.push((Instant::now(), idx, rate));
    }

    /// Whether the connection with range `idx` crawls while the server and the line can do better, so
    /// that a new one in its place is worth its cost. Where many are at work, the others take over what a
    /// slow one has left, down to a last piece too small to split: that piece counts, when it takes more
    /// than ten seconds and the others were four times as fast. One alone is compared with itself: under
    /// a twentieth of its best, six times in a row. A line that is slow is so for all, and at all times.
    fn crawls(&self, idx: usize, rate: u64, slow: &mut u32) -> bool {
        let s = &self.segs[idx];
        if self.replaced >= MOST_REPLACED || rate >= CRAWLS || s.end == u64::MAX {
            *slow = 0;
            return false;
        }
        let left = (s.end + 1).saturating_sub(s.start + s.done + s.claimed);
        let mut others: Vec<u64> = self.paces.iter().filter(|(at, i, _)| *i != idx && at.elapsed() < PACE_HOLDS).map(|p| p.2).collect();
        if !others.is_empty() && (left < 2 * MIN_PIECE || self.workers == 1) {
            others.sort_unstable();
            return left / rate.max(1) > 10 && rate.saturating_mul(4) < others[others.len() / 2];
        }
        *slow = if self.workers == 1 && rate.saturating_mul(20) < self.best { *slow + 1 } else { 0 };
        *slow >= 6
    }
}

/// A running download's stop signal: a flag for code that checks it, and a wake-up for code
/// that is waiting — on a server, on the speed limit — so that Pause takes effect at once
/// whatever the download is doing.
#[derive(Default)]
struct Cancel {
    flag: AtomicBool,
    /// The stop came from outside, not from a connection of the run itself.
    asked: AtomicBool,
    wake: tokio::sync::Notify,
}

/// The flag itself, for code that only looks at it now and then (`cancel.load(…)`). Stopping a
/// download goes through [`Cancel::set`], which also wakes whatever is waiting.
impl std::ops::Deref for Cancel {
    type Target = AtomicBool;
    fn deref(&self) -> &AtomicBool {
        &self.flag
    }
}

impl Cancel {
    fn set(&self) {
        self.asked.store(true, Ordering::SeqCst);
        self.halt();
    }

    /// One connection failed for good: stop the others.
    fn halt(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }

    /// Go on after a [`Cancel::halt`]. False when the download was told to stop as well.
    fn go_on(&self) -> bool {
        self.flag.store(false, Ordering::SeqCst);
        // Looked at afterwards: a `set` before is seen here, and one after sets the flag again.
        if self.asked.load(Ordering::SeqCst) {
            self.flag.store(true, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Completes once the download has been told to stop.
    async fn cancelled(&self) {
        loop {
            let woken = self.wake.notified();
            tokio::pin!(woken);
            // Registered before the flag is looked at, so a `set` in between is not missed.
            woken.as_mut().enable();
            if self.flag.load(Ordering::SeqCst) {
                return;
            }
            woken.await;
        }
    }
}

/// How many bytes a running download has. Every change moves the list's revision on, so a
/// window asking "has anything changed?" sees progress too.
struct Progress {
    bytes: AtomicU64,
    rev: Arc<AtomicU64>,
}

impl Progress {
    fn load(&self, o: Ordering) -> u64 {
        self.bytes.load(o)
    }

    fn store(&self, v: u64, o: Ordering) {
        if self.bytes.swap(v, o) != v {
            self.touch();
        }
    }

    fn add(&self, n: u64) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
        self.touch();
    }

    fn sub(&self, n: u64) {
        // A compare-and-swap loop rather than `fetch_update`, which newer Rust deprecates under a
        // new name (`try_update`) that older toolchains don't have.
        let mut cur = self.bytes.load(Ordering::Relaxed);
        while let Err(seen) = self.bytes.compare_exchange_weak(cur, cur.saturating_sub(n), Ordering::Relaxed, Ordering::Relaxed) {
            cur = seen;
        }
        self.touch();
    }

    /// Something else about the download that a list shows has changed (which ranges are being
    /// worked on).
    fn touch(&self) {
        self.rev.fetch_add(1, Ordering::Relaxed);
    }
}

/// The handles a running download shares between its connections and the rest of the manager.
#[derive(Clone)]
struct Live {
    cancel: Arc<Cancel>,
    progress: Arc<Progress>,
    plan: Arc<Mutex<Plan>>,
    /// This download's own limit; the global one lives on the manager.
    limiter: Arc<Limiter>,
    /// Resume was pressed while this run was stopping: queue it again once it has stopped,
    /// instead of leaving it paused as if the click had not happened.
    requeue: Arc<AtomicBool>,
    /// Removed while running: the row as it was, and whether to delete its files. Its files are
    /// deleted once its connections have stopped writing them.
    removed: Arc<Mutex<Option<(Item, Delete)>>>,
    /// Stopped because the disk is too full to carry on, and why: it then waits for room
    /// instead of for the user.
    no_space: Arc<Mutex<Option<String>>>,
    /// The limit its named queue's running downloads share, when it is in one.
    queue_limiter: Option<Arc<Limiter>>,
    /// Its number of connections was raised: add them now rather than at the next top-up.
    retarget: Arc<tokio::sync::Notify>,
    /// It goes on, but doesn't count as one of those running at once: a torrent nobody shares.
    aside: Arc<AtomicBool>,
    /// The server refused it beside its other downloads: it goes back into the queue, to wait for those.
    makes_way: Arc<AtomicBool>,
    /// Stopped by *Stop and keep*: what was recorded so far is the finished download.
    keep: Arc<AtomicBool>,
}

impl Live {
    fn new(downloaded: u64, speed_limit: Option<u64>, rev: &Arc<AtomicU64>) -> Self {
        Live {
            cancel: Arc::default(),
            progress: Arc::new(Progress { bytes: AtomicU64::new(downloaded), rev: rev.clone() }),
            plan: Arc::default(),
            limiter: Arc::new(Limiter::new(speed_limit.unwrap_or(0))),
            requeue: Arc::default(),
            removed: Arc::default(),
            no_space: Arc::default(),
            queue_limiter: None,
            retarget: Arc::default(),
            aside: Arc::default(),
            makes_way: Arc::default(),
            keep: Arc::default(),
        }
    }

    /// Stop this run for want of space, saying why.
    fn stop_for_space(&self, why: String) {
        *self.no_space.lock().unwrap() = Some(why);
        self.cancel.set();
    }
}

/// What every connection of one run needs, built once per run.
struct RunCtx {
    id: u64,
    url: String,
    ask: follow::Asker,
    part: PathBuf,
    /// The part file, shared by every connection: each writes at its own offset.
    file: Arc<std::fs::File>,
    resumable: bool,
    size: Option<u64>,
    /// Nothing was on disk when the run began.
    fresh: bool,
    /// `If-Range` value: the strong `ETag` from the first response, when there was one.
    validator: Option<String>,
    /// The first response's `Last-Modified`: without an `ETag`, a different date on a later
    /// response is how a changed file shows.
    last_modified: Option<String>,
    /// Ranges can only be split when the server serves ranges of a file of known length.
    splittable: bool,
    live: Live,
    /// The settings when the run began: retries, time limits, the write buffer.
    opts: Settings,
}

impl RunCtx {
    /// How an answer with headers `h` shows that it is of another version than the one this
    /// download has: by its ETag, or for a server that gives none, by its date. Parts of
    /// different versions are never put together, however alike they may be.
    fn other_version(&self, h: &HeaderMap) -> Option<String> {
        let text = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok());
        match (&self.validator, &self.last_modified) {
            (Some(was), _) => {
                // `W/` says that it isn't meant for this; the name is still the name.
                let now = text(header::ETAG)?.trim_start_matches("W/");
                (now != was).then(|| format!("its ETag is {now}, it was {was}"))
            }
            (None, Some(was)) => text(header::LAST_MODIFIED).filter(|now| now != was).map(|now| format!("it was modified {now}; the download began with the version of {was}")),
            (None, None) => None,
        }
    }
}

pub(crate) fn yes() -> bool {
    true
}

struct Inner {
    db: Arc<DbCell>,
    /// Moves on with every change a list of downloads would show; see [`Manager::revision`].
    rev: Arc<AtomicU64>,
    /// What went wrong loading the list or settings, for the user to be told.
    warnings: Mutex<Vec<String>>,
    live: Mutex<BTreeMap<u64, Live>>,
    db_path: PathBuf,
    settings_path: PathBuf,
    settings: Mutex<Settings>,
    /// Held from reading the settings to having written them, so that of two changes at once the
    /// later one is the one saved, and neither writes into the other's file.
    saving_settings: Mutex<()>,
    /// What was running or waiting its turn when reIDM last stopped; see [`Manager::carry_on`].
    interrupted: Mutex<Vec<u64>>,
    /// When the browser in `Settings::browser_agent` last checked in.
    agent_heard: Mutex<Option<Instant>>,
    /// The service looks for downloads to try again (see `again.rs`): nobody else does.
    watching: AtomicBool,
    /// Archives being extracted now.
    extracting: std::sync::atomic::AtomicUsize,
    /// Finished files being copied to another drive.
    moves: Mutex<relocate::Moves>,
    /// Built from the settings (proxy, time limits), and built again when they change. A
    /// running download takes the new one for its next connection.
    http: RwLock<reqwest::Client>,
    /// The same over IPv4 only, once a server has refused over IPv6.
    http4: Mutex<Option<reqwest::Client>>,
    /// What to do when every download is done, and its countdown.
    when_done: Mutex<power::Countdown>,
    /// The global speed limit, shared by every connection of every download.
    limiter: Arc<Limiter>,
    /// A download waiting for the browser to supply a fresh address, and until when.
    refresh: Mutex<Option<(u64, Instant)>>,
    torrents: torrent::Engine,
    /// Held while a torrent is given to the engine, which numbers them by what it has stored: two
    /// added in the same moment get one number, and the second takes the first one's place.
    adding_torrent: tokio::sync::Mutex<()>,
    /// Turns for the user's program, which is run for each finished download.
    programs: tokio::sync::Semaphore,
    /// Held while a finished download takes another file's place.
    replacing: Mutex<()>,
    /// The torrent limits last given to the engine. Setting the same value again rebuilds the
    /// engine's token buckets with a fresh burst, so the 500 ms share update must not repeat one
    /// (the sentinel is a value no limit can take).
    torrent_down_bps: AtomicU64,
    torrent_up_bps: AtomicU64,
    /// How many connections each server allows, as learnt from its refusals.
    hosts: hosts::Hosts,
    /// Each named queue's shared speed limit, by queue.
    queue_limiters: Mutex<HashMap<u32, Arc<Limiter>>>,
    /// What each RSS feed has seen and taken.
    feeds: feeds::Store,
    /// Which hosts each debrid service supports.
    debrid_hosts: debrid::Hosts,
    /// What was downloaded, by day and site.
    stats: stats::Stats,
    /// Why downloads are held (a metered connection, a data quota used up): nothing starts while
    /// there is a reason.
    hold: Mutex<Option<String>>,
    /// yt-dlp met a certificate it doesn't know: it is told to trust the computer's own from
    /// then on.
    tools_trust_computer: AtomicBool,
    /// ffmpeg refused [`media`]'s option for Apple's players, which an older one doesn't know.
    ffmpeg_knows_no_timescale: AtomicBool,
    #[cfg(test)]
    faults: Arc<tests::Faults>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The saving thread writes what is pending, then ends.
        self.db.close();
    }
}

#[derive(Clone)]
pub struct Manager(Arc<Inner>);

/// This program's own file. Linux says `… (deleted)` once a package has put a newer one in its place while
/// this one runs: it is the newer one that is there to be started then.
pub fn this_program() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(in_its_place)
}

fn in_its_place(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")).map(PathBuf::from) {
        Some(new) if cfg!(target_os = "linux") && !exe.exists() && new.exists() => new,
        _ => exe,
    }
}

/// The folder of a **portable** copy: the one its programs are in, when a file named `portable`
/// (or `portable.txt`) is there. Such a copy keeps its list, settings and downloads in that
/// folder and registers nothing with the computer, so it can live on a USB stick.
pub fn portable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    portable_at(dir).then(|| dir.to_path_buf())
}

/// Is the folder `dir` a portable copy's?
pub fn portable_at(dir: &Path) -> bool {
    ["portable", "portable.txt"].iter().any(|n| dir.join(n).is_file())
}

/// Where the list, settings and token live. `REIDM_DATA_DIR` moves it — the only way to on
/// Windows and macOS, whose folders don't follow the environment the way `XDG_DATA_HOME` does.
/// A portable copy keeps them in `data` beside itself.
pub fn default_data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("REIDM_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    if let Some(p) = portable_dir() {
        return p.join("data");
    }
    directories::ProjectDirs::from("com", "Zektopic", "reIDM")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".reidm"))
}

/// Whether the saved settings in `data_dir` let reIDM serve other download managers' browser
/// extensions (`Settings::other_extensions`): for `reidm install-host`, which runs without the
/// service. A missing or unreadable file is a first run's setting, on.
pub fn other_extensions_on(data_dir: &Path) -> bool {
    std::fs::read(data_dir.join("settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["other_extensions"].as_bool())
        .unwrap_or(true)
}

/// The options as the service last saved them in `data_dir`, for what the window and the command line do by
/// themselves (looking for a new version, a page's links): they connect as the downloads do.
pub fn saved_settings(data_dir: &Path) -> Settings {
    std::fs::read(data_dir.join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| Settings::new(default_download_dir(), 8, settings::default_max_concurrent()))
}

pub fn default_download_dir() -> PathBuf {
    if let Some(p) = portable_dir() {
        return p.join("Downloads");
    }
    let dirs = directories::UserDirs::new();
    pick_download_dir(dirs.as_ref().and_then(|d| d.download_dir().map(Path::to_path_buf)), dirs.as_ref().map(|d| d.home_dir().to_path_buf()))
}

/// The system's Downloads folder; else `Downloads` in the home folder. A minimal Linux install
/// often has no `user-dirs.dirs`, and then the system names no Downloads folder at all: the
/// working directory (what this used to fall back to) is wherever the service happened to be
/// started — `/` for a login item — so downloads landed somewhere nobody would look.
fn pick_download_dir(system: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    system.or_else(|| home.map(|h| h.join("Downloads"))).unwrap_or_else(|| PathBuf::from("."))
}

/// Windows resolves these to devices whatever the extension, so a download named `NUL` would
/// silently write nowhere and still report success.
fn is_reserved_device(stem: &str) -> bool {
    let up = stem.to_ascii_uppercase();
    if matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let b = up.as_bytes();
    b.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) && b[3].is_ascii_digit()
}

/// Characters that reorder how text is displayed. In a file name they let `invoice<U+202E>fdp.exe`
/// show as `invoiceexe.pdf`: a program dressed as a document.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Cut a name to [`MAX_NAME_BYTES`], keeping its extension, so the file (and its part file,
/// whose name is longer) can be created at all.
fn shorten_name(name: String) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, format!(".{e}")),
        _ => (name.as_str(), String::new()),
    };
    let mut cut = MAX_NAME_BYTES - ext.len();
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{ext}", stem[..cut].trim_end())
}

/// Strip path separators and control characters so a hostile server/page cannot escape `dir`.
pub fn sanitize_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() || is_bidi_control(c) || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    let cleaned = shorten_name(cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string());
    if cleaned.is_empty() {
        return "download".into();
    }
    match cleaned.split('.').next() {
        Some(stem) if is_reserved_device(stem) => format!("_{cleaned}"),
        _ => cleaned,
    }
}

/// Split a `Content-Disposition` value on `;`, ignoring separators inside a quoted string, so a
/// name like `"a;b.zip"` keeps its extension.
fn split_params(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in v.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                cur.push(ch);
            }
            ';' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\""),
        None => s.to_string(),
    }
}

fn filename_from_disposition(v: &str) -> Option<String> {
    // RFC 6266: `filename*` (a percent-encoded, optionally language-tagged ext-value) takes
    // precedence over the plain `filename` parameter.
    let mut plain = None;
    for part in split_params(v) {
        let p = part.trim();
        // The names have no case, and there may be spaces around the `=`.
        let Some((k, rest)) = p.split_once('=') else { continue };
        let k = k.trim().to_ascii_lowercase();
        if k == "filename*" {
            let rest = unquote(rest);
            // charset ' language ' percent-encoded-value
            let mut it = rest.splitn(3, '\'');
            if let (Some(_charset), Some(_lang), Some(enc)) = (it.next(), it.next(), it.next()) {
                return Some(text_of(&percent_encoding::percent_decode_str(enc).collect::<Vec<u8>>()));
            }
        } else if k == "filename" {
            // `a%20b.zip`: encoded as in an address, though only `filename*` should be. Browsers
            // undo it as well.
            let name = unquote(rest);
            plain = Some(match percent_encoding::percent_decode_str(&name).decode_utf8() {
                Ok(d) if !name.contains(' ') => d.into_owned(),
                _ => name,
            });
        }
    }
    plain
}

/// Bytes that should be text: UTF-8, or else the older Latin-1, where every byte is a letter.
fn text_of(b: &[u8]) -> String {
    std::str::from_utf8(b).map(str::to_string).unwrap_or_else(|_| b.iter().map(|b| *b as char).collect())
}

fn filename_from_url(u: &url::Url) -> String {
    let seg = u.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    let decoded = percent_encoding::percent_decode_str(seg).decode_utf8_lossy().into_owned();
    if decoded.is_empty() { "download".into() } else { decoded }
}

/// `bytes 100-199/1000` → `(100, 199, Some(1000))`; `bytes 100-199/*` → `(100, 199, None)`.
fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim();
    let (range, total) = rest.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?, total.trim().parse().ok()))
}

/// Pick a path that is not already on disk *and* not already claimed by another download.
///
/// The second half matters: the `.reidm` part file does not appear until the probe finishes, so
/// two downloads started a second apart would otherwise both pick `foo.zip` and then write into
/// the same part file, corrupting each other.
fn unique_path(dir: &Path, name: &str, claimed: impl Fn(&Path) -> bool) -> PathBuf {
    let free = |p: &Path| !p.exists() && !part_path(p).exists() && !claimed(p);
    let mut p = dir.join(name);
    if free(&p) {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for n in 1.. {
        p = dir.join(format!("{stem} ({n}){ext}"));
        if free(&p) {
            break;
        }
    }
    p
}

/// Up to `want` names for a download that are free on disk — neither the file nor its part
/// file exists — best first. The list's own claims are checked later, under its lock; this is
/// here because it reads the folder, and on a slow or synced folder (OneDrive, iCloud, a
/// network share) one stat can take a long time: doing that under the list's lock would hold up
/// every task that needs the list, the window's polls among them.
fn free_names(dir: &Path, name: &str, want: usize) -> Vec<PathBuf> {
    let free = |p: &Path| !p.exists() && !part_path(p).exists();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut out = Vec::with_capacity(want);
    let mut p = dir.join(name);
    if free(&p) {
        out.push(p);
    }
    // Enough names for the usual case (many downloads of one file name, or none), but not a
    // thousand stats for a folder where every name is taken: the caller then chooses under the
    // lock, as it always used to.
    for n in 1..=1_000 {
        if out.len() >= want {
            break;
        }
        p = dir.join(format!("{stem} ({n}){ext}"));
        if free(&p) {
            out.push(p);
        }
    }
    out
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".reidm");
    PathBuf::from(s)
}

/// What `it`'s unfinished data is called in the folder it is kept in: a file, or for a video a
/// folder. `n` tells it from one already there (see [`Manager::begin_part`]).
fn part_name(it: &Item, n: u32) -> String {
    let id = if n == 0 { it.id.to_string() } else { format!("{}.{n}", it.id) };
    if it.request.media.is_some() {
        return format!("video-{id}");
    }
    let name = it.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{id}-{name}.reidm")
}

/// The ranges a fresh download starts with: one per connection when the server serves ranges
/// of a file large enough to be worth splitting, otherwise a single one.
fn initial_segments(size: Option<u64>, resumable: bool, connections: u64) -> Vec<Segment> {
    match (size, resumable) {
        // Nothing to fetch: the file is created empty and the download completes.
        (Some(0), _) => vec![],
        (Some(sz), true) if sz >= MIN_SPLIT => {
            let n = connections.max(1);
            let chunk = sz.div_ceil(n);
            (0..n).map(|i| Segment::new(i * chunk, ((i + 1) * chunk - 1).min(sz - 1))).filter(|s| s.start < sz).collect()
        }
        (Some(sz), _) => vec![Segment::new(0, sz.saturating_sub(1))],
        (None, _) => vec![Segment::new(0, u64::MAX)],
    }
}

/// How long a part file is at least that holds what `segs` say is done. A range nothing of which has come
/// says nothing of it, however far on it is: counted, a file that a backup brought back was taken for a
/// damaged one, and fetched from the beginning.
fn reaches(segs: &[Segment]) -> u64 {
    segs.iter().filter(|s| s.done > 0).map(|s| s.start + s.done).max().unwrap_or(0)
}

/// Give an idle connection something to do: first a range nobody is working on, then — for a
/// splittable download — the far half of the largest range another connection still has left.
fn claim(segs: &mut Vec<Segment>, splittable: bool) -> Option<usize> {
    if let Some(i) = segs.iter().position(|s| !s.active && !s.complete()) {
        segs[i].active = true;
        return Some(i);
    }
    if !splittable {
        return None;
    }
    let (i, pos, rem) = segs
        .iter()
        .enumerate()
        .filter(|(_, s)| s.active && s.end != u64::MAX && !s.complete())
        .filter_map(|(i, s)| {
            // Everything up to `pos` is written or being written by its owner.
            let pos = s.start + s.done + s.claimed;
            (s.end + 1).checked_sub(pos).map(|rem| (i, pos, rem))
        })
        .max_by_key(|&(_, _, rem)| rem)?;
    if rem < 2 * MIN_PIECE {
        return None;
    }
    let mid = pos + rem / 2;
    let mut piece = Segment::new(mid, segs[i].end);
    piece.active = true;
    segs[i].end = mid - 1;
    segs.push(piece);
    Some(segs.len() - 1)
}

/// Errors that no amount of retrying, and no other connection, can fix.
fn is_fatal(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ChangedOnServer>().is_some() || e.downcast_ref::<std::io::Error>().is_some()
}

/// The system refused to let reIDM write somewhere. What does that on Windows, in the user's own
/// folders, is most often its protection against ransomware, which says nothing of it by itself.
fn not_allowed() -> &'static str {
    if cfg!(windows) {
        "reIDM may not write there. Windows' Controlled folder access may be blocking it: allow reidm.exe in Windows Security › Virus & threat protection › Ransomware protection, or choose another folder; then resume the download"
    } else {
        "reIDM may not write there: choose another folder, or change that one's permissions, then resume the download"
    }
}

/// A failed write to the part file, said in a way that tells the user what to do.
fn write_error(e: std::io::Error, part: &Path) -> anyhow::Error {
    let what = match e.kind() {
        std::io::ErrorKind::NotFound => "it isn't there: connect the drive it is on, then resume the download; if it was deleted, start the download again from the beginning",
        std::io::ErrorKind::StorageFull => "the disk is full: free some space, then resume the download; what it has so far is kept",
        std::io::ErrorKind::FileTooLarge => "the drive can't hold a file this large (FAT32 drives stop at 4 GB): choose a folder on another drive",
        std::io::ErrorKind::PermissionDenied => not_allowed(),
        _ => "check the disk, then resume the download; what it has so far is kept",
    };
    anyhow::Error::new(e).context(format!("cannot write the download to {} — {what}", part.display()))
}

/// Where the finished file at `path` waits while download `id` is fetched again.
fn old_name(path: &Path, id: u64) -> PathBuf {
    let mut n = path.as_os_str().to_owned();
    n.push(format!(".old-{id}"));
    n.into()
}

/// Give a file set aside with [`old_name`] its name back. Where that is taken by now it gets a
/// free one, and `None` when it isn't there, or can't be moved.
fn put_back(aside: &Path) -> Option<PathBuf> {
    let name = aside.file_name()?.to_str()?;
    let name = &name[..name.rfind(".old-")?];
    if !aside.exists() {
        return None;
    }
    let to = unique_path(aside.parent()?, name, |_| false);
    match std::fs::rename(aside, &to) {
        Ok(()) => Some(to),
        Err(e) => {
            tracing::warn!("{} can't have its name back: {e}", aside.display());
            None
        }
    }
}

/// Sleep, but wake early when the download is stopped.
async fn nap(d: Duration, cancel: &Cancel) {
    tokio::select! {
        _ = tokio::time::sleep(d) => {}
        _ = cancel.cancelled() => {}
    }
}

/// Where the scheduler's next check starts from. When the clocks go back an hour, local time
/// repeats that hour: moving the mark back with it would make a start or stop in that hour fire
/// twice, so a step back of under two hours keeps the mark where it was until the clock has
/// caught up. A bigger step back is someone setting the clock, and is followed.
fn scheduler_mark(prev: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> chrono::NaiveDateTime {
    if now < prev && prev - now < chrono::Duration::hours(2) {
        prev
    } else {
        now
    }
}

/// The client every request reIDM makes goes through, built from the settings.
fn http_client(s: &Settings) -> Result<reqwest::Client> {
    Ok(http_builder(s)?.build()?)
}

pub(crate) fn http_builder(s: &Settings) -> Result<reqwest::ClientBuilder> {
    let b = reqwest::Client::builder()
        // A request that says who sent the link, or a service's own, keeps its own.
        .user_agent(s.agent())
        .connect_timeout(s.connect_timeout())
        // Per read, so it limits how long a server may go quiet, not how long a file may take.
        .read_timeout(s.idle_timeout())
        // A connection that died silently is noticed instead of being reused.
        .tcp_keepalive(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(30))
        .redirect(follow::policy())
        // The page's own stays, whatever the address before was.
        .referer(false)
        // The bytes on disk must be the bytes the server stores. With transparent
        // decompression a misconfigured server's `.gz` would be saved decompressed, and a
        // compressed response to a range request cannot be decoded at all.
        .no_gzip()
        .no_brotli();
    // A name with both kinds of address, for the tests: nothing outside gives one.
    #[cfg(test)]
    let b = b.resolve_to_addrs("two.example", &[std::net::SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], 0)), std::net::SocketAddr::from(([127, 0, 0, 1], 0))]);
    // Without any, TLS stays entirely the HTTP library's business.
    let b = if s.allowed_certificates.is_empty() { b } else { b.use_preconfigured_tls(certs::tls(&s.allowed_certificates, None)?) };
    s.proxy.configure(b)
}

/// A size as people read it: `1.5 GiB`.
pub(crate) fn human(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// What a first request tells us about a URL.
struct Probe {
    size: Option<u64>,
    resumable: bool,
    filename: Option<String>,
    etag: Option<String>,
    last_modified: Option<String>,
    /// The media type without parameters, lower-cased.
    content_type: Option<String>,
    /// How the file is packed for the way, if it is and reIDM knows how to unpack it.
    encoding: Option<String>,
    /// What reIDM had to call itself to be answered, when not what it does otherwise.
    agent: Option<String>,
    /// Where the redirects led.
    url: String,
}

impl Probe {
    /// What the file at `u` is called: as the server says, else as the address does, with the
    /// extension of its type where that has none.
    fn name(&self, u: &url::Url) -> String {
        let (name, from_address) = match &self.filename {
            Some(n) => (n.clone(), false),
            None => (filename_from_url(u), true),
        };
        category::typed_name(sanitize_filename(&name), self.content_type.as_deref(), from_address)
    }

    /// Whether what the address serves now is the file `it` holds, or began with: `None` when
    /// nothing says so either way.
    fn same_as(&self, it: &Item) -> Option<bool> {
        let both = |a: &Option<String>, b: &Option<String>| a.as_ref().zip(b.as_ref()).map(|(a, b)| a == b);
        let size = self.size.zip(it.size).map(|(a, b)| a == b);
        if size == Some(false) {
            return size;
        }
        both(&self.etag, &it.etag).or(both(&self.last_modified, &it.last_modified)).or(size)
    }
}

/// What a check found out about an address that may be in the list already.
#[derive(Clone, Copy)]
enum Listed {
    /// Nothing: go by the address.
    Unknown,
    /// It is this download.
    Is(u64),
    /// Every download with this address is of another file.
    Not,
}

/// What [`Manager::check`] leaves to be added.
enum Checked {
    Torrent(Vec<u8>),
    File(Option<Probe>, Listed),
}

/// A request checked and ready to go into the list; see [`Manager::prepare`].
struct Prepared {
    req: Request,
    /// The address's [`url_key`].
    key: String,
    dir: PathBuf,
    /// The file name it will most likely have.
    hint: String,
    probe: Option<Probe>,
    listed: Listed,
    /// The queue a rule puts it into, if it is new and nobody chose one.
    queue: Option<u32>,
    /// Names that are free on disk, best first (see [`free_names`]): chosen before the list is
    /// locked. The first one no other download has claimed is the one used.
    candidates: Vec<PathBuf>,
    /// The file that has the name it was to have.
    there: Option<Existing>,
}

/// What a change to the list leaves to do once the list is unlocked: file system work, which
/// must not hold up everything else waiting for the list, and starting downloads.
#[derive(Default)]
struct Effects {
    pump: bool,
    /// The unfinished data of downloads that start again, or go.
    parts: Vec<PathBuf>,
    /// Media downloads whose old pieces are to be found and deleted with their file. The scan
    /// reads the download folder, so it happens in `apply`, after the list is unlocked.
    leftovers_of: Vec<PathBuf>,
    /// Torrents to take out of the engine, with their files: the status (for its recorded
    /// files) and the download's path (which is the torrent's folder for several files).
    forget: Vec<(TorrentStatus, PathBuf)>,
}

impl Manager {
    /// Open with the default concurrency limit; see [`Manager::open_with`].
    pub fn open(data_dir: &Path, default_dir: PathBuf, connections: usize) -> Result<Self> {
        Self::open_with(data_dir, default_dir, connections, settings::default_max_concurrent())
    }

    /// `max_concurrent` is only the default for a first run; a saved `settings.json` wins.
    ///
    /// A damaged list or settings file does not stop reIDM: the previous copy is used, or an
    /// empty one, and [`Manager::warnings`] says what happened. A file that exists but can't be
    /// read at all is an error, because carrying on would save an empty list over it.
    pub fn open_with(data_dir: &Path, default_dir: PathBuf, connections: usize, max_concurrent: usize) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let mut warnings = Vec::new();
        let db_path = data_dir.join("downloads.json");
        let mut db: Db = store::load(&db_path, "download list", &mut warnings)?.unwrap_or_else(Db::fresh);
        db.next_id = db.next_id.max(db.items.keys().next_back().map_or(1, |k| k + 1));
        let mut interrupted = Vec::new();
        for it in db.items.values_mut() {
            // An extraction under way when reIDM stopped ended with it; left as it was, it would
            // say "extracting" for ever and refuse to be tried again.
            if matches!(it.extracted, Some(extract::Extraction::Running)) {
                it.extracted = Some(extract::Extraction::Failed { error: "reIDM was closed while extracting it; extract it again".into() });
            }
            if it.is_moving() {
                it.moving = Some(Relocation::cut_off());
            }
            // Anything that was running when we last exited is now paused, and what it was busy
            // with is over. The service starts it again; whoever else opens a list (`reidm get`)
            // starts only what it was asked for.
            if it.status == Status::Running || it.status == Status::Queued {
                it.status = Status::Paused;
                it.note = None;
                interrupted.push(it.id);
            }
            // and nothing is transferring
            for s in &mut it.segments {
                s.active = false;
            }
        }
        // Lists from before the queue had an order: in the order they were added.
        let mut next_order = db.items.values().map(|i| i.order).max().map_or(ORDER_BASE, |m| (m + 1).max(ORDER_BASE));
        for it in db.items.values_mut().filter(|i| i.order == 0) {
            it.order = next_order;
            next_order += 1;
        }
        db.next_order = next_order;
        // Last: it also forgets the changes above, which are the list as loaded, not changes to it.
        db.reindex();
        // Saved options win over the values passed on the command line.
        let settings_path = data_dir.join("settings.json");
        let saved: Option<Settings> = store::load::<Settings>(&settings_path, "settings", &mut warnings)?.filter(|s| s.connections > 0);
        let mut settings = saved.unwrap_or_else(|| Settings::new(default_dir.clone(), connections, max_concurrent));
        settings.normalize();
        let http = match http_client(&settings) {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("{e:#}; reIDM connects the way the system says until the proxy is corrected in Options");
                tracing::warn!("{msg}");
                warnings.push(msg);
                http_client(&Settings { proxy: Proxy::default(), ..settings.clone() })?
            }
        };
        let limiter = Arc::new(Limiter::new(settings.effective_limit()));
        let rev = Arc::new(AtomicU64::new(1));
        let stats = stats::Stats::load(data_dir);
        stats.set_keep(settings.keep_statistics);
        Ok(Self(Arc::new(Inner {
            db: DbCell::start(db, db_path.clone(), rev.clone()),
            rev,
            warnings: Mutex::new(warnings),
            live: Mutex::new(BTreeMap::new()),
            db_path,
            settings_path,
            settings: Mutex::new(settings),
            saving_settings: Mutex::default(),
            interrupted: Mutex::new(interrupted),
            agent_heard: Mutex::default(),
            watching: AtomicBool::default(),
            extracting: Default::default(),
            moves: Mutex::default(),
            http: RwLock::new(http),
            http4: Mutex::default(),
            when_done: Mutex::default(),
            limiter,
            refresh: Mutex::new(None),
            torrents: Default::default(),
            adding_torrent: Default::default(),
            replacing: Mutex::default(),
            programs: tokio::sync::Semaphore::new(after::AT_ONCE),
            torrent_down_bps: AtomicU64::new(u64::MAX),
            hosts: hosts::Hosts::load(data_dir),
            queue_limiters: Mutex::default(),
            feeds: feeds::Store::load(data_dir),
            debrid_hosts: debrid::Hosts::default(),
            stats,
            hold: Mutex::default(),
            torrent_up_bps: AtomicU64::new(u64::MAX),
            tools_trust_computer: AtomicBool::default(),
            ffmpeg_knows_no_timescale: AtomicBool::default(),
            #[cfg(test)]
            faults: Arc::default(),
        })))
    }

    /// A number that changes whenever anything a list of downloads shows changes: a download
    /// added or removed, a status, a name, progress. Two equal readings mean nothing changed in
    /// between, so a window polling the list can skip the ones that are the same.
    pub fn revision(&self) -> u64 {
        self.0.rev.load(Ordering::Relaxed)
    }

    /// Write the list to disk now and wait (a few seconds at most) until it is there. For
    /// shutting down: changes are otherwise written within a couple of seconds. False when the
    /// write did not succeed in time.
    pub fn flush(&self) -> bool {
        self.stopped_well();
        let n = self.0.db.request_save(true);
        self.0.db.wait(n, Duration::from_secs(10))
    }

    /// What the user should know about the list's storage: a damaged file that was recovered
    /// from its backup (or could not be), or saves that are failing now.
    pub fn warnings(&self) -> Vec<String> {
        let mut w = self.0.warnings.lock().unwrap().clone();
        w.extend(self.0.db.save_error());
        w
    }

    /// Extract a finished archive into a folder beside it, in the background; its progress and
    /// outcome are the item's [`Item::extracted`]. Refused for what isn't a finished archive.
    pub fn extract(&self, id: u64) -> Result<()> {
        self.extract_with(id, None, false)
    }

    /// [`Manager::extract`] with this archive's own password, tried before the saved ones;
    /// `remember` saves it with them if it fits.
    pub fn extract_with(&self, id: u64, password: Option<String>, remember: bool) -> Result<()> {
        self.begin_extracting(id, password, remember, false)
    }

    /// `auto`: because it has finished, not because somebody asked.
    fn begin_extracting(&self, id: u64, password: Option<String>, remember: bool, auto: bool) -> Result<()> {
        let given = password.filter(|p| !p.is_empty());
        if let Some(p) = &given {
            settings::check_archive_password(p)?;
        }
        // Whichever volume of a split archive was chosen, its first one is where it begins.
        let id = self.volumes_of(id).and_then(|v| v.into_iter().find(|i| extract::kind_of(&i.path).is_some())).map_or(id, |i| i.id);
        let (path, url, referer) = {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get(&id).ok_or_else(|| anyhow!("download #{id} is not in the list"))?;
            if it.status != Status::Done {
                bail!("only a finished download can be extracted");
            }
            if it.torrent.is_some() || it.request.media.is_some() {
                bail!("a torrent's or a video's files are not extracted by reIDM");
            }
            if extract::kind_of(&it.path).is_none() {
                bail!("{} is not an archive reIDM extracts (ZIP, tar.gz, and with 7-Zip 7z and RAR)", it.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            }
            if matches!(it.extracted, Some(extract::Extraction::Running)) {
                bail!("it is being extracted already");
            }
            if it.is_moving() {
                bail!("it is being moved to another folder: extract it when it is there");
            }
            if !it.path.is_file() {
                bail!("{} is no longer there", it.path.display());
            }
            let what = (it.path.clone(), it.request.url.clone(), it.request.referer.clone());
            Self::set_extracted(&mut db, id, extract::Extraction::Running);
            what
        };
        let split = extract::volume_of(&path).is_some_and(|(_, n)| n > 0) || extract::volumes(&path).len() > 1;
        let me = self.clone();
        let under_way = Extracting::begin(self);
        tokio::task::spawn_blocking(move || {
            let _under_way = under_way;
            let floor = me.settings().min_free_space_mib << 20;
            let free = path.parent().and_then(|d| disk::free_space(d).ok()).map(|f| f.saturating_sub(floor));
            let passwords: Vec<String> = given.iter().cloned().chain(me.settings().archive_passwords).collect();
            let outcome = match extract::extract_or(&path, free, extract::find_seven_zip().as_deref(), &passwords, !(auto && split)) {
                Ok(extract::Extracted { folder, files, password, whole }) => {
                    if let Some(p) = given.filter(|_| remember && password == Some(0)) {
                        me.remember_archive_password(p);
                    }
                    // What came out of a download came from the internet as much as the
                    // archive did. Without its mark, a program inside would run unwarned.
                    if me.settings().mark_downloads {
                        disk::mark_tree(&folder, &url, referer.as_deref());
                    }
                    tracing::info!("download {id}: extracted {files} file(s) into {}", folder.display());
                    let trashed = auto && whole && files > 0 && me.settings().extract_then_trash && me.trash_archive(id, &path, &folder, files);
                    extract::Extraction::Done { folder, files, trashed }
                }
                Err(e) => {
                    tracing::warn!("download {id}: extraction failed: {e:#}");
                    extract::Extraction::Failed { error: format!("{e:#}") }
                }
            };
            Self::set_extracted(&mut me.0.db.lock().unwrap(), id, outcome);
            me.save();
        });
        Ok(())
    }

    /// The downloads that are volumes of the same split archive as `id`, this one among them; `None`
    /// when it is no volume, or the only one in the list.
    fn volumes_of(&self, id: u64) -> Option<Vec<Item>> {
        let db = self.0.db.lock().unwrap();
        let ids = Self::set_of(&db, id);
        (ids.len() > 1).then(|| ids.iter().filter_map(|i| db.items.get(i)).map(|i| (**i).clone()).collect())
    }

    fn set_of(db: &Db, id: u64) -> Vec<u64> {
        let plain = |i: &Item| i.request.media.is_none() && i.request.torrent.is_none();
        let set = |i: &Item| extract::volume_of(&i.path).filter(|_| plain(i)).map(|(set, _)| set);
        let Some(own) = db.items.get(&id).and_then(|i| set(i)) else { return vec![id] };
        db.items.values().filter(|i| i.id == id || set(i).as_ref() == Some(&own)).map(|i| i.id).collect()
    }

    /// How `id`'s extraction stands; every volume of the archive says so.
    fn set_extracted(db: &mut Db, id: u64, now: extract::Extraction) {
        for v in Self::set_of(db, id) {
            if let Some(it) = db.items.get_mut(&v).filter(|i| i.id == id || i.status == Status::Done) {
                it.extracted = Some(now.clone());
            }
        }
    }

    /// Download `id` has finished: whether an archive is to be extracted by itself now. A split one is
    /// when the last of its volumes in the list is here, whichever that is.
    fn whole_archive(&self, id: u64) -> bool {
        match self.volumes_of(id) {
            None => self.get(id).is_some_and(|it| it.request.media.is_none() && it.torrent.is_none() && extract::kind_of(&it.path).is_some()),
            Some(all) => {
                let first = all.iter().find(|i| extract::kind_of(&i.path).is_some());
                let ready = all.iter().all(|i| i.status == Status::Done && i.program_said.is_none() && !i.is_moving());
                // Two that finish together both come here; and one downloaded again is no reason to
                // extract what came out well.
                ready && first.is_some_and(|f| !matches!(f.extracted, Some(extract::Extraction::Running | extract::Extraction::Done { .. })))
            }
        }
    }

    /// Everything in the archive at `path` came out into `folder`: move it to the Trash, all its
    /// volumes. Other downloads of the list may be volumes, and get to know where their files went.
    /// False when the archive itself is still there.
    fn trash_archive(&self, id: u64, path: &Path, folder: &Path, files: usize) -> bool {
        let volumes = extract::volumes(path);
        // The first last: while it is there, nothing says that the archive is gone.
        for v in volumes.iter().rev() {
            // On Windows an antivirus may be looking at a file just written.
            let waits = [0, 2, 5, 15];
            let r = waits.iter().find_map(|s| {
                std::thread::sleep(Duration::from_secs(*s));
                match disk::to_trash(v) {
                    Err(_) if cfg!(windows) && *s != 15 => None,
                    r => Some(r),
                }
            });
            if let Some(Err(e)) = r {
                tracing::warn!("download {id}: {} could not be moved to the Trash ({e}); it is left where it is", v.display());
                return false;
            }
        }
        let mut db = self.0.db.lock().unwrap();
        let others: Vec<u64> = db.items.values().filter(|i| i.id != id && i.status == Status::Done && volumes.contains(&i.path)).map(|i| i.id).collect();
        for o in others {
            if let Some(it) = db.items.get_mut(&o) {
                it.extracted = Some(extract::Extraction::Done { folder: folder.to_path_buf(), files, trashed: true });
            }
        }
        true
    }

    fn remember_archive_password(&self, p: String) {
        {
            let mut s = self.0.settings.lock().unwrap();
            // The one used last is the likeliest next time.
            s.archive_passwords.retain(|q| *q != p);
            s.archive_passwords.insert(0, p);
        }
        if let Err(e) = self.save_settings() {
            tracing::warn!("the archive password could not be saved: {e:#}");
        }
    }

    /// What has been learnt about servers' connection limits, host by host.
    pub fn host_limits(&self) -> Vec<(String, hosts::Limit)> {
        self.0.hosts.list()
    }

    /// Forget a server's learnt limit (every server's for `None`); how many were forgotten.
    pub fn forget_host_limit(&self, host: Option<&str>) -> usize {
        self.0.hosts.forget(host)
    }

    pub fn settings(&self) -> Settings {
        self.0.settings.lock().unwrap().clone()
    }

    /// Update the download folder and/or connection count. Persisted immediately.
    pub fn set_settings(&self, dir: Option<PathBuf>, connections: Option<usize>, max_concurrent: Option<usize>) -> Result<()> {
        self.update_settings(SettingsPatch { default_dir: dir, connections, max_concurrent, ..Default::default() })
    }

    /// Apply a partial settings update. Persisted immediately; a new speed limit applies to
    /// transfers already running.
    pub fn update_settings(&self, patch: SettingsPatch) -> Result<()> {
        if let Some(d) = &patch.default_dir {
            std::fs::create_dir_all(d).with_context(|| format!("cannot use {} as the download folder", d.display()))?;
        }
        for (c, d) in patch.category_dirs.iter().flatten() {
            if !d.is_absolute() {
                bail!("the {} folder must be a full path, not {}", c.name(), d.display());
            }
            std::fs::create_dir_all(d).with_context(|| format!("cannot use {} as the {} folder", d.display(), c.name()))?;
        }
        for (c, d) in patch.categories.iter().flatten().filter_map(|c| Some((&c.name, c.folder.as_ref().filter(|d| d.is_absolute())?))) {
            std::fs::create_dir_all(d).with_context(|| format!("cannot use {} as the {c} folder", d.display()))?;
        }
        if let Some(d) = patch.temp_dir.as_ref().filter(|d| !d.as_os_str().is_empty()) {
            if !d.is_absolute() {
                bail!("the temporary folder must be a full path, not {}", d.display());
            }
            std::fs::create_dir_all(d).with_context(|| format!("cannot use {} as the temporary folder", d.display()))?;
        }
        if let Some(d) = patch.torrent_dir.as_ref().filter(|d| !d.as_os_str().is_empty()) {
            if !d.is_absolute() {
                bail!("the torrents' folder must be a full path, not {}", d.display());
            }
            std::fs::create_dir_all(d).with_context(|| format!("cannot use {} as the torrents' folder", d.display()))?;
        }
        if patch.debrid.is_some() {
            self.0.debrid_hosts.clear();
        }
        let nightly = patch.ytdlp_nightly;
        let limit = {
            let mut s = self.0.settings.lock().unwrap();
            // Applied to a copy first: a proxy the HTTP client can't use is refused with nothing
            // changed, rather than half applied.
            let mut next = s.clone();
            if next.apply(patch)?.client {
                *self.0.http.write().unwrap() = http_client(&next)?;
                *self.0.http4.lock().unwrap() = None;
            }
            if nightly.is_some_and(|n| n != s.ytdlp_nightly) {
                media::ytdlp_switched(self.data_dir());
            }
            *s = next;
            s.effective_limit()
        };
        self.0.limiter.set_rate(limit);
        self.torrents_switched();
        self.torrent_limits();
        self.0.stats.set_keep(self.0.settings.lock().unwrap().keep_statistics);
        self.queues_changed();
        self.feeds_changed();
        // Raising the limit should let waiting downloads start now, not at the next completion.
        self.pump();
        self.save_settings().context("the new options apply now, but could not be saved for next time")
    }

    /// The browser with reIDM's extension calls itself `agent`: so does reIDM from now on, for
    /// links that come without a name of their own. With two browsers, the first one heard stays:
    /// taking turns would write the settings and make a new client at every check-in.
    pub fn browser_agent(&self, agent: &str) -> Result<()> {
        if !agent.starts_with("Mozilla/") || !settings::is_header(agent) {
            return Ok(());
        }
        {
            let mut heard = self.0.agent_heard.lock().unwrap();
            let mut s = self.0.settings.lock().unwrap();
            let same = s.browser_agent == agent;
            if !same && heard.is_some_and(|t| t.elapsed() < AGENT_KEPT) {
                return Ok(());
            }
            *heard = Some(Instant::now());
            if same {
                return Ok(());
            }
            s.browser_agent = agent.to_string();
            *self.0.http.write().unwrap() = http_client(&s)?;
            *self.0.http4.lock().unwrap() = None;
        }
        self.save_settings()
    }

    /// The HTTP client as the settings have it now. Cheap: clients share their insides.
    pub(crate) fn http(&self) -> reqwest::Client {
        self.0.http.read().unwrap().clone()
    }

    /// [`Manager::http`] for addresses of the old kind only.
    fn http4(&self) -> Option<reqwest::Client> {
        let mut made = self.0.http4.lock().unwrap();
        if made.is_none() {
            let s = self.settings();
            *made = http_builder(&s).and_then(|b| Ok(b.local_address(std::net::IpAddr::from([0, 0, 0, 0])).build()?)).inspect_err(|e| tracing::warn!("no client for IPv4: {e:#}")).ok();
        }
        made.clone()
    }

    /// Ask through `ask`, and once more over IPv4 when the server refuses over IPv6. File hosts make a
    /// link for the address that opened the page: the browser's may have been the other kind. A server
    /// that then gives the file is asked that way for the rest of the download.
    pub(crate) async fn ask_for(&self, ask: &follow::Asker, extra: &[(header::HeaderName, String)]) -> Result<reqwest::Response, Trouble> {
        if let Some(http) = ask.over_v4().then(|| self.http4()).flatten() {
            return ask.send(&http, extra).await;
        }
        // Taken for each request, so a new proxy applies from the next connection on.
        let r = ask.send(&self.http(), extra).await?;
        // Through a proxy, it is the proxy's address, and the proxy connects as it likes.
        let direct = self.0.settings.lock().unwrap().proxy.mode != ProxyMode::Manual;
        let over_v6 = r.remote_addr().is_some_and(|a| a.ip().to_canonical().is_ipv6());
        if r.status() != reqwest::StatusCode::FORBIDDEN || !over_v6 || !direct || !ask.may_try_v4() {
            return Ok(r);
        }
        let Some(http) = self.http4() else { return Ok(r) };
        // Not all of the time the first answer has: without a way over IPv4 its refusal still counts.
        match tokio::time::timeout(Duration::from_secs(8), ask.send(&http, extra)).await {
            Ok(Ok(again)) if !(again.status().is_client_error() || again.status().is_server_error()) => {
                tracing::info!("{} refused over IPv6; downloading over IPv4", hosts::host_of(&ask.url).unwrap_or_default());
                ask.stay_over_v4();
                Ok(again)
            }
            _ => Ok(r),
        }
    }

    fn save_settings(&self) -> Result<()> {
        let _one = self.0.saving_settings.lock().unwrap();
        let s = self.0.settings.lock().unwrap().clone();
        store::write_atomic(&self.0.settings_path, &serde_json::to_vec_pretty(&s)?)
    }

    /// Have the list saved soon. Any change made through the list's lock is saved anyway; this
    /// is for code that wants to say so.
    fn save(&self) {
        self.0.db.request_save(false);
    }

    /// Have the list saved at once: for changes that must survive a crash a moment later — a
    /// download the browser has just let go of, a status the user chose.
    fn save_now(&self) {
        self.0.db.request_save(true);
    }

    /// Wait (without holding up the runtime) until what is in the list now is on disk.
    async fn persisted(&self) {
        let n = self.0.db.request_save(true);
        let db = self.0.db.clone();
        if !tokio::task::spawn_blocking(move || db.wait(n, Duration::from_secs(10))).await.unwrap_or(false) {
            tracing::warn!("the download list could not be saved in time; the download is running, but would be forgotten if reIDM stopped now");
        }
    }

    /// Directory holding `downloads.json` (and the daemon's API token, if it is serving a UI).
    /// Where unfinished downloads are kept: the user's temporary folder, or `parts` in the data
    /// folder.
    pub fn temp_dir(&self) -> PathBuf {
        let set = self.0.settings.lock().unwrap().temp_dir.clone();
        set.unwrap_or_else(|| self.data_dir().join("parts"))
    }

    /// The unfinished data of download `it`, once there is some: its part file, or the folder
    /// yt-dlp puts a video together in. Recorded since 0.8 (a video's since 0.31); one from
    /// before is in the temporary folder, or beside the final file if older still, and carries
    /// on there.
    fn begun(&self, it: &Item) -> Option<PathBuf> {
        if it.part.is_some() {
            return it.part.clone();
        }
        [part_path(&it.path), self.temp_dir().join(part_name(it, 0))].into_iter().find(|p| p.exists())
    }

    /// The folder a download going to `dest` is put together in. With no temporary folder
    /// chosen that is on the drive the download is for: in reIDM's data folder it would fill
    /// the system's drive, and be written a second time when it is copied to its own.
    fn unfinished_dir(&self, dest: &Path) -> PathBuf {
        let (chosen, downloads) = {
            let s = self.0.settings.lock().unwrap();
            (s.temp_dir.clone(), s.default_dir.clone())
        };
        if let Some(d) = chosen {
            return d;
        }
        let parts = self.data_dir().join("parts");
        let drive = disk::volume(dest);
        if drive.is_none() || drive == disk::volume(&parts) || disk::fills_with_zeros(dest) {
            return parts;
        }
        // One folder for all that goes to the drive, where the download folder is on it.
        let root = if disk::volume(&downloads) == drive { &downloads } else { dest };
        root.join(disk::BESIDE)
    }

    /// Where the unfinished data of `it` is, or will be.
    fn part_for(&self, it: &Item) -> PathBuf {
        self.begun(it).unwrap_or_else(|| self.unfinished_dir(it.path.parent().unwrap_or(&it.path)).join(part_name(it, 0)))
    }

    /// Where the unfinished data of `item` goes from now on. Settled and recorded the first time
    /// it runs, and made there and then: a folder beside the downloads may turn out not to take
    /// it (a share that is read-only, another user's folder), and then it is in reIDM's own.
    pub(crate) async fn begin_part(&self, item: &mut Item) -> Result<PathBuf> {
        if let Some(p) = &item.part {
            return Ok(p.clone());
        }
        let (me, it) = (self.clone(), item.clone());
        let part = tokio::task::spawn_blocking(move || {
            let part = me.part_for(&it);
            if !disk::is_beside(&part) {
                return part;
            }
            // Another reIDM (another user's, a portable copy) may keep its parts in the same
            // folder, under the same number and name: never one that is there already.
            let made = (0..100).map(|n| part.with_file_name(part_name(&it, n))).find_map(|p| match disk::create_part(&p, it.request.media.is_some()) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                r => Some(r.map(|_| p)),
            });
            match made {
                Some(Ok(p)) => p,
                r => {
                    if let Some(Err(e)) = r {
                        tracing::info!("download {}: cannot put its unfinished data in {} ({e}), so it goes to reIDM's data folder", it.id, part.display());
                    }
                    disk::tidy(&part);
                    me.data_dir().join("parts").join(part_name(&it, 0))
                }
            }
        })
        .await
        .map_err(|e| anyhow!("{e}"))?;
        item.part = Some(part.clone());
        let mut db = self.0.db.lock().unwrap();
        if let Some(slot) = db.items.get_mut(&item.id) {
            slot.part = item.part.clone();
        } else if let Some(l) = self.0.live.lock().unwrap().get(&item.id) {
            // Removed a moment ago: what goes with it includes this.
            if let Some((it, _)) = l.removed.lock().unwrap().as_mut() {
                it.part = item.part.clone();
            }
        }
        Ok(part)
    }

    /// Delete a download's unfinished data, and the folder beside the downloads if that was the
    /// last of it.
    fn delete_part(part: &Path) {
        let _ = if part.file_name().is_some_and(|n| n.to_string_lossy().starts_with("video-")) { std::fs::remove_dir_all(part) } else { std::fs::remove_file(part) };
        disk::tidy(part);
    }

    pub fn data_dir(&self) -> &Path {
        self.0.db_path.parent().unwrap_or(Path::new("."))
    }

    /// Every lock in this type must be taken `db` before `live`, and both before a download's
    /// own plan. Taking them the other way round would deadlock against `resume`/`start`, which
    /// hold `db` while taking `live`.
    pub fn list(&self) -> Vec<Item> {
        let mut items: Vec<Item> = self.0.db.lock().unwrap().items.values().map(|i| (**i).clone()).collect();
        let live = self.0.live.lock().unwrap();
        for it in &mut items {
            if let Some(l) = live.get(&it.id) {
                Self::overlay(it, l);
            }
        }
        items
    }

    /// The live state of a running download over its last checkpoint: the bytes received so
    /// far, and the ranges as they are now, so a segment map moves smoothly.
    fn overlay(it: &mut Item, l: &Live) {
        it.downloaded = l.progress.load(Ordering::Relaxed);
        let p = l.plan.lock().unwrap();
        if !p.segs.is_empty() {
            it.segments = p.segs.clone();
        }
    }

    /// The downloads added, changed or removed since revision `rev` (as [`Manager::revision`]
    /// said it), by id; `None` when `rev` is too long ago to say, and everything should be
    /// looked at again. Running downloads are always included: their progress moves the
    /// revision without being recorded one change at a time.
    pub fn changed_since(&self, rev: u64) -> Option<Vec<u64>> {
        let mut ids = self.0.db.changed_since(rev)?;
        ids.extend(self.0.live.lock().unwrap().keys().copied());
        ids.sort_unstable();
        ids.dedup();
        Some(ids)
    }

    /// Several downloads, as [`Manager::get`] gives each, under one lock: `None` for one that
    /// is no longer in the list.
    pub fn get_many(&self, ids: &[u64]) -> Vec<(u64, Option<Item>)> {
        let db = self.0.db.lock().unwrap();
        let live = self.0.live.lock().unwrap();
        ids.iter()
            .map(|id| {
                let it = db.items.get(id).map(|i| {
                    let mut it = (**i).clone();
                    if let Some(l) = live.get(id) {
                        Self::overlay(&mut it, l);
                    }
                    it
                });
                (*id, it)
            })
            .collect()
    }

    pub fn get(&self, id: u64) -> Option<Item> {
        let mut it = (**self.0.db.lock().unwrap().items.get(&id)?).clone();
        if let Some(l) = self.0.live.lock().unwrap().get(&id) {
            Self::overlay(&mut it, l);
        }
        Some(it)
    }

    /// Queue a download. Returns its id.
    ///
    /// Adding the same URL twice does not make a second copy: see [`Manager::add_detailed`].
    pub fn add(&self, req: Request) -> Result<u64> {
        Ok(self.add_detailed(req)?.id)
    }

    /// Queue a download and say what actually happened to it.
    ///
    /// Re-adding a URL resumes the existing entry rather than starting a duplicate, which is what
    /// makes "paste the link again" a sensible way to carry on an interrupted download.
    pub fn add_detailed(&self, req: Request) -> Result<AddOutcome> {
        self.add_with(req, AddOptions::default())
    }

    /// [`Manager::add_detailed`], with control over whether the download starts now.
    pub fn add_with(&self, req: Request, opts: AddOptions) -> Result<AddOutcome> {
        self.add_inner(req, opts, None, Listed::Unknown)
    }

    /// Add a download only once the address has been shown to work with the cookies, referer and
    /// user agent supplied — the check a browser hand-off needs. The browser is holding its own
    /// copy of the download while this runs; if reIDM cannot fetch the file (a one-time link the
    /// browser has already used, a header reIDM was not given), the error goes back and the
    /// browser keeps it, instead of the download being lost.
    ///
    /// What the check learns (size, name, range support) is kept, so the transfer does not ask
    /// the server a second time.
    /// Add a download whose check is already done, off the async runtime: choosing its name and
    /// deleting a re-download's old files read the download folder, which on a slow or synced
    /// one can take a while.
    async fn add_off_runtime(&self, req: Request, opts: AddOptions, probe: Option<Probe>, listed: Listed) -> Result<AddOutcome> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.add_inner(req, opts, probe, listed)).await.map_err(|e| anyhow!("cannot add the download: {e}"))?
    }

    async fn add_torrent_off_runtime(&self, bytes: Vec<u8>, dir: Option<PathBuf>, opts: AddOptions) -> Result<AddOutcome> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.add_torrent_file(&bytes, None, Vec::new(), dir, opts)).await.map_err(|e| anyhow!("cannot add the torrent: {e}"))?
    }

    pub async fn add_checked(&self, req: Request, opts: AddOptions) -> Result<AddOutcome> {
        // The browser lets go of its own copy once this answers, so what is added must be on
        // disk before it does: a crash a moment later must not lose the download entirely.
        let out = self.add_checked_inner(req, opts).await.map_err(|e| self.said_of_check(e))?;
        self.persisted().await;
        Ok(out)
    }

    /// Look at `req` as [`Manager::add_checked`] does, and add nothing. For a browser that can't hold a
    /// download without ending it: a link that works only once must be found out before that.
    pub async fn look(&self, mut req: Request, opts: AddOptions) -> Result<()> {
        self.cookie_policy(&mut req);
        self.check_in_time(&req, opts).await.map(drop).map_err(|e| self.said_of_check(e))
    }

    fn said_of_check(&self, e: anyhow::Error) -> anyhow::Error {
        let why = trouble::explain(&e, false, &self.settings().proxy);
        if matches!(e.downcast_ref::<Trouble>(), Some(Trouble::Refused { status, challenge, .. }) if *challenge || status.as_u16() == 403) {
            return Forbidden(why).into();
        }
        anyhow!(why)
    }

    async fn check_in_time(&self, req: &Request, opts: AddOptions) -> Result<Checked> {
        let check = self.check(req, opts);
        match opts.within_ms.map(Duration::from_millis) {
            Some(limit) => tokio::time::timeout(limit, check).await.map_err(|_| anyhow!("the server did not answer within {:.1}s, so the browser keeps the download", limit.as_secs_f64()))?,
            None => check.await,
        }
    }

    async fn add_checked_inner(&self, mut req: Request, opts: AddOptions) -> Result<AddOutcome> {
        self.cookie_policy(&mut req);
        match self.check_in_time(&req, opts).await? {
            Checked::Torrent(bytes) => self.add_torrent_off_runtime(bytes, req.dir, opts).await,
            Checked::File(probe, listed) => self.add_off_runtime(req, opts, probe, listed).await,
        }
    }

    /// Whether `req` can be fetched, and what the list has of it already: all that asks a server
    /// anything when adding a checked download.
    async fn check(&self, req: &Request, opts: AddOptions) -> Result<Checked> {
        // A torrent is checked by the torrent engine when it starts, not with a ranged GET —
        // except a .torrent file on the web, which is fetched here with the browser's cookies
        // (a private tracker wants them) and added from what arrives.
        let named_torrent = req.filename.as_deref().is_some_and(|f| f.to_ascii_lowercase().ends_with(".torrent"));
        if req.torrent.is_none() && req.media.is_none() && req.url.starts_with("http") && (named_torrent || torrent::is_torrent_url(&req.url)) {
            return Ok(Checked::Torrent(self.fetch_torrent_file(req).await?));
        }
        if req.torrent.is_some() || torrent::is_torrent_url(&req.url) {
            return Ok(Checked::File(None, Listed::Unknown));
        }
        let as_expected = |size: Option<u64>| match (opts.expect_size, size) {
            (Some(want), Some(got)) if want != got => Err(anyhow!("the link answers with {got} bytes, not the file of {want} bytes the browser is getting")),
            _ => Ok(()),
        };
        // An FTP address: signing in and asking its size is the check.
        if ftp::is_ftp(&req.url) && req.media.is_none() {
            let size = match tokio::time::timeout(PROBE_LIMIT, self.check_ftp(&req.url, PROBE_LIMIT)).await {
                Ok(r) => r?,
                Err(_) => return Err(Trouble::silent(&req.url, PROBE_LIMIT).into()),
            };
            as_expected(size)?;
            return Ok(Checked::File(None, Listed::Unknown));
        }
        let u = url::Url::parse(&req.url).context("invalid URL")?;
        if !matches!(u.scheme(), "http" | "https") {
            bail!("unsupported scheme {:?} (only http/https, ftp/ftps and magnet links)", u.scheme());
        }
        let key = url_key(&u);
        // A video page is not a file to check: yt-dlp resolves it when the download runs.
        if req.media.is_some() {
            return Ok(Checked::File(None, Listed::Unknown));
        }
        // The downloads that have this address already, the latest first.
        let mut known: Vec<Item> = self.0.db.lock().unwrap().with_key(&key).filter(|i| same_media(i, None)).cloned().collect();
        known.sort_unstable_by_key(|i| std::cmp::Reverse(i.id));
        // One that is being fetched right now shows that it can be, and needs no check.
        let fetching = known.iter().find(|i| self.0.live.lock().unwrap().get(&i.id).is_some_and(|l| !l.cancel.load(Ordering::SeqCst)));
        if let Some(it) = fetching.filter(|i| as_expected(i.size).is_ok()) {
            return Ok(Checked::File(None, Listed::Is(it.id)));
        }
        let p = match tokio::time::timeout(PROBE_LIMIT, self.probe(&self.asker(req))).await {
            Ok(r) => r?,
            Err(_) => return Err(Trouble::silent(&req.url, PROBE_LIMIT).into()),
        };
        if opts.refuse_html && p.content_type.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("text/html") || t.eq_ignore_ascii_case("application/xhtml+xml")) {
            let named_html = url_key(&u).rsplit('/').next().is_some_and(|n| {
                let n = n.split('?').next().unwrap_or(n).to_ascii_lowercase();
                n.ends_with(".html") || n.ends_with(".htm")
            });
            if !named_html {
                bail!("the link answers with a web page, not a file");
            }
        }
        as_expected(p.size)?;
        // Of the downloads with this address, the one that is this file. The browser gives up its
        // copy for it, so a finished one must be known to be the same: the address of a daily
        // export or a nightly build stays while the file changes. One that has to be fetched
        // anyway only must not be known to be another.
        let mut listed = if known.is_empty() { Listed::Unknown } else { Listed::Not };
        for it in &known {
            let here = it.status == Status::Done && tokio::fs::try_exists(&it.path).await.unwrap_or(false);
            let same = p.same_as(it);
            if same == Some(true) || !here && (same.is_none() || it.status == Status::Done) {
                listed = Listed::Is(it.id);
                break;
            }
        }
        Ok(Checked::File(Some(p), listed))
    }

    /// Check a request and work out where it goes, before the list is locked.
    fn prepare(&self, mut req: Request, probe: Option<Probe>) -> Result<Prepared> {
        if let Some(magnet) = torrent::magnet_of_hash(&req.url).filter(|_| req.media.is_none()) {
            req.url = magnet;
        }
        let u = url::Url::parse(req.url.trim()).context("invalid URL")?;
        // A magnet link, or a .torrent file's address, is a torrent to download — not the
        // .torrent file itself.
        if req.torrent.is_none() && req.media.is_none() && torrent::is_torrent_url(&req.url) {
            req.torrent = Some(TorrentRequest::default());
        }
        if req.torrent.is_some() {
            self.torrents_allowed()?;
        }
        let torrent_ok = req.torrent.is_some() && u.scheme() == "magnet";
        let ftp_ok = matches!(u.scheme(), "ftp" | "ftps") && req.media.is_none() && req.torrent.is_none();
        if ftp_ok {
            ftp::target(&req.url)?;
        }
        if !matches!(u.scheme(), "http" | "https") && !torrent_ok && !ftp_ok {
            bail!("unsupported scheme {:?} (only http/https, ftp/ftps and magnet links)", u.scheme());
        }
        req.tidy_mirrors();
        req.check_headers()?;
        if let Some(c) = req.checksum.take() {
            if req.media.is_some() || req.torrent.is_some() {
                bail!("a checksum can only be checked for a single file downloaded from a web address, not a video or a torrent");
            }
            req.checksum = Some(c.checked()?);
        }
        // Now rather than when it starts: another name halfway through would leave its pieces behind.
        if let Some(m) = req.media.as_mut().filter(|m| m.name.is_none() && req.filename.is_none()) {
            m.name = Some(self.0.settings.lock().unwrap().video_name.clone()).filter(|n| !n.is_empty());
        }
        if let Some(m) = &req.media {
            if !valid_format(&m.format) {
                bail!("not a format selector: {:?}", m.format);
            }
            if m.audio.as_deref().is_some_and(|a| !media::AUDIO_FORMATS.contains(&a)) {
                bail!("not an audio format reIDM converts to: {:?}", m.audio);
            }
            if m.audio_lang.as_deref().is_some_and(|l| media::sound_language(l).is_none()) {
                bail!("not a language code, such as de or pt-BR: {:?}", m.audio_lang);
            }
            m.check()?;
        }
        let torrent_name = req.torrent.is_some().then(|| torrent::magnet_name(&req.url).unwrap_or_else(|| filename_from_url(&u).trim_end_matches(".torrent").to_string()));
        // The caller's name first (the browser's choice), then the server's, then the URL's.
        let hint = req
            .filename
            .as_deref()
            .map(sanitize_filename)
            .or_else(|| probe.as_ref().filter(|_| req.media.is_none()).map(|p| p.name(&u)))
            .or(torrent_name.as_deref().filter(|n| !n.is_empty()).map(sanitize_filename))
            .unwrap_or_else(|| match &req.media {
                // yt-dlp names it after the title once it starts; until then, the video's
                // id (`watch?v=…`) says more than the page's name ("watch").
                Some(_) => sanitize_filename(&u.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.into_owned()).unwrap_or_else(|| filename_from_url(&u))),
                None => sanitize_filename(&filename_from_url(&u)),
            });
        let (dir, queue) = {
            let s = self.0.settings.lock().unwrap();
            let rule = s.rule_for(&req, &hint);
            let dir = req.dir.clone().or_else(|| s.folder_by_rule(rule?)).unwrap_or_else(|| match (&req.media, s.kind_of(&hint)) {
                (Some(m), _) if m.picture_only && s.sort_by_category => s.folder(Category::Images),
                // A video page has no telling extension; it is a video unless it is music.
                (Some(_), category::Kind::Built(Category::General)) if s.sort_by_category => s.folder(Category::Video),
                _ if req.torrent.is_some() => s.torrent_folder_for(&hint),
                _ => s.folder_for(&hint),
            });
            (dir, rule.and_then(|r| r.queue))
        };
        // Checked here, before the list is locked (see `free_names`).
        let candidates = free_names(&dir, &hint, 8);
        // yt-dlp names a video only later, and a torrent gets a folder of its own.
        let there = (req.media.is_none() && req.torrent.is_none()).then(|| dir.join(&hint)).and_then(|p| Existing::at(&p));
        Ok(Prepared { there, key: url_key(&u), req, dir, queue, hint, probe, listed: Listed::Unknown, candidates })
    }

    /// Put one prepared request into the list, or recognise it as one already there. The caller
    /// holds the list and the live set; `claimed` is every path the list's downloads use.
    fn place(&self, db: &mut Db, live: &BTreeMap<u64, Live>, p: Prepared, opts: AddOptions, claimed: &mut HashSet<PathBuf>, fx: &mut Effects) -> Result<AddOutcome> {
        // Into a named queue means waiting for that queue, as *Download Later* does.
        let opts = AddOptions { later: opts.later || opts.queue.is_some(), ..opts };
        let queue = opts.queue.filter(|q| *q != DEFAULT_QUEUE);
        let Prepared { mut req, key, dir, queue: by_rule, hint, probe, listed, candidates, there } = p;
        let existing = match listed {
            Listed::Unknown => db.with_key(&key).find(|i| same_media(i, req.media.as_ref())).map(|i| i.id),
            // Unless it was removed since.
            Listed::Is(id) => db.items.get(&id).map(|i| i.id),
            Listed::Not => None,
        };
        if let Some(id) = existing {
            let running = live.get(&id);
            let it = db.items.get_mut(&id).expect("indexed items are listed");
            // `req.filename` may carry a better name than the one we guessed last time.
            if it.request.filename.is_none() {
                it.request.filename = req.filename.as_deref().map(sanitize_filename);
            }
            // As may a checksum, given the second time round.
            if it.request.checksum.is_none() && req.checksum.is_some() && it.status != Status::Done {
                it.request.checksum = req.checksum.take();
            }
            if it.request.mirrors.is_empty() {
                it.request.mirrors = std::mem::take(&mut req.mirrors);
            }
            if running.is_none() {
                // The usual reason a download stopped is an expired session, and clicking the
                // link again is how the user hands over a fresh one. Same address, so these
                // are safe to take.
                let r = &mut it.request;
                if req.cookie.is_some() {
                    r.site_cookies = std::mem::take(&mut req.site_cookies);
                }
                if req.origin.is_some() {
                    r.origin = req.origin.take();
                }
                for (slot, new) in [(&mut r.cookie, &mut req.cookie), (&mut r.referer, &mut req.referer), (&mut r.user_agent, &mut req.user_agent)] {
                    if new.is_some() {
                        *slot = new.take();
                    }
                }
            }
            if it.status == Status::Done && running.is_none() {
                if it.path.exists() {
                    return Ok(AddOutcome { id, outcome: Outcome::AlreadyComplete });
                }
                // Finished, but the file has gone (deleted, moved): the browser would otherwise
                // be told "already downloaded" and give up its copy, and nobody would have it.
                tracing::info!("download {id} was complete, but {} is gone; downloading it again", it.path.display());
                self.reset_item(it, fx);
                if opts.later {
                    it.status = Status::Paused;
                    it.scheduled = true;
                    it.queue = queue;
                }
                return Ok(AddOutcome { id, outcome: Outcome::Existing });
            }
            if !opts.later {
                match running {
                    // Anything that had stopped is picked up again: re-adding the link is how you
                    // carry on an interrupted download. *Download Later* leaves it where it is.
                    None if matches!(it.status, Status::Paused | Status::Failed(_)) => {
                        it.status = Status::Queued;
                        it.retry = None;
                        fx.pump = true;
                    }
                    Some(l) if l.cancel.load(Ordering::SeqCst) => l.requeue.store(true, Ordering::SeqCst),
                    _ => {}
                }
            }
            return Ok(AddOutcome { id, outcome: Outcome::Existing });
        }

        let if_exists = opts.if_exists.unwrap_or_else(|| self.0.settings.lock().unwrap().if_exists);
        if let Some(t) = there.as_ref().filter(|_| if_exists == IfExists::Skip) {
            bail!("skipped: {} is there already", t.path.display());
        }

        let (opts, queue) = match by_rule.filter(|_| opts.queue.is_none()) {
            Some(q) => (AddOptions { later: true, ..opts }, Some(q).filter(|q| *q != DEFAULT_QUEUE)),
            None => (opts, queue),
        };
        let id = db.next_id;
        db.next_id += 1;
        // The disk was read before the lock; an unusual list that has claimed all of the names
        // checked falls back to reading it here.
        let path = candidates.into_iter().find(|c| !claimed.contains(c)).unwrap_or_else(|| unique_path(&dir, &hint, |p| claimed.contains(p)));
        claimed.insert(path.clone());
        if let Some(a) = probe.as_ref().and_then(|p| p.agent.clone()) {
            req.user_agent = Some(a);
        }
        let mut item = Item {
            id,
            request: req,
            path,
            size: None,
            downloaded: 0,
            status: if opts.later { Status::Paused } else { Status::Queued },
            segments: vec![],
            resumable: false,
            added: now_secs(),
            last_try: None,
            finished_at: None,
            etag: None,
            last_modified: None,
            speed_limit: None,
            max_connections: None,
            active_secs: 0,
            scheduled: opts.later,
            queue,
            note: None,
            torrent: None,
            extracted: None,
            moving: None,
            part: None,
            encoding: None,
            replace: false,
            old_copy: None,
            placed: false,
            order: db.next_order,
            checksum_ok: None,
            waiting_for_space: false,
            retry: None,
            if_exists,
            there: there.and_then(|t| t.under(if_exists)),
            program_said: None,
            recording: false,
        };
        db.next_order += 1;
        if let Some(p) = probe {
            let n = self.0.settings.lock().unwrap().connections as u64;
            item.segments = initial_segments(p.size, p.resumable, n);
            item.size = p.size;
            item.resumable = p.resumable;
            item.etag = p.etag;
            item.encoding = p.encoding;
            item.last_modified = p.last_modified;
        }
        db.insert(item);
        fx.pump |= !opts.later;
        Ok(AddOutcome { id, outcome: Outcome::New })
    }

    fn add_inner(&self, mut req: Request, opts: AddOptions, probe: Option<Probe>, listed: Listed) -> Result<AddOutcome> {
        self.cookie_policy(&mut req);
        let p = Prepared { listed, ..self.prepare(req, probe)? };
        std::fs::create_dir_all(&p.dir).with_context(|| format!("cannot use {} as the download folder", p.dir.display()))?;
        let mut fx = Effects::default();
        let out = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let mut claimed = Self::claimed_paths(&db);
            self.place(&mut db, &live, p, opts, &mut claimed, &mut fx)?
        };
        self.apply(fx);
        Ok(out)
    }

    /// The folders downloads were last asked to be saved in by name, the latest first.
    pub fn recent_dirs(&self, most: usize) -> Vec<PathBuf> {
        let db = self.0.db.lock().unwrap();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for d in db.items.values().rev().filter_map(|i| i.request.dir.as_ref()) {
            if !dirs.contains(d) {
                dirs.push(d.clone());
                if dirs.len() == most {
                    break;
                }
            }
        }
        dirs
    }

    /// Every path a download in the list will be saved to.
    fn claimed_paths(db: &Db) -> HashSet<PathBuf> {
        db.items.values().map(|i| i.path.clone()).collect()
    }

    /// Queue many requests, skipping duplicates, and report per-URL what happened.
    pub fn add_many(&self, reqs: Vec<Request>) -> Vec<(String, Result<AddOutcome>)> {
        self.add_many_with(reqs, AddOptions::default())
    }

    /// Like adding each in turn, but the list is locked and saved once for the lot: ten
    /// thousand links take a moment, not the minutes that saving the list after each took.
    pub fn add_many_with(&self, mut reqs: Vec<Request>, opts: AddOptions) -> Vec<(String, Result<AddOutcome>)> {
        for r in &mut reqs {
            self.cookie_policy(r);
        }
        let mut prepared: Vec<(String, Result<Prepared>)> = reqs.into_iter().map(|r| (r.url.clone(), self.prepare(r, None))).collect();
        // Each folder once, not once per link.
        let mut dirs: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
        for p in prepared.iter().filter_map(|(_, p)| p.as_ref().ok()) {
            dirs.entry(p.dir.clone()).or_insert_with(|| std::fs::create_dir_all(&p.dir).err().map(|e| format!("cannot use {} as the download folder: {e}", p.dir.display())));
        }
        for (_, p) in &mut prepared {
            if let Some(Some(e)) = p.as_ref().ok().and_then(|p| dirs.get(&p.dir)) {
                *p = Err(anyhow!("{e}"));
            }
        }
        let mut fx = Effects::default();
        let out = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let mut claimed = Self::claimed_paths(&db);
            prepared.into_iter().map(|(url, p)| (url, p.and_then(|p| self.place(&mut db, &live, p, opts, &mut claimed, &mut fx)))).collect()
        };
        self.apply(fx);
        out
    }

    /// Do what changing the list called for, once the list is no longer locked.
    fn apply(&self, fx: Effects) {
        for p in &fx.leftovers_of {
            // Scanned here, not while the list was locked: a slow or synced folder must not
            // hold up everything waiting for the list.
            for f in media::leftovers(p) {
                let _ = std::fs::remove_file(f);
            }
        }
        for p in &fx.parts {
            Self::delete_part(p);
        }
        for (t, path) in fx.forget {
            // The torrent engine looks at its files again, from nothing, and fetches what is wrong
            // or missing: they are known by their checksums, and nobody may have them any more.
            self.forget_torrent(t, path, Delete::Keep);
        }
        self.save_now();
        if fx.pump {
            self.pump();
        }
    }

    /// Start as many queued downloads as the concurrency limit allows.
    ///
    /// Called after anything that changes what is running: a new download, a pause, a removal, or
    /// a transfer finishing — often from several threads at once. A download is therefore marked
    /// live under the same locks that chose it: choosing under the lock and marking it live
    /// afterwards let two concurrent calls both pick the same download and run it twice, two
    /// transfers writing one part file until one renamed it away from under the other.
    pub fn pump(&self) {
        if self.0.hold.lock().unwrap().is_some() {
            return;
        }
        let limit = self.0.settings.lock().unwrap().max_concurrent.max(1);
        let mut to_start = Vec::new();
        {
            // db before live, like every other lock site in this type.
            let db = self.0.db.lock().unwrap();
            let mut live = self.0.live.lock().unwrap();
            let free = limit.saturating_sub(live.values().filter(|l| !l.aside.load(Ordering::SeqCst)).count());
            if free == 0 {
                return;
            }
            // A queued item that is not live is exactly one that is waiting for a slot; the
            // first in the queue's order goes first.
            let mut waiting: Vec<(u64, &Item)> = db.items.values().filter(|it| it.status == Status::Queued && !live.contains_key(&it.id)).map(|it| (it.order, &**it)).collect();
            waiting.sort_unstable_by_key(|(order, it)| (*order, it.id));
            // A named queue runs no more of its downloads at once than it allows.
            let queues = self.0.settings.lock().unwrap().queues.clone();
            let queue_of = |it: &Item| it.scheduled.then(|| it.queue.unwrap_or(DEFAULT_QUEUE));
            let mut running: HashMap<u32, usize> = HashMap::new();
            for id in live.iter().filter(|(_, l)| !l.aside.load(Ordering::SeqCst)).map(|(id, _)| id) {
                if let Some(q) = db.items.get(id).and_then(|it| queue_of(it)) {
                    *running.entry(q).or_default() += 1;
                }
            }
            let host = |it: &Item| hosts::host_of(&it.request.url);
            let mut served: Vec<String> = live.keys().filter_map(|id| host(db.items.get(id)?)).collect();
            let mut started = 0;
            for (_, it) in waiting {
                if started >= free {
                    break;
                }
                let h = host(it);
                if h.as_ref().is_some_and(|h| self.0.hosts.at_once(h).is_some_and(|n| served.iter().filter(|s| *s == h).count() >= n)) {
                    continue;
                }
                let q = queue_of(it);
                let def = q.and_then(|q| queues.iter().find(|d| d.id == q));
                if let Some(d) = def.filter(|d| d.max_concurrent > 0) {
                    if running.get(&d.id).copied().unwrap_or(0) >= d.max_concurrent {
                        continue;
                    }
                }
                let mut l = Live::new(it.downloaded, it.speed_limit, &self.0.rev);
                if let Some(d) = def {
                    *running.entry(d.id).or_default() += 1;
                    l.queue_limiter = Some(self.queue_limiter(d.id, d.speed_limit));
                }
                live.insert(it.id, l.clone());
                to_start.push((it.id, l));
                served.extend(h);
                started += 1;
            }
        }
        for (id, live) in to_start {
            self.launch(id, live);
        }
    }

    pub fn resume(&self, id: u64) -> Result<()> {
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            if it.status == Status::Done {
                bail!("already complete");
            }
            if let Some(l) = self.0.live.lock().unwrap().get(&id) {
                // Still stopping from a Pause a moment ago: start it again once it has stopped.
                if l.cancel.load(Ordering::SeqCst) {
                    l.requeue.store(true, Ordering::SeqCst);
                }
                return Ok(());
            }
            if let Some(it) = db.items.get_mut(&id) {
                it.status = Status::Queued;
                // It looks at the space again when it starts.
                it.waiting_for_space = false;
                it.retry = None;
            }
        }
        self.save_now();
        // Through the scheduler, so resuming twenty paused rows does not start twenty transfers.
        self.pump();
        Ok(())
    }

    /// Re-queue a finished download from its original URL, replacing what is on disk.
    pub fn redownload(&self, id: u64) -> Result<()> {
        let mut fx = Effects::default();
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            if it.is_moving() {
                bail!("its file is being moved to another folder: stop that first, or wait for it");
            }
            self.reset_item(it, &mut fx);
        }
        self.apply(fx);
        Ok(())
    }

    /// Make `it` a download that has not begun, and say what of its old one to delete.
    fn reset_item(&self, it: &mut Item, fx: &mut Effects) {
        fx.parts.extend(self.begun(it));
        // The file there now is this download's own (finished, or failed its checksum), so the
        // new one may take its place.
        it.replace = it.owns_its_file();
        it.placed = false;
        it.checksum_ok = None;
        it.waiting_for_space = false;
        it.retry = None;
        it.moving = None;
        it.extracted = None;
        it.program_said = None;
        it.segments.clear();
        it.downloaded = 0;
        it.size = None;
        it.resumable = false;
        it.etag = None;
        it.last_modified = None;
        it.encoding = None;
        it.finished_at = None;
        it.active_secs = 0;
        it.part = None;
        it.status = Status::Queued;
        if let Some(t) = it.torrent.as_mut() {
            fx.forget.push((t.clone(), it.path.clone()));
            // Its name, folder and files stay known, so that it carries on with its own files.
            (t.seeding, t.peers, t.uploaded, t.counted) = (false, 0, 0, 0);
            for f in &mut t.files {
                f.done = 0;
            }
        }
        if it.request.media.is_some() {
            // The finished file waits aside while yt-dlp runs, which would otherwise find it and
            // stop there: see `Manager::set_aside`. Its pieces go.
            fx.leftovers_of.push(it.path.clone());
        }
        fx.pump = true;
    }

    /// Stop a download if it is running, and start it again from the first byte.
    pub async fn restart(&self, id: u64) -> Result<()> {
        if !self.0.db.lock().unwrap().items.contains_key(&id) {
            bail!("no such download {id}");
        }
        if !self.stop_and_wait(id).await {
            bail!("download {id} is still stopping; try again in a moment");
        }
        // `redownload` deletes the old file and part file, which on a slow or synced folder can
        // take a while: not on the async runtime, whose workers serve every other request.
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.redownload(id)).await.map_err(|e| anyhow!("cannot restart download {id}: {e}"))?
    }

    /// Stop a download: a running one stops its connections; a queued one stays where it is
    /// instead of starting when a slot frees up.
    pub fn pause(&self, id: u64) {
        let paused = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            match live.get(&id) {
                Some(l) => {
                    // Pause after a Resume that was waiting for the stop: the Pause wins.
                    l.requeue.store(false, Ordering::SeqCst);
                    l.cancel.set();
                    false
                }
                None if db.items.get(&id).is_some_and(|i| i.status == Status::Queued) => {
                    if let Some(it) = db.items.get_mut(&id) {
                        it.status = Status::Paused;
                    }
                    true
                }
                // Waiting for space, or to be tried again: paused by the user, it waits for the
                // user instead.
                None if db.items.get(&id).is_some_and(|i| i.waiting_for_space || i.retry_at().is_some()) => {
                    if let Some(it) = db.items.get_mut(&id) {
                        it.waiting_for_space = false;
                        it.retry = None;
                        it.note = None;
                    }
                    true
                }
                None => false,
            }
        };
        if paused {
            self.save_now();
        }
    }

    /// Pause, and make sure nothing will start it again behind our back, before changing what a
    /// download *is*. True once its connections have stopped; false if they have not in time.
    async fn stop_and_wait(&self, id: u64) -> bool {
        self.pause(id);
        let deadline = Instant::now() + STOP_LIMIT;
        while self.0.live.lock().unwrap().contains_key(&id) {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    /// Take a download off the list; `delete_files` deletes what it downloaded too, for good. Its
    /// unfinished data always goes. See [`Manager::remove_with`].
    pub fn remove(&self, id: u64, delete_files: bool) {
        self.remove_with(id, if delete_files { Delete::ForGood } else { Delete::Keep })
    }

    /// Take a download off the list, and do `how` with what it downloaded. A running download's
    /// files are dealt with once its connections have stopped writing to them, not while they
    /// still are.
    pub fn remove_with(&self, id: u64, how: Delete) {
        let now = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let Some(it) = db.remove(id) else { return };
            if let Some(t) = &it.torrent {
                // Registered before the list lets go of it: a torrent added again right now
                // waits for the old copy to be gone instead of adopting the handle being
                // removed (whose delete would then take the new download's files).
                self.mark_forgetting(&t.info_hash);
            }
            match live.get(&id) {
                Some(l) => {
                    *l.removed.lock().unwrap() = Some((it, how));
                    l.cancel.set();
                    None
                }
                None => Some(it),
            }
        };
        if let Some(it) = now {
            self.purge_files(&it, how);
        }
        self.save_now();
        self.pump();
    }

    /// Delete a removed download's files.
    fn purge_files(&self, it: &Item, how: Delete) {
        // The part file is reIDM's own scratch space, so it always goes; leaving it behind
        // would make every later download of the same name pick "name (1).zip".
        if let Some(p) = self.begun(it) {
            Self::delete_part(&p);
        }
        if it.request.media.is_some() {
            for f in media::leftovers(&it.path) {
                let _ = std::fs::remove_file(f);
            }
        }
        // Its earlier copy, when it was being fetched again: back to its place, or gone with it.
        if let Some(aside) = &it.old_copy {
            match (how, put_back(aside)) {
                (Delete::ForGood, Some(p)) => {
                    let _ = std::fs::remove_file(p);
                }
                (Delete::Trash, Some(p)) => trash_or_keep(&p),
                _ => {}
            }
        }
        if let Some(t) = &it.torrent {
            // The torrent engine owns a torrent's files (one, or a folder of them).
            self.forget_torrent(t.clone(), it.path.clone(), how);
            return;
        }
        // "Remove and delete the file" must also work for finished downloads, which are the
        // ones people actually delete. An unfinished one has no file there yet: what is at its
        // path is someone else's.
        match how {
            _ if !it.owns_its_file() => {}
            Delete::Keep => {}
            Delete::ForGood => {
                let _ = std::fs::remove_file(&it.path);
            }
            // Only ever a file: a folder at that path is not this download's, whatever the list
            // says (`remove_file` refuses one by itself).
            Delete::Trash if it.path.symlink_metadata().is_ok_and(|m| m.is_dir()) => {
                tracing::warn!("{} is a folder, not this download's file; it is left where it is", it.path.display());
            }
            Delete::Trash => trash_or_keep(&it.path),
        }
    }

    /// Cap one download's speed (bytes per second), or lift its own cap with `None`. Takes
    /// effect immediately if it is running; the global limit still applies on top.
    pub fn set_speed_limit(&self, id: u64, limit: Option<u64>) -> Result<()> {
        let limit = limit.filter(|l| *l > 0);
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            it.speed_limit = limit;
            if let Some(l) = self.0.live.lock().unwrap().get(&id) {
                l.limiter.set_rate(limit.unwrap_or(0));
            }
        }
        self.save();
        Ok(())
    }

    /// This download's own number of connections (1–32), at once if it is running: more are
    /// opened straight away, and those over a lower number stop where they are and hand their
    /// ranges to the others. `None` goes back to the setting from its next start.
    pub fn set_connections(&self, id: u64, n: Option<usize>) -> Result<()> {
        if let Some(n) = n.filter(|n| !(1..=settings::MAX_CONNECTIONS).contains(n)) {
            bail!("{n} connections: choose 1 to {}", settings::MAX_CONNECTIONS);
        }
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            if it.torrent.is_some() || it.request.media.is_some() {
                bail!("torrents and videos are fetched by other engines, which choose their own connections");
            }
            it.max_connections = n;
            if let (Some(n), Some(l)) = (n, self.0.live.lock().unwrap().get(&id)) {
                let raised = {
                    let mut p = l.plan.lock().unwrap();
                    let raised = n > p.target;
                    p.target = n;
                    raised
                };
                if raised {
                    l.retarget.notify_one();
                }
            }
        }
        self.save();
        Ok(())
    }

    /// Move a download into or out of the scheduled queue.
    pub fn set_scheduled(&self, id: u64, scheduled: bool) -> Result<()> {
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            if scheduled && it.status == Status::Done {
                bail!("that download is already complete");
            }
            it.scheduled = scheduled;
            // In or out of *Download Later*: either way, no named queue.
            it.queue = None;
        }
        self.save();
        Ok(())
    }

    /// After the named queues changed: a new speed limit applies to what is running now, and a
    /// deleted queue's downloads go to *Download Later* rather than into no queue at all.
    fn queues_changed(&self) {
        let queues = self.settings().queues;
        {
            let mut m = self.0.queue_limiters.lock().unwrap();
            m.retain(|id, _| queues.iter().any(|q| q.id == *id));
            for q in &queues {
                if let Some(l) = m.get(&q.id) {
                    l.set_rate(q.speed_limit);
                }
            }
        }
        let moved = {
            let mut db = self.0.db.lock().unwrap();
            let gone: Vec<u64> = db.items.values().filter(|it| it.queue.is_some_and(|q| !queues.iter().any(|d| d.id == q))).map(|it| it.id).collect();
            for id in &gone {
                if let Some(it) = db.items.get_mut(id) {
                    it.queue = None;
                }
            }
            gone.len()
        };
        if moved > 0 {
            tracing::info!("{moved} download(s) moved to Download Later: their queue was deleted");
            self.save();
        }
    }

    /// The shared limiter of named queue `id`, at `rate` (bytes per second; 0 for none).
    fn queue_limiter(&self, id: u32, rate: u64) -> Arc<Limiter> {
        let mut m = self.0.queue_limiters.lock().unwrap();
        let l = m.entry(id).or_insert_with(|| Arc::new(Limiter::new(rate))).clone();
        if l.rate() != rate {
            l.set_rate(rate);
        }
        l
    }

    /// Move a download into queue `queue` (1 is *Download Later*), or out of every queue.
    pub fn set_queue(&self, id: u64, queue: Option<u32>) -> Result<()> {
        if let Some(q) = queue.filter(|q| *q != DEFAULT_QUEUE) {
            if !self.settings().queues.iter().any(|d| d.id == q) {
                bail!("there is no queue {q}");
            }
        }
        self.set_scheduled(id, queue.is_some())?;
        if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
            it.queue = queue.filter(|q| *q != DEFAULT_QUEUE);
        }
        self.save();
        Ok(())
    }

    fn in_queue(it: &Item, queue: u32) -> bool {
        it.scheduled && it.queue.unwrap_or(DEFAULT_QUEUE) == queue
    }

    /// Start every stopped download in queue `queue`. Returns how many were started.
    pub fn start_queue_id(&self, queue: u32) -> usize {
        let n = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let ids: Vec<u64> = db.items.values().filter(|it| Self::in_queue(it, queue) && !live.contains_key(&it.id) && matches!(it.status, Status::Paused | Status::Failed(_))).map(|it| it.id).collect();
            for id in &ids {
                if let Some(it) = db.items.get_mut(id) {
                    it.status = Status::Queued;
                    it.waiting_for_space = false;
                    it.retry = None;
                }
            }
            ids.len()
        };
        self.save();
        self.pump();
        n
    }

    /// Stop every download in queue `queue`. Returns how many were running.
    pub fn stop_queue_id(&self, queue: u32) -> usize {
        let running: Vec<u64> = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let (running, queued): (Vec<u64>, Vec<u64>) = db.items.values().filter(|i| Self::in_queue(i, queue) && (live.contains_key(&i.id) || i.status == Status::Queued || i.retry_at().is_some())).map(|i| i.id).partition(|id| live.contains_key(id));
            for id in queued {
                if let Some(it) = db.items.get_mut(&id) {
                    it.status = Status::Paused;
                    it.note = None;
                    it.retry = None;
                }
            }
            running
        };
        for id in &running {
            self.pause(*id);
        }
        self.save();
        running.len()
    }

    /// Start every stopped download in the scheduled queue (*Start queue*). They still go
    /// through the concurrency limit. Returns how many were started.
    pub fn start_queue(&self) -> usize {
        self.start_queue_id(DEFAULT_QUEUE)
    }

    /// Stop every download in the scheduled queue (*Stop queue*). Returns how many were stopped.
    pub fn stop_queue(&self) -> usize {
        self.stop_queue_id(DEFAULT_QUEUE)
    }

    /// Drop the browser's cookies from `req` unless the cookie setting lets its site have them.
    pub fn cookie_policy(&self, req: &mut Request) {
        let policy = self.0.settings.lock().unwrap().browser_cookies.clone();
        if let Some(o) = req.origin.as_mut().filter(|o| !policy.allows(&o.url)) {
            o.cookie = None;
        }
        if (req.cookie.is_some() || !req.site_cookies.is_empty()) && !policy.allows(&req.url) {
            tracing::debug!("not using the browser's cookies for {}: Options say not for that site", hosts::host_of(&req.url).unwrap_or_default());
            req.cookie = None;
            req.site_cookies.clear();
        }
    }

    /// What was downloaded, by day and by site.
    pub fn statistics(&self) -> stats::Data {
        self.0.stats.data.lock().unwrap().clone()
    }

    pub fn clear_statistics(&self) {
        self.0.stats.clear();
    }

    /// Why downloads are held, if they are.
    pub fn hold(&self) -> Option<String> {
        self.0.hold.lock().unwrap().clone()
    }

    /// Hold downloads for `why`, or let them run again (`None`). Holding stops what runs and puts
    /// it back to wait, so it carries on by itself once the hold ends.
    fn set_hold(&self, why: Option<String>) {
        let was = std::mem::replace(&mut *self.0.hold.lock().unwrap(), why.clone());
        match (was.is_some(), &why) {
            (false, Some(w)) => {
                tracing::info!("holding downloads: {w}");
                for l in self.0.live.lock().unwrap().values() {
                    l.requeue.store(true, Ordering::SeqCst);
                    l.cancel.set();
                }
            }
            (true, None) => {
                tracing::info!("downloads may run again");
                self.pump();
            }
            _ => {}
        }
    }

    /// Why the data quota holds downloads now, if it does.
    fn quota_reason(&self) -> Option<String> {
        let s = self.settings();
        let quota = s.data_quota_mib.checked_mul(1 << 20).filter(|q| *q > 0)?;
        let data = self.0.stats.data.lock().unwrap();
        let today = stats::today();
        let (used, per) = match s.data_quota_per {
            settings::QuotaPer::Day => (data.day(today).bytes, "today"),
            settings::QuotaPer::Month => (data.month(today).bytes, "this month"),
        };
        (used >= quota).then(|| format!("the data quota for {per} is used up ({} MiB of {} MiB)", used >> 20, s.data_quota_mib))
    }

    /// Count what arrives, keep the statistics saved, and hold downloads while the connection is
    /// metered or the data quota is used up (when asked to).
    fn spawn_network_watch(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut ticks: u64 = 0;
            let mut metered: Option<bool> = None;
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                ticks += 1;
                let running: Vec<(u64, u64, Option<String>)> = {
                    let db = me.0.db.lock().unwrap();
                    let live = me.0.live.lock().unwrap();
                    live.iter().map(|(id, l)| (*id, l.progress.load(Ordering::Relaxed), db.items.get(id).and_then(|i| hosts::host_of(&i.request.url)))).collect()
                };
                me.0.stats.sample(&running);
                if ticks.is_multiple_of(20) {
                    me.0.stats.save();
                }
                // Asked once a minute: the check runs a system program.
                if me.settings().pause_when_metered {
                    if ticks % 20 == 1 {
                        metered = tokio::task::spawn_blocking(network::metered).await.ok().flatten();
                    }
                } else {
                    metered = None;
                }
                let why = if metered == Some(true) { Some("the connection is metered".to_string()) } else { me.quota_reason() };
                if why != me.hold() {
                    me.set_hold(why);
                }
                // What reIDM carries on with after a restart: only now is it known whether
                // downloads may run at all on this connection.
                if ticks == 1 {
                    me.pump();
                }
            }
        });
    }

    /// Run the scheduler for as long as the process lives — and the look for room for
    /// downloads waiting for space. Call once, from the daemon.
    pub fn spawn_scheduler(&self) {
        self.spawn_space_watch();
        self.spawn_retry_watch();
        self.spawn_network_watch();
        self.spawn_torrent_watch();
        let me = self.clone();
        tokio::spawn(async move {
            let mut prev = chrono::Local::now().naive_local();
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let now = chrono::Local::now().naive_local();
                let s = me.settings();
                me.forget_finished();
                // *Download Later*'s schedule, then each named queue's.
                let schedules = std::iter::once((DEFAULT_QUEUE, "Download Later".to_string(), s.schedule.clone())).chain(s.queues.iter().map(|q| (q.id, q.name.clone(), q.schedule.clone())));
                // Feeds whose time has come, each checked on its own.
                for id in me.feeds_due() {
                    let m = me.clone();
                    tokio::spawn(async move {
                        if let Err(e) = m.check_feed(id).await {
                            tracing::warn!("feed {id}: {e:#}");
                        }
                    });
                }
                for (id, name, sched) in schedules {
                    match sched.due(prev, now) {
                        Some(schedule::Action::Start) => {
                            let n = me.start_queue_id(id);
                            tracing::info!("scheduler: started {name} ({n} download(s))");
                        }
                        Some(schedule::Action::Stop) => {
                            let n = me.stop_queue_id(id);
                            tracing::info!("scheduler: stopped {name} ({n} running)");
                        }
                        None => {}
                    }
                }
                prev = scheduler_mark(prev, now);
            }
        });
    }

    // ── refreshing an address ────────────────────────────────────────────

    /// Use the next download the browser hands over as `id`'s new address, for the next
    /// three minutes. This is *Refresh download address*: open the page again, click the
    /// link again, and the expired download carries on from where it was.
    pub fn arm_refresh(&self, id: u64) -> Result<()> {
        let db = self.0.db.lock().unwrap();
        let it = db.items.get(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
        if it.status == Status::Done {
            bail!("that download is already complete");
        }
        *self.0.refresh.lock().unwrap() = Some((id, Instant::now() + REFRESH_WINDOW));
        Ok(())
    }

    pub fn disarm_refresh(&self) {
        *self.0.refresh.lock().unwrap() = None;
    }

    /// The download waiting for a new address, if the window is still open.
    pub fn refresh_armed(&self) -> Option<u64> {
        match *self.0.refresh.lock().unwrap() {
            Some((id, until)) if Instant::now() < until => Some(id),
            _ => None,
        }
    }

    /// Consume the armed refresh, if any. Called by whatever receives the browser's next link.
    pub fn take_refresh_target(&self) -> Option<u64> {
        let mut g = self.0.refresh.lock().unwrap();
        let target = match *g {
            Some((id, until)) if Instant::now() < until => Some(id),
            _ => None,
        };
        *g = None;
        target
    }

    /// Whether what `p` found at a new address can carry on `item`: the same size, and byte
    /// ranges if bytes have already been downloaded.
    fn same_file(item: &Item, p: &Probe) -> Result<()> {
        let progressed = item.segments.iter().any(|s| s.done > 0 || s.finished);
        match (item.size, p.size) {
            (Some(was), Some(now)) if was != now => {
                bail!("the new address is a different file: it is {now} bytes, the download is {was} bytes")
            }
            (Some(_), None) if progressed => bail!("the new address does not say how large its file is, so it cannot be checked against this download"),
            _ => {}
        }
        if progressed && item.resumable && !p.resumable {
            bail!("the new address cannot continue a partial download (it does not serve byte ranges); restart the download instead");
        }
        Ok(())
    }

    /// The user says that the file didn't change, though the server names it differently now: the
    /// site has several servers, and each has a name of its own for it. Some of what is here is
    /// fetched again under the new name and compared; if it is all alike, the download takes that
    /// name and carries on. Without the user's word that would be a guess, and is never done.
    pub async fn same_file_after_all(&self, id: u64) -> Result<()> {
        /// How much is compared in each place.
        const SAMPLE: u64 = 256 << 10;
        if !self.stop_and_wait(id).await {
            bail!("download {id} is still stopping; try again in a moment");
        }
        let item = self.get(id).ok_or_else(|| anyhow!("no such download {id}"))?;
        let plain = item.request.media.is_none() && item.request.torrent.is_none() && !ftp::is_ftp(&item.request.url);
        let mut have: Vec<(u64, u64)> = item.segments.iter().filter(|s| s.done > 0).map(|s| (s.start, s.start + s.done)).collect();
        have.sort_unstable();
        let (Some(&(first, first_end)), Some(&(last, last_end))) = (have.first().filter(|_| plain && item.resumable && item.status != Status::Done), have.last()) else {
            bail!("there is nothing of this download to compare: resume it, or restart it");
        };
        let ask = self.asker(&item.request);
        let p = self.probe(&ask).await.map_err(|e| anyhow!(trouble::explain(&e, true, &self.settings().proxy)))?;
        if p.size != item.size || !p.resumable {
            bail!("it is another file: the server now has {} bytes, the download is of {}. Restart it to fetch the new one", p.size.map_or("no word on how many".into(), |n| n.to_string()), item.size.unwrap_or(0));
        }
        // The beginning, the end, and somewhere in between that nobody can know beforehand.
        let any = std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), id);
        let (a, b) = have[any as usize % have.len()];
        let at = a + any.rotate_left(17) % (b - a);
        let samples = [(first, first_end.min(first + SAMPLE)), (last.max(last_end.saturating_sub(SAMPLE)), last_end), (at, b.min(at + SAMPLE))];
        let part = self.part_for(&item);
        for (from, to) in samples {
            let mut extra = vec![(header::RANGE, format!("bytes={from}-{}", to - 1))];
            extra.extend(p.etag.clone().map(|e| (header::IF_RANGE, e)));
            let r = Self::answer(&ask.url, self.settings().connect_timeout(), self.ask_for(&ask, &extra)).await?;
            let is = |k: header::HeaderName, want: &Option<String>| want.is_none() || r.headers().get(k).and_then(|v| v.to_str().ok()) == want.as_deref();
            let range = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
            if range.is_none_or(|(a, b, _)| (a, b) != (from, to - 1)) || !is(header::ETAG, &p.etag) || !is(header::LAST_MODIFIED, &p.last_modified) {
                bail!("the server's answers differ from one to the next, so nothing can be compared; try again later");
            }
            let theirs = torrent::read_capped(r, SAMPLE as usize, self.settings().idle_timeout(), "part of the file").await?;
            let file = part.clone();
            let ours = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
                use std::io::{Read, Seek};
                let mut f = std::fs::File::open(file)?;
                f.seek(std::io::SeekFrom::Start(from))?;
                let mut v = Vec::new();
                f.take(to - from).read_to_end(&mut v)?;
                Ok(v)
            })
            .await
            .map_err(std::io::Error::other)?
            .map_err(|e| write_error(e, &part))?;
            if ours.is_empty() || ours != theirs {
                bail!("it is another file: what the server has now differs from what is here. Restart the download to fetch the new one");
            }
        }
        if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
            it.etag = p.etag;
            it.last_modified = p.last_modified;
        }
        self.save();
        tracing::info!("download {id}: the user says it is the same file, and it is as far as compared; carrying on");
        self.resume(id)
    }

    /// Point an unfinished download at a new address — the old one expired, or a mirror is
    /// faster — and carry on from where it was.
    ///
    /// The new address is checked first: it must serve a file of the same size, and it must
    /// serve ranges if bytes have already been downloaded. Anything else would quietly produce a
    /// file made of two different downloads.
    pub async fn refresh_address(&self, id: u64, new: Request) -> Result<()> {
        let u = url::Url::parse(new.url.trim()).context("invalid URL")?;
        if !matches!(u.scheme(), "http" | "https") {
            bail!("unsupported scheme {:?} (only http/https)", u.scheme());
        }
        let key = url_key(&u);
        {
            let db = self.0.db.lock().unwrap();
            let it = db.items.get(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            if it.request.media.is_some() {
                bail!("a video download finds its own address each time it runs; there is none to refresh");
            }
            if it.status == Status::Done {
                bail!("that download is already complete");
            }
            let other = db.with_key(&key).find(|i| i.id != id).map(|i| i.id);
            if let Some(other) = other {
                bail!("that address is already in the list as download #{other}");
            }
        }

        // Checked while the download carries on: a link that turns out to be some other file
        // leaves it exactly as it was.
        let item = self.get(id).ok_or_else(|| anyhow!("no such download {id}"))?;
        let mut req = item.request.moved_to(&u);
        // The new address comes from elsewhere than the old one's.
        req.origin = new.origin;
        if new.referer.is_some() {
            req.referer = new.referer;
        }
        if new.cookie.is_some() {
            req.cookie = new.cookie;
            req.site_cookies = new.site_cookies;
        }
        if new.user_agent.is_some() {
            req.user_agent = new.user_agent;
        }
        if new.authorization.is_some() {
            req.authorization = new.authorization;
        }
        self.cookie_policy(&mut req);
        let p = self.probe(&self.asker(&req)).await.map_err(|e| anyhow!("the new address does not work: {}", trouble::explain(&e, false, &self.settings().proxy)))?;
        Self::same_file(&item, &p)?;

        // Its connections are still using the old address.
        let was_active = item.status == Status::Queued || self.0.live.lock().unwrap().contains_key(&id);
        if !self.stop_and_wait(id).await {
            bail!("download {id} is still stopping; try again in a moment");
        }
        // Again, as it stopped: it may have got its first bytes while the new address was checked.
        let item = self.get(id).ok_or_else(|| anyhow!("download {id} was removed"))?;
        if let Err(e) = Self::same_file(&item, &p) {
            if was_active {
                let _ = self.resume(id);
            }
            return Err(e);
        }
        let progressed = item.segments.iter().any(|s| s.done > 0 || s.finished);

        let connections = self.0.settings.lock().unwrap().connections as u64;
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).ok_or_else(|| anyhow!("download {id} was removed"))?;
            // It may have finished from the old address while the new one was checked.
            if it.status == Status::Done {
                bail!("that download is already complete");
            }
            let new_url = std::mem::replace(&mut req.url, it.request.url.clone());
            it.request = req;
            // The validators of the new server, not the old one's: a mirror has its own ETags.
            it.etag = p.etag;
            it.encoding = p.encoding;
            it.last_modified = p.last_modified;
            if it.segments.is_empty() {
                // Never probed: let the next run do it from scratch with the new address.
                it.size = None;
            } else if !progressed {
                // Nothing downloaded yet, so the ranges can follow the new server: one that
                // doesn't serve ranges gets one connection, rather than five failures of "server
                // stopped honouring Range".
                it.resumable = p.resumable;
                it.size = p.size;
                it.segments = initial_segments(p.size, p.resumable, connections);
            }
            it.status = Status::Queued;
            it.retry = None;
            db.set_url(id, new_url);
        }
        self.save_now();
        self.pump();
        Ok(())
    }

    /// Run a download whose slot [`Manager::pump`] has already reserved in `live`.
    fn launch(&self, id: u64, live: Live) {
        let me = self.clone();
        tokio::spawn(async move {
            me.set_status(id, Status::Running);
            me.0.stats.begin(id, live.progress.load(Ordering::Relaxed));
            // Saved now, not at the first progress: a video download can spend a while fetching
            // yt-dlp first, and `reidm list` reads the saved list.
            me.save();
            let began = Instant::now();
            // A panic would leave the download running for ever, and its place taken.
            let mut tried = mirrors::Tried::default();
            let res = loop {
                match std::panic::AssertUnwindSafe(me.run(id, live.clone())).catch_unwind().await.unwrap_or_else(|_| Err(anyhow!("reIDM made a mistake with this download (its log says where); resume it to try again"))) {
                    Err(e) if me.on_to_mirror(id, &live, &e, &mut tried).await => {}
                    r => break r,
                }
            };
            let took = began.elapsed().as_secs();
            let mut again = None;
            let st = match res {
                Ok(true) => Status::Done,
                Ok(false) => Status::Paused,
                // Told to stop at that very moment: it has stopped, and starts when it is told to.
                Err(e) if live.cancel.asked.load(Ordering::SeqCst) && trouble::may_pass(&e) => {
                    tracing::info!("download {id}: {e:#}, as it was being stopped");
                    Status::Paused
                }
                Err(_) if live.makes_way.load(Ordering::SeqCst) => {
                    live.requeue.store(true, Ordering::SeqCst);
                    Status::Paused
                }
                Err(e) => {
                    tracing::warn!("download {id} failed: {e:#}");
                    again = me.next_try(id, &e);
                    if again.is_some() { Status::Paused } else { Status::Failed(me.explain(id, &e)) }
                }
            };
            let done = st == Status::Done;
            // What arrived since the statistics last looked counts too.
            let host = me.get(id).and_then(|i| hosts::host_of(&i.request.url));
            me.0.stats.end(id, live.progress.load(Ordering::Relaxed), host.as_deref());
            match &st {
                Status::Done => me.0.stats.finished(true),
                Status::Failed(_) => me.0.stats.finished(false),
                _ => {}
            }
            // Counted before the download stops counting: there is no moment in between at which
            // everything is done, and the computer may be shut down.
            let under_way = Extracting::begin(&me);
            let removed = {
                // Under both locks, so a Resume or Remove arriving now either sees the download
                // still live (and leaves its request in `live`) or sees it stopped.
                let mut db = me.0.db.lock().unwrap();
                let mut lv = me.0.live.lock().unwrap();
                lv.remove(&id);
                if let Some(it) = db.items.get_mut(&id) {
                    it.active_secs += took;
                    // An HTTP download's progress is what its last checkpoint made durable;
                    // videos and torrents keep their own count.
                    if it.request.media.is_some() || it.request.torrent.is_some() {
                        it.downloaded = live.progress.load(Ordering::Relaxed);
                    }
                    it.note = None;
                    it.recording = false;
                    it.retry = None;
                    if st == Status::Done {
                        it.finished_at = Some(now_secs());
                        // A finished download leaves the scheduled queue.
                        it.scheduled = false;
                        it.queue = None;
                        it.replace = false;
                        it.placed = false;
                    }
                    let no_space = live.no_space.lock().unwrap().take();
                    it.status = if st == Status::Paused && live.requeue.load(Ordering::SeqCst) {
                        Status::Queued
                    } else {
                        // Stopped by the disk filling up, not by the user: it says why, and
                        // starts again by itself once there is room.
                        if let (Status::Paused, Some(why)) = (&st, no_space) {
                            tracing::info!("download {id}: {why}");
                            it.note = Some(why);
                            it.waiting_for_space = true;
                        }
                        if let Some((r, why)) = again {
                            tracing::info!("download {id}: {why}");
                            it.note = Some(why);
                            it.retry = Some(r);
                        }
                        st
                    };
                }
                live.removed.lock().unwrap().take()
            };
            if let Some((it, how)) = removed {
                let me = me.clone();
                let _ = tokio::task::spawn_blocking(move || me.purge_files(&it, how)).await;
            }
            if done {
                // Its checksum was right, if it had one. An answer that comes later finds it done.
                let me = me.clone();
                let _ = tokio::task::spawn_blocking(move || me.take_the_place(id)).await;
            }
            if done && me.get(id).is_some_and(|i| i.torrent.is_some()) {
                me.drop_empty_files(id).await;
            }
            me.save_now();
            me.pump();
            // Not one that a scanner has something against.
            let fine = done && me.run_after(id, &under_way).await;
            // An archive is extracted when it is done, if the settings say so.
            if fine && me.settings().extract_archives && me.whole_archive(id) {
                if let Err(e) = me.begin_extracting(id, None, false, true) {
                    tracing::warn!("download {id}: not extracted: {e:#}");
                }
            }
        });
    }

    /// What went wrong with download `id`, and what to do about it.
    fn explain(&self, id: u64, e: &anyhow::Error) -> String {
        trouble::explain(e, self.get(id).is_some_and(|i| i.downloaded > 0), &self.settings().proxy)
    }

    fn set_status(&self, id: u64, st: Status) {
        let mut db = self.0.db.lock().unwrap();
        if let Some(it) = db.items.get_mut(&id) {
            if st == Status::Running {
                it.last_try = Some(now_secs());
                it.waiting_for_space = false;
            }
            it.recording = false;
            it.note = None;
            it.status = st;
        }
    }

    /// Set (or clear) what a running download is busy with; see [`Item::note`].
    fn set_note(&self, id: u64, note: Option<&str>) {
        // Looked at before it is taken for writing: taking it counts as a change, and a torrent
        // calls this twice a second.
        let changed = {
            let mut db = self.0.db.lock().unwrap();
            match db.items.get(&id) {
                Some(it) if it.note.as_deref() != note => {
                    if let Some(it) = db.items.get_mut(&id) {
                        it.note = note.map(str::to_string);
                    }
                    true
                }
                _ => false,
            }
        };
        // Saved, since `reidm list` reads the saved list; notes change a few times a download.
        if changed {
            self.save();
        }
    }

    /// What `req` is asked with. The password saved for its site is added here, for its address as
    /// it is now, and kept nowhere else: with a new address it stays behind.
    fn headers(&self, req: &Request) -> HeaderMap {
        let mut h = HeaderMap::new();
        for own in &req.headers {
            if let (Ok(k), Ok(mut v)) = (header::HeaderName::from_bytes(own.name.as_bytes()), HeaderValue::from_bytes(own.value.as_bytes())) {
                v.set_sensitive(true);
                h.insert(k, v);
            }
        }
        if let Some(v) = signin::header(&self.0.settings.lock().unwrap().sign_ins, req) {
            h.insert(header::AUTHORIZATION, v);
        }
        let mut put = |k: header::HeaderName, v: &Option<String>| {
            if let Some(Ok(hv)) = v.as_deref().map(|v| HeaderValue::from_bytes(v.as_bytes())) {
                h.insert(k, hv);
            }
        };
        // Never the part after `#`: a browser doesn't send it, and some sites keep keys there.
        put(header::REFERER, &req.referer.as_deref().and_then(|r| r.split('#').next()).map(str::to_string));
        put(header::COOKIE, &req.cookie);
        put(header::USER_AGENT, &req.user_agent);
        put(header::AUTHORIZATION, &req.authorization);
        h
    }

    /// How `req` is asked for: see [`follow::Asker`].
    fn asker(&self, req: &Request) -> follow::Asker {
        let free = self.0.settings.lock().unwrap().user_agent.is_empty();
        follow::Asker::new(req, self.headers(req)).with_free_name(free, req)
    }

    /// Wait for the head of the answer to a request to `url`.
    async fn answer(url: &str, within: Duration, rq: impl std::future::Future<Output = Result<reqwest::Response, Trouble>>) -> Result<reqwest::Response, Trouble> {
        match tokio::time::timeout(within, rq).await {
            Ok(r) => r,
            Err(_) => Err(Trouble::silent(url, within)),
        }
    }

    /// What a first request says about the file (see [`Manager::probe_once`]). reIDM calls itself
    /// what the user's browser does, which a few servers don't believe: they hang up, or answer
    /// 403. Those are asked once more under reIDM's own name, unless the name was chosen.
    async fn probe(&self, ask: &follow::Asker) -> Result<Probe> {
        let r = self.probe_once(ask).await;
        let Err(e) = &r else { return r };
        if !ask.may_change_name() {
            return r;
        }
        match e.downcast_ref::<Trouble>() {
            Some(t) if t.hung_up() => match self.probe_once(ask).await {
                Err(e) if e.downcast_ref::<Trouble>().is_some_and(Trouble::hung_up) => {}
                r => return r,
            },
            Some(Trouble::Refused { status, .. }) if *status == reqwest::StatusCode::FORBIDDEN => {}
            _ => return r,
        }
        ask.use_own_name(true);
        match self.probe_once(ask).await {
            Ok(p) => {
                tracing::info!("{} gives the file to reIDM, but not to one that says it is a browser", hosts::host_of(&ask.url).unwrap_or_default());
                Ok(Probe { agent: Some(follow::OWN_NAME.into()), ..p })
            }
            Err(_) => {
                ask.use_own_name(false);
                r
            }
        }
    }

    /// One 1-byte ranged GET tells us size, range support, name and validators in one request.
    async fn probe_once(&self, ask: &follow::Asker) -> Result<Probe> {
        let url = ask.url.as_str();
        let answer = self.0.settings.lock().unwrap().connect_timeout();
        let r = Self::answer(url, answer, self.ask_for(ask, &[(header::RANGE, "bytes=0-0".into())])).await?;
        // `416` is how a server reports "that range does not exist", which for `bytes=0-0`
        // means the resource is empty. Treating it as an error made zero-byte files
        // undownloadable. But only when it says that the file has 0 bytes: some servers answer so
        // to every range, whatever the file holds, and those are asked again without one.
        let refused = r.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE;
        let empty = refused && r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.split_once('/').is_some_and(|(_, total)| total.trim() == "0"));
        let r = match (refused, empty) {
            (true, false) => accepted(Self::answer(url, answer, self.ask_for(ask, &[])).await?)?,
            (_, true) => r,
            _ => accepted(r)?,
        };
        let partial = !empty && r.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        let h = r.headers();
        let text = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        let size = if empty {
            Some(0)
        } else if partial {
            text(header::CONTENT_RANGE).as_deref().and_then(parse_content_range).and_then(|(_, _, total)| total)
        } else {
            r.content_length()
        };
        // A weak ETag (`W/"…"`) may not be used in `If-Range`, so it is not kept.
        let etag = text(header::ETAG).filter(|e| !e.starts_with("W/") && !e.is_empty());
        // Many servers put the name in as it is, though a header's text should be ASCII.
        let filename = h.get(header::CONTENT_DISPOSITION).and_then(|v| filename_from_disposition(&text_of(v.as_bytes())));
        let last_modified = text(header::LAST_MODIFIED);
        let content_type = text(header::CONTENT_TYPE).map(|t| t.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
        let encoding = text(header::CONTENT_ENCODING).as_deref().and_then(encoding::known);
        let url = r.url().to_string();
        // Dropping the response closes the connection, so a server that ignored the range and
        // started sending the whole file is not read any further.
        drop(r);
        if shared::is_drives_page(&url, content_type.as_deref(), filename.is_some(), size) {
            bail!("Google Drive answers with a page instead of the file: too many people have downloaded it lately (it can take a day until it is given out again), or it isn't shared with everybody. Its address in the browser says which");
        }
        Ok(Probe { size, resumable: partial && size.is_some(), filename, etag, last_modified, content_type, encoding, agent: None, url })
    }

    /// Returns Ok(true) when finished, Ok(false) when paused/cancelled.
    async fn run(&self, id: u64, live: Live) -> Result<bool> {
        let fresh = self.get(id).is_some_and(|i| !i.segments.iter().any(|s| s.done > 0 || s.finished));
        let mut r = match self.run_once(id, live.clone()).await {
            Err(e) if fresh && self.fetch_whole(id, &live, &e) => self.run_once(id, live.clone()).await,
            r => r,
        };
        // Again and again if need be, as long as each new address brings the download on.
        let mut had = None;
        while let Err(e) = &r {
            let have = self.0.db.lock().unwrap().items.get(&id).map(|i| i.downloaded);
            if had.is_some_and(|had| have <= had) || !self.renew_address(id, &live, e).await {
                // Paused while the new address was asked for.
                return if had != Some(have) && live.cancel.asked.load(Ordering::SeqCst) && is_gone(e) { Ok(false) } else { r };
            }
            had = Some(have);
            r = self.run_once(id, live.clone()).await;
        }
        r
    }

    /// Download `id`, part of which is here, has just been refused with `e`: its address, which a
    /// server had sent the browser on to, may have been good for a minute only. The address the
    /// browser started from gives a new one, which takes its place if it is for the same file.
    async fn renew_address(&self, id: u64, live: &Live, e: &anyhow::Error) -> bool {
        if !is_gone(e) {
            return false;
        }
        let Some(item) = self.get(id).filter(|i| i.downloaded > 0) else { return false };
        let Some(origin) = item.request.origin.clone().filter(|o| url::Url::parse(&o.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))) else { return false };
        let req = Request { url: origin.url, cookie: origin.cookie, referer: origin.referer, user_agent: item.request.user_agent.clone(), ..Default::default() };
        // The connection that was refused stopped the others; Pause may come meanwhile.
        if !live.cancel.go_on() {
            return false;
        }
        let ask = self.asker(&req);
        let new = tokio::select! {
            p = tokio::time::timeout(PROBE_LIMIT, self.probe(&ask)) => p.ok().and_then(Result::ok),
            _ = live.cancel.cancelled() => None,
        };
        let Some(new) = new.filter(|n| n.same_as(&item) == Some(true) && n.resumable == item.resumable && n.url != item.request.url) else {
            live.cancel.halt();
            return false;
        };
        let mut db = self.0.db.lock().unwrap();
        let Some(it) = db.items.get_mut(&id) else { return false };
        let host = |u: &str| url::Url::parse(u).ok().map(|u| u.origin());
        if host(&it.request.url) != host(&new.url) {
            // Those were for the machine that had the file before.
            (it.request.cookie, it.request.authorization) = (None, None);
            it.request.site_cookies.clear();
            it.request.headers.clear();
        }
        db.set_url(id, new.url);
        drop(db);
        tracing::info!("download {id}: its address was good for a while only; carrying on with a new one from {}", hosts::host_of(&req.url).unwrap_or_default());
        self.save();
        true
    }

    /// Whether download `id`, which began in this run and has just failed with `e`, starts over
    /// with one request for the whole file. A server may promise parts and then give none, or
    /// name every answer differently, so that no two can be put together; one answer needs no
    /// other. Not once parts from further on have come, or much of the file: then there is
    /// something to lose, and what is here is kept.
    fn fetch_whole(&self, id: u64, live: &Live, e: &anyhow::Error) -> bool {
        if !(e.is::<ChangedOnServer>() || matches!(e.downcast_ref(), Some(Trouble::NoParts))) {
            return false;
        }
        let mut db = self.0.db.lock().unwrap();
        let Some(it) = db.items.get_mut(&id) else { return false };
        let Some(size) = it.size.filter(|_| it.resumable) else { return false };
        let mut plan = live.plan.lock().unwrap();
        let little = plan.nothing_further_on() && plan.segs.iter().map(|s| s.done).sum::<u64>() <= size / 2;
        if !little || !live.cancel.go_on() {
            return false;
        }
        tracing::info!("download {id}: {e:#}; fetching the file whole, over one connection");
        it.resumable = false;
        it.segments = initial_segments(Some(size), false, 1);
        it.downloaded = 0;
        // The parts of this run are shown over the list's for as long as there are any.
        *plan = Plan::default();
        true
    }

    /// Move a video's finished file out of the way of the run that fetches it again. The site may
    /// not have the video any more, so it is deleted only once the new one is there.
    async fn set_aside(&self, id: u64) -> Result<()> {
        let path = {
            let mut db = self.0.db.lock().unwrap();
            let Some(it) = db.items.get(&id).filter(|it| it.replace && it.old_copy.is_none()) else { return Ok(()) };
            let path = it.path.clone();
            // Recorded, and saved, before it is moved: a crash must not leave it unknown.
            let Some(it) = db.items.get_mut(&id) else { return Ok(()) };
            it.old_copy = Some(old_name(&path, id));
            it.replace = false;
            path
        };
        self.persisted().await;
        let aside = old_name(&path, id);
        let from = path.clone();
        match tokio::task::spawn_blocking(move || std::fs::rename(&from, &aside)).await.map_err(std::io::Error::other)? {
            // Deleted or moved since: there is nothing to keep.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                    it.old_copy = None;
                }
                Ok(())
            }
            Err(e) => {
                if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                    (it.old_copy, it.replace) = (None, true);
                }
                Err(anyhow::Error::new(e).context(format!("cannot move the file there now out of the way ({}): close the program that has it open, then resume the download", path.display())))
            }
            Ok(()) => Ok(()),
        }
    }

    /// The end of what [`Manager::set_aside`] began: with the new file `whole`, the old copy goes;
    /// else it is put back, and is the download's file again.
    fn settle_old_copy(&self, id: u64, whole: bool) {
        // One removed meanwhile is settled with its files (see `purge_files`).
        let Some(aside) = self.0.db.lock().unwrap().items.get(&id).and_then(|it| it.old_copy.clone()) else { return };
        let back = if whole {
            let _ = std::fs::remove_file(&aside);
            None
        } else {
            put_back(&aside)
        };
        if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
            it.old_copy = None;
            if let Some(p) = back {
                it.path = p;
                it.replace = true;
            }
        }
        self.save();
    }

    async fn run_once(&self, id: u64, live: Live) -> Result<bool> {
        #[cfg(test)]
        self.0.faults.run();
        let mut item = self.get(id).ok_or_else(|| anyhow!("vanished"))?;
        if let Some(why) = self.short_of_space(&item).await {
            live.stop_for_space(why);
            return Ok(false);
        }
        if item.request.media.is_some() {
            // yt-dlp has names of its own that sites know: only the user's choice replaces them.
            item.request.user_agent = item.request.user_agent.or(Some(self.settings().user_agent).filter(|a| !a.is_empty()));
            item.replace = false;
            self.set_aside(id).await?;
            let r = self.run_media(id, live, item).await;
            let me = self.clone();
            let whole = matches!(r, Ok(true));
            let _ = tokio::task::spawn_blocking(move || me.settle_old_copy(id, whole)).await;
            return r;
        }
        if item.request.torrent.is_some() {
            return self.run_torrent(id, live, item).await;
        }
        // The file is in place already, and only its checksum is left to check: stopped while that
        // was worked out, or it failed (the expected value may have been the wrong one).
        let whole = !item.segments.is_empty() && item.segments.iter().all(Segment::complete);
        if item.placed || item.checksum_ok == Some(false) && whole {
            if item.path.is_file() {
                self.verify_checksum(id).await?;
                return Ok(true);
            }
            // Moved or deleted since: whatever turns up at its path from now on isn't its own.
            if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
                slot.placed = false;
            }
        }
        if ftp::is_ftp(&item.request.url) {
            return self.run_ftp(id, live, item).await;
        }
        // A file host one of the debrid accounts supports: this run fetches the account's direct
        // link (asked afresh each time, since they expire), and the list keeps the host's link.
        let asked = item.request.clone();
        let (mut debrid_name, mut debrid_req, mut unasked) = (None, None, None);
        let accounts = self.settings().debrid;
        if !whole && accounts.iter().any(|a| a.enabled) {
            let http = self.http();
            let found = self.0.debrid_hosts.account_for(&http, &accounts, &item.request.url).await;
            unasked = found.as_ref().err().cloned();
            if let Ok(Some(a)) = found {
                let Some(d) = self.patiently(id, &live, || debrid::unrestrict(&http, &a, &item.request.url)).await? else { return Ok(false) };
                tracing::info!("download {id}: through {}", a.service.name());
                // The host's cookies and page mean nothing to the service's servers.
                item.request.url = d.link;
                item.request.hide_secrets();
                item.request.referer = None;
                debrid_name = d.filename.map(|n| sanitize_filename(&n));
                debrid_req = Some(item.request.clone());
            }
        }
        let ask = self.asker(&item.request);

        // What is known of the file from when it was added is about the host's own link, which
        // may be a web page: with a debrid service in it, the address is looked at again.
        let begun = item.segments.iter().any(|s| s.done > 0 || s.finished);
        if item.segments.is_empty() || !begun && (debrid_req.is_some() || unasked.is_some()) {
            let Some(p) = self.patiently(id, &live, || self.probe(&ask)).await? else { return Ok(false) };
            // A file host's "wait 60 seconds" page, say, when the service that would have given the
            // file could not say whether it knows the host.
            if let (Some(why), Some("text/html" | "application/xhtml+xml")) = (&unasked, p.content_type.as_deref()) {
                bail!("the link answers with a web page, not a file, and it is not known whether your account supports its site ({why}); resume the download to try again");
            }
            // The server's name can say a different type than the address did: file it in that
            // type's folder, unless a folder was asked for.
            let server_name = match url::Url::parse(&item.request.url) {
                _ if item.request.filename.is_some() => None,
                _ if p.filename.is_none() && debrid_name.is_some() => debrid_name.map(|n| category::typed_name(n, p.content_type.as_deref(), false)),
                // With nothing to add to the address's own name, the one chosen from it stays.
                Ok(u) => Some(p.name(&u)).filter(|n| p.filename.is_some() || *n != sanitize_filename(&filename_from_url(&u))),
                Err(_) => None,
            };
            let dir = match (&server_name, &item.request.dir) {
                (None, _) => None,
                (Some(_), Some(d)) => Some(d.clone()),
                (Some(n), None) => {
                    let s = self.0.settings.lock().unwrap();
                    Some(s.rule_for(&asked, n).and_then(|r| s.folder_by_rule(r)).unwrap_or_else(|| s.folder_for(n)))
                }
            };
            if let Some(d) = &dir {
                std::fs::create_dir_all(d)?;
            }
            // Read the folder before the lock (see `free_names`): the server's name may land in
            // a synced or slow folder, and the window's polls and the other downloads need the
            // list while this runs.
            let candidates = match (&dir, &server_name) {
                (Some(d), Some(name)) => free_names(d, name, 8),
                _ => Vec::new(),
            };
            let there = dir.as_ref().zip(server_name.as_ref()).and_then(|(d, n)| Existing::at(&d.join(n)));
            let n = self.0.settings.lock().unwrap().connections as u64;
            // The name is chosen and recorded under one lock: two downloads whose servers give
            // the same name must not both take it.
            {
                let mut db = self.0.db.lock().unwrap();
                let claimed: HashSet<PathBuf> = db.items.iter().filter(|(k, _)| **k != id).map(|(_, i)| i.path.clone()).collect();
                // Update in place rather than inserting: the download may have been removed while
                // the probe was in flight, and re-inserting would resurrect it.
                let Some(slot) = db.items.get_mut(&id) else { return Ok(false) };
                // Downloaded again, and still called what its own earlier file is: that is its place.
                let own = |d: &Path, name: &str| slot.replace && slot.path == d.join(name);
                if let Some((d, name)) = dir.as_ref().zip(server_name.as_ref()).filter(|(d, name)| !own(d, name)) {
                    if let Some(t) = there.as_ref().filter(|_| slot.if_exists == IfExists::Skip) {
                        // Said once. Resume means that it is wanted all the same.
                        slot.if_exists = IfExists::Number;
                        bail!("skipped: {} is there already. Resume downloads it under another name", t.path.display());
                    }
                    slot.path = candidates.into_iter().find(|c| !claimed.contains(c)).unwrap_or_else(|| unique_path(d, name, |p| claimed.contains(p)));
                    slot.there = there.and_then(|t| t.under(slot.if_exists));
                }
                slot.size = p.size;
                slot.resumable = p.resumable;
                slot.etag = p.etag;
                slot.last_modified = p.last_modified;
                slot.encoding = p.encoding;
                if p.agent.is_some() && debrid_req.is_none() {
                    slot.request.user_agent = p.agent;
                }
                slot.segments = initial_segments(p.size, p.resumable, n);
                item = (**slot).clone();
            }
            // The list keeps the host's link; this run goes on with the direct one.
            if let Some(r) = &debrid_req {
                item.request = r.clone();
            }
            // Now that its size is known.
            if let Some(why) = self.short_of_space(&item).await {
                live.stop_for_space(why);
                return Ok(false);
            }
        }

        let part = self.begin_part(&mut item).await?;
        let file = {
            let (path, size, resumable) = (part.clone(), item.size, item.resumable);
            let progressed = item.segments.iter().any(|s| s.done > 0 || s.finished);
            let need = reaches(&item.segments);
            let (file, lost) = tokio::task::spawn_blocking(move || -> std::io::Result<(std::fs::File, bool)> {
                let f = disk::open_part(&path, progressed)?;
                // Progress is recorded only once it is on disk (see `checkpoint`), so the list
                // is never ahead of a part file that is still there. This catches the one
                // that is not: deleted, or truncated, between runs.
                // Without ranges what is there can't be added to, so it is fetched again; but not
                // when all of it is there, and only the move into place is left.
                let lost = progressed && ((!resumable && !whole) || f.metadata()?.len() < need);
                if let Some(sz) = size {
                    disk::preallocate(&f, sz)?;
                }
                Ok((f, lost))
            })
            .await
            .map_err(std::io::Error::other)?
            .map_err(|e| write_error(e, &part))?;
            if lost {
                tracing::warn!("saved progress for download {id} is not on disk; restarting it");
                for s in &mut item.segments {
                    s.done = 0;
                    s.finished = false;
                }
                if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
                    slot.segments = item.segments.clone();
                    slot.downloaded = 0;
                }
            }
            Arc::new(file)
        };
        live.progress.store(item.segments.iter().map(|s| s.done).sum(), Ordering::Relaxed);

        let splittable = item.resumable && item.size.is_some_and(|s| s >= MIN_SPLIT);
        let incomplete = item.segments.iter().filter(|s| !s.complete()).count();
        let opts = self.settings();
        // No more than the server has been seen to allow: asking for more only gets refused.
        // A number chosen for this download is the user's to try, though.
        let allowed = hosts::host_of(&item.request.url).and_then(|h| self.0.hosts.limit(&h));
        let connections = match item.max_connections {
            Some(n) => n.min(settings::MAX_CONNECTIONS),
            None => allowed.map_or(opts.connections, |a| a.min(opts.connections)),
        }
        .max(1);
        let workers = match (incomplete, splittable) {
            (0, _) => 0,
            // More connections than ranges is fine: the extra ones split the largest range.
            (_, true) => connections,
            (_, false) => 1,
        };
        for s in &mut item.segments {
            s.active = false;
            s.claimed = 0;
        }
        {
            let mut p = live.plan.lock().unwrap();
            p.segs = item.segments.clone();
            p.workers = workers;
            p.target = connections;
            p.leaving = 0;
            (p.other, p.both) = (false, false);
        }
        live.limiter.set_rate(item.speed_limit.unwrap_or(0));

        let ctx = Arc::new(RunCtx {
            id,
            url: item.request.url.clone(),
            ask,
            part: part.clone(),
            file: file.clone(),
            resumable: item.resumable,
            size: item.size,
            fresh: !item.segments.iter().any(|s| s.done > 0 || s.finished),
            validator: if item.resumable { item.etag.clone() } else { None },
            last_modified: item.last_modified.clone(),
            splittable,
            live: live.clone(),
            opts,
        });
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..workers {
            let (me, ctx) = (self.clone(), ctx.clone());
            tasks.spawn(async move { me.worker(ctx).await });
        }
        // periodic checkpoint so a crash loses little
        let ticker = {
            let (me, live, file) = (self.clone(), live.clone(), file.clone());
            tokio::spawn(async move {
                let mut saved = None;
                loop {
                    tokio::time::sleep(CHECKPOINT_EVERY).await;
                    if let Err(e) = me.checkpoint(id, &live, &file, &mut saved).await {
                        tracing::warn!("download {id}: progress not recorded this time: {e:#}");
                    }
                    // The disk may be filling up with something else meanwhile.
                    if let Some(it) = me.get(id) {
                        if let Some(why) = me.short_of_space(&it).await {
                            live.stop_for_space(why);
                        }
                    }
                }
            })
        };
        let mut first_err = None;
        let mut top_up = tokio::time::interval_at(tokio::time::Instant::now() + TOP_UP_EVERY, TOP_UP_EVERY);
        loop {
            tokio::select! {
                r = tasks.join_next() => match r {
                    None => break,
                    Some(r) => {
                        if let Err(e) = r.map_err(|e| anyhow!(e)).and_then(|r| r) {
                            first_err.get_or_insert(e);
                            live.cancel.halt(); // stop siblings
                        }
                    }
                },
                _ = top_up.tick(), if splittable => {
                    // All of them at work, the one added last time among them: more than was
                    // learnt while the server was busy, perhaps.
                    let served = {
                        let p = live.plan.lock().unwrap();
                        (p.served == p.workers).then_some(p.served)
                    };
                    if let (Some(n), Some(h)) = (served, hosts::host_of(&ctx.url)) {
                        self.0.hosts.serves(&h, n);
                    }
                    self.top_up(&ctx, &mut tasks);
                }
                // Raised by hand: up to the new number at once.
                _ = ctx.live.retarget.notified(), if splittable => while self.top_up(&ctx, &mut tasks) {},
            }
        }
        ticker.abort();
        let _ = ticker.await;
        // Everything written is made durable and recorded, however the run ended.
        let recorded = self.checkpoint(id, &live, &file, &mut None).await;
        if let Some(e) = first_err {
            return Err(e);
        }
        if live.cancel.load(Ordering::SeqCst) {
            if let Err(e) = recorded {
                tracing::warn!("download {id}: the last progress could not be recorded: {e:#}");
            }
            return Ok(false);
        }
        // A finished file reported as done must be on disk, not only in memory.
        recorded?;
        if !live.plan.lock().unwrap().segs.iter().all(Segment::complete) {
            // Every connection stopped without finishing and without reporting why. It should
            // not happen; if it does, say so rather than calling it "paused".
            bail!("the transfer stopped before the file was complete; resume it to try again");
        }
        // With its length not known, nothing sized the file: a try before the one that got
        // through may have written more than it, and that must not be left at the end.
        if ctx.size.is_none() {
            let (f, len) = (file.clone(), live.plan.lock().unwrap().segs.iter().map(|s| s.done).sum());
            tokio::task::spawn_blocking(move || f.set_len(len)).await.map_err(std::io::Error::other)?.map_err(|e| write_error(e, &part))?;
        }
        // The handle is closed before the move: Windows refuses to rename some open files.
        drop(ctx);
        drop(file);
        self.unpack_part(id, &part, &live).await?;
        self.finalize(id, &part, &live).await?;
        self.verify_checksum(id).await?;
        Ok(true)
    }

    /// Unpack a whole part file that the server packed for the way, in its place. One that isn't
    /// what the server said stays as it came.
    async fn unpack_part(&self, id: u64, part: &Path, live: &Live) -> Result<()> {
        let Some((how, name)) = self.0.db.lock().unwrap().items.get(&id).and_then(|i| Some((i.encoding.clone()?, i.path.file_name()?.to_string_lossy().into_owned()))) else { return Ok(()) };
        self.set_note(id, Some("unpacking the file"));
        let mut to = part.as_os_str().to_owned();
        to.push(".unpacked");
        let to = PathBuf::from(to);
        let (me, from, out) = (self.clone(), part.to_path_buf(), to.clone());
        let done = tokio::task::spawn_blocking(move || {
            let keep = me.settings().min_free_space_mib.saturating_mul(1 << 20);
            let dir = out.parent().map(Path::to_path_buf).unwrap_or_default();
            encoding::unpack(&from, &name, &how, &out, |n| disk::free_space(&dir).map_or(true, |f| f >= keep.saturating_add(n)))
        })
        .await
        .map_err(std::io::Error::other)?;
        let len = match done {
            Ok(Some(len)) => len,
            other => {
                let _ = tokio::fs::remove_file(&to).await;
                if let Err(e) = other {
                    tracing::warn!("download {id}: can't be unpacked: {e}");
                }
                return Ok(());
            }
        };
        // Recorded first: a part file shorter than the list says is fetched again, while a longer
        // one would be cut to the size it had packed.
        if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
            it.encoding = None;
            it.size = Some(len);
            it.downloaded = len;
            it.segments = initial_segments(Some(len), false, 1);
            for s in &mut it.segments {
                s.done = len;
                s.finished = true;
            }
        }
        live.plan.lock().unwrap().segs.clear();
        live.progress.store(len, Ordering::Relaxed);
        self.persisted().await;
        tokio::fs::rename(&to, part).await.map_err(|e| write_error(e, part))?;
        tracing::info!("download {id}: the server had packed it; unpacked to {}", human(len));
        Ok(())
    }

    /// Whether the server has more of the file than the first `have` bytes. Asked when an answer
    /// that didn't say how long it is has ended: that is how such a file ends, and also how it
    /// looks when the server or a proxy gives up half way. Only a clear yes counts.
    async fn has_more(&self, ctx: &RunCtx, have: u64) -> bool {
        let extra = [(header::RANGE, format!("bytes={have}-"))];
        let Ok(r) = Self::answer(&ctx.url, ctx.opts.connect_timeout(), self.ask_for(&ctx.ask, &extra)).await else { return false };
        match r.status() {
            reqwest::StatusCode::PARTIAL_CONTENT => r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range).is_some_and(|(from, to, _)| from == have && to >= have),
            reqwest::StatusCode::OK => r.content_length().is_some_and(|n| n > have),
            _ => false,
        }
    }

    /// Bring a download that lost connections back up to its number, one connection at a time:
    /// a link that dropped out for a while should not leave the rest of a long download on one
    /// connection. True when one was added.
    fn top_up(&self, ctx: &Arc<RunCtx>, tasks: &mut tokio::task::JoinSet<Result<()>>) -> bool {
        if ctx.live.cancel.load(Ordering::SeqCst) {
            return false;
        }
        {
            let mut p = ctx.live.plan.lock().unwrap();
            // None left means the run is ending; there is nothing to join.
            if p.workers == 0 || p.workers >= p.target || p.segs.iter().all(Segment::complete) {
                return false;
            }
            p.workers += 1;
        }
        tracing::debug!("download {}: adding a connection", ctx.id);
        let (me, ctx) = (self.clone(), ctx.clone());
        tasks.spawn(async move { me.worker(ctx).await });
        true
    }

    /// Record a running download's progress in the list — only progress that is on disk.
    ///
    /// The ranges are read first, then the part file is flushed, then the ranges are recorded:
    /// every byte they count was written before the flush, so a crash, a power cut or a full
    /// disk can never leave the list counting bytes the file does not have. `saved` remembers
    /// what was last recorded, so an idle download does not flush for nothing.
    async fn checkpoint(&self, id: u64, live: &Live, file: &Arc<std::fs::File>, saved: &mut Option<(u64, usize, usize)>) -> Result<()> {
        let mut segs = live.plan.lock().unwrap().segs.clone();
        let mark = (segs.iter().map(|s| s.done).sum::<u64>(), segs.iter().filter(|s| s.finished).count(), segs.len());
        if *saved == Some(mark) {
            return Ok(());
        }
        let (me, f) = (self.clone(), file.clone());
        tokio::task::spawn_blocking(move || me.sync_part(&f)).await.map_err(std::io::Error::other)?.context("cannot flush the download to the disk")?;
        for s in &mut segs {
            s.active = false;
            s.claimed = 0;
        }
        if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
            it.segments = segs;
            it.downloaded = mark.0;
        }
        *saved = Some(mark);
        Ok(())
    }

    /// Move a finished part file to its download's path. If something has appeared at that path
    /// since it was chosen — the browser's own copy, a file the user saved — that file is kept
    /// and the download takes the next free name.
    async fn finalize(&self, id: u64, part: &Path, live: &Live) -> Result<()> {
        let (mut dest, replace, url, referer) = {
            let db = self.0.db.lock().unwrap();
            let it = db.items.get(&id).map(|i| &**i);
            let removed = live.removed.lock().unwrap();
            let it = it.or(removed.as_ref().map(|(i, _)| i)).ok_or_else(|| anyhow!("vanished"))?;
            (it.path.clone(), it.replace, it.request.url.clone(), it.request.referer.clone())
        };
        if replace {
            self.keep_the_right_one(id, part, &dest).await?;
        }
        let mut src = part.to_path_buf();
        let placed = loop {
            if let Some(d) = dest.parent() {
                tokio::fs::create_dir_all(d).await?;
            }
            let (from, to) = (src.clone(), dest.clone());
            let r = tokio::task::spawn_blocking(move || if replace { std::fs::rename(&from, &to) } else { disk::rename_noreplace(&from, &to) })
                .await
                .map_err(std::io::Error::other)?;
            match r {
                Ok(()) => break dest,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let next = self.rename_target(id, &dest);
                    tracing::info!("download {id}: {} already exists, so it is saved as {}", dest.display(), next.display());
                    dest = next;
                }
                Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices && src == part => {
                    // The temporary folder is on another drive: copy into the destination's
                    // folder under a temporary name, then rename that into place as above. A
                    // failed copy leaves no half-file under the real name, and the part file
                    // stays until the move has finished. A whole-file copy can take a while on
                    // a slow drive, so say what the 100% download is doing.
                    self.set_note(id, Some("moving the finished file to the download folder"));
                    let staging = dest.with_file_name(format!(".{id}.reidm-move"));
                    let (from, to) = (src.clone(), staging.clone());
                    let copied = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                        std::fs::copy(&from, &to)?;
                        disk::flush(&std::fs::File::open(&to)?)
                    })
                    .await
                    .map_err(std::io::Error::other)?;
                    if let Err(e) = copied {
                        let _ = tokio::fs::remove_file(&staging).await;
                        return Err(write_error(e, &dest));
                    }
                    src = staging;
                }
                Err(e) => {
                    let hint = if e.kind() == std::io::ErrorKind::PermissionDenied { format!(" — {}", not_allowed()) } else { String::new() };
                    return Err(anyhow::Error::new(e).context(format!("cannot move the finished file to {}{hint}", dest.display())));
                }
            }
        };
        if src != part {
            let _ = tokio::fs::remove_file(part).await;
        }
        let gone = part.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || disk::tidy(&gone)).await;
        if !self.placed(id, &placed, live) {
            return Ok(());
        }
        let s = self.settings();
        if s.mark_downloads {
            disk::mark_from_internet(&placed, &url, referer.as_deref());
        }
        if let Some(t) = self.get(id).filter(|_| s.keep_server_date).and_then(|i| i.server_date()) {
            let at = std::time::UNIX_EPOCH + Duration::from_secs(t);
            if let Err(e) = disk::set_date(&placed, at) {
                tracing::warn!("download {id}: the server's date could not be put on {}: {e}", placed.display());
            }
        }
        Ok(())
    }

    /// Record that download `id`'s finished file is in place, at `path`. False when the download
    /// was removed with its files while it was being put there: the file has gone too, then.
    fn placed(&self, id: u64, path: &Path, live: &Live) -> bool {
        let removed = {
            // Under the list's lock: a Remove arriving now either finds the download with its file
            // in place, or was here first and is seen below.
            let mut db = self.0.db.lock().unwrap();
            match db.items.get_mut(&id) {
                Some(it) => {
                    it.path = path.to_path_buf();
                    it.placed = true;
                    it.part = None;
                    None
                }
                None => live.removed.lock().unwrap().as_ref().map(|(_, how)| *how),
            }
        };
        match removed {
            Some(Delete::ForGood) => {
                let _ = std::fs::remove_file(path);
            }
            Some(Delete::Trash) => trash_or_keep(path),
            Some(Delete::Keep) | None => {
                self.save_now();
                return true;
            }
        }
        false
    }

    /// The next free name beside `taken` for download `id`, recorded as its path.
    fn rename_target(&self, id: u64, taken: &Path) -> PathBuf {
        let mut db = self.0.db.lock().unwrap();
        let claimed: HashSet<PathBuf> = db.items.iter().filter(|(k, _)| **k != id).map(|(_, i)| i.path.clone()).collect();
        let name = taken.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
        let next = unique_path(taken.parent().unwrap_or(Path::new(".")), &name, |p| claimed.contains(p));
        if let Some(it) = db.items.get_mut(&id) {
            it.path = next.clone();
        }
        next
    }

    /// One connection: take a range, fetch it, take another, until nothing is left to take.
    async fn worker(&self, ctx: Arc<RunCtx>) -> Result<()> {
        let plan = &ctx.live.plan;
        loop {
            let idx = {
                let mut p = plan.lock().unwrap();
                // One too many, now that the number was lowered: this one stops.
                if p.one_too_many() {
                    p.workers -= 1;
                    return Ok(());
                }
                let next = if ctx.live.cancel.load(Ordering::SeqCst) { None } else { p.claim_wanted().or_else(|| claim(&mut p.segs, ctx.splittable)) };
                match next {
                    Some(i) => i,
                    None => {
                        p.workers -= 1;
                        return Ok(());
                    }
                }
            };
            ctx.live.progress.touch();
            let r = self.fetch_segment(idx, &ctx).await;
            #[cfg(test)]
            if r.is_err() {
                self.0.faults.meet().await;
            }
            let mut p = plan.lock().unwrap();
            p.segs[idx].active = false;
            p.segs[idx].claimed = 0;
            ctx.live.progress.touch();
            if let Err(e) = r {
                // Stopped part way to bring the number down. Its range is free for the others —
                // unless they finished while it wrote its last bytes, or the number was raised
                // again: then it stays, as nobody else would fetch the rest.
                if e.is::<Shed>() {
                    p.leaving -= 1;
                    if p.workers > p.target.max(1) {
                        p.workers -= 1;
                        return Ok(());
                    }
                    continue;
                }
                let (e, yielded) = match e.downcast::<Yielded>() {
                    Ok(Yielded(e)) => (e, true),
                    Err(e) => (e, false),
                };
                p.workers -= 1;
                // While other connections are still working, a refused or broken one hands its
                // range back and bows out: many servers cap connections per client, and carrying
                // on with fewer beats failing the whole download.
                if p.workers > 0 && !is_fatal(&e) && !ctx.live.cancel.load(Ordering::SeqCst) {
                    let working = p.workers;
                    // A refusal (not a broken line) may say how many the server allows; the next
                    // bytes to come show whether it does.
                    if is_busy(&e) {
                        p.refused = Some(working);
                    }
                    drop(p);
                    tracing::info!("download {}: dropping a connection ({e:#}); {working} still working", ctx.id);
                    return Ok(());
                }
                if yielded && !ctx.live.cancel.load(Ordering::SeqCst) {
                    p.workers += 1;
                    // All were refused, so it isn't their number (see `Plan::refused`).
                    p.refused = None;
                    continue;
                }
                return Err(e);
            }
        }
    }

    /// Fetch range `idx` until it is complete, retrying transient failures.
    async fn fetch_segment(&self, idx: usize, ctx: &RunCtx) -> Result<()> {
        let mut attempt = 0;
        // Answers in a row that were of another version.
        let mut other = 0;
        loop {
            if ctx.live.cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            let (from, end, before) = {
                let mut p = ctx.live.plan.lock().unwrap();
                let s = &mut p.segs[idx];
                if s.complete() {
                    return Ok(());
                }
                // A server that ignores Range means we cannot continue a partial transfer: the
                // next request returns the file from byte 0, so any progress already recorded is
                // unusable. Reset it and rewrite the whole range rather than writing the new body
                // over the head of the old one and leaving a stale tail behind.
                if !ctx.resumable && s.done > 0 {
                    let done = std::mem::take(&mut s.done);
                    ctx.live.progress.sub(done);
                }
                (s.start + s.done, s.end, s.done)
            };
            match self.transfer(idx, ctx, from, end).await {
                Ok(()) => {
                    if ctx.live.cancel.load(Ordering::SeqCst) || ctx.live.plan.lock().unwrap().segs[idx].complete() {
                        return Ok(());
                    }
                }
                Err(e) => {
                    if is_fatal(&e) || e.is::<Shed>() || ctx.live.cancel.load(Ordering::SeqCst) {
                        return Err(e);
                    }
                    // A connection that got somewhere before it broke is a working connection on
                    // a flaky line (or a server that caps how much one response may carry): carry
                    // on from where it got to, at once, with its retries intact. Counting those
                    // breaks against it made long downloads lose their connections one by one.
                    let advanced = ctx.live.plan.lock().unwrap().segs[idx].done > before;
                    if advanced && ctx.resumable {
                        (attempt, other) = (0, 0);
                        tracing::debug!("download {} range {idx} broke off ({e:#}); continuing", ctx.id);
                        continue;
                    }
                    if let Some(OtherVersion(why)) = e.downcast_ref() {
                        other += 1;
                        if other <= ASK_AGAIN {
                            nap(ASK_AGAIN_AFTER, &ctx.live.cancel).await;
                            continue;
                        }
                        // The version this download has is gone, unless it was seen since: then
                        // others get the range, or this one goes on asking, less often.
                        let (both, alone) = {
                            let p = ctx.live.plan.lock().unwrap();
                            (p.both, p.workers <= 1)
                        };
                        if both && !alone {
                            return Err(Yielded(e).into());
                        }
                        attempt += 1;
                        if !both || ctx.opts.out_of_retries(attempt) {
                            return Err(ChangedOnServer { why: why.clone(), alike: true }.into());
                        }
                        other = 0;
                        nap(ctx.opts.retry_wait(attempt), &ctx.live.cancel).await;
                        continue;
                    }
                    // A server refusing an extra connection will keep refusing it; when others
                    // are working, give the range back at once rather than after a minute of
                    // retries.
                    if is_busy(&e) {
                        {
                            let mut p = ctx.live.plan.lock().unwrap();
                            if p.workers > 1 {
                                return Err(Yielded(e).into());
                            }
                            // Alone and refused all the same: it isn't their number.
                            p.refused = None;
                            // Nor will it give a part to one that has none from it yet.
                            if ctx.fresh && matches!(e.downcast_ref(), Some(Trouble::NoParts)) && p.nothing_further_on() {
                                return Err(e);
                            }
                        }
                        if self.makes_way(ctx.id, &ctx.live, &e) {
                            return Err(e);
                        }
                    }
                    if is_forbidden(&e) && ctx.live.plan.lock().unwrap().served > 0 {
                        return Err(Yielded(e).into());
                    }
                    attempt += 1;
                    if ctx.opts.out_of_retries(attempt) {
                        return Err(e);
                    }
                    tracing::debug!("download {} range {idx} retry {attempt}: {e:#}", ctx.id);
                    nap(again::wait(&ctx.opts, attempt, &e), &ctx.live.cancel).await;
                }
            }
        }
    }

    /// One request for range `idx`, starting at `from`. Writes until the range is complete (its
    /// end may move closer while this runs, when another connection takes the far half), the
    /// server stops sending, or the download is cancelled.
    async fn transfer(&self, idx: usize, ctx: &RunCtx, from: u64, end: u64) -> Result<()> {
        let open_ended = end == u64::MAX;
        // What comes back without a range begins at the file's first byte, and belongs nowhere else.
        if !ctx.resumable && from != 0 {
            bail!("this server sends the file only whole, and byte {from} was to be next; restart the download");
        }
        let mut extra = Vec::new();
        if ctx.resumable {
            extra.push((header::RANGE, format!("bytes={from}-{end}")));
            if let Some(v) = &ctx.validator {
                extra.push((header::IF_RANGE, v.clone()));
            }
        }
        let resp = tokio::select! {
            r = Self::answer(&ctx.url, ctx.opts.connect_timeout(), self.ask_for(&ctx.ask, &extra)) => r?,
            _ = ctx.live.cancel.cancelled() => return Ok(()),
        };
        let resp = if ctx.resumable {
            let head = resp.headers().clone();
            let text = |k: header::HeaderName| head.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
            // The bytes asked for are past the end of the file: it got shorter, or the server
            // doesn't give this part of it.
            if resp.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                let total: Option<u64> = text(header::CONTENT_RANGE).and_then(|v| v.rsplit_once('/').and_then(|(_, t)| t.trim().parse().ok()));
                return Err(if total.map_or(ctx.fresh, |t| ctx.size == Some(t)) { Trouble::NoParts.into() } else { ChangedOnServer::new("it no longer has the bytes being resumed").into() });
            }
            let resp = accepted(resp)?;
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                // The whole file: of another length it is another file, and of another name it may
                // be. (To `If-Range` it is the server's way of saying that the version isn't the
                // one asked for.) Otherwise the server just doesn't give parts.
                if let (Some(size), Some(len)) = (ctx.size, resp.content_length().filter(|_| resp.status() == reqwest::StatusCode::OK)) {
                    if len != size {
                        return Err(ChangedOnServer::new(format!("it is now {len} bytes, it was {size}")).into());
                    }
                }
                let unnamed = ctx.validator.is_some() && !head.contains_key(header::ETAG);
                return Err(match ctx.other_version(&head).or(unnamed.then(|| "the server no longer recognises the version being resumed".into())) {
                    Some(why) => {
                        ctx.live.plan.lock().unwrap().other = true;
                        OtherVersion(why).into()
                    }
                    None => Trouble::NoParts.into(),
                });
            }
            // Writing bytes that start somewhere else at `from` would corrupt the file, so a
            // part that doesn't say which part it is can't be used.
            let Some((start, last, total)) = text(header::CONTENT_RANGE).as_deref().and_then(parse_content_range) else {
                bail!("the server sent part of the file without saying which part (no Content-Range)");
            };
            if let (Some(total), Some(size)) = (total, ctx.size) {
                if total != size {
                    return Err(ChangedOnServer::new(format!("it is now {total} bytes, it was {size}")).into());
                }
            }
            if start != from || last < start {
                bail!("the server sent bytes {start}-{last} when asked for {from}-{end}");
            }
            // Looked at even though `If-Range` was sent: not every server heeds it.
            let other = ctx.other_version(&head);
            {
                let mut p = ctx.live.plan.lock().unwrap();
                p.other |= other.is_some();
                p.both |= p.other && other.is_none();
            }
            if let Some(why) = other {
                return Err(OtherVersion(why).into());
            }
            resp
        } else {
            let resp = accepted(resp)?;
            // Without ranges every attempt starts again from byte 0, so a different length is a
            // different file, not a partial answer.
            if let (Some(size), Some(len)) = (ctx.size, resp.content_length()) {
                if len != size {
                    return Err(ChangedOnServer::new(format!("it is now {len} bytes, it was {size}")).into());
                }
            }
            resp
        };

        enum End {
            /// The server sent everything it was going to.
            Body,
            /// The range is complete; the rest of this response belongs to someone else.
            Range,
            Cancelled,
            /// The download's number of connections was lowered, and this one is over it; or it is
            /// wanted elsewhere.
            Shed,
        }
        let chunked = resp.headers().get(header::TRANSFER_ENCODING).is_some_and(|v| v.as_bytes().to_ascii_lowercase().ends_with(b"chunked"));
        // Neither a length nor an end of its own: it is over when the connection is.
        let ends_with_the_line = open_ended && !chunked && resp.version() < reqwest::Version::HTTP_2 && resp.content_length().is_none();
        let host = hosts::host_of(&ctx.url);
        let _served = Served::begin(&ctx.live.plan);
        let mut stream = resp.bytes_stream();
        let cancel = &ctx.live.cancel;
        let mut buf: Vec<u8> = Vec::new();
        let mut held_since = Instant::now();
        // Gives up on a server that accepted the request and then went silent, instead of
        // holding the slot forever. Reset for every read, not recreated.
        let idle_limit = ctx.opts.idle_timeout();
        let write_batch = ctx.opts.write_buffer_kib << 10;
        let idle = tokio::time::sleep(idle_limit);
        tokio::pin!(idle);
        let (mut pace, mut paced, mut silent) = (Pace::default(), None, false);
        let outcome: Result<End> = loop {
            if let Some(rate) = paced.take() {
                if self.is_crawling(idx, ctx, rate, &mut pace) {
                    // What is here first: the new one begins after it.
                    if let Err(e) = self.write_out(idx, ctx, &mut buf).await {
                        break Err(e);
                    }
                    if let Some(new) = self.in_its_place(idx, ctx).await {
                        tracing::info!("download {}: a connection that crawled ({}/s) is replaced", ctx.id, human(rate));
                        stream = new.bytes_stream();
                        (pace, silent) = (Pace::default(), false);
                    }
                }
            }
            // From here on it is the server's time, not that of the speed limit or the disk, which
            // can be longer than a server may stay silent.
            if !silent {
                idle.as_mut().reset(tokio::time::Instant::now() + idle_limit);
            }
            let asked = Instant::now();
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => break Ok(End::Cancelled),
                _ = &mut idle => break Err(Trouble::Quiet(format!("no data received for {}s", idle_limit.as_secs())).into()),
                c = stream.next() => match c {
                    None => break Ok(End::Body),
                    Some(Err(e)) => break Err(Trouble::broken(&ctx.url, e).into()),
                    Some(Ok(c)) => Some(c),
                },
                _ = tokio::time::sleep(PACE_OVER) => None,
            };
            paced = pace.add(asked.elapsed(), chunk.as_ref().map_or(0, |c| c.len() as u64));
            silent = chunk.is_none();
            let Some(chunk) = chunk else { continue };
            let want = chunk.len() as u64;
            // Pace first, then claim: the claim should cover a write, not a wait.
            ctx.live.limiter.take(want, cancel.cancelled()).await;
            if let Some(q) = &ctx.live.queue_limiter {
                q.take(want, cancel.cancelled()).await;
            }
            self.0.limiter.take(want, cancel.cancelled()).await;
            // How much of this chunk is still ours: another connection may have taken the far
            // end of the range since the request went out. What is taken is claimed until it
            // is written, so a split can't hand it to someone else meanwhile.
            let (take, allowed) = {
                let mut p = ctx.live.plan.lock().unwrap();
                // Marked as leaving here, under the lock, so two connections can't both leave
                // for the one too many. It is counted out once its last bytes are written.
                if p.one_too_many() {
                    p.leaving += 1;
                    break Ok(End::Shed);
                }
                // One connection leaves its range for the place a player waits at: it stops as one
                // too many does, and as it isn't, it goes on with that place.
                if p.leaving == 0 && p.out_of_turn().is_some() {
                    p.leaving += 1;
                    break Ok(End::Shed);
                }
                let s = &mut p.segs[idx];
                let pos = s.start + s.done + s.claimed;
                let room = if s.end == u64::MAX { u64::MAX } else { (s.end + 1).saturating_sub(pos) };
                let t = room.min(want);
                s.claimed += t;
                (t as usize, p.refused.take())
            };
            // Served on while another was refused: so many the server allows, and the next download
            // from it starts with that many.
            if let (Some(n), Some(h)) = (allowed, &host) {
                self.0.hosts.learn(h, n);
            }
            if buf.is_empty() {
                held_since = Instant::now();
            }
            buf.extend_from_slice(&chunk[..take]);
            if (take as u64) < want {
                break Ok(End::Range);
            }
            if buf.len() >= write_batch || held_since.elapsed() >= WRITE_AT_LEAST_EVERY {
                if let Err(e) = self.write_out(idx, ctx, &mut buf).await {
                    break Err(e);
                }
            }
        };
        // A range fetched too quickly to be measured says the most.
        if pace.got >= 64 << 10 {
            ctx.live.plan.lock().unwrap().paced(idx, pace.rate());
        }
        // What arrived is good data however the response ended: keep it.
        let written = self.write_out(idx, ctx, &mut buf).await;
        if written.is_err() && matches!(outcome, Ok(End::Shed)) {
            // It ends with the failed write instead, and is counted out for that.
            ctx.live.plan.lock().unwrap().leaving -= 1;
        }
        written?;
        let end_reason = outcome?;
        match end_reason {
            End::Cancelled => return Ok(()),
            End::Shed => return Err(Shed.into()),
            _ => {}
        }
        if ends_with_the_line && matches!(end_reason, End::Body) {
            let have = ctx.live.plan.lock().unwrap().segs[idx].done;
            if have > 0 && self.has_more(ctx, have).await {
                return Err(Trouble::Quiet("the connection closed early".into()).into());
            }
        }
        let mut p = ctx.live.plan.lock().unwrap();
        let s = &mut p.segs[idx];
        if open_ended {
            if matches!(end_reason, End::Body) {
                s.finished = true;
            }
        } else if !s.complete() {
            return Err(Trouble::Quiet(format!("the connection closed early ({} bytes missing)", s.end + 1 - (s.start + s.done))).into());
        }
        Ok(())
    }

    /// Take note of a connection's pace, and say whether it is to be replaced (see [`Plan::crawls`]). Not
    /// while a speed limit applies, and not where that would be one connection more than the server allows.
    fn is_crawling(&self, idx: usize, ctx: &RunCtx, rate: u64, pace: &mut Pace) -> bool {
        let limited = [Some(&ctx.live.limiter), ctx.live.queue_limiter.as_ref(), Some(&self.0.limiter)].into_iter().flatten().any(|l| l.rate() > 0);
        let allowed = hosts::host_of(&ctx.url).and_then(|h| self.0.hosts.limit(&h));
        let mut p = ctx.live.plan.lock().unwrap();
        p.paced(idx, rate);
        p.best = p.best.max(rate);
        if !ctx.resumable || limited || allowed.is_some_and(|n| p.workers >= n) || !p.crawls(idx, rate, &mut pace.slow) {
            return false;
        }
        p.replaced += 1;
        true
    }

    /// A new answer for what is left of range `idx`, to go on with in place of one that crawls. That one is
    /// kept until this one is there: a server that refuses, or answers with anything but those very bytes,
    /// isn't asked again, and the old connection goes on as slowly as it did.
    async fn in_its_place(&self, idx: usize, ctx: &RunCtx) -> Option<reqwest::Response> {
        let (from, end) = {
            let p = ctx.live.plan.lock().unwrap();
            (p.segs[idx].start + p.segs[idx].done, p.segs[idx].end)
        };
        let mut extra = vec![(header::RANGE, format!("bytes={from}-{end}"))];
        extra.extend(ctx.validator.iter().map(|v| (header::IF_RANGE, v.clone())));
        let http = self.http();
        let r = tokio::select! {
            r = Self::answer(&ctx.url, REPLACE_WITHIN, ctx.ask.send(&http, &extra)) => r.map_err(anyhow::Error::from).and_then(|r| Ok(accepted(r)?)),
            _ = ctx.live.cancel.cancelled() => return None,
        };
        let same = |r: &reqwest::Response| {
            let part = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(parse_content_range);
            r.status() == reqwest::StatusCode::PARTIAL_CONTENT
                && part.is_some_and(|(a, b, total)| a == from && b >= from && total.is_none_or(|t| ctx.size == Some(t)))
                && ctx.other_version(r.headers()).is_none()
        };
        let new = r.ok().filter(same);
        if new.is_none() {
            ctx.live.plan.lock().unwrap().replaced = MOST_REPLACED;
        }
        new
    }

    /// Write what a connection has collected to its place in the part file, and count it as
    /// downloaded only once the write has succeeded. A failed write counts nothing, and lets
    /// go of the claim so the bytes are fetched again.
    async fn write_out(&self, idx: usize, ctx: &RunCtx, buf: &mut Vec<u8>) -> Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        let off = {
            let p = ctx.live.plan.lock().unwrap();
            p.segs[idx].start + p.segs[idx].done
        };
        let data = std::mem::take(buf);
        let (me, file) = (self.clone(), ctx.file.clone());
        let (data, res) = tokio::task::spawn_blocking(move || {
            let r = me.write_part(&file, &data, off);
            (data, r)
        })
        .await
        .map_err(std::io::Error::other)?;
        let n = data.len() as u64;
        {
            let mut p = ctx.live.plan.lock().unwrap();
            let s = &mut p.segs[idx];
            if res.is_ok() {
                s.done += n;
                s.claimed = s.claimed.saturating_sub(n);
            } else {
                s.claimed = 0;
            }
        }
        res.map_err(|e| write_error(e, &ctx.part))?;
        ctx.live.progress.add(n);
        // The allocation is kept for the next batch.
        *buf = data;
        buf.clear();
        Ok(())
    }

    /// Write to a part file. The engine's tests can have the disk fail or stall here.
    fn write_part(&self, f: &std::fs::File, data: &[u8], off: u64) -> std::io::Result<()> {
        #[cfg(test)]
        if let Some(r) = self.0.faults.write(f, data, off) {
            return r;
        }
        disk::write_at(f, data, off)
    }

    /// Have the disk hold what was written to a part file.
    fn sync_part(&self, f: &std::fs::File) -> std::io::Result<()> {
        #[cfg(test)]
        if let Some(e) = self.0.faults.sync() {
            return disk::flush_after(Err(e), f);
        }
        disk::flush(f)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_that_was_replaced_is_the_new_one() {
        let d = std::env::temp_dir().join(format!("reidm-replaced-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let gone = d.join("reidm (deleted)");
        assert_eq!(in_its_place(gone.clone()), gone, "removed, and nothing in its place");
        std::fs::write(d.join("reidm"), "").unwrap();
        assert_eq!(in_its_place(gone.clone()), d.join("reidm"));
        std::fs::write(&gone, "").unwrap();
        assert_eq!(in_its_place(gone.clone()), gone, "a file of that very name");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_portable_copy_is_known_by_its_marker_file() {
        let d = std::env::temp_dir().join(format!("reidm-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(!portable_at(&d));
        std::fs::write(d.join("portable.txt"), b"").unwrap();
        assert!(portable_at(&d));
        std::fs::remove_file(d.join("portable.txt")).unwrap();
        std::fs::create_dir(d.join("portable")).unwrap();
        assert!(!portable_at(&d), "a folder named so is not the marker");
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;
    use std::io::{BufRead, BufReader, Write};

    mod http_server {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/http_server.rs"));
    }

    /// Make the part file's writes fail the way a full disk does, to prove what a failed write
    /// leaves behind.
    #[derive(Default)]
    pub(super) struct Faults {
        /// Once this many bytes have been written (0: never), writes fail. What still fits of
        /// the write that crosses the line is written, as a real short write would be.
        pub(super) fail_after: AtomicU64,
        written: AtomicU64,
        /// The free space every drive reports, plus one (0: the real figure).
        free_space: AtomicU64,
        /// How long the next write takes, in milliseconds; only that one.
        stall_next: AtomicU64,
        /// How long every flush takes, in milliseconds, and whether one is under way.
        pub(super) sync_ms: AtomicU64,
        pub(super) syncing: AtomicBool,
        /// The drive can't empty its cache, as a network share on a Mac.
        #[cfg(unix)]
        no_full_flush: AtomicBool,
        /// The next run of a download panics.
        panic: AtomicBool,
        /// Connections that gave up wait for each other, so many of them (0: not at all), before
        /// they are counted out; and how many have come.
        meet: AtomicU64,
        met: AtomicU64,
    }

    impl Faults {
        pub(super) fn free_space(&self) -> Option<u64> {
            self.free_space.load(Ordering::SeqCst).checked_sub(1)
        }

        pub(super) async fn meet(&self) {
            let n = self.meet.load(Ordering::SeqCst);
            self.met.fetch_add(1, Ordering::SeqCst);
            let end = Instant::now() + Duration::from_secs(5);
            while self.met.load(Ordering::SeqCst) < n && Instant::now() < end {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }

        pub(super) fn run(&self) {
            assert!(!self.panic.swap(false, Ordering::SeqCst), "simulated");
        }

        pub(super) fn sync(&self) -> Option<std::io::Error> {
            let ms = self.sync_ms.load(Ordering::SeqCst);
            if ms > 0 {
                self.syncing.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(ms));
                self.syncing.store(false, Ordering::SeqCst);
            }
            #[cfg(unix)]
            if self.no_full_flush.load(Ordering::SeqCst) {
                return Some(std::io::Error::from_raw_os_error(libc::ENOTSUP));
            }
            None
        }

        pub(super) fn write(&self, f: &std::fs::File, data: &[u8], off: u64) -> Option<std::io::Result<()>> {
            match self.stall_next.swap(0, Ordering::SeqCst) {
                0 => {}
                ms => std::thread::sleep(Duration::from_millis(ms)),
            }
            let limit = self.fail_after.load(Ordering::SeqCst);
            if limit == 0 {
                return None;
            }
            let before = self.written.fetch_add(data.len() as u64, Ordering::SeqCst);
            if before + data.len() as u64 <= limit {
                return None;
            }
            let fits = limit.saturating_sub(before).min(data.len() as u64) as usize;
            let _ = disk::write_at(f, &data[..fits], off);
            Some(Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left on device (simulated)")))
        }
    }

    /// A server of one file that serves ranges, a little slowly so several connections overlap.
    fn serve(data: Vec<u8>) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let data = Arc::new(data);
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let data = data.clone();
                std::thread::spawn(move || {
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    loop {
                        let mut range = None;
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        loop {
                            let mut h = String::new();
                            if r.read_line(&mut h).unwrap_or(0) == 0 {
                                return;
                            }
                            if h.trim().is_empty() {
                                break;
                            }
                            if let Some(v) = h.to_ascii_lowercase().strip_prefix("range: bytes=") {
                                let (a, b) = v.trim().split_once('-').unwrap();
                                let a: usize = a.parse().unwrap();
                                let b: usize = b.parse().unwrap_or(data.len() - 1).min(data.len() - 1);
                                range = Some((a, b));
                            }
                        }
                        let (a, b) = range.unwrap_or((0, data.len() - 1));
                        let head = match range {
                            Some(_) => format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\n\r\n", data.len(), b + 1 - a),
                            None => format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", data.len()),
                        };
                        if s.write_all(head.as_bytes()).is_err() {
                            return;
                        }
                        for c in data[a..=b].chunks(32 << 10) {
                            if s.write_all(c).is_err() {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                });
            }
        });
        port
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn without_a_system_downloads_folder_downloads_go_to_the_home_folder_s() {
        let home = PathBuf::from("/home/u");
        assert_eq!(pick_download_dir(Some("/data/dl".into()), Some(home.clone())), PathBuf::from("/data/dl"));
        assert_eq!(pick_download_dir(None, Some(home)), PathBuf::from("/home/u/Downloads"));
        assert_eq!(pick_download_dir(None, None), PathBuf::from("."));
    }

    #[test]
    fn repeating_a_note_is_not_a_change() {
        // Torrents set their note twice a second; an unchanged note must not move the revision
        // (every poller would refetch the list) or schedule a save (an idle seed rewriting it).
        let dir = std::env::temp_dir().join(format!("reidm-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 4).unwrap();
        let id = m.add_with(Request { url: "http://127.0.0.1:9/f.bin".into(), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
        m.set_note(id, Some("looking for peers"));
        let rev = m.revision();
        for _ in 0..10 {
            m.set_note(id, Some("looking for peers"));
        }
        assert_eq!(m.revision(), rev);
        m.set_note(id, None);
        assert!(m.revision() > rev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_short_of_space_is_told_the_shortfall_not_its_own_size() {
        // The note is what the window shows on hover. It used to say how many bytes the
        // download still had to write — "needs 1 B more" while the size was unknown — which
        // said nothing about the drive being short of the free space kept.
        let dir = std::env::temp_dir().join(format!("reidm-space-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 1).unwrap();
        m.update_settings(SettingsPatch { min_free_space_mib: Some(200), ..Default::default() }).unwrap();
        let id = m.add_with(Request { url: "http://127.0.0.1:9/f.bin".into(), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
        // Every drive reports 100 MiB free; the size is not known yet, so it needs one byte.
        m.0.faults.free_space.store((100 << 20) + 1, Ordering::SeqCst);
        let note = m.space_shortage(&m.get(id).unwrap()).expect("short of space");
        assert!(
            note.contains("needs 100.0 MiB more free space, 100.0 MiB free (reIDM keeps 200.0 MiB free"),
            "{note}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Three files that each fit alone filled the drive together, and none was finished.
    #[tokio::test]
    async fn room_promised_to_a_running_download_is_not_there_for_the_next() {
        let dir = std::env::temp_dir().join(format!("reidm-space-two-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 1).unwrap();
        m.update_settings(SettingsPatch { min_free_space_mib: Some(200), ..Default::default() }).unwrap();
        let ids = [1, 2].map(|n| m.add_with(Request { url: format!("http://127.0.0.1:9/{n}.bin"), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id);
        for id in ids {
            m.0.db.lock().unwrap().items.get_mut(&id).unwrap().size = Some(1000 << 20);
        }
        // Room for one and a half, above the 200 MiB to keep.
        m.0.faults.free_space.store((1700 << 20) + 1, Ordering::SeqCst);
        let shortage = |id| m.space_shortage(&m.get(id).unwrap());
        assert_eq!((shortage(ids[0]), shortage(ids[1])), (None, None), "each fits alone");
        let live = Live::new(0, None, &m.0.rev);
        m.0.live.lock().unwrap().insert(ids[0], live);
        assert_eq!(shortage(ids[0]), None, "the first carries on");
        let why = shortage(ids[1]).expect("no room for both");
        assert!(why.contains("already running") && why.contains("needs 500.0 MiB more"), "{why}");
        {
            let mut db = m.0.db.lock().unwrap();
            let it = db.items.get_mut(&ids[1]).unwrap();
            it.waiting_for_space = true;
        }
        assert_eq!(m.retry_waiting_for_space(), 0, "nor does it start by itself");
        m.0.live.lock().unwrap().clear();
        assert_eq!(m.retry_waiting_for_space(), 1, "until the first is done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_downloads_connections_can_be_raised_and_lowered() {
        // 40 MB, served at about 6 MB/s a connection: long enough to change it while it runs.
        let data: Vec<u8> = (0..40_000_000u32).map(|i| (i % 253) as u8 ^ (i >> 11) as u8).collect();
        let port = serve(data.clone());
        let dir = std::env::temp_dir().join(format!("reidm-conns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dl = dir.join("dl");
        let m = Manager::open(&dir.join("data"), dl.clone(), 2).unwrap();
        let id = m.add(Request { url: format!("http://127.0.0.1:{port}/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
        let workers = |m: &Manager| m.0.live.lock().unwrap().get(&id).map(|l| l.plan.lock().unwrap().workers);
        wait_for("it to start with two connections", || workers(&m) == Some(2));
        m.set_connections(id, Some(6)).unwrap();
        wait_for("six at once, not at the next top-up", || workers(&m) == Some(6));
        m.set_connections(id, Some(1)).unwrap();
        wait_for("the five over the new number to stop", || workers(&m).is_none_or(|w| w == 1));
        assert_eq!(m.get(id).unwrap().max_connections, Some(1), "kept for its next start");
        wait_for("the download to finish", || m.get(id).unwrap().status == Status::Done);
        let it = m.get(id).unwrap();
        assert!(std::fs::read(&it.path).unwrap() == data, "the ranges handed back were fetched by the others: the file is whole");
        assert!(it.active_secs <= 120, "its time is counted: {}", it.active_secs);
        assert!(m.set_connections(id, Some(0)).is_err() && m.set_connections(id, Some(33)).is_err());
        m.set_connections(id, None).unwrap();
        assert_eq!(m.get(id).unwrap().max_connections, None, "back to the setting");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lowering_the_connections_as_the_others_finish_never_strands_a_range() {
        // A connection told to leave still has its last write to make. When the other finishes
        // meanwhile, its range must not be left with nobody to fetch it. The write after the
        // change is held up long enough for that; it is the leaving connection's in some rounds
        // and the other's in the rest.
        let data: Vec<u8> = (0..1_300_000u32).map(|i| (i % 249) as u8 ^ (i >> 9) as u8).collect();
        let port = serve(data.clone());
        let dir = std::env::temp_dir().join(format!("reidm-shed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dl = dir.join("dl");
        let m = Manager::open(&dir.join("data"), dl.clone(), 2).unwrap();
        for round in 0..16u64 {
            let id = m.add(Request { url: format!("http://127.0.0.1:{port}/f{round}.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
            wait_for("both connections", || m.0.live.lock().unwrap().get(&id).is_some_and(|l| l.plan.lock().unwrap().workers == 2));
            tokio::time::sleep(Duration::from_millis(12 + round * 2)).await;
            m.0.faults.stall_next.store(900, Ordering::SeqCst);
            m.set_connections(id, Some(1)).unwrap();
            wait_for("the download to end", || matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)));
            m.0.faults.stall_next.store(0, Ordering::SeqCst);
            let it = m.get(id).unwrap();
            assert_eq!(it.status, Status::Done, "round {round}: {:?}", it.status);
            assert!(std::fs::read(&it.path).unwrap() == data, "round {round}: the file is not whole");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_extraction_cut_off_by_a_restart_can_be_tried_again() {
        let dir = std::env::temp_dir().join(format!("reidm-extract-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let id = {
            let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
            let id = m.add_with(Request { url: "http://127.0.0.1:9/a.zip".into(), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
            let mut db = m.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).unwrap();
            it.status = Status::Done;
            it.extracted = Some(extract::Extraction::Running);
            drop(db);
            m.save_now();
            assert!(m.flush());
            id
        };
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
        let it = m.get(id).unwrap();
        assert!(!matches!(it.extracted, Some(extract::Extraction::Running)), "nothing is extracting it any more: {:?}", it.extracted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_over_ipv6_is_tried_over_ipv4_once() {
        use http_server::{http_on, ranged, reply};
        let data: Vec<u8> = (0..3u32 << 20).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        let l4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let Ok(l6) = std::net::TcpListener::bind(("::1", l4.local_addr().unwrap().port())) else {
            eprintln!("SKIPPED: this computer has no IPv6, or its port is taken");
            return;
        };
        let six = http_on(l6, |_, _, s| reply(s, "403 Forbidden", "", b""));
        let four = http_on(l4, move |a, _, s| if a.path == "/f.bin" { ranged(a, s, &sent) } else { reply(s, "403 Forbidden", "", b"") });
        let dir = std::env::temp_dir().join(format!("reidm-v4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 4).unwrap();
        m.update_settings(SettingsPatch { proxy: Some(Proxy { mode: ProxyMode::None, ..Default::default() }), ..Default::default() }).unwrap();
        let url = |p: &str| format!("http://two.example:{}{p}", four.port);
        // As the browser hands it over: what the check learns, and then every connection of the download,
        // which asks with nothing learnt.
        let id = m.add_checked(Request { url: url("/f.bin"), ..Default::default() }, AddOptions::default()).await.unwrap().id;
        wait_for("the download over IPv4", || m.get(id).unwrap().status == Status::Done);
        assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
        assert!(six.count() > 0, "IPv6 came first");
        // Refused over both: said as before, after one more request and no more.
        let (was6, was4) = (six.count(), four.count());
        let e = m.add_checked(Request { url: url("/no.bin"), user_agent: Some("x".into()), ..Default::default() }, AddOptions::default()).await.unwrap_err().to_string();
        assert!(e.contains("HTTP 403"), "{e}");
        assert_eq!((six.count() - was6, four.count() - was4), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A server whose IPv6 address leads nowhere: each connection goes over IPv4 almost at once, not when the
    /// first has been given up. The HTTP library sees to it; this notices if that ever ends.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dead_ipv6_address_holds_no_download_up() {
        use http_server::{http_on, ranged};
        let data: Vec<u8> = (0..3u32 << 20).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        let l4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let Some(_dead) = dial::Silent::at(std::net::Ipv6Addr::LOCALHOST.into(), l4.local_addr().unwrap().port()) else {
            eprintln!("SKIPPED: this computer has no IPv6, or its port is taken");
            return;
        };
        let four = http_on(l4, move |a, _, s| ranged(a, s, &sent));
        let dir = std::env::temp_dir().join(format!("reidm-dead6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 4).unwrap();
        // So long that a connection which waits for the first address doesn't get there in this test's time.
        m.update_settings(SettingsPatch { proxy: Some(Proxy { mode: ProxyMode::None, ..Default::default() }), connect_timeout_secs: Some(300), ..Default::default() }).unwrap();
        let id = m.add(Request { url: format!("http://two.example:{}/f.bin", four.port), ..Default::default() }).unwrap();
        wait_for("the download over IPv4", || m.get(id).unwrap().status == Status::Done);
        assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_write_never_leaves_counted_bytes_missing() {
        let data: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8 ^ (i >> 13) as u8).collect();
        let port = serve(data.clone());
        let dir = std::env::temp_dir().join(format!("reidm-fault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dl = dir.join("dl");
        let m = Manager::open(&dir.join("data"), dl.clone(), 4).unwrap();
        // The disk "fills up" a quarter of the way in, part way through some connection's batch.
        m.0.faults.fail_after.store(1_000_000 + 12_345, Ordering::SeqCst);
        let id = m.add(Request { url: format!("http://127.0.0.1:{port}/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
        wait_for("the full disk to stop the download", || matches!(m.get(id).unwrap().status, Status::Failed(_)));

        let it = m.get(id).unwrap();
        let Status::Failed(why) = &it.status else { unreachable!() };
        assert!(why.contains("disk is full"), "the user is told what to do: {why}");
        // Every byte the list counts is in the part file — none of them is a hole.
        let part = std::fs::read(m.part_for(&it)).unwrap();
        let mut counted = 0;
        for s in it.segments() {
            let (a, b) = (s.start as usize, (s.start + s.done) as usize);
            assert_eq!(&part[a..b], &data[a..b], "range {a}..{b} is counted but not on disk");
            counted += s.done;
        }
        assert!(counted > 0 && counted <= 1_012_345, "{counted}");
        assert_eq!(it.downloaded, counted);
        // What is saved for the next start says the same.
        assert!(m.flush());
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("data/downloads.json")).unwrap()).unwrap();
        let saved_done: u64 = saved["items"][id.to_string()]["segments"].as_array().unwrap().iter().map(|s| s["done"].as_u64().unwrap()).sum();
        assert_eq!(saved_done, counted);

        // Space is freed and the download resumed: the result is the file, byte for byte.
        m.0.faults.fail_after.store(0, Ordering::SeqCst);
        m.resume(id).unwrap();
        wait_for("the resumed download to finish", || m.get(id).unwrap().status == Status::Done);
        assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data, "the resumed file differs from the original");
    }

    /// A network share on a Mac answers the full flush with "not supported": every download to
    /// one failed at 100 %, with nothing recorded to resume from.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_without_a_full_flush_can_still_be_downloaded_to() {
        let data: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8).collect();
        let port = serve(data.clone());
        let dir = std::env::temp_dir().join(format!("reidm-noflush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 4).unwrap();
        m.0.faults.no_full_flush.store(true, Ordering::SeqCst);
        let id = m.add(Request { url: format!("http://127.0.0.1:{port}/f.bin"), ..Default::default() }).unwrap();
        wait_for("the download to end", || matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)));
        let it = m.get(id).unwrap();
        assert_eq!(it.status, Status::Done);
        assert_eq!(it.downloaded, data.len() as u64, "and it is recorded");
        assert!(std::fs::read(&it.path).unwrap() == data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn waiting_for_the_speed_limit_is_not_the_server_going_quiet() {
        use http_server::{http, reply};
        let data: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        let srv = http(move |_, _, s| reply(s, "200 OK", "", &sent));
        let dir = std::env::temp_dir().join(format!("reidm-slow-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
        // The shortest time a server may go quiet, and other connections that have taken more
        // than that much of the limit: this one's first bytes have to wait for them.
        m.update_settings(SettingsPatch { idle_timeout_secs: Some(10), speed_limit: Some(10_000), limit_enabled: Some(true), ..Default::default() }).unwrap();
        let limiter = m.0.limiter.clone();
        let _others = tokio::spawn(async move { limiter.take(120_000, std::future::pending()).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dir.join("dl")), ..Default::default() }).unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        wait_for("the download to end", || matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)));
        let it = m.get(id).unwrap();
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == data);
        assert_eq!(srv.count(), 2, "one look and one transfer: the server was never at fault");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A server that gives one file at a time, over two connections: the downloads take turns.
    #[tokio::test(flavor = "multi_thread")]
    async fn many_downloads_from_a_server_of_few_connections_all_arrive() {
        let data: Vec<u8> = (0..512u32 << 10).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        // Which file it is giving, over how many connections, and when it last did.
        let giving = Mutex::new((String::new(), 0, Instant::now()));
        let srv = http_server::http(move |a, _, s| {
            let mine = {
                let mut g = giving.lock().unwrap();
                if g.1 == 0 && (g.0.is_empty() || g.2.elapsed() > Duration::from_millis(500)) {
                    g.0 = a.path.clone();
                }
                let mine = g.0 == a.path && g.1 < 2;
                g.1 += i32::from(mine);
                mine
            };
            if !mine {
                return http_server::reply(s, "503 Service Unavailable", "", b"");
            }
            trickle(a, &sent, s, 16 << 10, |_| false);
            let mut g = giving.lock().unwrap();
            (g.1, g.2) = (g.1 - 1, Instant::now());
        });
        let dir = std::env::temp_dir().join(format!("reidm-crowd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 8).unwrap();
        m.update_settings(SettingsPatch { max_concurrent: Some(3), retries: Some(3), retry_wait_secs: Some(1), ..Default::default() }).unwrap();
        let ids: Vec<u64> = (0..6).map(|i| m.add(Request { url: srv.url(&format!("/{i}.bin")), dir: Some(dir.join("dl")), ..Default::default() }).unwrap()).collect();
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let all = m.list();
            assert!(!all.iter().any(|i| matches!(i.status, Status::Failed(_) | Status::Paused)), "{:?}", all.iter().map(|i| &i.status).collect::<Vec<_>>());
            if all.iter().all(|i| i.status == Status::Done) {
                break;
            }
            assert!(Instant::now() < end, "{:?}", all.iter().map(|i| (&i.status, i.downloaded, &i.note)).collect::<Vec<_>>());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(ids.iter().all(|id| std::fs::read(&m.get(*id).unwrap().path).unwrap() == data));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 4 MB in `connections` ranges from a server that sends the third request (the first is the look) as
    /// `slowly` does; what it was asked, and how the download ended.
    async fn with_a_slow_one(name: &str, connections: usize, patch: SettingsPatch, before: impl Fn(&Manager), slowly: impl Fn(&http_server::Asked, &[u8], &mut std::net::TcpStream, usize) -> bool + Send + Sync + 'static) -> (usize, Duration) {
        let data: Vec<u8> = (0..4u32 << 20).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        let srv = http_server::http(move |a, n, s| {
            if !slowly(a, &sent, s, n) {
                http_server::ranged(a, s, &sent);
            }
        });
        let dir = std::env::temp_dir().join(format!("reidm-crawl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), connections).unwrap();
        m.update_settings(patch).unwrap();
        before(&m);
        let at = Instant::now();
        let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dir.join("dl")), ..Default::default() }).unwrap();
        let end = Instant::now() + Duration::from_secs(60);
        while !matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)) {
            assert!(Instant::now() < end, "still {:?}", m.get(id).unwrap());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let it = m.get(id).unwrap();
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == data);
        let _ = std::fs::remove_dir_all(&dir);
        (srv.count(), at.elapsed())
    }

    /// Send the range asked for a little at a time, until `over`.
    fn trickle(a: &http_server::Asked, data: &[u8], s: &mut std::net::TcpStream, bytes: usize, over: impl Fn(usize) -> bool) {
        let (from, to) = a.range().unwrap();
        let to = to.unwrap_or(data.len() - 1);
        let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len(), to - from + 1).as_bytes());
        let mut at = from;
        while at <= to {
            let n = if over(at - from) { to + 1 - at } else { bytes.min(to + 1 - at) };
            if s.write_all(&data[at..at + n]).is_err() {
                return;
            }
            at += n;
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_that_crawls_at_the_end_is_replaced() {
        let slow = |a: &http_server::Asked, d: &[u8], s: &mut std::net::TcpStream, n: usize| n == 3 && { trickle(a, d, s, 50, |_| false); true };
        let (asked, took) = with_a_slow_one("end", 8, Default::default(), |_| (), slow).await;
        assert!(took < Duration::from_secs(20), "{took:?}");
        assert!(asked <= 1 + 8 + 4, "asked {asked} times: ranges split, and one replaced");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_alone_that_has_come_to_a_crawl_is_replaced() {
        // Fast for a while, in pieces that can be measured, then nearly nothing.
        let slow = |a: &http_server::Asked, d: &[u8], s: &mut std::net::TcpStream, n: usize| n == 1 && {
            let (from, _) = a.range().unwrap();
            let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", d.len() - 1, d.len(), d.len() - from).as_bytes());
            for (i, c) in d[from..].chunks(100_000).enumerate() {
                for c in c.chunks(if i < 20 { 100_000 } else { 20 }) {
                    if s.write_all(c).is_err() {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(60));
                }
            }
            true
        };
        let (asked, took) = with_a_slow_one("alone", 1, Default::default(), |_| (), slow).await;
        assert!(asked == 3 && took < Duration::from_secs(30), "{asked} requests in {took:?}");
    }

    /// The server gives no connection more than it said, and a new one in place of the slow one is one more
    /// for a moment: the slow one is all there is, and stays.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_crawling_connection_stays_where_the_server_refuses_another() {
        let (refused, at) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(u64::MAX)));
        let once = refused.clone();
        let slow = move |a: &http_server::Asked, d: &[u8], s: &mut std::net::TcpStream, n: usize| match n {
            2 => {
                let from = a.range().unwrap().0;
                trickle(a, d, s, 50, |sent| {
                    at.store((from + sent) as u64, Ordering::SeqCst);
                    refused.load(Ordering::SeqCst)
                });
                true
            }
            // What the slow one is to send next: the others begin elsewhere.
            _ if a.range().is_some_and(|(from, _)| (from as u64).abs_diff(at.load(Ordering::SeqCst)) < 5000) => {
                assert!(!refused.load(Ordering::SeqCst), "asked once and no more");
                refused.store(true, Ordering::SeqCst);
                http_server::reply(s, "503 Service Unavailable", "", b"");
                true
            }
            _ => false,
        };
        let (_, took) = with_a_slow_one("refused", 2, Default::default(), |_| (), slow).await;
        assert!(once.load(Ordering::SeqCst), "it was tried");
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    /// A limit the user set, a slow disk and a server that is known to allow no more: nothing is replaced.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_isnt_the_servers_fault_replaces_no_connection() {
        let limit = SettingsPatch { speed_limit: Some(400_000), limit_enabled: Some(true), ..Default::default() };
        assert_eq!(with_a_slow_one("limit", 1, limit, |_| (), |_, _, _, _| false).await.0, 2);
        let slow_disk = |m: &Manager| m.0.faults.stall_next.store(6000, Ordering::SeqCst);
        assert_eq!(with_a_slow_one("disk", 1, Default::default(), slow_disk, |_, _, _, _| false).await.0, 2);
        // A line that is slow from beginning to end.
        let all_slow = |a: &http_server::Asked, d: &[u8], s: &mut std::net::TcpStream, n: usize| n > 0 && { trickle(a, d, s, 4000, |sent| sent > 400_000); true };
        assert_eq!(with_a_slow_one("line", 1, Default::default(), |_| (), all_slow).await.0, 2);
        let known = |m: &Manager| m.0.hosts.learn("127.0.0.1", 1);
        let slow = |a: &http_server::Asked, d: &[u8], s: &mut std::net::TcpStream, n: usize| n == 1 && { trickle(a, d, s, 300_000, |sent| !(2_000_000..2_002_000).contains(&sent)); true };
        assert_eq!(with_a_slow_one("known", 1, Default::default(), known, slow).await.0, 2);
    }

    #[test]
    fn a_range_not_begun_makes_no_part_file_too_short() {
        let mut segs = initial_segments(Some(4 << 20), true, 4);
        assert_eq!(reaches(&segs), 0);
        segs[1].done = 1000;
        assert_eq!(reaches(&segs), (1 << 20) + 1000);
    }

    #[test]
    fn a_connection_crawls_only_where_others_dont() {
        let mut p = Plan { segs: vec![Segment::new(0, 399_999), Segment::new(400_000, 800_000)], workers: 1, ..Default::default() };
        let mut slow = 0;
        assert!(!p.crawls(0, 2000, &mut slow), "nothing to compare it with");
        p.paced(1, 7000);
        assert!(!p.crawls(0, 2000, &mut slow), "a slow line, uneven");
        p.paced(1, 5_000_000);
        assert!(p.crawls(0, 2000, &mut slow));
        assert!(!p.crawls(0, 60_000, &mut slow), "done in seconds");
        assert!(p.crawls(0, 0, &mut slow), "nothing comes at all");
        p.segs[0].end = 90_000_000;
        p.workers = 3;
        assert!(!p.crawls(0, 2000, &mut slow), "the others take over what it has left");
        p.workers = 1;
        p.replaced = MOST_REPLACED;
        assert!(!p.crawls(0, 2000, &mut slow), "enough is enough");
        (p.replaced, p.best) = (0, 5_000_000);
        p.paces.clear();
        assert_eq!((0..7).map(|_| p.crawls(0, 2000, &mut slow)).collect::<Vec<_>>(), [false, false, false, false, false, true, true]);
        assert!(!p.crawls(0, 90_000, &mut slow.clone()) || p.best / 20 > 90_000);
        assert!(!p.crawls(0, 300_000, &mut slow) && slow == 0, "it has caught itself");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_limit_learnt_too_low_is_raised_by_what_the_server_serves() {
        // Slowed down to take ten seconds: still at it when the connections are looked at.
        let port = serve(vec![7u8; 40_000_000]);
        let dir = std::env::temp_dir().join(format!("reidm-raise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 8).unwrap();
        m.0.hosts.learn("127.0.0.1", 1);
        let id = m.add_with(Request { url: format!("http://127.0.0.1:{port}/f.bin"), dir: Some(dir.join("dl")), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
        m.set_connections(id, Some(4)).unwrap();
        m.set_speed_limit(id, Some(4_000_000)).unwrap();
        m.resume(id).unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while m.0.hosts.limit("127.0.0.1") != Some(4) {
            assert!(Instant::now() < end && m.get(id).unwrap().status != Status::Done, "still held to {:?}", m.0.hosts.limit("127.0.0.1"));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        m.remove(id, true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connections_refused_in_the_same_moment_do_not_all_leave() {
        use http_server::{http, ranged, reply};
        let data: Vec<u8> = (0..4u32 << 20).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        // One look, then both connections are told that the server is too busy; then it isn't.
        let srv = http(move |a, n, s| match n {
            1 | 2 => reply(s, "503 Service Unavailable", "", b""),
            _ => ranged(a, s, &sent),
        });
        let dir = std::env::temp_dir().join(format!("reidm-together-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
        // Each gave its range back because the other was working, before either is counted out.
        m.0.faults.meet.store(2, Ordering::SeqCst);
        let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dir.join("dl")), ..Default::default() }).unwrap();
        wait_for("the download to end", || matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)));
        assert!(m.0.faults.met.load(Ordering::SeqCst) >= 2, "they never met, so nothing was tried");
        let it = m.get(id).unwrap();
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_that_panics_fails_and_frees_its_place() {
        let port = serve(vec![1u8; 1000]);
        let dir = std::env::temp_dir().join(format!("reidm-panic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 1).unwrap();
        m.update_settings(SettingsPatch { max_concurrent: Some(1), ..Default::default() }).unwrap();
        m.0.faults.panic.store(true, Ordering::SeqCst);
        let ids: Vec<u64> = (0..2).map(|i| m.add(Request { url: format!("http://127.0.0.1:{port}/{i}.bin"), dir: Some(dir.join("dl")), ..Default::default() }).unwrap()).collect();
        let end = Instant::now() + Duration::from_secs(10);
        while m.get(ids[1]).unwrap().status != Status::Done {
            assert!(Instant::now() < end, "{:?}, behind {:?}", m.get(ids[1]).unwrap().status, m.get(ids[0]).unwrap().status);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(matches!(m.get(ids[0]).unwrap().status, Status::Failed(_)), "{:?}", m.get(ids[0]).unwrap().status);
        m.resume(ids[0]).unwrap();
        wait_for("the first one, tried again", || m.get(ids[0]).unwrap().status == Status::Done);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_found_good_in_time_is_taken_however_long_adding_it_takes() {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let srv = http_server::http(move |_, _, s| {
            // The list is busy from now on, for longer than the caller waits for the check.
            let _ = tx.lock().unwrap().send(());
            std::thread::sleep(Duration::from_millis(100));
            http_server::reply(s, "200 OK", "", b"a file");
        });
        let dir = std::env::temp_dir().join(format!("reidm-within-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 1).unwrap();
        let me = m.clone();
        std::thread::spawn(move || {
            rx.recv().unwrap();
            let _busy = me.0.db.lock().unwrap();
            std::thread::sleep(Duration::from_millis(1500));
        });
        let opts = AddOptions { later: true, within_ms: Some(600), ..Default::default() };
        let r = m.add_checked(Request { url: srv.url("/f.bin"), ..Default::default() }, opts).await;
        assert_eq!((r.is_ok(), m.list().len()), (true, 1), "refused and taken: the browser would fetch it too: {r:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_torrent_nobody_shares_lets_other_downloads_run() {
        let data = b"a file".to_vec();
        let sent = data.clone();
        let srv = http_server::http(move |_, _, s| http_server::reply(s, "200 OK", "", &sent));
        let dir = std::env::temp_dir().join(format!("reidm-stalled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
        m.update_settings(SettingsPatch { max_concurrent: Some(1), torrent_dht: Some(false), ..Default::default() }).unwrap();
        let t = m.add(Request { url: "magnet:?xt=urn:btih:00112233445566778899aabbccddeeff00112233".into(), dir: Some(dir.join("dl")), ..Default::default() }).unwrap();
        let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dir.join("dl")), ..Default::default() }).unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while m.get(id).unwrap().status != Status::Done {
            assert!(Instant::now() < end, "still {:?}, behind a torrent that is {:?}", m.get(id).unwrap().status, m.get(t).unwrap().status);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(m.get(t).unwrap().status, Status::Running, "the torrent goes on looking");
        m.pause(t);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_changed_at_once_are_all_saved_whole() {
        let dir = std::env::temp_dir().join(format!("reidm-settings-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
        std::thread::scope(|s| {
            for t in 0..8u64 {
                let m = &m;
                s.spawn(move || {
                    for i in 0..10 {
                        let patch = SettingsPatch { speed_limit: Some(1000 * t + i), ..Default::default() };
                        m.update_settings(patch).expect("saved");
                    }
                });
            }
        });
        let saved: Settings = serde_json::from_slice(&std::fs::read(dir.join("data/settings.json")).unwrap()).expect("whole");
        assert_eq!(saved.speed_limit, m.settings().speed_limit, "the last change is the one saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_referer_ends_before_the_fragment() {
        let dir = std::env::temp_dir().join(format!("reidm-referer-{}", std::process::id()));
        let m = Manager::open(&dir, dir.join("dl"), 1).unwrap();
        let sent = |r: &str| m.headers(&Request { referer: Some(r.into()), ..Default::default() }).get(header::REFERER).map(|v| v.to_str().unwrap().to_string());
        assert_eq!(sent("https://site.example/p?x=1#access_token=secret").as_deref(), Some("https://site.example/p?x=1"));
        assert_eq!(sent("https://site.example/").as_deref(), Some("https://site.example/"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("a:b*c?.zip"), "a_b_c_.zip");
        assert_eq!(sanitize_filename("..."), "download");
        assert_eq!(sanitize_filename(". ."), "download");
        assert_eq!(sanitize_filename(" . "), "download");
        assert_eq!(sanitize_filename("C:\\x\\y.exe"), "y.exe");
        assert_eq!(sanitize_filename(""), "download");
    }

    #[test]
    fn sanitize_windows_devices() {
        // Writing to these silently discards the data on Windows.
        assert_eq!(sanitize_filename("NUL"), "_NUL");
        assert_eq!(sanitize_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_filename("LPT1"), "_LPT1");
        assert_eq!(sanitize_filename("com9.log"), "_com9.log");
        // Near misses stay untouched.
        assert_eq!(sanitize_filename("console.txt"), "console.txt");
        assert_eq!(sanitize_filename("COM10.txt"), "COM10.txt");
    }

    #[test]
    fn names_that_disguise_their_type_are_defused() {
        // RIGHT-TO-LEFT OVERRIDE would display this as "invoiceexe.pdf".
        assert_eq!(sanitize_filename("invoice\u{202E}fdp.exe"), "invoice_fdp.exe");
        assert_eq!(sanitize_filename("a\u{2067}b.txt"), "a_b.txt");
    }

    #[test]
    fn long_names_are_cut_keeping_the_extension() {
        let long = format!("{}.tar.gz", "é".repeat(200));
        let s = sanitize_filename(&long);
        assert!(s.len() <= MAX_NAME_BYTES, "{}", s.len());
        assert!(s.ends_with("é.gz"), "cut on a character boundary, extension kept: {s}");
        // A part file's name ("<id>-<name>.reidm") must still fit in 255 bytes.
        assert!(format!("{}-{s}.reidm", u64::MAX).len() <= 255);
        assert_eq!(sanitize_filename("short.zip"), "short.zip");
    }

    #[test]
    fn names_taken_on_disk_are_skipped_before_the_list_is_locked() {
        // The candidates are worked out without the list's lock, so a stat on a slow or synced
        // folder cannot hold up the window and the other downloads.
        let d = std::env::temp_dir().join(format!("reidm-free-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("f.bin"), b"x").unwrap();
        // A part file of an earlier run counts as taken too.
        std::fs::write(d.join("f (1).bin.reidm"), b"x").unwrap();
        assert_eq!(free_names(&d, "f.bin", 2), vec![d.join("f (2).bin"), d.join("f (3).bin")]);
        // Once its file is gone, the plain name is free again.
        std::fs::remove_file(d.join("f.bin")).unwrap();
        assert_eq!(free_names(&d, "f.bin", 2), vec![d.join("f.bin"), d.join("f (2).bin")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn many_links_with_one_name_get_one_name_each() {
        // Only eight names are checked before the list is locked. A batch larger than that
        // falls back to choosing under the lock, and must still give every download its own
        // name.
        let dir = std::env::temp_dir().join(format!("reidm-many-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap();
        let reqs: Vec<Request> = (0..12)
            .map(|i| Request { url: format!("http://127.0.0.1:9/f{i}.bin"), filename: Some("report.pdf".into()), ..Default::default() })
            .collect();
        let out = m.add_many_with(reqs, AddOptions { later: true, ..Default::default() });
        let paths: Vec<PathBuf> = out.iter().filter_map(|(_, r)| r.as_ref().ok()).map(|o| m.get(o.id).unwrap().path.clone()).collect();
        assert_eq!(paths.len(), 12, "{out:?}");
        let unique: HashSet<&PathBuf> = paths.iter().collect();
        assert_eq!(unique.len(), 12, "{paths:?}");
        assert_eq!(paths[0].file_name().unwrap(), "report.pdf");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disposition() {
        assert_eq!(filename_from_disposition("attachment; filename=\"a b.zip\"").as_deref(), Some("a b.zip"));
        assert_eq!(filename_from_disposition("attachment; filename*=UTF-8''%E2%82%AC.txt").as_deref(), Some("€.txt"));
        // A semicolon inside the quoted name must not split the parameter.
        assert_eq!(filename_from_disposition("attachment; filename=\"a;b.zip\"").as_deref(), Some("a;b.zip"));
        // RFC 5987 with a language tag, and filename* winning over filename.
        assert_eq!(filename_from_disposition("attachment; filename*=UTF-8'en'caf%C3%A9.txt").as_deref(), Some("café.txt"));
        assert_eq!(
            filename_from_disposition("attachment; filename=\"plain.txt\"; filename*=UTF-8''better.txt").as_deref(),
            Some("better.txt")
        );
        assert_eq!(filename_from_disposition("Attachment; FileName = \"report.pdf\"").as_deref(), Some("report.pdf"));
        assert_eq!(filename_from_disposition("attachment").as_deref(), None);
    }

    #[test]
    fn url_identity_ignores_fragment_and_query_order() {
        let k = |u: &str| url_key(&url::Url::parse(u).unwrap());
        assert_eq!(k("https://a.example/f.zip?a=1&b=2"), k("https://a.example/f.zip?b=2&a=1"));
        assert_eq!(k("https://a.example/f.zip#part2"), k("https://a.example/f.zip"));
        assert_eq!(k("https://A.example/f.zip"), k("https://a.example/f.zip"), "host is case-insensitive");
        // Genuinely different downloads must not collide.
        assert_ne!(k("https://a.example/f.zip?a=1"), k("https://a.example/f.zip?a=2"));
        assert_ne!(k("https://a.example/f.zip"), k("https://b.example/f.zip"));
        assert_ne!(k("https://a.example/f.zip"), k("https://a.example/g.zip"));
        assert_ne!(k("http://a.example/f.zip"), k("https://a.example/f.zip"));
        // An encoded separator inside a value is not a separator.
        assert_ne!(k("https://a.example/f?a=1%26b%3D2"), k("https://a.example/f?a=1&b=2"));
        // A repeated parameter's order is part of what it means.
        assert_ne!(k("https://a.example/f?id=2&id=1"), k("https://a.example/f?id=1&id=2"));
        assert_eq!(k("https://a.example/f?b=1&id=2&a=0&id=1"), k("https://a.example/f?id=2&a=0&id=1&b=1"));
    }

    #[test]
    fn segment_completion_is_inclusive() {
        let full = Segment { done: 10, ..Segment::new(10, 19) };
        assert!(full.complete(), "end is inclusive, so 10..=19 is 10 bytes");
        let short = Segment { done: 9, ..Segment::new(10, 19) };
        assert!(!short.complete());
        let unknown = Segment { done: 5, ..Segment::new(0, u64::MAX) };
        assert!(!unknown.complete());
        let finished = Segment { done: 5, finished: true, ..Segment::new(0, u64::MAX) };
        assert!(finished.complete());
    }

    #[test]
    fn the_scheduler_does_not_repeat_the_hour_the_clocks_go_back() {
        let t = |h: u32, m: u32| chrono::NaiveDate::from_ymd_opt(2026, 10, 25).unwrap().and_hms_opt(h, m, 0).unwrap();
        // 02:59 summer time, then 02:00 winter time: the mark stays at 02:59...
        assert_eq!(scheduler_mark(t(2, 59), t(2, 0)), t(2, 59));
        // ...so a start at 02:30 is not due a second time in the repeated hour.
        let sched = schedule::Schedule { enabled: true, start: Some("02:30".into()), ..Default::default() };
        assert_eq!(sched.due(t(2, 0), t(2, 31)), Some(schedule::Action::Start), "following the clock back starts it twice");
        assert_eq!(sched.due(scheduler_mark(t(2, 59), t(2, 0)), t(2, 31)), None);
        // Forward time moves on as ever, and a big step back (the clock being set) is followed.
        assert_eq!(scheduler_mark(t(2, 0), t(2, 1)), t(2, 1));
        assert_eq!(scheduler_mark(t(9, 0), t(1, 0)), t(1, 0));
    }

    #[test]
    fn content_range_parses() {
        assert_eq!(parse_content_range("bytes 0-0/1234"), Some((0, 0, Some(1234))));
        assert_eq!(parse_content_range("bytes 100-199/*"), Some((100, 199, None)));
        assert_eq!(parse_content_range("bytes */0"), None);
        assert_eq!(parse_content_range("items 1-2/3"), None);
    }

    /// The bytes every range covers, in order, so tests can check nothing overlaps or is lost.
    fn coverage(segs: &[Segment]) -> Vec<(u64, u64)> {
        let mut v: Vec<(u64, u64)> = segs.iter().map(|s| (s.start, s.end)).collect();
        v.sort();
        v
    }

    #[test]
    fn an_idle_connection_takes_an_unowned_range_first() {
        let mut segs = initial_segments(Some(8 << 20), true, 4);
        segs[0].active = true;
        assert_eq!(claim(&mut segs, true), Some(1));
        assert!(segs[1].active);
        assert_eq!(segs.len(), 4, "nothing was split");
    }

    #[test]
    fn splitting_halves_the_largest_remaining_range_without_overlap() {
        let mut segs = initial_segments(Some(8 << 20), true, 2);
        for s in &mut segs {
            s.active = true;
        }
        segs[0].done = 4 << 20; // finished
        segs[1].done = 1 << 20; // 3 MiB to go
        segs[1].claimed = 64 << 10; // and a write in flight
        segs[0].active = false;
        let n = claim(&mut segs, true).expect("a split");
        assert_eq!(n, 2);
        let victim = &segs[1];
        let piece = &segs[2];
        // The in-flight write stays with its owner.
        assert!(victim.end >= victim.start + victim.done + victim.claimed - 1);
        assert_eq!(piece.start, victim.end + 1);
        assert_eq!(piece.end, (8 << 20) - 1);
        // The two halves are within a byte of each other.
        let left = victim.end + 1 - (victim.start + victim.done + victim.claimed);
        let right = piece.end + 1 - piece.start;
        assert!(left.abs_diff(right) <= 1, "{left} vs {right}");
        // Still exactly one cover of the file.
        let cov = coverage(&segs);
        assert_eq!(cov.first().unwrap().0, 0);
        for w in cov.windows(2) {
            assert_eq!(w[0].1 + 1, w[1].0);
        }
        assert_eq!(cov.last().unwrap().1, (8 << 20) - 1);
    }

    #[test]
    fn small_remainders_and_unsplittable_downloads_are_left_alone() {
        let mut segs = initial_segments(Some(4 << 20), true, 1);
        segs[0].active = true;
        segs[0].done = (4 << 20) - MIN_PIECE; // less than two pieces left
        assert_eq!(claim(&mut segs, true), None);
        let mut one = initial_segments(Some(4 << 20), false, 8);
        one[0].active = true;
        assert_eq!(claim(&mut one, false), None, "a server without ranges cannot be split");
    }
}
