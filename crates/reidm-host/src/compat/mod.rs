//! Other download managers' browser extensions, served by reIDM.
//!
//! Prism, Mister Download Manager and Awesome Downloader each ship a browser extension that
//! hands downloads to its own app through a native-messaging host. reIDM registers this program
//! under those hosts' names (only where the app itself isn't installed: see `reidm::install`),
//! and here each extension's messages are translated into requests to the reIDM service. The
//! extensions are unchanged: a user who moves to reIDM keeps the extension they have.
//!
//! The protocols are the extensions' public interfaces, implemented here from their
//! documentation and the messages they send; no code of those projects is part of reIDM.
//!
//! Which protocol a message speaks is decided by who the browser says is calling: Chromium
//! passes the extension's origin as the first argument, Firefox the manifest's path and then
//! the add-on's ID.

pub mod awesome;
pub mod mister;
pub mod prism;

use serde_json::{json, Value};

/// reIDM's own extension, and the protocol it speaks to this host.
pub const REIDM_EXTENSION_ID: &str = "pgeonmdaagbiccimgojpafdjcipcfnlc";
pub const REIDM_FIREFOX_ID: &str = "reidm@zektopic.in";

/// Prism's extension: its Chrome Web Store ID (the unpacked build has the same, from the key in
/// its manifest) and its Firefox add-on ID.
pub const PRISM_IDS: [&str; 1] = ["mmcdeiglkbfbicdjboocmhehodogilfl"];
pub const PRISM_FIREFOX_ID: &str = "prism@prismdl.site";
/// Mister Download Manager's extension: unpacked (the key in its manifest) and its Chrome Web
/// Store ID, and its Firefox add-on ID.
pub const MISTER_IDS: [&str; 2] = ["oogbclbbninliongijffeeggalppliok", "ejoleppdfgjdndddcjoehopknmlglojp"];
pub const MISTER_FIREFOX_ID: &str = "integration@misterdownloadmanager.com";
/// Awesome Downloader's extension in the Chrome Web Store. Its unpacked build has no key, so
/// its ID depends on where it was loaded from; reIDM finds those in the browsers' profiles.
pub const AWESOME_STORE_ID: &str = "dnolinbkicmedadaigcedkmndcpahmml";
pub const AWESOME_FIREFOX_ID: &str = "awesome-downloader@morluto.local";

/// Who started this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Reidm,
    Prism,
    Mister,
    Awesome,
}

impl Caller {
    /// The product's name, for the window's *Browser:* line and for messages.
    pub fn product(self) -> &'static str {
        match self {
            Caller::Reidm => "reIDM",
            Caller::Prism => "Prism",
            Caller::Mister => "Mister Download Manager",
            Caller::Awesome => "Awesome Downloader",
        }
    }

    /// Answer one message from this caller's extension.
    pub fn answer(self, svc: &dyn crate::service::Service, m: &Value) -> Value {
        match self {
            Caller::Prism => prism::answer(svc, m),
            Caller::Mister => mister::answer(svc, m),
            Caller::Awesome => awesome::answer(svc, m),
            Caller::Reidm => json!({ "ok": false, "error": "reIDM's own extension is answered by the launcher" }),
        }
    }
}

/// A Chromium extension ID: 32 letters from a to p.
pub fn chromium_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Who the browser says started this host, from its arguments. `None` for anyone else, such as
/// a person running the host by hand.
///
/// Any other Chromium extension the browser admits is Awesome Downloader's unpacked build: the
/// manifests reIDM writes admit other IDs only under that host's name, and for it only the IDs
/// found to be that extension.
pub fn caller(args: &[String]) -> Option<Caller> {
    let first = args.first().map(String::as_str).unwrap_or_default();
    if let Some(id) = first.strip_prefix("chrome-extension://").map(|r| r.trim_end_matches('/')) {
        return match id {
            REIDM_EXTENSION_ID => Some(Caller::Reidm),
            id if PRISM_IDS.contains(&id) => Some(Caller::Prism),
            id if MISTER_IDS.contains(&id) => Some(Caller::Mister),
            AWESOME_STORE_ID => Some(Caller::Awesome),
            id if chromium_id(id) => Some(Caller::Awesome),
            _ => None,
        };
    }
    match args.get(1).map(String::as_str)? {
        REIDM_FIREFOX_ID => Some(Caller::Reidm),
        PRISM_FIREFOX_ID => Some(Caller::Prism),
        MISTER_FIREFOX_ID => Some(Caller::Mister),
        AWESOME_FIREFOX_ID => Some(Caller::Awesome),
        _ => None,
    }
}

/// reIDM's stock list of file types to take, as its own extension has it
/// (`extension/defaults.js`; a test keeps the two equal). Sent to the other extensions as theirs.
pub const STOCK_TYPES: &str = "3GP 7Z AAC ACE AIF APK ARJ ASF AVI BIN BZ2 DEB DMG EXE FLAC GZ GZIP IMG ISO LZH M4A M4V MKV MOV MP3 MP4 \
MPA MPE MPEG MPG MSI MSU OGG OGV PDF PKG PLJ PPS PPT QT RA RAR RM RMVB RPM SEA SIT SITX TAR TGZ TIF TIFF \
WAV WEBM WMA WMV XZ Z ZIP ZST";

/// `s` when it is an http(s) address fit to hand on: no spaces or control characters, no user
/// name or password in it, at most 16 KB.
pub fn web_url(s: Option<&str>) -> Option<String> {
    let s = s?.trim();
    if s.len() > 16 * 1024 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    (matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none() && u.host_str().is_some()).then(|| u.to_string())
}

/// An ftp(s) address, which reIDM downloads too: no spaces or control characters.
pub fn ftp_url(s: Option<&str>) -> Option<String> {
    let s = s?.trim();
    let u = url::Url::parse(s).ok()?;
    (matches!(u.scheme(), "ftp" | "ftps") && u.host_str().is_some() && s.len() <= 16 * 1024 && !s.chars().any(|c| c.is_whitespace() || c.is_control())).then(|| u.to_string())
}

/// A magnet link, as typed (reIDM's service reads it).
pub fn magnet(s: Option<&str>) -> Option<String> {
    let s = s?.trim();
    (s.len() <= 16 * 1024 && s.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("magnet:?")) && !s.chars().any(char::is_control)).then(|| s.to_string())
}

/// A header value fit to send: one line, at most 16 KB.
pub fn header_value(s: Option<&str>) -> Option<String> {
    let s = s?.trim();
    (!s.is_empty() && s.len() <= 16 * 1024 && !s.chars().any(|c| c.is_control() && c != '\t')).then(|| s.to_string())
}

/// A file name the browser suggested: its last part only, never a path.
pub fn file_name(s: Option<&str>) -> Option<String> {
    let name = s?.rsplit(['/', '\\']).next()?.trim();
    (!name.is_empty() && name != "." && name != ".." && name.len() <= 255 && !name.chars().any(char::is_control)).then(|| name.to_string())
}

/// The host name of `url`, lower-case.
pub fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(|h| h.trim_start_matches("www.").to_ascii_lowercase())
}

/// Does `host` fall under `site` (the site itself or one of its subdomains)? `*.site` counts as
/// `site`.
pub fn under(host: &str, site: &str) -> bool {
    let site = site.trim().trim_start_matches("*.").trim_start_matches("www.").to_ascii_lowercase();
    !site.is_empty() && (host == site || host.ends_with(&format!(".{site}")))
}

/// The video ID of a YouTube watch, short or embed page.
pub fn youtube_id(page: &str) -> Option<String> {
    let u = url::Url::parse(page).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    let id = if host == "youtu.be" {
        u.path().trim_start_matches('/').split('/').next().map(str::to_string)
    } else if host == "youtube.com" || host.ends_with(".youtube.com") || host == "youtube-nocookie.com" || host.ends_with(".youtube-nocookie.com") {
        match u.path() {
            "/watch" => u.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.into_owned()),
            p => ["/shorts/", "/embed/", "/live/", "/v/"].iter().find_map(|pre| p.strip_prefix(pre)).and_then(|r| r.split('/').next()).map(str::to_string),
        }
    } else {
        None
    }?;
    (id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then_some(id)
}

/// How a chosen quality goes to reIDM's video downloads (yt-dlp): a format selector and, for
/// sound only, the format to convert it to.
pub fn media(format: &str, audio: Option<&str>) -> Value {
    match audio {
        Some(a) => json!({ "format": format, "audio": a }),
        None => json!({ "format": format }),
    }
}

/// The best picture and sound there is, joined.
pub const BEST: &str = "bestvideo*+bestaudio/best";

/// The best at most `height` tall, then the best there is: the same selector the window builds
/// for a height with no preferred codec.
pub fn at_most(height: u64) -> String {
    format!("bestvideo[height<={height}]+bestaudio/best[height<={height}]/best")
}

/// Is this address an HLS or DASH manifest, which reIDM hands to yt-dlp to fetch and join?
pub fn is_stream(url: &str, mime: Option<&str>) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".mpd") || mime.is_some_and(|m| {
        let m = m.to_ascii_lowercase();
        m.contains("mpegurl") || m.contains("dash+xml")
    })
}

/// The links of a "download all links" request, offered to the user in reIDM's window to pick
/// from: never started on their own, because a page's links are mostly pages, not files.
/// `items` are `{url, filename?, referer?, cookie?, kind?}`.
pub fn offer(svc: &dyn crate::service::Service, source: Caller, page: Option<String>, title: Option<String>, user_agent: Option<String>, items: Vec<Value>) -> Result<usize, String> {
    if items.is_empty() {
        return Err("none of those links is something reIDM can download".into());
    }
    let n = items.len();
    let body = json!({
        "source": source.product(),
        "page": page,
        "title": title,
        "user_agent": user_agent,
        "items": items,
    });
    svc.api("/api/offers", &body, std::time::Duration::from_secs(10))?;
    // The list waits in the window; bring it up (or start it) so the user sees it.
    if let Err(e) = svc.show() {
        eprintln!("reidm-host: the links wait in reIDM, but its window did not open: {e}");
    }
    Ok(n)
}

/// The most links one offer carries; the service refuses more.
pub const MAX_OFFER: usize = 5000;

/// Change what reIDM keeps for these extensions (`other-extensions.json`): written whole or not at
/// all, so a half-written file never loses everything. A browser may run several hosts and each
/// answers several messages at once, so they take turns through a lock file; otherwise one would
/// write back what it read before another's change.
pub fn change_state(file: &std::path::Path, change: impl FnOnce(&mut Value)) -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(text)?;
    }
    let turn = std::fs::File::create(file.with_extension("json.lock")).map_err(text)?;
    // Where files can't be locked (some network folders) the change is still worth keeping.
    let _ = turn.lock();
    let mut v: Value = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    change(&mut v);
    let tmp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?).map_err(text)?;
    std::fs::rename(&tmp, file).map_err(text)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// A stand-in for the service: answers from a script and records every request.
    #[derive(Default)]
    pub struct Fake {
        pub up: Mutex<bool>,
        pub can_start: bool,
        pub calls: Mutex<Vec<(String, Value)>>,
        /// How long starting the service takes.
        pub start_takes: Duration,
        /// What `add` answers: the service's refusal, if any.
        pub refuse: Option<String>,
        /// What `/api/media/info` answers.
        pub info: Option<Value>,
        /// What a look-up's state answers.
        pub lookup: Option<Value>,
    }

    impl Fake {
        pub fn running() -> Fake {
            Fake { up: Mutex::new(true), can_start: true, ..Default::default() }
        }
        pub fn calls(&self, what: &str) -> Vec<Value> {
            self.calls.lock().unwrap().iter().filter(|(w, _)| w == what).map(|(_, v)| v.clone()).collect()
        }
        fn note(&self, what: &str, v: Value) {
            self.calls.lock().unwrap().push((what.to_string(), v));
        }
    }

    impl crate::service::Service for Fake {
        fn running(&self) -> bool {
            *self.up.lock().unwrap()
        }
        fn ensure(&self) -> Result<bool, String> {
            let mut up = self.up.lock().unwrap();
            if *up {
                return Ok(false);
            }
            if !self.can_start {
                return Err("reIDM was started but did not answer".into());
            }
            std::thread::sleep(self.start_takes);
            *up = true;
            self.calls.lock().unwrap().push(("ensure".into(), Value::Null));
            Ok(true)
        }
        fn ping(&self, version: &str, ua: &str) -> Result<Value, String> {
            self.note("ping", json!({ "v": version, "ua": ua }));
            Ok(json!({ "app": "reIDM", "version": "9.9.9" }))
        }
        fn add(&self, body: &Value, timeout: Duration) -> Result<Value, String> {
            let mut b = body.clone();
            b["_timeout_ms"] = json!(timeout.as_millis() as u64);
            self.note("add", b);
            match &self.refuse {
                Some(e) => Err(e.clone()),
                None => Ok(json!({ "ok": true, "id": 42, "outcome": "added" })),
            }
        }
        fn api(&self, path: &str, body: &Value, _t: Duration) -> Result<Value, String> {
            self.note(path, body.clone());
            match path {
                "/api/media/info" => self.info.clone().ok_or_else(|| "yt-dlp: no video here".to_string()),
                "/api/media/lookup" => Ok(json!({ "state": "pending", "token": "ab12" })),
                p if p.starts_with("/api/media/lookup/") && p.ends_with("/pick") => Ok(json!({ "ok": true, "id": 9 })),
                p if p.starts_with("/api/media/lookup/") => Ok(self.lookup.clone().unwrap_or(json!({ "state": "gone" }))),
                _ => Ok(json!({ "ok": true, "id": 1 })),
            }
        }
        fn show(&self) -> Result<(), String> {
            self.note("show", Value::Null);
            Ok(())
        }
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn callers_are_told_apart_by_extension() {
        assert_eq!(caller(&args(&["chrome-extension://pgeonmdaagbiccimgojpafdjcipcfnlc/"])), Some(Caller::Reidm));
        assert_eq!(caller(&args(&["chrome-extension://mmcdeiglkbfbicdjboocmhehodogilfl/"])), Some(Caller::Prism));
        assert_eq!(caller(&args(&["chrome-extension://ejoleppdfgjdndddcjoehopknmlglojp/"])), Some(Caller::Mister));
        assert_eq!(caller(&args(&["chrome-extension://oogbclbbninliongijffeeggalppliok/"])), Some(Caller::Mister));
        // Awesome Downloader's unpacked build: any ID the browser admitted.
        assert_eq!(caller(&args(&["chrome-extension://abcdefghijklmnopabcdefghijklmnop/"])), Some(Caller::Awesome));
        assert_eq!(caller(&args(&["/x/dev.prism.host.json", "prism@prismdl.site"])), Some(Caller::Prism));
        assert_eq!(caller(&args(&["/x/m.json", "integration@misterdownloadmanager.com"])), Some(Caller::Mister));
        assert_eq!(caller(&args(&["/x/a.json", "awesome-downloader@morluto.local"])), Some(Caller::Awesome));
        assert_eq!(caller(&args(&["/x/r.json", "reidm@zektopic.in"])), Some(Caller::Reidm));
        // Not an extension at all, or a Firefox add-on nobody registered.
        assert_eq!(caller(&args(&["chrome-extension://not-an-id/"])), None);
        assert_eq!(caller(&args(&["/x/a.json", "someone@else"])), None);
        assert_eq!(caller(&args(&[])), None);
    }

    #[test]
    fn the_stock_file_types_are_the_extensions() {
        // A Windows checkout may have CRLF line ends.
        let defaults = include_str!("../../../../extension/defaults.js").replace("\r\n", "\n");
        let start = defaults.find("fileTypes:").unwrap();
        let rest = &defaults[start..defaults[start..].find(",\n  //").map(|e| start + e).unwrap()];
        let listed: String = rest.split('\'').skip(1).step_by(2).collect();
        assert_eq!(listed.split_whitespace().collect::<Vec<_>>(), STOCK_TYPES.split_whitespace().collect::<Vec<_>>());
    }

    #[test]
    fn addresses_are_checked_before_they_are_handed_on() {
        assert_eq!(web_url(Some(" https://example.com/a.zip ")).as_deref(), Some("https://example.com/a.zip"));
        assert_eq!(web_url(Some("ftp://example.com/a.zip")), None);
        assert_eq!(web_url(Some("https://user:pw@example.com/a.zip")), None);
        assert_eq!(web_url(Some("javascript:alert(1)")), None);
        assert_eq!(web_url(Some("https://example.com/a b")), None);
        assert_eq!(magnet(Some("magnet:?xt=urn:btih:abc")).as_deref(), Some("magnet:?xt=urn:btih:abc"));
        assert_eq!(magnet(Some("https://x")), None);
        assert_eq!(file_name(Some("C:\\Users\\a\\Downloads\\file.zip")).as_deref(), Some("file.zip"));
        assert_eq!(file_name(Some("../")), None);
        assert_eq!(header_value(Some("a=b\r\nX-Evil: 1")), None);
    }

    #[test]
    fn youtube_pages_give_their_video() {
        assert_eq!(youtube_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(youtube_id("https://m.youtube.com/shorts/dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(youtube_id("https://youtu.be/dQw4w9WgXcQ?si=x").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(youtube_id("https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(youtube_id("https://www.youtube.com/watch?v=short"), None);
        assert_eq!(youtube_id("https://example.com/watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn sites_cover_their_subdomains() {
        assert!(under("dl.example.com", "example.com"));
        assert!(under("example.com", "*.example.com"));
        assert!(!under("badexample.com", "example.com"));
        assert!(!under("example.com", ""));
    }

    #[test]
    fn manifests_are_streams() {
        assert!(is_stream("https://cdn/x/master.m3u8?sig=1", None));
        assert!(is_stream("https://cdn/x/manifest.mpd", None));
        assert!(is_stream("https://cdn/x/play", Some("application/vnd.apple.mpegurl")));
        assert!(!is_stream("https://cdn/x/video.mp4", Some("video/mp4")));
    }
}
