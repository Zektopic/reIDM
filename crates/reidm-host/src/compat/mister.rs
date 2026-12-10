//! Mister Download Manager's extension.
//!
//! One JSON object per message, its purpose given by which key it carries: `hello`/`rules` (what
//! to take), a bare `url` (a download), `links` (a page's links), `video` (the button over a
//! video), `panel` (may that button show here), `open`, and settings the popup changes
//! (`excludeSite`, `hideSite`, …). Answers are `{"ok": true, …}` or `{"ok": false, "why", "error"}`:
//! `why` is `not-running`, `refused` or `options`, and a download answered `ok: false` stays with
//! the browser.
//!
//! The sites the popup leaves to the browser, and those it hides the video button on, are kept
//! in reIDM's data folder (`other-extensions.json`), since the extension asks for them back with
//! every `rules`.

use super::*;
use crate::service::Service;
use std::path::PathBuf;
use std::time::Duration;

/// How long a captured download may be checked against its server. The extension waits 30 s.
const CHECK_WITHIN: Duration = Duration::from_secs(20);

fn failed(why: &str, error: impl Into<String>) -> Value {
    json!({ "ok": false, "why": why, "error": error.into() })
}

fn done() -> Value {
    json!({ "ok": true })
}

/// The sites the extension's popup set, kept between messages.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sites {
    /// Downloads from these stay with the browser.
    #[serde(default)]
    pub excluded: Vec<String>,
    /// No video button on these.
    #[serde(default)]
    pub no_button: Vec<String>,
}

fn sites_file() -> PathBuf {
    crate::service::data_dir().join("other-extensions.json")
}

fn load(file: &std::path::Path) -> Sites {
    let v: Value = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    serde_json::from_value(v["mister"].clone()).unwrap_or_default()
}

fn save(file: &std::path::Path, s: &Sites) -> Result<(), String> {
    let mut v: Value = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
    if !v.is_object() {
        v = json!({});
    }
    v["mister"] = serde_json::to_value(s).map_err(|e| e.to_string())?;
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // Whole or not at all: a half-written file would lose every site.
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

/// A host name as the popup sends it, checked: letters, digits, dots, dashes, an optional `*.`.
fn site(s: Option<&str>) -> Option<String> {
    let s = s?.trim().trim_start_matches("www.").to_ascii_lowercase();
    let bare = s.strip_prefix("*.").unwrap_or(&s);
    (!bare.is_empty() && s.len() <= 253 && bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(s)
}

/// Add or take away `site` in one of the lists.
fn change(file: &std::path::Path, list: fn(&mut Sites) -> &mut Vec<String>, site: String, add: bool) -> Value {
    let mut s = load(file);
    let l = list(&mut s);
    l.retain(|x| x != &site);
    if add {
        l.push(site);
    }
    match save(file, &s) {
        Ok(()) => done(),
        Err(e) => failed("refused", format!("reIDM could not keep that: {e}")),
    }
}

pub fn answer(svc: &dyn Service, m: &Value) -> Value {
    answer_with(svc, m, &sites_file())
}

fn flag(m: &Value, k: &str) -> bool {
    m[k].as_bool() == Some(true)
}

/// Make sure reIDM runs, starting it if need be.
fn up(svc: &dyn Service) -> Result<(), Value> {
    svc.ensure().map(|_| ()).map_err(|e| failed("not-running", e))
}

fn answer_with(svc: &dyn Service, m: &Value, file: &std::path::Path) -> Value {
    let ua = m["userAgent"].as_str().unwrap_or("");
    if flag(m, "hello") || flag(m, "rules") {
        // Asked often and in the background: answered without starting reIDM, as the
        // extension's own host does. A running reIDM learns the extension is there.
        if svc.running() {
            let _ = svc.ping(&format!("MDM {}", m["v"].as_str().unwrap_or("").chars().take(24).collect::<String>()), ua);
        }
        let s = load(file);
        return json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "types": STOCK_TYPES,
            "capture": true,
            "excludedSites": s.excluded.join(" "),
            "excludedAddresses": [],
            "opened": false,
            "minKb": 0,
            "torrents": true,
            "magnets": true,
            // reIDM has no quality menu for this extension's button: a click downloads the best.
            "videoLookup": false,
        });
    }
    // What the extension only tells, and what reIDM has no counterpart for: the popup's list of
    // downloads and the button's quality menu (never asked, as `videoLookup` is false).
    if m.get("declined").is_some_and(|d| d.is_object()) {
        return done();
    }
    if m.get("recent").is_some_and(|d| !d.is_null()) || m.get("downloadAct").is_some_and(|d| !d.is_null()) {
        return json!({ "ok": true, "appState": "old" });
    }
    if ["videoLookup", "videoPoll", "videoPick"].iter().any(|k| m.get(*k).is_some_and(|d| !d.is_null())) {
        return json!({ "ok": true, "lookup": { "state": "use-window" } });
    }
    if flag(m, "panel") {
        let page = m["url"].as_str().and_then(host_of);
        let top = m["referrer"].as_str().and_then(host_of);
        let s = load(file);
        let off = |h: &Option<String>| h.as_ref().is_some_and(|h| s.no_button.iter().any(|x| under(h, x)));
        return json!({ "ok": !(off(&page) || off(&top)) });
    }
    if let Some(h) = site(m["hideSite"].as_str()) {
        return change(file, |s| &mut s.no_button, h, true);
    }
    if let Some(h) = site(m["showSite"].as_str()) {
        return change(file, |s| &mut s.no_button, h, false);
    }
    if let Some(h) = site(m["excludeSite"].as_str()) {
        return change(file, |s| &mut s.excluded, h, true);
    }
    if let Some(h) = site(m["includeSite"].as_str()) {
        return change(file, |s| &mut s.excluded, h, false);
    }
    if flag(m, "open") || flag(m, "openOptions") || m["showDownload"].is_string() {
        return match up(svc).and_then(|_| svc.show().map_err(|e| failed("not-running", e))) {
            Ok(()) => done(),
            Err(r) => r,
        };
    }
    if m["links"].as_array().is_some_and(|l| !l.is_empty()) {
        return links(svc, m);
    }
    if flag(m, "video") {
        return video(svc, m);
    }
    download(svc, m, file)
}

fn links(svc: &dyn Service, m: &Value) -> Value {
    let referer = web_url(m["referrer"].as_str());
    let cookie = header_value(m["cookies"].as_str());
    let images: std::collections::HashSet<&str> = m["pageImages"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    let items: Vec<Value> = m["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let raw = l.as_str()?;
            let url = web_url(Some(raw)).or_else(|| magnet(Some(raw)))?;
            seen.insert(url.clone()).then(|| {
                json!({
                    "url": url,
                    "referer": referer,
                    "cookie": cookie,
                    "kind": if images.contains(raw) { "image" } else { "link" },
                })
            })
        })
        .take(MAX_OFFER)
        .collect();
    if let Err(r) = up(svc) {
        return r;
    }
    // A list too long for one message comes in parts, each offered as it comes.
    match offer(svc, Caller::Mister, referer.clone(), None, header_value(m["userAgent"].as_str()), items) {
        Ok(_) => done(),
        Err(e) => failed("refused", e),
    }
}

fn video(svc: &dyn Service, m: &Value) -> Value {
    let Some(page) = web_url(m["url"].as_str()) else {
        return failed("refused", "not an http(s) page");
    };
    let src = web_url(m["src"].as_str());
    let fetched_referer = web_url(m["fetchedWith"]["referer"].as_str());
    let cookie = header_value(m["cookies"].as_str());
    let ua = header_value(m["userAgent"].as_str());
    let body = match &src {
        // The button over a plain file: that file, as a file.
        Some(s) if flag(m, "direct") && !is_stream(s, m["mime"].as_str()) => {
            json!({ "url": s, "referer": fetched_referer.clone().or(Some(page.clone())), "cookie": cookie, "user_agent": ua })
        }
        // The stream the player loaded: yt-dlp fetches its pieces, as from its page.
        Some(s) if is_stream(s, m["mime"].as_str()) => {
            json!({ "url": s, "referer": fetched_referer.clone().or(Some(page.clone())), "cookie": cookie, "user_agent": ua, "media": media(BEST, None) })
        }
        // The page itself, for yt-dlp to read: YouTube, Vimeo and the many sites it knows.
        _ => json!({ "url": page, "referer": web_url(m["referrer"].as_str()), "cookie": cookie, "user_agent": ua, "media": media(BEST, None) }),
    };
    if let Err(r) = up(svc) {
        return r;
    }
    match svc.add(&body, Duration::from_secs(15)) {
        Ok(_) => done(),
        Err(e) => failed("refused", e),
    }
}

fn download(svc: &dyn Service, m: &Value, file: &std::path::Path) -> Value {
    let explicit = flag(m, "explicit");
    let Some(url) = web_url(m["url"].as_str()).or_else(|| magnet(m["url"].as_str())) else {
        return failed("refused", "not an http(s) URL");
    };
    if m["post"].is_string() {
        return failed("refused", "a form's download can only be sent again by the browser");
    }
    if !explicit {
        // The sites the popup left to the browser, checked here as well: an older rule list in
        // the extension must not decide for the user.
        if let Some(h) = host_of(&url) {
            if load(file).excluded.iter().any(|s| under(&h, s)) {
                return json!({ "ok": false, "why": "options", "declined": "site", "error": "left to the browser: the site is excluded" });
            }
        }
    }
    if let Err(r) = up(svc) {
        return r;
    }
    let name = if flag(m, "nameGuessed") { None } else { file_name(m["filename"].as_str()) };
    let body = json!({
        "url": url,
        "filename": name,
        "referer": web_url(m["referrer"].as_str()).or_else(|| web_url(m["pageUrl"].as_str())),
        "cookie": header_value(m["cookies"].as_str()),
        "user_agent": header_value(m["userAgent"].as_str()),
        // A download taken from the browser is checked before the browser lets go of it; one
        // the user chose from the menu is taken as it is.
        "verify": !explicit,
        "refuse_html": !explicit,
        "within_ms": (!explicit).then_some(CHECK_WITHIN.as_millis() as u64 - 1000),
    });
    match svc.add(&body, CHECK_WITHIN) {
        Ok(_) => done(),
        Err(e) => failed("refused", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Fake;

    fn file(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("reidm-host-mister-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("other-extensions.json")
    }

    #[test]
    fn rules_are_answered_without_starting_reidm() {
        let svc = Fake { can_start: true, ..Default::default() };
        let r = answer_with(&svc, &json!({ "hello": true, "v": "0.6.0", "userAgent": "Chrome/141" }), &file("rules"));
        assert_eq!(r["ok"], true);
        assert_eq!(r["capture"], true);
        assert_eq!(r["videoLookup"], false);
        assert!(r["types"].as_str().unwrap().contains("ZIP"));
        assert!(svc.calls("ensure").is_empty() && svc.calls("ping").is_empty());
        // Running, it checks in.
        let svc = Fake::running();
        answer_with(&svc, &json!({ "rules": true, "v": "0.6.0" }), &file("rules2"));
        assert_eq!(svc.calls("ping")[0]["v"], "MDM 0.6.0");
    }

    #[test]
    fn a_captured_download_is_checked_with_its_cookies() {
        let svc = Fake::running();
        let r = answer_with(
            &svc,
            &json!({ "url": "https://host/a.zip", "referrer": "https://host/p", "cookies": "s=1", "filename": "/home/u/a.zip", "userAgent": "UA", "size": 5 }),
            &file("dl"),
        );
        assert_eq!(r, json!({ "ok": true }));
        let a = &svc.calls("add")[0];
        assert_eq!(a["filename"], "a.zip");
        assert_eq!(a["cookie"], "s=1");
        assert_eq!(a["verify"], true);
        assert!(a["within_ms"].as_u64().unwrap() < a["_timeout_ms"].as_u64().unwrap());
    }

    #[test]
    fn a_refusal_or_a_post_leaves_it_to_the_browser() {
        let svc = Fake { refuse: Some("the link answers with a web page, not a file".into()), ..Fake::running() };
        let r = answer_with(&svc, &json!({ "url": "https://host/a.zip" }), &file("ref"));
        assert_eq!(r["ok"], false);
        assert_eq!(r["why"], "refused");
        let r = answer_with(&Fake::running(), &json!({ "url": "https://host/a.zip", "post": "a=1" }), &file("post"));
        assert_eq!(r["ok"], false);
    }

    #[test]
    fn excluded_sites_are_kept_and_honoured() {
        let f = file("sites");
        let svc = Fake::running();
        assert_eq!(answer_with(&svc, &json!({ "excludeSite": "example.com" }), &f), json!({ "ok": true }));
        let r = answer_with(&svc, &json!({ "rules": true }), &f);
        assert_eq!(r["excludedSites"], "example.com");
        let r = answer_with(&svc, &json!({ "url": "https://dl.example.com/a.zip" }), &f);
        assert_eq!(r["why"], "options");
        assert_eq!(r["declined"], "site");
        // Chosen from the menu, it is downloaded all the same.
        assert_eq!(answer_with(&svc, &json!({ "url": "https://dl.example.com/a.zip", "explicit": true }), &f)["ok"], true);
        answer_with(&svc, &json!({ "includeSite": "example.com" }), &f);
        assert_eq!(answer_with(&svc, &json!({ "rules": true }), &f)["excludedSites"], "");
        // Not a host name: nothing is kept.
        assert_eq!(answer_with(&svc, &json!({ "excludeSite": "a b/c" }), &f)["ok"], false);
    }

    #[test]
    fn the_video_button_can_be_hidden_per_site() {
        let f = file("panel");
        let svc = Fake::running();
        assert_eq!(answer_with(&svc, &json!({ "panel": true, "url": "https://www.youtube.com/watch?v=x" }), &f)["ok"], true);
        answer_with(&svc, &json!({ "hideSite": "youtube.com" }), &f);
        assert_eq!(answer_with(&svc, &json!({ "panel": true, "url": "https://www.youtube.com/watch?v=x" }), &f)["ok"], false);
        // A player embedded in a page of that site is hidden too.
        assert_eq!(answer_with(&svc, &json!({ "panel": true, "url": "https://player.example/x", "referrer": "https://m.youtube.com/" }), &f)["ok"], false);
        answer_with(&svc, &json!({ "showSite": "youtube.com" }), &f);
        assert_eq!(answer_with(&svc, &json!({ "panel": true, "url": "https://www.youtube.com/watch?v=x" }), &f)["ok"], true);
    }

    #[test]
    fn the_video_button_downloads_the_best_quality() {
        let svc = Fake::running();
        let f = file("video");
        answer_with(&svc, &json!({ "video": true, "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "cookies": "SID=1" }), &f);
        answer_with(&svc, &json!({ "video": true, "url": "https://site/page", "src": "https://cdn/x/master.m3u8", "fetchedWith": { "referer": "https://site/player" } }), &f);
        answer_with(&svc, &json!({ "video": true, "direct": true, "url": "https://site/page", "src": "https://cdn/clip.mp4", "mime": "video/mp4" }), &f);
        let a = svc.calls("add");
        assert_eq!(a[0]["url"], "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(a[0]["media"]["format"], BEST);
        assert_eq!(a[1]["url"], "https://cdn/x/master.m3u8");
        assert_eq!(a[1]["referer"], "https://site/player");
        assert_eq!(a[1]["media"]["format"], BEST);
        assert_eq!(a[2]["url"], "https://cdn/clip.mp4");
        assert!(a[2]["media"].is_null());
    }

    #[test]
    fn a_pages_links_are_offered_with_its_pictures_marked() {
        let svc = Fake::running();
        let r = answer_with(
            &svc,
            &json!({ "links": ["https://h/a.zip", "https://h/b.png", "mailto:x@y", "https://h/a.zip"], "pageImages": ["https://h/b.png"], "referrer": "https://h/", "cookies": "c=1" }),
            &file("links"),
        );
        assert_eq!(r, json!({ "ok": true }));
        let o = &svc.calls("/api/offers")[0];
        assert_eq!(o["source"], "Mister Download Manager");
        let items = o["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1]["kind"], "image");
        assert_eq!(items[0]["cookie"], "c=1");
    }

    #[test]
    fn what_reidm_has_no_counterpart_for_is_answered_harmlessly() {
        let svc = Fake::running();
        let f = file("other");
        assert_eq!(answer_with(&svc, &json!({ "recent": { "limit": 5 } }), &f)["appState"], "old");
        assert_eq!(answer_with(&svc, &json!({ "videoLookup": { "page": "https://x" } }), &f)["lookup"]["state"], "use-window");
        assert_eq!(answer_with(&svc, &json!({ "declined": { "why": "small", "site": "x", "name": "y" } }), &f), json!({ "ok": true }));
        assert_eq!(answer_with(&svc, &json!({ "open": true }), &f), json!({ "ok": true }));
        assert_eq!(svc.calls("show").len(), 1);
    }
}
