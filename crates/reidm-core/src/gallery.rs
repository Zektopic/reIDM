//! Image galleries through [gallery-dl](https://github.com/mikf/gallery-dl): a gallery's,
//! album's or profile's address becomes a list of its images, each then an ordinary download —
//! many connections, resumable, in the list like any other — into
//! `Images/<site>/<gallery>/`.
//!
//! gallery-dl only *lists* here (`--resolve-json`); reIDM downloads. The program is a gallery-dl
//! on the `PATH` when reIDM has no build for this system, else reIDM's own copy of the project's
//! standalone build (`gdl-org/builds`, linked from gallery-dl's README), fetched on first use,
//! checked against the SHA-256 GitHub records for the file, and looked at again once a day.

use crate::media::{clear_failure, failed_recently, fetch_to, find_on_path, kill_tree, modified_within, note_failure, on_trial, place_if_it_runs, tools_dir, write_private, CHECK_EVERY, EXE, RECHECK_AFTER_FAILURE, REFETCH_AFTER_FAILURE};
use crate::{sanitize_filename, AddOptions, Category, Manager, Media, Request};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the newest standalone build is described, with each file's SHA-256.
const BUILDS: &str = "https://api.github.com/repos/gdl-org/builds/releases/latest";
/// The most a gallery's listing may take: big profiles list thousands of images, page by page.
const LIST_WITHIN: Duration = Duration::from_secs(600);
/// The most of a listing read.
const MAX_LISTING: usize = 64 << 20;
/// The most images one gallery adds.
pub const MAX_FILES: usize = 10_000;

static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The build that runs here, if the project publishes one.
fn asset() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64" | "aarch64") => Some("gallery-dl_windows.exe"),
        ("windows", "x86") => Some("gallery-dl_windows_x86.exe"),
        ("macos", _) => Some("gallery-dl_macos"),
        ("linux", "x86_64") => Some("gallery-dl_linux"),
        _ => None,
    }
}

/// One file of a release, as GitHub describes it.
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

/// The gallery-dl to run, fetched or updated as needed.
pub(crate) async fn gallery_dl(http: &reqwest::Client, data_dir: &Path) -> Result<PathBuf> {
    gallery_dl_from(http, data_dir, BUILDS).await
}

pub(crate) async fn gallery_dl_from(http: &reqwest::Client, data_dir: &Path, release: &str) -> Result<PathBuf> {
    let dir = tools_dir(data_dir);
    let path = dir.join(format!("gallery-dl{EXE}"));
    let stamp = dir.join("gallery-dl.version");
    let current = || path.is_file() && (modified_within(&stamp, CHECK_EVERY) || failed_recently(&path, RECHECK_AFTER_FAILURE).is_some());
    if current() {
        return Ok(path);
    }
    let Some(asset) = asset() else {
        return find_on_path("gallery-dl").context("gallery-dl publishes no build for this system; install gallery-dl (pip install gallery-dl) and put it on the PATH");
    };
    let _one = LOCK.lock().await;
    if current() {
        return Ok(path);
    }
    if !path.is_file() {
        if let Some(why) = failed_recently(&path, REFETCH_AFTER_FAILURE) {
            return find_on_path("gallery-dl").ok_or_else(|| anyhow!("could not get gallery-dl, which reIDM needs for galleries: {why} (reIDM tries again in a couple of minutes)"));
        }
    }
    let fetched = async {
        let r = tokio::time::timeout(Duration::from_secs(30), http.get(release).header(reqwest::header::ACCEPT, "application/vnd.github+json").header(reqwest::header::USER_AGENT, concat!("reIDM/", env!("CARGO_PKG_VERSION"))).send())
            .await
            .context("GitHub did not answer")??
            .error_for_status()?;
        let rel: Release = r.json().await.context("GitHub's answer was not a release")?;
        if path.is_file() && std::fs::read_to_string(&stamp).ok().as_deref().map(str::trim) == Some(rel.tag_name.as_str()) {
            return Ok(rel.tag_name);
        }
        let a = rel.assets.iter().find(|a| a.name == asset).with_context(|| format!("the release {} has no {asset}", rel.tag_name))?;
        let want = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase).context("GitHub gives no SHA-256 for the file; not running it unchecked")?;
        tracing::info!("fetching gallery-dl {}", rel.tag_name);
        std::fs::create_dir_all(&dir)?;
        let tmp = on_trial(&path);
        let got = fetch_to(http, &a.browser_download_url, &tmp).await?;
        if got != want {
            let _ = std::fs::remove_file(&tmp);
            bail!("gallery-dl's download doesn't match its SHA-256 (expected {want}, got {got}); not running it");
        }
        place_if_it_runs(&tmp, &path).await?;
        anyhow::Ok(rel.tag_name)
    }
    .await;
    match fetched {
        Ok(tag) => {
            clear_failure(&path);
            let _ = std::fs::write(&stamp, tag);
            Ok(path)
        }
        Err(e) => {
            note_failure(&path, &e);
            if path.is_file() {
                tracing::warn!("could not check for a newer gallery-dl: {e:#}");
                Ok(path)
            } else {
                find_on_path("gallery-dl").ok_or_else(|| e.context("could not get gallery-dl, which reIDM needs for galleries"))
            }
        }
    }
}

/// One file of a gallery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryFile {
    pub url: String,
    /// The name it is saved under, unique within the gallery.
    pub name: String,
    /// A video the site serves through yt-dlp, not a file.
    #[serde(default)]
    pub video: bool,
    /// Headers the site wants with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
}

/// A gallery: where its files go, and what they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gallery {
    pub url: String,
    /// The site, as gallery-dl names it (`imgur`, `reddit`…).
    pub site: String,
    pub title: String,
    /// `<site>/<gallery>`, under the Images folder.
    pub folder: String,
    pub files: Vec<GalleryFile>,
}

/// A text value of gallery-dl's metadata, numbers included.
fn text(v: &serde_json::Value, key: &str) -> Option<String> {
    match &v[key] {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// What a gallery is called, from its metadata: its title, else its album, id or owner.
fn gallery_name(meta: &serde_json::Value) -> Option<String> {
    ["title", "album", "gallery", "gallery_id", "album_id", "user", "username", "author", "subcategory"]
        .iter()
        .find_map(|k| text(meta, k).or_else(|| meta[*k]["name"].as_str().map(str::to_string).or_else(|| meta[*k]["title"].as_str().map(str::to_string))))
}

/// A folder or file name safe everywhere, and short enough.
fn part(s: &str) -> String {
    // Slashes would make more folders (and `sanitize_filename` keeps only what follows the last).
    let s: String = sanitize_filename(&s.replace(['/', '\\'], "_")).chars().take(80).collect();
    let s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() {
        "gallery".into()
    } else {
        s
    }
}

/// Read gallery-dl's `--resolve-json` answer: `[[2, {meta}], [3, "url", {meta}], …]` — a
/// directory's metadata, then each file's address and metadata.
pub fn parse_listing(page: &str, json: &[u8]) -> Result<Gallery> {
    let v: serde_json::Value = serde_json::from_slice(json).context("gallery-dl's answer was not JSON")?;
    let msgs = v.as_array().context("gallery-dl's answer was not a list")?;
    let mut dir_meta: Option<&serde_json::Value> = None;
    let mut files = Vec::new();
    let mut names: HashSet<String> = HashSet::new();
    let page_url = url::Url::parse(page).ok();
    for m in msgs {
        let Some(m) = m.as_array() else { continue };
        match m.first().and_then(|t| t.as_u64()) {
            // Directory: the gallery's own metadata.
            Some(2) if dir_meta.is_none() => dir_meta = m.get(1),
            // Url: one file.
            Some(3) => {
                let (Some(url), meta) = (m.get(1).and_then(|u| u.as_str()), m.get(2).unwrap_or(&serde_json::Value::Null)) else { continue };
                if dir_meta.is_none() {
                    dir_meta = Some(meta);
                }
                // `text:` entries are a post's words, not a file.
                if url.starts_with("text:") {
                    continue;
                }
                let (url, video) = match url.strip_prefix("ytdl:") {
                    Some(u) => (u.to_string(), true),
                    None => (url.to_string(), false),
                };
                let Ok(u) = url::Url::parse(&url) else { continue };
                if !matches!(u.scheme(), "http" | "https") {
                    continue;
                }
                let from_url = u.path_segments().and_then(|mut s| s.next_back()).map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()).unwrap_or_default();
                let stem = text(meta, "filename").unwrap_or_else(|| from_url.rsplit_once('.').map_or(from_url.clone(), |(s, _)| s.to_string()));
                let ext = text(meta, "extension").or_else(|| from_url.rsplit_once('.').map(|(_, e)| e.to_string())).filter(|e| e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()));
                let base = part(if stem.is_empty() { "file" } else { &stem });
                let mut name = match &ext {
                    Some(e) if !video => format!("{base}.{e}"),
                    _ => base.clone(),
                };
                // Two files of one name in one gallery: the second gets a number.
                let mut n = 1;
                while !names.insert(name.to_lowercase()) {
                    n += 1;
                    name = match &ext {
                        Some(e) if !video => format!("{base} ({n}).{e}"),
                        _ => format!("{base} ({n})"),
                    };
                }
                let headers = &meta["_http_headers"];
                let header = |k: &str| headers.as_object().and_then(|h| h.iter().find(|(name, _)| name.eq_ignore_ascii_case(k))).and_then(|(_, v)| v.as_str()).map(str::to_string);
                let referer = header("Referer").or_else(|| page_url.as_ref().map(|p| p.to_string()));
                files.push(GalleryFile { url, name, video, referer, user_agent: header("User-Agent") });
                if files.len() >= MAX_FILES {
                    break;
                }
            }
            _ => {}
        }
    }
    if files.is_empty() {
        bail!("no images found at that address");
    }
    let meta = dir_meta.cloned().unwrap_or_default();
    let site = text(&meta, "category").unwrap_or_else(|| page_url.as_ref().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "gallery".into()));
    let title = gallery_name(&meta).unwrap_or_else(|| site.clone());
    Ok(Gallery { url: page.to_string(), folder: format!("{}/{}", part(&site), part(&title)), site, title, files })
}

/// Options for adding a gallery.
#[derive(Debug, Clone, Default)]
pub struct GalleryAdd {
    /// Only these files, by their place in the listing; all when `None`.
    pub indices: Option<Vec<usize>>,
    /// The folder, instead of `<Images>/<site>/<gallery>`.
    pub dir: Option<PathBuf>,
    pub opts: AddOptions,
    /// The browser's cookies for the gallery's site, for galleries behind a sign-in.
    pub cookie: Option<String>,
}

impl Manager {
    /// List a gallery's files with gallery-dl.
    pub async fn gallery(&self, url: &str, cookie: Option<&str>) -> Result<Gallery> {
        use tokio::io::AsyncReadExt;
        let page = url::Url::parse(url.trim()).context("invalid URL")?;
        if !matches!(page.scheme(), "http" | "https") {
            bail!("unsupported scheme {:?}", page.scheme());
        }
        let data_dir = self.data_dir().to_path_buf();
        let exe = gallery_dl(&self.http(), &data_dir).await?;
        let mut cmd = crate::media::tool_command(&exe, &data_dir);
        cmd.args(["--resolve-json", "--no-colors"]);
        // Files only this user can read, for a proxy's password and the browser's cookies.
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut temp = Vec::new();
        let proxy = self.settings().proxy.for_videos(page.as_str());
        match proxy.as_deref() {
            None => {}
            // No proxy at all, whatever the environment says.
            Some("") => {
                cmd.env("NO_PROXY", "*").env("no_proxy", "*");
            }
            Some(p) => {
                let f = data_dir.join(format!("gallery-dl-{}-{n}.json", std::process::id()));
                write_private(&f, &serde_json::json!({ "extractor": { "proxy": p } }).to_string())?;
                cmd.arg("--config").arg(&f);
                temp.push(f);
            }
        }
        if let Some(c) = cookie.filter(|c| !c.trim().is_empty()) {
            let f = data_dir.join(format!("gallery-dl-cookies-{}-{n}.txt", std::process::id()));
            write_private(&f, &crate::media::cookie_file(c, &page))?;
            cmd.arg("--cookies").arg(&f);
            temp.push(f);
        }
        cmd.arg("--").arg(page.as_str());
        cmd.env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1").stdin(std::process::Stdio::null());
        cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        #[cfg(unix)]
        cmd.process_group(0);
        let run = async {
            let mut child = cmd.spawn().with_context(|| format!("cannot run {}", exe.display()))?;
            let (mut so, mut se) = (child.stdout.take().context("no stdout")?, child.stderr.take().context("no stderr")?);
            let out = tokio::spawn(async move {
                let mut v = Vec::new();
                let _ = (&mut so).take(MAX_LISTING as u64 + 1).read_to_end(&mut v).await;
                v
            });
            let err = tokio::spawn(async move {
                let mut v = Vec::new();
                let _ = (&mut se).take(1 << 20).read_to_end(&mut v).await;
                v
            });
            let status = match tokio::time::timeout(LIST_WITHIN, child.wait()).await {
                Ok(s) => s?,
                Err(_) => {
                    kill_tree(&mut child).await;
                    bail!("gallery-dl took longer than {} minutes to list the gallery", LIST_WITHIN.as_secs() / 60);
                }
            };
            let grace = Duration::from_secs(3);
            let stdout = tokio::time::timeout(grace, out).await.ok().and_then(Result::ok).unwrap_or_default();
            let stderr = tokio::time::timeout(grace, err).await.ok().and_then(Result::ok).unwrap_or_default();
            if stdout.len() > MAX_LISTING {
                bail!("the gallery's listing is larger than {} MiB", MAX_LISTING >> 20);
            }
            if !status.success() && stdout.iter().all(u8::is_ascii_whitespace) {
                let why = String::from_utf8_lossy(&stderr).lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
                bail!("gallery-dl could not read that page{}", if why.is_empty() { String::new() } else { format!(": {why}") });
            }
            parse_listing(page.as_str(), &stdout)
        }
        .await;
        for f in temp {
            let _ = std::fs::remove_file(f);
        }
        run
    }

    /// Add a gallery's files as downloads. Answers the gallery and each file's outcome.
    pub async fn add_gallery(&self, url: &str, how: GalleryAdd) -> Result<(Gallery, Vec<(String, Result<crate::AddOutcome>)>)> {
        let g = self.gallery(url, how.cookie.as_deref()).await?;
        let dir = how.dir.clone().unwrap_or_else(|| {
            let mut d = self.settings().folder(Category::Images);
            for p in g.folder.split('/') {
                d.push(p);
            }
            d
        });
        let picked: Vec<&GalleryFile> = match &how.indices {
            Some(ix) => ix.iter().filter_map(|i| g.files.get(*i)).collect(),
            None => g.files.iter().collect(),
        };
        if picked.is_empty() {
            bail!("none of those files are in the gallery");
        }
        let reqs: Vec<Request> = picked
            .iter()
            .map(|f| Request {
                url: f.url.clone(),
                filename: Some(f.name.clone()),
                dir: Some(dir.clone()),
                referer: f.referer.clone(),
                user_agent: f.user_agent.clone(),
                cookie: how.cookie.clone().filter(|_| !f.video),
                media: f.video.then(|| Media { format: crate::media::selector(None, crate::media::VideoCodec::Any), ..Default::default() }),
                ..Default::default()
            })
            .collect();
        let me = self.clone();
        let opts = how.opts;
        let out = tokio::task::spawn_blocking(move || me.add_many_with(reqs, opts)).await.map_err(|e| anyhow!("{e}"))?;
        let names: Vec<String> = picked.iter().map(|f| f.name.clone()).collect();
        Ok((g, names.into_iter().zip(out).map(|(name, (_, r))| (name, r)).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_becomes_named_files_in_a_gallery_folder() {
        let json = br#"[
            [2, {"category": "imgur", "subcategory": "album", "album": {"id": "abc", "title": "Holiday / 2026"}, "count": 3}],
            [3, "https://i.example.com/a1.jpg", {"category": "imgur", "filename": "a1", "extension": "jpg", "num": 1}],
            [3, "https://i.example.com/x/a1.jpg?w=1", {"category": "imgur", "filename": "a1", "extension": "jpg", "num": 2, "_http_headers": {"Referer": "https://example.com/r"}}],
            [3, "text:Just words", {}],
            [3, "ytdl:https://v.example.com/clip", {"filename": "clip", "extension": "mp4"}],
            [3, "https://i.example.com/p/%E2%9C%93%20done.png", {}],
            [6, "https://example.com/another-gallery", {}]
        ]"#;
        let g = parse_listing("https://imgur.com/a/abc", json).unwrap();
        assert_eq!((g.site.as_str(), g.title.as_str()), ("imgur", "Holiday / 2026"));
        assert_eq!(g.folder, "imgur/Holiday _ 2026", "a slash in the title can't make another folder");
        let names: Vec<&str> = g.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a1.jpg", "a1 (2).jpg", "clip", "✓ done.png"]);
        assert_eq!(g.files[0].referer.as_deref(), Some("https://imgur.com/a/abc"), "the gallery's page by default");
        assert_eq!(g.files[1].referer.as_deref(), Some("https://example.com/r"), "the site's own header when it gives one");
        assert!(g.files[2].video && g.files[2].url == "https://v.example.com/clip");
        assert!(parse_listing("https://x/", b"[]").is_err());
        assert!(parse_listing("https://x/", b"not json").is_err());
    }

    /// A local "GitHub": the release (with each file's SHA-256) and the file itself.
    fn github(file: Vec<u8>, digest: String) -> String {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let release = serde_json::json!({ "tag_name": "2026.12.11", "assets": [
            { "name": asset().unwrap_or("none"), "browser_download_url": format!("{base}/file"), "digest": digest },
            { "name": "something-else", "browser_download_url": format!("{base}/nope") },
        ] })
        .to_string()
        .into_bytes();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                let _ = r.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let body = if line.contains("/release") { &release } else { &file };
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = s.write_all(body);
            }
        });
        base
    }

    #[tokio::test]
    async fn gallery_dl_is_fetched_only_when_it_matches_its_sha256() {
        if asset().is_none() {
            return; // no build for this system: the PATH's is used, nothing fetched
        }
        use sha2::Digest;
        // One that runs here, as a new copy must: on Windows, a program of its own that says its version.
        let program = match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
            Some(r) => std::fs::read(Path::new(&r).join("System32").join("curl.exe")).unwrap(),
            None => b"#!/bin/sh\necho gallery-dl\n".to_vec(),
        };
        let sum: String = sha2::Sha256::digest(&program).iter().map(|b| format!("{b:02x}")).collect();
        let http = reqwest::Client::new();

        let dir = std::env::temp_dir().join(format!("reidm-gdl-fetch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bad = github(program.clone(), format!("sha256:{}", "0".repeat(64)));
        let e = gallery_dl_from(&http, &dir, &format!("{bad}/release")).await;
        let installed = dir.join("tools").join(format!("gallery-dl{EXE}"));
        assert!(!installed.exists(), "a file that doesn't match is never installed");
        if let Err(e) = e {
            assert!(format!("{e:#}").contains("doesn't match its SHA-256") || find_on_path("gallery-dl").is_none(), "{e:#}");
        }

        let _ = std::fs::remove_dir_all(&dir);
        // Another folder: a failed fetch is remembered for its folder, not retried at once.
        let dir = std::env::temp_dir().join(format!("reidm-gdl-fetch-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let good = github(program.clone(), format!("sha256:{sum}"));
        let path = gallery_dl_from(&http, &dir, &format!("{good}/release")).await.unwrap();
        assert_eq!(path, dir.join("tools").join(format!("gallery-dl{EXE}")));
        assert_eq!(std::fs::read(&path).unwrap(), program);
        assert_eq!(std::fs::read_to_string(dir.join("tools").join("gallery-dl.version")).unwrap(), "2026.12.11");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
