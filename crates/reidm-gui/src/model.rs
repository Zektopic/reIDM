//! Mirrors the daemon's JSON: the list's rows (`/api/downloads/rows`), settings and status.

use serde::Deserialize;
use crate::i18n::{tr, trf};
use reidm_core::category::OwnCategory;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Request {
    pub url: String,
    pub referer: Option<String>,
    /// A video fetched through yt-dlp: `url` is then the page, and this the format asked for.
    pub media: Option<Media>,
}

#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
pub struct Media {
    pub format: String,
    /// Only a part of the video.
    #[serde(default)]
    pub part: Option<reidm_core::cut::Part>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", content = "error")]
pub enum Status {
    Queued,
    Running,
    Paused,
    Done,
    Failed(String),
}

impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Status::Queued => tr("Queued"),
            Status::Running => tr("Downloading"),
            Status::Paused => tr("Paused"),
            Status::Done => tr("Complete"),
            Status::Failed(_) => tr("Error"),
        }
    }

    /// Only these states can be stopped or started.
    pub fn is_active(&self) -> bool {
        matches!(self, Status::Running | Status::Queued)
    }
    pub fn is_stopped(&self) -> bool {
        matches!(self, Status::Paused | Status::Failed(_))
    }

    /// Sorting order for the Status column: what needs attention first.
    pub fn rank(&self) -> u8 {
        match self {
            Status::Running => 0,
            Status::Queued => 1,
            Status::Paused => 2,
            Status::Failed(_) => 3,
            Status::Done => 4,
        }
    }
}

/// A torrent's summary, as a list row carries it (the file list is only in the full item).
#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
pub struct TorrentRow {
    #[serde(default)]
    pub info_hash: String,
    #[serde(default)]
    pub name: String,
    /// Where its files are, when known.
    #[serde(default)]
    pub folder: Option<PathBuf>,
    #[serde(default)]
    pub uploaded: u64,
    #[serde(default)]
    pub peers: u32,
    #[serde(default)]
    pub seeding: bool,
    #[serde(default)]
    pub files: usize,
    #[serde(default)]
    pub skipped: usize,
}

/// A saved sign-in as the service shows it: never with its password.
#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
pub struct SignIn {
    pub site: String,
    pub user: String,
}

/// One row of the download list.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(from = "RowWire")]
pub struct Item {
    pub id: u64,
    pub request: Request,
    pub path: PathBuf,
    pub size: Option<u64>,
    pub downloaded: u64,
    pub status: Status,
    pub added: u64,
    pub last_try: Option<u64>,
    pub finished_at: Option<u64>,
    /// The server's date for the file.
    pub server_date: Option<u64>,
    pub resumable: bool,
    /// This download's own speed cap, bytes per second.
    pub speed_limit: Option<u64>,
    /// In the scheduled queue (*Download Later*).
    pub scheduled: bool,
    /// With `scheduled`: the named queue, when not *Download Later*.
    pub queue: Option<u32>,
    /// What a running download is busy with ("looking up the video"), when progress can't say.
    pub note: Option<String>,
    /// Connections transferring right now.
    pub connections: usize,
    /// Its own number of connections, when one was chosen for it.
    pub max_connections: Option<usize>,
    /// Seconds spent downloading, over every run (0 from a service that doesn't count them).
    pub active_secs: u64,
    /// How many byte ranges it is split into.
    pub parts: usize,
    pub torrent: Option<TorrentRow>,
    /// Its place in the queue (lowest starts first); `None` from a service that keeps no order.
    pub order: Option<u64>,
    /// Whether the finished file matched the checksum it was added with: `Some(None)` when it
    /// had none, `None` from a service that doesn't check checksums.
    pub checksum_ok: Option<Option<bool>>,
    /// Paused because a drive is too full; it carries on by itself when there is room, and
    /// `note` says which drive and how much.
    pub waiting_for_space: bool,
    /// It failed for a reason that may pass, and is started again by itself at this time (unix
    /// seconds); `note` says why and when.
    pub retry_at: Option<u64>,
    /// A finished archive's extraction, when there has been one.
    pub extracted: Option<reidm_core::extract::Extraction>,
    /// Its file is on its way to another folder, or didn't get there.
    pub moving: Option<reidm_core::Relocation>,
    /// The file that had its name already, while nobody has said what to do about it.
    pub there: Option<reidm_core::Existing>,
    /// What the program run after each download had against this one.
    pub program_said: Option<String>,
    /// It records something live.
    pub recording: bool,
    // Worked out once when the row arrives, not on every frame: the list is filtered, sorted and
    // counted by these, and with tens of thousands of rows the allocations add up.
    name: String,
    name_lower: String,
    url_lower: String,
    folder: String,
    category: Category,
}

/// The row as the service sends it.
#[derive(Deserialize)]
struct RowWire {
    id: u64,
    url: String,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    media: Option<Media>,
    path: PathBuf,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    downloaded: u64,
    status: Status,
    #[serde(default)]
    added: u64,
    #[serde(default)]
    last_try: Option<u64>,
    #[serde(default)]
    finished_at: Option<u64>,
    #[serde(default)]
    server_date: Option<u64>,
    #[serde(default)]
    resumable: bool,
    #[serde(default)]
    speed_limit: Option<u64>,
    #[serde(default)]
    scheduled: bool,
    #[serde(default)]
    queue: Option<u32>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    connections: usize,
    #[serde(default)]
    max_connections: Option<usize>,
    #[serde(default)]
    active_secs: u64,
    #[serde(default)]
    parts: usize,
    #[serde(default)]
    torrent: Option<TorrentRow>,
    #[serde(default)]
    order: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    checksum_ok: Option<Option<bool>>,
    #[serde(default)]
    waiting_for_space: bool,
    #[serde(default)]
    retry_at: Option<u64>,
    #[serde(default)]
    extracted: Option<reidm_core::extract::Extraction>,
    #[serde(default)]
    moving: Option<reidm_core::Relocation>,
    #[serde(default)]
    there: Option<reidm_core::Existing>,
    #[serde(default)]
    program_said: Option<String>,
    #[serde(default)]
    recording: bool,
}

/// A field that may be `null`: present (even as `null`) is `Some`, absent is `None`.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

impl From<RowWire> for Item {
    fn from(w: RowWire) -> Item {
        let name = w.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| w.path.to_string_lossy().into_owned());
        let ext = w.path.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
        Item {
            id: w.id,
            name_lower: name.to_lowercase(),
            url_lower: w.url.to_lowercase(),
            folder: match w.torrent.as_ref().and_then(|t| t.folder.as_deref()).or(w.path.parent()) {
                Some(f) => f.display().to_string(),
                None => String::new(),
            },
            category: Category::of(&ext),
            name,
            request: Request { url: w.url, referer: w.referer, media: w.media },
            path: w.path,
            size: w.size,
            downloaded: w.downloaded,
            status: w.status,
            added: w.added,
            last_try: w.last_try,
            finished_at: w.finished_at,
            server_date: w.server_date,
            resumable: w.resumable,
            speed_limit: w.speed_limit,
            scheduled: w.scheduled,
            queue: w.queue,
            note: w.note,
            connections: w.connections,
            max_connections: w.max_connections,
            active_secs: w.active_secs,
            parts: w.parts,
            torrent: w.torrent,
            order: w.order,
            checksum_ok: w.checksum_ok,
            waiting_for_space: w.waiting_for_space,
            retry_at: w.retry_at,
            extracted: w.extracted,
            moving: w.moving,
            there: w.there,
            program_said: w.program_said,
            recording: w.recording,
        }
    }
}

impl Item {
    /// How long a finished download took and how fast it went on average, while it was
    /// downloading (paused and queued time left out): "2 min 10 s · 4.1 MB/s".
    pub fn time_taken(&self) -> Option<String> {
        Some(format!("{} · {} on average", duration_human(self.taken_secs()?), rate_human(self.average_rate()?)))
    }

    /// Seconds a finished download took, when the service counted them.
    pub fn taken_secs(&self) -> Option<u64> {
        Some(self.active_secs).filter(|s| self.status == Status::Done && *s > 0)
    }

    /// A finished download's bytes per second over the time it took.
    pub fn average_rate(&self) -> Option<f64> {
        Some(self.size.unwrap_or(self.downloaded) as f64 / self.taken_secs()? as f64)
    }

    /// Bytes still to download: none once finished, and `None` while the size isn't known.
    pub fn left(&self) -> Option<u64> {
        if self.status == Status::Done {
            return Some(0);
        }
        self.size.map(|s| s.saturating_sub(self.downloaded))
    }

    /// Uploaded divided by size: how much of its own size a torrent has shared.
    pub fn ratio(&self) -> Option<f64> {
        let t = self.torrent.as_ref()?;
        let size = self.size.filter(|s| *s > 0)?;
        Some(t.uploaded as f64 / size as f64)
    }

    /// A finished torrent that is sharing.
    pub fn seeding(&self) -> bool {
        self.status == Status::Done && self.torrent.as_ref().is_some_and(|t| t.seeding)
    }

    pub fn file_name(&self) -> &str {
        &self.name
    }

    /// The file name in lower case, for searching and sorting.
    pub fn name_lower(&self) -> &str {
        &self.name_lower
    }

    pub fn url_lower(&self) -> &str {
        &self.url_lower
    }

    /// The folder its file is in; for a torrent, the one its files are in.
    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// Whether it is a film or music that can be played before it is finished: a file from a web
    /// server. What yt-dlp or a torrent puts together is only whole at the end.
    pub fn can_play(&self) -> bool {
        self.status != Status::Done
            && self.torrent.is_none()
            && self.request.media.is_none()
            && self.request.url.starts_with("http")
            && matches!(reidm_core::Category::of(self.file_name()), reidm_core::Category::Video | reidm_core::Category::Music)
    }

    /// What there is of it on the disk: the file, or the folder of a torrent with several.
    pub fn on_disk(&self) -> &std::path::Path {
        if let Some(reidm_core::extract::Extraction::Done { folder, trashed: true, .. }) = &self.extracted {
            return folder;
        }
        match &self.torrent {
            Some(TorrentRow { folder: Some(f), files, .. }) if *files > 1 => f,
            _ => &self.path,
        }
    }

    /// The status column's words and its tooltip: what a download is doing, said plainly where
    /// the status alone would mislead (paused for space isn't paused by the user; a checksum
    /// mismatch isn't a network error).
    pub fn state_text(&self) -> (String, String) {
        let note = self.note.clone().unwrap_or_default();
        match &self.moving {
            Some(reidm_core::Relocation::Running { to, percent }) => return (trf("Moving ({percent}%)", &[("percent", &percent.to_string())]), to.display().to_string()),
            Some(reidm_core::Relocation::Failed { error }) if self.status == Status::Done => return (tr("Not moved").into(), error.clone()),
            _ => {}
        }
        match &self.status {
            Status::Paused if self.waiting_for_space => (tr("Waiting for disk space").into(), note),
            Status::Paused if self.retry_at.is_some() => (tr("Trying again later").into(), note),
            Status::Failed(e) if e.starts_with("checksum mismatch") => (tr("Checksum mismatch").into(), e.clone()),
            Status::Running if !note.is_empty() => {
                let mut c = note.chars();
                (c.next().map(|f| format!("{}{}…", f.to_uppercase(), c.as_str())).unwrap_or_default(), String::new())
            }
            Status::Failed(e) => (self.status.label().to_string(), e.clone()),
            Status::Done if self.program_said.is_some() => (tr("Problem reported").into(), self.program_said.clone().unwrap_or_default()),
            s => (s.label().to_string(), String::new()),
        }
    }

    /// Its file is being copied to another folder.
    pub fn is_moving(&self) -> bool {
        matches!(self.moving, Some(reidm_core::Relocation::Running { .. }))
    }

    /// Pause has something to stop: it runs, waits its turn, or would start by itself later.
    pub fn can_pause(&self) -> bool {
        self.status.is_active() || self.waiting_for_space || self.retry_at.is_some()
    }

    /// *Pause* throws away what there is: a part of a video, which ffmpeg can only begin again.
    pub fn pause_begins_again(&self) -> bool {
        self.status == Status::Running && self.request.media.as_ref().is_some_and(|m| m.part.is_some()) && !self.recording
    }

    /// It failed because its address no longer works, and a fresh one is all it needs: the
    /// service says so.
    pub fn address_expired(&self) -> bool {
        matches!(&self.status, Status::Failed(e) if e.contains("Refresh download address"))
    }

    /// It stopped because the server names the file differently, though it is as long as before:
    /// the user may know that it is the same.
    pub fn may_be_the_same_file(&self) -> bool {
        matches!(&self.status, Status::Failed(e) if e.contains("Same file: check and carry on"))
    }

    /// 0.0..=1.0, or `None` when the server never told us a size.
    pub fn fraction(&self) -> Option<f32> {
        match (self.size, &self.status) {
            (Some(_), Status::Done) => Some(1.0),
            (Some(sz), _) if sz > 0 => Some((self.downloaded as f32 / sz as f32).clamp(0.0, 1.0)),
            _ => None,
        }
    }

    /// The category this file belongs to, from its extension.
    pub fn category(&self) -> Category {
        self.category
    }
}

/// A download with every field, for the Properties window: its segment map and a torrent's
/// files, which list rows leave out.
pub type Detail = reidm_core::Item;

/// Downloads are grouped into a fixed set of categories, using the same
/// extension vocabulary the browser extension sends in its type-4 settings message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    All,
    Video,
    Music,
    Images,
    Documents,
    Compressed,
    Programs,
    Other,
    /// One of the user's, by its place among them: see [`Types`].
    Own(usize),
}

pub const CATEGORIES: [Category; 8] = [
    Category::All,
    Category::Video,
    Category::Music,
    Category::Images,
    Category::Documents,
    Category::Compressed,
    Category::Programs,
    Category::Other,
];

impl Category {
    /// By extension, as the download service files it (`reidm_core::Category`).
    pub fn of(ext: &str) -> Category {
        use reidm_core::Category as C;
        match C::of(&format!("x.{ext}")) {
            C::Video => Category::Video,
            C::Music => Category::Music,
            C::Images => Category::Images,
            C::Documents => Category::Documents,
            C::Compressed => Category::Compressed,
            C::Programs => Category::Programs,
            C::General => Category::Other,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Category::All => tr("All Downloads"),
            Category::Video => tr("Video"),
            Category::Music => tr("Music"),
            Category::Images => tr("Images"),
            Category::Documents => tr("Documents"),
            Category::Compressed => tr("Compressed"),
            Category::Programs => tr("Programs"),
            Category::Other => tr("Other"),
            // Drawn under its own name, which [`Types`] knows.
            Category::Own(_) => "",
        }
    }
}

/// Which types of files the user has put where: their own categories, and further types for reIDM's.
#[derive(Debug, Default, PartialEq)]
pub struct Types {
    own: Vec<OwnCategory>,
    further: std::collections::BTreeMap<String, Vec<String>>,
    by_ext: std::collections::HashMap<String, Category>,
}

impl Types {
    pub fn new(own: Vec<OwnCategory>, further: std::collections::BTreeMap<String, Vec<String>>) -> Types {
        let mut by_ext = std::collections::HashMap::new();
        for (c, types) in &further {
            if let Some(c) = CATEGORIES.into_iter().find(|k| format!("{k:?}") == *c) {
                by_ext.extend(types.iter().map(|t| (t.clone(), c)));
            }
        }
        for (i, c) in own.iter().enumerate() {
            by_ext.extend(c.extensions.iter().map(|t| (t.clone(), Category::Own(i))));
        }
        Types { own, further, by_ext }
    }

    /// Whether these are what `s` says; a service that says nothing has none.
    pub fn are_of(&self, s: &Settings) -> bool {
        self.own.as_slice() == s.categories.as_deref().unwrap_or_default() && s.category_types.as_ref().map_or(self.further.is_empty(), |t| *t == self.further)
    }

    /// The names of the user's own.
    pub fn own(&self) -> impl Iterator<Item = &str> {
        self.own.iter().map(|c| c.name.as_str())
    }

    /// What a download is filed under.
    pub fn category(&self, it: &Item) -> Category {
        if self.by_ext.is_empty() {
            return it.category();
        }
        it.name_lower().rsplit_once('.').and_then(|(_, e)| self.by_ext.get(e)).copied().unwrap_or(it.category())
    }
}

/// What the category tree selects: a file-type category, or one of the status nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Category(Category),
    Unfinished,
    Finished,
    /// The scheduled queue: everything added with *Download Later*.
    Queue,
    /// A named queue, by number.
    Named(u32),
}

impl View {
    /// `category`: what `it` is filed under.
    pub fn matches(&self, it: &Item, category: Category) -> bool {
        match self {
            View::Category(c) => *c == Category::All || *c == category,
            View::Unfinished => it.status != Status::Done,
            View::Finished => it.status == Status::Done,
            View::Queue => it.scheduled && it.queue.is_none() && it.status != Status::Done,
            View::Named(q) => it.scheduled && it.queue == Some(*q) && it.status != Status::Done,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            View::Category(c) => c.label(),
            View::Unfinished => tr("Unfinished"),
            View::Finished => tr("Finished"),
            View::Queue => tr("Download Later"),
            View::Named(_) => tr("Queue"),
        }
    }
}

/// The daemon's schedule (`/api/settings`), mirrored.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Schedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub stop: Option<String>,
    /// Monday = 0 … Sunday = 6; empty means every day.
    #[serde(default)]
    pub days: Vec<u8>,
}

/// The daemon's settings, mirrored.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Settings {
    #[serde(default)]
    pub default_dir: String,
    #[serde(default)]
    pub connections: usize,
    #[serde(default)]
    pub max_concurrent: usize,
    #[serde(default)]
    pub speed_limit: u64,
    #[serde(default)]
    pub limit_enabled: bool,
    #[serde(default)]
    pub schedule: Schedule,
    /// Named queues besides *Download Later*.
    #[serde(default)]
    pub queues: Vec<reidm_core::QueueDef>,
    /// RSS feeds being watched.
    #[serde(default)]
    pub feeds: Vec<reidm_core::feeds::FeedDef>,
    #[serde(default)]
    pub folders: Folders,
    #[serde(default)]
    pub seed_ratio: f64,
    #[serde(default)]
    pub upload_limit: u64,
    #[serde(default)]
    pub torrent_port: u16,
    #[serde(default)]
    pub torrent_dht: bool,
    // What 0.8's service adds. An older one leaves them out, and the window then hides the
    // options they hold instead of showing values it can't save.
    #[serde(default)]
    pub performance: Option<Performance>,
    #[serde(default)]
    pub write_buffer_kib: Option<u32>,
    #[serde(default)]
    pub retries: Option<u32>,
    #[serde(default)]
    pub retry_wait_secs: Option<u32>,
    #[serde(default)]
    pub idle_timeout_secs: Option<u32>,
    #[serde(default)]
    pub connect_timeout_secs: Option<u32>,
    #[serde(default)]
    pub proxy: Option<Proxy>,
    #[serde(default)]
    pub keep_awake: Option<bool>,
    #[serde(default)]
    pub keep_awake_seeding: Option<bool>,
    #[serde(default)]
    pub min_free_space_mib: Option<u64>,
    #[serde(default)]
    pub user_agent: Option<String>,
    /// Folders and queues by site and name; `None` from a service that knows none (before 0.31).
    #[serde(default)]
    pub rules: Option<Vec<reidm_core::rules::Rule>>,
    /// The user's own categories, and further types for reIDM's by name; `None` from a service that knows
    /// none (before 0.34).
    #[serde(default)]
    pub categories: Option<Vec<OwnCategory>>,
    #[serde(default)]
    pub category_types: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// The sites a user name and password are saved for; `None` from a service that saves none.
    #[serde(default)]
    pub sign_ins: Option<Vec<SignIn>>,
    #[serde(default)]
    pub retry_failed: Option<bool>,
    #[serde(default)]
    pub continue_at_start: Option<bool>,
    /// Take downloads from other download managers' browser extensions; `None` from a service
    /// that can't.
    #[serde(default)]
    pub other_extensions: Option<bool>,
    /// aria2 RPC and Click'n'Load; `None` from a service that can't.
    #[serde(default)]
    pub aria2_rpc: Option<bool>,
    #[serde(default)]
    pub aria2_port: Option<u16>,
    #[serde(default)]
    pub aria2_secret: Option<String>,
    #[serde(default)]
    pub aria2_web_pages: Option<bool>,
    #[serde(default)]
    pub click_n_load: Option<bool>,
    /// Subtitles and SponsorBlock for videos; `None` from a service that can't.
    #[serde(default)]
    pub video_subtitles: Option<String>,
    #[serde(default)]
    pub video_auto_subtitles: Option<bool>,
    #[serde(default)]
    pub video_embed_subtitles: Option<bool>,
    #[serde(default)]
    pub video_sponsorblock: Option<bool>,
    #[serde(default)]
    pub video_cookie_file: Option<String>,
    #[serde(default)]
    pub extract_archives: Option<bool>,
    /// Remote control from the local network; `None` from a service that can't.
    #[serde(default)]
    pub remote_access: Option<bool>,
    #[serde(default)]
    pub remote_port: Option<u16>,
    #[serde(default)]
    pub remote_password_set: Option<bool>,
    /// Which sites the browser's cookies may be used for; `None` from a service that can't.
    #[serde(default)]
    pub browser_cookies: Option<reidm_core::CookiePolicy>,
    #[serde(default)]
    pub pause_when_metered: Option<bool>,
    #[serde(default)]
    pub data_quota_mib: Option<u64>,
    #[serde(default)]
    pub data_quota_per: Option<reidm_core::QuotaPer>,
    /// The folder watched for `.torrent` files, empty for none; `None` from a service that
    /// can't watch one (before 0.25).
    #[serde(default)]
    pub torrent_watch_dir: Option<String>,
    #[serde(default)]
    pub torrent_leave_out: Option<Vec<String>>,
    #[serde(default)]
    pub keep_server_date: Option<bool>,
    #[serde(default)]
    pub mark_downloads: Option<bool>,
    #[serde(default)]
    pub keep_statistics: Option<bool>,
    #[serde(default)]
    pub forget_finished_after_days: Option<u32>,
    /// What each preset sets (the service's table), by preset name.
    #[serde(default)]
    pub profiles: std::collections::BTreeMap<String, Profile>,
    /// Everything else the service said, by name: see [`crate::options::MORE`].
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

impl Settings {
    /// How videos are named, as set in Options; empty for the usual.
    pub fn video_name(&self) -> String {
        self.rest.get("video_name").and_then(|v| v.as_str()).unwrap_or_default().to_string()
    }
}

/// The knobs one performance preset sets, as `GET /api/settings` lists them.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
pub struct Profile {
    #[serde(default)]
    pub connections: usize,
    #[serde(default)]
    pub max_concurrent: usize,
    #[serde(default)]
    pub write_buffer_kib: u32,
}

/// How hard reIDM works: a preset for connections, downloads at once and write buffers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Performance {
    Light,
    #[default]
    Balanced,
    Maximum,
    /// The knobs differ from every preset. Anything this window doesn't know reads as this too,
    /// rather than failing to load the settings at all.
    #[serde(other)]
    Custom,
}

/// The proxy, as the service reports it. The password is never sent back, only whether one is
/// set.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Proxy {
    #[serde(default)]
    pub mode: ProxyMode,
    #[serde(default)]
    pub kind: Option<ProxyKind>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password_set: bool,
    #[serde(default)]
    pub bypass: Vec<String>,
    #[serde(default)]
    pub only: Option<Vec<String>>,
    #[serde(default)]
    pub remote_dns: Option<bool>,
    #[serde(default)]
    pub torrents: Option<bool>,
    #[serde(default)]
    pub videos: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    None,
    Manual,
    /// Last, so that a mode this window doesn't know reads as the default.
    #[default]
    #[serde(other)]
    System,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    Https,
    Socks5,
    #[default]
    #[serde(other)]
    Http,
}

/// Where each type of file goes, as the service reports it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Folders {
    #[serde(default)]
    pub sort: bool,
    /// Category name -> the folder in effect.
    #[serde(default)]
    pub dirs: std::collections::BTreeMap<String, String>,
    /// The categories whose folder the user chose.
    #[serde(default)]
    pub custom: Vec<String>,
    #[serde(default)]
    pub temp_dir: String,
    #[serde(default)]
    pub temp_custom: bool,
}

/// How much room a folder's disk has, as `/api/status` reports it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct FreeSpace {
    #[serde(default)]
    pub path: String,
    /// `None` when the service couldn't read the drive.
    #[serde(default)]
    pub free: Option<u64>,
}

/// The status bar's free space: the download folder's disk (or the first reported), the
/// tooltip listing every folder, and whether it is getting low (under 1 GB).
pub fn free_space_line(free: &[FreeSpace], download_dir: Option<&str>) -> Option<(String, String, bool)> {
    let known: Vec<(&str, u64)> = free.iter().filter_map(|f| Some((f.path.as_str(), f.free?))).collect();
    let main = known.iter().find(|(p, _)| Some(*p) == download_dir).or_else(|| known.first())?;
    let tip = known.iter().map(|(p, n)| format!("{p}: {} free", size_human(*n))).collect::<Vec<_>>().join("\n");
    Some((crate::i18n::trf("{size} free", &[("size", &size_human(main.1))]), tip, main.1 < 1_000_000_000))
}

/// When reIDM's own browser extension last checked in.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ExtensionSeen {
    #[serde(default)]
    pub seconds_ago: u64,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub browser: String,
}

/// `1.4 GB`, `812 KB`, … (decimal units).
pub fn size_human(n: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Whether speeds are shown in bits per second; the window sets it from its preferences.
pub static RATE_IN_BITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `1.4 MB/s`, or `11.2 Mbit/s` with [`RATE_IN_BITS`].
pub fn rate_human(bps: f64) -> String {
    if !bps.is_finite() || bps <= 0.0 {
        return String::new();
    }
    if RATE_IN_BITS.load(std::sync::atomic::Ordering::Relaxed) {
        return bits_human(bps * 8.0);
    }
    format!("{}/s", size_human(bps as u64))
}

/// `11.2 Mbit/s`: bits per second in decimal units, as internet connections are sold.
pub fn bits_human(bits: f64) -> String {
    const U: [&str; 5] = ["bit/s", "kbit/s", "Mbit/s", "Gbit/s", "Tbit/s"];
    let (mut v, mut i) = (bits, 0);
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", v as u64, U[0])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Options for a site-grabber scan, mirroring the daemon's.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GrabOptions {
    pub depth: u32,
    pub types: Vec<String>,
    pub same_host_only: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub sizes: bool,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Found {
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub found_on: String,
    /// Of a whole folder: the folder it goes into, under the one files are saved to.
    #[serde(default)]
    pub folder: String,
}

/// How long ago a unix timestamp was, for the "Last Try" column.
///
/// Relative rather than a clock time: the standard library exposes no local timezone, and
/// "3 min ago" reads the same in every zone.
pub fn since_human(ts: u64, now: u64) -> String {
    if ts == 0 || ts > now {
        return String::new();
    }
    let ago = |template: &'static str, n: u64| crate::i18n::filled(template, &[("n", &n.to_string())]);
    match now - ts {
        s if s < 60 => tr("just now").into(),
        s if s < 3600 => ago(tr("{n} min ago"), s / 60),
        s if s < 86_400 => ago(tr("{n} h ago"), s / 3600),
        s if s < 86_400 * 7 => ago(tr("{n} d ago"), s / 86_400),
        s => ago(tr("{n} w ago"), s / (86_400 * 7)),
    }
}

/// A date for a column of the list: the time for today and yesterday, else the date alone.
pub fn date_short(ts: u64, now: u64) -> String {
    /// The minute and the language the texts are of, and the texts.
    type Texts = (u64, &'static str, std::collections::HashMap<u64, String>);
    thread_local!(static SAID: std::cell::RefCell<Texts> = Default::default());
    // Asked for every row at every frame, while Windows is asked for the time zone each time: kept for the
    // minute.
    SAID.with_borrow_mut(|(minute, language, texts)| {
        let is = (now / 60, tr("Yesterday {time}"));
        if (*minute, *language) != is {
            texts.clear();
            (*minute, *language) = is;
        }
        texts.entry(ts).or_insert_with(|| date_text(ts, now)).clone()
    })
}

fn date_text(ts: u64, now: u64) -> String {
    let (Some(at), Some(now)) = (local(ts), local(now)) else { return String::new() };
    let time = at.format("%H:%M").to_string();
    match (now.date_naive() - at.date_naive()).num_days() {
        0 => crate::i18n::trf("Today {time}", &[("time", &time)]),
        1 => crate::i18n::trf("Yesterday {time}", &[("time", &time)]),
        // The one way to write a date that means the same in every country.
        _ => at.format("%Y-%m-%d").to_string(),
    }
}

/// The date and the time, for a tooltip.
pub fn date_full(ts: u64) -> String {
    local(ts).map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
}

/// A unix timestamp on this computer's clock; 0 is how the service says it doesn't know.
fn local(ts: u64) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt(i64::try_from(ts).ok().filter(|t| *t > 0)?, 0).single()
}

/// Seconds since the unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A length of time as people say it: `45 s`, `2 min 10 s`, `1 h 05 min`, `2 d 3 h`.
pub fn duration_human(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min {} s", s / 60, s % 60),
        s if s < 86_400 => format!("{} h {:02} min", s / 3600, (s % 3600) / 60),
        s => format!("{} d {} h", s / 86_400, (s % 86_400) / 3600),
    }
}

/// `00:01:12`, or empty when unknown, counting down the remaining time.
pub fn eta_human(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return String::new();
    }
    let s = secs as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_in_bits_are_eight_times_the_bytes_in_decimal_units() {
        assert_eq!((bits_human(800.0), bits_human(12_500_000.0 * 8.0), bits_human(1.25e9 * 8.0)), ("800 bit/s".into(), "100.0 Mbit/s".into(), "10.0 Gbit/s".into()));
    }

    #[test]
    fn a_finished_download_says_how_long_it_took_and_how_fast() {
        let row = |v: serde_json::Value| -> Item {
            let mut base = serde_json::json!({ "id": 1, "url": "https://example.com/a.iso", "path": "/dl/a.iso", "status": { "state": "Done" }, "size": 300_000_000u64 });
            base.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(base).unwrap()
        };
        assert_eq!(row(serde_json::json!({ "active_secs": 130 })).time_taken().as_deref(), Some("2 min 10 s · 2.3 MB/s on average"));
        assert_eq!(row(serde_json::json!({})).time_taken(), None, "an older service doesn't count the time");
        assert_eq!(row(serde_json::json!({ "active_secs": 5, "status": { "state": "Running" } })).time_taken(), None, "only once finished");
        assert_eq!((duration_human(45), duration_human(3_900), duration_human(183_600)), ("45 s".into(), "1 h 05 min".into(), "2 d 3 h".into()));
    }

    #[test]
    fn a_torrent_of_several_files_is_its_folder() {
        let row = |files: usize| -> Item { serde_json::from_value(serde_json::json!({ "id": 1, "url": "magnet:?x", "path": "/dl/show/1.mkv", "status": { "state": "Done" }, "torrent": { "folder": "/dl/show", "files": files } })).unwrap() };
        assert_eq!(row(2).on_disk(), std::path::Path::new("/dl/show"));
        assert_eq!(row(1).on_disk(), std::path::Path::new("/dl/show/1.mkv"), "one file: its folder may hold others");
    }

    #[test]
    fn dates_are_short_for_today_and_the_same_everywhere_before() {
        use chrono::TimeZone;
        let at = |d, h, m| chrono::Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap().timestamp() as u64;
        let now = at(22, 0, 30);
        assert_eq!(date_short(at(22, 0, 5), now), "Today 00:05");
        assert_eq!(date_short(at(21, 23, 59), now), "Yesterday 23:59", "by the calendar, not by 24 hours");
        assert_eq!(date_short(at(20, 23, 59), now), "2026-12-20");
        assert_eq!(date_short(at(23, 9, 0), now), "2026-12-23", "a clock that was set back");
        assert_eq!((date_short(0, now), date_full(0)), (String::new(), String::new()), "never finished");
        assert_eq!(date_full(at(20, 23, 59)), "2026-12-20 23:59:00");
    }

    #[test]
    fn the_status_says_why_a_download_stopped() {
        let row = |v: serde_json::Value| -> Item {
            let mut base = serde_json::json!({ "id": 1, "url": "https://example.com/a.iso", "path": "/dl/a.iso", "status": { "state": "Paused" } });
            base.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(base).unwrap()
        };
        let waiting = row(serde_json::json!({ "waiting_for_space": true, "note": "not enough space on /dl: needs 2.0 GB more free space, 1.0 GB free" }));
        assert_eq!(waiting.state_text(), ("Waiting for disk space".to_string(), "not enough space on /dl: needs 2.0 GB more free space, 1.0 GB free".to_string()));
        assert_eq!(row(serde_json::json!({})).state_text().0, "Paused", "paused by the user");
        let again = row(serde_json::json!({ "retry_at": 1_800_000_000u64, "note": "the server is busy (HTTP 503); trying again at 03:20" }));
        assert_eq!(again.state_text(), ("Trying again later".to_string(), "the server is busy (HTTP 503); trying again at 03:20".to_string()));
        assert!(again.can_pause() && waiting.can_pause() && !row(serde_json::json!({})).can_pause(), "they would start by themselves");
        let bad = row(serde_json::json!({ "status": { "state": "Failed", "error": "checksum mismatch: expected 00, got 11" } }));
        assert_eq!(bad.state_text().0, "Checksum mismatch");
        let why = "the link has expired (HTTP 403): get a fresh link with Refresh download address; what is here so far is kept";
        let expired = row(serde_json::json!({ "status": { "state": "Failed", "error": why } }));
        assert_eq!(expired.state_text(), ("Error".to_string(), why.to_string()), "the reason on hovering");
        assert!(expired.address_expired() && !bad.address_expired() && !waiting.address_expired());
        assert_eq!(row(serde_json::json!({ "status": { "state": "Running" }, "note": "looking up the video" })).state_text().0, "Looking up the video…");
        let part = |state: &str| row(serde_json::json!({ "status": { "state": state }, "media": { "format": "18", "part": { "from": "0:05" } } }));
        assert!(part("Running").pause_begins_again() && !part("Queued").pause_begins_again() && !waiting.pause_begins_again());
        assert!(row(serde_json::json!({ "status": { "state": "Running" }, "recording": true })).recording && !part("Running").recording);
        let old = row(serde_json::json!({}));
        assert_eq!((old.order, old.checksum_ok, old.waiting_for_space), (None, None, false), "an older service's row");
        let new = row(serde_json::json!({ "order": 4294967296u64, "checksum_ok": null }));
        assert_eq!((new.order, new.checksum_ok), (Some(4_294_967_296), Some(None)), "present but null is not absent");
    }

    #[test]
    fn the_status_bar_shows_the_download_folder_s_disk() {
        let fs = [FreeSpace { path: "/tmp/parts".into(), free: Some(500_000_000) }, FreeSpace { path: "/home/me/Downloads".into(), free: Some(123_456_789_012) }, FreeSpace { path: "/mnt/gone".into(), free: None }];
        let (text, tip, low) = free_space_line(&fs, Some("/home/me/Downloads")).unwrap();
        assert_eq!(text, "123.5 GB free");
        assert_eq!(tip, "/tmp/parts: 500.0 MB free\n/home/me/Downloads: 123.5 GB free");
        assert!(!low);
        assert!(free_space_line(&fs, None).unwrap().2, "the first, and it is low");
        assert_eq!(free_space_line(&[], None), None);
        assert_eq!(free_space_line(&fs[2..], None), None, "a drive that couldn't be read says nothing");
    }
}
