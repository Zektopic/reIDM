//! The programs videos and galleries need — yt-dlp, a JavaScript runtime, ffmpeg and gallery-dl: which
//! copy of each is used, in which version, and *Update now*. [`crate::media`] and [`crate::gallery`]
//! fetch them and keep them up to date by themselves.

use crate::media::{self, clear_failure, due_now, failed_recently, find_on_path, first_words, tools_dir, EXE};
use crate::{gallery, Manager};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One of the programs, as *Options* and `reidm tools` show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    /// `yt-dlp`, `Deno`, `ffmpeg` or `gallery-dl`; `Node` or `Bun` where one of those stands in for Deno.
    pub name: String,
    /// What it is for, in a few words.
    pub purpose: String,
    /// Whether it is reIDM's own copy, which reIDM keeps up to date, rather than one installed on the computer.
    pub own: bool,
    /// The program used; `None` when there is none yet.
    pub path: Option<PathBuf>,
    /// `None` when there is none, or it doesn't say.
    pub version: Option<String>,
    /// When reIDM last looked for a newer one, in seconds since 1970.
    pub checked: Option<u64>,
    /// Why the last look, or fetching it, failed.
    pub error: Option<String>,
}

/// Whether an *Update now* is at work.
static UPDATING: AtomicBool = AtomicBool::new(false);

/// What a program said of its version, by where it is and when it was put there: asking means running it,
/// which for some takes seconds.
static SAID: Mutex<Option<HashMap<(PathBuf, SystemTime), String>>> = Mutex::new(None);

/// The version in the first line a program gives: `ffmpeg version N-117 Copyright …`, `deno 2.5.0 (stable …)`,
/// `v22.1.0`, `2026.12.12`.
fn version_in(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    words.find(|w| w.trim_start_matches(['v', 'n', 'N', '-']).starts_with(|c: char| c.is_ascii_digit())).map(|w| w.trim_start_matches('v').to_string())
}

async fn version_of(exe: &Path, arg: &str) -> Option<String> {
    let key = (exe.to_path_buf(), std::fs::metadata(exe).and_then(|m| m.modified()).ok()?);
    if let Some(v) = SAID.lock().unwrap().as_ref().and_then(|m| m.get(&key)) {
        return Some(v.clone());
    }
    let v = version_in(&tokio::time::timeout(Duration::from_secs(30), first_words(exe, arg)).await.ok()?.ok()?)?;
    SAID.lock().unwrap().get_or_insert_default().insert(key, v.clone());
    Some(v)
}

impl Manager {
    /// The programs videos and galleries are fetched with, as they are now.
    pub async fn video_tools(&self) -> Vec<Tool> {
        let dir = tools_dir(self.data_dir());
        let ffmpeg = |d: &Path| d.join(format!("ffmpeg{EXE}"));
        // (name, purpose, reIDM's own: what failures are noted under, the program, its stamp; the
        // computer's; the argument for the version)
        let js = media::js_on_path();
        let js_name = match js.as_ref().map(|j| j.0) {
            Some("node") => "Node",
            Some("bun") => "Bun",
            _ => "Deno",
        };
        let own_ffmpeg = dir.join("ffmpeg");
        let tool = |n: &str| dir.join(format!("{n}{EXE}"));
        let all = [
            ("yt-dlp", "finds the videos", tool("yt-dlp"), tool("yt-dlp"), "yt-dlp", find_on_path("yt-dlp"), "--version"),
            (js_name, "yt-dlp needs it for YouTube", tool("deno"), tool("deno"), "deno", js.map(|j| j.1), "--version"),
            ("ffmpeg", "joins picture and sound, and converts", own_ffmpeg.clone(), ffmpeg(&own_ffmpeg), "ffmpeg", find_on_path("ffmpeg"), "-version"),
            ("gallery-dl", "lists galleries", tool("gallery-dl"), tool("gallery-dl"), "gallery-dl", find_on_path("gallery-dl"), "--version"),
        ];
        let mut out = Vec::new();
        for (name, purpose, noted, exe, stamp, system, arg) in all {
            let own = exe.is_file();
            let path = if own { Some(exe) } else { system };
            let stamp = dir.join(format!("{stamp}.version"));
            let version = match &path {
                Some(p) => version_of(p, arg).await,
                None => None,
            };
            out.push(Tool {
                name: if own && stamp.ends_with("deno.version") { "Deno".into() } else { name.into() },
                purpose: purpose.into(),
                own,
                path,
                version,
                // `Update now` sets it back to 1970, which is no time to show.
                checked: own.then(|| std::fs::metadata(&stamp).and_then(|m| m.modified()).ok()).flatten().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).filter(|s| *s > 0),
                error: failed_recently(&noted, Duration::from_secs(24 * 3600)),
            });
        }
        out
    }

    pub fn video_tools_updating(&self) -> bool {
        UPDATING.load(Ordering::SeqCst)
    }

    /// Get the newest of each program that is reIDM's own copy, and yt-dlp where there is none, now: checked
    /// and tried like any other fetch, so the copy there stays when the new one can't be had or doesn't
    /// run. How it went is in [`Tool::error`].
    ///
    /// Marked as at work at once; `None` when it is already.
    pub fn update_video_tools(&self) -> Option<impl std::future::Future<Output = ()> + Send + 'static> {
        if UPDATING.swap(true, Ordering::SeqCst) {
            return None;
        }
        // Also when this is given up halfway.
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                UPDATING.store(false, Ordering::SeqCst);
            }
        }
        let done = Done;
        let (http, data, nightly) = (self.http(), self.data_dir().to_path_buf(), self.settings().ytdlp_nightly);
        Some(async move {
            let _done = done;
            update_all(&http, &data, nightly).await;
        })
    }
}

async fn update_all(http: &reqwest::Client, data: &Path, nightly: bool) {
    let dir = tools_dir(data);
    let again = |noted: PathBuf, stamp: &str| {
        clear_failure(&noted);
        due_now(&dir.join(stamp));
    };
    let exe = |n: &str| dir.join(format!("{n}{EXE}"));
    again(exe("yt-dlp"), "yt-dlp.version");
    // Each notes its own failure.
    let _ = media::ytdlp(http, data, nightly).await;
    if exe("deno").is_file() {
        again(exe("deno"), "deno.version");
        let _ = media::update_deno(http, data, media::DENO_REPO).await;
    }
    if cfg!(windows) && dir.join("ffmpeg").join("ffmpeg.exe").is_file() {
        again(dir.join("ffmpeg"), "ffmpeg.version");
        let _ = media::update_ffmpeg(http, data, media::FFMPEG_REPO).await;
    }
    if exe("gallery-dl").is_file() {
        again(exe("gallery-dl"), "gallery-dl.version");
        let _ = gallery::gallery_dl(http, data).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_what_each_program_says() {
        for (line, v) in [
            ("2026.12.12", Some("2026.12.12")),
            ("deno 2.5.0 (stable, release, x86_64-unknown-linux-gnu)", Some("2.5.0")),
            ("v22.1.0", Some("22.1.0")),
            ("ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers", Some("6.1.1-3ubuntu5")),
            ("ffmpeg version N-121938-g1234567-20261220 Copyright (c)", Some("N-121938-g1234567-20261220")),
            ("", None),
        ] {
            assert_eq!(version_in(line).as_deref(), v, "{line:?}");
        }
    }

    /// GitHub, for one program: `releases/latest` names the tag, and each file is given as it is in `files`.
    #[cfg(unix)]
    fn releases(tag: std::sync::Arc<Mutex<String>>, files: std::sync::Arc<Mutex<HashMap<String, Vec<u8>>>>) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut req = [0u8; 4096];
                let n = s.read(&mut req).unwrap_or(0);
                let path = String::from_utf8_lossy(&req[..n]).split_whitespace().nth(1).unwrap_or("").to_string();
                if path.ends_with("/latest") {
                    let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: /releases/tag/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", tag.lock().unwrap());
                } else if let Some(b) = files.lock().unwrap().get(path.trim_start_matches('/')) {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len());
                    let _ = s.write_all(b);
                } else {
                    let _ = write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        });
        base
    }

    #[cfg(unix)]
    fn sum(b: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A zip of one stored file.
    #[cfg(unix)]
    fn zip_of(name: &str, data: &[u8]) -> Vec<u8> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        let sizes = |v: &mut Vec<u8>| {
            v.extend((data.len() as u32).to_le_bytes());
            v.extend((data.len() as u32).to_le_bytes());
            v.extend((name.len() as u16).to_le_bytes());
        };
        out.extend([0x50, 0x4b, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        sizes(&mut out);
        out.extend([0, 0]);
        out.extend(name.as_bytes());
        out.extend(data);
        dir.extend([0x50, 0x4b, 1, 2, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        sizes(&mut dir);
        dir.extend([0u8; 16]);
        dir.extend(name.as_bytes());
        let at = out.len() as u32;
        out.extend(&dir);
        out.extend([0x50, 0x4b, 5, 6, 0, 0, 0, 0, 1, 0, 1, 0]);
        out.extend((dir.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    /// Where only a proxy leads out, a program is fetched through it, the question for the newest included.
    #[tokio::test]
    async fn a_program_is_fetched_through_the_proxy_of_options() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut s = crate::saved_settings(Path::new("there is no such folder"));
        s.proxy.mode = crate::ProxyMode::Manual;
        s.proxy.host = "127.0.0.1".into();
        s.proxy.port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut req = [0u8; 4096];
                let n = s.read(&mut req).unwrap_or(0);
                let to = if String::from_utf8_lossy(&req[..n]).starts_with("GET http://tools.invalid/latest ") { "Location: http://tools.invalid/tag/v7\r\n" } else { "" };
                let _ = write!(s, "HTTP/1.1 {}\r\n{to}Content-Length: 0\r\nConnection: close\r\n\r\n", if to.is_empty() { "200 OK" } else { "302 Found" });
            }
        });
        let http = crate::http_client(&s).unwrap();
        assert_eq!(media::latest_tag(&http, "http://tools.invalid").await.unwrap(), "v7");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn deno_and_ffmpeg_are_renewed_and_an_old_copy_stays_until_the_new_one_runs() {
        let data = std::env::temp_dir().join(format!("reidm-renew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let dir = tools_dir(&data);
        std::fs::create_dir_all(&dir).unwrap();
        let (tag, files) = (std::sync::Arc::new(Mutex::new(String::new())), std::sync::Arc::new(Mutex::new(HashMap::new())));
        let repo = releases(tag.clone(), files.clone());
        let http = reqwest::Client::new();
        let deno = dir.join("deno");
        let publish = |t: &str, body: &str, good: bool| {
            let target = media::deno_target().unwrap();
            let zip = zip_of("deno", body.as_bytes());
            let asset = format!("deno-{target}.zip");
            let mut f = files.lock().unwrap();
            f.insert(format!("download/{t}/{asset}.sha256sum"), format!("{}  {asset}\n", if good { sum(&zip) } else { "0".repeat(64) }).into_bytes());
            f.insert(format!("download/{t}/{asset}"), zip);
            *tag.lock().unwrap() = t.into();
        };
        let script = |v: &str| format!("#!/bin/sh\necho deno {v}\n");
        let there = || std::fs::read_to_string(&deno).unwrap();
        // One fetched years ago, by a reIDM that kept no note of which it was.
        std::fs::write(&deno, script("1.0")).unwrap();
        publish("v2.0", &script("2.0"), true);
        media::update_deno(&http, &data, &repo).await.unwrap();
        assert_eq!((there(), std::fs::read_to_string(dir.join("deno.version")).unwrap()), (script("2.0"), "v2.0".into()));
        // Looked at just now: not again.
        publish("v3.0", &script("3.0"), true);
        media::update_deno(&http, &data, &repo).await.unwrap();
        assert_eq!(there(), script("2.0"));
        // One that isn't what was published, then one that doesn't run here: the old one stays.
        for (t, body, good, why) in [("v4.0", script("4.0"), false, "checksum"), ("v5.0", "#!/bin/sh\nexit 1\n".to_string(), true, "doesn't run here")] {
            publish(t, &body, good);
            due_now(&dir.join("deno.version"));
            clear_failure(&deno);
            let e = media::update_deno(&http, &data, &repo).await.unwrap_err();
            assert!(format!("{e:#}").contains(why), "{e:#}");
            assert_eq!(there(), script("2.0"), "{t}");
            assert!(failed_recently(&deno, Duration::from_secs(60)).is_some(), "said in Options");
        }
        publish("v6.0", &script("6.0"), true);
        clear_failure(&deno);
        media::update_deno(&http, &data, &repo).await.unwrap();
        assert_eq!(there(), script("6.0"));

        // ffmpeg's builds have no numbers: the checksum says whether there is another.
        let asset = if std::env::consts::ARCH == "aarch64" { "ffmpeg-master-latest-winarm64-gpl-shared.zip" } else { "ffmpeg-master-latest-win64-gpl-shared.zip" };
        let ffmpeg = |body: &str| {
            let zip = zip_of("ffmpeg-x/bin/ffmpeg.exe", body.as_bytes());
            let mut f = files.lock().unwrap();
            f.insert("download/latest/checksums.sha256".into(), format!("{}  {asset}\n", sum(&zip)).into_bytes());
            f.insert(format!("download/latest/{asset}"), zip);
        };
        let at = dir.join("ffmpeg/ffmpeg.exe");
        for (body, ok) in [("#!/bin/sh\necho one\n", true), ("#!/bin/sh\nexit 3\n", false), ("#!/bin/sh\necho two\n", true)] {
            ffmpeg(body);
            due_now(&dir.join("ffmpeg.version"));
            clear_failure(&dir.join("ffmpeg"));
            let r = media::update_ffmpeg(&http, &data, &repo).await;
            assert_eq!(r.is_ok(), ok, "{r:?}");
            assert_eq!(std::fs::read_to_string(&at).unwrap(), if ok { body } else { "#!/bin/sh\necho one\n" });
            assert!(!dir.join("ffmpeg.old").exists() && !dir.join("ffmpeg.partial").exists());
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn yt_dlps_nightly_builds_are_a_choice_and_so_is_the_way_back() {
        let data = std::env::temp_dir().join(format!("reidm-nightly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(tools_dir(&data)).unwrap();
        let (tag, files) = (std::sync::Arc::new(Mutex::new(String::new())), std::sync::Arc::new(Mutex::new(HashMap::new())));
        let base = releases(tag.clone(), files.clone());
        let http = reqwest::Client::new();
        let asset = if std::env::consts::ARCH == "aarch64" { "yt-dlp_linux_aarch64" } else { "yt-dlp_linux" };
        let script = |t: &str| format!("#!/bin/sh\necho {t}\n");
        let publish = |repo: &str, t: &str, good: bool| {
            let body = script(t).into_bytes();
            let mut f = files.lock().unwrap();
            f.insert(format!("{repo}/download/{t}/SHA2-256SUMS"), format!("{}  {asset}\n", if good { sum(&body) } else { "0".repeat(64) }).into_bytes());
            f.insert(format!("{repo}/download/{t}/{asset}"), body);
            *tag.lock().unwrap() = t.into();
        };
        let get = |repo: &str, nightly: bool| {
            let (http, data, repo) = (http.clone(), data.clone(), format!("{base}/{repo}"));
            async move {
                let exe = media::ytdlp_from(&http, &data, &repo, nightly).await.unwrap();
                std::fs::read_to_string(exe).unwrap()
            }
        };
        publish("stable", "2026.12.12", true);
        assert_eq!(get("stable", false).await, script("2026.12.12"));
        // Looked at a moment ago, but it is the other kind that is wanted now.
        publish("nightly", "2026.12.22.232701", true);
        assert_eq!(get("nightly", true).await, script("2026.12.22.232701"));
        publish("nightly", "2026.12.23.232701", true);
        assert_eq!(get("nightly", true).await, script("2026.12.22.232701"), "once a day, as the others");
        publish("stable", "2026.12.12", true);
        assert_eq!(get("stable", false).await, script("2026.12.12"), "and back, to an older one");
        // One that isn't what was published is not used, and the videos go on with the one there is.
        publish("nightly", "2026.12.24.1", false);
        assert_eq!(get("nightly", true).await, script("2026.12.12"));
        assert!(failed_recently(&tools_dir(&data).join("yt-dlp"), Duration::from_secs(60)).unwrap().contains("checksum"));
        let asked = Manager::open(&data, data.join("dl"), 2).unwrap();
        asked.update_settings(crate::SettingsPatch { ytdlp_nightly: Some(true), ..Default::default() }).unwrap();
        assert!(failed_recently(&tools_dir(&data).join("yt-dlp"), Duration::from_secs(60)).is_none(), "chosen anew: tried anew");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn what_is_used_is_listed_with_its_version() {
        use std::os::unix::fs::PermissionsExt;
        let data = std::env::temp_dir().join(format!("reidm-tools-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let dir = tools_dir(&data);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("yt-dlp"), "#!/bin/sh\necho 2026.12.12\n").unwrap();
        std::fs::set_permissions(dir.join("yt-dlp"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("yt-dlp.version"), "2026.12.12").unwrap();
        let m = Manager::open(&data, data.join("dl"), 2).unwrap();
        let t = m.video_tools().await;
        let y = &t[0];
        assert_eq!((y.name.as_str(), y.own, y.version.as_deref(), y.path.as_deref()), ("yt-dlp", true, Some("2026.12.12"), Some(dir.join("yt-dlp").as_path())));
        assert!(y.checked.is_some() && y.error.is_none());
        assert_eq!(t.iter().filter(|t| t.own).count(), 1, "the rest are the computer's, or not there");
        let _ = std::fs::remove_dir_all(&data);
    }
}
