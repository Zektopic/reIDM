//! Prism's extension (protocol 1).
//!
//! Every message is a JSON object with an `id` and a `type`; every answer is `{"ok": true, …}` or
//! `{"ok": false, "error": {"code", "message"}}`, with the request's `id` (added by the caller of
//! [`answer`]). The extension holds a captured browser download until it hears back: 5 s when it
//! knows the app is up, 12 s when it might have to be started. `accepted: false`, or any error,
//! leaves the download with the browser.
//!
//! | Message | What reIDM does |
//! |---|---|
//! | `hello`, `status` | says it is there, with its file types; checks the extension in |
//! | `download` | takes the download (checked first when captured from the browser) |
//! | `batch` | offers the links in its window, to pick from |
//! | `probeVideo` | lists the video's qualities (yt-dlp) |
//! | `video` | downloads the chosen quality, or the chosen stream |
//! | `open` | brings its window up |

use super::*;
use crate::service::Service;
use std::time::{Duration, Instant};

/// The protocol version this speaks.
const PROTOCOL: u64 = 1;
/// How long a captured download may be checked: under the extension's own 5 s, so an answer
/// always arrives before it gives up and the browser carries on (two downloads of one file).
const CHECK_WITHIN: Duration = Duration::from_millis(4500);
/// The same when this request had to start reIDM, which the extension allows 12 s for: the start
/// and the check together.
const CHECK_WITHIN_STARTED: Duration = Duration::from_millis(11_500);
/// A video's qualities: the extension waits 60 s.
const PROBE_WITHIN: Duration = Duration::from_secs(55);

fn refusal(code: &str, message: impl Into<String>) -> Value {
    json!({ "ok": false, "error": { "code": code, "message": message.into() } })
}

/// Make sure reIDM runs: start it unless the message says not to (`noLaunch`, sent by the
/// extension's background checks). `Ok(true)` when this started it.
fn up(svc: &dyn Service, m: &Value) -> Result<bool, Value> {
    if svc.running() {
        return Ok(false);
    }
    if m["noLaunch"].as_bool() == Some(true) {
        return Err(refusal("app_not_running", "reIDM isn't running. Open reIDM, or download something to start it."));
    }
    svc.ensure().map_err(|e| refusal("app_unreachable", e))
}

/// The extension's version and the browser, for the window's *Browser:* line.
fn check_in(svc: &dyn Service, m: &Value) -> Result<Value, Value> {
    let version = format!("Prism {}", m["version"].as_str().unwrap_or("").chars().take(20).collect::<String>());
    svc.ping(version.trim(), m["userAgent"].as_str().unwrap_or("")).map_err(|e| refusal("app_unreachable", e))
}

fn app(ping: &Value) -> Value {
    json!({ "name": "reIDM", "version": ping["version"].as_str().unwrap_or(env!("CARGO_PKG_VERSION")) })
}

pub fn answer(svc: &dyn Service, m: &Value) -> Value {
    match m["type"].as_str().unwrap_or("") {
        "hello" => hello(svc, m),
        "status" => status(svc, m),
        "download" => download(svc, m),
        "batch" => batch(svc, m),
        "probeVideo" => probe(svc, m),
        "video" => video(svc, m),
        "open" => open(svc, m),
        t => refusal("unsupported", format!("reIDM doesn't answer {t:?} messages")),
    }
}

fn hello(svc: &dyn Service, m: &Value) -> Value {
    if let Err(r) = up(svc, m) {
        return r;
    }
    let ping = match check_in(svc, m) {
        Ok(p) => p,
        Err(r) => return r,
    };
    // Only what reIDM decides; everything left out keeps the extension's own defaults (its
    // MIME types, its list of video sites, Alt as the key that leaves a download alone).
    json!({
        "ok": true,
        "app": app(&ping),
        "protocol": PROTOCOL,
        "settings": {
            "captureEnabled": true,
            "extensions": STOCK_TYPES.split_whitespace().collect::<Vec<_>>(),
            "minSize": 0,
            "showVideoButton": true,
        },
    })
}

fn status(svc: &dyn Service, m: &Value) -> Value {
    // The popup asks this when it opens; it never starts reIDM.
    if !svc.running() {
        return refusal("app_not_running", "reIDM isn't running. Open reIDM, or download something to start it.");
    }
    match check_in(svc, m) {
        Ok(p) => json!({ "ok": true, "app": app(&p), "captureEnabled": true }),
        Err(r) => r,
    }
}

fn download(svc: &dyn Service, m: &Value) -> Value {
    let asked = Instant::now();
    let captured = m["source"].as_str() != Some("contextMenu");
    // The browser's own download stays with it: anything reIDM can't do, it says so plainly.
    let keep = |why: String| {
        if captured {
            json!({ "ok": true, "accepted": false, "message": why })
        } else {
            refusal("refused", why)
        }
    };
    let Some(url) = web_url(m["url"].as_str()).or_else(|| ftp_url(m["url"].as_str())).or_else(|| magnet(m["url"].as_str())) else {
        return keep("reIDM downloads http(s), ftp(s) and magnet links only".into());
    };
    if m["method"].as_str().is_some_and(|x| !x.eq_ignore_ascii_case("GET")) {
        return keep("a form's download can only be sent again by the browser".into());
    }
    let started = match up(svc, m) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let body = json!({
        "url": url,
        "filename": file_name(m["filename"].as_str()),
        "referer": web_url(m["referrer"].as_str()).or_else(|| web_url(m["pageUrl"].as_str())),
        "cookie": header_value(m["cookies"].as_str()),
        "user_agent": header_value(m["userAgent"].as_str()),
        // Checked against the server before the browser lets go of it, as reIDM's own
        // extension does; a link the user chose is taken as it is.
        "verify": captured,
        "refuse_html": captured,
        // A repeat of this message (the extension tries again after a lost answer) is answered
        // without adding the file twice.
        "request_id": request_id(m),
    });
    let within = if started { CHECK_WITHIN_STARTED } else { CHECK_WITHIN }.saturating_sub(asked.elapsed());
    if captured && within < Duration::from_secs(1) {
        // The extension has stopped waiting, or will before the server answers.
        return keep("reIDM took too long to start; the browser keeps this one".into());
    }
    let within = within.max(Duration::from_secs(1));
    let mut body = body;
    if captured {
        // The service gives up on its own check before this host stops waiting for it, so a
        // download is never both refused here and taken there.
        body["within_ms"] = json!(within.as_millis() as u64 - 500);
    }
    match svc.add(&body, within) {
        Ok(v) => json!({ "ok": true, "accepted": true, "downloadId": v["id"].to_string() }),
        Err(e) => keep(e),
    }
}

fn request_id(m: &Value) -> Option<String> {
    m["id"].as_str().filter(|i| !i.is_empty() && i.len() <= 100).map(|i| format!("prism-{i}"))
}

fn batch(svc: &dyn Service, m: &Value) -> Value {
    let mut seen = std::collections::HashSet::new();
    let items: Vec<Value> = m["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let url = web_url(i["url"].as_str()).or_else(|| magnet(i["url"].as_str()))?;
            seen.insert(url.clone()).then(|| {
                json!({
                    "url": url,
                    "filename": file_name(i["filename"].as_str()),
                    "referer": web_url(i["referrer"].as_str()).or_else(|| web_url(m["pageUrl"].as_str())),
                    "cookie": header_value(i["cookies"].as_str()),
                    "kind": i["kind"].as_str().filter(|k| ["link", "image", "video", "audio"].contains(k)),
                    "text": i["text"].as_str().map(|t| t.chars().take(200).collect::<String>()),
                })
            })
        })
        .take(MAX_OFFER)
        .collect();
    if let Err(r) = up(svc, m) {
        return r;
    }
    let page = web_url(m["pageUrl"].as_str());
    let title = m["title"].as_str().map(|t| t.chars().take(300).collect());
    match offer(svc, Caller::Prism, page, title, header_value(m["userAgent"].as_str()), items) {
        Ok(n) => json!({ "ok": true, "accepted": true, "count": n }),
        Err(e) => refusal("refused", e),
    }
}

fn probe(svc: &dyn Service, m: &Value) -> Value {
    let Some(page) = web_url(m["pageUrl"].as_str()) else {
        return refusal("invalid_url", "not a web page");
    };
    if let Err(r) = up(svc, m) {
        return r;
    }
    let info = match svc.api("/api/media/info", &json!({ "url": page }), PROBE_WITHIN) {
        Ok(i) => i,
        Err(e) => return refusal("probe_failed", e),
    };
    let mut formats = Vec::new();
    for h in info["heights"].as_array().into_iter().flatten() {
        let Some(height) = h["height"].as_u64().filter(|h| *h > 0) else { continue };
        let codecs: Vec<&str> = h["codecs"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).map(codec_name).collect();
        let size = h["size"].as_u64();
        let mut label = format!("{height}p");
        if !codecs.is_empty() {
            label.push_str(&format!(" · {}", codecs.join("/")));
        }
        if let Some(s) = size {
            label.push_str(&format!(" · {}", human(s)));
        }
        let mut f = json!({ "id": format!("h{height}"), "label": label, "kind": "video", "height": height });
        if let Some(s) = size {
            f["size"] = json!(s);
        }
        formats.push(f);
    }
    for (a, note) in [("mp3", "converted"), ("m4a", "as served"), ("opus", "as served"), ("flac", "converted")] {
        formats.push(json!({ "id": format!("audio:{a}"), "label": format!("Audio · {}", a.to_ascii_uppercase()), "kind": "audio", "ext": a, "note": note }));
    }
    json!({ "ok": true, "title": info["title"].as_str().unwrap_or(""), "formats": formats })
}

/// reIDM's codec names (`VideoCodec` as the service writes it), as people read them.
fn codec_name(c: &str) -> &str {
    match c {
        "H264" => "H.264",
        "Vp9" => "VP9",
        "Av1" => "AV1",
        other => other,
    }
}

fn human(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= 1024.0 * MB {
        format!("{:.1} GB", b / (1024.0 * MB))
    } else {
        format!("{:.0} MB", (b / MB).max(1.0))
    }
}

/// What one of the qualities [`probe`] listed means to reIDM; `best` is the extension's own
/// choice while the list is still coming.
fn chosen(id: &str) -> Option<Value> {
    if id == "best" {
        return Some(media(BEST, None));
    }
    if let Some(a) = id.strip_prefix("audio:") {
        return ["mp3", "m4a", "opus", "flac"].contains(&a).then(|| media("bestaudio/best", Some(a)));
    }
    let h: u64 = id.strip_prefix('h')?.parse().ok().filter(|h| (1..=10_000).contains(h))?;
    Some(media(&at_most(h), None))
}

fn video(svc: &dyn Service, m: &Value) -> Value {
    let page = web_url(m["pageUrl"].as_str());
    let cookie = header_value(m["cookies"].as_str());
    let ua = header_value(m["userAgent"].as_str());
    let body = if let Some(id) = m["formatId"].as_str().filter(|f| !f.is_empty()) {
        // A quality of the page's video: yt-dlp reads the page.
        let (Some(page), Some(media)) = (page.clone(), chosen(id)) else {
            return refusal("invalid_format", "that quality isn't one reIDM listed");
        };
        json!({ "url": page, "media": media, "cookie": cookie, "user_agent": ua, "request_id": request_id(m) })
    } else {
        // A stream the extension saw the page play.
        let Some(s) = m["streams"].as_array().and_then(|s| s.first()) else {
            return refusal("invalid_request", "no video was chosen");
        };
        let Some(url) = web_url(s["url"].as_str()) else {
            return refusal("invalid_url", "the stream's address isn't an http(s) one");
        };
        let referer = web_url(s["headers"]["Referer"].as_str()).or(page.clone());
        let stream = s["kind"].as_str() != Some("direct") || is_stream(&url, s["mime"].as_str());
        json!({
            "url": url,
            "referer": referer,
            "cookie": cookie,
            "user_agent": ua,
            // HLS and DASH: yt-dlp fetches the pieces and joins them into one file.
            "media": stream.then_some(true),
            "request_id": request_id(m),
        })
    };
    if let Err(r) = up(svc, m) {
        return r;
    }
    match svc.add(&body, Duration::from_secs(10)) {
        Ok(_) => json!({ "ok": true, "accepted": true }),
        Err(e) => refusal("refused", e),
    }
}

fn open(svc: &dyn Service, m: &Value) -> Value {
    if let Err(r) = up(svc, m) {
        return r;
    }
    match svc.show() {
        Ok(()) => json!({ "ok": true }),
        Err(e) => refusal("app_unreachable", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Fake;

    #[test]
    fn hello_checks_in_and_hands_over_reidms_file_types() {
        let svc = Fake::running();
        let r = answer(&svc, &json!({ "id": "a-1", "type": "hello", "noLaunch": true, "protocol": 1, "version": "1.3.3", "userAgent": "Mozilla/5.0 Chrome/141.0" }));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["app"]["name"], "reIDM");
        assert_eq!(r["protocol"], 1);
        assert!(r["settings"]["extensions"].as_array().unwrap().iter().any(|e| e == "ZIP"));
        assert_eq!(svc.calls("ping")[0]["v"], "Prism 1.3.3");
    }

    #[test]
    fn a_background_hello_never_starts_reidm() {
        let svc = Fake { can_start: true, ..Default::default() };
        let r = answer(&svc, &json!({ "id": "1", "type": "hello", "noLaunch": true }));
        assert_eq!(r["error"]["code"], "app_not_running");
        assert!(svc.calls("ensure").is_empty());
        // Without `noLaunch` (the user pressed *Sync from Prism*) it does.
        let r = answer(&svc, &json!({ "id": "2", "type": "hello" }));
        assert_eq!(r["ok"], true);
        assert_eq!(svc.calls("ensure").len(), 1);
    }

    #[test]
    fn a_captured_download_is_checked_and_its_cookies_go_with_it() {
        let svc = Fake::running();
        let r = answer(&svc, &json!({
            "id": "k4-13", "type": "download", "url": "https://host/dl?id=1", "finalUrl": "https://cdn/file.zip",
            "referrer": "https://host/page", "pageUrl": "https://host/page", "filename": "file.zip", "fileSize": 2097152,
            "mime": "application/zip", "method": "GET", "cookies": "session=abc", "userAgent": "UA/1", "source": "capture"
        }));
        assert_eq!(r, json!({ "ok": true, "accepted": true, "downloadId": "42" }));
        let add = &svc.calls("add")[0];
        assert_eq!(add["url"], "https://host/dl?id=1");
        assert_eq!(add["cookie"], "session=abc");
        assert_eq!(add["referer"], "https://host/page");
        assert_eq!(add["filename"], "file.zip");
        assert_eq!(add["verify"], true);
        assert_eq!(add["refuse_html"], true);
        assert_eq!(add["request_id"], "prism-k4-13");
        assert!(add["_timeout_ms"].as_u64().unwrap() < 5000, "answers before the extension gives up");
    }

    #[test]
    fn a_refusal_leaves_a_captured_download_with_the_browser() {
        let svc = Fake { refuse: Some("the address is a web page".into()), ..Fake::running() };
        let r = answer(&svc, &json!({ "id": "1", "type": "download", "url": "https://host/a.zip", "source": "capture" }));
        assert_eq!(r["ok"], true);
        assert_eq!(r["accepted"], false);
        assert_eq!(r["message"], "the address is a web page");
        // The same refusal for a link the user chose is an error the extension shows.
        let r = answer(&svc, &json!({ "id": "2", "type": "download", "url": "https://host/a.zip", "source": "contextMenu" }));
        assert_eq!(r["error"]["code"], "refused");
    }

    #[test]
    fn form_posts_and_other_schemes_stay_with_the_browser() {
        let svc = Fake::running();
        for m in [
            json!({ "id": "1", "type": "download", "url": "https://host/a.zip", "method": "POST" }),
            json!({ "id": "2", "type": "download", "url": "blob:https://host/123" }),
            json!({ "id": "3", "type": "download", "url": "gopher://host/a.zip" }),
        ] {
            let r = answer(&svc, &m);
            assert_eq!(r["accepted"], false, "{m} → {r}");
        }
        assert!(svc.calls("add").is_empty());
    }

    #[test]
    fn a_download_starts_reidm_when_it_isnt_running() {
        let svc = Fake { can_start: true, ..Default::default() };
        let r = answer(&svc, &json!({ "id": "1", "type": "download", "url": "https://host/a.zip" }));
        assert_eq!(r["accepted"], true);
        assert_eq!(svc.calls("ensure").len(), 1);
        assert!(svc.calls("add")[0]["_timeout_ms"].as_u64().unwrap() > 5000, "the extension waits longer for an app it had to start");
    }

    #[test]
    fn the_time_reidm_takes_to_start_is_not_spent_twice() {
        let svc = Fake { can_start: true, start_takes: Duration::from_millis(2200), ..Default::default() };
        answer(&svc, &json!({ "id": "1", "type": "download", "url": "https://host/a.zip" }));
        let add = &svc.calls("add")[0];
        let (check, wait) = (add["within_ms"].as_u64().unwrap(), add["_timeout_ms"].as_u64().unwrap());
        assert!(check < wait && 2200 + wait < 12_000, "answered before the extension gives up after 12 s: {add}");
    }

    #[test]
    fn a_batch_is_offered_in_the_window_not_started() {
        let svc = Fake::running();
        let r = answer(&svc, &json!({
            "id": "1", "type": "batch", "pageUrl": "https://host/page", "title": "Page", "kind": "links",
            "items": [
                { "url": "https://host/a.zip", "kind": "link", "text": "A" },
                { "url": "https://host/a.zip", "kind": "link" },
                { "url": "javascript:void(0)", "kind": "link" },
                { "url": "https://host/b.jpg", "kind": "image", "cookies": "s=1" }
            ]
        }));
        assert_eq!(r, json!({ "ok": true, "accepted": true, "count": 2 }));
        let o = &svc.calls("/api/offers")[0];
        assert_eq!(o["source"], "Prism");
        assert_eq!(o["items"].as_array().unwrap().len(), 2);
        assert_eq!(o["items"][1]["cookie"], "s=1");
        assert_eq!(o["items"][0]["referer"], "https://host/page");
        assert!(svc.calls("add").is_empty(), "nothing is downloaded until the user picks");
        assert_eq!(svc.calls("show").len(), 1);
    }

    #[test]
    fn a_videos_qualities_come_from_ytdlp_and_one_is_downloaded() {
        let info = json!({ "title": "A video", "heights": [
            { "height": 1080, "codecs": ["H264", "Vp9"], "size": 150_000_000u64 },
            { "height": 720, "codecs": ["H264"], "size": null }
        ]});
        let svc = Fake { info: Some(info), ..Fake::running() };
        let r = answer(&svc, &json!({ "id": "1", "type": "probeVideo", "pageUrl": "https://www.youtube.com/watch?v=dQw4w9WgXcQ" }));
        assert_eq!(r["title"], "A video");
        let f = r["formats"].as_array().unwrap();
        assert_eq!(f[0]["id"], "h1080");
        assert_eq!(f[0]["label"], "1080p · H.264/VP9 · 143 MB");
        assert_eq!(f[1]["label"], "720p · H.264");
        assert!(f.iter().any(|x| x["id"] == "audio:mp3" && x["kind"] == "audio"));

        let r = answer(&svc, &json!({ "id": "2", "type": "video", "pageUrl": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "formatId": "h720", "cookies": "SID=1", "streams": [] }));
        assert_eq!(r["accepted"], true, "{r}");
        let add = &svc.calls("add")[0];
        assert_eq!(add["url"], "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(add["media"]["format"], at_most(720));
        assert_eq!(add["cookie"], "SID=1");

        answer(&svc, &json!({ "id": "3", "type": "video", "pageUrl": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "formatId": "audio:mp3" }));
        assert_eq!(svc.calls("add")[1]["media"]["audio"], "mp3");
        // A selector the extension made up is not passed on.
        let r = answer(&svc, &json!({ "id": "4", "type": "video", "pageUrl": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "formatId": "137+140; rm -rf" }));
        assert_eq!(r["error"]["code"], "invalid_format");
    }

    #[test]
    fn a_sniffed_stream_goes_to_ytdlp_and_a_plain_file_to_the_engine() {
        let svc = Fake::running();
        answer(&svc, &json!({ "id": "1", "type": "video", "pageUrl": "https://site/page", "streams": [
            { "url": "https://cdn/master.m3u8", "kind": "hls", "headers": { "Referer": "https://site/player" } }
        ]}));
        answer(&svc, &json!({ "id": "2", "type": "video", "pageUrl": "https://site/page", "streams": [
            { "url": "https://cdn/clip.mp4", "kind": "direct", "mime": "video/mp4" }
        ]}));
        let adds = svc.calls("add");
        assert_eq!(adds[0]["media"], true, "in the quality set in Options");
        assert_eq!(adds[0]["referer"], "https://site/player");
        assert!(adds[1]["media"].is_null());
        assert_eq!(adds[1]["referer"], "https://site/page");
    }

    #[test]
    fn open_brings_the_window_up() {
        let svc = Fake::running();
        assert_eq!(answer(&svc, &json!({ "id": "1", "type": "open", "page": "main" })), json!({ "ok": true }));
        assert_eq!(svc.calls("show").len(), 1);
        assert_eq!(answer(&svc, &json!({ "id": "1", "type": "nonsense" }))["error"]["code"], "unsupported");
    }
}
