//! aria2's JSON-RPC, answered by reIDM.
//!
//! Many programs hand downloads to aria2 over its JSON-RPC interface: AriaNg and other web
//! front-ends, browser add-ons made to send downloads to aria2, NAS dashboards and scripts. With
//! *Answer aria2 RPC calls* on, reIDM listens where aria2 would (`127.0.0.1:6800/jsonrpc` by
//! default, over HTTP and WebSocket) and answers the same methods, so they all send their
//! downloads to reIDM with only its address and secret changed.
//!
//! Written from aria2's manual (the RPC interface chapter of aria2c(1)): methods, parameters,
//! the `token:` secret, numbers as strings, `system.multicall`, and the WebSocket
//! notifications. A download added this way is like any other in reIDM.
//!
//! What aria2 has and reIDM hasn't is answered plainly: `shutdown` doesn't
//! stop reIDM, options reIDM has no counterpart for are accepted and ignored (front-ends send
//! dozens of them with every change of their settings page).

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use reidm_core::{AddOptions, Checksum, Item, Manager, Request, SettingsPatch, Status};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The aria2 version reported: what the method set answered here matches. Front-ends check it
/// for features; reIDM's own version is reported beside it.
const ARIA2_VERSION: &str = "1.37.0";
/// The largest request: a `.torrent` file rides along base64 in `addTorrent`.
const MAX_BODY: usize = 16 * 1024 * 1024;
/// The most calls one `system.multicall` or batch may carry.
const MAX_CALLS: usize = 1000;

#[derive(Clone)]
pub struct Aria2 {
    mgr: Manager,
    port: u16,
    secret: Arc<String>,
    web_pages: bool,
    session: Arc<String>,
    rates: Arc<Mutex<Rates>>,
    /// Cleared when the listener is turned off or restarted: connections it already has stop
    /// being answered too.
    alive: Arc<std::sync::atomic::AtomicBool>,
}

/// Each download's speed, worked out from its progress between two calls: the engine counts
/// bytes, and front-ends ask about once a second.
#[derive(Default)]
struct Rates {
    last: HashMap<(u64, bool), (Instant, u64, u64)>,
}

impl Rates {
    /// Bytes per second for download `id`'s `bytes` (`up`: uploaded rather than downloaded).
    fn speed(&mut self, id: u64, up: bool, bytes: u64, now: Instant) -> u64 {
        let key = (id, up);
        match self.last.get(&key).copied() {
            Some((at, before, speed)) => {
                let dt = now.duration_since(at).as_secs_f64();
                if dt < 0.5 {
                    return speed;
                }
                // Long unasked, an average over minutes says nothing about now.
                let s = if dt > 10.0 { 0 } else { (bytes.saturating_sub(before) as f64 / dt) as u64 };
                self.last.insert(key, (now, bytes, s));
                s
            }
            None => {
                self.last.insert(key, (now, bytes, 0));
                0
            }
        }
    }

    fn forget_except(&mut self, ids: &std::collections::HashSet<u64>) {
        self.last.retain(|(id, _), _| ids.contains(id));
    }
}

/// An aria2 error: code 1 is what aria2 answers for nearly everything.
fn err(message: impl Into<String>) -> Value {
    json!({ "code": 1, "message": message.into() })
}

/// A download's GID: its number as 16 hex digits, as aria2 writes them.
pub fn gid(id: u64) -> String {
    format!("{id:016x}")
}

fn id_of(gid: &Value) -> Result<u64, Value> {
    let s = gid.as_str().ok_or_else(|| err("GID must be a string"))?;
    if s.is_empty() || s.len() > 16 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(err(format!("GID {s} is not valid")));
    }
    u64::from_str_radix(s, 16).map_err(|_| err(format!("GID {s} is not valid")))
}

/// A size or rate as aria2 options write it: `1048576`, `1M`, `512K`.
fn rate(v: &Value) -> Option<u64> {
    let s = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let (num, mul) = match s.chars().last()? {
        'K' | 'k' => (&s[..s.len() - 1], 1024),
        'M' | 'm' => (&s[..s.len() - 1], 1024 * 1024),
        _ => (&s[..], 1),
    };
    num.trim().parse::<u64>().ok().map(|n| n.saturating_mul(mul))
}

/// aria2's status for a reIDM download.
fn state(it: &Item) -> &'static str {
    match &it.status {
        Status::Running => "active",
        // A torrent that is complete but still shared is active, as aria2 has it.
        Status::Done if it.torrent.as_ref().is_some_and(|t| t.seeding) => "active",
        Status::Done => "complete",
        Status::Queued => "waiting",
        Status::Paused if it.scheduled => "waiting",
        Status::Paused => "paused",
        Status::Failed(_) => "error",
    }
}

fn stopped(it: &Item) -> bool {
    matches!(state(it), "complete" | "error")
}

/// The `files` of a status: a torrent's files, or the one file.
fn files(it: &Item) -> Value {
    if let Some(t) = &it.torrent {
        let folder = t.folder.clone().unwrap_or_else(|| it.path.parent().map(|p| p.to_path_buf()).unwrap_or_default());
        return Value::Array(
            t.files
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    json!({
                        "index": (i + 1).to_string(),
                        "path": folder.join(&f.path).to_string_lossy(),
                        "length": f.size.to_string(),
                        "completedLength": f.done.to_string(),
                        "selected": f.selected.to_string(),
                        "uris": [],
                    })
                })
                .collect(),
        );
    }
    json!([{
        "index": "1",
        "path": it.path.to_string_lossy(),
        "length": it.size.unwrap_or(0).to_string(),
        "completedLength": it.downloaded.to_string(),
        "selected": "true",
        "uris": [{ "uri": it.request.url, "status": "used" }],
    }])
}

impl Aria2 {
    pub fn new(mgr: Manager, port: u16, secret: String, web_pages: bool) -> Aria2 {
        let session = crate::web::random_hex(32);
        Aria2 { mgr, port, secret: Arc::new(secret), web_pages, session: Arc::new(session), rates: Arc::default(), alive: Arc::new(true.into()) }
    }

    pub fn with_alive(mut self, alive: Arc<std::sync::atomic::AtomicBool>) -> Aria2 {
        self.alive = alive;
        self
    }

    fn alive(&self) -> bool {
        self.alive.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A download's status, as `tellStatus` gives it, keeping only `keys` when any are named.
    fn status(&self, it: &Item, keys: Option<&[String]>) -> Value {
        let now = Instant::now();
        let mut rates = self.rates.lock().unwrap_or_else(|p| p.into_inner());
        let down = if matches!(it.status, Status::Running) { rates.speed(it.id, false, it.downloaded, now) } else { 0 };
        let uploaded = it.torrent.as_ref().map(|t| t.uploaded).unwrap_or(0);
        let up = if it.torrent.is_some() { rates.speed(it.id, true, uploaded, now) } else { 0 };
        drop(rates);
        let dir = it.torrent.as_ref().and_then(|t| t.folder.clone()).or_else(|| it.path.parent().map(|p| p.to_path_buf())).unwrap_or_default();
        let mut v = json!({
            "gid": gid(it.id),
            "status": state(it),
            "totalLength": it.size.unwrap_or(0).to_string(),
            "completedLength": it.downloaded.to_string(),
            "uploadLength": uploaded.to_string(),
            "downloadSpeed": down.to_string(),
            "uploadSpeed": up.to_string(),
            "connections": if matches!(it.status, Status::Running) { it.torrent.as_ref().map(|t| t.peers as usize).unwrap_or_else(|| it.segments().iter().filter(|s| !s.finished).count().max(1)) } else { 0 }.to_string(),
            "numPieces": it.segments().len().max(1).to_string(),
            "pieceLength": it.size.map(|s| s / it.segments().len().max(1) as u64).unwrap_or(0).to_string(),
            "dir": dir.to_string_lossy(),
            "files": files(it),
            "errorCode": if matches!(it.status, Status::Failed(_)) { "1" } else { "0" },
        });
        if let Status::Failed(why) = &it.status {
            v["errorMessage"] = json!(why);
        }
        if let Some(t) = &it.torrent {
            v["infoHash"] = json!(t.info_hash);
            v["numSeeders"] = json!("0");
            v["seeder"] = json!(if t.seeding { "true" } else { "false" });
            v["bittorrent"] = json!({ "info": { "name": t.name } });
        }
        match keys {
            Some(k) if !k.is_empty() => Value::Object(v.as_object().unwrap().iter().filter(|(name, _)| k.iter().any(|x| x == *name)).map(|(a, b)| (a.clone(), b.clone())).collect()),
            _ => v,
        }
    }

    fn item(&self, gid: &Value) -> Result<Item, Value> {
        let id = id_of(gid)?;
        self.mgr.get(id).ok_or_else(|| err(format!("GID {} is not found", gid.as_str().unwrap_or_default())))
    }

    /// A request for one address and aria2's options for it.
    fn request(&self, url: String, opts: &Value) -> Result<(Request, AddOptions, Option<u64>), Value> {
        let mut req = Request { url, ..Default::default() };
        let text = |k: &str| opts[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        req.filename = text("out").map(|o| o.rsplit(['/', '\\']).next().unwrap_or(&o).to_string());
        req.dir = text("dir").map(std::path::PathBuf::from);
        req.referer = text("referer").filter(|r| r.starts_with("http://") || r.starts_with("https://"));
        req.user_agent = text("user-agent");
        // `header` is one string or a list of them: `Cookie: a=b`, `User-Agent: …`, `Referer: …`.
        let headers: Vec<String> = match &opts["header"] {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(|h| h.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        };
        for h in headers {
            let Some((name, value)) = h.split_once(':') else { continue };
            let value = value.trim().to_string();
            if value.chars().any(|c| c.is_control()) {
                continue;
            }
            match name.trim().to_ascii_lowercase().as_str() {
                "cookie" => req.cookie = Some(value),
                "user-agent" => req.user_agent = Some(value),
                "referer" => req.referer = Some(value),
                _ => {}
            }
        }
        if let Some(c) = text("checksum") {
            // aria2 writes `sha-256=…`; reIDM reads `sha256:…`.
            let (algo, value) = c.split_once('=').ok_or_else(|| err("checksum must be TYPE=DIGEST"))?;
            let parsed = Checksum::parse(&format!("{}:{value}", algo.replace('-', ""))).map_err(|e| err(format!("{e:#}")))?;
            req.checksum = Some(parsed);
        }
        let later = opts["pause"].as_str() == Some("true") || opts["pause"].as_bool() == Some(true);
        let limit = opts.get("max-download-limit").and_then(rate).filter(|l| *l > 0);
        Ok((req, AddOptions { later, ..Default::default() }, limit))
    }

    fn add_uri(&self, p: &[Value]) -> Result<Value, Value> {
        let uris: Vec<String> = p.first().and_then(|u| u.as_array()).ok_or_else(|| err("addUri takes a list of URIs"))?.iter().filter_map(|u| u.as_str().map(str::trim).map(str::to_string)).collect();
        // The URIs of one call are mirrors of one file: reIDM downloads from the first it can, and
        // the others are there for when that gives up.
        let mut usable = uris.into_iter().filter(|u| {
            let l = u.to_ascii_lowercase();
            l.starts_with("http://") || l.starts_with("https://") || l.starts_with("ftp://") || l.starts_with("ftps://") || l.starts_with("magnet:?")
        });
        let url = usable.next().ok_or_else(|| err("reIDM downloads http(s), ftp(s) and magnet links; none was given"))?;
        let opts = p.get(1).cloned().unwrap_or(Value::Null);
        let (mut req, add, limit) = self.request(url, &opts)?;
        req.mirrors = usable.collect();
        let o = self.mgr.add_with(req, add).map_err(|e| err(format!("{e:#}")))?;
        if let Some(l) = limit {
            let _ = self.mgr.set_speed_limit(o.id, Some(l));
        }
        Ok(json!(gid(o.id)))
    }

    fn add_metalink(&self, p: &[Value]) -> Result<Value, Value> {
        let data = p.first().and_then(|d| d.as_str()).ok_or_else(|| err("addMetalink takes the Metalink file, base64"))?;
        let bytes = unbase64(data).map_err(|e| err(format!("the Metalink file is not base64: {e}")))?;
        let found = reidm_core::metalink::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| err(format!("{e:#}")))?;
        let (asked, add, _) = self.request(String::new(), &p.get(1).cloned().unwrap_or(Value::Null))?;
        let reqs = found.into_iter().map(|r| Request { dir: asked.dir.clone(), user_agent: asked.user_agent.clone(), ..r }).collect();
        let gids: Vec<String> = self.mgr.add_many_with(reqs, add).into_iter().filter_map(|(_, r)| r.ok()).map(|o| gid(o.id)).collect();
        Ok(json!(gids))
    }

    fn add_torrent(&self, p: &[Value]) -> Result<Value, Value> {
        let data = p.first().and_then(|d| d.as_str()).ok_or_else(|| err("addTorrent takes the .torrent file, base64"))?;
        let bytes = unbase64(data).map_err(|e| err(format!("the .torrent file is not base64: {e}")))?;
        let opts = p.get(2).cloned().unwrap_or(Value::Null);
        // `select-file`: 1-based indexes and ranges, `1,3-5`.
        let files = opts["select-file"].as_str().map(|s| {
            s.split(',')
                .filter_map(|part| match part.trim().split_once('-') {
                    Some((a, b)) => Some((a.trim().parse::<usize>().ok()?..=b.trim().parse::<usize>().ok()?).collect::<Vec<_>>()),
                    None => Some(vec![part.trim().parse::<usize>().ok()?]),
                })
                .flatten()
                .filter(|i| *i >= 1)
                .map(|i| i - 1)
                .collect::<Vec<_>>()
        });
        let later = opts["pause"].as_str() == Some("true");
        let o = self.mgr.add_torrent_file(&bytes, files, Vec::new(), None, AddOptions { later, ..Default::default() }).map_err(|e| err(format!("{e:#}")))?;
        Ok(json!(gid(o.id)))
    }

    fn all(&self) -> Vec<Item> {
        let items = self.mgr.list();
        let ids = items.iter().map(|i| i.id).collect();
        self.rates.lock().unwrap_or_else(|p| p.into_inner()).forget_except(&ids);
        items
    }

    /// `tellWaiting`/`tellStopped`: `num` of `list` from `offset`; a negative offset counts from
    /// the end, newest first.
    fn page(&self, list: Vec<Item>, p: &[Value]) -> Result<Value, Value> {
        let offset = p.first().and_then(|v| v.as_i64()).ok_or_else(|| err("offset must be a number"))?;
        let num = p.get(1).and_then(|v| v.as_u64()).ok_or_else(|| err("num must be a number"))? as usize;
        let keys = keys(p.get(2));
        let picked: Vec<&Item> = if offset >= 0 {
            list.iter().skip(offset as usize).take(num).collect()
        } else {
            let from_end = (-offset) as usize;
            list.iter().rev().skip(from_end - 1).take(num).collect()
        };
        Ok(Value::Array(picked.into_iter().map(|i| self.status(i, keys.as_deref())).collect()))
    }

    /// Answer one method, its secret already checked.
    fn call(&self, method: &str, p: &[Value]) -> Result<Value, Value> {
        let ok = || Ok(json!("OK"));
        match method {
            "aria2.addUri" => self.add_uri(p),
            "aria2.addTorrent" => self.add_torrent(p),
            "aria2.addMetalink" => self.add_metalink(p),
            "aria2.remove" | "aria2.forceRemove" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                // aria2 keeps the file when a download is removed; so does reIDM.
                self.mgr.remove(it.id, false);
                Ok(json!(gid(it.id)))
            }
            "aria2.pause" | "aria2.forcePause" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                self.mgr.pause(it.id);
                Ok(json!(gid(it.id)))
            }
            "aria2.unpause" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                self.mgr.resume(it.id).map_err(|e| err(format!("{e:#}")))?;
                Ok(json!(gid(it.id)))
            }
            "aria2.pauseAll" | "aria2.forcePauseAll" => {
                for it in self.all().into_iter().filter(|i| matches!(i.status, Status::Running | Status::Queued) || i.waiting_for_space || i.retry_at().is_some()) {
                    self.mgr.pause(it.id);
                }
                ok()
            }
            "aria2.unpauseAll" => {
                for it in self.all().into_iter().filter(|i| matches!(i.status, Status::Paused)) {
                    let _ = self.mgr.resume(it.id);
                }
                ok()
            }
            "aria2.tellStatus" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                Ok(self.status(&it, keys(p.get(1)).as_deref()))
            }
            "aria2.getUris" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                Ok(if it.torrent.is_some() { json!([]) } else { {
                    let others = it.request.mirrors.iter().map(|u| json!({ "uri": u, "status": "waiting" }));
                    std::iter::once(json!({ "uri": it.request.url, "status": "used" })).chain(others).collect()
                } })
            }
            "aria2.getFiles" => Ok(files(&self.item(p.first().unwrap_or(&Value::Null))?)),
            "aria2.getPeers" | "aria2.getServers" => {
                self.item(p.first().unwrap_or(&Value::Null))?;
                Ok(json!([]))
            }
            "aria2.tellActive" => {
                let keys = keys(p.first());
                Ok(Value::Array(self.all().iter().filter(|i| state(i) == "active").map(|i| self.status(i, keys.as_deref())).collect()))
            }
            "aria2.tellWaiting" => {
                let list = self.all().into_iter().filter(|i| matches!(state(i), "waiting" | "paused")).collect();
                self.page(list, p)
            }
            "aria2.tellStopped" => {
                let list = self.all().into_iter().filter(stopped).collect();
                self.page(list, p)
            }
            "aria2.changePosition" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                let pos = p.get(1).and_then(|v| v.as_i64()).ok_or_else(|| err("pos must be a number"))?;
                let to = match (p.get(2).and_then(|v| v.as_str()), pos) {
                    (Some("POS_SET"), 0) => reidm_core::Move::Top,
                    (Some("POS_END"), _) => reidm_core::Move::Bottom,
                    (Some("POS_CUR"), n) if n < 0 => reidm_core::Move::Up,
                    (Some("POS_CUR"), n) if n > 0 => reidm_core::Move::Down,
                    (Some("POS_SET"), _) => reidm_core::Move::Down,
                    _ => return Err(err("how must be POS_SET, POS_CUR or POS_END")),
                };
                self.mgr.move_in_queue(&[it.id], to).map_err(|e| err(format!("{e:#}")))?;
                let waiting: Vec<u64> = self.all().into_iter().filter(|i| matches!(state(i), "waiting" | "paused")).map(|i| i.id).collect();
                Ok(json!(waiting.iter().position(|x| *x == it.id).unwrap_or(0)))
            }
            "aria2.changeUri" => Err(err("reIDM keeps one address per download; refresh it in reIDM instead")),
            "aria2.getOption" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                let mut o = json!({
                    "dir": it.path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
                    "out": it.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    "max-download-limit": it.speed_limit.unwrap_or(0).to_string(),
                });
                if let Some(r) = &it.request.referer {
                    o["referer"] = json!(r);
                }
                Ok(o)
            }
            "aria2.changeOption" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                let o = p.get(1).cloned().unwrap_or(Value::Null);
                if let Some(l) = o.get("max-download-limit").and_then(rate) {
                    self.mgr.set_speed_limit(it.id, (l > 0).then_some(l)).map_err(|e| err(format!("{e:#}")))?;
                }
                ok()
            }
            "aria2.getGlobalOption" => {
                let s = self.mgr.settings();
                Ok(json!({
                    "dir": s.default_dir.to_string_lossy(),
                    "max-concurrent-downloads": s.max_concurrent.to_string(),
                    "max-overall-download-limit": (if s.limit_enabled { s.speed_limit } else { 0 }).to_string(),
                    "max-overall-upload-limit": s.upload_limit.to_string(),
                    "split": s.connections.to_string(),
                    "max-connection-per-server": s.connections.min(16).to_string(),
                    "seed-ratio": s.seed_ratio.to_string(),
                    "listen-port": s.torrent_port.to_string(),
                    "enable-dht": s.torrent_dht.to_string(),
                    "rpc-listen-port": self.port.to_string(),
                }))
            }
            "aria2.changeGlobalOption" => {
                let o = p.first().cloned().unwrap_or(Value::Null);
                let mut patch = SettingsPatch::default();
                if let Some(l) = o.get("max-overall-download-limit").and_then(rate) {
                    patch.limit_enabled = Some(l > 0);
                    if l > 0 {
                        patch.speed_limit = Some(l);
                    }
                }
                if let Some(l) = o.get("max-overall-upload-limit").and_then(rate) {
                    patch.upload_limit = Some(l);
                }
                if let Some(n) = o.get("max-concurrent-downloads").and_then(rate).filter(|n| (1..=64).contains(n)) {
                    patch.max_concurrent = Some(n as usize);
                }
                self.mgr.update_settings(patch).map_err(|e| err(format!("{e:#}")))?;
                ok()
            }
            "aria2.getGlobalStat" => {
                let items = self.all();
                let count = |f: &dyn Fn(&Item) -> bool| items.iter().filter(|i| f(i)).count().to_string();
                let (mut down, mut up) = (0u64, 0u64);
                for i in items.iter().filter(|i| state(i) == "active") {
                    let s = self.status(i, Some(&["downloadSpeed".to_string(), "uploadSpeed".to_string()]));
                    down += s["downloadSpeed"].as_str().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                    up += s["uploadSpeed"].as_str().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                }
                Ok(json!({
                    "downloadSpeed": down.to_string(),
                    "uploadSpeed": up.to_string(),
                    "numActive": count(&|i| state(i) == "active"),
                    "numWaiting": count(&|i| matches!(state(i), "waiting" | "paused")),
                    "numStopped": count(&|i| stopped(i)),
                    "numStoppedTotal": count(&|i| stopped(i)),
                }))
            }
            "aria2.purgeDownloadResult" => {
                // aria2 forgets its finished and failed downloads; reIDM takes them off its
                // list, their files kept. A failed one that has part of its file stays: taking
                // it off the list deletes that part, and here it could still be resumed.
                for it in self.all().into_iter().filter(|it| stopped(it) && (state(it) == "complete" || it.downloaded == 0)) {
                    self.mgr.remove(it.id, false);
                }
                ok()
            }
            "aria2.removeDownloadResult" => {
                let it = self.item(p.first().unwrap_or(&Value::Null))?;
                if !stopped(&it) {
                    return Err(err(format!("GID {} is not finished", gid(it.id))));
                }
                self.mgr.remove(it.id, false);
                ok()
            }
            "aria2.getVersion" => Ok(json!({
                "version": ARIA2_VERSION,
                "enabledFeatures": ["BitTorrent", "GZip", "HTTPS", "Message Digest"],
                "reidm": env!("CARGO_PKG_VERSION"),
            })),
            "aria2.getSessionInfo" => Ok(json!({ "sessionId": *self.session })),
            "aria2.shutdown" | "aria2.forceShutdown" => Err(err("reIDM is not stopped by aria2 clients; quit it from its window")),
            "aria2.saveSession" => ok(),
            other => Err(err(format!("No such method: {other}"))),
        }
    }

    /// Is `p[0]` the secret? Compared in constant time.
    fn authorized(&self, p: &[Value]) -> bool {
        let given = p.first().and_then(|t| t.as_str()).and_then(|t| t.strip_prefix("token:")).unwrap_or_default();
        !self.secret.is_empty() && crate::web::same_secret(given.as_bytes(), self.secret.as_bytes())
    }

    /// Answer one JSON-RPC request object (not a batch).
    pub fn answer_one(&self, req: &Value) -> Value {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let reply = |r: Result<Value, Value>| match r {
            Ok(v) => json!({ "id": id, "jsonrpc": "2.0", "result": v }),
            Err(e) => json!({ "id": id, "jsonrpc": "2.0", "error": e }),
        };
        let Some(method) = req.get("method").and_then(|m| m.as_str()) else {
            return reply(Err(json!({ "code": -32600, "message": "Invalid Request." })));
        };
        let params: Vec<Value> = match req.get("params") {
            Some(Value::Array(a)) => a.clone(),
            None | Some(Value::Null) => Vec::new(),
            _ => return reply(Err(json!({ "code": -32602, "message": "Invalid params." }))),
        };
        reply(self.dispatch(method, &params))
    }

    fn dispatch(&self, method: &str, params: &[Value]) -> Result<Value, Value> {
        match method {
            // The two aria2 answers without its secret.
            "system.listMethods" => return Ok(json!(METHODS.as_slice())),
            "system.listNotifications" => return Ok(json!(NOTIFICATIONS.as_slice())),
            "system.multicall" => {
                let calls = params.first().and_then(|c| c.as_array()).ok_or_else(|| err("multicall takes a list of calls"))?;
                if calls.len() > MAX_CALLS {
                    return Err(err(format!("at most {MAX_CALLS} calls at once")));
                }
                return Ok(Value::Array(
                    calls
                        .iter()
                        .map(|c| {
                            let m = c["methodName"].as_str().unwrap_or_default();
                            let p = c["params"].as_array().cloned().unwrap_or_default();
                            if m == "system.multicall" {
                                return err("multicall can't be nested");
                            }
                            match self.dispatch(m, &p) {
                                Ok(v) => json!([v]),
                                Err(e) => e,
                            }
                        })
                        .collect(),
                ));
            }
            _ => {}
        }
        if !self.authorized(params) {
            return Err(err("Unauthorized"));
        }
        self.call(method, &params[1..])
    }

    /// A request body: one call, or a batch of them.
    pub fn answer(&self, body: &Value) -> Value {
        match body {
            Value::Array(calls) if calls.len() <= MAX_CALLS => Value::Array(calls.iter().map(|c| self.answer_one(c)).collect()),
            Value::Array(_) => json!({ "id": null, "jsonrpc": "2.0", "error": err(format!("at most {MAX_CALLS} calls at once")) }),
            v => self.answer_one(v),
        }
    }
}

fn keys(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(|k| k.as_array()).map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect())
}

const METHODS: [&str; 33] = [
    "aria2.addUri", "aria2.addTorrent", "aria2.addMetalink", "aria2.remove", "aria2.forceRemove", "aria2.pause", "aria2.pauseAll", "aria2.forcePause",
    "aria2.forcePauseAll", "aria2.unpause", "aria2.unpauseAll", "aria2.tellStatus", "aria2.getUris", "aria2.getFiles", "aria2.getPeers", "aria2.getServers",
    "aria2.tellActive", "aria2.tellWaiting", "aria2.tellStopped", "aria2.changePosition", "aria2.changeUri", "aria2.getOption", "aria2.changeOption",
    "aria2.getGlobalOption", "aria2.changeGlobalOption", "aria2.getGlobalStat", "aria2.purgeDownloadResult", "aria2.removeDownloadResult",
    "aria2.getVersion", "aria2.getSessionInfo", "aria2.shutdown", "aria2.forceShutdown", "aria2.saveSession",
];
const NOTIFICATIONS: [&str; 6] = ["aria2.onDownloadStart", "aria2.onDownloadPause", "aria2.onDownloadStop", "aria2.onDownloadComplete", "aria2.onDownloadError", "aria2.onBtDownloadComplete"];

// ── HTTP and WebSocket ───────────────────────────────────────────────────

/// Is this request addressed to us by our own name? A web page that rebinds its host name to
/// 127.0.0.1 arrives with its own name and is refused, as on the main API.
fn our_host(h: &HeaderMap, port: u16) -> bool {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")].iter().any(|ok| host.eq_ignore_ascii_case(ok))
}

/// May a caller with this `Origin` read our answers? Programs send none; browser add-ons send
/// their extension origin; a web page of another site only with *Let web pages use it* on.
fn origin_allowed(a: &Aria2, h: &HeaderMap) -> Result<Option<HeaderValue>, StatusCode> {
    let Some(o) = h.get(header::ORIGIN) else { return Ok(None) };
    let s = o.to_str().map_err(|_| StatusCode::FORBIDDEN)?;
    if crate::web::is_extension_origin_str(s) || a.web_pages {
        Ok(Some(o.clone()))
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

fn with_cors(mut r: Response, origin: Option<HeaderValue>) -> Response {
    if let Some(o) = origin {
        let h = r.headers_mut();
        h.insert("access-control-allow-origin", o);
        h.insert("access-control-allow-methods", HeaderValue::from_static("POST, GET, OPTIONS"));
        h.insert("access-control-allow-headers", HeaderValue::from_static("Content-Type"));
        h.insert("access-control-max-age", HeaderValue::from_static("600"));
        h.insert("vary", HeaderValue::from_static("Origin"));
    }
    r
}

fn json_response(v: &Value) -> Response {
    ([(header::CONTENT_TYPE, "application/json-rpc")], v.to_string()).into_response()
}

#[derive(serde::Deserialize)]
struct GetCall {
    method: Option<String>,
    id: Option<String>,
    /// The parameters as base64-encoded JSON, as aria2's GET form takes them.
    params: Option<String>,
}

async fn rpc_get(
    State(a): State<Aria2>,
    h: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
    Query(q): Query<GetCall>,
) -> Response {
    if !a.alive() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !our_host(&h, a.port) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let origin = match origin_allowed(&a, &h) {
        Ok(o) => o,
        Err(c) => return c.into_response(),
    };
    if let Ok(ws) = ws {
        return ws.on_upgrade(move |socket| websocket(a, socket));
    }
    // aria2's GET form: `?method=…&id=…&params=<base64 of the JSON list>`. No JSONP: a callback
    // would hand the answer to any page.
    let Some(method) = q.method else { return StatusCode::BAD_REQUEST.into_response() };
    let params: Value = match q.params.as_deref().map(unbase64) {
        None => json!([]),
        Some(Ok(b)) => serde_json::from_slice(&b).unwrap_or(Value::Null),
        Some(Err(_)) => Value::Null,
    };
    let req = json!({ "jsonrpc": "2.0", "id": q.id, "method": method, "params": params });
    let a2 = a.clone();
    let answer = tokio::task::spawn_blocking(move || a2.answer(&req)).await.unwrap_or_else(|_| json!({ "error": err("internal error") }));
    with_cors(json_response(&answer), origin)
}

async fn rpc_post(State(a): State<Aria2>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    if !a.alive() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !our_host(&h, a.port) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let origin = match origin_allowed(&a, &h) {
        Ok(o) => o,
        Err(c) => return c.into_response(),
    };
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return with_cors((StatusCode::BAD_REQUEST, json_response(&json!({ "id": null, "jsonrpc": "2.0", "error": { "code": -32700, "message": "Parse error." } }))).into_response(), origin),
    };
    let a2 = a.clone();
    let answer = tokio::task::spawn_blocking(move || a2.answer(&req)).await.unwrap_or_else(|_| json!({ "error": err("internal error") }));
    with_cors(json_response(&answer), origin)
}

async fn preflight(State(a): State<Aria2>, h: HeaderMap) -> Response {
    if !a.alive() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !our_host(&h, a.port) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match origin_allowed(&a, &h) {
        Ok(o @ Some(_)) => with_cors(StatusCode::NO_CONTENT.into_response(), o),
        _ => StatusCode::FORBIDDEN.into_response(),
    }
}

/// The WebSocket form: calls and answers as text frames, and aria2's notifications as each
/// download starts, pauses, stops, completes or fails.
async fn websocket(a: Aria2, mut socket: WebSocket) {
    let mut seen: HashMap<u64, &'static str> = a.mgr.list().iter().map(|i| (i.id, state(i))).collect();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { return };
                let text = match msg {
                    Message::Text(t) => t,
                    Message::Close(_) => return,
                    _ => continue,
                };
                let reply = match serde_json::from_str::<Value>(&text) {
                    Ok(req) => {
                        let a2 = a.clone();
                        tokio::task::spawn_blocking(move || a2.answer(&req)).await.unwrap_or_else(|_| json!({ "error": err("internal error") }))
                    }
                    Err(_) => json!({ "id": null, "jsonrpc": "2.0", "error": { "code": -32700, "message": "Parse error." } }),
                };
                if socket.send(Message::Text(reply.to_string().into())).await.is_err() {
                    return;
                }
            }
            _ = tick.tick() => {
                if !a.alive() {
                    let _ = socket.send(Message::Close(None)).await;
                    return;
                }
                let mgr = a.mgr.clone();
                let now: HashMap<u64, (&'static str, bool)> = tokio::task::spawn_blocking(move || mgr.list().iter().map(|i| (i.id, (state(i), i.torrent.is_some()))).collect()).await.unwrap_or_default();
                let mut events = Vec::new();
                for (id, (st, torrent)) in &now {
                    let before = seen.get(id).copied();
                    if before == Some(*st) {
                        continue;
                    }
                    // A download that started and ended between two looks still started: aria2
                    // always says so first, and front-ends count on it.
                    if matches!(*st, "complete" | "error") && before != Some("active") {
                        events.push(("aria2.onDownloadStart", *id));
                    }
                    let event = match *st {
                        "active" if before != Some("complete") => Some("aria2.onDownloadStart"),
                        "paused" => Some("aria2.onDownloadPause"),
                        "complete" if *torrent => Some("aria2.onBtDownloadComplete"),
                        "complete" => Some("aria2.onDownloadComplete"),
                        "error" => Some("aria2.onDownloadError"),
                        _ => None,
                    };
                    if let Some(e) = event {
                        events.push((e, *id));
                    }
                }
                for id in seen.keys().filter(|id| !now.contains_key(id)) {
                    events.push(("aria2.onDownloadStop", *id));
                }
                seen = now.into_iter().map(|(id, (st, _))| (id, st)).collect();
                for (method, id) in events {
                    let n = json!({ "jsonrpc": "2.0", "method": method, "params": [{ "gid": gid(id) }] });
                    if socket.send(Message::Text(n.to_string().into())).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

pub fn router(a: Aria2) -> Router {
    Router::new()
        .route("/jsonrpc", get(rpc_get).post(rpc_post).options(preflight))
        .route("/rpc", get(rpc_get).post(rpc_post).options(preflight))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(a)
}

/// Methods a caller may use, for the test of what is answered.
#[cfg(test)]
pub fn methods() -> &'static [&'static str] {
    &METHODS
}

/// Base64 as aria2 takes it: with the letters for addresses too, and with or without the `=` at the end.
fn unbase64(s: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::engine::{general_purpose::GeneralPurposeConfig, DecodePaddingMode, GeneralPurpose};
    use base64::Engine;
    const EITHER: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::STANDARD, GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent));
    EITHER.decode(s.trim().replace('-', "+").replace('_', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_read_in_all_its_forms() {
        for s in ["+/+/YQ==", "-_-_YQ", " +/+/YQ \n", "-_-_YQ=="] {
            assert_eq!(unbase64(s).unwrap(), [0xfb, 0xff, 0xbf, b'a'], "{s:?}");
        }
        assert!(unbase64("no!").is_err());
    }

    fn mgr(name: &str) -> (Manager, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("reidm-aria2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Manager::open(&dir, dir.join("dl"), 2).unwrap(), dir)
    }

    fn call(a: &Aria2, method: &str, params: Value) -> Value {
        a.answer(&json!({ "jsonrpc": "2.0", "id": "x", "method": method, "params": params }))
    }

    #[test]
    fn clearing_finished_downloads_keeps_a_failed_ones_partial_data() {
        let dir = std::env::temp_dir().join(format!("reidm-aria2-purge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dl")).unwrap();
        let item = |id: u64, status: Value, done: u64| {
            json!({
                "id": id, "request": { "url": format!("http://127.0.0.1:9/{id}.bin") }, "path": dir.join("dl").join(format!("{id}.bin")),
                "size": 1000, "downloaded": done, "status": status, "segments": [{ "start": 0, "end": 999, "done": done, "finished": done == 1000 }],
                "resumable": true, "added": 1_790_000_000u64, "last_try": null, "finished_at": null, "etag": null, "last_modified": null,
            })
        };
        let items = json!({ "1": item(1, json!({ "state": "Done" }), 1000), "2": item(2, json!({ "state": "Failed", "error": "no route" }), 900), "3": item(3, json!({ "state": "Failed", "error": "404" }), 0) });
        std::fs::write(dir.join("downloads.json"), json!({ "next_id": 4, "items": items }).to_string()).unwrap();
        let m = Manager::open(&dir, dir.join("dl"), 2).unwrap();
        assert_eq!(m.list().len(), 3);
        let a = Aria2::new(m.clone(), 6800, "s3cret-s3cret-s3cret".into(), false);
        assert_eq!(call(&a, "aria2.purgeDownloadResult", json!(["token:s3cret-s3cret-s3cret"]))["result"], "OK");
        assert_eq!(m.list().iter().map(|i| (i.id, i.downloaded)).collect::<Vec<_>>(), [(2, 900)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_call_needs_the_secret_except_the_two_aria2_leaves_open() {
        let (m, _d) = mgr("secret");
        let a = Aria2::new(m, 6800, "s3cret-s3cret-s3cret".into(), false);
        assert_eq!(call(&a, "aria2.getVersion", json!([]))["error"]["message"], "Unauthorized");
        assert_eq!(call(&a, "aria2.getVersion", json!(["token:wrong"]))["error"]["message"], "Unauthorized");
        assert_eq!(call(&a, "aria2.getVersion", json!(["token:s3cret-s3cret-s3cret"]))["result"]["version"], ARIA2_VERSION);
        assert!(call(&a, "system.listMethods", json!([]))["result"].as_array().unwrap().iter().any(|m| m == "aria2.addUri"));
        // No secret at all never lets anyone in.
        let (m, _d) = mgr("nosecret");
        let open = Aria2::new(m, 6800, String::new(), false);
        assert_eq!(call(&open, "aria2.getVersion", json!(["token:"]))["error"]["message"], "Unauthorized");
    }

    #[test]
    fn a_download_is_added_with_its_options_and_followed() {
        let (m, d) = mgr("add");
        let a = Aria2::new(m.clone(), 6800, "s3cret-s3cret-s3cret".into(), false);
        let t = json!("token:s3cret-s3cret-s3cret");
        let r = call(&a, "aria2.addUri", json!([t, ["sftp://x/a.iso", "http://127.0.0.1:9/a.iso"], {
            "out": "../evil/renamed.iso", "dir": d.join("in").to_string_lossy(), "pause": "true",
            "header": ["Cookie: s=1", "Referer: https://site/page", "X-Other: y"], "max-download-limit": "1M",
            "checksum": "sha-256=9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        }]));
        let g = r["result"].as_str().unwrap().to_string();
        assert_eq!(g.len(), 16);
        let it = m.get(u64::from_str_radix(&g, 16).unwrap()).unwrap();
        assert_eq!(it.request.url, "http://127.0.0.1:9/a.iso", "the first address reIDM can download");
        assert_eq!(it.request.cookie.as_deref(), Some("s=1"));
        assert_eq!(it.request.referer.as_deref(), Some("https://site/page"));
        assert_eq!(it.path.file_name().unwrap(), "renamed.iso", "a name, never a path");
        assert!(it.scheduled, "pause=true is Download Later");
        assert_eq!(it.speed_limit, Some(1 << 20));
        assert!(it.request.checksum.is_some());

        let s = call(&a, "aria2.tellStatus", json!([t, g, ["gid", "status", "totalLength"]]))["result"].clone();
        assert_eq!(s.as_object().unwrap().len(), 3);
        assert_eq!(s["status"], "waiting");
        let w = call(&a, "aria2.tellWaiting", json!([t, 0, 10]))["result"].clone();
        assert_eq!(w.as_array().unwrap().len(), 1);
        assert_eq!(w[0]["files"][0]["uris"][0]["uri"], "http://127.0.0.1:9/a.iso");
        assert_eq!(call(&a, "aria2.tellWaiting", json!([t, -1, 10]))["result"].as_array().unwrap().len(), 1);
        let st = call(&a, "aria2.getGlobalStat", json!([t]))["result"].clone();
        assert_eq!(st["numWaiting"], "1");
        assert_eq!(call(&a, "aria2.getOption", json!([t, g]))["result"]["max-download-limit"], (1u64 << 20).to_string());

        assert_eq!(call(&a, "aria2.remove", json!([t, g]))["result"], g);
        assert!(m.get(u64::from_str_radix(&g, 16).unwrap()).is_none());
        assert!(call(&a, "aria2.tellStatus", json!([t, g]))["error"]["message"].as_str().unwrap().contains("not found"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn multicall_answers_each_call_and_refuses_bad_ones() {
        let (m, _d) = mgr("multi");
        let a = Aria2::new(m, 6800, "s3cret-s3cret-s3cret".into(), false);
        let r = call(&a, "system.multicall", json!([[
            { "methodName": "aria2.getVersion", "params": ["token:s3cret-s3cret-s3cret"] },
            { "methodName": "aria2.getVersion", "params": ["token:nope"] },
            { "methodName": "aria2.addMetalink", "params": ["token:s3cret-s3cret-s3cret", ""] },
            { "methodName": "aria2.tellActive", "params": ["token:s3cret-s3cret-s3cret"] }
        ]]))["result"].clone();
        assert_eq!(r[0][0]["version"], ARIA2_VERSION);
        assert_eq!(r[1]["message"], "Unauthorized");
        assert_eq!(r[2]["code"], 1);
        assert_eq!(r[3][0], json!([]));
        // A batch of requests works the same way.
        let b = a.answer(&json!([{ "jsonrpc": "2.0", "id": 1, "method": "aria2.getGlobalStat", "params": ["token:s3cret-s3cret-s3cret"] }, { "jsonrpc": "2.0", "id": 2, "method": "nope" }]));
        assert_eq!(b[0]["id"], 1);
        assert_eq!(b[1]["error"]["message"], "Unauthorized");
    }

    #[test]
    fn what_aria2_has_and_reidm_hasnt_is_answered_plainly() {
        let (m, _d) = mgr("plain");
        let a = Aria2::new(m, 6800, "s3cret-s3cret-s3cret".into(), false);
        let t = "token:s3cret-s3cret-s3cret";
        assert!(call(&a, "aria2.shutdown", json!([t]))["error"]["message"].as_str().unwrap().contains("not stopped"));
        assert_eq!(call(&a, "aria2.addUri", json!([t, ["sftp://x/a"]]))["error"]["code"], 1);
        assert_eq!(call(&a, "aria2.changeGlobalOption", json!([t, { "max-overall-download-limit": "2M", "bt-tracker": "udp://x" }]))["result"], "OK");
        assert_eq!(a.mgr.settings().speed_limit, 2 << 20);
        assert!(a.mgr.settings().limit_enabled);
        assert_eq!(call(&a, "aria2.tellStatus", json!([t, "zz"]))["error"]["message"], "GID zz is not valid");
        assert_eq!(call(&a, "aria2.nope", json!([t]))["error"]["message"], "No such method: aria2.nope");
    }

    #[test]
    fn rates_follow_progress() {
        let mut r = Rates::default();
        let t0 = Instant::now();
        assert_eq!(r.speed(1, false, 0, t0), 0);
        assert_eq!(r.speed(1, false, 1000, t0 + Duration::from_millis(100)), 0, "too soon to tell");
        assert_eq!(r.speed(1, false, 2000, t0 + Duration::from_secs(1)), 2000);
        assert_eq!(r.speed(1, false, 9000, t0 + Duration::from_secs(30)), 0, "long unasked");
        assert_eq!(rate(&json!("1M")), Some(1 << 20));
        assert_eq!(rate(&json!("512K")), Some(512 << 10));
        assert_eq!(rate(&json!(100)), Some(100));
        assert_eq!(rate(&json!("x")), None);
    }

    #[test]
    fn the_method_list_names_what_is_answered() {
        let (m, _d) = mgr("list");
        let a = Aria2::new(m, 6800, "s3cret-s3cret-s3cret".into(), false);
        for method in methods() {
            let r = call(&a, method, json!(["token:s3cret-s3cret-s3cret"]));
            assert!(!r["error"]["message"].as_str().is_some_and(|m| m.starts_with("No such method")), "{method}");
        }
    }
}
