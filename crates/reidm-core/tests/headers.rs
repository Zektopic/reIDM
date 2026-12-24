//! The headers of one download: they reach its own host, and no other; what is secret is not told; and
//! changing them in the middle costs nothing that is here.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply};
use reidm_core::headers::{Header, Shown};
use reidm_core::{Item, Manager, Request, SettingsPatch, Status};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-headers-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    (Manager::open(&d.join("state"), d.join("dl"), 4).unwrap(), Dir(d))
}

async fn until(m: &Manager, id: u64, what: impl Fn(&Item) -> bool) -> Item {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if what(&it) {
            return it;
        }
        assert!(Instant::now() < end, "still {:?} at {}", it.status, it.downloaded);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn ended(i: &Item) -> bool {
    matches!(i.status, Status::Done | Status::Failed(_))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_goes_to_its_own_host_and_no_further() {
    let other = http(|_, _, s| reply(s, "200 OK", "", b"elsewhere"));
    let to = format!("Location: http://localhost:{}/there\r\n", other.port);
    let own = http(move |a, _, s| match (a.path.as_str(), a.header("x-api-key")) {
        ("/away", _) => reply(s, "302 Found", &to, b""),
        ("/hop", _) => reply(s, "302 Found", "Location: /f\r\n", b""),
        (_, Some("k1")) => reply(s, "200 OK", "", b"the file"),
        _ => reply(s, "403 Forbidden", "", b""),
    });
    let (m, _d) = manager("host");
    let key = || vec![Header { name: "X-Api-Key".into(), value: "k1".into() }];
    for path in ["/f", "/hop"] {
        let id = m.add(Request { url: own.url(path), headers: key(), ..Default::default() }).unwrap();
        let it = until(&m, id, ended).await;
        assert_eq!(it.status, Status::Done, "{path}");
    }
    let id = m.add(Request { url: own.url("/away"), headers: key(), ..Default::default() }).unwrap();
    assert_eq!(until(&m, id, ended).await.status, Status::Done);
    let seen = other.asked.lock().unwrap().clone();
    assert!(!seen.is_empty() && seen.iter().all(|a| a.header("x-api-key").is_none()), "the other host was given the key");

    // Not told, neither here nor with the list; and gone with the host.
    assert_eq!(m.headers_of(id).unwrap(), [Shown { name: "X-Api-Key".into(), value: None, secret: true }]);
    let mut shown = m.get(id).unwrap().request;
    shown.hide_secrets();
    assert!(shown.headers.is_empty());
    let id = m.add_with(Request { url: own.url("/later"), headers: key(), ..Default::default() }, reidm_core::AddOptions { later: true, ..Default::default() }).unwrap().id;
    m.refresh_address(id, Request { url: format!("http://localhost:{}/f", other.port), ..Default::default() }).await.unwrap();
    assert!(m.headers_of(id).unwrap().is_empty());
    assert!(m.add(Request { url: own.url("/x"), headers: vec![Header { name: "Range".into(), value: "bytes=0-1".into() }], ..Default::default() }).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_download_goes_through_with_pasted_headers() {
    let srv = http(|a, _, s| match a.header("cookie") {
        Some("sid=2") if a.header("x-csrf") == Some("t") => reply(s, "200 OK", "", b"the file"),
        _ => reply(s, "403 Forbidden", "", b""),
    });
    let (m, _d) = manager("paste");
    let id = m.add(Request { url: srv.url("/f"), cookie: Some("sid=1".into()), referer: Some("https://page.example/".into()), ..Default::default() }).unwrap();
    assert!(matches!(until(&m, id, ended).await.status, Status::Failed(_)));
    let e = m.paste_headers(id, "curl 'https://bank.example/x' -b 'sid=9'").unwrap_err().to_string();
    assert!(e.contains("bank.example"), "{e}");
    assert!(m.paste_headers(id, "good morning").is_err());
    assert_eq!(m.paste_headers(id, &format!("curl '{}' -H 'X-Csrf: t' -b 'sid=2' -H 'Range: bytes=5-'", srv.url("/f"))).unwrap(), 2);
    m.resume(id).unwrap();
    assert_eq!(until(&m, id, ended).await.status, Status::Done);
    let shown = m.headers_of(id).unwrap();
    assert_eq!(shown.iter().map(|h| (h.name.as_str(), h.value.as_deref())).collect::<Vec<_>>(), [("Referer", Some("https://page.example/")), ("Cookie", None), ("X-Csrf", None)]);
    // Sent back as they were shown: the secrets stay; one left out goes; a bad one changes nothing.
    m.set_headers(id, shown[1..].to_vec()).unwrap();
    let r = m.get(id).unwrap().request;
    assert_eq!((r.cookie.as_deref(), r.referer, r.headers.len()), (Some("sid=2"), None, 1));
    let mut bad = shown.clone();
    bad.push(Shown { name: "Host".into(), value: Some("evil.example".into()), secret: false });
    assert!(m.set_headers(id, bad).is_err() && m.get(id).unwrap().request.referer.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_download_goes_on_with_the_new_ones() {
    let data: Vec<u8> = (0..6u32 << 20).map(|i| (i % 251) as u8).collect();
    let sent = data.clone();
    let srv = http(move |a, _, s| ranged(a, s, &sent));
    let (m, _d) = manager("running");
    m.update_settings(SettingsPatch { speed_limit: Some(3 << 20), limit_enabled: Some(true), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    until(&m, id, |i| i.downloaded > 1 << 20).await;
    m.set_headers(id, vec![Shown { name: "User-Agent".into(), value: Some("new/1".into()), secret: false }]).unwrap();
    m.update_settings(SettingsPatch { limit_enabled: Some(false), ..Default::default() }).unwrap();
    let it = until(&m, id, ended).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    let asked = srv.asked.lock().unwrap();
    let first = asked.iter().position(|a| a.header("user-agent") == Some("new/1")).expect("asked with the new name");
    assert!(asked[first..].iter().all(|a| a.range().is_some_and(|(from, _)| from > 0)), "it went on from where it was");
}
