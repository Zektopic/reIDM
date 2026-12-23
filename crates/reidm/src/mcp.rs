//! `reidm mcp`: reIDM for AI agents, over the Model Context Protocol.
//!
//! An agent (Claude, Cursor, VS Code and others that speak MCP) starts `reidm mcp` and talks to it
//! over stdin and stdout, one JSON-RPC message per line. Its tools add downloads — files, video
//! pages, magnet links — follow them, wait for them, pause, resume and remove them, and set the
//! speed limit, all through the service's local API with the token any same-user program can read,
//! exactly as the command line does. It starts the service when it isn't running.
//!
//! Nothing an agent does deletes a file: *remove* takes downloads off the list and keeps their
//! files, as the command line's `rm` without `--purge` does.

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// The protocol versions this server speaks, newest first; the client's is used when it is one.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// The longest an agent may wait for one download in one call.
const WAIT_MAX: u64 = 1800;
/// Sites whose pages are videos for yt-dlp: a link there is a video unless the agent says
/// otherwise.
const VIDEO_SITES: [&str; 12] = ["youtube.com", "youtu.be", "vimeo.com", "dailymotion.com", "twitch.tv", "tiktok.com", "x.com", "twitter.com", "instagram.com", "facebook.com", "reddit.com", "soundcloud.com"];

fn tools() -> Value {
    let ids = json!({ "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Download numbers, as list_downloads shows them." });
    json!([
        {
            "name": "add_download",
            "title": "Add downloads",
            "description": "Download one or more links with reIDM: files (over many connections), video pages (YouTube, Vimeo and the many sites yt-dlp knows), magnet links and .torrent links. Returns each link's download number. Use wait_for_download to wait until one finishes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "urls": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 100, "description": "http(s) or magnet links." },
                    "folder": { "type": "string", "description": "Folder to save into; reIDM's category folders when left out." },
                    "filename": { "type": "string", "description": "File name, for a single link." },
                    "later": { "type": "boolean", "description": "Add to Download Later instead of starting now." },
                    "queue": { "type": "string", "description": "Add to this queue (its name, as reIDM shows it) instead of starting now; it starts with that queue's schedule." },
                    "quality": { "type": "string", "description": "For video pages: \"best\", \"audio\" (sound only, MP3), or a height such as \"720\". Video sites get \"best\" when left out." },
                    "referer": { "type": "string", "description": "The page the links come from, for servers that check it." }
                },
                "required": ["urls"]
            }
        },
        {
            "name": "add_model",
            "title": "Download an AI model",
            "description": "Download an AI model from Hugging Face by name (org/name) or link: one GGUF quantization (Q4_K_M first) or the weights in one format, each file checked against its SHA-256. Gated models use the HF_TOKEN the agent's environment gives reIDM.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "model": { "type": "string", "description": "org/name, or the model's or one file's address." },
                    "include": { "type": "array", "items": { "type": "string" }, "description": "Patterns for other files: \"*Q8_0*\", \"*.onnx\"." },
                    "lm_studio": { "type": "boolean", "description": "Into LM Studio's model folder." },
                    "later": { "type": "boolean" }
                },
                "required": ["model"]
            }
        },
        {
            "name": "add_gallery",
            "title": "Download an image gallery",
            "description": "Download every image of a gallery, album or profile page (Imgur, Reddit, Pixiv, DeviantArt, Flickr and the many other sites gallery-dl knows) into Images/<site>/<gallery>/, each an ordinary download. With list, only lists the files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The gallery's page." },
                    "list": { "type": "boolean", "description": "Only list the files, numbered from 0, without downloading." },
                    "indices": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "description": "Only these files, by their numbers in the list." },
                    "later": { "type": "boolean", "description": "Add to Download Later instead of starting now." }
                },
                "required": ["url"]
            }
        },
        {
            "name": "list_downloads",
            "title": "List downloads",
            "description": "reIDM's downloads, newest first, with their state and progress.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["all", "active", "unfinished", "finished", "failed", "paused", "queued"], "description": "Which to list (all by default)." },
                    "search": { "type": "string", "description": "Only those whose name or address contains this." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "At most this many (20 by default)." }
                }
            }
        },
        {
            "name": "get_download",
            "title": "One download",
            "description": "One download: state, progress, speed, time left and the file's path.",
            "inputSchema": { "type": "object", "properties": { "id": { "type": "integer", "minimum": 1 } }, "required": ["id"] }
        },
        {
            "name": "wait_for_download",
            "title": "Wait for a download",
            "description": "Wait until a download finishes, fails or is paused, up to timeout_seconds (600 by default, 1800 at most). Answers its final state and file path, or that it is still running.",
            "inputSchema": { "type": "object", "properties": { "id": { "type": "integer", "minimum": 1 }, "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": WAIT_MAX } }, "required": ["id"] }
        },
        {
            "name": "pause_downloads",
            "title": "Pause downloads",
            "description": "Pause downloads; they keep what they have and resume where they stopped.",
            "inputSchema": { "type": "object", "properties": { "ids": ids, "all": { "type": "boolean", "description": "Every running or waiting download." } } }
        },
        {
            "name": "resume_downloads",
            "title": "Resume downloads",
            "description": "Start paused or failed downloads again, from where they stopped.",
            "inputSchema": { "type": "object", "properties": { "ids": ids, "all": { "type": "boolean", "description": "Every paused or failed download." } } }
        },
        {
            "name": "remove_downloads",
            "title": "Remove downloads",
            "description": "Take downloads off reIDM's list. Finished files are kept. What an unfinished download has so far is deleted: to keep that, pause it instead.",
            "inputSchema": { "type": "object", "properties": { "ids": ids }, "required": ["ids"] }
        },
        {
            "name": "set_speed_limit",
            "title": "Speed limit",
            "description": "Limit the total download speed: a rate such as \"2M\" or \"500K\" per second, or \"off\".",
            "inputSchema": { "type": "object", "properties": { "limit": { "type": "string" } }, "required": ["limit"] }
        },
        {
            "name": "get_status",
            "title": "reIDM's status",
            "description": "reIDM's version, how many downloads run, wait and are done, the total speed, the speed limit and the free space.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "show_reidm",
            "title": "Show reIDM",
            "description": "Bring reIDM's window to the front, opening it if needed.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

/// How the service is reached: the same calls as the command line's. A trait so the tools can be
/// tested against a stand-in.
#[allow(async_fn_in_trait)]
pub trait Api {
    async fn get(&self, path: &str) -> Result<Value>;
    async fn post(&self, path: &str, body: Value) -> Result<Value>;
    async fn delete(&self, path: &str) -> Result<()>;
    /// Start the service if it isn't running.
    async fn ensure(&self) -> Result<()>;
}

pub struct Local;

impl Api for Local {
    async fn get(&self, path: &str) -> Result<Value> {
        Ok(serde_json::from_str(&crate::api_get(path).await?)?)
    }
    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let text = crate::api_call(reqwest::Method::POST, path, Some(body), Duration::from_secs(120)).await?;
        Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text)? })
    }
    async fn delete(&self, path: &str) -> Result<()> {
        crate::api_call(reqwest::Method::DELETE, path, None, Duration::from_secs(60)).await.map(|_| ())
    }
    async fn ensure(&self) -> Result<()> {
        let up = || std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], crate::web::ui_port())), Duration::from_millis(300)).is_ok();
        if up() && crate::api_token().is_ok() {
            return Ok(());
        }
        if !up() {
            crate::launch::spawn_daemon()?;
        }
        for _ in 0..60 {
            if up() && crate::api_token().is_ok() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        anyhow::bail!("reIDM's service did not start; start it with `reidm daemon` and see its log")
    }
}

/// Speeds worked out from progress between looks, kept for as long as the agent's session runs.
#[derive(Default)]
struct Rates {
    last: HashMap<u64, (Instant, u64, Option<f64>)>,
}

impl Rates {
    fn note(&mut self, id: u64, done: u64, now: Instant) -> Option<f64> {
        let speed = match self.last.get(&id) {
            Some((at, before, speed)) => {
                let dt = now.duration_since(*at).as_secs_f64();
                if dt < 0.5 {
                    return *speed;
                }
                (dt <= 30.0).then(|| done.saturating_sub(*before) as f64 / dt)
            }
            None => None,
        };
        self.last.insert(id, (now, done, speed));
        speed
    }
}

pub struct Server<A: Api> {
    api: A,
    rates: Rates,
}

fn human(b: f64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b;
    let mut i = 0;
    while v >= 1024.0 && i + 1 < U.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn state(d: &Value) -> &str {
    d["status"]["state"].as_str().unwrap_or("Unknown")
}

fn name(d: &Value) -> String {
    d["path"].as_str().and_then(|p| std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| d["request"]["url"].as_str().unwrap_or_default().to_string())
}

/// The plain-words line an agent reads for one download.
fn line(d: &Value, speed: Option<f64>) -> String {
    let size = d["size"].as_u64();
    let done = d["downloaded"].as_u64().unwrap_or(0);
    let st = state(d);
    let mut s = format!("#{} {} — {}", d["id"], name(d), st.to_lowercase());
    match (size, st) {
        (_, "Done") => {}
        (Some(t), _) if t > 0 => s.push_str(&format!(", {} of {} ({:.0}%)", human(done as f64), human(t as f64), done as f64 * 100.0 / t as f64)),
        _ => s.push_str(&format!(", {} so far", human(done as f64))),
    }
    if let (Some(v), "Running") = (speed, st) {
        s.push_str(&format!(", {}/s", human(v)));
        if let Some(t) = size.filter(|t| *t > done && v > 0.0) {
            s.push_str(&format!(", about {} s left", ((t - done) as f64 / v).ceil() as u64));
        }
    }
    if let Some(e) = d["status"]["error"].as_str().or(d["note"].as_str()) {
        s.push_str(&format!(" ({e})"));
    }
    s
}

/// One download as structured content.
fn summary(d: &Value, speed: Option<f64>) -> Value {
    json!({
        "id": d["id"],
        "name": name(d),
        "url": d["request"]["url"].as_str().map(|u| reidm_core::listfile::without_password(u).unwrap_or_else(|| u.to_string())),
        "state": state(d),
        "error": d["status"]["error"],
        "size": d["size"],
        "downloaded": d["downloaded"],
        "bytes_per_second": speed.map(|s| s.round() as u64),
        "path": d["path"],
    })
}

fn video_site(url: &str) -> bool {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").trim_start_matches("m.").to_ascii_lowercase())).is_some_and(|h| VIDEO_SITES.iter().any(|s| h == *s || h.ends_with(&format!(".{s}"))))
}

/// What to ask yt-dlp for, from the agent's `quality`.
fn media(quality: Option<&str>, url: &str) -> Result<Option<Value>, String> {
    match quality.map(|q| q.trim().to_ascii_lowercase()) {
        None if video_site(url) => Ok(Some(json!({ "format": "bestvideo*+bestaudio/best" }))),
        None => Ok(None),
        Some(q) if q == "best" => Ok(Some(json!({ "format": "bestvideo*+bestaudio/best" }))),
        Some(q) if q == "audio" => Ok(Some(json!({ "format": "bestaudio/best", "audio": "mp3" }))),
        Some(q) => match q.trim_end_matches('p').parse::<u32>() {
            Ok(h) if (100..=8640).contains(&h) => Ok(Some(json!({ "format": format!("bestvideo[height<={h}]+bestaudio/best[height<={h}]/best") }))),
            _ => Err(format!("quality is \"best\", \"audio\" or a height such as \"720\", not {q:?}")),
        },
    }
}

impl<A: Api> Server<A> {
    pub fn new(api: A) -> Server<A> {
        Server { api, rates: Rates::default() }
    }

    async fn downloads(&mut self) -> Result<Vec<Value>> {
        let v = self.api.get("/api/downloads").await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    async fn one(&mut self, id: u64) -> Result<Value, String> {
        let d = self.api.get(&format!("/api/downloads/{id}")).await.map_err(|e| format!("{e:#}"))?;
        if d.is_null() || d["id"].is_null() {
            return Err(format!("there is no download #{id}"));
        }
        Ok(d)
    }

    fn speed(&mut self, d: &Value) -> Option<f64> {
        let id = d["id"].as_u64()?;
        self.rates.note(id, d["downloaded"].as_u64().unwrap_or(0), Instant::now())
    }

    fn ids(args: &Value) -> Vec<u64> {
        args["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_u64()).collect()
    }

    /// Run one tool. `Ok` is what it did, in words and as data; `Err` is why it couldn't.
    pub async fn call(&mut self, tool: &str, args: &Value) -> Result<(String, Value), String> {
        self.api.ensure().await.map_err(|e| format!("{e:#}"))?;
        let e = |e: anyhow::Error| format!("{e:#}");
        match tool {
            "add_download" => {
                let urls: Vec<String> = args["urls"].as_array().ok_or("urls must be a list of links")?.iter().filter_map(|u| u.as_str().map(|s| s.trim().to_string())).filter(|u| !u.is_empty()).collect();
                if urls.is_empty() || urls.len() > 100 {
                    return Err("give between 1 and 100 links".into());
                }
                let filename = args["filename"].as_str().filter(|_| urls.len() == 1);
                // A queue by its name (or number), as the user sees it.
                let queue = match args["queue"].as_str().map(str::trim).filter(|q| !q.is_empty()) {
                    None => None,
                    Some(q) => {
                        let all = self.api.get("/api/queues").await.map_err(e)?;
                        let all = all.as_array().cloned().unwrap_or_default();
                        let found = all.iter().find(|r| r["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(q)) || r["id"].as_u64().map(|n| n.to_string()).as_deref() == Some(q));
                        match found {
                            Some(r) => r["id"].as_u64(),
                            None => {
                                let names: Vec<&str> = all.iter().filter_map(|r| r["name"].as_str()).collect();
                                return Err(format!("there is no queue {q:?}; the queues are: {}", names.join(", ")));
                            }
                        }
                    }
                };
                let mut lines = Vec::new();
                let mut data = Vec::new();
                for url in &urls {
                    let media = media(args["quality"].as_str(), url)?;
                    let body = json!({
                        "url": url,
                        "dir": args["folder"].as_str(),
                        "filename": filename,
                        "later": args["later"].as_bool().unwrap_or(false),
                        "queue": queue,
                        "referer": args["referer"].as_str(),
                        "media": media,
                    });
                    match self.api.post("/api/downloads", body).await {
                        Ok(v) => {
                            let outcome = v["outcome"].as_str().unwrap_or("new");
                            lines.push(format!("#{} {url} — {}", v["id"], match outcome {
                                "already_complete" => "already downloaded",
                                "existing" => "already in the list; resumed",
                                _ => "added",
                            }));
                            data.push(json!({ "url": url, "id": v["id"], "outcome": outcome }));
                        }
                        Err(err) => {
                            lines.push(format!("{url} — not added: {err:#}"));
                            data.push(json!({ "url": url, "error": format!("{err:#}") }));
                        }
                    }
                }
                if data.iter().all(|d| d["error"].is_string()) {
                    return Err(lines.join("\n"));
                }
                Ok((lines.join("\n"), json!({ "downloads": data })))
            }
            "add_model" => {
                let model = args["model"].as_str().ok_or("model is org/name or a link")?;
                let token = std::env::var("HF_TOKEN").ok().or_else(|| std::env::var("HUGGING_FACE_HUB_TOKEN").ok());
                let endpoint = std::env::var("HF_ENDPOINT").ok();
                let body = json!({ "model": model, "include": args["include"], "lm_studio": args["lm_studio"].as_bool().unwrap_or(false), "later": args["later"].as_bool().unwrap_or(false), "token": token, "endpoint": endpoint });
                let body = if body["include"].is_null() { let mut b = body; b["include"] = json!([]); b } else { body };
                let v = self.api.post("/api/models/huggingface", body).await.map_err(e)?;
                let results = v["results"].as_array().cloned().unwrap_or_default();
                let lines: Vec<String> = results.iter().map(|r| match r["error"].as_str() {
                    Some(err) => format!("{} — not added: {err}", r["url"].as_str().unwrap_or("")),
                    None => format!("#{} {}", r["id"], r["url"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("")),
                }).collect();
                Ok((format!("{model}: {} file(s)\n{}", results.len(), lines.join("\n")), json!({ "downloads": results })))
            }
            "add_gallery" => {
                let url = args["url"].as_str().ok_or("url is the gallery's page")?;
                if args["list"].as_bool() == Some(true) {
                    let g = self.api.post("/api/galleries", json!({ "url": url, "list": true })).await.map_err(e)?;
                    let files = g["files"].as_array().cloned().unwrap_or_default();
                    let lines: Vec<String> = files.iter().enumerate().take(200).map(|(i, f)| format!("{i}: {}", f["name"].as_str().unwrap_or(""))).collect();
                    let more = if files.len() > 200 { format!("\n… and {} more", files.len() - 200) } else { String::new() };
                    return Ok((format!("{} — {} file(s) into Images/{}\n{}{more}", g["title"].as_str().unwrap_or(""), files.len(), g["folder"].as_str().unwrap_or(""), lines.join("\n")), g));
                }
                let body = json!({ "url": url, "indices": args["indices"], "later": args["later"].as_bool().unwrap_or(false) });
                let v = self.api.post("/api/galleries", body).await.map_err(e)?;
                let results = v["results"].as_array().cloned().unwrap_or_default();
                let added = results.iter().filter(|r| r["error"].is_null()).count();
                let failed: Vec<String> = results.iter().filter_map(|r| r["error"].as_str().map(|err| format!("{} — {err}", r["name"].as_str().unwrap_or("")))).take(10).collect();
                let text = format!("{}: {added} of {} file(s) added into Images/{}{}", v["title"].as_str().unwrap_or(""), results.len(), v["folder"].as_str().unwrap_or(""), if failed.is_empty() { String::new() } else { format!("\n{}", failed.join("\n")) });
                Ok((text, json!({ "downloads": results })))
            }
            "list_downloads" => {
                let want = args["status"].as_str().unwrap_or("all");
                let search = args["search"].as_str().map(str::to_lowercase);
                let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 500) as usize;
                let mut all = self.downloads().await.map_err(e)?;
                all.sort_by_key(|d| std::cmp::Reverse(d["added"].as_u64().unwrap_or(0)));
                let picked: Vec<Value> = all
                    .into_iter()
                    .filter(|d| match (want, state(d)) {
                        ("all", _) => true,
                        ("active", s) => s == "Running",
                        ("queued", s) => s == "Queued",
                        ("paused", s) => s == "Paused",
                        ("finished", s) => s == "Done",
                        ("failed", s) => s == "Failed",
                        ("unfinished", s) => s != "Done",
                        _ => false,
                    })
                    .filter(|d| search.as_ref().is_none_or(|q| name(d).to_lowercase().contains(q) || d["request"]["url"].as_str().unwrap_or_default().to_lowercase().contains(q)))
                    .take(limit)
                    .collect();
                if picked.is_empty() {
                    return Ok(("No downloads match.".into(), json!({ "downloads": [] })));
                }
                let lines: Vec<String> = picked.iter().map(|d| {
                    let s = self.speed(d);
                    line(d, s)
                }).collect();
                let data: Vec<Value> = picked.iter().map(|d| summary(d, self.rates.last.get(&d["id"].as_u64().unwrap_or(0)).and_then(|x| x.2))).collect();
                Ok((lines.join("\n"), json!({ "downloads": data })))
            }
            "get_download" => {
                let id = args["id"].as_u64().ok_or("id must be a download number")?;
                let d = self.one(id).await?;
                let s = self.speed(&d);
                Ok((line(&d, s), summary(&d, s)))
            }
            "wait_for_download" => {
                let id = args["id"].as_u64().ok_or("id must be a download number")?;
                let limit = Duration::from_secs(args["timeout_seconds"].as_u64().unwrap_or(600).clamp(1, WAIT_MAX));
                let start = Instant::now();
                loop {
                    let d = self.one(id).await?;
                    let s = self.speed(&d);
                    match state(&d) {
                        "Done" | "Failed" | "Paused" => return Ok((line(&d, s), summary(&d, s))),
                        _ if start.elapsed() >= limit => return Ok((format!("Still going after {} s: {}", limit.as_secs(), line(&d, s)), summary(&d, s))),
                        _ => tokio::time::sleep(Duration::from_secs(1)).await,
                    }
                }
            }
            "pause_downloads" | "resume_downloads" => {
                let pause = tool == "pause_downloads";
                let mut ids = Self::ids(args);
                if args["all"].as_bool() == Some(true) {
                    let all = self.downloads().await.map_err(e)?;
                    ids = all.iter().filter(|d| if pause { matches!(state(d), "Running" | "Queued") || d["retry"].is_object() || d["waiting_for_space"] == true } else { matches!(state(d), "Paused" | "Failed") }).filter_map(|d| d["id"].as_u64()).collect();
                }
                if ids.is_empty() {
                    return Ok((format!("Nothing to {}.", if pause { "pause" } else { "resume" }), json!({ "ids": [] })));
                }
                self.api.post("/api/downloads/bulk", json!({ "ids": ids, "action": if pause { "pause" } else { "resume" } })).await.map_err(e)?;
                Ok((format!("{} {} download(s).", if pause { "Paused" } else { "Resumed" }, ids.len()), json!({ "ids": ids })))
            }
            "remove_downloads" => {
                let ids = Self::ids(args);
                if ids.is_empty() {
                    return Err("ids must name at least one download".into());
                }
                for id in &ids {
                    // Without `purge`: a finished file stays where it is.
                    self.api.delete(&format!("/api/downloads/{id}")).await.map_err(e)?;
                }
                Ok((format!("Took {} download(s) off the list; finished files are kept.", ids.len()), json!({ "ids": ids })))
            }
            "set_speed_limit" => {
                let l = args["limit"].as_str().ok_or("limit is a rate such as \"2M\", or \"off\"")?.trim();
                let body = if l.eq_ignore_ascii_case("off") || l == "0" {
                    json!({ "limit_enabled": false })
                } else {
                    let r = crate::parse_rate(l).map_err(e)?;
                    json!({ "limit_enabled": true, "speed_limit": r })
                };
                self.api.post("/api/settings", body.clone()).await.map_err(e)?;
                Ok((if body["limit_enabled"] == true { format!("Total speed limited to {}/s.", human(body["speed_limit"].as_u64().unwrap_or(0) as f64)) } else { "No speed limit.".into() }, body))
            }
            "get_status" => {
                let st = self.api.get("/api/status").await.map_err(e)?;
                let s = self.api.get("/api/settings").await.map_err(e)?;
                let all = self.downloads().await.map_err(e)?;
                let count = |f: &dyn Fn(&str) -> bool| all.iter().filter(|d| f(state(d))).count();
                let total: f64 = all.iter().filter(|d| state(d) == "Running").filter_map(|d| self.speed(d)).sum::<f64>().max(0.0);
                let (running, waiting, done, failed) = (count(&|s| s == "Running"), count(&|s| s == "Queued" || s == "Paused"), count(&|s| s == "Done"), count(&|s| s == "Failed"));
                let limit = (s["limit_enabled"] == true).then(|| s["speed_limit"].as_u64().unwrap_or(0));
                let free = st["free_space"].as_array().and_then(|f| f.first()).and_then(|f| f["free"].as_u64());
                let text = format!(
                    "reIDM {}: {running} running, {waiting} waiting or paused, {done} done, {failed} failed; {}/s in total; speed limit {}; {} free in the download folder.",
                    st["version"].as_str().unwrap_or("?"),
                    human(total),
                    limit.map(|l| format!("{}/s", human(l as f64))).unwrap_or_else(|| "off".into()),
                    free.map(|f| human(f as f64)).unwrap_or_else(|| "unknown".into()),
                );
                Ok((text, json!({ "version": st["version"], "running": running, "waiting": waiting, "done": done, "failed": failed, "bytes_per_second": total.round() as u64, "speed_limit": limit, "free_bytes": free, "download_folder": s["default_dir"] })))
            }
            "show_reidm" => {
                let v = self.api.post("/api/window/show", json!({})).await.map_err(e)?;
                if v["window"] != true {
                    crate::launch::spawn_window().map_err(|err| format!("could not open reIDM's window: {err}"))?;
                }
                Ok(("reIDM's window is up.".into(), json!({ "ok": true })))
            }
            other => Err(format!("no tool named {other:?}")),
        }
    }

    /// Answer one message; `None` for a notification.
    pub async fn answer(&mut self, m: &Value) -> Option<Value> {
        let id = m.get("id").cloned()?;
        let method = m["method"].as_str().unwrap_or("");
        let result = match method {
            "initialize" => {
                let asked = m["params"]["protocolVersion"].as_str().unwrap_or("");
                let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "reidm", "title": "reIDM", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "reIDM is the download manager on this computer. Add links with add_download (files, video pages, magnet links), follow them with get_download or wait_for_download, and find earlier ones with list_downloads. Nothing here deletes files.",
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => {
                let tool = m["params"]["name"].as_str().unwrap_or("");
                let args = m["params"]["arguments"].clone();
                let args = if args.is_object() { args } else { json!({}) };
                if !tools().as_array().unwrap().iter().any(|t| t["name"] == tool) {
                    Err(json!({ "code": -32602, "message": format!("Unknown tool: {tool}") }))
                } else {
                    Ok(match self.call(tool, &args).await {
                        Ok((text, data)) => json!({ "content": [{ "type": "text", "text": text }], "structuredContent": data, "isError": false }),
                        Err(why) => json!({ "content": [{ "type": "text", "text": why }], "isError": true }),
                    })
                }
            }
            "resources/list" => Ok(json!({ "resources": [] })),
            "prompts/list" => Ok(json!({ "prompts": [] })),
            _ => Err(json!({ "code": -32601, "message": format!("Method not found: {method}") })),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
        })
    }
}

/// Serve MCP over stdin and stdout until the agent closes stdin.
pub async fn run() -> Result<()> {
    let mut server = Server::new(Local);
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(text) = lines.next_line().await? {
        if text.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&text) {
            Ok(Value::Array(batch)) => {
                let mut answers = Vec::new();
                for m in &batch {
                    if let Some(a) = server.answer(m).await {
                        answers.push(a);
                    }
                }
                (!answers.is_empty()).then_some(Value::Array(answers))
            }
            Ok(m) => server.answer(&m).await,
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } })),
        };
        if let Some(r) = reply {
            out.write_all(format!("{r}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A service with a list in memory.
    struct Fake {
        items: Mutex<Vec<Value>>,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl Fake {
        fn with(items: Vec<Value>) -> Fake {
            Fake { items: Mutex::new(items), calls: Mutex::default() }
        }
    }

    fn item(id: u64, state: &str, size: u64, done: u64, added: u64) -> Value {
        json!({ "id": id, "request": { "url": format!("https://h/f{id}.zip") }, "path": format!("/dl/f{id}.zip"), "size": size, "downloaded": done, "status": { "state": state }, "added": added })
    }

    impl Api for &Fake {
        async fn get(&self, path: &str) -> Result<Value> {
            let items = self.items.lock().unwrap().clone();
            Ok(match path {
                "/api/downloads" => Value::Array(items),
                "/api/status" => json!({ "version": "9.9.9", "free_space": [{ "free": 1u64 << 30 }] }),
                "/api/settings" => json!({ "limit_enabled": false, "default_dir": "/dl" }),
                "/api/queues" => json!([{ "id": 1, "name": "Download Later" }, { "id": 2, "name": "Night" }]),
                p => {
                    let id: u64 = p.rsplit('/').next().unwrap().parse()?;
                    items.into_iter().find(|i| i["id"] == id).unwrap_or(Value::Null)
                }
            })
        }
        async fn post(&self, path: &str, body: Value) -> Result<Value> {
            self.calls.lock().unwrap().push((path.into(), body.clone()));
            if path == "/api/downloads" {
                if body["url"].as_str().unwrap().starts_with("gopher:") {
                    anyhow::bail!("unsupported scheme \"ftp\" (only http/https)");
                }
                return Ok(json!({ "id": 7, "outcome": "new" }));
            }
            Ok(json!({ "window": true }))
        }
        async fn delete(&self, path: &str) -> Result<()> {
            self.calls.lock().unwrap().push((path.into(), Value::Null));
            Ok(())
        }
        async fn ensure(&self) -> Result<()> {
            Ok(())
        }
    }

    async fn call(f: &Fake, m: Value) -> Value {
        Server::new(f).answer(&m).await.unwrap()
    }

    #[tokio::test]
    async fn a_download_goes_into_a_queue_by_its_name() {
        let f = Fake::with(vec![]);
        let r = call(&f, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "add_download", "arguments": { "urls": ["https://h/a.iso"], "queue": "night" } } })).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let calls = f.calls.lock().unwrap().clone();
        assert_eq!(calls.last().unwrap().1["queue"], 2);
        let r = call(&f, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "add_download", "arguments": { "urls": ["https://h/b.iso"], "queue": "Weekend" } } })).await;
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("Download Later, Night"), "{r}");
    }

    #[tokio::test]
    async fn the_handshake_and_the_tools_list() {
        let f = Fake::with(vec![]);
        let r = call(&f, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } } })).await;
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26", "the client's version when it is one we speak");
        assert_eq!(r["result"]["serverInfo"]["name"], "reidm");
        let r = call(&f, json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "2099-01-01" } })).await;
        assert_eq!(r["result"]["protocolVersion"], VERSIONS[0]);
        assert!(Server::new(&f).answer(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await.is_none());
        let t = call(&f, json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).await;
        let names: Vec<&str> = t["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), 12);
        for tool in t["result"]["tools"].as_array().unwrap() {
            assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
            assert!(tool["description"].as_str().unwrap().len() > 20);
        }
        assert_eq!(call(&f, json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" })).await["error"]["code"], -32601);
        assert_eq!(call(&f, json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "rm_rf" } })).await["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn adding_files_and_videos() {
        let f = Fake::with(vec![]);
        let r = call(&f, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "add_download", "arguments": {
            "urls": ["https://h/a.zip", "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "gopher://h/x"], "folder": "/tmp/x"
        } } })).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("#7 https://h/a.zip — added") && text.contains("gopher://h/x — not added"), "{text}");
        let calls = f.calls.lock().unwrap().clone();
        assert!(calls[0].1["media"].is_null(), "a file goes to the engine");
        assert_eq!(calls[1].1["media"]["format"], "bestvideo*+bestaudio/best", "a video site's page to yt-dlp");
        assert_eq!(calls[0].1["dir"], "/tmp/x");
        // Every link refused: the tool says it failed.
        let r = call(&f, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "add_download", "arguments": { "urls": ["gopher://h/x"] } } })).await;
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(media(Some("audio"), "https://h/").unwrap().unwrap()["audio"], "mp3");
        assert!(media(Some("720p"), "https://h/").unwrap().unwrap()["format"].as_str().unwrap().contains("height<=720"));
        assert!(media(Some("huge"), "https://h/").is_err());
    }

    #[tokio::test]
    async fn listing_waiting_and_acting() {
        let f = Fake::with(vec![item(1, "Done", 100, 100, 10), item(2, "Running", 1000, 250, 20), item(3, "Paused", 1000, 0, 30)]);
        let mut s = Server::new(&f);
        let (text, data) = s.call("list_downloads", &json!({ "status": "unfinished" })).await.unwrap();
        assert_eq!(data["downloads"].as_array().unwrap().len(), 2);
        assert!(text.starts_with("#3 f3.zip"), "newest first: {text}");
        let (text, _) = s.call("get_download", &json!({ "id": 2 })).await.unwrap();
        assert!(text.contains("250 B of 1000 B (25%)"), "{text}");
        assert!(s.call("get_download", &json!({ "id": 99 })).await.unwrap_err().contains("no download #99"));
        let (text, d) = s.call("wait_for_download", &json!({ "id": 1 })).await.unwrap();
        assert_eq!(d["state"], "Done");
        assert!(text.contains("done"));
        let (text, _) = s.call("wait_for_download", &json!({ "id": 2, "timeout_seconds": 1 })).await.unwrap();
        assert!(text.starts_with("Still going after 1 s"), "{text}");
        s.call("pause_downloads", &json!({ "all": true })).await.unwrap();
        s.call("remove_downloads", &json!({ "ids": [1] })).await.unwrap();
        s.call("set_speed_limit", &json!({ "limit": "2M" })).await.unwrap();
        let calls = f.calls.lock().unwrap().clone();
        assert_eq!(calls[0].1, json!({ "ids": [2], "action": "pause" }));
        assert_eq!(calls[1].0, "/api/downloads/1", "removed without purge: the file stays");
        assert_eq!(calls[2].1, json!({ "limit_enabled": true, "speed_limit": 2u64 << 20 }));
        let (text, st) = s.call("get_status", &json!({})).await.unwrap();
        assert_eq!((st["running"].as_u64(), st["done"].as_u64()), (Some(1), Some(1)));
        assert!(text.contains("reIDM 9.9.9"));
    }

    #[test]
    fn speeds_come_from_progress() {
        let mut r = Rates::default();
        let t = Instant::now();
        assert_eq!(r.note(1, 0, t), None);
        assert_eq!(r.note(1, 2048, t + Duration::from_secs(2)), Some(1024.0));
        assert_eq!(r.note(1, 4096, t + Duration::from_secs(60)), None, "too long ago to say");
        assert!(video_site("https://m.youtube.com/watch?v=x") && !video_site("https://example.com/v.mp4"));
    }
}
