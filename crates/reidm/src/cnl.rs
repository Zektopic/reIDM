//! Click'n'Load: links a web page hands to a download manager on `127.0.0.1:9666`.
//!
//! Link-sharing and link-protection sites offer a *Click'n'Load* button. It posts the page's
//! links to `http://127.0.0.1:9666/flash/add` (plain) or `/flash/addcrypted2` (AES-128-CBC,
//! whose key the page gives as a tiny JavaScript function), after checking that something
//! answers `/jdcheck.js`. reIDM answers as a download manager there does.
//!
//! **Any web page can call this.** That is the point of it, and the reason nothing it sends is
//! downloaded by itself: the links wait in *Links from the browser*, where the user picks what to
//! download, exactly as a page's links from another extension do. It is off by default.
//!
//! Written from the protocol as link sites use it (the form fields, the `jk` function, the
//! answers); the key function is never run, only its literal read.

use crate::offers::{Item, New, Offers};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Where Click'n'Load listens: fixed by the protocol. `REIDM_CNL_PORT` moves it, for a
/// throw-away service beside the real one (the tests).
pub const PORT: u16 = 9666;

pub fn port() -> u16 {
    crate::web::port_from_env("REIDM_CNL_PORT", PORT)
}
/// The largest form: thousands of links, encrypted and base64.
const MAX_BODY: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct Cnl {
    pub offers: Arc<Mutex<Offers>>,
    pub port: u16,
    /// Cleared when Click'n'Load is turned off: connections already open stop being answered.
    pub alive: Arc<std::sync::atomic::AtomicBool>,
}

/// The name the page gives the links (its package) and where they came from.
fn offer(c: &Cnl, links: Vec<String>, form: &HashMap<String, String>) -> Response {
    let page = form.get("source").map(|s| s.trim().to_string()).filter(|s| s.starts_with("http://") || s.starts_with("https://"));
    let title = form.get("package").map(|p| p.trim().chars().take(200).collect::<String>()).filter(|p| !p.is_empty());
    let mut seen = std::collections::HashSet::new();
    let items: Vec<Item> = links
        .into_iter()
        .map(|l| l.trim().to_string())
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            (low.starts_with("http://") || low.starts_with("https://") || low.starts_with("magnet:?")) && l.len() <= 16 * 1024 && !l.chars().any(char::is_control)
        })
        .filter(|l| seen.insert(l.clone()))
        .take(crate::offers::MAX_ITEMS)
        .map(|url| Item { url, referer: page.clone(), kind: Some("link".into()), ..Default::default() })
        .collect();
    if items.is_empty() {
        return plain("failed: no links reIDM can download\r\n");
    }
    let n = items.len();
    let r = c.offers.lock().unwrap_or_else(|p| p.into_inner()).add(New { source: "Click'n'Load".into(), page, title, user_agent: None, items });
    match r {
        Ok(_) => {
            tracing::info!("Click'n'Load: {n} links wait in Links from the browser");
            plain("success\r\n")
        }
        Err(e) => plain(&format!("failed: {e}\r\n")),
    }
}

fn plain(text: &str) -> Response {
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text.to_string()).into_response()
}

/// The hex key in the page's key function: `function f(){ return '3132…'; }`, its literal or
/// literals joined by `+`. The function is never run.
pub fn key_of(jk: &str) -> Option<[u8; 16]> {
    let body = &jk[jk.find("return")? + 6..];
    let body = &body[..body.find([';', '}']).unwrap_or(body.len())];
    let mut hex = String::new();
    let mut rest = body;
    loop {
        rest = rest.trim_start();
        let q = rest.chars().next()?;
        if q != '\'' && q != '"' {
            return None;
        }
        let end = rest[1..].find(q)? + 1;
        hex.push_str(&rest[1..end]);
        rest = rest[end + 1..].trim_start();
        match rest.strip_prefix('+') {
            Some(r) => rest = r,
            None if rest.is_empty() => break,
            None => return None,
        }
    }
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, k) in key.iter_mut().enumerate() {
        *k = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(key)
}

/// The links in `crypted` (base64), decrypted with `key` (AES-128-CBC, the key as IV too, zero
/// padding): one per line.
pub fn decrypt(crypted: &str, key: &[u8; 16]) -> Option<Vec<String>> {
    use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, KeyIvInit};
    use base64::Engine;
    let cleaned: String = crypted.chars().filter(|c| !c.is_whitespace()).collect();
    let mut data = base64::engine::general_purpose::STANDARD.decode(cleaned.as_bytes()).ok()?;
    if data.is_empty() || data.len() % 16 != 0 {
        return None;
    }
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), key.into()).decrypt_padded_mut::<NoPadding>(&mut data).ok()?;
    let text = String::from_utf8_lossy(plain);
    Some(text.trim_end_matches(['\0', ' ', '\r', '\n']).split(['\r', '\n']).map(|l| l.trim_matches('\0').trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// Refuse a request for another host name (a page rebinding its own name to 127.0.0.1), or
/// once Click'n'Load is off.
fn refused(c: &Cnl, h: &HeaderMap) -> Option<Response> {
    if !c.alive.load(std::sync::atomic::Ordering::SeqCst) {
        return Some(StatusCode::SERVICE_UNAVAILABLE.into_response());
    }
    (!host_ok(h, c.port)).then(|| StatusCode::FORBIDDEN.into_response())
}

fn host_ok(h: &HeaderMap, port: u16) -> bool {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")].iter().any(|ok| host.eq_ignore_ascii_case(ok))
}

async fn jdcheck(State(c): State<Cnl>, h: HeaderMap) -> Response {
    if let Some(r) = refused(&c, &h) {
        return r;
    }
    ([(header::CONTENT_TYPE, "text/javascript")], "jdownloader=true;\nvar version='reIDM';\n").into_response()
}

async fn crossdomain(State(c): State<Cnl>, h: HeaderMap) -> Response {
    if let Some(r) = refused(&c, &h) {
        return r;
    }
    let xml = r#"<?xml version="1.0"?><!DOCTYPE cross-domain-policy SYSTEM "http://www.macromedia.com/xml/dtds/cross-domain-policy.dtd"><cross-domain-policy><allow-access-from domain="*" /></cross-domain-policy>"#;
    ([(header::CONTENT_TYPE, "text/xml")], xml).into_response()
}

async fn hello(State(c): State<Cnl>, h: HeaderMap) -> Response {
    if let Some(r) = refused(&c, &h) {
        return r;
    }
    plain("JDownloader\r\n")
}

async fn add(State(c): State<Cnl>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    if let Some(r) = refused(&c, &h) {
        return r;
    }
    let links = f.get("urls").map(|u| u.split(['\r', '\n']).map(str::to_string).collect()).unwrap_or_default();
    offer(&c, links, &f)
}

async fn add_crypted2(State(c): State<Cnl>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    if let Some(r) = refused(&c, &h) {
        return r;
    }
    let Some(key) = f.get("jk").and_then(|jk| key_of(jk)) else {
        return plain("failed: the key isn't a plain hex literal\r\n");
    };
    match f.get("crypted").and_then(|c| decrypt(c, &key)) {
        Some(links) => offer(&c, links, &f),
        None => plain("failed: the links could not be decrypted\r\n"),
    }
}

async fn add_dlc(State(c): State<Cnl>, h: HeaderMap) -> Response {
    if let Some(r) = refused(&c, &h) {
        return r;
    }
    plain("failed: reIDM does not read DLC containers\r\n")
}

pub fn router(c: Cnl) -> Router {
    Router::new()
        .route("/", get(hello))
        .route("/jdcheck.js", get(jdcheck))
        .route("/crossdomain.xml", get(crossdomain))
        .route("/flash", get(hello))
        .route("/flash/", get(hello))
        .route("/flash/add", post(add))
        .route("/flash/addcrypted2", post(add_crypted2))
        .route("/flash/addcrypted", post(add_dlc))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt(text: &str, key: &[u8; 16]) -> String {
        use aes::cipher::{block_padding::ZeroPadding, BlockEncryptMut, KeyIvInit};
        use base64::Engine;
        let mut buf = text.as_bytes().to_vec();
        let n = buf.len();
        buf.resize(n.div_ceil(16) * 16 + 16, 0);
        let out = cbc::Encryptor::<aes::Aes128>::new(key.into(), key.into()).encrypt_padded_mut::<ZeroPadding>(&mut buf, n).unwrap().to_vec();
        base64::engine::general_purpose::STANDARD.encode(out)
    }

    #[test]
    fn the_key_is_read_from_the_function_never_run() {
        let k = key_of("function f(){ return '31323334353637383930393837363534';}").unwrap();
        assert_eq!(&k, b"1234567890987654");
        assert_eq!(key_of("function f(){return \"3132333435363738\" + '3930393837363534'}").unwrap(), k);
        assert!(key_of("function f(){ return x(); }").is_none(), "anything but literals is refused");
        assert!(key_of("function f(){ return '3132'; }").is_none(), "AES-128 keys only");
        assert!(key_of("function f(){ return 'zz323334353637383930393837363534'; }").is_none());
        assert!(key_of("nothing").is_none());
    }

    #[test]
    fn encrypted_links_come_out_one_per_line() {
        let key = *b"1234567890987654";
        let c = encrypt("https://a.example/1.zip\r\nhttps://b.example/2.zip\n", &key);
        assert_eq!(decrypt(&c, &key).unwrap(), vec!["https://a.example/1.zip", "https://b.example/2.zip"]);
        assert!(decrypt("not base64!!", &key).is_none());
        assert!(decrypt("AAAA", &key).is_none(), "not whole blocks");
    }

    #[test]
    fn links_are_offered_never_downloaded_and_bad_ones_dropped() {
        let c = Cnl { offers: Arc::default(), port: PORT, alive: Arc::new(true.into()) };
        let mut f = HashMap::new();
        f.insert("source".to_string(), "https://links.example/folder/1".to_string());
        f.insert("package".to_string(), "Holiday".to_string());
        let r = offer(&c, vec!["https://a.example/1.zip".into(), "javascript:alert(1)".into(), "https://a.example/1.zip".into(), "magnet:?xt=urn:btih:abc".into()], &f);
        assert_eq!(r.status(), StatusCode::OK);
        let lists = c.offers.lock().unwrap().list();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0]["source"], "Click'n'Load");
        assert_eq!(lists[0]["title"], "Holiday");
        assert_eq!(lists[0]["items"].as_array().unwrap().len(), 2);
        let r = offer(&c, vec!["file:///etc/passwd".into()], &HashMap::new());
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(c.offers.lock().unwrap().count(), 1, "nothing offered from nothing");
    }
}
