//! Remote control: reIDM's list from a phone or another computer on the home network.
//!
//! Off by default. When on, a listener on every address of this computer answers devices on the
//! local network only — private, link-local and CGNAT (Tailscale) addresses — and never the
//! internet at large. A device signs in with the password the user set; the password is kept only
//! as a salted PBKDF2-SHA256 hash, and a device that keeps guessing is made to wait.
//!
//! A signed-in device gets a session cookie (`HttpOnly`, `SameSite=Strict`) and can add links
//! (web, FTP, magnet), see the list, pause, resume and remove downloads (their files kept). It
//! cannot open files on this computer, delete files, change settings or stop reIDM. Every change
//! carries a header a web page of another site can't send without a preflight, which is never
//! answered: so another site open on the phone can't act with its session.

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use reidm_core::{AddOptions, Manager, Request};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("../assets/remote.html");
const SESSION_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);
const ITERATIONS: u32 = 100_000;
/// Wrong passwords from one address in a minute before it has to wait.
const TRIES: usize = 5;

/// Is `ip` on a local network: loopback, private, link-local, or CGNAT (Tailscale's range)?
pub fn local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback() || v.is_private() || v.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return local(IpAddr::V4(m));
            }
            let s = v.segments();
            v.is_loopback() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80
        }
    }
}

fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let (mut ipad, mut opad) = ([0u8; 64], [0u8; 64]);
    for i in 0..64 {
        ipad[i] = k[i] ^ 0x36;
        opad[i] = k[i] ^ 0x5c;
    }
    let inner = Sha256::new().chain_update(ipad).chain_update(msg).finalize();
    Sha256::new().chain_update(opad).chain_update(inner).finalize().into()
}

/// PBKDF2-HMAC-SHA256, one block (32 bytes).
fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut u = hmac(password, &[salt, &1u32.to_be_bytes()].concat());
    let mut out = u;
    for _ in 1..iterations {
        u = hmac(password, &u);
        for (o, x) in out.iter_mut().zip(u.iter()) {
            *o ^= x;
        }
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What is stored for `password`: `pbkdf2-sha256$<iterations>$<salt>$<hash>`.
pub fn hash_password(password: &str) -> String {
    let salt = crate::web::random_hex(32);
    format!("pbkdf2-sha256${ITERATIONS}${salt}${}", hex(&pbkdf2(password.as_bytes(), salt.as_bytes(), ITERATIONS)))
}

/// Does `password` match what was stored?
pub fn check_password(stored: &str, password: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let [kind, it, salt, want] = parts[..] else { return false };
    let Ok(it) = it.parse::<u32>() else { return false };
    kind == "pbkdf2-sha256" && (1..=10_000_000).contains(&it) && crate::web::same_secret(hex(&pbkdf2(password.as_bytes(), salt.as_bytes(), it)).as_bytes(), want.as_bytes())
}

#[derive(Clone)]
pub struct Remote {
    pub mgr: Manager,
    /// The stored hash; empty means no password was set, and nobody can sign in.
    pub password_hash: Arc<String>,
    pub alive: Arc<AtomicBool>,
    sessions: Arc<Mutex<HashMap<String, Instant>>>,
    failures: Arc<Mutex<HashMap<IpAddr, VecDeque<Instant>>>>,
    /// Passwords being checked at once.
    checks: Arc<tokio::sync::Semaphore>,
}

impl Remote {
    pub fn new(mgr: Manager, password_hash: String, alive: Arc<AtomicBool>) -> Remote {
        Remote { mgr, password_hash: Arc::new(password_hash), alive, sessions: Arc::default(), failures: Arc::default(), checks: Arc::new(tokio::sync::Semaphore::new(2)) }
    }

    fn session(&self, h: &HeaderMap) -> bool {
        let Some(token) = h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|c| c.split(';')).find_map(|c| c.trim().strip_prefix("reidm_session=").map(str::to_string)) else {
            return false;
        };
        let mut s = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        s.retain(|_, at| at.elapsed() < SESSION_KEPT);
        s.keys().any(|k| crate::web::same_secret(k.as_bytes(), token.as_bytes()))
    }
}

/// Refuse what isn't from the local network, or comes once remote control is off.
fn gate(r: &Remote, peer: SocketAddr) -> Option<Response> {
    if !r.alive.load(Ordering::SeqCst) {
        return Some(StatusCode::SERVICE_UNAVAILABLE.into_response());
    }
    (!local(peer.ip())).then(|| (StatusCode::FORBIDDEN, "reIDM's remote control answers devices on the local network only").into_response())
}

/// A change must carry `X-Reidm-Remote` (which another site can't send without a preflight)
/// and, when the browser says where it comes from, come from this page.
fn same_page(h: &HeaderMap) -> bool {
    let header_ok = h.get("x-reidm-remote").is_some();
    let origin_ok = match (h.get(header::ORIGIN).and_then(|v| v.to_str().ok()), h.get(header::HOST).and_then(|v| v.to_str().ok())) {
        (Some(o), Some(host)) => o == format!("http://{host}"),
        (Some(_), None) => false,
        (None, _) => true,
    };
    header_ok && origin_ok
}

const LOGIN: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>reIDM</title><link rel="manifest" href="/manifest.webmanifest"><link rel="icon" href="/icon.png"><link rel="apple-touch-icon" href="/icon.png"><meta name="theme-color" content='#2563eb'>
<style>body{font:16px system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;background:#f4f5f7;color:#1b1f24}@media(prefers-color-scheme:dark){body{background:#111418;color:#e6e9ee}}
form{display:grid;gap:12px;width:min(320px,90vw)}input,button{font:inherit;padding:12px;border-radius:8px;border:1px solid #8885}button{background:#2563eb;color:#fff;border:0}.e{color:#dc2626}</style></head>
<body><form method="post" action="/login"><h1>re<span style="color:#2563eb">IDM</span></h1><input type="password" name="password" placeholder="Password" autofocus autocomplete="current-password">__ERROR__<button>Sign in</button></form></body></html>"#;

fn login_page(error: &str) -> Response {
    let e = if error.is_empty() { String::new() } else { format!("<div class=\"e\">{error}</div>") };
    let mut r = Html(LOGIN.replace("__ERROR__", &e)).into_response();
    secure_headers(&mut r);
    r
}

fn secure_headers(r: &mut Response) {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert("content-security-policy", "default-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
}

/// What a phone's *Add to Home screen* (or *Install app*) reads: reIDM's name, icon and colour,
/// opening on its own without the browser's address bar.
const MANIFEST: &str = r##"{"name":"reIDM","short_name":"reIDM","description":"Downloads on your computer, from this phone","start_url":"/","scope":"/","display":"standalone","background_color":"#f4f5f7","theme_color":"#2563eb","icons":[{"src":"/icon.png","sizes":"128x128","type":"image/png","purpose":"any"}]}"##;
const ICON: &[u8] = include_bytes!("../../../extension/icons/128.png");

/// The manifest and icon: nothing private, so no sign-in; still the local network only.
async fn manifest(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if let Some(x) = gate(&r, peer) {
        return x;
    }
    ([(header::CONTENT_TYPE, "application/manifest+json")], MANIFEST).into_response()
}

async fn icon(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if let Some(x) = gate(&r, peer) {
        return x;
    }
    ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=86400")], ICON).into_response()
}

async fn index(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    if let Some(x) = gate(&r, peer) {
        return x;
    }
    if !r.session(&h) {
        return login_page("");
    }
    let mut resp = Html(PAGE).into_response();
    secure_headers(&mut resp);
    resp
}

#[derive(serde::Deserialize)]
struct LoginForm {
    password: String,
}

async fn login(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Form(f): Form<LoginForm>) -> Response {
    if let Some(x) = gate(&r, peer) {
        return x;
    }
    // Counted as a wrong one before it is looked at, and taken back when it was right: the check
    // is slow on purpose, and guesses sent all at once would otherwise all be under way before
    // the first had failed.
    let tried = Instant::now();
    {
        let mut fails = r.failures.lock().unwrap_or_else(|p| p.into_inner());
        fails.retain(|_, q| {
            q.retain(|t| t.elapsed() < Duration::from_secs(60));
            !q.is_empty()
        });
        let q = fails.entry(peer.ip()).or_default();
        if q.len() >= TRIES {
            return (StatusCode::TOO_MANY_REQUESTS, "Too many wrong passwords: wait a minute.").into_response();
        }
        q.push_back(tried);
    }
    // A few at a time, however many addresses they come from: each takes a processor for a while.
    let Ok(_turn) = r.checks.acquire().await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    let (stored, password) = (r.password_hash.clone(), f.password);
    let ok = tokio::task::spawn_blocking(move || !stored.is_empty() && check_password(&stored, &password)).await.unwrap_or(false);
    if !ok {
        tracing::info!("remote control: a wrong password from {}", peer.ip());
        return login_page(if r.password_hash.is_empty() { "No password is set: set one in reIDM's Options first." } else { "That's not the password." });
    }
    if let Some(q) = r.failures.lock().unwrap_or_else(|p| p.into_inner()).get_mut(&peer.ip()) {
        if let Some(i) = q.iter().position(|t| *t == tried) {
            q.remove(i);
        }
    }
    let token = crate::web::random_hex(64);
    r.sessions.lock().unwrap_or_else(|p| p.into_inner()).insert(token.clone(), Instant::now());
    tracing::info!("remote control: {} signed in", peer.ip());
    let mut resp = Redirect::to("/").into_response();
    resp.headers_mut().insert(header::SET_COOKIE, format!("reidm_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", SESSION_KEPT.as_secs()).parse().unwrap());
    resp
}

async fn logout(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    if let Some(x) = gate(&r, peer) {
        return x;
    }
    if let Some(token) = h.get(header::COOKIE).and_then(|v| v.to_str().ok()).and_then(|c| c.split(';').find_map(|c| c.trim().strip_prefix("reidm_session=").map(str::to_string))) {
        r.sessions.lock().unwrap_or_else(|p| p.into_inner()).remove(&token);
    }
    let mut resp = Redirect::to("/").into_response();
    resp.headers_mut().insert(header::SET_COOKIE, "reidm_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0".parse().unwrap());
    resp
}

/// Signed in, from the local network; for a change, also from this page.
fn allowed(r: &Remote, peer: SocketAddr, h: &HeaderMap, change: bool) -> Option<Response> {
    if let Some(x) = gate(r, peer) {
        return Some(x);
    }
    if !r.session(h) {
        return Some(StatusCode::UNAUTHORIZED.into_response());
    }
    (change && !same_page(h)).then(|| StatusCode::FORBIDDEN.into_response())
}

async fn list(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    if let Some(x) = allowed(&r, peer, &h, false) {
        return x;
    }
    let mgr = r.mgr.clone();
    let items = tokio::task::spawn_blocking(move || {
        let mut items = mgr.list();
        for i in &mut items {
            i.request.hide_secrets(); // never expose session cookies to the page
        }
        items
    })
    .await
    .unwrap_or_default();
    Json(items).into_response()
}

#[derive(serde::Deserialize)]
struct AddBody {
    url: String,
    #[serde(default)]
    later: bool,
}

async fn add(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<AddBody>) -> Response {
    if let Some(x) = allowed(&r, peer, &h, true) {
        return x;
    }
    let url = b.url.trim().to_string();
    let low = url.to_ascii_lowercase();
    if !["http://", "https://", "ftp://", "ftps://", "magnet:?"].iter().any(|p| low.starts_with(p)) {
        return (StatusCode::BAD_REQUEST, "reIDM downloads http(s), ftp(s) and magnet links").into_response();
    }
    let mgr = r.mgr.clone();
    match tokio::task::spawn_blocking(move || mgr.add_with(mgr.pasted(Request { url, ..Default::default() }), AddOptions { later: b.later, ..Default::default() })).await {
        Ok(Ok(o)) => Json(serde_json::json!({ "id": o.id, "outcome": o.outcome })).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn act(State(r): State<Remote>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap, Path((id, what)): Path<(u64, String)>) -> Response {
    if let Some(x) = allowed(&r, peer, &h, true) {
        return x;
    }
    if r.mgr.get(id).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mgr = r.mgr.clone();
    let res: Result<(), String> = match what.as_str() {
        "pause" => {
            tokio::task::spawn_blocking(move || mgr.pause(id)).await.ok();
            Ok(())
        }
        "resume" => tokio::task::spawn_blocking(move || mgr.resume(id)).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| format!("{e:#}"))),
        "restart" => mgr.restart(id).await.map_err(|e| format!("{e:#}")),
        // Taken off the list; the file stays. Deleting files is for this computer's own window.
        "remove" => {
            tokio::task::spawn_blocking(move || mgr.remove(id, false)).await.ok();
            Ok(())
        }
        _ => return (StatusCode::BAD_REQUEST, "pause, resume, restart or remove").into_response(),
    };
    match res {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

pub fn router(r: Remote) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/manifest.webmanifest", get(manifest))
        .route("/icon.png", get(icon))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/api/downloads", get(list).post(add))
        .route("/api/downloads/{id}/{what}", post(act))
        .with_state(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_local_network_is_answered() {
        for ok in ["127.0.0.1", "10.1.2.3", "172.16.0.9", "192.168.1.20", "169.254.3.4", "100.101.102.103", "::1", "fd12::1", "fe80::1", "::ffff:192.168.0.2"] {
            assert!(local(ok.parse().unwrap()), "{ok}");
        }
        for no in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "2001:4860::8888", "::ffff:8.8.8.8"] {
            assert!(!local(no.parse().unwrap()), "{no}");
        }
    }

    #[test]
    fn the_password_is_kept_only_as_a_salted_hash() {
        // RFC 7914's PBKDF2-HMAC-SHA256 test vector (one iteration).
        assert_eq!(hex(&pbkdf2(b"passwd", b"salt", 1))[..32], "55ac046e56e3089fec1691c22544b605"[..]);
        let h = hash_password("correct horse");
        assert!(h.starts_with("pbkdf2-sha256$100000$") && !h.contains("correct"));
        assert!(check_password(&h, "correct horse"));
        assert!(!check_password(&h, "correct horsE"));
        assert_ne!(h, hash_password("correct horse"), "salted: the same password stores differently");
        assert!(!check_password("", "x") && !check_password("md5$1$a$b", "x"));
    }

    #[test]
    fn a_change_must_come_from_this_page() {
        let mut h = HeaderMap::new();
        assert!(!same_page(&h), "no header: a form from anywhere");
        h.insert("x-reidm-remote", "1".parse().unwrap());
        assert!(same_page(&h));
        h.insert(header::HOST, "192.168.1.5:61080".parse().unwrap());
        h.insert(header::ORIGIN, "http://192.168.1.5:61080".parse().unwrap());
        assert!(same_page(&h));
        h.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!same_page(&h));
    }
}
