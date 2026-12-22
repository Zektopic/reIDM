//! Awesome Downloader's extension.
//!
//! It sends only what the user asked for — a link from the right-click menu, or a quality from
//! its menu over a video — as `{"action": "download", "url", …}`, and expects `{"ok": true, "id"}`
//! or `{"ok": false, "error"}`, whose text it shows.
//!
//! From its 0.2 (December 2026) it also asks a website's own downloads where they go — the app,
//! the browser, or ask each time — and keeps that choice in the app: `getPreferences` and
//! `setPreferences`, answered `{"ok": true, "browserDownloads"}`. reIDM keeps it for it, beside
//! the other extensions' state; neither message starts reIDM, as neither starts Awesome's app.
//!
//! Its YouTube qualities arrive as the player's own stream addresses (`googlevideo.com`, or a
//! SABR session) chosen by format number (itag). Those addresses expire and SABR is the player's
//! private protocol, so reIDM downloads the same format numbers of the same video through
//! yt-dlp instead, which reads the video's page afresh.

use super::*;
use crate::service::Service;
use std::time::Duration;

fn failed(error: impl Into<String>) -> Value {
    json!({ "ok": false, "error": error.into() })
}

pub fn answer(svc: &dyn Service, m: &Value) -> Value {
    match m["action"].as_str() {
        Some("download") => download(svc, m),
        Some("getPreferences") => json!({ "ok": true, "browserDownloads": browser_downloads(&prefs_file()) }),
        Some("setPreferences") => match m["browserDownloads"].as_str().filter(|v| BROWSER_DOWNLOADS.contains(v)) {
            Some(mode) => match set_browser_downloads(&prefs_file(), mode) {
                Ok(()) => json!({ "ok": true, "browserDownloads": mode }),
                Err(e) => failed(format!("reIDM could not keep the choice: {e}")),
            },
            None => failed("Invalid browser download preference."),
        },
        Some("formats") => failed("reIDM lists a video's qualities in its own window: use Add URL there, or the menu over the video"),
        _ => failed("Unsupported native action."),
    }
}

/// Where a website's own downloads go, as its extension says it: ask each time, the browser, or
/// the app (here, reIDM).
const BROWSER_DOWNLOADS: [&str; 3] = ["ask", "browser", "app"];

fn prefs_file() -> std::path::PathBuf {
    crate::service::data_dir().join("other-extensions.json")
}

/// The choice kept; "ask", as Awesome's app starts, when there is none.
fn browser_downloads(file: &std::path::Path) -> String {
    let v: Value = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v["awesome"]["browserDownloads"].as_str().filter(|m| BROWSER_DOWNLOADS.contains(m)).unwrap_or("ask").to_string()
}

/// Keep the choice, beside what the other extensions keep in the same file.
fn set_browser_downloads(file: &std::path::Path, mode: &str) -> Result<(), String> {
    let mut v: Value = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
    if !v.is_object() {
        v = json!({});
    }
    if !v["awesome"].is_object() {
        v["awesome"] = json!({});
    }
    v["awesome"]["browserDownloads"] = mode.into();
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // Whole or not at all, so the other extensions' sites are never lost to a half-written file.
    let tmp = file.with_extension("json.awesome.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

/// A YouTube format number (itag) in `url`'s query.
fn itag(url: &str) -> Option<u64> {
    let u = url::Url::parse(url).ok()?;
    u.query_pairs().find(|(k, _)| k == "itag").and_then(|(_, v)| v.parse().ok()).filter(|n| (1..100_000).contains(n))
}

fn is_googlevideo(url: &str) -> bool {
    url::Url::parse(url).ok().is_some_and(|u| {
        u.host_str().is_some_and(|h| h == "googlevideo.com" || h.ends_with(".googlevideo.com")) && u.path() == "/videoplayback"
    })
}

/// A format number from the extension: a positive integer.
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).filter(|n| (1..100_000).contains(n))
}

/// What to ask yt-dlp for, for YouTube video `id`: these format numbers, and sound only as MP3
/// when the user picked MP3.
fn youtube(id: &str, video: Option<u64>, audio: Option<u64>, mp3: bool) -> Option<(String, Value)> {
    let page = format!("https://www.youtube.com/watch?v={id}");
    let format = match (video, audio, mp3) {
        (_, Some(a), true) => format!("{a}/bestaudio/best"),
        (_, None, true) => "bestaudio/best".to_string(),
        // Picture and sound: those numbers, else the best at that size should YouTube no
        // longer offer exactly that pair.
        (Some(v), Some(a), false) => format!("{v}+{a}/{v}+bestaudio/bestvideo+bestaudio/best"),
        // Without a sound stream of its own the format carries its sound (YouTube's muxed ones).
        (Some(v), None, false) => format!("{v}/best"),
        (None, Some(a), false) => format!("{a}/bestaudio"),
        (None, None, false) => return None,
    };
    Some((page, media(&format, mp3.then_some("mp3"))))
}

fn download(svc: &dyn Service, m: &Value) -> Value {
    let Some(url) = web_url(m["url"].as_str()) else {
        return failed("Only HTTP(S) URLs without embedded credentials are supported.");
    };
    let headers = &m["requestHeaders"];
    let referer = web_url(m["referer"].as_str()).or_else(|| web_url(headers["referer"].as_str()));
    let ua = header_value(headers["user-agent"].as_str());
    let mp3 = m["outputFormat"].as_str() == Some("mp3");
    let audio_url = m["audioUrl"].as_str().and_then(|a| web_url(Some(a)));

    let body = if let Some(sabr) = m["sabr"].as_object() {
        // A quality of a YouTube video, from the player's own session.
        let id = sabr.get("videoId").and_then(|v| v.as_str()).map(|v| format!("https://www.youtube.com/watch?v={v}")).and_then(|p| youtube_id(&p));
        let (video, audio) = (sabr.get("videoItag").and_then(number), sabr.get("audioItag").and_then(number));
        match id.and_then(|id| youtube(&id, video, audio, mp3)) {
            Some((page, media)) => json!({ "url": page, "media": media, "user_agent": ua }),
            None => return failed("The captured YouTube session is incomplete. Reopen the menu and try again."),
        }
    } else if let Some(f) = m["youtubeFormat"].as_str() {
        // A format picked from the video's list by number: `137+140`, or `audio:140`.
        let Some(id) = youtube_id(&url) else { return failed("A YouTube watch URL is required.") };
        let (audio_only, nums) = match f.strip_prefix("audio:") {
            Some(n) => (true, n),
            None => (false, f),
        };
        let mut parts = nums.split('+').map(|n| n.parse::<u64>().ok().filter(|n| (1..100_000).contains(n)));
        let (first, second) = (parts.next().flatten(), parts.next().flatten());
        if first.is_none() || parts.next().is_some() || (nums.contains('+') && second.is_none()) {
            return failed("Invalid YouTube format.");
        }
        let picked = if audio_only { youtube(&id, None, first, mp3) } else { youtube(&id, first, second, mp3) };
        match picked {
            Some((page, media)) => json!({ "url": page, "media": media, "cookie": header_value(headers["cookie"].as_str()), "user_agent": ua }),
            None => return failed("Invalid YouTube format."),
        }
    } else if is_googlevideo(&url) {
        // One of the player's own streams: the same format numbers of the video whose page it
        // was found on. The stream's cookies are googlevideo's, not the page's: not sent.
        let Some(id) = referer.as_deref().and_then(youtube_id) else {
            return failed("Open the video's YouTube page, play it for a moment and try again.");
        };
        match youtube(&id, if mp3 { None } else { itag(&url) }, audio_url.as_deref().and_then(itag).or(if mp3 { itag(&url) } else { None }), mp3) {
            Some((page, media)) => json!({ "url": page, "media": media, "user_agent": ua }),
            None => return failed("That YouTube stream has no format number."),
        }
    } else if is_stream(&url, None) {
        if audio_url.is_some() {
            // A variant whose sound is a playlist of its own: yt-dlp joins picture and sound
            // only from the master playlist, which the extension does not send.
            return failed("This stream's picture and sound come as separate playlists, which reIDM can only join from the stream's master playlist. Use reIDM's own extension for this video, or choose a quality that includes sound.");
        }
        // HLS or DASH: yt-dlp fetches the pieces and joins them.
        json!({
            "url": url,
            "referer": referer,
            "cookie": header_value(headers["cookie"].as_str()),
            "user_agent": ua,
            "media": media(BEST, mp3.then_some("mp3")),
        })
    } else {
        // A file: reIDM's own engine, over many connections — unless the user wants its sound as
        // MP3, which yt-dlp converts.
        json!({
            "url": url,
            "filename": file_name(m["filename"].as_str()),
            "referer": referer,
            "cookie": header_value(headers["cookie"].as_str()),
            "user_agent": ua,
            "media": mp3.then(|| media("bestaudio/best", Some("mp3"))),
        })
    };
    if let Err(e) = svc.ensure() {
        return failed(format!("Start reIDM before sending downloads: {e}"));
    }
    match svc.add(&body, Duration::from_secs(15)) {
        Ok(v) => json!({ "ok": true, "id": v["id"].to_string() }),
        Err(e) => failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Fake;

    #[test]
    fn its_choice_for_website_downloads_is_kept_beside_the_other_extensions_state() {
        let dir = std::env::temp_dir().join(format!("reidm-awesome-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("other-extensions.json");
        assert_eq!(browser_downloads(&file), "ask", "none kept: ask, as Awesome's app starts");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, r#"{"mister":{"excluded":["example.com"]}}"#).unwrap();
        set_browser_downloads(&file, "app").unwrap();
        assert_eq!(browser_downloads(&file), "app");
        let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(v["mister"]["excluded"][0], "example.com", "Mister's sites are untouched");
        std::fs::write(&file, r#"{"awesome":{"browserDownloads":"everything"}}"#).unwrap();
        assert_eq!(browser_downloads(&file), "ask", "anything else reads as ask");
        let _ = std::fs::remove_dir_all(&dir);

        // Through the messages (reading only: an unknown mode is refused before anything is
        // written), neither starts reIDM.
        let svc = Fake { up: std::sync::Mutex::new(false), can_start: true, ..Default::default() };
        assert_eq!(answer(&svc, &json!({ "action": "setPreferences", "browserDownloads": "sometimes" }))["ok"], false);
        let got = answer(&svc, &json!({ "action": "getPreferences" }));
        assert!(got["ok"] == true && BROWSER_DOWNLOADS.contains(&got["browserDownloads"].as_str().unwrap()), "{got}");
        assert!(svc.calls("ensure").is_empty(), "a preference never starts reIDM");
    }

    #[test]
    fn a_link_is_downloaded_with_the_browsers_cookies() {
        let svc = Fake::running();
        let r = answer(&svc, &json!({ "action": "download", "url": "https://h/a.zip", "referer": "https://h/p", "filename": "a.zip",
            "requestHeaders": { "cookie": "s=1", "user-agent": "UA", "authorization": "Bearer x" } }));
        assert_eq!(r, json!({ "ok": true, "id": "42" }));
        let a = &svc.calls("add")[0];
        assert_eq!(a["cookie"], "s=1");
        assert_eq!(a["referer"], "https://h/p");
        assert!(a["media"].is_null());
        assert!(a.get("authorization").is_none(), "no header reIDM doesn't send itself is passed on");
    }

    #[test]
    fn a_sabr_choice_becomes_the_same_formats_through_ytdlp() {
        let svc = Fake::running();
        let r = answer(&svc, &json!({ "action": "download", "url": "https://rr1.googlevideo.com/videoplayback?sabr=1",
            "sabr": { "videoId": "dQw4w9WgXcQ", "videoItag": 137, "audioItag": 140, "formats": [] }, "outputFormat": "mp4" }));
        assert_eq!(r["ok"], true, "{r}");
        let a = &svc.calls("add")[0];
        assert_eq!(a["url"], "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(a["media"]["format"], "137+140/137+bestaudio/bestvideo+bestaudio/best");
        assert!(a["cookie"].is_null());

        answer(&svc, &json!({ "action": "download", "url": "https://rr1.googlevideo.com/videoplayback?sabr=1",
            "sabr": { "videoId": "dQw4w9WgXcQ", "audioItag": 140 }, "outputFormat": "mp3" }));
        let a = &svc.calls("add")[1];
        assert_eq!(a["media"]["format"], "140/bestaudio/best");
        assert_eq!(a["media"]["audio"], "mp3");
    }

    #[test]
    fn a_player_stream_is_traced_back_to_its_video() {
        let svc = Fake::running();
        answer(&svc, &json!({ "action": "download", "url": "https://rr3.googlevideo.com/videoplayback?itag=248&expire=1",
            "audioUrl": "https://rr3.googlevideo.com/videoplayback?itag=251", "referer": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "outputFormat": "mp4" }));
        assert_eq!(svc.calls("add")[0]["media"]["format"], "248+251/248+bestaudio/bestvideo+bestaudio/best");
        // Without the page, there is no telling which video it is.
        let r = answer(&svc, &json!({ "action": "download", "url": "https://rr3.googlevideo.com/videoplayback?itag=248" }));
        assert_eq!(r["ok"], false);
    }

    #[test]
    fn legacy_format_numbers_are_checked() {
        let svc = Fake::running();
        assert_eq!(answer(&svc, &json!({ "action": "download", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "youtubeFormat": "137+140" }))["ok"], true);
        assert_eq!(svc.calls("add")[0]["media"]["format"], "137+140/137+bestaudio/bestvideo+bestaudio/best");
        assert_eq!(answer(&svc, &json!({ "action": "download", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "youtubeFormat": "audio:140" }))["ok"], true);
        assert_eq!(svc.calls("add")[1]["media"]["format"], "140/bestaudio");
        for bad in ["137+", "a;b", "1+2+3", "", "137+140 --exec x"] {
            let r = answer(&svc, &json!({ "action": "download", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "youtubeFormat": bad }));
            assert_eq!(r["ok"], false, "{bad:?} → {r}");
        }
    }

    #[test]
    fn hls_goes_to_ytdlp_and_split_sound_is_explained() {
        let svc = Fake::running();
        assert_eq!(answer(&svc, &json!({ "action": "download", "url": "https://cdn/v/720.m3u8", "referer": "https://site/p" }))["ok"], true);
        assert_eq!(svc.calls("add")[0]["media"]["format"], BEST);
        let r = answer(&svc, &json!({ "action": "download", "url": "https://cdn/v/720.m3u8", "audioUrl": "https://cdn/v/audio.m3u8" }));
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("master playlist"));
    }

    #[test]
    fn other_requests_are_refused_plainly() {
        let svc = Fake::running();
        assert_eq!(answer(&svc, &json!({ "action": "download", "url": "file:///etc/passwd" }))["ok"], false);
        assert_eq!(answer(&svc, &json!({ "action": "rm" }))["ok"], false);
        assert!(svc.calls("add").is_empty());
    }
}
