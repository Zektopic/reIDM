//! BitTorrent: magnet links and `.torrent` files, downloaded and seeded with librqbit.
//!
//! A torrent is a download in reIDM's list like any other: it takes a slot while it downloads,
//! shows its progress, stops and resumes, and is removed with or without its files. When it is
//! complete it goes on *seeding* — sharing it with others — until it has uploaded as much as the
//! share-ratio setting says, then stops; "Stop seeding" and "Seed again" do it by hand.
//!
//! One librqbit session serves every torrent. It keeps its own records (and what each torrent
//! already has, so a restart doesn't check every piece again) in `torrents/` in the data folder;
//! reIDM's list stays the one that says what exists and in what state, and the two are matched
//! by info hash.

use super::*;
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, ListenerMode, ListenerOptions, Session, SessionOptions, SessionPersistenceConfig};
use std::num::NonZeroU32;

/// How peers reach reIDM, and it them. On Windows not over uTP: there a datagram sent to a peer
/// whose port is closed makes the next one *received* fail, and librqbit-utp 0.7.0 (the newest) then
/// stops for good, saying so every ten seconds. Both again once a version ignores that error, as
/// librqbit-dht does since 9.1.
const LISTENER: ListenerMode = if cfg!(windows) { ListenerMode::TcpOnly } else { ListenerMode::TcpAndUtp };

/// How long a torrent starting again waits for the old copy's removal. Long enough for a large
/// torrent's files on a slow disk; if it is not done by then, starting would race the removal,
/// so the start fails with an explanation rather than waiting for ever.
const FORGET_WAIT: Duration = Duration::from_secs(30);

/// How long the engine may take to start, add, pause or stop a torrent before the download says
/// so instead of waiting for ever. Generous: a large torrent's files can take a while to check.
const OP_WAIT: Duration = Duration::from_secs(120);

/// How long a magnet link may take to find a peer that describes it. This is not the engine
/// failing to answer: a quiet swarm can take many minutes, and Pause and Remove cancel it. The
/// two-minute engine bound used to apply here too, and failed magnets that were healthy but slow
/// to meet a peer (a real report: a magnet failed after exactly 120s while the engine could
/// fetch another torrent on the same machine at once). Long enough for a quiet swarm, short
/// enough that a torrent nobody is sharing stops holding a queue slot and says so.
const METADATA_WAIT: Duration = Duration::from_secs(30 * 60);
/// A torrent that has brought nothing for this long goes on trying, but no longer counts as one of
/// the downloads running at once: a few that nobody shares would otherwise keep every other
/// download waiting for as long as they are in the list.
const STEPS_ASIDE_AFTER: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 3 * 60 });

/// A torrent that has brought nothing for this long is fetched from its web seeds, if it has any.
const WEB_AFTER: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// When web seeds that had nothing are asked again.
const WEB_AGAIN: Duration = Duration::from_secs(10 * 60);

/// What to download of a torrent; on [`Request::torrent`]. The request's URL is the magnet link,
/// or the address of the `.torrent` file.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct TorrentRequest {
    /// The files to download, by index in the torrent; all of them when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<usize>>,
    /// The `.torrent` file it was added from, kept in the data folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// Peers to try before any others, as `ip:port` — someone on the same network, say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<String>,
}

/// A torrent's state beyond what every download has; on [`Item::torrent`].
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TorrentStatus {
    pub info_hash: String,
    pub name: String,
    /// The folder its files were put in. Recorded before the first file is created, so that
    /// files found there later are known to be this torrent's own; `None` for torrents begun
    /// by reIDM 0.7.0, whose files are beside the download's path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// Uploaded to others, in total.
    pub uploaded: u64,
    /// What of `uploaded` the engine has counted since it last started the torrent: its own count
    /// begins at nothing each time, and after every restart of reIDM.
    #[serde(skip)]
    pub(crate) counted: u64,
    /// Peers connected now.
    pub peers: u32,
    /// How long it has been shared, in seconds, since it was finished or *Seed again*.
    #[serde(default, skip_serializing_if = "crate::is_zero")]
    pub seeded_secs: u64,
    /// Sharing it with others now that it is complete.
    pub seeding: bool,
    pub files: Vec<TorrentFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct TorrentFile {
    pub path: String,
    pub size: u64,
    /// Downloaded and checked.
    pub done: u64,
    pub selected: bool,
}

/// What a torrent holds, before adding it: for choosing its files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub name: String,
    pub info_hash: String,
    pub files: Vec<TorrentFile>,
    pub size: u64,
}

/// The BitTorrent session: started by the first torrent, ended when torrents are switched off.
#[derive(Default)]
pub(crate) struct Engine(std::sync::Mutex<Arc<tokio::sync::OnceCell<Arc<Session>>>>);

impl Engine {
    fn cell(&self) -> Arc<tokio::sync::OnceCell<Arc<Session>>> {
        self.0.lock().unwrap().clone()
    }

    fn get(&self) -> Option<Arc<Session>> {
        self.cell().get().cloned()
    }

    /// The session, if there is one, which is no longer the one in use.
    fn take(&self) -> Option<Arc<Session>> {
        std::mem::take(&mut *self.0.lock().unwrap()).get().cloned()
    }
}

pub(crate) fn is_magnet(url: &str) -> bool {
    url.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("magnet:"))
}

/// Whether `url` is a torrent rather than a file to fetch: a magnet link, or an address whose
/// file is a `.torrent`.
pub fn is_torrent_url(url: &str) -> bool {
    let u = url.trim();
    if is_magnet(u) {
        return true;
    }
    url::Url::parse(u).is_ok_and(|u| u.path().to_ascii_lowercase().ends_with(".torrent"))
}

/// The magnet link of the torrent whose info hash `text` is, as sites and chats give it, and nothing else:
/// 40 hex digits, or 32 letters and digits of base32.
pub fn magnet_of_hash(text: &str) -> Option<String> {
    let t = text.trim();
    t.bytes().all(|b| b.is_ascii_alphanumeric()).then(|| btih_hex(t)).flatten().map(|h| format!("magnet:?xt=urn:btih:{h}"))
}

/// The name a magnet link gives (`dn=`), if any.
pub fn magnet_name(url: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    q.split('&').find_map(|kv| kv.strip_prefix("dn=")).map(|v| percent_encoding::percent_decode_str(&v.replace('+', " ")).decode_utf8_lossy().into_owned()).filter(|n| !n.is_empty())
}

/// The peers a magnet link names (`x.pe=host:port`), to try before any others: a seeder on
/// the same network, say, or one the link's site runs. At most [`NAMED_PEERS`] of them.
pub fn magnet_peers(url: &str) -> Vec<String> {
    let u = url.trim();
    if !is_magnet(u) {
        return Vec::new();
    }
    let Some((_, q)) = u.split_once('?') else { return Vec::new() };
    q.split('&')
        .filter_map(|kv| kv.strip_prefix("x.pe="))
        .map(|v| percent_encoding::percent_decode_str(v).decode_utf8_lossy().trim().to_string())
        .filter(|v| !v.is_empty())
        .take(NAMED_PEERS)
        .collect()
}

/// The most peers taken from a magnet link or a request: a link is a stranger's text, and each
/// named host may cost a look-up.
const NAMED_PEERS: usize = 20;

/// Peers as the engine takes them. `ip:port` is used as it is; `host:port` is looked up, briefly,
/// and a name that doesn't resolve in time is left out rather than waited on.
async fn peer_addrs(peers: &[String]) -> Vec<std::net::SocketAddr> {
    let mut out: Vec<std::net::SocketAddr> = Vec::new();
    for p in peers.iter().take(NAMED_PEERS) {
        match p.parse::<std::net::SocketAddr>() {
            Ok(a) => out.push(a),
            Err(_) => match tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host(p.as_str())).await {
                Ok(Ok(found)) => out.extend(found.take(2)),
                _ => tracing::info!("torrent peer {p:?} was left out: it is not an address, or its name did not resolve"),
            },
        }
    }
    let mut seen = HashSet::new();
    out.retain(|a| seen.insert(*a));
    out
}

/// Whether the settings' patterns leave out a torrent's file. `path` is the file's path inside
/// the torrent, with `/` between folders; a pattern with a `/` is matched against all of it,
/// any other against the file's name alone.
pub fn left_out(patterns: &[String], path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    patterns.iter().any(|p| crate::hf::glob(p, if p.contains('/') { path } else { name }))
}

/// Which of a torrent's files to download when none were chosen by hand: all but those the
/// patterns leave out. `None` means every file — also when the patterns would leave out all of
/// them, which is likelier a pattern too wide than a wish to download nothing.
pub fn leave_out_selection(patterns: &[String], paths: &[String]) -> Option<Vec<bool>> {
    if patterns.is_empty() {
        return None;
    }
    let keep: Vec<bool> = paths.iter().map(|p| !left_out(patterns, p)).collect();
    (keep.iter().any(|k| *k) && keep.iter().any(|k| !*k)).then_some(keep)
}

fn hash_hex(h: &librqbit::dht::Id20) -> String {
    h.as_string()
}

/// librqbit's limits want a non-zero `u32`; reIDM's 0 means none.
fn limit(bps: u64) -> Option<NonZeroU32> {
    NonZeroU32::new(bps.min(u32::MAX as u64) as u32)
}

/// The largest `.torrent` file reIDM reads. Real ones are kilobytes to a few megabytes (a
/// torrent of tens of thousands of files with small pieces); anything bigger is not one, and an
/// address that streams without end must not be read into memory until it runs out.
pub const MAX_TORRENT_FILE: usize = 10 << 20;

/// A response's body, at most `cap` bytes of it, failing when the server pauses longer than
/// `stall` between two pieces. `Content-Length` is checked first, but a chunked body says
/// nothing up front, so the count is kept while reading as well.
pub(crate) async fn read_capped(resp: reqwest::Response, cap: usize, stall: Duration, what: &str) -> Result<Vec<u8>> {
    use futures_util::StreamExt;
    let too_big = || anyhow!("{what} is larger than {} MiB; not reading it", cap >> 20);
    if resp.content_length().is_some_and(|n| n > cap as u64) {
        return Err(too_big());
    }
    let mut body = resp.bytes_stream();
    let mut out = Vec::new();
    loop {
        match tokio::time::timeout(stall, body.next()).await {
            Err(_) => bail!("the server stopped sending {what}"),
            Ok(None) => return Ok(out),
            Ok(Some(chunk)) => {
                let chunk = chunk.map_err(reqwest::Error::without_url)?;
                if out.len() + chunk.len() > cap {
                    return Err(too_big());
                }
                out.extend_from_slice(&chunk);
            }
        }
    }
}

/// A `.torrent` file kept on disk, read with the same limit.
fn read_torrent_file(f: &Path) -> Result<Vec<u8>> {
    let len = std::fs::metadata(f).with_context(|| format!("cannot read {}", f.display()))?.len();
    if len > MAX_TORRENT_FILE as u64 {
        bail!("{} is larger than {} MiB, too large to be a .torrent", f.display(), MAX_TORRENT_FILE >> 20);
    }
    std::fs::read(f).with_context(|| format!("cannot read {}", f.display()))
}

/// The torrents being taken out of each manager's session right now (see
/// [`Manager::forget_torrent`]): each flips to `true` once its removal, files and all, is over.
/// Keyed by the manager and the info hash, so a torrent added again while its old copy is still
/// being removed waits for that copy — and tests that run several managers in one process don't
/// wait on each other.
struct Pending {
    tx: tokio::sync::watch::Sender<bool>,
    rx: tokio::sync::watch::Receiver<bool>,
}

static FORGETTING: std::sync::Mutex<BTreeMap<usize, BTreeMap<String, Pending>>> = std::sync::Mutex::new(BTreeMap::new());

/// What [`Manager::add_to_session`] decided: where the torrent's files go, and whether that is
/// reIDM carrying on its own files there.
struct Target {
    folder: PathBuf,
    /// What the list shows: the one file, or the folder of several.
    path: PathBuf,
    resuming: bool,
}

impl Manager {
    fn manager_key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    /// Add a torrent from a `.torrent` file's bytes: a copy is kept in the data folder, and the
    /// download is known by its info hash, as one added by magnet link is.
    /// `peers` (`ip:port` or `host:port`) are tried before any others; `dir` is its folder when
    /// not the usual one.
    pub fn add_torrent_file(&self, bytes: &[u8], files: Option<Vec<usize>>, peers: Vec<String>, dir: Option<PathBuf>, opts: AddOptions) -> Result<AddOutcome> {
        if bytes.len() > MAX_TORRENT_FILE {
            bail!("that file is larger than {} MiB, too large to be a .torrent", MAX_TORRENT_FILE >> 20);
        }
        let meta = librqbit::torrent_from_bytes(bytes).map_err(|e| anyhow!("not a .torrent file: {e}"))?;
        let hash = hash_hex(&meta.info_hash);
        let name = meta.info.data.name.as_ref().map(|n| String::from_utf8_lossy(n.as_ref()).into_owned()).unwrap_or_default();
        let file = self.keep_torrent_file(&hash, bytes)?;
        let enc = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
        let url = format!("magnet:?xt=urn:btih:{hash}{}", if name.is_empty() { String::new() } else { format!("&dn={}", enc(&name)) });
        let req = Request { url, torrent: Some(TorrentRequest { files, file: Some(file), peers }), dir, ..Default::default() };
        self.add_with(req, opts)
    }

    /// Keep a `.torrent` in the data folder, named by its info hash.
    fn keep_torrent_file(&self, hash: &str, bytes: &[u8]) -> Result<PathBuf> {
        let dir = self.data_dir().join("torrents").join("files");
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(format!("{hash}.torrent"));
        std::fs::write(&file, bytes)?;
        Ok(file)
    }

    /// Fetch a `.torrent` from the web, with the download's cookies, referer and user agent (a
    /// private tracker's site wants them), and at most [`MAX_TORRENT_FILE`] of it.
    pub(crate) async fn fetch_torrent_file(&self, req: &Request) -> Result<Vec<u8>> {
        let (ask, within) = (self.asker(req), Duration::from_secs(30));
        let r = Self::answer(&req.url, within, self.ask_for(&ask, &[])).await?;
        read_capped(accepted(r)?, MAX_TORRENT_FILE, Duration::from_secs(30), "that .torrent").await
    }

    /// Fails when torrents are switched off.
    pub(crate) fn torrents_allowed(&self) -> Result<()> {
        if !self.0.settings.lock().unwrap().torrents {
            bail!("torrents are switched off in reIDM (Options › Torrents)");
        }
        Ok(())
    }

    /// After a change of the settings: with torrents switched off, end the engine and all that it
    /// does. The torrents being downloaded stop as if paused; what was shared no longer is.
    pub(crate) fn torrents_switched(&self) {
        if self.torrents_allowed().is_ok() {
            return;
        }
        let Some(s) = self.0.torrents.take() else { return };
        // The next session is told its limits anew.
        self.0.torrent_up_bps.store(u64::MAX, Ordering::Relaxed);
        self.0.torrent_down_bps.store(u64::MAX, Ordering::Relaxed);
        {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let theirs: Vec<u64> = db.items.values().filter(|i| i.request.torrent.is_some()).map(|i| i.id).collect();
            for id in theirs {
                if let Some(l) = live.get(&id) {
                    l.cancel.set();
                }
                if let Some(t) = db.items.get_mut(&id).and_then(|i| i.torrent.as_mut()) {
                    t.seeding = false;
                    t.peers = 0;
                }
            }
        }
        tracing::info!("torrents are switched off; the torrent engine ends");
        tokio::spawn(async move { s.stop().await });
    }

    /// At start-up: if the list has torrents still seeding, start the session so they carry on.
    /// (Unfinished ones start with their turn in the queue.)
    pub async fn resume_seeding(&self) {
        let seeding = self.0.db.lock().unwrap().items.values().any(|i| i.status == Status::Done && i.torrent.as_ref().is_some_and(|t| t.seeding));
        if seeding && self.torrents_allowed().is_ok() {
            if let Err(e) = self.session().await {
                tracing::warn!("torrents can't seed: {e:#}");
            }
        }
    }

    /// The torrent session, started the first time a torrent needs it.
    pub(crate) async fn session(&self) -> Result<Arc<Session>> {
        self.torrents_allowed()?;
        let cell = self.0.torrents.cell();
        let init = cell
            .get_or_try_init(|| async {
                let settings = self.settings();
                let dir = self.data_dir().join("torrents");
                std::fs::create_dir_all(&dir)?;
                let (me, saved) = (self.clone(), dir.join("session.json"));
                tokio::task::spawn_blocking(move || me.mend_session(&saved)).await.map_err(|e| anyhow!("cannot read the torrent session: {e}"))?;
                let dht = || librqbit::DhtSessionConfig {
                    persistence: Some(librqbit::dht::DhtPersistenceConfig { config_filename: Some(dir.join("dht.json")), ..Default::default() }),
                    ..Default::default()
                };
                let opts = |port: u16| SessionOptions {
                    dht: settings.torrent_dht.then(dht),
                    fastresume: true,
                    persistence: Some(SessionPersistenceConfig::Json { folder: Some(dir.clone()) }),
                    listen: Some(ListenerOptions {
                        mode: LISTENER,
                        listen_addr: (std::net::Ipv6Addr::UNSPECIFIED, port).into(),
                        // Ask the router to forward the port, so peers can reach us too.
                        enable_upnp_port_forwarding: port != 0,
                        ..Default::default()
                    }),
                    ratelimits: librqbit::limits::LimitsConfig { upload_bps: limit(settings.upload_limit), download_bps: limit(settings.effective_limit()) },
                    client_name_and_version: Some(concat!("reIDM ", env!("CARGO_PKG_VERSION")).into()),
                    // The performance preset's: fewer peers is less work for an old computer.
                    peer_limit: Some(settings.performance.torrent_peers()),
                    // Peers through the SOCKS5 proxy, when the user asked for that.
                    connect: settings.proxy.for_torrents().map(|u| librqbit::ConnectionOptions { proxy_url: Some(u), ..Default::default() }),
                    ..Default::default()
                };
                // What the engine's own connections to trackers encrypt with; it asks for the program's.
                let _ = crate::certs::provider().as_ref().clone().install_default();
                let session = match Session::new_with_opts(settings.default_dir.clone(), opts(settings.torrent_port)).await {
                    Ok(s) => s,
                    // The port is taken (another client, another reIDM): any free one will do.
                    Err(e) if settings.torrent_port != 0 => {
                        tracing::warn!("torrent port {} unavailable ({e:#}); using another", settings.torrent_port);
                        Session::new_with_opts(settings.default_dir.clone(), opts(0)).await?
                    }
                    Err(e) => return Err(e),
                };
                self.reconcile(&session).await;
                // The background work holds the manager weakly, and ends with it.
                let (me, s) = (Arc::downgrade(&self.0), Arc::downgrade(&session));
                tokio::spawn(async move { watch_seeding(me, s).await });
                let (me, s) = (Arc::downgrade(&self.0), Arc::downgrade(&session));
                tokio::spawn(async move { share_the_limit(me, s).await });
                anyhow::Ok(session)
            });
        // Nothing else in reIDM can cancel this; without a limit a network stack that never
        // finishes starting would keep every torrent (and the API calls waiting on them) stuck.
        // The cell is left unset, so the next try starts again.
        let s = tokio::time::timeout(OP_WAIT, init)
            .await
            .map_err(|_| anyhow!("the torrent engine did not start within {}s", OP_WAIT.as_secs()))??;
        // Switched off while it started: nobody else knows of it.
        if let Err(e) = self.torrents_allowed() {
            s.stop().await;
            return Err(e);
        }
        Ok(s.clone())
    }

    /// Look over the engine's saved session before it is opened.
    ///
    /// One that can't be read (the engine writes it without flushing it, so a power cut can leave
    /// it empty) would end every torrent at each start: it is put aside. Nothing is lost with it,
    /// since the list knows each torrent's file and folder, and each is added again at its turn.
    ///
    /// A finished torrent whose files were deleted or moved since leaves the session, and stops
    /// sharing. The engine creates the missing files again, empty, as soon as it restores it, and
    /// would then download all of it anew, with the row saying finished all the while.
    fn mend_session(&self, saved: &Path) {
        let Ok(text) = std::fs::read(saved) else { return };
        let mut session: serde_json::Value = match serde_json::from_slice(&text) {
            Ok(v @ serde_json::Value::Object(_)) if v["torrents"].is_object() => v,
            _ => {
                let aside = saved.with_file_name(format!("session.json.damaged-{}", crate::now_secs()));
                match std::fs::rename(saved, &aside) {
                    Ok(()) => tracing::warn!("the torrent session's file was damaged, and is now {}: the torrents are added again from the list", aside.display()),
                    Err(e) => tracing::warn!("the torrent session's file is damaged and can't be put aside: {e}"),
                }
                return;
            }
        };
        let finished: Vec<_> = self.0.db.lock().unwrap().items.values().filter(|i| i.status == Status::Done && i.torrent.is_some()).cloned().collect();
        let gone: HashMap<String, u64> = finished.iter().filter(|i| files_gone(i)).filter_map(|i| i.torrent.as_ref().map(|t| (t.info_hash.clone(), i.id))).collect();
        let Some(torrents) = session["torrents"].as_object_mut().filter(|_| !gone.is_empty()) else { return };
        let before = torrents.len();
        torrents.retain(|_, t| !t["info_hash"].as_str().is_some_and(|h| gone.contains_key(&h.to_ascii_lowercase())));
        if torrents.len() < before {
            // Beside it and then in its place, so that a crash here can't damage it either.
            let new = saved.with_file_name("session.json.new");
            let written = serde_json::to_vec(&session).map_err(std::io::Error::from).and_then(|b| std::fs::write(&new, b)).and_then(|()| std::fs::rename(&new, saved));
            if let Err(e) = written {
                tracing::warn!("the torrent session can't be saved: {e}");
            }
        }
        for id in gone.into_values() {
            self.stop_sharing(id, "its files were deleted, moved or changed");
        }
    }

    /// Take away the empty files the engine made for those that weren't chosen, once torrent `id` is
    /// finished and not shared.
    ///
    /// The engine opens every file of a torrent and keeps it open: one deleted under it would take
    /// what is fetched for it later into nothing, and a session that starts again would make it anew. So
    /// the engine lets go of the torrent first. Sharing it again, or choosing more of its files, gives
    /// it back, as after a restart.
    pub(crate) async fn drop_empty_files(&self, id: u64) {
        let _one_at_a_time = self.0.adding_torrent.lock().await;
        let Some(s) = self.0.torrents.get() else { return };
        // Looked at once it is this one's turn: it may be shared, downloaded or gone by now.
        let it = self.get(id).filter(|i| i.status == Status::Done && !self.0.live.lock().unwrap().contains_key(&id));
        let Some((t, path)) = it.and_then(|i| Some((i.torrent?, i.path))).filter(|(t, _)| !t.seeding && t.files.iter().any(|f| !f.selected)) else { return };
        if let Some(h) = Self::handle(&s, &t.info_hash) {
            let id = librqbit::api::TorrentIdOrHash::Id(h.id());
            drop(h);
            if let Err(e) = bounded(s.delete(id, false)).await {
                tracing::warn!("the torrent engine keeps {}: {e:#}", t.name);
                return;
            }
        }
        let _ = tokio::task::spawn_blocking(move || remove_empty_files(&t, &path)).await;
    }

    /// Mark a finished torrent as no longer shared, and say why in the log.
    fn stop_sharing(&self, id: u64, why: &str) {
        if let Some(t) = self.0.db.lock().unwrap().items.get_mut(&id).and_then(|i| i.torrent.as_mut()).filter(|t| t.seeding) {
            t.seeding = false;
            t.peers = 0;
            tracing::warn!("torrent {id} is no longer shared: {why}");
        }
        self.save();
    }

    /// Bring the session's torrents in line with the list after a start: ones the list no
    /// longer has go, finished ones still seeding carry on, and the rest wait for a slot.
    async fn reconcile(&self, s: &Arc<Session>) {
        let wanted: HashMap<String, (Status, bool)> =
            self.0.db.lock().unwrap().items.values().filter_map(|i| i.torrent.as_ref().map(|t| (t.info_hash.clone(), (i.status.clone(), t.seeding)))).collect();
        let present: Vec<(usize, String, Arc<librqbit::ManagedTorrent>)> = s.with_torrents(|it| it.map(|(id, h)| (id, hash_hex(&h.info_hash()), h.clone())).collect());
        for (id, hash, h) in present {
            match wanted.get(&hash) {
                None => {
                    let _ = s.delete(librqbit::api::TorrentIdOrHash::Id(id), false).await;
                }
                Some((Status::Done, true)) => {
                    if h.is_paused() {
                        let _ = bounded(s.unpause(&h)).await;
                    }
                }
                Some((Status::Done, false)) => let_go(s, &h).await,
                Some(_) => {
                    if !h.is_paused() {
                        let _ = bounded(s.pause(&h)).await;
                    }
                }
            }
        }
    }

    /// The torrent with this info hash in the session.
    fn handle(s: &Session, hash: &str) -> Option<Arc<librqbit::ManagedTorrent>> {
        s.with_torrents(|it| it.map(|(_, h)| h.clone()).find(|h| hash_hex(&h.info_hash()) == hash))
    }

    /// What a torrent holds, without downloading it — for a magnet link, once peers have
    /// answered with its description, which can take a while.
    pub async fn inspect_torrent(&self, url: Option<&str>, bytes: Option<Vec<u8>>) -> Result<TorrentInfo> {
        let s = self.session().await?;
        let of_hash = url.and_then(magnet_of_hash);
        let url = of_hash.as_deref().or(url);
        let bytes = match (bytes, url) {
            (Some(b), _) if b.len() > MAX_TORRENT_FILE => bail!("that file is larger than {} MiB, too large to be a .torrent", MAX_TORRENT_FILE >> 20),
            (Some(b), _) => Some(b),
            // A .torrent on the web is fetched here, within the size limit, not by the engine.
            (None, Some(u)) if !u.trim().to_ascii_lowercase().starts_with("magnet:") => Some(self.fetch_torrent_file(&Request { url: u.trim().to_string(), ..Default::default() }).await?),
            (None, Some(_)) => None,
            (None, None) => bail!("give a magnet link, a .torrent address, or a .torrent file"),
        };
        let peers = match bytes {
            None => peer_addrs(&magnet_peers(url.unwrap_or_default())).await,
            Some(_) => Vec::new(),
        };
        let add = match bytes {
            Some(b) => AddTorrent::from_bytes(b),
            None => AddTorrent::from_url(url.unwrap_or_default().trim().to_string()),
        };
        let opts = AddTorrentOptions { list_only: true, initial_peers: (!peers.is_empty()).then_some(peers), ..Default::default() };
        let r = tokio::time::timeout(Duration::from_secs(120), s.add_torrent(add, Some(opts)))
            .await
            .context("no peer described the torrent within two minutes; it may have no one sharing it")??;
        let AddTorrentResponse::ListOnly(l) = r else {
            bail!("that torrent is already in reIDM");
        };
        let mut files: Vec<TorrentFile> = l.info.iter_file_details().map(|f| TorrentFile { path: f.filename.to_vec().join("/"), size: f.len, done: 0, selected: true }).collect();
        // Those the settings leave out come unticked; the user may still tick them.
        let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        if let Some(keep) = leave_out_selection(&self.settings().torrent_leave_out, &paths) {
            for (f, k) in files.iter_mut().zip(keep) {
                f.selected = k;
            }
        }
        Ok(TorrentInfo {
            name: l.info.name().map(|n| n.to_string()).unwrap_or_default(),
            info_hash: hash_hex(&l.info_hash),
            size: files.iter().map(|f| f.size).sum(),
            files,
        })
    }

    /// Wait until every torrent this manager is taking out of its session is gone. A torrent
    /// started again ("Start again", or a re-add after Remove) must not find the old one still
    /// there: it would carry on with that handle, whose files the pending removal then deletes
    /// from under it. False when one is still being removed after [`FORGET_WAIT`].
    async fn forgotten(&self) -> bool {
        let pending: Vec<tokio::sync::watch::Receiver<bool>> = FORGETTING.lock().unwrap().get(&self.manager_key()).map(|m| m.values().map(|p| p.rx.clone()).collect()).unwrap_or_default();
        let deadline = tokio::time::Instant::now() + FORGET_WAIT;
        for mut rx in pending {
            // An error means the removal's task ended (it was the last sender): done as well.
            if tokio::time::timeout_at(deadline, rx.wait_for(|done| *done)).await.is_err() {
                return false;
            }
        }
        true
    }

    /// Register that this torrent is being taken out, and return the switch that ends the wait
    /// once it is gone. Called when the removal starts — before the running copy has drained —
    /// so a torrent added again right then cannot slip in and adopt the handle being removed.
    pub(crate) fn mark_forgetting(&self, hash: &str) -> tokio::sync::watch::Sender<bool> {
        let mut all = FORGETTING.lock().unwrap();
        let list = all.entry(self.manager_key()).or_default();
        // Those already over need no waiting for; dropping them keeps the list short.
        list.retain(|_, p| !*p.rx.borrow());
        if let Some(p) = list.get(hash) {
            return p.tx.clone();
        }
        let (tx, rx) = tokio::sync::watch::channel(false);
        list.insert(hash.to_string(), Pending { tx: tx.clone(), rx });
        tx
    }

    /// Say whether torrent `id` counts as one of the downloads running at once; when it stops
    /// counting, the next one waiting starts.
    fn step_aside(&self, id: u64, live: &Live, aside: bool) {
        if live.aside.swap(aside, Ordering::SeqCst) != aside && aside {
            tracing::info!("download {id}: nothing has come for a while; it goes on trying, and others may run meanwhile");
            self.pump();
        }
    }

    /// Download a torrent. Ok(true) when complete (it then goes on seeding, if it should),
    /// Ok(false) when stopped.
    pub(crate) async fn run_torrent(&self, id: u64, live: Live, item: Item) -> Result<bool> {
        self.set_note(id, Some("starting BitTorrent"));
        let s = self.session().await?;
        if !self.forgotten().await {
            bail!("the old copy of this torrent is still being removed; try again in a moment");
        }

        let known = item.torrent.as_ref().and_then(|t| Self::handle(&s, &t.info_hash));
        let known_to_engine = known.is_some();
        let mut handle = match known {
            // One that failed (its disk filled, say) is added again over its files: the engine
            // would otherwise reopen them under the rules it was first added with.
            Some(h) if matches!(h.stats().state, librqbit::TorrentStatsState::Error) => {
                let _ = bounded(s.delete(librqbit::api::TorrentIdOrHash::Id(h.id()), false)).await;
                match self.add_to_session(id, &live, &s, &item).await? {
                    Some(h) => h,
                    None => return Ok(false),
                }
            }
            Some(h) => {
                if h.is_paused() {
                    unpause(&s, &h).await?;
                }
                h
            }
            None => match self.add_to_session(id, &live, &s, &item).await? {
                Some(h) => h,
                None => return Ok(false),
            },
        };

        let mut last_save = Instant::now();
        let mut last_space = Instant::now();
        let mut last_moved = (Instant::now(), 0);
        // Its copies on web sites, for when nobody shares it: fetched on the side, while peers may
        // still turn up. Dropped with this run, which stops it.
        let seeds = handle.with_metadata(|m| crate::webseed::seeds_of(&m.torrent_bytes, &item.request.url)).unwrap_or_default();
        let (mut web, got) = (tokio::task::JoinSet::new(), Arc::new(AtomicU64::new(0)));
        let mut web_from = Instant::now();
        // The engine loses count of a piece that was being checked when the torrent was paused: it is asked of
        // nobody again until the files are looked at anew. Once in a run, and only in one that goes on.
        let mut may_have_lost_one = known_to_engine;
        loop {
            // reIDM doesn't see the torrent engine's writes, so it looks at the space now and then.
            if last_space.elapsed() >= crate::SPACE_CHECK_EVERY {
                last_space = Instant::now();
                if let Some(it) = self.get(id).filter(|it| it.size.is_some_and(|sz| it.downloaded < sz)) {
                    if let Some(why) = self.short_of_space(&it).await {
                        live.stop_for_space(why);
                    }
                }
            }
            if live.cancel.load(Ordering::SeqCst) {
                let _ = bounded(s.pause(&handle)).await;
                if let Some(t) = self.0.db.lock().unwrap().items.get_mut(&id).and_then(|i| i.torrent.as_mut()) {
                    t.peers = 0;
                }
                return Ok(false);
            }
            let st = handle.stats();
            if let Some(e) = &st.error {
                bail!("{e}");
            }
            // Running here means running there. After a restart the session pauses what it
            // restored until its turn comes; a pause that lands while the torrent is still
            // checking its files leaves it paused once the check ends, after the unpause above
            // has already looked. So: whenever it is found paused, start it again.
            if matches!(st.state, librqbit::TorrentStatsState::Paused) {
                unpause(&s, &handle).await?;
            }
            self.record(id, &st);
            match web.try_join_next() {
                Some(Ok(Ok(n))) if n > 0 => {
                    tracing::info!("download {id}: {n} piece(s) came from its web site; checking them");
                    // The engine takes nothing on trust, and looks at what is there when it is
                    // given the torrent.
                    let _ = bounded(s.delete(librqbit::api::TorrentIdOrHash::Id(handle.id()), false)).await;
                    let now = self.get(id).context("the download was removed")?;
                    match self.add_to_session(id, &live, &s, &now).await? {
                        Some(h) => handle = h,
                        None => return Ok(false),
                    }
                    got.store(0, Ordering::Relaxed);
                    last_moved.0 = Instant::now();
                    continue;
                }
                Some(r) => {
                    if let Ok(Err(e)) = r {
                        tracing::info!("download {id}: no copy on the web to be had: {e:#}");
                    }
                    got.store(0, Ordering::Relaxed);
                    web_from = Instant::now() + WEB_AGAIN;
                }
                None => {}
            }
            if web.is_empty() && !seeds.is_empty() && !st.finished && last_moved.0.elapsed() >= WEB_AFTER && Instant::now() >= web_from {
                if let Some(work) = crate::webseed::Work::of(&s, &handle, seeds.clone()) {
                    let (me, live, got) = (self.clone(), live.clone(), got.clone());
                    web.spawn(async move { me.fetch_from_web_seeds(id, &live, work, &got).await });
                }
            }
            let moved = st.progress_bytes + got.load(Ordering::Relaxed);
            live.progress.store(moved.min(st.total_bytes), Ordering::Relaxed);
            // Checking what is on disk is work too, and ends by itself.
            if moved != last_moved.1 || matches!(st.state, librqbit::TorrentStatsState::Initializing { .. }) {
                last_moved = (Instant::now(), moved);
            }
            let left = st.total_bytes.saturating_sub(st.progress_bytes);
            if may_have_lost_one && !st.finished && left < A_FEW_PIECES && left < st.total_bytes / 10 && peers_of(&st) > 0 && last_moved.0.elapsed() >= LOST_AFTER {
                may_have_lost_one = false;
                tracing::info!("download {id}: only {left} bytes are missing, and they don't come; looking at what is there");
                let _ = bounded(s.delete(librqbit::api::TorrentIdOrHash::Id(handle.id()), false)).await;
                let now = self.get(id).context("the download was removed")?;
                match self.add_to_session(id, &live, &s, &now).await? {
                    Some(h) => handle = h,
                    None => return Ok(false),
                }
                last_moved.0 = Instant::now();
                continue;
            }
            self.step_aside(id, &live, last_moved.0.elapsed() >= STEPS_ASIDE_AFTER);
            let note = match &st.state {
                librqbit::TorrentStatsState::Initializing { .. } => Some("checking what is already on disk"),
                _ if got.load(Ordering::Relaxed) > 0 => Some("nobody is sharing it: fetching it from the web site that has a copy"),
                _ if st.progress_bytes == 0 && peers_of(&st) == 0 => Some("looking for peers"),
                _ => None,
            };
            self.set_note(id, note);
            if st.finished {
                // 0: not at all; above 0: until that ratio; below 0: for as long as reIDM runs.
                let seed = self.0.settings.lock().unwrap().seed_ratio != 0.0;
                if !seed {
                    let_go(&s, &handle).await;
                }
                if let Some(t) = self.0.db.lock().unwrap().items.get_mut(&id).and_then(|i| i.torrent.as_mut()) {
                    t.seeding = seed;
                }
                // Each file is marked as from the internet, as a browser's download would be.
                if let Some(it) = self.get(id).filter(|_| self.settings().mark_downloads) {
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Some(t) = &it.torrent {
                            let folder = t.folder.clone().or_else(|| it.path.parent().map(Path::to_path_buf));
                            for f in t.files.iter().filter(|f| f.selected) {
                                if let (Some(dir), Some(rel)) = (&folder, safe_relative_path(&f.path)) {
                                    crate::disk::mark_from_internet(&dir.join(rel), &it.request.url, it.request.referer.as_deref());
                                }
                            }
                        }
                    })
                    .await;
                }
                return Ok(true);
            }
            if last_save.elapsed() > Duration::from_secs(5) {
                self.save();
                last_save = Instant::now();
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Put a torrent the session doesn't have into it: read its description, decide where its
    /// files go, and add it. `None` when stopped meanwhile.
    async fn add_to_session(&self, id: u64, live: &Live, s: &Arc<Session>, item: &Item) -> Result<Option<Arc<librqbit::ManagedTorrent>>> {
        let req = item.request.torrent.clone().unwrap_or_default();
        let url = without_local_trackers(item.request.url.trim());
        let url = url.as_str();
        // The request's own peers, then those the magnet link names.
        let named: Vec<String> = req.peers.iter().cloned().chain(magnet_peers(url)).collect();
        let peers = peer_addrs(&named).await;
        // Its description first. A magnet link's comes from peers, which can take a while; it
        // is then kept as a .torrent, so this is asked of them only once.
        let bytes = match &req.file {
            Some(f) => {
                let f = f.clone();
                Some(tokio::task::spawn_blocking(move || read_torrent_file(&f)).await.map_err(|e| anyhow!("cannot read the torrent file: {e}"))??)
            }
            None if url.to_ascii_lowercase().starts_with("magnet:") => None,
            None => {
                self.set_note(id, Some("reading the torrent"));
                Some(self.fetch_torrent_file(&item.request).await?)
            }
        };
        let extra = self.settings().torrent_trackers;
        let mut lent = false;
        let add = match bytes {
            Some(b) => AddTorrent::from_bytes(b),
            None => {
                self.set_note(id, Some("asking peers for the torrent"));
                // Whether it is private is only known from its description. One that names a
                // tracker may be, and is announced to no other yet; one that names none has
                // nowhere of its own to be announced to.
                if !url.contains("&tr") && !url.contains("?tr") && !extra.is_empty() {
                    lent = true;
                    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
                    AddTorrent::from_url(extra.iter().fold(url.to_string(), |u, t| format!("{u}&tr={}", enc(t))))
                } else {
                    AddTorrent::from_url(url.to_string())
                }
            }
        };
        let asked = Instant::now();
        let describe = tokio::time::timeout(METADATA_WAIT, s.add_torrent(add, Some(AddTorrentOptions { list_only: true, initial_peers: (!peers.is_empty()).then(|| peers.clone()), ..Default::default() })));
        tokio::pin!(describe);
        let described = match tokio::time::timeout(STEPS_ASIDE_AFTER, unless_stopped(&live.cancel, &mut describe)).await {
            Ok(d) => d,
            Err(_) => {
                self.step_aside(id, live, true);
                unless_stopped(&live.cancel, describe).await
            }
        };
        self.step_aside(id, live, false);
        let Some(described) = described else { return Ok(None) };
        let described = described.map_err(|_| anyhow!("no peer described this torrent within {} minutes: nobody may be sharing it, or torrent traffic is blocked (a firewall or VPN). Resume to keep looking; DHT is in Options › Advanced", METADATA_WAIT.as_secs() / 60))??;
        if asked.elapsed() > Duration::from_secs(60) {
            tracing::info!("download {id}: a peer described the torrent after {}s", asked.elapsed().as_secs());
        }
        let AddTorrentResponse::ListOnly(l) = described else { bail!("the torrent could not be read") };
        let hash = hash_hex(&l.info_hash);
        let bytes = l.torrent_bytes.to_vec();
        let private = l.info.info().private;
        if private && lent {
            // Its description now names the trackers from the settings, and no others.
            bail!("this torrent is private, and its link doesn't say which tracker it belongs to: add its .torrent file, from the site it comes from");
        }

        // The same torrent twice (a magnet link with its hash in base32, the .torrent from
        // another site) would share one transfer and one set of files: removing either with
        // its files would delete the other's.
        let twin = self.0.db.lock().unwrap().items.values().find(|i| i.id != id && i.torrent.as_ref().is_some_and(|t| t.info_hash == hash)).map(|i| i.id);
        if let Some(other) = twin {
            bail!("this torrent is already in the list (download {other}); remove one of the two");
        }

        let file = match &req.file {
            Some(f) => f.clone(),
            None => {
                let (me, h, b) = (self.clone(), hash.clone(), bytes.clone());
                tokio::task::spawn_blocking(move || me.keep_torrent_file(&h, &b)).await.map_err(|e| anyhow!("cannot keep the torrent file: {e}"))??
            }
        };
        let name = l.info.name().map(|n| n.to_string()).unwrap_or_default();
        let details: Vec<(PathBuf, u64)> = l.info.iter_file_details().map(|f| (f.filename.to_pathbuf(), f.len)).collect();
        // Files not chosen by hand: all of them, but those the settings leave out.
        let selected: Option<Vec<usize>> = req.files.clone().or_else(|| {
            let paths: Vec<String> = l.info.iter_file_details().map(|f| f.filename.to_vec().join("/")).collect();
            let keep = leave_out_selection(&self.settings().torrent_leave_out, &paths)?;
            tracing::info!("download {id}: {} of the torrent's {} files left out, as Options › Torrents says", keep.iter().filter(|k| !**k).count(), keep.len());
            Some(keep.iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect())
        });
        let wanted: HashSet<usize> = selected.iter().flatten().copied().collect();
        let files: Vec<TorrentFile> = details
            .iter()
            .enumerate()
            .map(|(i, (p, len))| TorrentFile { path: p.to_string_lossy().into_owned(), size: *len, done: 0, selected: selected.is_none() || wanted.contains(&i) })
            .collect();

        // Where: recorded, and saved, before the engine creates a single file — so that from
        // then on the files there are known to be this torrent's own.
        //
        // The folder is read here, before the list is locked (see `free_names`): a stat on a
        // slow or synced folder must not hold up the window and every other download.
        let dir = {
            let db = self.0.db.lock().unwrap();
            db.items.get(&id).context("the download was removed")?.path.parent().context("download has no folder")?.to_path_buf()
        };
        let safe = sanitize_filename(if name.is_empty() { hash.as_str() } else { name.as_str() });
        let stem = Path::new(&safe).file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or(&safe).to_string();
        let (file_free, folders) = match details.as_slice() {
            [(file, _)] => {
                let path = dir.join(file);
                (!path.exists(), free_names(&dir, &stem, 8))
            }
            _ => (false, free_names(&dir, &safe, 8)),
        };
        let target = {
            let mut db = self.0.db.lock().unwrap();
            // Checked again, now that the awaits and disk work above are done: two adds of the
            // same torrent can both pass the first check, and the first to reach this lock takes
            // the hash. Without this, the second silently adopted the first's engine handle and
            // folder, and removing either with its files deleted the shared data.
            let twin = db.items.values().find(|i| i.id != id && i.torrent.as_ref().is_some_and(|t| t.info_hash == hash)).map(|i| i.id);
            if let Some(other) = twin {
                bail!("this torrent is already in the list (download {other}); remove one of the two");
            }
            let claimed: HashSet<PathBuf> = db.items.values().filter(|i| i.id != id).map(|i| i.path.clone()).collect();
            let it = db.items.get_mut(&id).context("the download was removed")?;
            let target = choose_target(it, &hash, &name, &details, &claimed, file_free, &folders)?;
            it.path = target.path.clone();
            if let Some(r) = it.request.torrent.as_mut() {
                r.file = Some(file);
                // Kept, so the engine is given the same choice when it adds the torrent again.
                r.files = selected.clone();
            }
            let t = it.torrent.get_or_insert_with(Default::default);
            t.info_hash = hash.clone();
            t.name = name;
            t.folder = Some(target.folder.clone());
            t.files = files;
            target
        };
        self.save();
        tokio::fs::create_dir_all(&target.folder).await?;

        let opts = AddTorrentOptions {
            output_folder: Some(target.folder.to_string_lossy().into_owned()),
            only_files: selected,
            // Private torrents are shared by a site's members: other trackers don't hear of them.
            trackers: (!private).then_some(extra).filter(|t| !t.is_empty()),
            // Only reIDM's own files are ever written over: those of a torrent it began, which
            // it is carrying on. A new torrent's files are created new, and the engine refuses
            // to touch any file that is already there.
            overwrite: target.resuming,
            initial_peers: (!peers.is_empty()).then_some(peers),
            ratelimits: librqbit::limits::LimitsConfig { upload_bps: None, download_bps: limit(item.speed_limit.unwrap_or(0)) },
            ..Default::default()
        };
        let one_at_a_time = self.0.adding_torrent.lock().await;
        let adding = tokio::time::timeout(OP_WAIT, s.add_torrent(AddTorrent::from_bytes(bytes), Some(opts)));
        let Some(added) = unless_stopped(&live.cancel, adding).await else { return Ok(None) };
        drop(one_at_a_time);
        let added = added.map_err(|_| anyhow!("the torrent engine did not answer within {}s", OP_WAIT.as_secs()))?;
        let added = added.map_err(|e| {
            // Only a file that is already there (the engine's create_new) gets the advice; a
            // permission error, a full disk or a bad name keeps its own explanation.
            let exists = e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::AlreadyExists));
            if exists {
                anyhow!("a file this torrent would create already exists in {}; reIDM won't write over it. Move it away and resume", target.folder.display())
            } else {
                e
            }
        })?;
        Ok(Some(added.into_handle().context("the torrent could not be added")?))
    }

    /// Copy a torrent's numbers into its row. True when anything shown changed.
    fn record(&self, id: u64, st: &librqbit::TorrentStats) -> bool {
        let mut db = self.0.db.lock().unwrap();
        let peers = peers_of(st);
        // Taking an item mutably counts as a change (and schedules a save), and this runs every
        // 500 ms for every torrent: look first, and only write when a number moved, so an idle
        // seed doesn't rewrite the list.
        let Some(it) = db.items.get(&id) else { return false };
        let fresh = |t: &TorrentStatus| st.uploaded_bytes.checked_sub(t.counted).unwrap_or(st.uploaded_bytes);
        let same = it.downloaded == st.progress_bytes
            && it.size == Some(st.total_bytes)
            && it.torrent.as_ref().is_none_or(|t| {
                t.counted == st.uploaded_bytes && t.peers == peers && t.files.iter().map(|f| f.done).eq(st.file_progress.iter().copied().take(t.files.len()))
            });
        if same {
            return false;
        }
        let Some(it) = db.items.get_mut(&id) else { return false };
        it.downloaded = st.progress_bytes;
        it.size = Some(st.total_bytes);
        if let Some(t) = it.torrent.as_mut() {
            t.uploaded += fresh(t);
            t.counted = st.uploaded_bytes;
            t.peers = peers;
            for (f, done) in t.files.iter_mut().zip(&st.file_progress) {
                f.done = *done;
            }
        }
        true
    }

    /// Start or stop sharing a finished torrent.
    pub async fn set_seeding(&self, id: u64, on: bool) -> Result<()> {
        let it = self.get(id).ok_or_else(|| anyhow!("no such download {id}"))?;
        let t = it.torrent.as_ref().filter(|_| it.status == Status::Done).context("only a finished torrent can be seeded")?;
        if on {
            let look = it.clone();
            // The engine would create what is missing and download it all again.
            if tokio::task::spawn_blocking(move || files_gone(&look)).await.unwrap_or(false) {
                bail!("the files of this torrent were deleted, moved or changed, so there is nothing to share. Put them back where they were, or download it again");
            }
        }
        let s = self.session().await?;
        // Not while the engine is letting go of it: see `drop_empty_files`.
        let one_at_a_time = self.0.adding_torrent.lock().await;
        let h = match Self::handle(&s, &t.info_hash) {
            Some(h) => h,
            // Not in the session any more: add it again over the files it has, where it put them.
            None if on => {
                let req = it.request.torrent.clone().unwrap_or_default();
                let add = match &req.file {
                    Some(f) => AddTorrent::from_bytes(read_torrent_file(f)?),
                    None => AddTorrent::from_url(it.request.url.clone()),
                };
                // The trackers of the settings, as when it was first added; a magnet link's take none.
                let public = req.file.as_ref().and_then(|f| read_torrent_file(f).ok()).is_some_and(|b| librqbit::torrent_from_bytes(b.as_slice()).is_ok_and(|t| !t.info.data.private));
                let trackers = Some(self.settings().torrent_trackers).filter(|t| public && !t.is_empty());
                let folder = t.folder.clone().or_else(|| it.path.parent().map(Path::to_path_buf)).context("no folder")?;
                let opts = AddTorrentOptions { output_folder: Some(folder.to_string_lossy().into_owned()), only_files: req.files.clone(), overwrite: true, trackers, ..Default::default() };
                bounded(s.add_torrent(add, Some(opts))).await?.into_handle().context("the torrent could not be added")?
            }
            None => return Ok(()),
        };
        if !on {
            let_go(&s, &h).await;
        } else if h.is_paused() {
            unpause(&s, &h).await?;
        }
        if let Some(t) = self.0.db.lock().unwrap().items.get_mut(&id).and_then(|i| i.torrent.as_mut()) {
            t.seeding = on;
            if on {
                t.seeded_secs = 0;
            } else {
                t.peers = 0;
            }
        }
        self.save();
        drop(one_at_a_time);
        if !on {
            self.drop_empty_files(id).await;
        }
        Ok(())
    }

    /// Take a torrent out of the session, with its files or without. It happens in the
    /// background; [`Manager::run_torrent`] waits for it before adding a torrent again. With no
    /// session or no copy of it in the engine there is nothing to ask: the files recorded in the
    /// list are deleted directly, so a torrent finished before a restart does not keep its files.
    pub(crate) fn forget_torrent(&self, t: TorrentStatus, item_path: PathBuf, how: Delete) {
        let delete_files = how == Delete::ForGood;
        let hash = t.info_hash.clone();
        let tx = self.mark_forgetting(&hash);
        let Some(s) = self.0.torrents.get() else {
            if delete_files {
                delete_recorded_files(&t, &item_path);
            }
            if how == Delete::Trash {
                trash_torrent(&t, &item_path);
            }
            let _ = tx.send(true);
            return;
        };
        let present = Self::handle(&s, &hash).is_some();
        if !present && delete_files {
            delete_recorded_files(&t, &item_path);
        }
        tokio::spawn(async move {
            if present {
                let id = librqbit::api::TorrentIdOrHash::Hash(librqbit::dht::Id20::from_str(&hash).unwrap_or_default());
                if let Err(e) = bounded(s.delete(id, delete_files)).await {
                    tracing::warn!("could not remove torrent {hash}: {e:#}");
                }
            }
            // Once the engine has let go of its files, so none is open while it moves.
            if how == Delete::Trash {
                let _ = tokio::task::spawn_blocking(move || trash_torrent(&t, &item_path)).await;
            }
            let _ = tx.send(true);
        });
    }

    /// New limits for the torrents: the upload limit, and the torrents' share of the global
    /// download limit. Called when the settings change, and every moment by
    /// [`share_the_limit`], as downloads start and stop.
    pub(crate) fn torrent_limits(&self) {
        let Some(s) = self.0.torrents.get() else { return };
        let (global, up) = {
            let st = self.0.settings.lock().unwrap();
            (st.effective_limit(), st.upload_limit)
        };
        let (torrents, all) = {
            let db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let torrents = live.keys().filter(|id| db.items.get(id).is_some_and(|i| i.request.torrent.is_some())).count();
            (torrents, live.len())
        };
        let down = torrent_share(global, torrents, all);
        // Only when it changed: librqbit's set_* rebuilds the limiter with a full burst, and
        // `share_the_limit` calls this every 500 ms — resetting it there let torrents run
        // two to three times over their share.
        if self.0.torrent_up_bps.swap(up, Ordering::Relaxed) != up {
            s.ratelimits.set_upload_bps(limit(up));
        }
        if self.0.torrent_down_bps.swap(down, Ordering::Relaxed) != down {
            s.ratelimits.set_download_bps(limit(down));
        }
    }
}

/// Where a torrent's files go, for [`Manager::add_to_session`]. A torrent reIDM began goes on
/// where it began. A new one never lands on anything already there — another download's file,
/// or the user's own: a torrent of several files gets a folder of its own named after it
/// (`Name (1)` when `Name` is taken), and a torrent of one file goes into the download's folder,
/// or, when a file of that name is already there, into a folder of its own beside it.
impl Manager {
    /// Choose again which of a torrent's files to download, after adding it. Files chosen now
    /// that are not complete make a finished torrent a download again; files no longer chosen
    /// stop downloading and keep what they have.
    pub async fn set_torrent_files(&self, id: u64, files: Vec<usize>) -> Result<()> {
        let it = self.get(id).ok_or_else(|| anyhow!("no such download {id}"))?;
        let t = it
            .torrent
            .as_ref()
            .filter(|t| !t.files.is_empty() && !t.info_hash.is_empty())
            .context("a torrent's files are known once it has started: start it first, or choose them in Add torrent")?;
        let count = t.files.len();
        let chosen: std::collections::BTreeSet<usize> = files.into_iter().collect();
        if chosen.is_empty() {
            bail!("choose at least one file; to download none of it, remove the torrent");
        }
        if let Some(bad) = chosen.iter().find(|i| **i >= count) {
            bail!("this torrent has {count} file(s); there is no file {bad}");
        }
        // The engine first. It keeps its own record of which files it fetches and would carry
        // on with the old choice when it next starts, so it is started now if need be.
        let s = self.session().await?;
        let one_at_a_time = self.0.adding_torrent.lock().await;
        if let Some(h) = Self::handle(&s, &t.info_hash) {
            if matches!(h.stats().state, librqbit::TorrentStatsState::Initializing { .. }) {
                bail!("it is checking what is already on disk; choose its files once that is done");
            }
            let set: HashSet<usize> = chosen.iter().copied().collect();
            bounded(s.update_only_files(&h, &set)).await?;
        }
        let more = {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get_mut(&id).context("the download was removed")?;
            if let Some(r) = it.request.torrent.as_mut() {
                r.files = (chosen.len() < count).then(|| chosen.iter().copied().collect());
            }
            let done = it.status == Status::Done;
            let t = it.torrent.as_mut().context("the download is no longer a torrent")?;
            for (i, f) in t.files.iter_mut().enumerate() {
                f.selected = chosen.contains(&i);
            }
            let size = t.files.iter().filter(|f| f.selected).map(|f| f.size).sum();
            let more = done && t.files.iter().any(|f| f.selected && f.done < f.size);
            if more {
                t.seeding = false;
                t.peers = 0;
                it.status = Status::Queued;
                it.finished_at = None;
            }
            it.size = Some(size);
            more
        };
        drop(one_at_a_time);
        self.save_now();
        if more {
            self.pump();
        }
        Ok(())
    }

    /// Add the `.torrent` files put in the watched folder (Options › Torrents), each once: an
    /// added one is renamed to `….torrent.added`, one that isn't a torrent to
    /// `….torrent.invalid`. A file changed in the last two seconds may still be being written,
    /// and waits for the next look. Returns how many were added.
    pub async fn check_watched_folder(&self) -> usize {
        let Some(dir) = self.settings().torrent_watch_dir.filter(|_| self.torrents_allowed().is_ok()) else { return 0 };
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.add_watched(&dir)).await.unwrap_or(0)
    }

    fn add_watched(&self, dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        let mut added = 0;
        for e in entries.flatten() {
            let path = e.path();
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("torrent")) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            let Ok(changed) = meta.modified() else { continue };
            if !meta.is_file() || changed.elapsed().is_ok_and(|age| age < Duration::from_secs(2)) {
                continue;
            }
            // One that could not be added or renamed is tried again only once it changes, so
            // a read-only folder doesn't add it, and log it, every few seconds.
            if WATCH_SKIPPED.lock().unwrap().get(&path) == Some(&changed) {
                continue;
            }
            // Looked at before it is read: a file of any size can be given this name.
            if meta.len() > MAX_TORRENT_FILE as u64 {
                tracing::warn!("{} is larger than {} MiB, too large to be a .torrent", path.display(), MAX_TORRENT_FILE >> 20);
                if rename_aside(&path, "invalid").is_err() {
                    WATCH_SKIPPED.lock().unwrap().insert(path, changed);
                }
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let suffix = match self.add_torrent_file(&bytes, None, Vec::new(), None, AddOptions::default()) {
                Ok(o) => {
                    // One already in the list is renamed as well, but not counted.
                    if matches!(o.outcome, Outcome::New) {
                        added += 1;
                    }
                    "added"
                }
                Err(e) if librqbit::torrent_from_bytes(&bytes).is_err() || bytes.len() > MAX_TORRENT_FILE => {
                    tracing::warn!("{}: {e:#}", path.display());
                    "invalid"
                }
                Err(e) => {
                    tracing::warn!("{} could not be added: {e:#}; it is tried again once it changes", path.display());
                    WATCH_SKIPPED.lock().unwrap().insert(path, changed);
                    continue;
                }
            };
            if let Err(e) = rename_aside(&path, suffix) {
                tracing::warn!("{} could not be renamed to show it was looked at ({e}); it won't be added again until it changes", path.display());
                WATCH_SKIPPED.lock().unwrap().insert(path, changed);
            }
        }
        added
    }

    /// Look at the watched folder every few seconds for as long as the service runs.
    pub(crate) fn spawn_torrent_watch(&self) {
        let me = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(WATCH_EVERY).await;
                let Some(inner) = me.upgrade() else { return };
                let n = Manager(inner).check_watched_folder().await;
                if n > 0 {
                    tracing::info!("added {n} torrent(s) from the watched folder");
                }
            }
        });
    }
}

/// How often the watched folder is looked at.
const WATCH_EVERY: Duration = Duration::from_secs(5);

/// Watched `.torrent` files that could not be added or renamed, with the time each was last
/// changed: left alone until that changes.
static WATCH_SKIPPED: std::sync::LazyLock<std::sync::Mutex<HashMap<PathBuf, std::time::SystemTime>>> = std::sync::LazyLock::new(Default::default);

/// Rename `path` to `<its name>.<suffix>`, or `<its name>.<n>.<suffix>` when that is taken.
fn rename_aside(path: &Path, suffix: &str) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for n in 1..100 {
        let to = path.with_file_name(if n == 1 { format!("{name}.{suffix}") } else { format!("{name}.{n}.{suffix}") });
        if !to.exists() {
            return std::fs::rename(path, to);
        }
    }
    Err(std::io::Error::other("too many earlier copies beside it"))
}

fn choose_target(
    it: &Item,
    hash: &str,
    name: &str,
    details: &[(PathBuf, u64)],
    claimed: &HashSet<PathBuf>,
    file_free: bool,
    folders: &[PathBuf],
) -> Result<Target> {
    if let Some(t) = it.torrent.as_ref().filter(|t| t.info_hash == hash) {
        // Begun by reIDM 0.7.0, which recorded no folder: its files are beside its path.
        let folder = t.folder.clone().or_else(|| it.path.parent().map(Path::to_path_buf)).context("download has no folder")?;
        return Ok(Target { folder, path: it.path.clone(), resuming: true });
    }
    let dir = it.path.parent().context("download has no folder")?.to_path_buf();
    let taken = |p: &Path| claimed.contains(p);
    let safe_name = sanitize_filename(if name.is_empty() { hash } else { name });
    match details {
        [(file, _)] => {
            let path = dir.join(file);
            if file_free && !taken(&path) {
                return Ok(Target { folder: dir, path, resuming: false });
            }
            let stem = Path::new(&safe_name).file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or(&safe_name).to_string();
            let folder = folders.iter().find(|f| !taken(f)).cloned().unwrap_or_else(|| unique_path(&dir, &stem, taken));
            Ok(Target { path: folder.join(file), folder, resuming: false })
        }
        _ => {
            let folder = folders.iter().find(|f| !taken(f)).cloned().unwrap_or_else(|| unique_path(&dir, &safe_name, taken));
            Ok(Target { path: folder.clone(), folder, resuming: false })
        }
    }
}

/// Whether a finished torrent's files are no longer there, whole, where reIDM put them. A look
/// at the disk: not for an async task.
fn files_gone(it: &Item) -> bool {
    let Some(t) = &it.torrent else { return false };
    let Some(folder) = t.folder.as_deref().or_else(|| it.path.parent()) else { return false };
    // Padding between the files of some torrents is listed with them, but never written.
    let padding = |p: &Path| p.starts_with(".pad") || p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("_____padding_file"));
    t.files.iter().filter(|f| f.selected && f.size > 0).filter_map(|f| safe_relative_path(&f.path).map(|p| (p, f.size))).any(|(p, size)| !padding(&p) && !std::fs::metadata(folder.join(p)).is_ok_and(|m| m.len() == size))
}

/// Keep only strictly relative paths inside a torrent folder so tampered metadata or lists
/// cannot touch files outside `folder`.
fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') {
        return None;
    }
    let norm = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for c in Path::new(&norm).components() {
        match c {
            std::path::Component::Normal(p) => out.push(p),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Delete the files a torrent's status records, and the directories that become empty — used
/// when the engine has no copy of the torrent to delete (one finished before a restart). Anything
/// else in the folder (another download's file, the user's) stays, and so does a folder that
/// still holds something.
/// Move a removed torrent's files to the Trash: a torrent of several files is a folder of its
/// own, which goes whole; one file goes alone, since its folder is the download folder.
fn trash_torrent(t: &TorrentStatus, item_path: &Path) {
    let own_folder = t.files.len() > 1 && t.folder.as_deref() == Some(item_path);
    let target = if own_folder { item_path.to_path_buf() } else { t.folder.as_ref().and_then(|f| t.files.first().and_then(|x| safe_relative_path(&x.path)).map(|r| f.join(r))).unwrap_or_else(|| item_path.to_path_buf()) };
    trash_or_keep(&target);
}

/// Delete the files that weren't chosen and hold nothing, and the folders that are empty without them.
/// One that shares a piece with a chosen file has a part of itself, and stays.
fn remove_empty_files(t: &TorrentStatus, item_path: &Path) {
    // Without a folder of its own the torrent has one file, and that was chosen.
    let Some(folder) = t.folder.as_deref().filter(|f| *f == item_path) else { return };
    for rel in t.files.iter().filter(|f| !f.selected).filter_map(|f| safe_relative_path(&f.path)) {
        let file = folder.join(&rel);
        if !file.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == 0) || std::fs::remove_file(&file).is_err() {
            continue;
        }
        for dir in rel.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
            // Refused while anything is in it.
            if std::fs::remove_dir(folder.join(dir)).is_err() {
                break;
            }
        }
    }
}

fn delete_recorded_files(t: &TorrentStatus, item_path: &Path) {
    let Some(folder) = &t.folder else { return };
    // Those not chosen as well: the engine makes every file of a torrent, if only an empty one.
    for f in &t.files {
        let Some(rel) = safe_relative_path(&f.path) else {
            tracing::warn!("ignoring unsafe torrent file path {:?}", f.path);
            continue;
        };
        let from = folder.join(rel);
        if let Err(e) = std::fs::remove_file(&from) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("could not delete {}: {e}", from.display());
            }
        }
    }
    fn prune(dir: &Path, depth: usize) {
        if depth > 64 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let dirs: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
        for d in dirs {
            prune(&d, depth + 1);
        }
        let _ = std::fs::remove_dir(dir);
    }
    if let Ok(rd) = std::fs::read_dir(folder) {
        let dirs: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
        for d in dirs {
            prune(&d, 0);
        }
    }
    // The torrent's own folder (its path is the folder) goes when nothing is left in it; a
    // single file's folder is the download folder, which is not ours to remove.
    if item_path == folder {
        let _ = std::fs::remove_dir(folder);
    }
}

/// The torrents' part of a global download limit (0: none), when `torrents` of `all` running
/// downloads are torrents: an even share per download, like yt-dlp's. What the torrents then
/// fetch is also counted against the allowance reIDM's own connections draw from, so together
/// they stay near the limit.
fn torrent_share(global: u64, torrents: usize, all: usize) -> u64 {
    if global == 0 || all == 0 || torrents >= all {
        return global;
    }
    // Never quite zero: librqbit reads 0 as "no limit".
    (global * torrents.max(1) as u64 / all as u64).max(1)
}

/// Why a torrent has been shared for long enough, if it has: `sent` times its size, for `secs`
/// seconds, the last `quiet` of them with nobody taking anything.
fn shared_enough(s: &crate::Settings, sent: f64, secs: u64, quiet: Duration) -> Option<String> {
    if s.seed_ratio >= 0.0 && sent >= s.seed_ratio {
        return Some(format!("shared to ratio {}", s.seed_ratio));
    }
    if s.seed_hours > 0 && secs >= u64::from(s.seed_hours) * 3600 {
        return Some(format!("shared for {} hours", s.seed_hours));
    }
    (s.seed_idle_minutes > 0 && quiet >= Duration::from_secs(u64::from(s.seed_idle_minutes) * 60)).then(|| format!("nobody took anything of it for {} minutes", s.seed_idle_minutes))
}

/// How much of the time a torrent was shared may be forgotten by a crash. Written with each look, an
/// idle one would have the list saved every three seconds.
const COUNTS_EVERY: Duration = Duration::from_secs(60);
/// So little missing, with nothing coming for so long although others share it, is no lack of peers.
const A_FEW_PIECES: u64 = 128 << 20;
const LOST_AFTER: Duration = Duration::from_secs(5 * 60);

/// Finished torrents that are seeding: keep their numbers current, and stop each once it has
/// shared as much as the share ratio says. Ends when the manager does.
async fn watch_seeding(me: std::sync::Weak<Inner>, session: std::sync::Weak<Session>) {
    // Those stopped while downloads are held (a metered connection, a data quota used up).
    let mut waiting: HashSet<u64> = HashSet::new();
    // By download: how long it was shared since that was last written down, what it had sent, and
    // when that last grew.
    let mut watched: HashMap<u64, (Duration, u64, Instant)> = HashMap::new();
    let mut looked = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let Some(inner) = me.upgrade() else { return };
        let m = Manager(inner);
        let Some(s) = m.0.torrents.get().or(session.upgrade()) else { return };
        // Torrents were switched off; another session has another of these.
        if !std::ptr::eq(session.as_ptr(), Arc::as_ptr(&s)) {
            return;
        }
        let settings = m.settings();
        let since = looked.elapsed();
        looked = Instant::now();
        // Only the seeding ones, picked out under the lock — not a copy of the whole list,
        // every few seconds, for as long as reIDM runs.
        let seeding: Vec<(u64, String)> = m
            .0
            .db
            .lock()
            .unwrap()
            .items
            .values()
            .filter(|i| i.status == Status::Done)
            .filter_map(|i| i.torrent.as_ref().filter(|t| t.seeding).map(|t| (i.id, t.info_hash.clone())))
            .collect();
        let mut changed = false;
        watched.retain(|id, _| seeding.iter().any(|(s, _)| s == id));
        for (id, hash) in seeding {
            let Some(h) = Manager::handle(&s, &hash) else { continue };
            // Sharing uses the connection as much as downloading does.
            if m.hold().is_some() {
                if !h.is_paused() && bounded(s.pause(&h)).await.is_ok() {
                    waiting.insert(id);
                }
            } else if waiting.remove(&id) {
                let _ = bounded(s.unpause(&h)).await;
            }
            let st = h.stats();
            // Finished, says the list, and yet it downloads: its files changed under it.
            if !st.finished && matches!(st.state, librqbit::TorrentStatsState::Live) {
                let_go(&s, &h).await;
                m.stop_sharing(id, "its files are no longer what was downloaded");
                continue;
            }
            changed |= m.record(id, &st);
            let (uploaded, before) = m.0.db.lock().unwrap().items.get(&id).and_then(|i| i.torrent.as_ref()).map_or((0, 0), |t| (t.uploaded, t.seeded_secs));
            let w = watched.entry(id).or_insert((Duration::ZERO, uploaded, Instant::now()));
            if uploaded != w.1 || h.is_paused() {
                (w.1, w.2) = (uploaded, Instant::now());
            }
            if !h.is_paused() {
                w.0 += since;
            }
            let secs = before + w.0.as_secs();
            let enough = if st.total_bytes == 0 { None } else { shared_enough(&settings, uploaded as f64 / st.total_bytes as f64, secs, w.2.elapsed()) };
            if w.0 >= COUNTS_EVERY || enough.is_some() {
                if let Some(t) = m.0.db.lock().unwrap().items.get_mut(&id).and_then(|i| i.torrent.as_mut()) {
                    t.seeded_secs = secs;
                }
                w.0 = Duration::ZERO;
                changed = true;
            }
            if let Some(why) = enough {
                let_go(&s, &h).await;
                if let Some(t) = m.0.db.lock().unwrap().items.get_mut(&id).and_then(|i| i.torrent.as_mut()) {
                    t.seeding = false;
                    t.peers = 0;
                }
                changed = true;
                tracing::info!("torrent {id}: {why}; stopped seeding");
                drop(h);
                m.drop_empty_files(id).await;
            }
        }
        // Saved only when something changed: an idle seed used to rewrite the list every 3 s.
        if changed {
            m.save();
        }
    }
}

/// Keep the torrents within their share of the global download limit as downloads come and
/// go, and count what they fetch against the allowance reIDM's own connections draw from, so
/// those leave room for it. Ends when the manager does.
async fn share_the_limit(me: std::sync::Weak<Inner>, session: std::sync::Weak<Session>) {
    let mut fetched: Option<u64> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let Some(inner) = me.upgrade() else { return };
        let m = Manager(inner);
        let Some(s) = m.0.torrents.get().or(session.upgrade()) else { return };
        // Torrents were switched off; another session has another of these.
        if !std::ptr::eq(session.as_ptr(), Arc::as_ptr(&s)) {
            return;
        }
        m.torrent_limits();
        let now = s.stats_snapshot().counters.fetched_bytes;
        if let Some(before) = fetched {
            let fresh = now.saturating_sub(before);
            if fresh > 0 {
                // Charged without waiting: the HTTP connections do the waiting, as if they had
                // fetched it themselves.
                m.0.limiter.charge(fresh);
            }
        }
        fetched = Some(now);
    }
}

/// Peers connected now, from librqbit's statistics.
fn peers_of(st: &librqbit::TorrentStats) -> u32 {
    st.live.as_ref().map_or(0, |l| l.snapshot.peer_stats.live)
}

/// `fut`, unless `cancel` is set first.
async fn unless_stopped<T>(cancel: &AtomicBool, fut: impl std::future::Future<Output = T>) -> Option<T> {
    tokio::select! {
        v = fut => Some(v),
        _ = async { while !cancel.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(100)).await } } => None,
    }
}

/// Start torrent `h`. The engine refuses one that somebody else (its start, the watch over what is
/// shared) has started in this very moment, which is what was wanted.
async fn unpause(s: &Arc<Session>, h: &Arc<librqbit::ManagedTorrent>) -> Result<()> {
    match bounded(s.unpause(h)).await {
        Err(e) if h.live().is_none() => Err(e),
        _ => Ok(()),
    }
}

/// A magnet link without the trackers that it gives an address in the local network, or on this computer:
/// asked, they are something else, a router say, and only the link's author knows what for.
fn without_local_trackers(magnet: &str) -> String {
    let local = |p: &str| {
        let Some(t) = p.strip_prefix("tr").map(|t| t.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit())).and_then(|t| t.strip_prefix('=')) else { return false };
        let t = percent_encoding::percent_decode_str(t).decode_utf8_lossy();
        let host = url::Url::parse(t.trim()).ok().and_then(|u| u.host_str().map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase())).unwrap_or_default();
        host == "localhost" || host.parse().is_ok_and(|ip| !crate::webseed::is_public(ip))
    };
    match magnet.split_once('?') {
        Some((m, q)) if q.split('&').any(local) => {
            tracing::info!("a magnet link names trackers in the local network, which are left out");
            format!("{m}?{}", q.split('&').filter(|p| !local(p)).collect::<Vec<_>>().join("&"))
        }
        _ => magnet.to_string(),
    }
}

/// Take a finished torrent that is no longer shared out of the engine; its files stay. Paused there it
/// would keep them open for writing: a program among them could then not be started, and others not be
/// opened by programs that want them to themselves. Shared again, they are checked once more.
async fn let_go(s: &Arc<Session>, h: &Arc<librqbit::ManagedTorrent>) {
    if let Err(e) = bounded(s.delete(librqbit::api::TorrentIdOrHash::Id(h.id()), false)).await {
        tracing::warn!("a finished torrent stays open: {e:#}");
        let _ = bounded(s.pause(h)).await;
    }
}

/// Run an engine call, but an engine that never answers becomes an error instead of a download
/// (and a slot, and the API calls waiting on it) stuck for ever.
async fn bounded<T, E: Into<anyhow::Error>>(fut: impl std::future::Future<Output = std::result::Result<T, E>>) -> Result<T> {
    tokio::time::timeout(OP_WAIT, fut)
        .await
        .map_err(|_| anyhow!("the torrent engine did not answer within {}s", OP_WAIT.as_secs()))?
        .map_err(Into::into)
}

/// A magnet link's info hash, the way the list knows it: 40 lower-case hex digits. Magnet links
/// may give it in base32 instead (32 letters and digits), which is the same torrent.
pub fn btih_hex(xt: &str) -> Option<String> {
    let h = xt.trim().strip_prefix("urn:btih:").or_else(|| xt.trim().strip_prefix("URN:BTIH:")).unwrap_or(xt.trim());
    if h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(h.to_ascii_lowercase());
    }
    if h.len() == 32 {
        let mut bits: u64 = 0;
        let mut n = 0;
        let mut out = String::with_capacity(40);
        for c in h.chars() {
            let v = match c.to_ascii_uppercase() {
                c @ 'A'..='Z' => c as u64 - 'A' as u64,
                c @ '2'..='7' => c as u64 - '2' as u64 + 26,
                _ => return None,
            };
            bits = (bits << 5) | v;
            n += 5;
            if n >= 8 {
                n -= 8;
                out.push_str(&format!("{:02x}", (bits >> n) & 0xff));
            }
        }
        return Some(out);
    }
    None
}

use std::collections::HashMap;
use std::str::FromStr;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torrent_is_shared_until_the_first_of_its_limits() {
        let mut s = crate::Settings::new(PathBuf::from("/dl"), 1, 1);
        let mins = |n: u64| Duration::from_secs(n * 60);
        assert!(shared_enough(&s, 0.99, 1 << 30, mins(1 << 20)).is_none(), "neither limit is set");
        assert!(shared_enough(&s, 1.0, 0, mins(0)).unwrap().contains("ratio"));
        (s.seed_ratio, s.seed_hours, s.seed_idle_minutes) = (-1.0, 2, 30);
        assert!(shared_enough(&s, 50.0, 7199, mins(29)).is_none());
        assert!(shared_enough(&s, 0.0, 7200, mins(0)).unwrap().contains("2 hours"));
        assert!(shared_enough(&s, 0.0, 0, mins(30)).unwrap().contains("30 minutes"));
    }

    #[test]
    fn torrents_are_recognised() {
        assert!(is_torrent_url("magnet:?xt=urn:btih:abc"));
        assert!(is_torrent_url("MAGNET:?xt=urn:btih:abc"));
        assert!(is_torrent_url("https://releases.example.org/debian-13.iso.torrent"));
        assert!(is_torrent_url("https://example.org/get/file.TORRENT?token=1"));
        assert!(!is_torrent_url("https://example.org/debian-13.iso"));
        assert!(!is_torrent_url("https://example.org/torrent?x=1"));
    }

    /// A manager off the network, and download 1 of it: a torrent of one small file, complete and
    /// shared by its engine.
    async fn sharing(name: &str) -> (Manager, PathBuf, Arc<librqbit::ManagedTorrent>) {
        let d = std::env::temp_dir().join(format!("reidm-share-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let dl = d.join("dl");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("a.bin"), vec![3u8; 100_000]).unwrap();
        let m = Manager::open(&d.join("data"), dl.clone(), 2).unwrap();
        m.update_settings(crate::SettingsPatch { torrent_dht: Some(false), torrent_port: Some(0), ..Default::default() }).unwrap();
        let made = librqbit::create_torrent(&dl.join("a.bin"), librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(65536) }, &librqbit::spawn_utils::BlockingSpawner::new(1)).await.unwrap();
        let hash = made.info_hash().as_string();
        let opts = AddTorrentOptions { output_folder: Some(dl.to_string_lossy().into()), overwrite: true, ..Default::default() };
        let h = m.session().await.unwrap().add_torrent(AddTorrent::from_bytes(made.as_bytes().unwrap()), Some(opts)).await.unwrap().into_handle().unwrap();
        let id = m.add_with(crate::Request { url: format!("magnet:?xt=urn:btih:{hash}"), ..Default::default() }, crate::AddOptions { later: true, ..Default::default() }).unwrap().id;
        assert_eq!(id, 1);
        let file = d.join("a.torrent");
        std::fs::write(&file, made.as_bytes().unwrap()).unwrap();
        if let Some(it) = m.0.db.lock().unwrap().items.get_mut(&id) {
            it.status = Status::Done;
            it.request.torrent = Some(crate::TorrentRequest { file: Some(file), ..Default::default() });
            it.torrent = Some(TorrentStatus { info_hash: hash, seeding: true, ..Default::default() });
        }
        (m, d, h)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sharing_waits_with_the_downloads_while_the_connection_is_metered() {
        let (m, d, h) = sharing("hold").await;
        let becomes = |paused: bool| {
            let h = h.clone();
            async move {
                let end = Instant::now() + Duration::from_secs(15);
                while h.is_paused() != paused {
                    assert!(Instant::now() < end, "paused: {}, not {paused}", h.is_paused());
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        becomes(false).await;
        m.set_hold(Some("the connection is metered".into()));
        becomes(true).await;
        assert!(m.get(1).unwrap().torrent.unwrap().seeding, "it is not over, only waiting");
        m.set_hold(None);
        becomes(false).await;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sharing_ends_after_its_hours_and_begins_from_zero_when_asked_again() {
        let (m, d, h) = sharing("hours").await;
        m.update_settings(crate::SettingsPatch { seed_ratio: Some(-1.0), seed_hours: Some(2), ..Default::default() }).unwrap();
        // All but the last seconds of them, from before a restart.
        m.0.db.lock().unwrap().items.get_mut(&1).unwrap().torrent.as_mut().unwrap().seeded_secs = 7197;
        let end = Instant::now() + Duration::from_secs(25);
        while m.get(1).unwrap().torrent.unwrap().seeding {
            assert!(Instant::now() < end, "still shared: {:?}", m.get(1).unwrap().torrent);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(m.get(1).unwrap().torrent.unwrap().seeded_secs >= 7200);
        let there = async |m: &Manager| Manager::handle(&m.session().await.unwrap(), &hash_hex(&h.info_hash())).is_some();
        assert!(!there(&m).await, "the engine has let go of it");
        m.set_seeding(1, true).await.unwrap();
        assert!(there(&m).await);
        assert_eq!(m.get(1).unwrap().torrent.unwrap().seeded_secs, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_uploaded_before_a_restart_still_counts() {
        let (m, d, h) = sharing("total").await;
        // The engine counts from nothing each time a torrent is started.
        let mut st = h.stats();
        for (now, total) in [(40, 40), (70, 70), (70, 70), (5, 75), (30, 100)] {
            st.uploaded_bytes = now;
            m.record(1, &st);
            assert_eq!(m.get(1).unwrap().torrent.unwrap().uploaded, total);
        }
        // And reIDM itself, started again, from what the list says.
        assert!(m.flush());
        let m2 = Manager::open(&d.join("data"), d.join("dl"), 2).unwrap();
        st.uploaded_bytes = 50;
        m2.record(1, &st);
        assert_eq!(m2.get(1).unwrap().torrent.unwrap().uploaded, 150);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_magnet_link_sends_nobody_into_the_local_network() {
        let link = "magnet:?xt=urn:btih:abc&dn=x&tr=http%3A%2F%2F192.168.1.1%2Fsetup&tr.1=udp://127.0.0.1:80&tr=http://localhost/a&tr=http%3A%2F%2F%5B%3A%3A1%5D%2Fa&tr=udp%3A%2F%2Ft.example%3A1337&tr=http://93.184.216.34/ann";
        assert_eq!(without_local_trackers(link), "magnet:?xt=urn:btih:abc&dn=x&tr=udp%3A%2F%2Ft.example%3A1337&tr=http://93.184.216.34/ann");
        assert_eq!(without_local_trackers("magnet:?xt=urn:btih:abc"), "magnet:?xt=urn:btih:abc");
    }

    #[test]
    fn a_link_may_hold_any_letter_anywhere() {
        // Its eighth byte is the middle of a letter: cut there, the link took its whole batch down.
        for u in ["ftp://ünicode.example/f", "magnetü", "ü", ""] {
            assert!(!is_torrent_url(u), "{u}");
            assert!(magnet_peers(u).is_empty(), "{u}");
        }
    }

    #[test]
    fn info_hashes_in_base32_are_the_same_as_in_hex() {
        let hex = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(btih_hex(&format!("urn:btih:{}", hex.to_uppercase())).as_deref(), Some(hex));
        assert_eq!(btih_hex("urn:btih:AERUKZ4JVPG66AJDIVTYTK6N54ASGRLH").as_deref(), Some(hex));
        assert_eq!(btih_hex("urn:btih:aeruKZ4JVPG66AJDIVTYTK6N54ASGRLH").as_deref(), Some(hex), "either case");
        assert_eq!(btih_hex("urn:btih:not-a-hash"), None);
        // Alone, it is that torrent's magnet link.
        for alone in [hex, " AERUKZ4JVPG66AJDIVTYTK6N54ASGRLH\n"] {
            assert_eq!(magnet_of_hash(alone), Some(format!("magnet:?xt=urn:btih:{hex}")));
        }
        for not in ["", "https://example.com/a", &hex[1..], &format!("{hex}0"), &format!("{hex} x"), "0123456789abcdef0123456789abcdef"] {
            assert_eq!(magnet_of_hash(not), None, "{not:?}");
        }
        let key = |u: &str| crate::url_key(&url::Url::parse(u).unwrap());
        assert_eq!(key(&format!("magnet:?xt=urn:btih:{hex}&dn=a")), key("magnet:?dn=b&xt=urn:btih:AERUKZ4JVPG66AJDIVTYTK6N54ASGRLH"));
    }

    #[test]
    fn torrents_get_their_share_of_the_global_limit() {
        assert_eq!(torrent_share(0, 1, 3), 0, "no limit, none for them either");
        assert_eq!(torrent_share(900, 1, 1), 900, "alone, all of it");
        assert_eq!(torrent_share(900, 1, 3), 300);
        assert_eq!(torrent_share(900, 2, 3), 600);
        // Only seeding (nothing of theirs running): what one more download would get.
        assert_eq!(torrent_share(900, 0, 2), 450);
        assert_eq!(torrent_share(900, 0, 0), 900);
        assert_eq!(torrent_share(1, 1, 5), 1, "never 0, which would mean no limit");
    }

    #[test]
    fn magnet_names() {
        assert_eq!(magnet_name("magnet:?xt=urn:btih:abc&dn=Big+Buck+Bunny%20%282008%29").as_deref(), Some("Big Buck Bunny (2008)"));
        assert_eq!(magnet_name("magnet:?xt=urn:btih:abc"), None);
    }

    #[test]
    fn a_magnet_links_named_peers() {
        let m = "magnet:?xt=urn:btih:abc&x.pe=192.168.1.9%3A6881&dn=x&x.pe=[::1]:51413&x.pe=seed.example.org:6881&x.pe=";
        assert_eq!(magnet_peers(m), ["192.168.1.9:6881", "[::1]:51413", "seed.example.org:6881"]);
        assert!(magnet_peers("https://example.com/a.torrent?x.pe=1.2.3.4:1").is_empty(), "only a magnet link names peers");
        let many = format!("magnet:?xt=urn:btih:abc{}", "&x.pe=10.0.0.1:1".repeat(100));
        assert_eq!(magnet_peers(&many).len(), NAMED_PEERS, "a link can't make reIDM look up hundreds of hosts");
    }

    #[tokio::test]
    async fn named_peers_become_addresses_and_unresolvable_ones_are_left_out() {
        let got = peer_addrs(&["127.0.0.1:6881".into(), "[::1]:6881".into(), "127.0.0.1:6881".into(), "no port".into(), "localhost:7000".into()]).await;
        assert_eq!(&got[..2], &["127.0.0.1:6881".parse::<std::net::SocketAddr>().unwrap(), "[::1]:6881".parse().unwrap()], "kept as given, once each");
        assert!(got[2..].iter().all(|a| a.port() == 7000 && a.ip().is_loopback()), "{got:?}");
    }

    #[test]
    fn the_settings_leave_out_files_by_name_or_by_path() {
        let pats = vec!["*.nfo".to_string(), "sample*".into(), "Extras/*".into()];
        assert!(left_out(&pats, "Film/film.NFO"), "by name, ignoring case, in any folder");
        assert!(left_out(&pats, "Film/Sample-film.mkv"));
        assert!(left_out(&pats, "Extras/making-of.mkv"), "a pattern with a / is matched against the path");
        assert!(!left_out(&pats, "Film/Extras/making-of.mkv"), "…all of it");
        assert!(!left_out(&pats, "Film/film.mkv"));
        let paths: Vec<String> = ["Film/film.mkv", "Film/film.nfo", "Film/sample.mkv"].map(String::from).to_vec();
        assert_eq!(leave_out_selection(&pats, &paths), Some(vec![true, false, false]));
        assert_eq!(leave_out_selection(&[], &paths), None, "no patterns: every file");
        assert_eq!(leave_out_selection(&["*".into()], &paths), None, "patterns that leave out everything leave out nothing");
        assert_eq!(leave_out_selection(&["*.iso".into()], &paths), None, "nothing left out: every file");
    }

    #[test]
    fn unsafe_torrent_paths_are_rejected_before_deletion() {
        assert_eq!(safe_relative_path("sub/file.bin"), Some(PathBuf::from("sub/file.bin")));
        assert_eq!(safe_relative_path(r"sub\file.bin"), Some(PathBuf::from("sub/file.bin")));
        assert_eq!(safe_relative_path("../escape.txt"), None);
        assert_eq!(safe_relative_path("a/../../escape.txt"), None);
        assert_eq!(safe_relative_path("/etc/passwd"), None);
        assert_eq!(safe_relative_path("a\0b"), None);

        let d = std::env::temp_dir().join(format!("reidm-tor-safe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let folder = d.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let outside = d.join("keep.txt");
        let inside = folder.join("ok.bin");
        std::fs::write(&outside, b"keep").unwrap();
        std::fs::write(&inside, b"bye").unwrap();

        let status = TorrentStatus {
            folder: Some(folder.clone()),
            files: vec![
                TorrentFile { path: "../keep.txt".into(), size: 4, done: 4, selected: true },
                TorrentFile { path: outside.to_string_lossy().into_owned(), size: 4, done: 4, selected: true },
                TorrentFile { path: "ok.bin".into(), size: 3, done: 3, selected: true },
            ],
            ..Default::default()
        };
        delete_recorded_files(&status, &folder);
        assert!(outside.exists(), "files outside the torrent folder must never be deleted");
        assert!(!inside.exists(), "valid files inside the folder are deleted");
        let _ = std::fs::remove_dir_all(&d);
    }
}
