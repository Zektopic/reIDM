//! A user name and password saved for a site reach that site and no other.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply, Http};
use reidm_core::{AddOptions, Item, Manager, Request, SettingsPatch, SignIn, Status};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-signin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = Manager::open(&d.join("state"), d.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { retry_wait_secs: Some(1), retries: Some(1), ..Default::default() }).unwrap();
    (m, Dir(d))
}

async fn ended(m: &Manager, id: u64) -> Item {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if matches!(it.status, Status::Done | Status::Failed(_)) {
            return it;
        }
        assert!(Instant::now() < end, "{:?}", it.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn save(m: &Manager, srv: &Http, password: &str) {
    m.update_settings(SettingsPatch { sign_ins: Some(vec![SignIn { site: srv.url("/"), user: "me".into(), password: password.into() }]), ..Default::default() }).unwrap();
}

/// `me:s3cret`, as HTTP sends it.
const RIGHT: &str = "Basic bWU6czNjcmV0";

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_password_opens_its_site() {
    let data = vec![7; 3 << 20];
    let sent = data.clone();
    let srv = http(move |a, _, s| if a.header("authorization") == Some(RIGHT) { ranged(a, s, &sent) } else { reply(s, "401 Unauthorized", "WWW-Authenticate: Basic realm=\"nas\"\r\n", b"") });
    let (m, _d) = manager("right");
    let e = m.add_checked(Request { url: srv.url("/f.bin"), ..Default::default() }, AddOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("wants a user name and password") && e.contains("reidm sign-in"), "{e}");
    save(&m, &srv, "wrong");
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("wants a user name and password")), "{:?}", it.status);
    save(&m, &srv, "s3cret");
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    assert_eq!(it.request.authorization, None, "it isn't copied into the list");
    assert!(!format!("{:?}", m.export_list(true)).contains("s3cret"));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_site_never_gets_it() {
    let other = http(|a, _, s| ranged(a, s, b"elsewhere"));
    let to = other.url("/f.bin");
    let srv = http(move |_, _, s| reply(s, "302 Found", &format!("Location: {to}\r\n"), b""));
    let (m, _d) = manager("redirect");
    save(&m, &srv, "s3cret");
    // Sent on by the site, and asked for directly.
    for url in [srv.url("/f.bin"), other.url("/g.bin")] {
        let id = m.add(Request { url, ..Default::default() }).unwrap();
        assert_eq!(ended(&m, id).await.status, Status::Done);
    }
    assert!(srv.asked.lock().unwrap().iter().all(|a| a.header("authorization") == Some(RIGHT)));
    let asked = other.asked.lock().unwrap();
    assert!(asked.len() >= 4 && asked.iter().all(|a| a.header("authorization").is_none()), "the other port is another site");
}

/// Mirrors that remember a visitor set a cookie and send the request back to the same address.
/// Without it they were asked in circles.
#[tokio::test(flavor = "multi_thread")]
async fn a_cookie_set_on_the_way_is_sent_back() {
    let data = vec![5; 300_000];
    let sent = data.clone();
    let srv = http(move |a, _, s| if a.header("cookie") == Some("own=1; seen=yes") { ranged(a, s, &sent) } else { reply(s, "302 Found", "Set-Cookie: seen=yes; Path=/\r\nLocation: /f.bin\r\n", b"") });
    let (m, _d) = manager("set-cookie");
    let id = m.add(Request { url: srv.url("/f.bin"), cookie: Some("own=1".into()), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    // One that sends it round whatever comes is still given up on.
    let round = http(|_, _, s| reply(s, "302 Found", "Location: /f.bin\r\n", b""));
    let id = m.add(Request { url: round.url("/f.bin"), ..Default::default() }).unwrap();
    assert!(matches!(ended(&m, id).await.status, Status::Failed(e) if e.contains("circles")));
}

/// A redirect put its own address in place of the page's, and sites that check it refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_keeps_the_page_as_the_referrer() {
    let data = vec![6; 300_000];
    let sent = data.clone();
    let files = http(move |a, _, s| if a.header("referer") == Some("http://site.example/") { ranged(a, s, &sent) } else { reply(s, "403 Forbidden", "", b"") });
    let to = files.url("/f.bin");
    let srv = http(move |_, _, s| reply(s, "302 Found", &format!("Location: {to}\r\n"), b""));
    let (m, _d) = manager("referer");
    let id = m.add(Request { url: srv.url("/go?key=secret"), referer: Some("http://site.example/".into()), ..Default::default() }).unwrap();
    assert_eq!(ended(&m, id).await.status, Status::Done);
}

/// A file whose address is good for so many answers only, behind one that gives a new address
/// each time, as release pages and file hosts do.
fn short_lived(data: Vec<u8>, etag: impl Fn(usize) -> &'static str + Send + Sync + 'static) -> Http {
    let (tickets, used) = (std::sync::atomic::AtomicUsize::new(0), std::sync::Mutex::new(std::collections::HashMap::<String, usize>::new()));
    http(move |a, _, s| {
        if a.path == "/start" {
            assert_eq!(a.header("cookie"), Some("origin=1"));
            let n = tickets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return reply(s, "302 Found", &format!("Location: /file?t={n}\r\n"), b"");
        }
        assert_ne!(a.header("cookie"), Some("origin=1; file=1"));
        let n: usize = a.path.rsplit('=').next().unwrap().parse().unwrap();
        let uses = {
            let mut u = used.lock().unwrap();
            let c = u.entry(a.path.clone()).or_default();
            *c += 1;
            *c
        };
        if uses > 2 {
            return reply(s, "403 Forbidden", "", b"");
        }
        // No answer holds more than so much, so that one address never gives all of it.
        let (from, to) = a.range().unwrap_or((0, None));
        let to = to.unwrap_or(usize::MAX).min(data.len() - 1);
        let last = to.min(from + 400_000);
        let head = format!("ETag: \"{}\"\r\nContent-Range: bytes {from}-{to}/{}\r\n", etag(n), data.len());
        use std::io::Write;
        let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n", to - from + 1).as_bytes());
        let _ = s.write_all(&data[from..=last]);
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_lived_address_is_renewed_from_where_the_browser_started() {
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8 ^ (i >> 12) as u8).collect();
    let ask = |srv: &Http| Request { url: srv.url("/file?t=99"), cookie: Some("file=1".into()), origin: Some(reidm_core::Origin { url: srv.url("/start"), cookie: Some("origin=1".into()), referer: None }), filename: Some("f.bin".into()), ..Default::default() };
    let srv = short_lived(data.clone(), |_| "one");
    let (m, _d) = manager("renew");
    m.update_settings(SettingsPatch { connections: Some(1), retries: Some(1), ..Default::default() }).unwrap();
    let id = m.add(ask(&srv)).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data, "the same file, byte for byte");
    assert!(srv.asked.lock().unwrap().iter().filter(|a| a.path == "/start").count() >= 2, "renewed as often as it took");

    // Another file is at the end of it by now: nothing is put together.
    let srv = short_lived(data.clone(), |n| if n == 99 { "one" } else { "two" });
    let id = m.add(ask(&srv)).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("Refresh download address")), "{:?}", it.status);
    assert!(it.downloaded > 0, "and what is here is kept");
    assert!(it.request.url.ends_with("t=99"));
}

/// A password written in the address itself, and a server that sends the request on within itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_password_in_the_address_stays_with_its_site_along_redirects() {
    let data = vec![4; 300_000];
    let sent = data.clone();
    let other = http(|a, _, s| ranged(a, s, b"elsewhere"));
    let away = other.url("/f.bin");
    let srv = http(move |a, _, s| match (a.header("authorization") == Some(RIGHT), a.path.as_str()) {
        (false, _) => reply(s, "401 Unauthorized", "WWW-Authenticate: Basic realm=\"nas\"\r\n", b""),
        (_, "/go") => reply(s, "302 Found", "Location: /f.bin\r\n", b""),
        (_, "/away") => reply(s, "302 Found", &format!("Location: {away}\r\n"), b""),
        _ => ranged(a, s, &sent),
    });
    let (m, _d) = manager("in-address");
    let with = |path: &str| srv.url(path).replace("http://", "http://me:s3cret@");
    let it = ended(&m, m.add(Request { url: with("/go"), ..Default::default() }).unwrap()).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    let it = ended(&m, m.add(Request { url: with("/away"), ..Default::default() }).unwrap()).await;
    assert_eq!(it.status, Status::Done);
    assert!(other.asked.lock().unwrap().iter().all(|a| a.header("authorization").is_none()));
}
