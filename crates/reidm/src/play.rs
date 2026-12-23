//! `/play/<code>/<name>`: a download for the system's player, finished or not. The player can't
//! send the token, so the address holds a code of its own, which opens that one download while the
//! service runs and nothing else.

use crate::web::{our_host, random_token, App};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use reidm_core::{play::Playable, Manager};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Which download each code is for.
pub type Codes = Arc<Mutex<HashMap<String, u64>>>;

/// The type a player is told. Never one that a browser would run or show as a page: this is
/// served from the address of reIDM's own web view.
fn media_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// `Range: bytes=…` for a file of `size` bytes: the first and last byte; `None` when none of it is
/// there. Without a range, or with one of a kind that isn't understood, the whole file.
fn range(h: &HeaderMap, size: u64) -> Option<(u64, u64, bool)> {
    let whole = Some((0, size - 1, false));
    let Some((a, b)) = h.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("bytes=")).and_then(|v| v.split_once('-')) else { return whole };
    let (from, to) = match (a.trim().parse::<u64>(), b.trim().parse::<u64>()) {
        (Ok(a), Ok(b)) if a <= b => (a, b.min(size - 1)),
        (Ok(a), Err(_)) if b.trim().is_empty() => (a, size - 1),
        (Err(_), Ok(n)) if a.trim().is_empty() => (size.saturating_sub(n), size - 1),
        _ => return whole,
    };
    (from <= to).then_some((from, to, true))
}

/// The address `p` is played at.
pub fn address(codes: &Codes, port: u16, p: &Playable) -> String {
    let mut codes = codes.lock().unwrap_or_else(|e| e.into_inner());
    let code = match codes.iter().find(|(_, id)| **id == p.id) {
        Some((c, _)) => c.clone(),
        None => {
            let c = random_token();
            codes.insert(c.clone(), p.id);
            c
        }
    };
    let mut u = url::Url::parse(&format!("http://127.0.0.1:{port}/play/{code}")).expect("an address of our own");
    if let Ok(mut s) = u.path_segments_mut() {
        s.push(&p.name);
    }
    u.into()
}

/// Open `address` in the system's player: by way of a playlist, which is a player's file type
/// everywhere, while an address would open the browser.
pub fn open(mgr: &Manager, p: &Playable, address: &str) -> std::io::Result<()> {
    let dir = mgr.data_dir().join("play");
    std::fs::create_dir_all(&dir)?;
    let list = dir.join(format!("{}.m3u", p.id));
    let _ = std::fs::remove_file(&list);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    // The address opens the download to whoever reads it.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let name: String = p.name.chars().filter(|c| !c.is_control()).collect();
    std::io::Write::write_all(&mut o.open(&list)?, format!("#EXTM3U\n#EXTINF:-1,{name}\n{address}\n").as_bytes())?;
    crate::launch::open_path(&list, false);
    Ok(())
}

pub async fn serve(State(app): State<App>, method: Method, h: HeaderMap, Path((code, _)): Path<(String, String)>) -> Response {
    // A page that has our address by another name (DNS rebinding) is refused here as elsewhere, and
    // so is any page's script: a player names no origin.
    if our_host(&h, app.port).is_none() || h.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let id = app.plays.lock().unwrap_or_else(|e| e.into_inner()).get(&code).copied();
    let Some(id) = id else { return StatusCode::NOT_FOUND.into_response() };
    let p = match app.mgr.playable(id).await {
        Ok(p) => p,
        Err(e) => return (StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    };
    let head = [(header::CONTENT_TYPE, media_type(&p.name)), (header::ACCEPT_RANGES, "bytes"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CACHE_CONTROL, "no-store")];
    let Some((from, to, part)) = range(&h, p.size).filter(|r| r.0 < p.size) else {
        return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{}", p.size))]).into_response();
    };
    let body = if method == Method::HEAD { axum::body::Body::empty() } else { axum::body::Body::from_stream(app.mgr.play(&p, from, to, app.shutdown.subscribe())) };
    let mut r = (if part { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK }, head, body).into_response();
    r.headers_mut().insert(header::CONTENT_LENGTH, (to - from + 1).into());
    if part {
        if let Ok(v) = format!("bytes {from}-{to}/{}", p.size).parse() {
            r.headers_mut().insert(header::CONTENT_RANGE, v);
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_s_ranges_are_understood() {
        let r = |v: &str| range(&HeaderMap::from_iter([(header::RANGE, v.parse().unwrap())]), 100);
        assert_eq!(range(&HeaderMap::new(), 100), Some((0, 99, false)));
        assert_eq!(r("bytes=10-"), Some((10, 99, true)));
        assert_eq!(r("bytes=10-19"), Some((10, 19, true)));
        assert_eq!(r("bytes=10-1000"), Some((10, 99, true)));
        assert_eq!(r("bytes=-5"), Some((95, 99, true)));
        assert_eq!(r("bytes=-0"), None);
        assert_eq!(r("bytes=100-"), None);
        assert_eq!(r("bytes=0-1,5-6"), Some((0, 99, false)), "several at once: the whole file");
    }

    #[test]
    fn nothing_is_served_as_a_page() {
        for n in ["a.html", "a.svg", "a", "a.mp4.htm"] {
            assert_eq!(media_type(n), "application/octet-stream");
        }
    }
}
