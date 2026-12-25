//! Local web UI + JSON API (served on 127.0.0.1 only).
//!
//! A web page on the internet can reach localhost, so every request is checked:
//! the `Host` header must be our own address (blocks DNS rebinding), mutating calls need the
//! per-run token that is only embedded in the page we serve, and cross-origin `Origin`s are refused.

use crate::rows::{Answer, RowCache};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use reidm_core::checksum::Algo;
use reidm_core::{AddOptions, Category, Checksum, Manager, Media, Move, Performance, Proxy, Request, SettingsPatch, WhenDone};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The port the API is served on, unless `REIDM_UI_PORT` says otherwise. The override exists so
/// a second, throw-away service (a test, a measurement) can run beside the real one; the browser
/// extension always dials this one.
pub const DEFAULT_UI_PORT: u16 = 61002;
const PAGE: &str = include_str!("../assets/ui.html");

/// Request bodies are small except where a file or a long list rides along. Anything bigger is
/// refused before it is read, with a message saying so (see `explain_too_large`).
const SMALL_BODY: usize = 64 * 1024;
/// A `.torrent` file, base64 inside JSON: base64 makes the engine's largest torrent a third
/// bigger, plus room for the rest of the request (14.3 MiB for the 10 MiB cap).
const TORRENT_BODY: usize = reidm_core::torrent::MAX_TORRENT_FILE / 3 * 4 + 1024 * 1024;
/// A batch of URLs, or the extension's grabber with a cookie on every link.
const BATCH_BODY: usize = 8 * 1024 * 1024;
/// A whole list to import: a few hundred bytes a download, for lists of a hundred thousand.
const LIST_BODY: usize = 64 * 1024 * 1024;
/// The most downloads one batch or bulk request may name.
const MAX_BATCH: usize = 10_000;
/// How long an `/ext/add` answer is remembered for a repeat of the same `request_id`.
const REQUEST_ID_KEPT: Duration = Duration::from_secs(600);
/// The longest `request_id` accepted.
const MAX_REQUEST_ID: usize = 64;
/// How many answers are remembered at most: a caller sending endless new ids can't make the
/// service hold endless answers.
const MAX_REQUEST_IDS: usize = 4096;
/// After *exit when done*, how long the service answers `exiting: true` before it stops, so a
/// window polling its status (every few seconds at most) learns to close too.
const EXIT_GRACE: Duration = Duration::from_secs(6);

/// An `/ext/add` answer, shared by every request with the same `request_id`.
type Answer1 = Arc<tokio::sync::OnceCell<(StatusCode, serde_json::Value)>>;

pub fn ui_port() -> u16 {
    port_from_env("REIDM_UI_PORT", DEFAULT_UI_PORT)
}

pub fn port_from_env(var: &str, default: u16) -> u16 {
    std::env::var(var).ok().and_then(|v| v.trim().parse().ok()).filter(|p| *p != 0).unwrap_or(default)
}

#[derive(Clone)]
pub struct App {
    pub(crate) mgr: Manager,
    token: Arc<String>,
    /// The port this API is served on, which the `Host` header must name.
    pub(crate) port: u16,
    /// Random per run: part of every `ETag` and list cursor, so one from a previous run of the
    /// service is never mistaken for a current one.
    boot: u64,
    /// When reIDM's own extension last checked in, so the window can say whether browser
    /// capture is actually connected rather than guessing.
    ext: Arc<Mutex<Option<ExtSeen>>>,
    /// The list as rows, and what changed in it when (`GET /api/downloads/rows`).
    rows: Arc<Mutex<RowCache>>,
    /// Set to `true` to stop the service (`POST /api/shutdown`).
    pub(crate) shutdown: Arc<tokio::sync::watch::Sender<bool>>,
    /// The service is about to stop because everything is done (`exiting` in the status).
    exiting: Arc<AtomicBool>,
    exit_grace: Duration,
    /// Answers to `/ext/add` by `request_id`, so a repeat (the extension retrying after a
    /// timeout) gets the first answer instead of a second download.
    ext_answers: Arc<Mutex<HashMap<String, (Instant, Answer1)>>>,
    /// Links another download manager's extension sent, waiting for the user to pick from.
    offers: Arc<Mutex<crate::offers::Offers>>,
    /// Folders the extension was offered, by number (from 1). Kept in order while reIDM runs, so that a
    /// number means the same folder until it is used.
    offered_folders: Arc<Mutex<Vec<std::path::PathBuf>>>,
    /// When the desktop window last asked for the list: whether one is open.
    window_seen: Arc<Mutex<Option<Instant>>>,
    /// Counts the requests to bring the window up; a window that sees it go up comes forward.
    show: Arc<AtomicU64>,
    /// aria2 RPC and Click'n'Load, as the settings have them.
    listeners: Arc<crate::listeners::Listeners>,
    /// The addresses downloads are played at.
    pub(crate) plays: crate::play::Codes,
    /// Video look-ups a quality menu asks for, polls and picks from.
    lookups: crate::lookups::Lookups,
    /// The one-time code that lets a browser tab into the web view, and when it was made.
    ticket: Arc<Mutex<Option<(Instant, String)>>>,
}

/// How long `reidm ui`'s one-time code can be used: enough to copy the address by hand.
const TICKET_KEPT: Duration = Duration::from_secs(120);

impl App {
    pub fn new(mgr: Manager, port: u16, shutdown: Arc<tokio::sync::watch::Sender<bool>>) -> App {
        // Its own random value rather than part of the token: the boot id is sent in every
        // `ETag`, and nothing about the token should ever be.
        let boot = u64::from_str_radix(&random_token()[..16], 16).unwrap_or(0);
        let offers: Arc<Mutex<crate::offers::Offers>> = Arc::default();
        App {
            listeners: crate::listeners::Listeners::new(mgr.clone(), offers.clone()),
            mgr,
            token: Arc::new(random_token()),
            port,
            boot,
            ext: Default::default(),
            rows: Arc::new(Mutex::new(RowCache::new(boot))),
            shutdown,
            exiting: Arc::default(),
            exit_grace: EXIT_GRACE,
            ext_answers: Arc::default(),
            offers,
            offered_folders: Arc::default(),
            plays: Default::default(),
            lookups: Default::default(),
            ticket: Arc::default(),
            window_seen: Arc::default(),
            show: Arc::default(),
        }
    }

    /// The listeners the settings switch on: started from the service's start, and again after
    /// a change of their settings.
    pub fn listeners(&self) -> Arc<crate::listeners::Listeners> {
        self.listeners.clone()
    }

    /// Stop the service because everything is done: the status says `exiting` for a moment (a
    /// window then quits too), then it stops as `POST /api/shutdown` would.
    pub fn begin_exit(&self) {
        if self.exiting.swap(true, Ordering::SeqCst) {
            return;
        }
        let (stop, grace) = (self.shutdown.clone(), self.exit_grace);
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let _ = stop.send(true);
        });
    }
}

#[derive(Clone)]
struct ExtSeen {
    at: std::time::SystemTime,
    version: String,
    browser: String,
}

/// Run blocking engine work (file system, a full-list clone) off the async workers, which also
/// serve the browser extension and must not stall behind a slow disk.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

/// `n` (up to 64) random hex digits from the OS source: the aria2 secret, its session id.
pub(crate) fn random_hex(n: usize) -> String {
    random_token()[..n.min(64)].to_string()
}

pub(crate) fn random_token() -> String {
    let mut b = [0u8; 32];
    // std has no CSPRNG; read the OS source directly.
    #[cfg(unix)]
    let ok = {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_ok()
    };
    #[cfg(windows)]
    let ok = {
        #[link(name = "advapi32")]
        extern "system" {
            #[link_name = "SystemFunction036"]
            fn RtlGenRandom(buf: *mut u8, len: u32) -> u8;
        }
        unsafe { RtlGenRandom(b.as_mut_ptr(), b.len() as u32) != 0 }
    };
    #[cfg(not(any(unix, windows)))]
    let ok = false;

    if !ok {
        // The token is the only thing guarding the control API, so never fall back to a constant.
        // `RandomState` is itself OS-seeded; mixing in per-run values keeps two runs from sharing
        // a token if the OS source is unavailable.
        use std::hash::{BuildHasher, Hasher};
        tracing::warn!("no OS random source available; deriving the API token from process entropy");
        let mut x = std::collections::hash_map::RandomState::new().build_hasher().finish()
            ^ ((std::process::id() as u64) << 32)
            ^ std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
        for chunk in b.chunks_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let n = chunk.len();
            chunk.copy_from_slice(&x.to_le_bytes()[..n]);
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Our own address as the `Host` header names it, or `None` for any other: a page that rebinds
/// its own host name to 127.0.0.1 still sends that name.
pub(crate) fn our_host(h: &HeaderMap, port: u16) -> Option<&str> {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok())?;
    let (name, p) = host.rsplit_once(':')?;
    (p.parse::<u16>().ok()? == port && matches!(name, "127.0.0.1" | "localhost" | "[::1]")).then_some(host)
}

/// Compare a secret without stopping at the first difference, so how long a wrong guess takes
/// says nothing about how much of it was right.
pub(crate) fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y))) == 0
}

fn guard(app: &App, h: &HeaderMap, need_token: bool) -> Result<(), StatusCode> {
    let Some(host) = our_host(h, app.port) else { return Err(StatusCode::FORBIDDEN) };
    if let Some(o) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if o != format!("http://{host}") {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if need_token {
        let given = h.get("x-reidm-token").map(|v| v.as_bytes()).unwrap_or_default();
        if !same_secret(given, app.token.as_bytes()) {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
    Ok(())
}

/// Does `If-None-Match` name `tag`?
fn etag_matches(h: &HeaderMap, tag: &str) -> bool {
    h.get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.trim().trim_start_matches("W/") == tag)
}

fn with_etag(mut r: Response, tag: &str) -> Response {
    if let Ok(v) = tag.parse() {
        r.headers_mut().insert(header::ETAG, v);
    }
    // Revalidate every time: the list is live, and a 304 costs next to nothing.
    r.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-cache"));
    r
}

fn json_bytes(body: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, "application/json"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], body).into_response()
}

/// "No such download", as every per-download call says it.
fn not_found(id: u64) -> Response {
    (StatusCode::NOT_FOUND, format!("there is no download #{id} (it may have been removed)")).into_response()
}

async fn exists(mgr: &Manager, id: u64) -> bool {
    let mgr = mgr.clone();
    blocking(move || mgr.get(id).is_some()).await
}

/// The web view, which holds nothing secret: any program of any user of this computer can ask
/// for it. The tab gets the token with a one-time code instead (`page_token`).
async fn index(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, false) {
        return c.into_response();
    }
    let mut r = Html(PAGE).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    r.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    r.headers_mut().insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    r.headers_mut().insert("content-security-policy", "default-src 'self' 'unsafe-inline'; frame-ancestors 'none'".parse().unwrap());
    r
}

/// A one-time code for the web view, which `reidm ui` puts in the address it opens. Not the token
/// itself: other users of the computer can read a program's command line.
async fn page_ticket(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let code = random_hex(32);
    *app.ticket.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), code.clone()));
    Json(serde_json::json!({ "ticket": code })).into_response()
}

#[derive(Deserialize)]
struct Ticket {
    ticket: String,
}

/// The token, for the first to show the code `page_ticket` made. A wrong one leaves the code
/// usable, so nobody can spoil it by guessing.
async fn page_token(State(app): State<App>, h: HeaderMap, Json(b): Json<Ticket>) -> Response {
    if let Err(c) = guard(&app, &h, false) {
        return c.into_response();
    }
    let mut kept = app.ticket.lock().unwrap_or_else(|p| p.into_inner());
    if !kept.as_ref().is_some_and(|(at, code)| at.elapsed() < TICKET_KEPT && same_secret(b.ticket.as_bytes(), code.as_bytes())) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    *kept = None;
    let mut r = Json(serde_json::json!({ "token": *app.token })).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    r
}

/// Every download with every field. Answers `304 Not Modified` to an `If-None-Match` naming the
/// list as it still is, so a client that polls costs nothing while nothing changes.
async fn list(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    // The revision first, the list after: the list is then never older than its tag.
    let mgr = app.mgr.clone();
    let rev = blocking(move || mgr.revision()).await;
    let tag = format!("\"{:x}-r{rev:x}\"", app.boot);
    if etag_matches(&h, &tag) {
        return with_etag(StatusCode::NOT_MODIFIED.into_response(), &tag);
    }
    let mgr = app.mgr.clone();
    let body = blocking(move || {
        let mut items = mgr.list();
        for i in &mut items {
            i.request.hide_secrets(); // never expose session cookies to the page
        }
        serde_json::to_vec(&items).unwrap_or_default()
    })
    .await;
    with_etag(json_bytes(body), &tag)
}

#[derive(Deserialize)]
struct RowsQuery {
    #[serde(default)]
    since: Option<String>,
}

/// The list as the window shows it: small rows, and after the first request only the rows that
/// changed (see `rows.rs`). The cursor comes back as `cursor` and as the `ETag`; send it as
/// `?since=` or `If-None-Match`.
async fn rows(State(app): State<App>, h: HeaderMap, Query(q): Query<RowsQuery>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    // The desktop window says so; the command line and scripts don't.
    if h.contains_key("x-reidm-window") {
        *app.window_seen.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }
    let since = q.since.or_else(|| h.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(str::to_string));
    let (mgr, cache) = (app.mgr.clone(), app.rows.clone());
    let (cursor, answer) = blocking(move || {
        // The revision first: what changed is then looked up as of then or later, never earlier.
        let rev = mgr.revision();
        let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
        if !c.is_current(rev) {
            match c.revision().and_then(|was| mgr.changed_since(was)) {
                Some(ids) => c.update(rev, &mgr.get_many(&ids)),
                None => c.refresh(rev, &mgr.list()),
            }
        }
        (c.cursor(), c.answer(since.as_deref()))
    })
    .await;
    let tag = format!("\"{cursor}\"");
    match answer {
        Answer::NotModified => with_etag(StatusCode::NOT_MODIFIED.into_response(), &tag),
        Answer::Body(b) => with_etag(json_bytes(b), &tag),
    }
}

/// One download with every field, for the Properties window: its segment map and a torrent's
/// files, which the rows leave out.
async fn get_one(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.get(id)).await {
        Some(mut it) => {
            it.request.hide_secrets(); // never expose session cookies to the page
            Json(it).into_response()
        }
        None => not_found(id),
    }
}

#[derive(Deserialize)]
struct AddBody {
    url: String,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    user_agent: Option<String>,
    #[serde(default)]
    dir: Option<String>,
    /// *Download Later*: list it in the scheduled queue without starting it.
    #[serde(default)]
    later: bool,
    /// Into this queue, waiting for it (1 is *Download Later*).
    #[serde(default)]
    queue: Option<u32>,
    #[serde(default)]
    media: Option<AskMedia>,
    /// A torrent: `url` is a magnet link or a `.torrent` address — or empty, with the
    /// `.torrent` file itself in `data`.
    #[serde(default)]
    torrent: Option<TorrentBody>,
    /// The checksum the finished file should have.
    #[serde(default)]
    checksum: Option<Checksum>,
    /// Other addresses of the same file, for when `url` gives up.
    #[serde(default)]
    mirrors: Vec<String>,
    /// When a file of its name is there already: `number`, `ask`, `replace` or `skip`.
    #[serde(default)]
    if_exists: Option<reidm_core::IfExists>,
    /// Any other headers to ask with, for the address's own host only.
    #[serde(default)]
    headers: Vec<reidm_core::headers::Header>,
}

/// `media` in a request to add links: how to fetch the video at an address through yt-dlp, or whether
/// it is one at all.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
enum AskMedia {
    /// `false`: save what the address itself answers with, a video's page or not. `true`: it is a
    /// video, whatever it looks like, in the quality set in Options.
    Is(bool),
    /// A quality by its name: see [`reidm_core::pages::media_for`].
    Quality(String),
    So(Box<AskSo>),
}

/// More than the quality: the fields of [`Media`], with the format named by a `quality`, or left out for
/// the one set in Options.
#[derive(Deserialize, Clone)]
struct AskSo {
    #[serde(default)]
    quality: Option<String>,
    #[serde(flatten)]
    media: Media,
}

impl AskSo {
    fn media(self, mgr: &Manager) -> anyhow::Result<Media> {
        let mut m = self.media;
        let by_name = match self.quality.as_deref() {
            Some(q) => reidm_core::pages::media_for(q, &mgr.settings())?,
            None if m.format.is_empty() => reidm_core::pages::default_media(&mgr.settings()),
            None => return Ok(m),
        };
        m.format = by_name.format;
        m.audio = m.audio.or(by_name.audio);
        m.container = m.container.or(by_name.container);
        m.picture_only |= by_name.picture_only;
        Ok(m)
    }
}

impl AskMedia {
    /// What yt-dlp is asked for; `None` when the address is not to be taken for a video.
    fn media(self, mgr: &Manager) -> anyhow::Result<Option<Media>> {
        Ok(match self {
            AskMedia::Is(false) => None,
            AskMedia::Is(true) => Some(reidm_core::pages::default_media(&mgr.settings())),
            AskMedia::Quality(q) => Some(reidm_core::pages::media_for(&q, &mgr.settings())?),
            AskMedia::So(m) => Some(m.media(mgr)?),
        })
    }
}

/// `req`, as somebody pasted or picked it, with what they said of its video. Without a word on it, a
/// video's page or a stream is fetched as the video.
fn with_video(mgr: &Manager, req: Request, asked: Option<AskMedia>) -> anyhow::Result<Request> {
    Ok(match asked {
        None => mgr.pasted(req),
        Some(a) => Request { media: a.media(mgr)?, ..req },
    })
}

#[derive(Deserialize)]
struct TorrentBody {
    /// The files to download, by index; all when missing.
    #[serde(default)]
    files: Option<Vec<usize>>,
    /// A `.torrent` file, base64.
    #[serde(default)]
    data: Option<String>,
    /// Peers to try before any others, `ip:port` or `host:port`.
    #[serde(default)]
    peers: Vec<String>,
}

fn decode_torrent(data: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| format!("the .torrent file is not base64: {e}"))
}

async fn add(State(app): State<App>, h: HeaderMap, Json(b): Json<AddBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let (mgr, opts) = (app.mgr.clone(), AddOptions { later: b.later, queue: b.queue, if_exists: b.if_exists, ..Default::default() });
    if let Some(q) = opts.queue.filter(|q| *q != reidm_core::DEFAULT_QUEUE) {
        if !app.mgr.settings().queues.iter().any(|d| d.id == q) {
            return (StatusCode::BAD_REQUEST, format!("there is no queue {q}")).into_response();
        }
    }
    let dir = b.dir.filter(|d| !d.trim().is_empty()).map(std::path::PathBuf::from);
    // A .torrent file sent whole.
    if let Some(data) = b.torrent.as_ref().and_then(|t| t.data.as_deref()) {
        let bytes = match decode_torrent(data) {
            Ok(b) => b,
            Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
        };
        let files = b.torrent.as_ref().and_then(|t| t.files.clone());
        let peers = b.torrent.as_ref().map(|t| t.peers.clone()).unwrap_or_default();
        return match blocking(move || mgr.add_torrent_file(&bytes, files, peers, dir, opts)).await {
            Ok(o) => Json(serde_json::json!({ "id": o.id, "outcome": o.outcome })).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        };
    }
    let req = Request {
        url: b.url.trim().into(),
        referer: b.referer,
        filename: b.filename.filter(|f| !f.trim().is_empty()),
        cookie: b.cookie,
        user_agent: b.user_agent,
        agent_of_browser: false,
        dir,
        media: None,
        torrent: b.torrent.as_ref().map(|t| reidm_core::TorrentRequest { files: t.files.clone(), peers: t.peers.clone(), ..Default::default() }),
        checksum: b.checksum,
        authorization: None,
        site_cookies: Vec::new(),
        origin: None,
        mirrors: b.mirrors,
        headers: b.headers,
    };
    let req = match with_video(&app.mgr, req, b.media) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    match blocking(move || mgr.add_with(req, opts)).await {
        Ok(o) => Json(serde_json::json!({ "id": o.id, "outcome": o.outcome })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn act(State(app): State<App>, h: HeaderMap, Path((id, what)): Path<(u64, String)>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !ACTIONS.contains(&what.as_str()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    match act_on(&app.mgr, id, &what).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// What `POST /api/downloads/{id}/{what}` and the bulk call can do to a download.
const ACTIONS: [&str; 14] = ["pause", "resume", "keep", "open", "folder", "restart", "same-file", "seed", "stop-seeding", "schedule", "unschedule", "refresh-capture", "extract", "stop-moving"];

/// Do one of `ACTIONS` (or `remove`/`purge`, for the bulk call) to a download that exists.
async fn act_on(mgr: &Manager, id: u64, what: &str) -> Result<(), String> {
    let m = mgr.clone();
    let r = match what {
        "pause" => blocking(move || {
            m.pause(id);
            Ok(())
        }).await,
        "resume" => blocking(move || m.resume(id)).await,
        // End a live recording and keep it as the finished download.
        "keep" => blocking(move || m.stop_and_keep(id)).await,
        "open" | "folder" => {
            let reveal = what == "folder";
            blocking(move || {
                if let Some(it) = m.get(id) {
                    // An archive that went to the Trash once it was extracted: what came out of it.
                    if let Some(reidm_core::extract::Extraction::Done { folder, trashed: true, .. }) = &it.extracted {
                        crate::launch::open_path(folder, false);
                        return Ok(());
                    }
                    // Said here: the system's own words for it, if any, would come from another program.
                    if !reveal && it.status == reidm_core::Status::Done && !it.path.exists() {
                        anyhow::bail!("{} isn't there any more: it was moved, renamed or deleted. Restart downloads it again", it.path.display());
                    }
                    // A torrent's files are in a folder of their own: that folder is what
                    // "open folder" means, and what "open" means for more than one file.
                    let folder = it.torrent.as_ref().and_then(|t| t.folder.clone().filter(|_| reveal || t.files.len() > 1));
                    match folder {
                        Some(f) => crate::launch::open_path(&f, false),
                        None => crate::launch::open_path(&it.path, reveal),
                    }
                }
                Ok(())
            })
            .await
        }
        "restart" => m.restart(id).await,
        "same-file" => m.same_file_after_all(id).await,
        "seed" | "stop-seeding" => m.set_seeding(id, what == "seed").await,
        "schedule" | "unschedule" => {
            let on = what == "schedule";
            blocking(move || m.set_scheduled(id, on)).await
        }
        // `purge` sends its files to the Trash; `purge-for-good` deletes them.
        "remove" | "purge" | "purge-for-good" => {
            let how = match what {
                "purge" => reidm_core::Delete::Trash,
                "purge-for-good" => reidm_core::Delete::ForGood,
                _ => reidm_core::Delete::Keep,
            };
            blocking(move || {
                m.remove_with(id, how);
                Ok(())
            }).await
        }
        // Take the next link the browser hands over as this download's new address.
        "refresh-capture" => blocking(move || m.arm_refresh(id)).await,
        // Extract a finished archive beside it, in the background.
        "extract" => m.extract(id),
        // Its file stays where it is.
        "stop-moving" => blocking(move || {
            m.stop_moving(id);
            Ok(())
        }).await,
        other => return Err(format!("unknown action {other:?}")),
    };
    r.map_err(|e| format!("{e:#}"))
}

#[derive(Deserialize)]
struct MoveBody {
    /// `top`, `up`, `down` or `bottom`; `before` or `after` the download `target`.
    to: String,
    #[serde(default)]
    target: Option<u64>,
}

/// Where to, in the queue.
#[derive(Clone, Copy)]
enum Place {
    To(Move),
    Beside(u64, bool),
}

fn parse_move(to: &str, target: Option<u64>) -> Result<Place, String> {
    match (to, target) {
        ("before" | "after", Some(t)) => Ok(Place::Beside(t, to == "after")),
        ("before" | "after", None) => Err(format!("move {to} which one? Give its number as \"target\"")),
        _ => Move::from_name(to).map(Place::To).ok_or_else(|| format!("cannot move a download {to:?}: use top, up, down, bottom, before or after")),
    }
}

fn move_to(mgr: &Manager, ids: &[u64], to: Place) -> anyhow::Result<()> {
    match to {
        Place::To(m) => mgr.move_in_queue(ids, m),
        Place::Beside(target, after) => mgr.move_beside(ids, target, after),
    }
}

/// Move a download in the queue.
async fn move_one(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<MoveBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let to = match parse_move(&b.to, b.target) {
        Ok(t) => t,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let mgr = app.mgr.clone();
    match blocking(move || move_to(&mgr, &[id], to)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct VerifyBody {
    /// `md5`, `sha1`, `sha256` (when left out) or `sha512`.
    #[serde(default)]
    algo: Option<String>,
}

/// A finished download's checksum, worked out now: Properties' *Integrity* row.
async fn verify(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<VerifyBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let name = b.algo.unwrap_or_else(|| "sha256".into());
    let Some(algo) = Algo::from_name(&name) else {
        return (StatusCode::BAD_REQUEST, format!("{name:?} is not a checksum reIDM knows: use md5, sha1, sha256 or sha512")).into_response();
    };
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    match app.mgr.checksum_of(id, algo).await {
        Ok(value) => Json(serde_json::json!({ "algo": algo, "value": value })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct BulkBody {
    ids: Vec<u64>,
    action: String,
    /// For `move`: where to.
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    target: Option<u64>,
    /// For `relocate`: the folder, as a full path.
    #[serde(default)]
    dir: Option<std::path::PathBuf>,
}

/// One action on many downloads, in one request: *Delete completed*, *Start all*, a selection of
/// thousands. Answers per download, like the batch add.
async fn bulk(State(app): State<App>, h: HeaderMap, Json(b): Json<BulkBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let action = b.action.as_str();
    if !(ACTIONS.contains(&action) || matches!(action, "remove" | "purge" | "purge-for-good" | "move" | "relocate")) || matches!(action, "open" | "folder" | "refresh-capture") {
        return (StatusCode::BAD_REQUEST, format!("unknown bulk action {action:?}: use pause, resume, restart, remove, purge, purge-for-good, schedule, unschedule, seed, stop-seeding, extract, move, relocate or stop-moving")).into_response();
    }
    if b.ids.len() > MAX_BATCH {
        return (StatusCode::BAD_REQUEST, format!("{} downloads is more than one request may name ({MAX_BATCH}); send them in parts", b.ids.len())).into_response();
    }
    let mgr = app.mgr.clone();
    let ids = b.ids.clone();
    let known: std::collections::HashSet<u64> = blocking(move || mgr.get_many(&ids).into_iter().filter(|(_, it)| it.is_some()).map(|(id, _)| id).collect()).await;
    if action == "move" {
        // One move of the whole selection, so a block keeps its order.
        let to = match parse_move(b.to.as_deref().unwrap_or(""), b.target) {
            Ok(t) => t,
            Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
        };
        let present: Vec<u64> = b.ids.iter().copied().filter(|id| known.contains(id)).collect();
        let mgr = app.mgr.clone();
        let moved = blocking(move || move_to(&mgr, &present, to)).await.map_err(|e| format!("{e:#}"));
        let results: Vec<serde_json::Value> = b
            .ids
            .iter()
            .map(|id| match (&moved, known.contains(id)) {
                (_, false) => serde_json::json!({ "id": id, "error": format!("there is no download #{id}") }),
                (Ok(()), true) => serde_json::json!({ "id": id }),
                (Err(e), true) => serde_json::json!({ "id": id, "error": e }),
            })
            .collect();
        let ok = results.iter().filter(|r| r.get("error").is_none()).count();
        return Json(serde_json::json!({ "ok": ok, "failed": results.len() - ok, "results": results })).into_response();
    }
    if action == "relocate" && b.dir.is_none() {
        return (StatusCode::BAD_REQUEST, "relocate needs \"dir\", the folder to move them to").into_response();
    }
    let (mut ok, mut results) = (0usize, Vec::with_capacity(b.ids.len()));
    for id in b.ids {
        let r = if let (Some(dir), "relocate", true) = (&b.dir, action, known.contains(&id)) {
            let (mgr, dir) = (app.mgr.clone(), dir.clone());
            blocking(move || mgr.relocate(id, &dir)).await.map_err(|e| format!("{e:#}"))
        } else if known.contains(&id) { act_on(&app.mgr, id, action).await } else { Err(format!("there is no download #{id}")) };
        results.push(match r {
            Ok(()) => {
                ok += 1;
                serde_json::json!({ "id": id })
            }
            Err(e) => serde_json::json!({ "id": id, "error": e }),
        });
    }
    let failed = results.len() - ok;
    Json(serde_json::json!({ "ok": ok, "failed": failed, "results": results })).into_response()
}

/// The file that says reIDM was quit until its user opens it: the browser's helper (reidm-host)
/// starts nothing while it is there. Any other start of the service removes it.
pub const NOT_UNTIL_OPENED: &str = "not-until-opened";

/// Stop the service: *Quit reIDM completely* in the window. Downloads stop where they are and
/// carry on from there the next time it starts. With `{"until_opened": true}` the browser doesn't
/// start it again.
async fn shutdown(State(app): State<App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if serde_json::from_slice::<serde_json::Value>(&body).is_ok_and(|b| b["until_opened"] == true) {
        if let Err(e) = std::fs::write(app.mgr.data_dir().join(NOT_UNTIL_OPENED), b"") {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("cannot note that reIDM is not to be started again: {e}")).into_response();
        }
    }
    tracing::info!("asked to shut down");
    let _ = app.shutdown.send(true);
    StatusCode::ACCEPTED.into_response()
}

#[derive(Deserialize)]
struct RefreshBody {
    url: String,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    cookie: Option<String>,
}

/// *Refresh download address*: point an unfinished download at a new URL for the same file.
async fn refresh(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<RefreshBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let req = Request { url: b.url, referer: b.referer, cookie: b.cookie, ..Default::default() };
    match app.mgr.refresh_address(id, req).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct ExtractBody {
    /// The archive's own password, tried before the saved ones.
    #[serde(default)]
    password: Option<String>,
    /// Save it for other archives, if it fits.
    #[serde(default)]
    remember: bool,
}

/// Extract a finished archive beside it, in the background.
async fn extract(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, body: axum::body::Bytes) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    // Without a body too, as before there was anything to say. What was wrong with one is not
    // repeated: it may hold the password.
    let b: ExtractBody = if body.is_empty() {
        ExtractBody::default()
    } else if let Ok(b) = serde_json::from_slice(&body) {
        b
    } else {
        return (StatusCode::BAD_REQUEST, "extract takes {\"password\": \"…\", \"remember\": true}, or nothing").into_response();
    };
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    match app.mgr.extract_with(id, b.password, b.remember) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct LimitBody {
    /// Bytes per second; `null` or 0 lifts this download's own cap.
    #[serde(default)]
    limit: Option<u64>,
}

async fn set_limit(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<LimitBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.set_speed_limit(id, b.limit)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct ConnectionsBody {
    /// 1–32; `null` goes back to the setting.
    connections: Option<usize>,
}

/// A download's own number of connections, changed at once if it is running.
async fn set_connections(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<ConnectionsBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.set_connections(id, b.connections)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// The headers a download is asked with; what a secret one says is left out.
async fn headers_of(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.headers_of(id)).await {
        Ok(l) => Json(l).into_response(),
        Err(_) => not_found(id),
    }
}

#[derive(Deserialize)]
struct HeadersBody {
    /// All of them; a secret one without a value stays as it is.
    #[serde(default)]
    headers: Option<Vec<reidm_core::headers::Shown>>,
    /// Instead: `Name: value` lines or a cURL command, in place of the headers they name.
    #[serde(default)]
    paste: Option<String>,
}

async fn set_headers(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, body: axum::body::Bytes) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    // What was wrong with it is not repeated: it holds secrets.
    let b: HeadersBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(_) => return (StatusCode::BAD_REQUEST, "give \"headers\", a list of {\"name\", \"value\"}, or \"paste\", a text").into_response(),
    };
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let mgr = app.mgr.clone();
    let r = blocking(move || match (b.headers, b.paste) {
        (Some(l), None) => mgr.set_headers(id, l),
        (None, Some(t)) => mgr.paste_headers(id, &t).map(|_| ()),
        _ => Err(anyhow::anyhow!("give either \"headers\" or \"paste\"")),
    });
    match r.await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct ExistingBody {
    answer: reidm_core::existing::Answer,
}

/// What to do about the file that had the name of this download: keep both, replace it, or skip this.
async fn answer_existing(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<ExistingBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.answer_existing(id, b.answer)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct FilesBody {
    /// The files to download, by their place in the torrent's list (from 0).
    files: Vec<usize>,
}

/// Choose again which of a torrent's files to download.
async fn set_files(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<FilesBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    match app.mgr.set_torrent_files(id, b.files).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct QueueBody {
    /// 1 is *Download Later*; `null` takes it out of every queue.
    queue: Option<u32>,
}

/// Move a download into a queue, or out of every queue.
async fn set_queue(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<QueueBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.set_queue(id, b.queue)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// The queues: *Download Later* first (its schedule is the `schedule` setting), then each named
/// one, with how many downloads each holds and how many of those are running.
async fn queues(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    Json(blocking(move || queue_list(&mgr)).await).into_response()
}

pub(crate) fn queue_list(mgr: &Manager) -> serde_json::Value {
    let s = mgr.settings();
    let mut counts: std::collections::HashMap<u32, (usize, usize)> = std::collections::HashMap::new();
    for it in mgr.list().iter().filter(|it| it.scheduled) {
        let c = counts.entry(it.queue.unwrap_or(reidm_core::DEFAULT_QUEUE)).or_default();
        c.0 += 1;
        c.1 += usize::from(it.status == reidm_core::Status::Running);
    }
    let count = |id: u32| counts.get(&id).copied().unwrap_or_default();
    let mut out = vec![serde_json::json!({ "id": reidm_core::DEFAULT_QUEUE, "name": "Download Later", "schedule": s.schedule, "speed_limit": 0, "max_concurrent": 0, "downloads": count(1).0, "running": count(1).1 })];
    for q in &s.queues {
        let (n, r) = count(q.id);
        out.push(serde_json::json!({ "id": q.id, "name": q.name, "schedule": q.schedule, "speed_limit": q.speed_limit, "max_concurrent": q.max_concurrent, "downloads": n, "running": r }));
    }
    serde_json::Value::Array(out)
}

#[derive(Deserialize)]
struct GalleryBody {
    url: String,
    /// List the gallery's files instead of adding them.
    #[serde(default)]
    list: bool,
    /// Only these files, by their place in the list; all when missing.
    #[serde(default)]
    indices: Option<Vec<usize>>,
    /// The folder, instead of `<Images>/<site>/<gallery>`.
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    later: bool,
    #[serde(default)]
    queue: Option<u32>,
    /// The browser's cookies for the site, for galleries behind a sign-in.
    #[serde(default)]
    cookie: Option<String>,
}

/// An image gallery through gallery-dl: its files listed, or added as downloads.
async fn gallery(State(app): State<App>, h: HeaderMap, Json(b): Json<GalleryBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if let Some(q) = b.queue.filter(|q| *q != reidm_core::DEFAULT_QUEUE) {
        if !app.mgr.settings().queues.iter().any(|d| d.id == q) {
            return (StatusCode::BAD_REQUEST, format!("there is no queue {q}")).into_response();
        }
    }
    let dir = b.dir.filter(|d| !d.trim().is_empty()).map(std::path::PathBuf::from);
    if dir.as_ref().is_some_and(|d| !d.is_absolute()) {
        return (StatusCode::BAD_REQUEST, "the folder must be a full path").into_response();
    }
    if b.list {
        return match app.mgr.gallery(&b.url, b.cookie.as_deref()).await {
            Ok(g) => Json(g).into_response(),
            Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
        };
    }
    let how = reidm_core::gallery::GalleryAdd { indices: b.indices, dir, opts: AddOptions { later: b.later, queue: b.queue, ..Default::default() }, cookie: b.cookie };
    match app.mgr.add_gallery(&b.url, how).await {
        Ok((g, results)) => {
            let results: Vec<serde_json::Value> = results
                .into_iter()
                .map(|(name, r)| match r {
                    Ok(o) => serde_json::json!({ "name": name, "id": o.id, "outcome": o.outcome }),
                    Err(e) => serde_json::json!({ "name": name, "error": format!("{e:#}") }),
                })
                .collect();
            Json(serde_json::json!({ "title": g.title, "folder": g.folder, "results": results })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

/// Every debrid service reIDM knows, and whether there is an account for it (never its token).
async fn debrid(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let saved = app.mgr.settings().debrid;
    let out: Vec<serde_json::Value> = reidm_core::debrid::Service::ALL
        .iter()
        .map(|s| {
            let a = saved.iter().find(|a| a.service == *s);
            serde_json::json!({ "service": s, "name": s.name(), "token_page": s.token_page(), "configured": a.is_some(), "enabled": a.is_some_and(|a| a.enabled), "endpoint": a.and_then(|a| a.endpoint.clone()) })
        })
        .collect();
    Json(out).into_response()
}

#[derive(Deserialize)]
struct DebridCheckBody {
    service: reidm_core::debrid::Service,
}

/// Ask a service about its account: does the token work, is it premium, until when.
async fn debrid_check(State(app): State<App>, h: HeaderMap, Json(b): Json<DebridCheckBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match app.mgr.debrid_check(b.service).await {
        Ok(i) => Json(i).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct UnrestrictBody {
    url: String,
}

/// A file host's link made direct by the account that supports it: to try an account on a link.
async fn debrid_unrestrict(State(app): State<App>, h: HeaderMap, Json(b): Json<UnrestrictBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match url::Url::parse(b.url.trim()) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => {}
        _ => return (StatusCode::BAD_REQUEST, "give an http(s) link").into_response(),
    }
    match app.mgr.debrid_unrestrict(b.url.trim()).await {
        Ok(Some(d)) => Json(d).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no debrid account supports that link's host").into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

/// What was downloaded: today, this month, in all; the last 30 days; the sites most downloaded
/// from. `DELETE` clears it.
async fn stats(State(app): State<App>, h: HeaderMap, method: axum::http::Method) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if method == axum::http::Method::DELETE {
        let mgr = app.mgr.clone();
        blocking(move || mgr.clear_statistics()).await;
        return StatusCode::NO_CONTENT.into_response();
    }
    Json(stats_json(&app.mgr)).into_response()
}

pub(crate) fn stats_json(mgr: &Manager) -> serde_json::Value {
    serde_json::to_value(mgr.statistics().summary(30, 10)).unwrap_or_default()
}

/// The feeds, each with what it last did.
async fn feeds(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    Json(feed_list(&app.mgr)).into_response()
}

pub(crate) fn feed_list(mgr: &Manager) -> serde_json::Value {
    let states = mgr.feed_states();
    let out: Vec<serde_json::Value> = mgr
        .settings()
        .feeds
        .iter()
        .map(|f| {
            let st = states.get(&f.id).cloned().unwrap_or_default();
            let mut v = serde_json::to_value(f).unwrap_or_default();
            v["title"] = st.title.into();
            v["checked"] = st.checked.into();
            v["source"] = st.source.clone().into();
            v["error"] = st.error.into();
            v["taken"] = serde_json::to_value(&st.taken).unwrap_or_default();
            v
        })
        .collect();
    serde_json::Value::Array(out)
}

/// Check one feed now, or (`all`) every enabled one.
async fn feed_check(State(app): State<App>, h: HeaderMap, Path(id): Path<String>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let ids: Vec<u32> = match id.as_str() {
        "all" => app.mgr.settings().feeds.iter().filter(|f| f.enabled).map(|f| f.id).collect(),
        n => match n.parse() {
            Ok(n) => vec![n],
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    if id != "all" && !app.mgr.settings().feeds.iter().any(|f| Some(f.id) == ids.first().copied()) {
        return (StatusCode::NOT_FOUND, format!("there is no feed {id}")).into_response();
    }
    let mut out = Vec::new();
    for n in ids {
        out.push(match app.mgr.check_feed(n).await {
            Ok(c) => serde_json::json!({ "id": n, "entries": c.entries, "new": c.new, "added": c.added, "first": c.first }),
            Err(e) => serde_json::json!({ "id": n, "error": format!("{e:#}") }),
        });
    }
    if id == "all" {
        Json(serde_json::Value::Array(out)).into_response()
    } else {
        let one = out.pop().unwrap_or_default();
        match one["error"].as_str() {
            Some(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
            None => Json(one).into_response(),
        }
    }
}

#[derive(Deserialize)]
struct PreviewBody {
    url: String,
    #[serde(default)]
    include: String,
    #[serde(default)]
    exclude: String,
}

/// A feed's entries, and which the filter would take: to try a filter before saving it.
async fn feed_preview(State(app): State<App>, h: HeaderMap, Json(b): Json<PreviewBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match url::Url::parse(b.url.trim()) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => {}
        _ => return (StatusCode::BAD_REQUEST, "give the feed's http(s) address").into_response(),
    }
    match app.mgr.preview_feed(&b.url, &b.include, &b.exclude).await {
        Ok((title, mut entries)) => {
            entries.truncate(200);
            Json(serde_json::json!({ "title": title, "entries": entries })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

/// Start or stop one queue by number.
async fn queue_by_id(State(app): State<App>, h: HeaderMap, Path((id, what)): Path<(u32, String)>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if id != reidm_core::DEFAULT_QUEUE && !app.mgr.settings().queues.iter().any(|q| q.id == id) {
        return (StatusCode::NOT_FOUND, format!("there is no queue {id}")).into_response();
    }
    let start = match what.as_str() {
        "start" => true,
        "stop" => false,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mgr = app.mgr.clone();
    let n = blocking(move || if start { mgr.start_queue_id(id) } else { mgr.stop_queue_id(id) }).await;
    Json(serde_json::json!({ "count": n })).into_response()
}

/// *Start queue* / *Stop queue* for the scheduled downloads.
async fn queue(State(app): State<App>, h: HeaderMap, Path(what): Path<String>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let start = match what.as_str() {
        "start" => true,
        "stop" => false,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mgr = app.mgr.clone();
    let n = blocking(move || if start { mgr.start_queue() } else { mgr.stop_queue() }).await;
    Json(serde_json::json!({ "count": n })).into_response()
}

/// Stop waiting for the browser to supply a new address.
async fn refresh_cancel(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    blocking(move || mgr.disarm_refresh()).await;
    StatusCode::NO_CONTENT.into_response()
}

/// The download list as a plain URL list. Cookies are never included: an export file is the
/// kind of thing people share.
#[derive(Deserialize, Default)]
struct ExportQuery {
    /// `reidm`: the whole list, every download with where it is and whether it finished;
    /// otherwise the addresses alone.
    #[serde(default)]
    format: Option<String>,
    /// Keep the passwords that are part of addresses. Otherwise the file says how many it is
    /// without.
    #[serde(default)]
    passwords: bool,
}

/// Addresses as a text file, each once; without the passwords in them unless they were asked for.
pub fn plain_list(mut urls: Vec<String>, passwords: bool) -> String {
    let mut left_out = 0;
    if !passwords {
        (urls, left_out) = reidm_core::listfile::without_passwords(urls);
    }
    urls.sort();
    urls.dedup();
    let list = reidm_core::grabber::url_list_text(&urls);
    match left_out {
        0 => list,
        n => format!("# without the password in {n} address(es)\n{list}"),
    }
}

async fn export(State(app): State<App>, h: HeaderMap, q: Result<Query<ExportQuery>, axum::extract::rejection::QueryRejection>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let q = q.ok().map(|q| q.0).unwrap_or_default();
    if q.format.as_deref() == Some("reidm") {
        let mgr = app.mgr.clone();
        return Json(blocking(move || mgr.export_list(q.passwords)).await).into_response();
    }
    let mgr = app.mgr.clone();
    let items = blocking(move || mgr.list()).await;
    let body = plain_list(items.iter().map(|i| i.request.url.clone()).collect(), q.passwords);
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response()
}

/// Add a whole list written by `GET /api/export?format=reidm`.
async fn import(State(app): State<App>, h: HeaderMap, Json(file): Json<reidm_core::listfile::ListFile>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.import_list(&file)).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize, Default)]
struct PlayBody {
    /// Open it in the system's player, too.
    #[serde(default)]
    open: bool,
}

/// An address that plays this download, finished or not, for as long as the service runs.
async fn play(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, b: Option<Json<PlayBody>>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if app.mgr.get(id).is_none() {
        return (StatusCode::NOT_FOUND, format!("there is no download #{id}")).into_response();
    }
    let p = match app.mgr.playable(id).await {
        Ok(p) => p,
        Err(e) => return (StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    };
    let url = crate::play::address(&app.plays, app.port, &p);
    if b.is_some_and(|b| b.open) {
        let (mgr, at) = (app.mgr.clone(), url.clone());
        if let Err(e) = blocking(move || crate::play::open(&mgr, &p, &at)).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("cannot open the player: {e}")).into_response();
        }
    }
    Json(serde_json::json!({ "url": url })).into_response()
}

#[derive(Deserialize)]
struct BackupBody {
    /// The ZIP file, a full path on this computer.
    path: std::path::PathBuf,
    #[serde(default)]
    unfinished: bool,
    #[serde(default)]
    replace: bool,
}

async fn back_up(State(app): State<App>, h: HeaderMap, Json(b): Json<BackupBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.back_up(&b.path, b.unfinished, b.replace)).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct RestoreBody {
    path: std::path::PathBuf,
    #[serde(default)]
    options: bool,
}

async fn restore(State(app): State<App>, h: HeaderMap, Json(b): Json<RestoreBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    match blocking(move || mgr.restore(&b.path, b.options)).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

// ── endpoints for reIDM's own browser extension ──────────────────────────
//
// These are reached from an extension service worker, which has no API token. The origin check
// is the authorisation instead, exactly as on the WebSocket: a page cannot forge `Origin`, and a
// page cannot add a custom header here either, because we never answer a CORS preflight.
// Extension requests with `host_permissions` are not subject to CORS, so nothing is needed for
// the extension itself to read the responses.

/// Is this an extension's origin? Browsers set `Origin` themselves and page script cannot forge
/// it, so this is a reliable discriminator — a web page always arrives with its own http(s)
/// origin. It is not a *credential*: any local process can send the header, but such a process
/// could already read the daemon's token file. The WebSocket uses the same test.
pub fn is_extension_origin_str(o: &str) -> bool {
    ["chrome-extension://", "moz-extension://", "safari-web-extension://", "extension://"].iter().any(|p| o.starts_with(p))
}

fn is_extension_origin(h: &HeaderMap) -> bool {
    h.get(header::ORIGIN).and_then(|v| v.to_str().ok()).is_some_and(is_extension_origin_str)
}

/// Who may use `/ext/*`: requests addressed to us by our own name (so a page that rebinds its
/// host name to 127.0.0.1 is refused, as on `/api`), from an extension or from a local process.
fn extension_caller(app: &App, h: &HeaderMap) -> Result<(), StatusCode> {
    if our_host(h, app.port).is_none() {
        return Err(StatusCode::FORBIDDEN);
    }
    match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        Some(_) if is_extension_origin(h) => Ok(()),
        // No Origin: a local process (curl, a script). It could already read the token file, so
        // this grants nothing new.
        None => Ok(()),
        Some(_) => Err(StatusCode::FORBIDDEN),
    }
}

/// Whether a ping without an extension `Origin` may count as the extension checking in. Chrome
/// sends no `Origin` on an extension's GET, but it does say where a request came from: a web
/// page's `<img src="http://127.0.0.1:61002/ext/ping?v=x">` or no-cors `fetch` arrives marked
/// `Sec-Fetch-Site: cross-site`, and must not make the window report "Browser: connected".
/// An extension's own request, and a local tool that sends no such header, are not refused.
fn may_check_in(h: &HeaderMap) -> bool {
    is_extension_origin(h)
        || !matches!(h.get("sec-fetch-site").and_then(|v| v.to_str().ok()), Some("cross-site" | "same-site"))
}

/// Answer a CORS preflight.
///
/// Chrome may preflight the extension's JSON POST even though host permissions normally lift
/// the response check, so refusing every preflight would break the extension. The reply is
/// scoped to the asking extension origin, which a web page cannot obtain: it would have to send
/// `Origin: chrome-extension://…`, and browsers do not let page script set that header.
async fn ext_preflight(State(app): State<App>, h: HeaderMap) -> Response {
    if !is_extension_origin(&h) || our_host(&h, app.port).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let mut r = StatusCode::NO_CONTENT.into_response();
    let hdrs = r.headers_mut();
    if let Ok(v) = origin.parse() {
        hdrs.insert("access-control-allow-origin", v);
    }
    hdrs.insert("access-control-allow-methods", "POST, GET, OPTIONS".parse().unwrap());
    hdrs.insert("access-control-allow-headers", "Content-Type".parse().unwrap());
    hdrs.insert("access-control-max-age", "600".parse().unwrap());
    hdrs.insert("vary", "Origin".parse().unwrap());
    r
}

#[derive(Deserialize, Default)]
struct PingQuery {
    /// The extension's version, so the window can show which one is connected.
    #[serde(default)]
    v: Option<String>,
}

/// How many of the folders used lately the extension's dialog offers.
const RECENT_FOLDERS: usize = 6;

/// The folders used lately that are no category's, each with the number that chooses it.
fn recent_folders(app: &App) -> Vec<serde_json::Value> {
    let s = app.mgr.settings();
    let own: Vec<std::path::PathBuf> = s.kinds().map(|k| s.folder_of(k)).collect();
    let dirs = app.mgr.recent_dirs(RECENT_FOLDERS + own.len());
    let mut offered = app.offered_folders.lock().unwrap_or_else(|p| p.into_inner());
    dirs.into_iter()
        .filter(|d| !own.contains(d))
        .take(RECENT_FOLDERS)
        .map(|d| {
            let shown = d.to_string_lossy().into_owned();
            let at = offered.iter().position(|o| *o == d).unwrap_or_else(|| {
                offered.push(d);
                offered.len() - 1
            });
            serde_json::json!({ "id": at + 1, "dir": shown })
        })
        .collect()
}

/// Which folder an extension wants a download in. Never a path: any program on this computer can call
/// `/ext/add`, without the token, and must not choose where on the disk something is written.
#[derive(Deserialize)]
#[serde(untagged)]
enum FolderChoice {
    /// One of [`recent_folders`].
    Recent(usize),
    /// A category's, by its name.
    Category(String),
}

fn chosen_folder(app: &App, choice: &FolderChoice) -> anyhow::Result<std::path::PathBuf> {
    match choice {
        FolderChoice::Category(name) => {
            let s = app.mgr.settings();
            let k = s.kind_named(name).ok_or_else(|| anyhow::anyhow!("there is no folder for {name:?}"))?;
            Ok(s.folder_of(k))
        }
        FolderChoice::Recent(id) => {
            let offered = app.offered_folders.lock().unwrap_or_else(|p| p.into_inner());
            let dir = id.checked_sub(1).and_then(|i| offered.get(i)).ok_or_else(|| anyhow::anyhow!("reIDM has offered no folder number {id}"))?;
            // Not made anew: it may be on a drive that isn't there now.
            anyhow::ensure!(dir.is_dir(), "the folder {} is not there any more", dir.display());
            Ok(dir.clone())
        }
    }
}

/// The queue an extension wants, if there is one of that number; else *Download Later*, so that a queue
/// deleted meanwhile doesn't start the download at once.
fn chosen_queue(app: &App, queue: Option<u32>) -> Option<u32> {
    queue.map(|q| if app.mgr.settings().queues.iter().any(|d| d.id == q) { q } else { reidm_core::DEFAULT_QUEUE })
}

/// What the extension answers on start-up to decide whether reIDM is running.
/// The version of the extension this reIDM comes with.
fn extension_version() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        let m: serde_json::Value = serde_json::from_str(include_str!("../../../extension/manifest.json")).unwrap_or_default();
        m["version"].as_str().unwrap_or_default().to_string()
    })
}

async fn ext_ping(State(app): State<App>, h: HeaderMap, Query(q): Query<PingQuery>) -> Response {
    if let Err(c) = extension_caller(&app, &h) {
        return c.into_response();
    }
    // Chrome attaches `Origin` to an extension's POSTs but not to its GETs, so the version
    // parameter, which only reIDM's extension sends, is what identifies the ping.
    if (q.v.is_some() || is_extension_origin(&h)) && may_check_in(&h) {
        let agent = h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let browser = browser_name(&agent);
        *app.ext.lock().unwrap_or_else(|p| p.into_inner()) = Some(ExtSeen {
            at: std::time::SystemTime::now(),
            version: q.v.unwrap_or_default().chars().take(32).collect(),
            browser,
        });
        let mgr = app.mgr.clone();
        if let Err(e) = blocking(move || mgr.browser_agent(&agent)).await {
            tracing::warn!("the browser's name was not taken: {e:#}");
        }
    }
    let s = app.mgr.settings();
    // A download waiting for its new address, for the extension to say which one a click
    // would refresh.
    let mgr = app.mgr.clone();
    let armed = blocking(move || {
        let id = mgr.refresh_armed()?;
        let name = mgr.get(id)?.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Some(serde_json::json!({ "id": id, "name": name }))
    })
    .await;
    Json(serde_json::json!({
        "app": "reIDM",
        "version": env!("CARGO_PKG_VERSION"),
        // The extension that comes with this reIDM, so that the one asking can tell which of the
        // two is older.
        "extension": extension_version(),
        "refresh_armed": armed,
        "default_dir": s.default_dir.to_string_lossy(),
        "connections": s.connections,
        "max_concurrent": s.max_concurrent,
        // Video pages can be handed over for yt-dlp to resolve (`media` in /ext/add).
        "media": true,
        // Whether magnet links and .torrent files are taken; without it, they are.
        "torrents": s.torrents,
        // A quality can be left to the settings, or named (from 0.31).
        "media_default": true,
        // Whether videos are named as Options says when nobody names one (from 0.33).
        "video_name": !s.video_name.is_empty(),
        // Where each type of file goes, for the extension's "Download file info" dialog; the folders
        // used lately, and the queues besides *Download Later*, to choose from there.
        "folders": folders_json(&app),
        "recent_folders": recent_folders(&app),
        "queues": s.queues.iter().map(|q| serde_json::json!({ "id": q.id, "name": q.name })).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// The browser's name and major version from its user agent, for display only.
fn browser_name(ua: &str) -> String {
    for (token, name) in [("Edg/", "Edge"), ("OPR/", "Opera"), ("Vivaldi/", "Vivaldi"), ("Brave/", "Brave"), ("Chrome/", "Chrome"), ("Firefox/", "Firefox")] {
        if let Some(rest) = ua.split(token).nth(1) {
            let major = rest.split(['.', ' ']).next().unwrap_or("");
            return format!("{name} {major}").trim().to_string();
        }
    }
    String::new()
}

#[derive(Deserialize)]
struct ExtAdd {
    url: String,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    cookie: Option<String>,
    /// Those of the cookies that are for a whole domain, for where the server sends it on to.
    #[serde(default)]
    site_cookies: Vec<reidm_core::SiteCookie>,
    /// Where the browser's redirects to `url` began.
    #[serde(default)]
    origin: Option<reidm_core::Origin>,
    #[serde(default)]
    user_agent: Option<String>,
    /// Check the address works before accepting. The extension asks for this when it is
    /// holding a browser download: a refusal hands the download back to the browser intact.
    #[serde(default)]
    verify: bool,
    /// Check it as `verify` does, for a link that the browser isn't downloading: `url` is still taken for
    /// what it looks like, a video's page or a shared file.
    #[serde(default)]
    check: bool,
    /// With `verify`: refuse an address that turns out to be a web page.
    #[serde(default)]
    refuse_html: bool,
    /// With `verify`: the file's size in bytes, when the browser knows it. An address that answers
    /// with another size is refused.
    #[serde(default)]
    expect_size: Option<u64>,
    #[serde(default)]
    later: bool,
    /// Into this queue, waiting for it.
    #[serde(default)]
    queue: Option<u32>,
    #[serde(default)]
    folder: Option<FolderChoice>,
    #[serde(default)]
    media: Option<AskMedia>,
    /// The checksum the finished file should have.
    #[serde(default)]
    checksum: Option<Checksum>,
    /// Makes the request safe to send again: a repeat with the same id (within ten minutes)
    /// gets the first one's answer — waiting for it, if the first is still being checked —
    /// instead of adding the download a second time.
    #[serde(default)]
    request_id: Option<String>,
    /// This link is the new address of exactly this download (*Refresh download address*):
    /// refused, never added as a new download, when it isn't the same file or that download
    /// is no longer waiting for one.
    #[serde(default)]
    refresh_id: Option<u64>,
    /// This link is a new download: don't try it against a download waiting for a new
    /// address, which stays waiting.
    #[serde(default)]
    no_refresh: bool,
    /// With `verify`: give up the check after this long and refuse, rather than take the
    /// download after the caller stopped waiting (the browser would then download it too).
    #[serde(default)]
    within_ms: Option<u64>,
}

fn ext_error(e: anyhow::Error) -> Response {
    let (code, v) = ext_refusal(e);
    (code, Json(v)).into_response()
}

fn ext_refusal(e: anyhow::Error) -> (StatusCode, serde_json::Value) {
    let mut v = serde_json::json!({ "ok": false, "error": format!("{e:#}") });
    if e.is::<reidm_core::Forbidden>() {
        v["forbidden"] = true.into();
    }
    (StatusCode::BAD_REQUEST, v)
}

async fn ext_add(State(app): State<App>, h: HeaderMap, Json(b): Json<ExtAdd>) -> Response {
    if let Err(c) = extension_caller(&app, &h) {
        return c.into_response();
    }
    let Some(rid) = b.request_id.clone() else {
        let (code, v) = ext_add_answer(&app, b).await;
        return (code, Json(v)).into_response();
    };
    if rid.is_empty() || rid.len() > MAX_REQUEST_ID {
        return ext_error(anyhow::anyhow!("a request_id is 1 to {MAX_REQUEST_ID} characters"));
    }
    let cell = {
        let mut seen = app.ext_answers.lock().unwrap_or_else(|p| p.into_inner());
        seen.retain(|_, (at, _)| at.elapsed() < REQUEST_ID_KEPT);
        if seen.len() >= MAX_REQUEST_IDS && !seen.contains_key(&rid) {
            // Full of recent answers: the oldest go. Anything repeating that late has long
            // been answered.
            let mut by_age: Vec<(Instant, String)> = seen.iter().map(|(k, (at, _))| (*at, k.clone())).collect();
            by_age.sort_unstable();
            for (_, k) in by_age.into_iter().take(seen.len() + 1 - MAX_REQUEST_IDS) {
                seen.remove(&k);
            }
        }
        seen.entry(rid).or_insert_with(|| (Instant::now(), Answer1::default())).1.clone()
    };
    // The first request with this id does the work; a repeat waits for its answer. If the first
    // is dropped half way (its caller went away), the next one does the work instead.
    let (code, v) = cell.get_or_init(|| ext_add_answer(&app, b)).await.clone();
    (code, Json(v)).into_response()
}

/// Look at a link as `/ext/add` with `verify` does, and add nothing.
async fn ext_look(State(app): State<App>, h: HeaderMap, Json(b): Json<ExtAdd>) -> Response {
    if let Err(c) = extension_caller(&app, &h) {
        return c.into_response();
    }
    let opts = AddOptions { refuse_html: b.refuse_html, expect_size: b.expect_size, within_ms: Some(b.within_ms.unwrap_or(20_000).clamp(500, 120_000)), ..Default::default() };
    let (code, v) = match app.mgr.look(b.request(None), opts).await {
        Ok(()) => (StatusCode::OK, serde_json::json!({ "ok": true })),
        Err(e) => ext_refusal(e),
    };
    (code, Json(v)).into_response()
}

impl ExtAdd {
    /// The download asked for, into `dir`.
    fn request(&self, dir: Option<std::path::PathBuf>) -> Request {
        let said = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
        Request {
            url: self.url.trim().to_string(),
            filename: self.filename.clone().filter(|f| !f.trim().is_empty()),
            referer: said(&self.referer),
            cookie: said(&self.cookie),
            user_agent: said(&self.user_agent),
            agent_of_browser: true,
            dir,
            checksum: self.checksum.clone(),
            site_cookies: self.site_cookies.clone(),
            origin: self.origin.clone(),
            ..Default::default()
        }
    }
}

/// What `/ext/add` answers to `b`.
async fn ext_add_answer(app: &App, b: ExtAdd) -> (StatusCode, serde_json::Value) {
    let dir = match b.folder.as_ref().map(|f| chosen_folder(app, f)).transpose() {
        Ok(d) => d,
        Err(e) => return ext_refusal(e),
    };
    let req = b.request(dir);
    // A download the browser is holding (`verify`) is the file it is getting, never a page's video, and
    // so is the new address of one that is waiting for it.
    let file = b.media.is_none() && (b.verify || b.refresh_id.is_some());
    let req = match with_video(&app.mgr, req, if file { Some(AskMedia::Is(false)) } else { b.media }) {
        Ok(r) => r,
        Err(e) => return ext_refusal(e),
    };
    let refreshed = |id: u64| (StatusCode::OK, serde_json::json!({ "ok": true, "id": id, "outcome": "refreshed" }));

    // The link the user clicked to give one download its new address: that, or nothing. Adding
    // it as a new download instead would take a held browser download away from the browser
    // for something the user didn't ask for.
    if let Some(id) = b.refresh_id {
        if app.mgr.refresh_armed() != Some(id) {
            return ext_refusal(anyhow::anyhow!(
                "download #{id} is no longer waiting for a new address (its three minutes ran out, or it was cancelled); choose Refresh download address in reIDM again"
            ));
        }
        return match app.mgr.refresh_address(id, req).await {
            Ok(()) => {
                app.mgr.disarm_refresh();
                tracing::info!("download #{id} continues from a new address");
                refreshed(id)
            }
            Err(e) => ext_refusal(e.context(format!("this link can't be the new address of download #{id}"))),
        };
    }

    // A download waiting for a fresh address takes the next link that is the same file.
    if let Some(id) = app.mgr.refresh_armed().filter(|_| req.media.is_none() && !b.no_refresh) {
        match app.mgr.refresh_address(id, req.clone()).await {
            Ok(()) => {
                app.mgr.disarm_refresh();
                tracing::info!("download #{id} continues from a new address");
                return refreshed(id);
            }
            // Some other file: treat it as the ordinary new download it is, and keep waiting.
            Err(e) => tracing::info!("browser link is not the download being refreshed: {e:#}"),
        }
    }

    let opts = AddOptions { later: b.later, queue: chosen_queue(app, b.queue), refuse_html: b.refuse_html, expect_size: b.expect_size, within_ms: b.within_ms.map(|ms| ms.clamp(500, 120_000)), if_exists: None };
    let r = if b.verify || b.check {
        app.mgr.add_checked(req, opts).await
    } else {
        let mgr = app.mgr.clone();
        blocking(move || mgr.add_with(req, opts)).await
    };
    match r {
        Ok(o) => {
            // What it is called in the list, for the notification. A video has its title only once
            // yt-dlp has looked at it.
            let name = app.mgr.get(o.id).filter(|i| i.request.media.is_none() || i.request.filename.is_some()).and_then(|i| Some(i.path.file_name()?.to_string_lossy().into_owned()));
            (StatusCode::OK, serde_json::json!({ "ok": true, "id": o.id, "outcome": o.outcome, "name": name }))
        }
        Err(e) => ext_refusal(e),
    }
}

#[derive(Deserialize)]
struct ExtBatchItem {
    url: String,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    site_cookies: Vec<reidm_core::SiteCookie>,
}

#[derive(Deserialize)]
struct ExtBatch {
    items: Vec<ExtBatchItem>,
    #[serde(default)]
    user_agent: Option<String>,
    #[serde(default)]
    later: bool,
    /// Into this queue, waiting for it.
    #[serde(default)]
    queue: Option<u32>,
}

/// Many links at once, from the extension's resource grabber. Answers per URL.
async fn ext_add_batch(State(app): State<App>, h: HeaderMap, Json(b): Json<ExtBatch>) -> Response {
    if let Err(c) = extension_caller(&app, &h) {
        return c.into_response();
    }
    if b.items.len() > 5000 {
        return ext_error(anyhow::anyhow!("{} links is more than one batch may hold (5000)", b.items.len()));
    }
    let reqs = b
        .items
        .into_iter()
        .map(|i| Request {
            url: i.url.trim().to_string(),
            filename: i.filename.filter(|f| !f.trim().is_empty()),
            referer: i.referer.filter(|r| !r.is_empty()),
            cookie: i.cookie.filter(|c| !c.is_empty()),
            site_cookies: i.site_cookies,
            user_agent: b.user_agent.clone().filter(|u| !u.is_empty()),
            agent_of_browser: true,
            ..Default::default()
        })
        .map(|r| app.mgr.pasted(r))
        .collect();
    let (mgr, later, queue) = (app.mgr.clone(), b.later, chosen_queue(&app, b.queue));
    let results: Vec<serde_json::Value> = blocking(move || mgr.add_many_with(reqs, AddOptions { later, queue, ..Default::default() }))
        .await
        .into_iter()
        .map(|(url, r)| match r {
            Ok(o) => serde_json::json!({ "url": url, "id": o.id, "outcome": o.outcome }),
            Err(e) => serde_json::json!({ "url": url, "error": format!("{e:#}") }),
        })
        .collect();
    Json(serde_json::json!({ "ok": true, "results": results })).into_response()
}

#[derive(Deserialize)]
struct MetalinkBody {
    /// The `.meta4` or `.metalink` file's text.
    data: String,
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    later: bool,
    #[serde(default)]
    queue: Option<u32>,
}

/// Add every file a Metalink file lists, with its mirrors and checksum. Answers like a batch.
async fn add_metalink(State(app): State<App>, h: HeaderMap, Json(b): Json<MetalinkBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let dir = b.dir.filter(|d| !d.trim().is_empty()).map(std::path::PathBuf::from);
    let reqs: Vec<Request> = match reidm_core::metalink::parse(&b.data) {
        Ok(l) => l.into_iter().map(|r| Request { dir: dir.clone(), ..r }).collect(),
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    let (mgr, queue) = (app.mgr.clone(), chosen_queue(&app, b.queue));
    let results: Vec<serde_json::Value> = blocking(move || mgr.add_many_with(reqs, AddOptions { later: b.later, queue, ..Default::default() }))
        .await
        .into_iter()
        .map(|(url, r)| match r {
            Ok(o) => serde_json::json!({ "url": url, "id": o.id, "outcome": o.outcome }),
            Err(e) => serde_json::json!({ "url": url, "error": format!("{e:#}") }),
        })
        .collect();
    Json(serde_json::json!({ "results": results })).into_response()
}

// ── batch and grabber ────────────────────────────────────────────────────

#[derive(Deserialize)]
struct BatchBody {
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default)]
    dir: Option<String>,
    /// Applied to every URL in the batch.
    #[serde(default)]
    referer: Option<String>,
    /// Only meaningful for a single URL.
    #[serde(default)]
    filename: Option<String>,
    /// *Download Later* for the whole batch.
    #[serde(default)]
    later: bool,
    /// Into this queue, waiting for it (1 is *Download Later*).
    #[serde(default)]
    queue: Option<u32>,
    /// How to fetch the videos among them, or `false` to save their pages. The other addresses are
    /// files either way.
    #[serde(default)]
    media: Option<AskMedia>,
    /// Files of a whole folder instead of `urls`: each goes into its own folder under `dir`.
    #[serde(default)]
    items: Vec<BatchItem>,
    #[serde(default)]
    if_exists: Option<reidm_core::IfExists>,
}

#[derive(Deserialize)]
struct BatchItem {
    url: String,
    /// As `POST /api/folder` gives it: `pub/iso`, always inside the folder they are saved to.
    #[serde(default)]
    folder: String,
    /// The file's name; by its address when left out.
    #[serde(default)]
    filename: Option<String>,
}

/// Queue many URLs at once. Answers per URL, so the caller can say what happened to each.
async fn add_batch(State(app): State<App>, h: HeaderMap, Json(b): Json<BatchBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if b.urls.len() + b.items.len() > MAX_BATCH {
        return (StatusCode::BAD_REQUEST, format!("{} addresses is more than one batch may hold ({MAX_BATCH}); add them in parts", b.urls.len() + b.items.len())).into_response();
    }
    if !b.items.is_empty() && !b.urls.is_empty() {
        return (StatusCode::BAD_REQUEST, "a batch has either urls or items").into_response();
    }
    let dir = b.dir.filter(|d| !d.trim().is_empty()).map(std::path::PathBuf::from);
    let single = b.urls.len() == 1;
    let asked = match b.media.map(|m| m.media(&app.mgr)).transpose() {
        Ok(m) => m,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    let reqs: Vec<Request> = b
        .urls
        .into_iter()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .map(|url| Request {
            url,
            dir: dir.clone(),
            referer: b.referer.clone(),
            filename: if single { b.filename.clone() } else { None },
            ..Default::default()
        })
        .map(|r| match &asked {
            Some(None) => r,
            None => app.mgr.pasted(r),
            Some(Some(m)) => {
                let r = app.mgr.pasted(r);
                Request { media: r.media.is_some().then(|| m.clone()), ..r }
            }
        })
        .collect();
    let (mgr, later, queue) = (app.mgr.clone(), b.later, b.queue);
    if let Some(q) = queue.filter(|q| *q != reidm_core::DEFAULT_QUEUE) {
        if !app.mgr.settings().queues.iter().any(|d| d.id == q) {
            return (StatusCode::BAD_REQUEST, format!("there is no queue {q}")).into_response();
        }
    }
    let opts = AddOptions { later, queue, if_exists: b.if_exists, ..Default::default() };
    let added = blocking(move || if b.items.is_empty() { Ok(mgr.add_many_with(reqs, opts)) } else { mgr.add_folder(b.items.into_iter().map(|i| (i.url, i.folder, i.filename)).collect(), dir, opts) }).await;
    let results: Vec<serde_json::Value> = match added {
        Ok(l) => l
            .into_iter()
            .map(|(url, r)| match r {
                Ok(o) => serde_json::json!({ "url": url, "id": o.id, "outcome": o.outcome }),
                Err(e) => serde_json::json!({ "url": url, "error": format!("{e:#}") }),
            })
            .collect(),
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    Json(serde_json::json!({ "results": results })).into_response()
}

#[derive(Deserialize)]
struct FolderBody {
    url: String,
    /// How many folders further down; 0 for this folder's own files only.
    #[serde(default)]
    depth: Option<u32>,
}

/// The files of a whole folder: an "Index of" page, or an FTP folder. Nothing is queued by this call.
async fn list_folder(State(app): State<App>, h: HeaderMap, Json(b): Json<FolderBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match app.mgr.list_folder(&b.url, b.depth).await {
        Ok(f) => Json(f).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// A page to scan, and how.
#[derive(Deserialize)]
struct GrabBody {
    url: String,
    #[serde(default)]
    options: reidm_core::grabber::Options,
}

/// Scan a page for downloadable files. Read-only: nothing is queued by this call.
#[derive(Deserialize)]
struct UrlBody {
    url: String,
}

/// The videos of a playlist, for the window's *Add YouTube playlist*. Runs yt-dlp, so the first
/// call can take a while (reIDM fetches yt-dlp first).
async fn media_playlist(State(app): State<App>, h: HeaderMap, Json(b): Json<UrlBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match app.mgr.playlist(&b.url).await {
        Ok(p) => Json(p).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

/// What a video's file would be called by a name template, or what is wrong with it.
async fn media_name(State(app): State<App>, h: HeaderMap, Json(b): Json<NameBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match reidm_core::media::name_preview(&b.name) {
        Ok(p) => Json(serde_json::json!({ "preview": p })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct InspectBody {
    #[serde(default)]
    url: Option<String>,
    /// A `.torrent` file, base64.
    #[serde(default)]
    data: Option<String>,
}

#[derive(Deserialize)]
struct CertificateBody {
    #[serde(default)]
    url: Option<String>,
    /// A download, for its address.
    #[serde(default)]
    id: Option<u64>,
}

/// The certificate a server is refused for: its fingerprint and what is wrong with it, for the user
/// to decide. Allowing it is a setting, `allowed_certificates`.
async fn certificate(State(app): State<App>, h: HeaderMap, Json(b): Json<CertificateBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let Some(url) = b.id.and_then(|id| app.mgr.get(id)).map(|it| it.request.url).or(b.url) else {
        return (StatusCode::BAD_REQUEST, "give an https address (url), or a download (id)").into_response();
    };
    match app.mgr.refused_certificate(&url).await {
        Ok(c) => Json(c).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// What a torrent holds, to choose its files before adding it. For a magnet link this waits for
/// a peer to describe it (up to two minutes).
async fn torrent_inspect(State(app): State<App>, h: HeaderMap, Json(b): Json<InspectBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let bytes = match b.data.as_deref().map(decode_torrent).transpose() {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    match app.mgr.inspect_torrent(b.url.as_deref(), bytes).await {
        Ok(i) => Json(i).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

/// The heights and codecs one video comes in.
async fn media_info(State(app): State<App>, h: HeaderMap, Json(b): Json<UrlBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match app.mgr.video_info(&b.url).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn grab(State(app): State<App>, h: HeaderMap, Json(b): Json<GrabBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    // Through the proxy the downloads use: a network that needs one for them needs it here.
    match reidm_core::grabber::grab_through(&b.url, &b.options, &app.mgr.settings().proxy).await {
        Ok(files) => Json(serde_json::json!({ "files": files })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct SettingsBody {
    #[serde(default)]
    default_dir: Option<String>,
    #[serde(default)]
    connections: Option<usize>,
    #[serde(default)]
    max_concurrent: Option<usize>,
    #[serde(default)]
    speed_limit: Option<u64>,
    #[serde(default)]
    limit_enabled: Option<bool>,
    #[serde(default)]
    schedule: Option<reidm_core::schedule::Schedule>,
    #[serde(default)]
    sort_by_category: Option<bool>,
    /// Every category's folder; an empty or missing one is its default.
    #[serde(default)]
    category_dirs: Option<std::collections::BTreeMap<Category, String>>,
    /// The temporary folder; empty is the default.
    #[serde(default)]
    temp_dir: Option<String>,
    /// `number`, `ask` or `replace`.
    #[serde(default)]
    if_exists: Option<reidm_core::IfExists>,
    #[serde(default)]
    seed_ratio: Option<f64>,
    #[serde(default)]
    upload_limit: Option<u64>,
    #[serde(default)]
    torrent_port: Option<u16>,
    #[serde(default)]
    torrent_dht: Option<bool>,
    #[serde(default)]
    torrents: Option<bool>,
    #[serde(default)]
    seed_idle_minutes: Option<u32>,
    #[serde(default)]
    seed_hours: Option<u32>,
    #[serde(default)]
    torrent_trackers: Option<Vec<String>>,
    #[serde(default)]
    torrent_dir: Option<String>,
    /// The folder watched for `.torrent` files; empty watches none.
    #[serde(default)]
    torrent_watch_dir: Option<String>,
    #[serde(default)]
    torrent_leave_out: Option<Vec<String>>,
    #[serde(default)]
    keep_server_date: Option<bool>,
    #[serde(default)]
    mark_downloads: Option<bool>,
    #[serde(default)]
    keep_statistics: Option<bool>,
    #[serde(default)]
    forget_finished_after_days: Option<u32>,
    #[serde(default)]
    performance: Option<Performance>,
    #[serde(default)]
    write_buffer_kib: Option<usize>,
    #[serde(default)]
    retries: Option<u32>,
    #[serde(default)]
    retry_wait_secs: Option<u64>,
    #[serde(default)]
    idle_timeout_secs: Option<u64>,
    #[serde(default)]
    connect_timeout_secs: Option<u64>,
    #[serde(default)]
    continue_at_start: Option<bool>,
    #[serde(default)]
    retry_failed: Option<bool>,
    #[serde(default)]
    user_agent: Option<String>,
    /// Every saved sign-in: one left out is forgotten. A `password` left out keeps the one saved for
    /// that site and user, since passwords are never sent back.
    #[serde(default)]
    sign_ins: Option<Vec<SignInBody>>,
    /// Every certificate allowed for a server: one left out is refused again.
    #[serde(default)]
    allowed_certificates: Option<Vec<reidm_core::AllowedCertificate>>,
    /// The whole proxy. Without `password`, the one already set is kept; `""` removes it.
    #[serde(default)]
    proxy: Option<Proxy>,
    #[serde(default)]
    keep_awake: Option<bool>,
    #[serde(default)]
    keep_awake_seeding: Option<bool>,
    #[serde(default)]
    min_free_space_mib: Option<u64>,
    /// Serve other download managers' extensions (registers or removes their hosts).
    #[serde(default)]
    other_extensions: Option<bool>,
    #[serde(default)]
    aria2_rpc: Option<bool>,
    #[serde(default)]
    aria2_port: Option<u16>,
    #[serde(default)]
    aria2_secret: Option<String>,
    #[serde(default)]
    aria2_web_pages: Option<bool>,
    #[serde(default)]
    click_n_load: Option<bool>,
    #[serde(default)]
    video_subtitles: Option<String>,
    #[serde(default)]
    video_auto_subtitles: Option<bool>,
    #[serde(default)]
    video_embed_subtitles: Option<bool>,
    #[serde(default)]
    video_sponsorblock: Option<bool>,
    #[serde(default)]
    video_default: Option<reidm_core::VideoDefault>,
    #[serde(default)]
    video_metadata: Option<bool>,
    #[serde(default)]
    video_name: Option<String>,
    #[serde(default)]
    ytdlp_nightly: Option<bool>,
    #[serde(default)]
    video_cookie_file: Option<String>,
    #[serde(default)]
    extract_archives: Option<bool>,
    #[serde(default)]
    extract_then_trash: Option<bool>,
    /// Passwords for archives, to those there are; they are never sent back.
    #[serde(default)]
    archive_passwords_add: Vec<String>,
    /// Forget the ones there are (before adding).
    #[serde(default)]
    archive_passwords_forget: bool,
    /// The program run for each finished download, by its full path; empty for none.
    #[serde(default)]
    run_after: Option<String>,
    #[serde(default)]
    run_after_args: Option<Vec<String>>,
    #[serde(default)]
    remote_access: Option<bool>,
    #[serde(default)]
    remote_port: Option<u16>,
    /// A new password for remote control: at least 8 characters. Stored only as a hash.
    #[serde(default)]
    remote_password: Option<String>,
    /// Every named queue besides *Download Later*: one left out is deleted.
    #[serde(default)]
    queues: Option<Vec<reidm_core::QueueDef>>,
    /// Every category of the user's own: one left out is no more.
    #[serde(default)]
    categories: Option<Vec<reidm_core::category::OwnCategory>>,
    /// Further types for reIDM's categories.
    #[serde(default)]
    category_types: Option<std::collections::BTreeMap<Category, Vec<String>>>,
    #[serde(default)]
    rules: Option<Vec<reidm_core::rules::Rule>>,
    /// Every RSS feed: one left out is deleted.
    #[serde(default)]
    feeds: Option<Vec<reidm_core::feeds::FeedDef>>,
    /// Every debrid account: one left out is deleted. A `token` left out or empty keeps the one
    /// saved for that service, since tokens are never sent back.
    #[serde(default)]
    debrid: Option<Vec<DebridBody>>,
    #[serde(default)]
    browser_cookies: Option<reidm_core::CookiePolicy>,
    #[serde(default)]
    pause_when_metered: Option<bool>,
    #[serde(default)]
    data_quota_mib: Option<u64>,
    #[serde(default)]
    data_quota_per: Option<reidm_core::QuotaPer>,
}

#[derive(Deserialize)]
struct SignInBody {
    site: String,
    user: String,
    #[serde(default)]
    password: Option<String>,
}

/// The sign-ins as sent, each without a password given the one saved for it. Site and user must
/// be the same: a password never goes along to another.
fn with_saved_passwords(list: Vec<SignInBody>, saved: &[reidm_core::SignIn]) -> Result<Vec<reidm_core::SignIn>, String> {
    list.into_iter()
        .map(|b| {
            let site = reidm_core::signin::site(&b.site).map_err(|e| format!("{e:#}"))?;
            let user = b.user.trim().to_string();
            let password = match b.password.filter(|p| !p.is_empty()) {
                Some(p) => p,
                None => saved.iter().find(|s| s.site == site && s.user == user).map(|s| s.password.clone()).ok_or(format!("give the password of {user} at {site}"))?,
            };
            Ok(reidm_core::SignIn { site, user, password })
        })
        .collect()
}

#[derive(Deserialize)]
struct DebridBody {
    service: reidm_core::debrid::Service,
    #[serde(default)]
    token: Option<String>,
    #[serde(default = "reidm_yes")]
    enabled: bool,
    #[serde(default)]
    endpoint: Option<String>,
}

fn reidm_yes() -> bool {
    true
}

/// The folders, as the window's Folders tab and the extension's dialog show them: each
/// category's folder in effect, which ones the user chose, and the temporary folder.
fn folders_json(app: &App) -> serde_json::Value {
    let s = app.mgr.settings();
    let dirs: serde_json::Map<String, serde_json::Value> = s.kinds().map(|k| (k.name().to_string(), s.folder_of(k).to_string_lossy().into_owned().into())).collect();
    let custom: Vec<&str> = s.category_dirs.keys().map(|c| c.name()).collect();
    let types: serde_json::Map<String, serde_json::Value> = s.kinds().map(|k| (k.name().to_string(), s.types_of(k).into())).collect();
    serde_json::json!({
        "sort": s.sort_by_category,
        "dirs": dirs,
        "custom": custom,
        "types": types,
        // Those that name a folder or are an exception, for the browser's dialog to say where a file goes.
        "rules": s.rules.iter().map(|r| serde_json::json!({ "site": r.site, "name": r.name, "dir": s.folder_by_rule(r) })).collect::<Vec<_>>(),
        "temp_dir": app.mgr.temp_dir().to_string_lossy(),
        "temp_custom": s.temp_dir.is_some(),
    })
}

/// What the daemon is actually able to offer right now.
async fn status(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let ext = app.ext.lock().unwrap_or_else(|p| p.into_inner()).clone().map(|e| {
        serde_json::json!({
            "seconds_ago": e.at.elapsed().map(|d| d.as_secs()).unwrap_or(0),
            "version": e.version,
            "browser": e.browser,
        })
    });
    // Asks the file system: off the async workers, in case a drive is slow to answer.
    let mgr = app.mgr.clone();
    let free: Vec<serde_json::Value> = blocking(move || mgr.free_space())
        .await
        .into_iter()
        .map(|(path, free)| serde_json::json!({ "path": path.to_string_lossy(), "free": free }))
        .collect();
    Json(serde_json::json!({
        "ui_port": app.port,
        "platform": std::env::consts::OS,
        "version": env!("CARGO_PKG_VERSION"),
        "extension": ext,
        "refresh_armed": app.mgr.refresh_armed(),
        "extension_dir": crate::install::extension_dir().map(|p| p.to_string_lossy().into_owned()),
        // What the user should know about the list's storage: a damaged file restored from its
        // backup, saves that are failing.
        "warnings": app.mgr.warnings(),
        // For the status bar: the download folder's drive and the temporary folder's.
        "free_space": free,
        "when_done": when_done_json(&app.mgr),
        // The service is stopping because everything is done: a window should quit too.
        "exiting": app.exiting.load(Ordering::SeqCst),
        // Goes up each time something asks for the window: the window comes forward.
        "show": app.show.load(Ordering::SeqCst),
        // Lists of links waiting in *Links from the browser*.
        "offers": app.offers.lock().unwrap_or_else(|p| p.into_inner()).count(),
        // aria2 RPC and Click'n'Load: on or off, and why not when they should be on.
        "listeners": app.listeners.status(),
        // Why downloads are held (a metered connection, a used-up data quota), if they are.
        "hold": app.mgr.hold(),
    }))
    .into_response()
}

fn when_done_json(mgr: &Manager) -> serde_json::Value {
    let (action, fires_at) = mgr.when_done();
    serde_json::json!({ "action": action, "fires_at": fires_at })
}

/// What happens when every download is done, and the countdown to it.
async fn when_done(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    Json(when_done_json(&app.mgr)).into_response()
}

#[derive(Deserialize)]
struct WhenDoneBody {
    action: String,
}

/// Choose what happens when every download is done (`none` for nothing). Not saved: it lasts
/// until the service stops.
async fn set_when_done(State(app): State<App>, h: HeaderMap, Json(b): Json<WhenDoneBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let Some(action) = WhenDone::from_name(&b.action) else {
        return (StatusCode::BAD_REQUEST, format!("{:?} is not something reIDM can do when downloads are done: use none, exit, sleep, hibernate or shutdown", b.action)).into_response();
    };
    app.mgr.set_when_done(action);
    Json(when_done_json(&app.mgr)).into_response()
}

/// Cancel the countdown, and the action with it.
async fn cancel_when_done(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    app.mgr.set_when_done(WhenDone::None);
    Json(when_done_json(&app.mgr)).into_response()
}

async fn settings(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let s = app.mgr.settings();
    let debrid_shown: Vec<serde_json::Value> = s.debrid.iter().map(|a| serde_json::json!({ "service": a.service, "enabled": a.enabled, "endpoint": a.endpoint, "token_set": !a.token.is_empty() })).collect();
    let mut out = serde_json::json!({
        "default_dir": s.default_dir.to_string_lossy(),
        "connections": s.connections,
        "max_concurrent": s.max_concurrent,
        "speed_limit": s.speed_limit,
        "limit_enabled": s.limit_enabled,
        "schedule": s.schedule,
        "folders": folders_json(&app),
        "seed_ratio": s.seed_ratio,
        "upload_limit": s.upload_limit,
        "torrent_port": s.torrent_port,
        "torrent_dht": s.torrent_dht,
        "performance": s.performance,
        // What each preset sets, so the window shows the numbers without keeping its own copy.
        "profiles": profiles_json(),
        "write_buffer_kib": s.write_buffer_kib,
        "retries": s.retries,
        "retry_wait_secs": s.retry_wait_secs,
        "idle_timeout_secs": s.idle_timeout_secs,
        "connect_timeout_secs": s.connect_timeout_secs,
        "proxy": proxy_json(&s.proxy),
        "keep_awake": s.keep_awake,
        "keep_awake_seeding": s.keep_awake_seeding,
        "min_free_space_mib": s.min_free_space_mib,
        "other_extensions": s.other_extensions,
        "aria2_rpc": s.aria2_rpc,
        "aria2_port": s.aria2_port,
        // The token the window shows to copy into a front-end; this API needs the token anyway.
        "aria2_secret": s.aria2_secret,
        "aria2_web_pages": s.aria2_web_pages,
        "click_n_load": s.click_n_load,
        "video_subtitles": s.video_subtitles,
        "video_auto_subtitles": s.video_auto_subtitles,
        "video_sponsorblock": s.video_sponsorblock,
        "video_metadata": s.video_metadata,
        "extract_archives": s.extract_archives,
        "remote_access": s.remote_access,
        "remote_port": s.remote_port,
        // Whether a password is set: never the password, nor its hash.
        "remote_password_set": !s.remote_password_hash.is_empty(),
        "queues": s.queues,
        "rules": s.rules,
        "feeds": s.feeds,
        // The accounts without their tokens: only whether one is saved.
        "debrid": debrid_shown,
        // Whether 7z and RAR can be extracted here.
        "seven_zip": reidm_core::extract::find_seven_zip().map(|p| p.to_string_lossy().into_owned()),
    });
    out["categories"] = serde_json::json!(s.categories);
    out["category_types"] = serde_json::json!(s.category_types);
    out["video_embed_subtitles"] = s.video_embed_subtitles.into();
    out["video_name"] = s.video_name.clone().into();
    out["ytdlp_nightly"] = s.ytdlp_nightly.into();
    // Beyond what one `json!` can nest.
    out["browser_cookies"] = serde_json::to_value(&s.browser_cookies).unwrap_or_default();
    out["torrent_watch_dir"] = s.torrent_watch_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default().into();
    out["torrent_leave_out"] = serde_json::json!(s.torrent_leave_out);
    out["run_after"] = s.run_after.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default().into();
    out["run_after_args"] = serde_json::json!(s.run_after_args);
    out["if_exists"] = serde_json::json!(s.if_exists);
    out["keep_server_date"] = s.keep_server_date.into();
    out["mark_downloads"] = s.mark_downloads.into();
    out["user_agent"] = s.user_agent.clone().into();
    // Never the passwords: a sign-in that is here has one.
    out["sign_ins"] = s.sign_ins.iter().map(|a| serde_json::json!({ "site": a.site, "user": a.user })).collect();
    out["retry_failed"] = s.retry_failed.into();
    out["allowed_certificates"] = serde_json::json!(s.allowed_certificates);
    out["torrents"] = s.torrents.into();
    out["seed_idle_minutes"] = s.seed_idle_minutes.into();
    out["seed_hours"] = s.seed_hours.into();
    out["torrent_trackers"] = serde_json::json!(s.torrent_trackers);
    out["torrent_dir"] = s.torrent_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default().into();
    out["extract_then_trash"] = s.extract_then_trash.into();
    // How many, never which.
    out["archive_passwords"] = s.archive_passwords.len().into();
    out["continue_at_start"] = s.continue_at_start.into();
    out["keep_statistics"] = s.keep_statistics.into();
    out["forget_finished_after_days"] = s.forget_finished_after_days.into();
    out["video_default"] = serde_json::to_value(&s.video_default).unwrap_or_default();
    out["video_cookie_file"] = s.video_cookie_file.as_ref().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default().into();
    out["pause_when_metered"] = s.pause_when_metered.into();
    out["data_quota_mib"] = s.data_quota_mib.into();
    out["data_quota_per"] = serde_json::to_value(s.data_quota_per).unwrap_or_default();
    Json(out).into_response()
}

/// The proxy as the API shows it: the password is never sent back, only whether there is one.
fn proxy_json(p: &Proxy) -> serde_json::Value {
    let (shown, set) = p.without_password();
    let mut v = serde_json::to_value(shown).unwrap_or_default();
    v["password_set"] = set.into();
    v["only"] = serde_json::json!(p.only);
    v
}

fn profiles_json() -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for p in [Performance::Light, Performance::Balanced, Performance::Maximum] {
        if let Some(pr) = p.profile() {
            let name = serde_json::to_value(p).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            m.insert(
                name,
                serde_json::json!({ "connections": pr.connections, "max_concurrent": pr.max_concurrent, "write_buffer_kib": pr.write_buffer_kib, "torrent_peers": pr.torrent_peers }),
            );
        }
    }
    m.into()
}

async fn set_settings(State(app): State<App>, h: HeaderMap, Json(b): Json<SettingsBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let dir = b.default_dir.map(std::path::PathBuf::from).filter(|d| !d.as_os_str().is_empty());
    let remote_password_hash = match b.remote_password.as_deref().map(str::trim) {
        Some(p) if p.chars().count() < 8 => return (StatusCode::BAD_REQUEST, "a remote control password is at least 8 characters").into_response(),
        Some(p) => {
            let p = p.to_string();
            Some(blocking(move || crate::remote::hash_password(&p)).await)
        }
        None => None,
    };
    let sign_ins = match b.sign_ins.map(|l| with_saved_passwords(l, &app.mgr.settings().sign_ins)).transpose() {
        Ok(l) => l,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    let archive_passwords = (b.archive_passwords_forget || !b.archive_passwords_add.is_empty()).then(|| {
        let had = if b.archive_passwords_forget { Vec::new() } else { app.mgr.settings().archive_passwords };
        had.into_iter().chain(b.archive_passwords_add).collect()
    });
    let patch = SettingsPatch {
        archive_passwords,
        run_after: b.run_after.map(|p| std::path::PathBuf::from(p.trim())),
        run_after_args: b.run_after_args,
        default_dir: dir,
        connections: b.connections,
        max_concurrent: b.max_concurrent,
        speed_limit: b.speed_limit,
        limit_enabled: b.limit_enabled,
        schedule: b.schedule,
        sort_by_category: b.sort_by_category,
        category_dirs: b.category_dirs.map(|m| m.into_iter().filter(|(_, d)| !d.trim().is_empty()).map(|(c, d)| (c, std::path::PathBuf::from(d.trim()))).collect()),
        temp_dir: b.temp_dir.map(|d| std::path::PathBuf::from(d.trim())),
        if_exists: b.if_exists,
        seed_ratio: b.seed_ratio,
        upload_limit: b.upload_limit,
        torrent_port: b.torrent_port,
        torrent_dht: b.torrent_dht,
        torrents: b.torrents,
        seed_idle_minutes: b.seed_idle_minutes,
        seed_hours: b.seed_hours,
        torrent_trackers: b.torrent_trackers,
        torrent_dir: b.torrent_dir.map(|d| std::path::PathBuf::from(d.trim())),
        torrent_watch_dir: b.torrent_watch_dir.map(|d| std::path::PathBuf::from(d.trim())),
        torrent_leave_out: b.torrent_leave_out,
        keep_server_date: b.keep_server_date,
        mark_downloads: b.mark_downloads,
        keep_statistics: b.keep_statistics,
        forget_finished_after_days: b.forget_finished_after_days,
        performance: b.performance,
        write_buffer_kib: b.write_buffer_kib,
        retries: b.retries,
        retry_wait_secs: b.retry_wait_secs,
        idle_timeout_secs: b.idle_timeout_secs,
        connect_timeout_secs: b.connect_timeout_secs,
        continue_at_start: b.continue_at_start,
        retry_failed: b.retry_failed,
        proxy: b.proxy,
        user_agent: b.user_agent,
        sign_ins,
        allowed_certificates: b.allowed_certificates,
        keep_awake: b.keep_awake,
        keep_awake_seeding: b.keep_awake_seeding,
        min_free_space_mib: b.min_free_space_mib,
        other_extensions: b.other_extensions,
        aria2_rpc: b.aria2_rpc,
        aria2_port: b.aria2_port,
        aria2_secret: b.aria2_secret,
        aria2_web_pages: b.aria2_web_pages,
        click_n_load: b.click_n_load,
        video_subtitles: b.video_subtitles,
        video_auto_subtitles: b.video_auto_subtitles,
        video_embed_subtitles: b.video_embed_subtitles,
        video_sponsorblock: b.video_sponsorblock,
        video_default: b.video_default,
        video_metadata: b.video_metadata,
        video_name: b.video_name,
        ytdlp_nightly: b.ytdlp_nightly,
        video_cookie_file: b.video_cookie_file.map(|f| std::path::PathBuf::from(f.trim())),
        extract_archives: b.extract_archives,
        extract_then_trash: b.extract_then_trash,
        remote_access: b.remote_access,
        remote_port: b.remote_port,
        remote_password_hash,
        queues: b.queues,
        categories: b.categories,
        category_types: b.category_types,
        rules: b.rules,
        feeds: b.feeds,
        debrid: match b.debrid {
            None => None,
            Some(list) => {
                let saved = app.mgr.settings().debrid;
                let mut out = Vec::new();
                for d in list {
                    let token = match d.token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                        Some(t) => t,
                        None => match saved.iter().find(|a| a.service == d.service) {
                            Some(a) => a.token.clone(),
                            None => return (StatusCode::BAD_REQUEST, format!("give the {} token", d.service.name())).into_response(),
                        },
                    };
                    out.push(reidm_core::debrid::Account { service: d.service, token, enabled: d.enabled, endpoint: d.endpoint.filter(|e| !e.trim().is_empty()) });
                }
                Some(out)
            }
        },
        browser_cookies: b.browser_cookies,
        pause_when_metered: b.pause_when_metered,
        data_quota_mib: b.data_quota_mib,
        data_quota_per: b.data_quota_per,
    };
    let other = b.other_extensions;
    let listening = [
        patch.aria2_rpc.is_some(),
        patch.aria2_port.is_some(),
        patch.aria2_secret.is_some(),
        patch.aria2_web_pages.is_some(),
        patch.click_n_load.is_some(),
        patch.remote_access.is_some(),
        patch.remote_port.is_some(),
        patch.remote_password_hash.is_some(),
    ]
    .contains(&true);
    let mgr = app.mgr.clone();
    let (r, applied) = blocking(move || {
        let before = serde_json::to_value(mgr.settings()).ok();
        let r = mgr.update_settings(patch);
        let applied = r.is_err() && serde_json::to_value(mgr.settings()).ok() != before;
        (r, applied)
    })
    .await;
    if listening && (r.is_ok() || applied) {
        // Before answering: whoever turned a listener on can use it as soon as this returns.
        app.listeners.apply().await;
    }
    if let (Some(on), true) = (other, r.is_ok() || applied) {
        // Off the request: the registration writes files and, on Windows, runs `reg`.
        std::thread::spawn(move || crate::install::log_changes(crate::install::ensure_other_hosts(on)));
    }
    match r {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        // In effect, but not on disk (a full disk, say): not a refusal of the request, so not a
        // 400 — the caller should say the change will not outlast a restart.
        Err(e) if applied => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct Purge {
    /// Its files go too: to the Trash, or for good with `for_good`.
    #[serde(default)]
    purge: bool,
    #[serde(default)]
    for_good: bool,
}

async fn remove(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Query(q): Query<Purge>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    if !exists(&app.mgr, id).await {
        return not_found(id);
    }
    let what = match (q.purge, q.for_good) {
        (true, true) => "purge-for-good",
        (true, false) => "purge",
        _ => "remove",
    };
    match act_on(&app.mgr, id, what).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

// ── AI models from Hugging Face ─────────────────────────────────────────

#[derive(Deserialize)]
struct ModelBody {
    /// `org/name`, or the model's (or one file's) address.
    model: String,
    /// Shell-style patterns for the files to take; none for reIDM's pick.
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    folder: Option<String>,
    /// Into LM Studio's model folder.
    #[serde(default)]
    lm_studio: bool,
    /// A mirror instead of huggingface.co.
    #[serde(default)]
    endpoint: Option<String>,
    /// For a gated or private model.
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    later: bool,
    /// Only say what would be downloaded.
    #[serde(default)]
    list: bool,
}

/// Download a model's files from the Hub (or a mirror), or list what would be.
async fn add_model(State(app): State<App>, h: HeaderMap, Json(b): Json<ModelBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let endpoint = b.endpoint.as_deref().map(str::trim).filter(|e| !e.is_empty());
    if endpoint.is_some_and(|e| !(e.starts_with("https://") || e.starts_with("http://"))) {
        return (StatusCode::BAD_REQUEST, "the endpoint is an http(s) address").into_response();
    }
    let token = b.token.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if b.list {
        let r = async {
            let m = reidm_core::hf::parse(&b.model)?;
            let files = app.mgr.hf_files(endpoint.unwrap_or(reidm_core::hf::HUB), &m, token).await?;
            let include = if b.include.is_empty() { m.file.clone().into_iter().collect() } else { b.include.clone() };
            let picked: std::collections::HashSet<String> = reidm_core::hf::pick(&files, &include).into_iter().map(|f| f.path.clone()).collect();
            anyhow::Ok(serde_json::json!({ "model": m.repo, "revision": m.revision, "files": files.iter().map(|f| serde_json::json!({ "path": f.path, "size": f.size, "sha256": f.sha256, "picked": picked.contains(&f.path) })).collect::<Vec<_>>() }))
        }
        .await;
        return match r {
            Ok(v) => Json(v).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        };
    }
    let folder = if b.lm_studio {
        match reidm_core::hf::lm_studio_dir() {
            Some(d) => Some(d),
            None => return (StatusCode::BAD_REQUEST, "LM Studio's folder can't be found here").into_response(),
        }
    } else {
        b.folder.filter(|f| !f.trim().is_empty()).map(std::path::PathBuf::from)
    };
    match app.mgr.add_hf_model(&b.model, &b.include, folder, endpoint, token, b.later).await {
        Ok(results) => {
            let results: Vec<serde_json::Value> = results
                .into_iter()
                .map(|(url, r)| match r {
                    Ok(o) => serde_json::json!({ "url": url, "id": o.id, "outcome": o.outcome }),
                    Err(e) => serde_json::json!({ "url": url, "error": format!("{e:#}") }),
                })
                .collect();
            Json(serde_json::json!({ "results": results })).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

// ── look-ups for a quality menu ──────────────────────────────────────────

#[derive(Deserialize)]
struct LookupBody {
    url: String,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    user_agent: Option<String>,
}

/// Start looking a video up; answers its token (or `busy`: two are running already).
async fn start_lookup(State(app): State<App>, h: HeaderMap, Json(b): Json<LookupBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let url = b.url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return (StatusCode::BAD_REQUEST, "a look-up needs an http(s) address").into_response();
    }
    let req = Request { url, referer: b.referer.filter(|r| !r.is_empty()), cookie: b.cookie.filter(|c| !c.is_empty()), user_agent: b.user_agent.filter(|u| !u.is_empty()), ..Default::default() };
    match app.lookups.start(app.mgr.clone(), req) {
        Some(token) => Json(serde_json::json!({ "state": "pending", "token": token })).into_response(),
        None => Json(serde_json::json!({ "state": "busy" })).into_response(),
    }
}

/// Where a look-up is.
async fn lookup_state(State(app): State<App>, h: HeaderMap, Path(token): Path<String>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match app.lookups.get(&token) {
        Some(v) => Json(v).into_response(),
        None => Json(serde_json::json!({ "state": "gone" })).into_response(),
    }
}

#[derive(Deserialize)]
struct PickBody {
    index: usize,
    #[serde(default)]
    later: bool,
}

/// Download one of a look-up's choices.
async fn pick_lookup(State(app): State<App>, h: HeaderMap, Path(token): Path<String>, Json(b): Json<PickBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let (lookups, mgr) = (app.lookups.clone(), app.mgr.clone());
    match blocking(move || lookups.pick(&mgr, &token, b.index, b.later)).await {
        Ok(o) => Json(serde_json::json!({ "ok": true, "id": o.id, "outcome": o.outcome })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "error": e }))).into_response(),
    }
}

// ── what reIDM learnt about servers ─────────────────────────────────────

/// How many connections each server allows, as learnt from its refusals.
/// The programs videos and galleries are fetched with: whose copy, which version, and how the last
/// look for a newer one went.
async fn tools(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    // Before the list: an update that ends in between is then asked about once more.
    let updating = app.mgr.video_tools_updating();
    Json(serde_json::json!({ "updating": updating, "tools": app.mgr.video_tools().await })).into_response()
}

/// Get the newest of them. Answers at once: `GET /api/tools` says when it is done, and how it went.
async fn update_tools(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let mgr = app.mgr.clone();
    // Marked as at work before the answer, so that whoever asks next sees it.
    if let Some(work) = mgr.update_video_tools() {
        tokio::spawn(work);
    }
    (StatusCode::ACCEPTED, Json(serde_json::json!({ "updating": true }))).into_response()
}

async fn host_limits(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let hosts: Vec<serde_json::Value> = app.mgr.host_limits().into_iter().map(|(host, l)| serde_json::json!({ "host": host, "connections": l.connections, "learnt": l.learnt })).collect();
    Json(serde_json::json!({ "hosts": hosts })).into_response()
}

/// Forget one server's learnt limit, or every server's.
async fn forget_hosts(State(app): State<App>, h: HeaderMap, Query(q): Query<ForgetHost>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let n = app.mgr.forget_host_limit(q.host.as_deref());
    Json(serde_json::json!({ "forgotten": n })).into_response()
}

#[derive(Deserialize)]
struct ForgetHost {
    #[serde(default)]
    host: Option<String>,
}

// ── links to pick from, and the window ──────────────────────────────────

/// Keep a list of links for the user to pick from in the window (sent by `reidm-host` for
/// another download manager's extension). Nothing is downloaded yet.
async fn add_offer(State(app): State<App>, h: HeaderMap, Json(b): Json<crate::offers::New>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let n = b.items.len();
    let r = app.offers.lock().unwrap_or_else(|p| p.into_inner()).add(b);
    match r {
        Ok(id) => {
            tracing::info!("{n} links wait in Links from the browser");
            Json(serde_json::json!({ "ok": true, "id": id, "count": n })).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "error": e }))).into_response(),
    }
}

/// The lists waiting, without their cookies.
async fn list_offers(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let lists = app.offers.lock().unwrap_or_else(|p| p.into_inner()).list();
    Json(serde_json::json!({ "offers": lists })).into_response()
}

#[derive(Deserialize)]
struct TakeBody {
    /// The links to download, by their place in the list; all of them when missing.
    #[serde(default)]
    indices: Option<Vec<usize>>,
    #[serde(default)]
    later: bool,
    #[serde(default)]
    dir: Option<String>,
}

/// Download the chosen links of one list, each with the cookies and referrer it came with.
/// The list is gone afterwards, whatever was chosen.
async fn take_offer(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>, Json(b): Json<TakeBody>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    let taken = app.offers.lock().unwrap_or_else(|p| p.into_inner()).take(id, b.indices.as_deref());
    let Some((items, user_agent)) = taken else {
        return (StatusCode::NOT_FOUND, format!("list {id} is no longer waiting")).into_response();
    };
    let dir = b.dir.filter(|d| !d.trim().is_empty()).map(std::path::PathBuf::from);
    let reqs: Vec<Request> = items
        .into_iter()
        .map(|i| Request {
            url: i.url.trim().to_string(),
            filename: i.filename.filter(|f| !f.trim().is_empty()),
            referer: i.referer.filter(|r| !r.is_empty()),
            cookie: i.cookie.filter(|c| !c.is_empty()),
            user_agent: user_agent.clone(),
            dir: dir.clone(),
            ..Default::default()
        })
        .map(|r| app.mgr.pasted(r))
        .collect();
    let (mgr, later) = (app.mgr.clone(), b.later);
    let results: Vec<serde_json::Value> = blocking(move || mgr.add_many_with(reqs, AddOptions { later, ..Default::default() }))
        .await
        .into_iter()
        .map(|(url, r)| match r {
            Ok(o) => serde_json::json!({ "url": url, "id": o.id, "outcome": o.outcome }),
            Err(e) => serde_json::json!({ "url": url, "error": format!("{e:#}") }),
        })
        .collect();
    Json(serde_json::json!({ "results": results })).into_response()
}

async fn drop_offer(State(app): State<App>, h: HeaderMap, Path(id): Path<u64>) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    match app.offers.lock().unwrap_or_else(|p| p.into_inner()).take(id, Some(&[])) {
        Some(_) => StatusCode::NO_CONTENT.into_response(),
        None => (StatusCode::NOT_FOUND, format!("list {id} is no longer waiting")).into_response(),
    }
}

/// How recently a window must have asked for the list to count as open: it asks every few
/// seconds even when hidden in the tray.
const WINDOW_GONE_AFTER: Duration = Duration::from_secs(15);

/// Ask the window to come forward. Answers whether one is open; if none is, starting one is
/// the caller's to do.
async fn show_window(State(app): State<App>, h: HeaderMap) -> Response {
    if let Err(c) = guard(&app, &h, true) {
        return c.into_response();
    }
    app.show.fetch_add(1, Ordering::SeqCst);
    let open = app.window_seen.lock().unwrap_or_else(|p| p.into_inner()).is_some_and(|t| t.elapsed() < WINDOW_GONE_AFTER);
    Json(serde_json::json!({ "ok": true, "window": open })).into_response()
}

/// Publish the API token so a *local, same-user* client (the desktop GUI) can authenticate without
/// scraping the page. The file lives in the daemon's own data directory, which that client could
/// already read and write, so this grants no new access. Mode 0600 keeps other users out.
fn write_token_file(dir: &std::path::Path, token: &str) {
    let path = dir.join("api-token");
    let tmp = dir.join("api-token.tmp");
    // Remove any leftover temp file first so create_new applies 0o600 rather than keeping stale
    // permissions from an earlier crash.
    let _ = std::fs::remove_file(&tmp);
    let file = {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        o.open(&tmp)
    };
    let Ok(mut f) = file else { return };
    use std::io::Write as _;
    if f.write_all(token.as_bytes()).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    drop(f);
    let _ = std::fs::rename(&tmp, &path);
}

/// Remove the token file on shutdown so a stale token is never trusted by a later client.
fn clear_token_file(dir: &std::path::Path) {
    let _ = std::fs::remove_file(dir.join("api-token"));
}

/// Every route, with its body limit.
pub fn router(app: App) -> Router {
    let big = |n| DefaultBodyLimit::max(n);
    Router::new()
        .route("/", get(index))
        .route("/api/page-ticket", post(page_ticket))
        .route("/api/page-token", post(page_token))
        .route("/api/downloads", get(list).post(add).layer(big(TORRENT_BODY)))
        .route("/api/downloads/rows", get(rows))
        .route("/api/downloads/bulk", post(bulk).layer(big(BATCH_BODY)))
        .route("/api/downloads/batch", post(add_batch).layer(big(BATCH_BODY)))
        .route("/api/metalink", post(add_metalink).layer(big(BATCH_BODY)))
        .route("/api/downloads/{id}", get(get_one).delete(remove))
        .route("/play/{code}/{name}", get(crate::play::serve))
        .route("/api/downloads/{id}/play", post(play))
        .route("/api/downloads/{id}/refresh", post(refresh))
        .route("/api/downloads/{id}/move", post(move_one))
        .route("/api/downloads/{id}/verify", post(verify))
        .route("/api/downloads/{id}/limit", post(set_limit))
        .route("/api/downloads/{id}/extract", post(extract))
        .route("/api/downloads/{id}/files", post(set_files))
        .route("/api/downloads/{id}/existing", post(answer_existing))
        .route("/api/downloads/{id}/headers", get(headers_of).post(set_headers))
        .route("/api/downloads/{id}/connections", post(set_connections))
        .route("/api/downloads/{id}/{what}", post(act))
        .route("/api/queue/{what}", post(queue))
        .route("/api/queues", get(queues))
        .route("/api/galleries", post(gallery))
        .route("/api/stats", get(stats).delete(stats))
        .route("/api/debrid", get(debrid))
        .route("/api/debrid/check", post(debrid_check))
        .route("/api/debrid/unrestrict", post(debrid_unrestrict))
        .route("/api/feeds", get(feeds))
        .route("/api/feeds/preview", post(feed_preview))
        .route("/api/feeds/{id}/check", post(feed_check))
        .route("/api/queues/{id}/{what}", post(queue_by_id))
        .route("/api/downloads/{id}/queue", post(set_queue))
        .route("/api/refresh-capture/cancel", post(refresh_cancel))
        .route("/api/export", get(export))
        .route("/api/backup", post(back_up))
        .route("/api/restore", post(restore))
        .route("/api/import", post(import).layer(big(LIST_BODY)))
        .route("/api/settings", get(settings).post(set_settings))
        .route("/api/status", get(status))
        .route("/api/shutdown", post(shutdown))
        .route("/api/when-done", get(when_done).post(set_when_done))
        .route("/api/when-done/cancel", post(cancel_when_done))
        .route("/api/media/playlist", post(media_playlist))
        .route("/api/media/info", post(media_info))
        .route("/api/media/name", post(media_name))
        .route("/api/media/lookup", post(start_lookup))
        .route("/api/media/lookup/{token}", get(lookup_state).post(lookup_state))
        .route("/api/media/lookup/{token}/pick", post(pick_lookup))
        .route("/api/certificate", post(certificate))
        .route("/api/torrent/inspect", post(torrent_inspect).layer(big(TORRENT_BODY)))
        .route("/api/grab", post(grab))
        .route("/api/folder", post(list_folder))
        .route("/api/offers", get(list_offers).post(add_offer).layer(big(BATCH_BODY)))
        .route("/api/offers/{id}", axum::routing::delete(drop_offer))
        .route("/api/offers/{id}/take", post(take_offer))
        .route("/api/window/show", post(show_window))
        .route("/api/tools", get(tools))
        .route("/api/tools/update", post(update_tools))
        .route("/api/hosts", get(host_limits).delete(forget_hosts))
        .route("/api/models/huggingface", post(add_model))
        .route("/ext/ping", get(ext_ping).options(ext_preflight))
        .route("/ext/add", post(ext_add).options(ext_preflight))
        .route("/ext/look", post(ext_look).options(ext_preflight))
        .route("/ext/add-batch", post(ext_add_batch).options(ext_preflight).layer(big(BATCH_BODY)))
        .layer(DefaultBodyLimit::max(SMALL_BODY))
        .layer(axum::middleware::from_fn(explain_too_large))
        .with_state(app)
}

/// axum answers an oversized body with a bare `413`. Say what happened instead, in the shape
/// each caller reads: JSON for the extension, text for the API.
async fn explain_too_large(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let ext = req.uri().path().starts_with("/ext/");
    let r = next.run(req).await;
    if r.status() != StatusCode::PAYLOAD_TOO_LARGE {
        return r;
    }
    let msg = "the request is larger than reIDM accepts for this call; send fewer items at once";
    if ext {
        (StatusCode::PAYLOAD_TOO_LARGE, Json(serde_json::json!({ "ok": false, "error": msg }))).into_response()
    } else {
        (StatusCode::PAYLOAD_TOO_LARGE, msg).into_response()
    }
}

/// Serve the API on a port the caller has already taken. Publishes the token, and removes it
/// again when the service stops: on `POST /api/shutdown`, or when `shutdown` is set.
pub async fn serve(l: tokio::net::TcpListener, app: App) -> anyhow::Result<()> {
    let data_dir = app.mgr.data_dir().to_path_buf();
    write_token_file(&data_dir, &app.token);
    let mut stop = app.shutdown.subscribe();
    let port = app.port;
    tracing::info!("web UI at http://127.0.0.1:{port}/");
    let r = axum::serve(l, router(app))
        .with_graceful_shutdown(async move {
            let _ = stop.wait_for(|s| *s).await;
        })
        .await;
    clear_token_file(&data_dir);
    r?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    struct Server {
        base: String,
        port: u16,
        token: String,
        stop: Arc<tokio::sync::watch::Sender<bool>>,
        dir: std::path::PathBuf,
        mgr: Manager,
        app: App,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.stop.send(true);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A service on an ephemeral port over a data folder holding `n` finished downloads, written
    /// straight to `downloads.json` (adding them one by one would take minutes).
    async fn server(name: &str, n: u64) -> Server {
        server_with(name, n, None).await
    }

    /// As `server`, with `downloads.json` replaced by `raw` when given.
    async fn server_with(name: &str, n: u64, raw: Option<&[u8]>) -> Server {
        let dir = std::env::temp_dir().join(format!("reidm-web-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let segs: Vec<serde_json::Value> = (0..8u64).map(|k| serde_json::json!({ "start": k << 20, "end": (k << 20) + 1048575, "done": 1048576, "finished": true })).collect();
        let items: serde_json::Map<String, serde_json::Value> = (1..=n)
            .map(|id| {
                (id.to_string(), serde_json::json!({
                    "id": id,
                    "request": { "url": format!("https://downloads.example.com/releases/v{id}/package-{id}.tar.gz?token=abcdef0123456789"), "referer": "https://example.com/download", "cookie": "session=secret", "user_agent": "Mozilla/5.0 (X11; Linux x86_64) Chrome/141.0.0.0", "filename": null, "dir": null },
                    "path": format!("/home/user/Downloads/package-{id}.tar.gz"),
                    "size": 8388608, "downloaded": 8388608, "status": { "state": "Done" },
                    "segments": segs, "resumable": true, "added": 1_790_000_000u64, "last_try": 1_790_000_100u64, "finished_at": 1_790_000_100u64,
                    "etag": "\"5f3e-abc\"", "last_modified": "Mon, 01 Jan 2026 00:00:00 GMT",
                }))
            })
            .collect();
        let list = serde_json::to_vec(&serde_json::json!({ "next_id": n + 1, "items": items })).unwrap();
        std::fs::write(dir.join("downloads.json"), raw.unwrap_or(&list)).unwrap();
        let mgr = Manager::open(&dir, dir.join("dl"), 2).unwrap();
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (stop, _) = tokio::sync::watch::channel(false);
        let stop = Arc::new(stop);
        let mut app = App::new(mgr.clone(), port, stop.clone());
        app.exit_grace = Duration::from_millis(300);
        let token = app.token.to_string();
        tokio::spawn(serve(l, app.clone()));
        // `serve` writes the token file first; wait until it answers.
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Server { base: format!("http://127.0.0.1:{port}"), port, token, stop, dir, mgr, app }
    }

    impl Server {
        fn get(&self, path: &str) -> reqwest::RequestBuilder {
            reqwest::Client::new().get(format!("{}{path}", self.base)).header("X-Reidm-Token", &self.token)
        }
        fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
            reqwest::Client::new().request(method, format!("{}{path}", self.base)).header("X-Reidm-Token", &self.token)
        }
        fn post(&self, path: &str, body: serde_json::Value) -> reqwest::RequestBuilder {
            reqwest::Client::new().post(format!("{}{path}", self.base)).header("X-Reidm-Token", &self.token).json(&body)
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pasted_video_page_is_the_video_but_a_browsers_download_is_the_file() {
        const PAGE: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        let s = server("video-pages", 0).await;
        // What the list says of the download the call added: its format, and the name asked for.
        let added = |v: serde_json::Value| {
            let id = v["id"].as_u64().or(v["results"][0]["id"].as_u64()).unwrap_or_else(|| panic!("not added: {v}"));
            let it = s.mgr.get(id).unwrap();
            s.mgr.remove(id, true);
            (it.request.media.map(|m| m.format), it.request.filename)
        };
        let post = |path: &'static str, body: serde_json::Value| {
            let r = s.post(path, body);
            async move { r.send().await.unwrap().json::<serde_json::Value>().await.unwrap() }
        };
        let best = Some(reidm_core::media::BEST.to_string());
        for (path, body, format, name) in [
            // Add URL, the clipboard, `reidm add`, a list, the popup and the right-click menu, the grabber.
            ("/api/downloads", serde_json::json!({ "url": PAGE, "later": true }), best.clone(), None),
            ("/api/downloads", serde_json::json!({ "url": "https://cdn.example/film/master.m3u8?t=1", "later": true }), best.clone(), None),
            ("/api/downloads/batch", serde_json::json!({ "urls": [PAGE], "later": true }), best.clone(), None),
            ("/ext/add", serde_json::json!({ "url": PAGE, "filename": "watch", "later": true }), best.clone(), None),
            ("/ext/add-batch", serde_json::json!({ "items": [{ "url": PAGE }], "later": true }), best.clone(), None),
            // Said otherwise.
            ("/api/downloads", serde_json::json!({ "url": PAGE, "later": true, "media": false }), None, None),
            ("/api/downloads", serde_json::json!({ "url": PAGE, "later": true, "filename": "the page.html" }), None, Some("the page.html")),
            ("/api/downloads/batch", serde_json::json!({ "urls": [PAGE], "later": true, "media": false }), None, None),
            ("/api/downloads/batch", serde_json::json!({ "urls": [PAGE], "later": true, "media": { "format": "bestaudio" } }), Some("bestaudio".into()), None),
            ("/api/downloads/batch", serde_json::json!({ "urls": ["https://example.com/a.zip"], "later": true, "media": "720" }), None, None),
            ("/api/downloads", serde_json::json!({ "url": PAGE, "later": true, "media": "mp3" }), Some("bestaudio/best".into()), None),
            ("/api/downloads", serde_json::json!({ "url": "https://example.com/a-lecture", "later": true, "media": true }), best.clone(), None),
            // More than the quality, which may be named, or left as set in Options.
            ("/api/downloads", serde_json::json!({ "url": PAGE, "later": true, "media": { "part": { "from": "1:20" } } }), best.clone(), None),
            ("/api/downloads", serde_json::json!({ "url": PAGE, "later": true, "media": { "quality": "mp3", "part": { "from": 80, "to": "3:05" } } }), Some("bestaudio/best".into()), None),
        ] {
            let got = added(post(path, body.clone()).await);
            assert_eq!((got.0, got.1.as_deref()), (format, name), "{path} {body}");
        }
        let sound = post("/api/downloads", serde_json::json!({ "url": PAGE, "later": true, "media": { "quality": "mp3", "part": { "from": 80, "to": "3:05" } } })).await;
        let media = s.mgr.get(sound["id"].as_u64().unwrap()).unwrap().request.media.unwrap();
        assert_eq!((media.audio.as_deref(), media.part), (Some("mp3"), reidm_core::cut::Part::typed("1:20", "3:05", false).unwrap()));
        // One the browser isn't downloading, looked at all the same: a video's page is still the video.
        let looked = post("/ext/add", serde_json::json!({ "url": PAGE, "later": true, "check": true })).await;
        assert!(s.mgr.get(looked["id"].as_u64().unwrap()).unwrap().request.media.is_some(), "{looked}");
        // The browser is getting a file from there (an answer reIDM can check against): that file.
        let refused = post("/ext/add", serde_json::json!({ "url": "http://127.0.0.1:9/film/master.m3u8", "verify": true })).await;
        assert_eq!(refused["ok"], false, "checked as a file, not handed to yt-dlp: {refused}");
    }

    /// A server that gives nothing to a program calling itself a browser: the extension passes the browser's
    /// name on, which nobody chose, so reIDM may say its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_from_the_browser_is_asked_for_under_reidms_own_name_when_the_browsers_is_refused() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut req = [0u8; 4096];
                let n = s.read(&mut req).unwrap_or(0);
                let ok = !String::from_utf8_lossy(&req[..n]).contains("Mozilla/");
                let _ = write!(s, "HTTP/1.1 {}\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfile", if ok { "200 OK" } else { "403 Forbidden" });
            }
        });
        let s = server("ext-agent", 0).await;
        let r = reqwest::Client::new().post(format!("{}/ext/add", s.base)).json(&serde_json::json!({ "url": format!("http://{at}/a.pdf"), "verify": true, "user_agent": "Mozilla/5.0 (X11) Chrome/150" }));
        let r: serde_json::Value = r.send().await.unwrap().json().await.unwrap();
        assert_eq!(r["ok"], true, "{r}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_is_looked_at_without_being_added() {
        let s = server("ext-look", 0).await;
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = asked.clone();
        // A link that works once.
        let site = axum::Router::new().route("/once.zip", get(move || {
            let first = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            async move { if first { (StatusCode::OK, "the file").into_response() } else { StatusCode::GONE.into_response() } }
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/once.zip", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, site).await.unwrap() });
        let look = |h: Option<(&'static str, &'static str)>| {
            let r = reqwest::Client::new().post(format!("{}/ext/look", s.base)).json(&serde_json::json!({ "url": url, "refuse_html": true }));
            let r = h.into_iter().fold(r, |r, (k, v)| r.header(k, v));
            async move { r.send().await.unwrap() }
        };
        assert_eq!(look(Some(("origin", "https://evil.example"))).await.status(), 403, "no web page may ask");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(look(None).await.json::<serde_json::Value>().await.unwrap(), serde_json::json!({ "ok": true }));
        let no: serde_json::Value = look(None).await.json().await.unwrap();
        assert!(no["ok"] == false && no["error"].as_str().is_some_and(|e| !e.is_empty()), "{no}");
        assert!(s.mgr.list().is_empty(), "nothing is added");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_extension_chooses_among_the_folders_and_queues_it_was_offered() {
        let s = server("ext-choices", 0).await;
        let night = serde_json::json!({ "id": 2, "name": "Night" });
        assert_eq!(s.post("/api/settings", serde_json::json!({ "queues": [night] })).send().await.unwrap().status(), 204);
        let (lately, gone) = (s.dir.join("lately"), s.dir.join("gone"));
        for (i, d) in [&gone, &lately].iter().enumerate() {
            s.post("/api/downloads", serde_json::json!({ "url": format!("http://127.0.0.1:9/{i}.bin"), "later": true, "dir": d })).send().await.unwrap();
        }
        std::fs::remove_dir_all(&gone).unwrap();
        let ping: serde_json::Value = s.get("/ext/ping").send().await.unwrap().json().await.unwrap();
        assert_eq!(ping["queues"], serde_json::json!([night]));
        assert_eq!(ping["recent_folders"], serde_json::json!([{ "id": 1, "dir": lately }, { "id": 2, "dir": gone }]), "the latest first");

        let add = |n: u32, more: serde_json::Value| {
            let mut body = serde_json::json!({ "url": format!("http://127.0.0.1:9/ext-{n}.bin"), "later": true });
            body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let r = reqwest::Client::new().post(format!("{}/ext/add", s.base)).json(&body);
            async move { r.send().await.unwrap().json::<serde_json::Value>().await.unwrap() }
        };
        let item = |v: &serde_json::Value| s.mgr.get(v["id"].as_u64().unwrap_or_else(|| panic!("{v}"))).unwrap();
        let it = item(&add(1, serde_json::json!({ "folder": 1, "queue": 2 })).await);
        assert_eq!((it.path.parent(), it.queue, it.scheduled), (Some(lately.as_path()), Some(2), true));
        let it = item(&add(2, serde_json::json!({ "folder": "Video", "queue": 7 })).await);
        assert!(it.path.parent().unwrap().ends_with("Video"));
        assert_eq!((it.queue, it.scheduled), (None, true), "a queue that is gone: Download Later, not at once");
        // One of the user's own categories is offered as the others are, with its types.
        assert_eq!(s.post("/api/settings", serde_json::json!({ "categories": [{ "name": "CAD", "extensions": ["step", "zip"] }], "rules": [{ "name": "plan", "category": "CAD" }] })).send().await.unwrap().status(), 204);
        let ping: serde_json::Value = s.get("/ext/ping").send().await.unwrap().json().await.unwrap();
        let cad = &ping["folders"]["dirs"]["CAD"];
        assert_eq!((&ping["folders"]["types"]["CAD"], &ping["folders"]["rules"][0]["dir"]), (&serde_json::json!(["step", "zip"]), cad));
        assert!(!ping["folders"]["types"]["Compressed"].as_array().unwrap().contains(&"zip".into()), "one place for each type");
        assert_eq!(item(&add(8, serde_json::json!({ "folder": "CAD" })).await).path.parent(), Some(std::path::Path::new(cad.as_str().unwrap())));
        let said: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!((&said["categories"][0]["name"], &said["category_types"]), (&"CAD".into(), &serde_json::json!({})));
        // Nothing it wasn't offered, and nothing made anew.
        for (n, folder) in [(3, serde_json::json!(9)), (4, serde_json::json!(0)), (5, serde_json::json!("/etc")), (6, serde_json::json!("../Video")), (7, serde_json::json!(2))] {
            let r = add(n, serde_json::json!({ "folder": folder })).await;
            assert_eq!(r["ok"], false, "{folder}: {r}");
        }
        assert!(!gone.exists());
        // The numbers hold when the list moves on.
        s.post("/api/downloads", serde_json::json!({ "url": "http://127.0.0.1:9/new.bin", "later": true, "dir": s.dir.join("newer") })).send().await.unwrap();
        let ping: serde_json::Value = s.get("/ext/ping").send().await.unwrap().json().await.unwrap();
        assert_eq!((ping["recent_folders"][0]["id"].as_u64(), ping["recent_folders"][1]["id"].as_u64()), (Some(3), Some(1)));
        // Many links at once, into a queue.
        let r: serde_json::Value = reqwest::Client::new().post(format!("{}/ext/add-batch", s.base)).json(&serde_json::json!({ "items": [{ "url": "http://127.0.0.1:9/b.bin" }], "queue": 2 })).send().await.unwrap().json().await.unwrap();
        assert_eq!(item(&r["results"][0]).queue, Some(2));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn guesses_sent_all_at_once_get_no_more_tries_than_one_by_one() {
        let s = server("remote-burst", 0).await;
        // A port that was free a moment ago may be another test's by now, whose server would answer
        // every guess: it is remote control only once its sign-in page is there.
        let mut url = None;
        for _ in 0..20 {
            let port = free_port();
            assert_eq!(s.post("/api/settings", serde_json::json!({ "remote_access": true, "remote_port": port, "remote_password": "correct horse battery" })).send().await.unwrap().status(), 204);
            let page = match reqwest::get(format!("http://127.0.0.1:{port}/")).await {
                Ok(r) => r.text().await.unwrap_or_default(),
                Err(_) => continue,
            };
            if page.contains("name=\"password\"") || page.contains("name=password") {
                url = Some(format!("http://127.0.0.1:{port}/login"));
                break;
            }
        }
        let url = url.expect("remote control on some port");
        let c = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let sent: Vec<_> = (0..24).map(|n| tokio::spawn(c.post(&url).form(&[("password", format!("guess {n}"))]).send())).collect();
        let mut looked_at = 0;
        for r in sent {
            match r.await.unwrap().unwrap().status().as_u16() {
                429 => {}
                401 | 200 => looked_at += 1,
                other => panic!("answered {other}, which is no answer to a password"),
            }
        }
        assert_eq!(looked_at, 5, "of 24 at once, only as many as one by one were checked");
        // And the right one waits too.
        assert_eq!(c.post(&url).form(&[("password", "correct horse battery")]).send().await.unwrap().status(), 429);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connections_the_whole_list_and_deleting_for_good_go_through_the_api() {
        let s = server("whole-list", 2).await;
        assert_eq!(s.post("/api/downloads/1/connections", serde_json::json!({ "connections": 4 })).send().await.unwrap().status(), 204);
        assert_eq!(s.post("/api/downloads/1/connections", serde_json::json!({ "connections": 40 })).send().await.unwrap().status(), 400);
        let rows: serde_json::Value = s.get("/api/downloads/rows").send().await.unwrap().json().await.unwrap();
        assert!(rows.to_string().contains("\"max_connections\":4"), "{rows}");

        // The whole list, without its secrets, and back again.
        let list: serde_json::Value = s.get("/api/export?format=reidm").send().await.unwrap().json().await.unwrap();
        assert_eq!((list["format"].as_str(), list["downloads"].as_array().map(Vec::len)), (Some("reidm-list"), Some(2)));
        assert!(!list.to_string().contains("session=secret"), "the cookie stays behind");
        let r: serde_json::Value = s.post("/api/import", list).send().await.unwrap().json().await.unwrap();
        assert_eq!(r["already"], 2);
        assert_eq!(s.post("/api/import", serde_json::json!({ "format": "x", "version": 1, "exported": 0, "downloads": [] })).send().await.unwrap().status(), 400);
        let text = s.get("/api/export").send().await.unwrap().text().await.unwrap();
        assert!(text.contains("package-1.tar.gz") && !text.trim_start().starts_with('{'), "without format: the addresses, as before");

        // Removed and deleted for good, in bulk.
        let r: serde_json::Value = s.post("/api/downloads/bulk", serde_json::json!({ "ids": [2], "action": "purge-for-good" })).send().await.unwrap().json().await.unwrap();
        assert_eq!((r["ok"].as_u64(), r["failed"].as_u64()), (Some(1), Some(0)), "{r}");
        assert_eq!(s.get("/api/downloads/2").send().await.unwrap().status(), 404);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_torrents_files_and_the_torrent_settings_go_through_the_api() {
        let s = server("torrent-files", 1).await;
        // Only a torrent whose files are known can have them chosen again.
        let r = s.post("/api/downloads/1/files", serde_json::json!({ "files": [0] })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.text().await.unwrap().contains("once it has started"));
        assert_eq!(s.post("/api/downloads/9/files", serde_json::json!({ "files": [0] })).send().await.unwrap().status(), 404);
        assert_eq!(s.post("/api/downloads/1/files", serde_json::json!({ "files": "all" })).send().await.unwrap().status(), 422);

        let body = serde_json::json!({ "torrent_watch_dir": " /srv/torrents ", "torrent_leave_out": ["*.nfo", " ", "sample*"] });
        assert_eq!(s.post("/api/settings", body).send().await.unwrap().status(), 204);
        let v: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!((v["torrent_watch_dir"].as_str(), &v["torrent_leave_out"]), (Some("/srv/torrents"), &serde_json::json!(["*.nfo", "sample*"])));
        assert_eq!(s.post("/api/settings", serde_json::json!({ "torrent_watch_dir": "" })).send().await.unwrap().status(), 204);
        let v: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(v["torrent_watch_dir"], "", "none watched");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_torrent_file_goes_into_the_queue_and_folder_asked_for() {
        use base64::Engine;
        let s = server("torrent-queue", 0).await;
        let mut file = b"d4:infod6:lengthi5e4:name5:a.bin12:piece lengthi16384e6:pieces20:".to_vec();
        file.extend([7u8; 20]);
        file.extend(b"ee");
        let data = base64::engine::general_purpose::STANDARD.encode(file);
        assert_eq!(s.post("/api/settings", serde_json::json!({ "queues": [{ "id": 2, "name": "Night" }] })).send().await.unwrap().status(), 204);
        let dir = s.dir.join("films");
        let body = |queue: u32| serde_json::json!({ "url": "", "later": true, "queue": queue, "dir": dir, "torrent": { "data": data } });
        assert_eq!(s.post("/api/downloads", body(7)).send().await.unwrap().status(), 400, "no such queue");
        let r = s.post("/api/downloads", body(2)).send().await.unwrap();
        assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
        let it = &s.mgr.list()[0];
        assert_eq!((it.queue, it.scheduled, it.request.dir.as_deref()), (Some(2), true, Some(dir.as_path())));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn fifty_thousand_downloads_are_served_and_an_unchanged_list_costs_nothing() {
        let s = server("big", 50_000).await;

        let t = Instant::now();
        let r = s.get("/api/downloads").send().await.unwrap();
        assert_eq!(r.status(), 200);
        let tag = r.headers()[header::ETAG].to_str().unwrap().to_string();
        let full = r.bytes().await.unwrap();
        let items: Vec<serde_json::Value> = serde_json::from_slice(&full).unwrap();
        assert_eq!(items.len(), 50_000);
        assert!(items.iter().all(|i| i["request"]["cookie"].is_null()), "cookies never leave the service");
        eprintln!("GET /api/downloads, 50k: {} bytes in {:?}", full.len(), t.elapsed());

        let t = Instant::now();
        let r = s.get("/api/downloads").header(header::IF_NONE_MATCH, &tag).send().await.unwrap();
        assert_eq!(r.status(), 304, "the same list again is a 304");
        assert!(r.bytes().await.unwrap().is_empty());
        eprintln!("GET /api/downloads, 50k, unchanged: 304 in {:?}", t.elapsed());

        let t = Instant::now();
        let r = s.get("/api/downloads/rows").send().await.unwrap();
        assert_eq!(r.status(), 200);
        let v: serde_json::Value = r.json().await.unwrap();
        assert_eq!(v["full"], true);
        assert_eq!(v["rows"].as_array().unwrap().len(), 50_000);
        let rows_len = serde_json::to_vec(&v["rows"]).unwrap().len();
        eprintln!("GET /api/downloads/rows, 50k: {rows_len} bytes in {:?}", t.elapsed());
        assert!(rows_len * 2 < full.len(), "rows {rows_len} vs items {}", full.len());
        let cursor = v["cursor"].as_str().unwrap().to_string();

        let t = Instant::now();
        let r = s.get(&format!("/api/downloads/rows?since={cursor}")).send().await.unwrap();
        assert_eq!(r.status(), 304);
        eprintln!("GET /api/downloads/rows?since, 50k, unchanged: 304 in {:?}", t.elapsed());

        // One change shows up as one row.
        let r = s.post("/api/downloads/7/schedule", serde_json::json!({})).send().await.unwrap();
        assert_eq!(r.status(), 400, "a finished download can't be scheduled: {}", r.text().await.unwrap());
        let r = reqwest::Client::new().delete(format!("{}/api/downloads/9", s.base)).header("X-Reidm-Token", &s.token).send().await.unwrap();
        assert_eq!(r.status(), 204);
        let v: serde_json::Value = s.get(&format!("/api/downloads/rows?since={cursor}")).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["full"], false);
        assert_eq!(v["rows"].as_array().unwrap().len(), 0);
        assert_eq!(v["removed"], serde_json::json!([9]));

        // The full item, for Properties.
        let one: serde_json::Value = s.get("/api/downloads/5").send().await.unwrap().json().await.unwrap();
        assert_eq!(one["segments"].as_array().unwrap().len(), 8);
        assert!(one["request"]["cookie"].is_null());
        assert_eq!(s.get("/api/downloads/9").send().await.unwrap().status(), 404);
    }

    #[tokio::test]
    async fn archive_passwords_are_counted_and_never_shown() {
        let s = server("archive-passwords", 1).await;
        let set = |v: serde_json::Value| s.post("/api/settings", v).send();
        assert_eq!(set(serde_json::json!({ "archive_passwords_add": ["hush one", "hush two"] })).await.unwrap().status(), 204);
        assert_eq!(set(serde_json::json!({ "archive_passwords_add": ["hush one", "hush three"] })).await.unwrap().status(), 204);
        let text = s.get("/api/settings").send().await.unwrap().text().await.unwrap();
        assert!(!text.contains("hush"), "{text}");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["archive_passwords"], 3);
        assert_eq!(set(serde_json::json!({ "archive_passwords_add": ["two\nlines"] })).await.unwrap().status(), 400);
        assert_eq!(set(serde_json::json!({ "archive_passwords_forget": true, "archive_passwords_add": ["hush"] })).await.unwrap().status(), 204);
        let v: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(v["archive_passwords"], 1);
        // Extracting takes a password or nothing, and doesn't repeat a body it can't read.
        let r = s.post("/api/downloads/1/extract", serde_json::json!({ "password": ["hush"] })).send().await.unwrap();
        let (code, said) = (r.status(), r.text().await.unwrap());
        assert!(code == 400 && !said.contains("hush"), "{said}");
    }

    #[tokio::test]
    async fn unknown_downloads_are_reported_not_silently_accepted() {
        let s = server("unknown", 3).await;
        let r = s.post("/api/downloads/999/pause", serde_json::json!({})).send().await.unwrap();
        assert_eq!(r.status(), 404);
        assert!(r.text().await.unwrap().contains("no download #999"));
        let r = reqwest::Client::new().delete(format!("{}/api/downloads/999", s.base)).header("X-Reidm-Token", &s.token).send().await.unwrap();
        assert_eq!(r.status(), 404);

        let r = s.post("/api/downloads/bulk", serde_json::json!({ "ids": [1], "action": "relocate" })).send().await.unwrap();
        assert_eq!(r.status(), 400, "relocate says where to");
        let v: serde_json::Value = s.post("/api/downloads/bulk", serde_json::json!({ "ids": [1, 999], "action": "relocate", "dir": std::env::temp_dir() })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["failed"], 2, "neither is there: {v}");

        let v: serde_json::Value = s.post("/api/downloads/bulk", serde_json::json!({ "ids": [1, 2, 999], "action": "remove" })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["ok"], 2);
        assert_eq!(v["failed"], 1);
        assert!(v["results"][2]["error"].as_str().unwrap().contains("999"));
        assert!(s.mgr.get(1).is_none() && s.mgr.get(3).is_some());
        let r = s.post("/api/downloads/bulk", serde_json::json!({ "ids": [3], "action": "open" })).send().await.unwrap();
        assert_eq!(r.status(), 400, "opening thousands of files at once is not a bulk action");
    }

    #[tokio::test]
    async fn the_token_is_checked_whatever_its_length() {
        let s = server("token", 0).await;
        let c = reqwest::Client::new();
        for t in ["", "x", &"0".repeat(64), &format!("{}0", s.token)] {
            let r = c.get(format!("{}/api/status", s.base)).header("X-Reidm-Token", t).send().await.unwrap();
            assert_eq!(r.status(), 401, "token {t:?}");
        }
        assert_eq!(s.get("/api/status").send().await.unwrap().status(), 200);
        assert!(same_secret(b"abc", b"abc"));
        assert!(!same_secret(b"abc", b"abd") && !same_secret(b"abc", b"abcd"));
    }

    #[tokio::test]
    async fn ext_endpoints_refuse_other_host_names() {
        let s = server("host", 0).await;
        let c = reqwest::Client::new();
        let ping = |host: String| c.get(format!("{}/ext/ping", s.base)).header(header::HOST, host).send();
        // DNS rebinding: the page's own name, pointed at 127.0.0.1.
        assert_eq!(ping(format!("evil.example:{}", s.port)).await.unwrap().status(), 403);
        assert_eq!(ping(format!("127.0.0.1:{}", s.port + 1)).await.unwrap().status(), 403);
        for ok in [format!("127.0.0.1:{}", s.port), format!("localhost:{}", s.port), format!("[::1]:{}", s.port)] {
            assert_eq!(ping(ok.clone()).await.unwrap().status(), 200, "{ok}");
        }
    }

    #[tokio::test]
    async fn a_web_page_cannot_fake_the_extension_checking_in() {
        let s = server("checkin", 0).await;
        let c = reqwest::Client::new();
        let seen = || async { s.get("/api/status").send().await.unwrap().json::<serde_json::Value>().await.unwrap()["extension"].clone() };
        // `<img src="http://127.0.0.1:61002/ext/ping?v=x">` on some web page.
        let r = c.get(format!("{}/ext/ping?v=9.9", s.base)).header("sec-fetch-site", "cross-site").header("sec-fetch-dest", "image").send().await.unwrap();
        assert_eq!(r.status(), 200, "the answer itself is harmless: a page can't read it");
        assert!(seen().await.is_null(), "a page's ping must not count as the extension");
        // The extension's own ping.
        c.get(format!("{}/ext/ping?v=0.8.0", s.base)).header("sec-fetch-site", "none").send().await.unwrap();
        assert_eq!(seen().await["version"], "0.8.0");
    }

    #[tokio::test]
    async fn oversized_requests_are_refused_with_an_explanation() {
        let s = server("limits", 0).await;
        let big = "x".repeat(SMALL_BODY + 1);
        let r = s.post("/api/settings", serde_json::json!({ "default_dir": big })).send().await.unwrap();
        assert_eq!(r.status(), 413);
        assert!(r.text().await.unwrap().contains("larger than reIDM accepts"));
        let r = reqwest::Client::new().post(format!("{}/ext/add", s.base)).json(&serde_json::json!({ "url": big })).send().await.unwrap();
        assert_eq!(r.status(), 413);
        assert_eq!(r.json::<serde_json::Value>().await.unwrap()["ok"], false, "the extension reads JSON");

        let urls: Vec<String> = (0..=MAX_BATCH).map(|i| format!("https://e.invalid/{i}")).collect();
        let r = s.post("/api/downloads/batch", serde_json::json!({ "urls": urls })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.text().await.unwrap().contains("in parts"));

        // A torrent file well over the old 2 MB limit is read (and then refused as not a torrent).
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(vec![b'd'; 3 << 20]);
        let r = s.post("/api/torrent/inspect", serde_json::json!({ "data": data })).send().await.unwrap();
        assert_eq!(r.status(), 400, "read, not refused for its size");
    }

    #[tokio::test]
    async fn shutdown_stops_the_service_and_removes_the_token() {
        let s = server("shutdown", 0).await;
        assert!(s.dir.join("api-token").exists());
        assert_eq!(s.post("/api/shutdown", serde_json::json!({})).send().await.unwrap().status(), 202);
        for _ in 0..100 {
            if !s.dir.join("api-token").exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the token file outlived the service");
    }

    #[tokio::test]
    async fn storage_problems_reach_the_status() {
        let s = server("healthy", 1).await;
        let v: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(v["warnings"], serde_json::json!([]));
        let s = server_with("damaged", 0, Some(b"{ this is not json")).await;
        let v: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert!(!v["warnings"].as_array().unwrap().is_empty(), "a damaged list is reported: {v}");
    }

    /// A file server for the extension's tests: `/a.bin` and `/b.bin` (different sizes), with
    /// ranges, answering the first byte after `delay`. Counts the requests it gets.
    fn files(delay: Duration) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufRead, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let h = h.clone();
                std::thread::spawn(move || {
                    let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut range = None;
                    loop {
                        let mut l = String::new();
                        if r.read_line(&mut l).unwrap_or(0) == 0 || l.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = l.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            range = v.trim().split_once('-').and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok())));
                        }
                    }
                    h.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(delay);
                    let len = if line.contains("/b.bin") { 200_000 } else { 100_000 };
                    let (a, b) = range.map(|(a, b)| (a, b.unwrap_or(len - 1).min(len - 1))).unwrap_or((0, len - 1));
                    let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b + 1 - a);
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(&vec![7u8; b + 1 - a]);
                });
            }
        });
        (port, hits)
    }

    /// A film of 40 MB, whose bytes are never zero, at 2 MB/s to each connection.
    fn film() -> (u16, usize, fn(usize) -> u8) {
        const LEN: usize = 40 << 20;
        let byte: fn(usize) -> u8 = |i| (i % 255) as u8 + 1;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    use std::io::{BufRead, Write};
                    let mut range = (0, LEN - 1);
                    for h in std::io::BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|h| !h.is_empty()) {
                        if let Some((a, b)) = h.to_ascii_lowercase().strip_prefix("range: bytes=").and_then(|v| v.split_once('-')) {
                            range = (a.parse().unwrap(), b.parse().unwrap_or(LEN - 1).min(LEN - 1));
                        }
                    }
                    let (a, b) = range;
                    let _ = write!(s, "HTTP/1.1 206 Partial Content\r\nETag: \"f\"\r\nContent-Range: bytes {a}-{b}/{LEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b + 1 - a);
                    for from in (a..=b).step_by(64 << 10) {
                        let piece: Vec<u8> = (from..(from + (64 << 10)).min(b + 1)).map(byte).collect();
                        if s.write_all(&piece).is_err() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(30));
                    }
                });
            }
        });
        (port, LEN, byte)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_player_that_waits_does_not_keep_the_service_from_stopping() {
        let (port, _, _) = film();
        let s = server("playstop", 0).await;
        let r = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/film.mp4"), "later": true })).send().await.unwrap();
        let id = r.json::<serde_json::Value>().await.unwrap()["id"].as_u64().unwrap();
        let r = s.post(&format!("/api/downloads/{id}/play"), serde_json::json!({})).send().await.unwrap();
        let url = r.json::<serde_json::Value>().await.unwrap()["url"].as_str().unwrap().to_string();
        let _waits = reqwest::get(&url).await.unwrap();
        s.post("/api/shutdown", serde_json::json!({})).send().await.unwrap();
        for _ in 0..200 {
            if !s.dir.join("api-token").exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the service waits for the player");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_film_plays_while_it_downloads() {
        let (port, len, byte) = film();
        let s = server("play", 1).await;
        let r = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/film.mp4"), "later": true })).send().await.unwrap();
        let id = r.json::<serde_json::Value>().await.unwrap()["id"].as_u64().unwrap();
        assert_eq!(s.post("/api/downloads/1/play", serde_json::json!({})).send().await.unwrap().status(), 409, "an archive");
        let r = s.post(&format!("/api/downloads/{id}/play"), serde_json::json!({})).send().await.unwrap();
        assert_eq!(r.status(), 200);
        let url = r.json::<serde_json::Value>().await.unwrap()["url"].as_str().unwrap().to_string();
        assert!(url.ends_with("/film.mp4"), "{url}");
        let c = reqwest::Client::new();
        let get = |range: String| c.get(&url).header(header::RANGE, range).send();
        let same = |b: &[u8], from: usize| b.iter().enumerate().all(|(i, x)| *x == byte(from + i));

        // The end first, where the index may be, and then the middle: neither would be there for
        // seconds, and neither comes as zeros.
        let began = Instant::now();
        let r = get("bytes=-1000".into()).await.unwrap();
        assert_eq!((r.status().as_u16(), r.headers()["content-type"].to_str().unwrap()), (206, "video/mp4"));
        assert_eq!(r.headers()["content-range"].to_str().unwrap(), format!("bytes {}-{}/{len}", len - 1000, len - 1));
        assert!(same(&r.bytes().await.unwrap(), len - 1000));
        let mid = 17 << 20;
        let b = get(format!("bytes={mid}-{}", mid + (1 << 20) - 1)).await.unwrap().bytes().await.unwrap();
        assert!(b.len() == 1 << 20 && same(&b, mid));
        assert!(began.elapsed() < Duration::from_secs(6), "{:?}", began.elapsed());
        assert!(!matches!(s.app.mgr.get(id).unwrap().status, reidm_core::Status::Done), "it was still downloading");

        // The code is for this one, from this computer's own name, for no page's script.
        for (u, h, want) in [
            (url.replace("/play/", "/play/0"), None, 404),
            (url.clone(), Some((header::HOST, "evil.example:1")), 403),
            (url.clone(), Some((header::ORIGIN, "https://evil.example")), 403),
            (url.clone(), Some((header::RANGE, "bytes=99999999999-")), 416),
        ] {
            let mut q = c.get(&u);
            if let Some((k, v)) = h {
                q = q.header(k, v);
            }
            assert_eq!(q.send().await.unwrap().status(), want, "{u}");
        }
        assert_eq!(c.head(&url).send().await.unwrap().headers()["content-length"], len.to_string().as_str());

        // A player that waits, and is closed.
        s.app.mgr.pause(id);
        while s.app.mgr.get(id).unwrap().status != reidm_core::Status::Paused {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let e = reqwest::Client::new().get(&url).header(header::RANGE, format!("bytes={}-", 30 << 20)).send().await.unwrap();
        s.app.mgr.pause(id);
        drop(e);

        // The whole of it, over the moment it is moved into place, and once it is there.
        s.app.mgr.resume(id).unwrap();
        for _ in 0..2 {
            let b = c.get(&url).send().await.unwrap().bytes().await.unwrap();
            assert!(b.len() == len && same(&b, 0));
        }
        while s.app.mgr.get(id).unwrap().status != reidm_core::Status::Done {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(same(&std::fs::read(s.app.mgr.get(id).unwrap().path).unwrap(), 0), "and the file is right");
    }

    fn ext(s: &Server, body: serde_json::Value) -> reqwest::RequestBuilder {
        reqwest::Client::new().post(format!("{}/ext/add", s.base)).json(&body)
    }

    #[test]
    fn a_saved_password_stays_with_its_site_and_user() {
        let saved = [reidm_core::SignIn { site: "https://nas.lan".into(), user: "me".into(), password: "s3cret".into() }];
        let one = |site: &str, user: &str, password: Option<&str>| with_saved_passwords(vec![SignInBody { site: site.into(), user: user.into(), password: password.map(str::to_string) }], &saved).map(|l| l[0].password.clone());
        assert_eq!(one("nas.lan/", "me", None).as_deref(), Ok("s3cret"));
        assert_eq!(one("nas.lan", "me", Some("new")).as_deref(), Ok("new"));
        for (site, user) in [("http://nas.lan", "me"), ("https://evil.example", "me"), ("https://nas.lan:444", "me"), ("nas.lan", "other")] {
            assert!(one(site, user, None).is_err_and(|e| e.contains("give the password") && !e.contains("s3cret")), "{user} at {site}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_proxy_password_is_kept_but_never_shown() {
        let s = server("proxy", 0).await;
        let proxy = serde_json::json!({ "mode": "manual", "kind": "socks5", "host": "proxy.lan", "port": 1080, "username": "me", "password": "secret" });
        assert_eq!(s.post("/api/settings", serde_json::json!({ "proxy": proxy, "performance": "light" })).send().await.unwrap().status(), 204);
        let v: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(v["proxy"]["password_set"], true);
        assert_eq!(v["proxy"]["only"], serde_json::json!([]));
        assert!(v["proxy"].get("password").is_none(), "{v}");
        assert_eq!(v["proxy"]["host"], "proxy.lan");
        assert_eq!((v["performance"].as_str(), v["connections"].as_u64(), v["max_concurrent"].as_u64()), (Some("light"), Some(4), Some(2)));
        assert_eq!(v["profiles"]["maximum"]["connections"], 16);
        // The window sends back what it was shown: the password stays.
        let mut shown = v["proxy"].clone();
        shown.as_object_mut().unwrap().remove("password_set");
        assert_eq!(s.post("/api/settings", serde_json::json!({ "proxy": shown, "connections": 5 })).send().await.unwrap().status(), 204);
        assert_eq!(s.mgr.settings().proxy.password.as_deref(), Some("secret"));
        assert_eq!(s.mgr.settings().performance, reidm_core::Performance::Custom, "a number set by hand");
        // A proxy that can't work is refused with a reason.
        let r = s.post("/api/settings", serde_json::json!({ "proxy": { "mode": "manual", "host": "", "port": 1 } })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.text().await.unwrap().contains("server name"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn downloads_move_in_the_queue_one_or_many() {
        let s = server("move", 0).await;
        for n in 1..=4 {
            s.mgr.add_with(Request { url: format!("http://127.0.0.1:9/{n}.bin"), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap();
        }
        assert_eq!(s.post("/api/downloads/4/move", serde_json::json!({ "to": "top" })).send().await.unwrap().status(), 204);
        let v: serde_json::Value = s.post("/api/downloads/bulk", serde_json::json!({ "action": "move", "to": "bottom", "ids": [1, 2, 99] })).send().await.unwrap().json().await.unwrap();
        assert_eq!((v["ok"].as_u64(), v["failed"].as_u64()), (Some(2), Some(1)), "{v}");
        assert_eq!(s.mgr.queue_order(), [4, 3, 1, 2], "a block keeps its own order");
        let r = s.post("/api/downloads/1/move", serde_json::json!({ "to": "sideways" })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert_eq!(s.post("/api/downloads/77/move", serde_json::json!({ "to": "up" })).send().await.unwrap().status(), 404);
        // Rows carry the order, so the window can sort by it.
        let rows: serde_json::Value = s.get("/api/downloads/rows").send().await.unwrap().json().await.unwrap();
        let order = |id: u64| rows["rows"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap()["order"].as_u64().unwrap();
        assert!(order(4) < order(3) && order(3) < order(1) && order(1) < order(2));
        assert!(rows["rows"][0]["checksum_ok"].is_null());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_downloads_checksum_is_worked_out_on_demand() {
        let dir = std::env::temp_dir().join(format!("reidm-web-verify-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("abc.txt");
        std::fs::write(&f, b"abc").unwrap();
        let list = serde_json::json!({ "next_id": 2, "items": { "1": {
            "id": 1, "request": { "url": "https://example.com/abc.txt", "referer": null, "cookie": null, "user_agent": null, "filename": null, "dir": null },
            "path": f, "size": 3, "downloaded": 3, "status": { "state": "Done" }, "segments": [], "resumable": true } } });
        let s = server_with("verify", 0, Some(&serde_json::to_vec(&list).unwrap())).await;
        let v: serde_json::Value = s.post("/api/downloads/1/verify", serde_json::json!({ "algo": "sha1" })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v, serde_json::json!({ "algo": "sha1", "value": "a9993e364706816aba3e25717850c26c9cd0d89d" }));
        let v: serde_json::Value = s.post("/api/downloads/1/verify", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["algo"], "sha256", "the default");
        assert_eq!(s.post("/api/downloads/1/verify", serde_json::json!({ "algo": "crc" })).send().await.unwrap().status(), 400);
        assert_eq!(s.post("/api/downloads/5/verify", serde_json::json!({})).send().await.unwrap().status(), 404);
        // Added with a checksum: kept, checked as given.
        let sum = serde_json::json!({ "algo": "md5", "value": "900150983CD24FB0D6963F7D28E17F72" });
        let r = s.post("/api/downloads", serde_json::json!({ "url": "http://127.0.0.1:9/x.bin", "later": true, "checksum": sum })).send().await.unwrap();
        assert_eq!(r.status(), 200);
        let id = r.json::<serde_json::Value>().await.unwrap()["id"].as_u64().unwrap();
        assert_eq!(s.mgr.get(id).unwrap().request.checksum.unwrap().value, "900150983cd24fb0d6963f7d28e17f72");
        let bad = s.post("/api/downloads", serde_json::json!({ "url": "http://127.0.0.1:9/y.bin", "checksum": { "algo": "md5", "value": "12" } })).send().await.unwrap();
        assert_eq!(bad.status(), 400);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refresh_aimed_at_one_download_refreshes_it_or_is_refused() {
        let s = server("refresh-id", 0).await;
        let (port, _) = files(Duration::ZERO);
        // Checked, so its size is known; not started.
        let id = s.mgr.add_checked(Request { url: format!("http://127.0.0.1:{port}/a.bin?old"), ..Default::default() }, AddOptions { later: true, ..Default::default() }).await.unwrap().id;
        let ping = || async { reqwest::get(format!("{}/ext/ping", s.base)).await.unwrap().json::<serde_json::Value>().await.unwrap() };
        assert!(ping().await["refresh_armed"].is_null());

        // Not armed: refused, and nothing is added.
        let r = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/a.bin"), "refresh_id": id, "verify": true })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.json::<serde_json::Value>().await.unwrap()["error"].as_str().unwrap().contains("no longer waiting"));
        assert_eq!(s.mgr.list().len(), 1, "never added as a new download");

        s.mgr.arm_refresh(id).unwrap();
        let armed = ping().await["refresh_armed"].clone();
        assert_eq!(armed["id"], id);
        assert_eq!(armed["name"], "a.bin");
        // Another file: refused, nothing added, and still waiting for the right one.
        let r = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/b.bin"), "refresh_id": id, "verify": true })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.json::<serde_json::Value>().await.unwrap()["error"].as_str().unwrap().contains("different file"));
        assert_eq!(s.mgr.list().len(), 1);
        assert_eq!(s.mgr.refresh_armed(), Some(id));
        // The same file: refreshed.
        let v: serde_json::Value = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/a.bin?new"), "refresh_id": id })).send().await.unwrap().json().await.unwrap();
        assert_eq!((v["outcome"].as_str(), v["id"].as_u64()), (Some("refreshed"), Some(id)), "{v}");
        assert!(s.mgr.get(id).unwrap().request.url.ends_with("?new"));
        assert_eq!(s.mgr.refresh_armed(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_download_can_say_it_is_not_a_refresh() {
        let s = server("no-refresh", 0).await;
        let (port, _) = files(Duration::ZERO);
        // Never checked: its size is unknown, so any link would pass for it.
        let id = s.mgr.add_with(Request { url: "http://127.0.0.1:9/old.bin".into(), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
        s.mgr.arm_refresh(id).unwrap();
        let v: serde_json::Value = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/a.bin"), "no_refresh": true, "later": true })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["outcome"], "new", "{v}");
        assert_eq!(s.mgr.refresh_armed(), Some(id), "still waiting");
        assert!(s.mgr.get(id).unwrap().request.url.ends_with("/old.bin"));
        // Without it (an older extension), the link goes to the armed download as before.
        let v: serde_json::Value = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/b.bin"), "later": true })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["outcome"], "refreshed", "{v}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_repeated_request_id_gets_the_first_answer_even_while_it_is_still_being_checked() {
        let s = server("request-id", 0).await;
        let (port, hits) = files(Duration::from_millis(600));
        let body = serde_json::json!({ "url": format!("http://127.0.0.1:{port}/a.bin"), "verify": true, "later": true, "request_id": "dl-41" });
        // The extension gave up waiting on the first and sent it again while it was checked.
        let (a, b) = tokio::join!(ext(&s, body.clone()).send(), async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            ext(&s, body.clone()).send().await
        });
        let (a, b): (serde_json::Value, serde_json::Value) = (a.unwrap().json().await.unwrap(), b.unwrap().json().await.unwrap());
        assert_eq!(a, b);
        assert_eq!(a["outcome"], "new");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "checked once, not twice");
        assert_eq!(s.mgr.list().len(), 1);
        // Later repeats too.
        let c: serde_json::Value = ext(&s, body.clone()).send().await.unwrap().json().await.unwrap();
        assert_eq!(c, a);
        // A refusal is an answer, repeated as such.
        let bad = serde_json::json!({ "url": "gopher://nowhere/x", "request_id": "dl-42" });
        let r1 = ext(&s, bad.clone()).send().await.unwrap();
        assert_eq!(r1.status(), 400);
        let r1 = r1.text().await.unwrap();
        let r2 = ext(&s, bad).send().await.unwrap();
        assert_eq!((r2.status().as_u16(), r2.text().await.unwrap()), (400, r1));
        // A new id is a new request; a silly one is refused.
        let other: serde_json::Value = ext(&s, serde_json::json!({ "url": format!("http://127.0.0.1:{port}/b.bin"), "later": true, "request_id": "dl-43" })).send().await.unwrap().json().await.unwrap();
        assert_eq!(other["outcome"], "new");
        assert_eq!(ext(&s, serde_json::json!({ "url": "http://x/y", "request_id": "x".repeat(65) })).send().await.unwrap().status(), 400);
        // The cache stays bounded.
        {
            let mut m = s.app.ext_answers.lock().unwrap();
            for i in 0..MAX_REQUEST_IDS {
                m.insert(format!("old-{i}"), (Instant::now(), Answer1::default()));
            }
        }
        ext(&s, serde_json::json!({ "url": "gopher://x/y", "request_id": "newest" })).send().await.unwrap();
        assert!(s.app.ext_answers.lock().unwrap().len() <= MAX_REQUEST_IDS);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_of_another_size_than_the_browser_expects_is_refused() {
        let s = server("expect", 0).await;
        let (port, _) = files(Duration::ZERO);
        let body = |size: u64| serde_json::json!({ "url": format!("http://127.0.0.1:{port}/a.bin"), "verify": true, "later": true, "expect_size": size });
        let r = ext(&s, body(812_345)).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.text().await.unwrap().contains("100000 bytes"));
        assert!(s.mgr.list().is_empty());
        assert_eq!(ext(&s, body(100_000)).send().await.unwrap().status(), 200);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_check_that_outlasts_its_deadline_is_refused_and_adds_nothing() {
        let s = server("within", 0).await;
        let (port, _) = files(Duration::from_millis(1500));
        let body = serde_json::json!({ "url": format!("http://127.0.0.1:{port}/a.bin"), "verify": true, "later": true, "within_ms": 500 });
        let r = ext(&s, body).send().await.unwrap();
        assert_eq!(r.status(), 400);
        assert!(r.text().await.unwrap().contains("browser keeps the download"));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(s.mgr.list().is_empty(), "the caller stopped waiting, so nothing was taken");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offered_links_wait_for_the_user_and_keep_their_cookies() {
        let s = server("offers", 0).await;
        let (port, _) = files(Duration::ZERO);
        let items: Vec<serde_json::Value> = ["a.bin", "b.bin", "c.bin"]
            .iter()
            .map(|f| serde_json::json!({ "url": format!("http://127.0.0.1:{port}/{f}"), "cookie": "session=secret", "referer": "https://site/page", "kind": "link" }))
            .collect();
        let r: serde_json::Value = s.post("/api/offers", serde_json::json!({ "source": "Prism", "page": "https://site/page", "items": items })).send().await.unwrap().json().await.unwrap();
        let id = r["id"].as_u64().unwrap();
        assert_eq!(r["count"], 3);
        assert!(s.mgr.list().is_empty(), "nothing is downloaded until the user picks");
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["offers"], 1);
        let shown = s.get("/api/offers").send().await.unwrap().text().await.unwrap();
        assert!(shown.contains("b.bin") && !shown.contains("session=secret"), "the window sees the links, never the cookies");
        // Without the token, nothing.
        let r = reqwest::Client::new().post(format!("{}/api/offers", s.base)).json(&serde_json::json!({ "source": "x", "items": [{ "url": "http://x/y" }] })).send().await.unwrap();
        assert_eq!(r.status(), 401);

        let r: serde_json::Value = s.post(&format!("/api/offers/{id}/take"), serde_json::json!({ "indices": [0, 2], "later": true })).send().await.unwrap().json().await.unwrap();
        assert_eq!(r["results"].as_array().unwrap().len(), 2);
        let list = s.mgr.list();
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|i| i.request.cookie.as_deref() == Some("session=secret") && i.request.referer.as_deref() == Some("https://site/page")));
        assert_eq!(s.post(&format!("/api/offers/{id}/take"), serde_json::json!({})).send().await.unwrap().status(), 404, "taken once");

        // Dismissed, a list downloads nothing.
        let r: serde_json::Value = s.post("/api/offers", serde_json::json!({ "source": "Prism", "items": [{ "url": format!("http://127.0.0.1:{port}/d.bin") }] })).send().await.unwrap().json().await.unwrap();
        let del = reqwest::Client::new().delete(format!("{}/api/offers/{}", s.base, r["id"])).header("X-Reidm-Token", &s.token).send().await.unwrap();
        assert_eq!(del.status(), 204);
        assert_eq!(s.mgr.list().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nobody_without_the_token_file_learns_the_token_or_reads_anything() {
        let s = server("page", 1).await;
        let c = reqwest::Client::new();
        // Another user's program can send any Host and leave the Origin out.
        let page = c.get(format!("{}/", s.base)).send().await.unwrap().text().await.unwrap();
        assert!(page.contains("<title>reIDM</title>") && !page.contains(&s.token), "the page is served, the token isn't in it");
        for path in ["/api/downloads", "/api/queues", "/api/debrid", "/api/stats", "/api/feeds", "/api/settings", "/api/status", "/api/offers", "/api/hosts", "/api/export", "/api/when-done"] {
            assert_eq!(c.get(format!("{}{path}", s.base)).send().await.unwrap().status(), 401, "{path} without the token");
            assert_eq!(s.get(path).send().await.unwrap().status(), 200, "{path} with it");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_web_views_code_lets_one_tab_in_once() {
        let s = server("ticket", 0).await;
        let c = reqwest::Client::new();
        let trade = |code: &str| c.post(format!("{}/api/page-token", s.base)).json(&serde_json::json!({ "ticket": code })).send();
        assert_eq!(trade("").await.unwrap().status(), 401, "none was made");
        assert_eq!(c.post(format!("{}/api/page-ticket", s.base)).send().await.unwrap().status(), 401, "making one takes the token");
        let v: serde_json::Value = s.post("/api/page-ticket", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        let code = v["ticket"].as_str().unwrap();
        assert!(code.len() == 32 && !s.token.contains(code));
        assert_eq!(trade("0123").await.unwrap().status(), 401);
        let r = c.post(format!("{}/api/page-token", s.base)).header("Origin", "https://evil.example").json(&serde_json::json!({ "ticket": code })).send().await.unwrap();
        assert_eq!(r.status(), 403, "not from another site's page");
        let v: serde_json::Value = trade(code).await.unwrap().json().await.unwrap();
        assert_eq!(v["token"], s.token.as_str(), "wrong guesses didn't spoil it");
        assert_eq!(trade(code).await.unwrap().status(), 401, "and it works once");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn showing_the_window_says_whether_one_is_open() {
        let s = server("show", 0).await;
        let r: serde_json::Value = s.post("/api/window/show", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        assert_eq!(r["window"], false, "no window has asked for the list");
        // The command line's list doesn't count as a window; the window's does.
        s.get("/api/downloads/rows").send().await.unwrap();
        let r: serde_json::Value = s.post("/api/window/show", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        assert_eq!(r["window"], false);
        s.get("/api/downloads/rows").header("X-Reidm-Window", "1").send().await.unwrap();
        let r: serde_json::Value = s.post("/api/window/show", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        assert_eq!(r["window"], true);
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["show"], 3, "each request moves the counter the window watches");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_other_extensions_setting_is_shown_and_changed() {
        let s = server("other-ext", 0).await;
        let v: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(v["other_extensions"], true, "on by default");
        assert_eq!(s.post("/api/settings", serde_json::json!({ "other_extensions": false })).send().await.unwrap().status(), 204);
        assert!(!s.mgr.settings().other_extensions);
        assert!(reidm_core::other_extensions_on(std::path::Path::new("/nonexistent")), "no saved settings: on");
        let saved = std::fs::read_to_string(s.dir.join("settings.json")).unwrap();
        assert!(saved.contains("\"other_extensions\": false") || saved.contains("\"other_extensions\":false"));
        assert!(!reidm_core::other_extensions_on(&s.dir));
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn aria2_rpc_follows_its_settings_and_answers_only_its_own_callers() {
        let s = server("aria2", 0).await;
        let port = free_port();
        assert_eq!(s.post("/api/settings", serde_json::json!({ "aria2_rpc": true, "aria2_port": port })).send().await.unwrap().status(), 204);
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["listeners"]["aria2"]["on"], true, "{st}");
        let secret = s.mgr.settings().aria2_secret;
        assert!(secret.len() >= 16, "turning it on made a secret");
        let url = format!("http://127.0.0.1:{port}/jsonrpc");
        let call = |body: serde_json::Value| reqwest::Client::new().post(&url).json(&body);
        let v: serde_json::Value = call(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "aria2.getVersion", "params": [format!("token:{secret}")] })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["result"]["reidm"], env!("CARGO_PKG_VERSION"));
        // A browser add-on may read the answers; a web page of another site may not, until allowed.
        let r = call(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "aria2.getVersion", "params": [] })).header("Origin", "chrome-extension://abcdefghijklmnopabcdefghijklmnop").send().await.unwrap();
        assert_eq!(r.headers()["access-control-allow-origin"], "chrome-extension://abcdefghijklmnopabcdefghijklmnop");
        assert_eq!(call(serde_json::json!({})).header("Origin", "https://evil.example").send().await.unwrap().status(), 403);
        // A page that rebinds its host name to 127.0.0.1 is refused by name.
        assert_eq!(call(serde_json::json!({})).header("Host", format!("evil.example:{port}")).send().await.unwrap().status(), 403);
        assert_eq!(s.post("/api/settings", serde_json::json!({ "aria2_web_pages": true })).send().await.unwrap().status(), 204);
        let r = call(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "system.listMethods" })).header("Origin", "http://127.0.0.1:6880").send().await.unwrap();
        assert_eq!(r.status(), 200, "AriaNg in a tab, once allowed");
        // The GET form, as old front-ends use it.
        use base64::Engine;
        let p = base64::engine::general_purpose::STANDARD.encode(serde_json::json!([format!("token:{secret}")]).to_string());
        let v: serde_json::Value = reqwest::get(format!("{url}?method=aria2.getGlobalStat&id=7&params={p}")).await.unwrap().json().await.unwrap();
        assert_eq!(v["id"], "7");
        assert_eq!(v["result"]["numActive"], "0");
        // A short secret is refused, and turning it off closes the port.
        assert_eq!(s.post("/api/settings", serde_json::json!({ "aria2_secret": "short" })).send().await.unwrap().status(), 400);
        assert_eq!(s.post("/api/settings", serde_json::json!({ "aria2_rpc": false })).send().await.unwrap().status(), 204);
        assert!(reqwest::Client::new().post(&url).json(&serde_json::json!({})).send().await.is_err(), "nothing listens any more");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remote_control_signs_in_with_a_password_and_refuses_what_another_page_sends() {
        let s = server("remote", 0).await;
        let port = free_port();
        // On without a password: it says so, and nothing listens.
        assert_eq!(s.post("/api/settings", serde_json::json!({ "remote_access": true, "remote_port": port })).send().await.unwrap().status(), 204);
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert!(st["listeners"]["remote"]["error"].as_str().unwrap().contains("no password"), "{st}");
        assert_eq!(s.post("/api/settings", serde_json::json!({ "remote_password": "short" })).send().await.unwrap().status(), 400);
        assert_eq!(s.post("/api/settings", serde_json::json!({ "remote_password": "correct horse battery" })).send().await.unwrap().status(), 204);
        let shown = s.get("/api/settings").send().await.unwrap().text().await.unwrap();
        assert!(shown.contains("\"remote_password_set\":true") && !shown.contains("pbkdf2") && !shown.contains("horse"), "never the password nor its hash");
        assert!(!std::fs::read_to_string(s.dir.join("settings.json")).unwrap().contains("horse"), "kept only as a hash");

        let base = format!("http://127.0.0.1:{port}");
        let c = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let page = c.get(format!("{base}/")).send().await.unwrap().text().await.unwrap();
        assert!(page.contains("type=\"password\""), "signed out: the sign-in page");
        assert_eq!(c.get(format!("{base}/api/downloads")).send().await.unwrap().status(), 401);
        // What a phone needs to put reIDM on its home screen, before signing in.
        assert!(page.contains("rel=\"manifest\""), "the sign-in page links the manifest");
        let m: serde_json::Value = c.get(format!("{base}/manifest.webmanifest")).send().await.unwrap().json().await.unwrap();
        assert_eq!((m["display"].as_str(), m["start_url"].as_str(), m["icons"][0]["src"].as_str()), (Some("standalone"), Some("/"), Some("/icon.png")));
        let icon = c.get(format!("{base}/icon.png")).send().await.unwrap().bytes().await.unwrap();
        assert_eq!(&icon[1..4], b"PNG");
        let wrong = c.post(format!("{base}/login")).form(&[("password", "nope")]).send().await.unwrap();
        assert!(wrong.headers().get(header::SET_COOKIE).is_none());
        let ok = c.post(format!("{base}/login")).form(&[("password", "correct horse battery")]).send().await.unwrap();
        let cookie = ok.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"), "{cookie}");
        let session = cookie.split(';').next().unwrap().to_string();
        let list = c.get(format!("{base}/api/downloads")).header(header::COOKIE, &session).send().await.unwrap();
        assert_eq!(list.status(), 200);
        // A change without the page's header — a form from another site — is refused.
        let forged = c.post(format!("{base}/api/downloads")).header(header::COOKIE, &session).json(&serde_json::json!({ "url": "https://example.com/a.zip", "later": true })).send().await.unwrap();
        assert_eq!(forged.status(), 403);
        let added: serde_json::Value = c.post(format!("{base}/api/downloads")).header(header::COOKIE, &session).header("X-Reidm-Remote", "1")
            .json(&serde_json::json!({ "url": "https://example.com/a.zip", "later": true })).send().await.unwrap().json().await.unwrap();
        assert!(added["id"].as_u64().is_some(), "{added}");
        let bad = c.post(format!("{base}/api/downloads")).header(header::COOKIE, &session).header("X-Reidm-Remote", "1").json(&serde_json::json!({ "url": "file:///etc/passwd" })).send().await.unwrap();
        assert_eq!(bad.status(), 400);
        // Nothing that reaches this computer's files: no open, no delete.
        let open = c.post(format!("{base}/api/downloads/{}/open", added["id"])).header(header::COOKIE, &session).header("X-Reidm-Remote", "1").send().await.unwrap();
        assert_eq!(open.status(), 400);
        // Guessing is made to wait.
        for _ in 0..5 {
            c.post(format!("{base}/login")).form(&[("password", "guess")]).send().await.unwrap();
        }
        assert_eq!(c.post(format!("{base}/login")).form(&[("password", "correct horse battery")]).send().await.unwrap().status(), 429);
        // Off: a connection already open is answered no more, and the port closes.
        assert_eq!(s.post("/api/settings", serde_json::json!({ "remote_access": false })).send().await.unwrap().status(), 204);
        let kept = c.get(format!("{base}/api/downloads")).header(header::COOKIE, &session).send().await;
        assert!(kept.as_ref().map_or(true, |r| r.status() == 503), "{kept:?}");
        assert!(reqwest::Client::new().get(format!("{base}/")).send().await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_taken_port_is_reported_not_fatal() {
        let s = server("aria2-taken", 0).await;
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        assert_eq!(s.post("/api/settings", serde_json::json!({ "aria2_rpc": true, "aria2_port": port })).send().await.unwrap().status(), 204);
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["listeners"]["aria2"]["on"], false);
        assert!(st["listeners"]["aria2"]["error"].as_str().unwrap().contains("taken"), "{st}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn named_queues_are_made_listed_filled_and_deleted() {
        let s = server("queues", 0).await;
        let night = serde_json::json!({ "id": 2, "name": "Night", "schedule": { "enabled": true, "start": "01:00", "stop": "06:30", "days": [0, 1, 2, 3, 4] }, "speed_limit": 524288, "max_concurrent": 2 });
        let r = s.post("/api/settings", serde_json::json!({ "queues": [night] })).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
        let r = s.post("/api/settings", serde_json::json!({ "queues": [{ "id": 1, "name": "Mine" }] })).send().await.unwrap();
        assert_eq!(r.status(), 400, "queue 1 is Download Later");
        let shown: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(shown["queues"][0]["name"], "Night");

        // Added into Night: it waits for Night.
        let r = s.post("/api/downloads", serde_json::json!({ "url": "http://127.0.0.1:9/n.bin", "queue": 2 })).send().await.unwrap();
        let id = r.json::<serde_json::Value>().await.unwrap()["id"].as_u64().unwrap();
        let r = s.post("/api/downloads/batch", serde_json::json!({ "urls": ["http://127.0.0.1:9/b1.bin", "http://127.0.0.1:9/b2.bin"], "queue": 2 })).send().await.unwrap();
        assert!(r.status().is_success());
        let r = s.post("/api/downloads", serde_json::json!({ "url": "http://127.0.0.1:9/x.bin", "queue": 9 })).send().await.unwrap();
        assert_eq!(r.status(), 400, "there is no queue 9");
        let q: serde_json::Value = s.get("/api/queues").send().await.unwrap().json().await.unwrap();
        assert_eq!(q[0]["name"], "Download Later");
        assert_eq!((q[1]["id"].as_u64(), q[1]["downloads"].as_u64(), q[1]["speed_limit"].as_u64()), (Some(2), Some(3), Some(524288)), "{q}");
        let rows: serde_json::Value = s.get("/api/downloads/rows").send().await.unwrap().json().await.unwrap();
        let row = rows["rows"].as_array().unwrap().iter().find(|r| r["id"].as_u64() == Some(id)).unwrap().clone();
        assert_eq!((row["scheduled"].as_bool(), row["queue"].as_u64(), row["status"]["state"].as_str()), (Some(true), Some(2), Some("Paused")), "{row}");

        // Moved to Download Later, then out of every queue.
        let r = s.post(&format!("/api/downloads/{id}/queue"), serde_json::json!({ "queue": 1 })).send().await.unwrap();
        assert_eq!(r.status(), 204);
        assert_eq!(s.mgr.get(id).unwrap().queue, None);
        assert!(s.mgr.get(id).unwrap().scheduled);
        let r = s.post(&format!("/api/downloads/{id}/queue"), serde_json::json!({ "queue": null })).send().await.unwrap();
        assert_eq!(r.status(), 204);
        assert!(!s.mgr.get(id).unwrap().scheduled);

        // Starting and stopping Night by number; a queue that isn't there is a 404.
        let r = s.post("/api/queues/2/stop", serde_json::json!({})).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(s.post("/api/queues/9/start", serde_json::json!({})).send().await.unwrap().status(), 404);

        // Deleting Night hands its two downloads to Download Later.
        let r = s.post("/api/settings", serde_json::json!({ "queues": [] })).send().await.unwrap();
        assert!(r.status().is_success());
        let q: serde_json::Value = s.get("/api/queues").send().await.unwrap().json().await.unwrap();
        assert_eq!(q.as_array().unwrap().len(), 1);
        assert_eq!(q[0]["downloads"].as_u64(), Some(2), "{q}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn feeds_are_saved_listed_checked_and_previewed() {
        let s = server("feeds", 0).await;
        let f = serde_json::json!({ "id": 1, "name": "Podcast", "url": "http://127.0.0.1:9/feed.xml", "include": "episode", "every_mins": 60 });
        let r = s.post("/api/settings", serde_json::json!({ "feeds": [f] })).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
        let r = s.post("/api/settings", serde_json::json!({ "feeds": [{ "id": 1, "name": "x", "url": "file:///etc/passwd" }] })).send().await.unwrap();
        assert_eq!(r.status(), 400, "only http(s) feeds");
        let list: serde_json::Value = s.get("/api/feeds").send().await.unwrap().json().await.unwrap();
        assert_eq!((list[0]["name"].as_str(), list[0]["enabled"].as_bool(), list[0]["checked"].is_null()), (Some("Podcast"), Some(true), true), "{list}");

        // A feed that can't be reached: 502, and the list says why.
        let r = s.post("/api/feeds/1/check", serde_json::json!({})).send().await.unwrap();
        assert_eq!(r.status(), 502);
        let list: serde_json::Value = s.get("/api/feeds").send().await.unwrap().json().await.unwrap();
        assert!(list[0]["error"].as_str().unwrap().contains("cannot reach the feed"), "{list}");
        assert!(list[0]["checked"].as_u64().is_some());
        assert_eq!(s.post("/api/feeds/7/check", serde_json::json!({})).send().await.unwrap().status(), 404);
        let all: serde_json::Value = s.post("/api/feeds/all/check", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        assert!(all[0]["error"].is_string(), "{all}");

        let r = s.post("/api/feeds/preview", serde_json::json!({ "url": "ftp://example.com/feed" })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        let shown: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(shown["feeds"][0]["include"], "episode");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn debrid_tokens_are_kept_but_never_shown() {
        let s = server("debrid", 0).await;
        let r = s.post("/api/settings", serde_json::json!({ "debrid": [{ "service": "real-debrid", "token": "SECRETTOKEN123" }] })).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
        let shown = s.get("/api/settings").send().await.unwrap().text().await.unwrap();
        assert!(!shown.contains("SECRETTOKEN123"), "the token never comes back");
        assert!(shown.contains("\"token_set\":true"), "{shown}");
        // Turned off without giving the token again: the saved one stays.
        let r = s.post("/api/settings", serde_json::json!({ "debrid": [{ "service": "real-debrid", "enabled": false }] })).send().await.unwrap();
        assert!(r.status().is_success());
        let saved = s.mgr.settings().debrid;
        assert_eq!((saved[0].token.as_str(), saved[0].enabled), ("SECRETTOKEN123", false));
        // A new service needs its token.
        let r = s.post("/api/settings", serde_json::json!({ "debrid": [{ "service": "torbox" }] })).send().await.unwrap();
        assert_eq!(r.status(), 400);
        let list: serde_json::Value = s.get("/api/debrid").send().await.unwrap().json().await.unwrap();
        assert_eq!(list.as_array().unwrap().len(), reidm_core::debrid::Service::ALL.len());
        assert_eq!((list[0]["name"].as_str(), list[0]["configured"].as_bool(), list[0]["enabled"].as_bool()), (Some("Real-Debrid"), Some(true), Some(false)));
        assert!(!list.to_string().contains("SECRETTOKEN123"));
        // Nothing enabled handles a link: 404.
        let r = s.post("/api/debrid/unrestrict", serde_json::json!({ "url": "https://1fichier.com/?x" })).send().await.unwrap();
        assert_eq!(r.status(), 404);
        assert_eq!(s.post("/api/debrid/check", serde_json::json!({ "service": "alldebrid" })).send().await.unwrap().status(), 502, "no such account");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn statistics_quota_metered_and_cookie_sites_round_trip() {
        let s = server("stats", 0).await;
        let body = serde_json::json!({ "browser_cookies": { "mode": "only", "sites": [" example.com ", ""] }, "pause_when_metered": true, "data_quota_mib": 2048, "data_quota_per": "month" });
        let r = s.post("/api/settings", body).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
        let shown: serde_json::Value = s.get("/api/settings").send().await.unwrap().json().await.unwrap();
        assert_eq!(shown["browser_cookies"], serde_json::json!({ "mode": "only", "sites": ["example.com"] }), "trimmed, empties dropped");
        assert_eq!((shown["pause_when_metered"].as_bool(), shown["data_quota_mib"].as_u64(), shown["data_quota_per"].as_str()), (Some(true), Some(2048), Some("month")));
        let r = s.post("/api/settings", serde_json::json!({ "browser_cookies": { "mode": "sometimes" } })).send().await.unwrap();
        assert_eq!(r.status(), 422, "an unknown mode is refused");

        let st: serde_json::Value = s.get("/api/stats").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["days"].as_array().unwrap().len(), 30);
        assert!(st["today"]["bytes"].is_u64() && st["total"]["files"].is_u64() && st["hosts"].is_array(), "{st}");
        assert_eq!(s.request(reqwest::Method::DELETE, "/api/stats").send().await.unwrap().status(), 204);
        let status: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert!(status["hold"].is_null(), "nothing held: {}", status["hold"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn when_done_is_set_shown_and_cancelled() {
        let s = server("when-done", 0).await;
        let v: serde_json::Value = s.get("/api/when-done").send().await.unwrap().json().await.unwrap();
        assert_eq!(v, serde_json::json!({ "action": "none", "fires_at": null }));
        let v: serde_json::Value = s.post("/api/when-done", serde_json::json!({ "action": "hibernate" })).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["action"], "hibernate");
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["when_done"]["action"], "hibernate");
        assert_eq!(st["exiting"], false);
        let free = st["free_space"].as_array().unwrap();
        assert_eq!(free.len(), 2, "the download folder and the temporary folder: {st}");
        assert!(free.iter().all(|f| f["free"].as_u64().is_some_and(|n| n > 0)));
        assert_eq!(s.post("/api/when-done", serde_json::json!({ "action": "reboot" })).send().await.unwrap().status(), 400);
        let v: serde_json::Value = s.post("/api/when-done/cancel", serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        assert_eq!(v["action"], "none");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn exit_when_done_tells_the_window_then_stops() {
        let mut s = server("exit", 0).await;
        // Time for one question on a busy machine: making the client reads the system's certificates.
        s.app.exit_grace = Duration::from_secs(3);
        s.app.begin_exit();
        let st: serde_json::Value = s.get("/api/status").send().await.unwrap().json().await.unwrap();
        assert_eq!(st["exiting"], true);
        for _ in 0..500 {
            if !s.dir.join("api-token").exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the service did not stop");
    }

    #[test]
    fn if_none_match_lists() {
        let mut h = HeaderMap::new();
        h.insert(header::IF_NONE_MATCH, "\"a\", W/\"b\"".parse().unwrap());
        assert!(etag_matches(&h, "\"a\"") && etag_matches(&h, "\"b\"") && !etag_matches(&h, "\"c\""));
    }

    #[cfg(unix)]
    #[test]
    fn token_file_is_private_even_with_a_stale_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("reidm-tok-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let tmp = d.join("api-token.tmp");
        std::fs::write(&tmp, b"stale").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_token_file(&d, "secret-token");
        let mode = std::fs::metadata(d.join("api-token")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_to_string(d.join("api-token")).unwrap(), "secret-token");
        let _ = std::fs::remove_dir_all(&d);
    }
}
