//! A download that a server refuses, or that finds no server: what the user is told.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply, Http};
use reidm_core::{AddOptions, Item, Manager, Request, SettingsPatch, Status};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-trouble-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = Manager::open(&d.join("state"), d.join("dl"), 1).unwrap();
    m.update_settings(SettingsPatch { retry_wait_secs: Some(1), retries: Some(1), ..Default::default() }).unwrap();
    (m, Dir(d))
}

async fn until(m: &Manager, id: u64, what: &str, ok: impl Fn(&Item) -> bool) -> Item {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if ok(&it) {
            return it;
        }
        assert!(Instant::now() < end, "timed out: {what}: {:?} {:?}", it.status, it.note);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn ended(m: &Manager, id: u64) -> Item {
    until(m, id, "the end", |i| matches!(i.status, Status::Done | Status::Failed(_))).await
}

/// Sends the first 100,000 bytes of 400,000, then answers `status` to everything.
fn expiring(status: &'static str) -> Http {
    http(move |a, n, s| match a.range() {
        Some((0, Some(0))) if n == 0 => ranged(a, s, &vec![7; 400_000]),
        Some((0, _)) if n == 1 => {
            let _ = s.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-399999/400000\r\nContent-Length: 400000\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(&vec![7; 100_000]);
        }
        _ => reply(s, status, "", b"no"),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_link_says_so_and_what_to_do_and_never_its_key() {
    let srv = expiring("403 Forbidden");
    let (m, _d) = manager("expired");
    let id = m.add(Request { url: srv.url("/f.bin?X-Signature=SECRET"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    let Status::Failed(why) = &it.status else { panic!("{:?}", it.status) };
    assert_eq!(it.downloaded, 100_000);
    assert!(why.contains("the link has expired (HTTP 403)") && why.contains("Refresh download address"), "{why}");
    assert!(!why.contains("SECRET"), "{why}");

    // Handed over by the browser, and refused at once.
    let e = m.add_checked(Request { url: srv.url("/g.bin?X-Signature=SECRET"), ..Default::default() }, AddOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("the site refuses this link (HTTP 403)") && !e.contains("SECRET"), "{e}");
    let e = m.refresh_address(id, Request { url: srv.url("/f.bin?X-Signature=SECRET2"), ..Default::default() }).await.unwrap_err();
    assert!(format!("{e:#}").contains("the new address does not work: the site refuses this link") && !format!("{e:#}").contains("SECRET"), "{e:#}");
}

const FILE: usize = 300_000;

/// A server that is down (it answers 503) while `down` is set, and has a file otherwise.
fn sometimes_down(down: &Arc<AtomicBool>) -> Http {
    let (down, data) = (down.clone(), vec![9; FILE]);
    http(move |a, _, s| if down.load(Ordering::SeqCst) { reply(s, "503 Service Unavailable", "", b"") } else { ranged(a, s, &data) })
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_busy_at_first_is_asked_again() {
    let data = vec![9; FILE];
    let srv = http(move |a, n, s| if n < 2 { reply(s, "503 Service Unavailable", "Retry-After: 2\r\n", b"") } else { ranged(a, s, &data) });
    let (m, _d) = manager("busy");
    m.update_settings(SettingsPatch { retries: Some(5), ..Default::default() }).unwrap();
    let began = Instant::now();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = until(&m, id, "it says so", |i| i.note.is_some()).await;
    assert_eq!((it.status, it.note.as_deref()), (Status::Running, Some("the server is busy (HTTP 503); trying again in 2 s")));
    let it = ended(&m, id).await;
    assert_eq!((it.status, it.note), (Status::Done, None));
    assert!(began.elapsed() >= Duration::from_secs(4), "it asked to be left alone for 2 s, twice");
    assert_eq!(std::fs::read(&it.path).unwrap().len(), FILE);

    // Paused while it waits, it stops at once, and stays so.
    let down = Arc::new(AtomicBool::new(true));
    let srv = sometimes_down(&down);
    let id = m.add(Request { url: srv.url("/g.bin"), ..Default::default() }).unwrap();
    until(&m, id, "it waits", |i| i.note.is_some()).await;
    let began = Instant::now();
    m.pause(id);
    until(&m, id, "it stops", |i| i.status == Status::Paused).await;
    assert!(began.elapsed() < Duration::from_millis(500));
    assert_eq!(m.get(id).unwrap().retry_at(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_says_no_to_is_asked_for_once() {
    let srv = http(|_, _, s| reply(s, "404 Not Found", "", b""));
    let (m, _d) = manager("404");
    m.spawn_scheduler();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("HTTP 404")), "{:?}", it.status);
    assert_eq!(srv.count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_failed_for_a_passing_reason_starts_again_by_itself() {
    let down = Arc::new(AtomicBool::new(true));
    let srv = sometimes_down(&down);
    let (m, _d) = manager("again");
    m.spawn_scheduler();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    // After 1, 5, 15, 30 and 60 minutes; then it has failed.
    for (tries, mins) in [(1, 1), (2, 5), (3, 15), (4, 30), (5, 60)] {
        let it = until(&m, id, "it waits", |i| i.retry_at().is_some() && i.retry.unwrap().tries == tries).await;
        let at = it.retry_at().unwrap();
        assert!((now() + mins * 60 - 5..=now() + mins * 60).contains(&at), "try {tries}: in {} s", at - now());
        assert!(it.note.as_deref().unwrap().starts_with("the server is busy (HTTP 503); trying again at "), "{:?}", it.note);
        assert_eq!(m.retry_due(at - 1), 0, "not before its time");
        assert_eq!(m.retry_due(at), 1);
    }
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("the server is busy")), "{:?}", it.status);

    // Resumed by the user, it has all its tries again, and gets there when the server is back.
    m.resume(id).unwrap();
    let it = until(&m, id, "it waits", |i| i.retry_at().is_some()).await;
    assert_eq!(it.retry.unwrap().tries, 1);
    down.store(false, Ordering::SeqCst);
    m.retry_due(it.retry_at().unwrap());
    let it = ended(&m, id).await;
    assert_eq!((it.status, it.retry), (Status::Done, None));
    assert_eq!(std::fs::read(&it.path).unwrap().len(), FILE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_waiting_to_be_tried_again_is_the_users_to_stop() {
    let srv = sometimes_down(&Arc::new(AtomicBool::new(true)));
    let (m, d) = manager("mine");
    let add = |n: &str| m.add(Request { url: srv.url(n), ..Default::default() }).unwrap();
    // Nobody would start it again: it has failed (as in `reidm get`).
    let id = add("/get.bin");
    assert!(matches!(ended(&m, id).await.status, Status::Failed(_)));

    m.spawn_scheduler();
    let (paused, kept) = (add("/a.bin"), add("/b.bin"));
    for id in [paused, kept] {
        until(&m, id, "it waits", |i| i.retry_at().is_some()).await;
    }
    m.pause(paused);
    let it = m.get(paused).unwrap();
    assert_eq!((it.status, it.note, it.retry), (Status::Paused, None, None));

    m.update_settings(SettingsPatch { retry_failed: Some(false), ..Default::default() }).unwrap();
    let id = add("/off.bin");
    assert!(matches!(ended(&m, id).await.status, Status::Failed(_)), "not with the setting off");

    // The time is kept over a restart.
    let at = m.get(kept).unwrap().retry_at();
    assert!(m.flush());
    let again = Manager::open(&d.0.join("state"), d.0.join("dl"), 1).unwrap();
    assert!(at.is_some() && again.get(kept).unwrap().retry_at() == at);
    assert_eq!(again.get(paused).unwrap().retry_at(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn getting_further_starts_the_count_again() {
    // Every other request breaks off after 50,000 bytes more; the rest are refused.
    let data = vec![3; FILE];
    let n = AtomicUsize::new(0);
    let srv = http(move |a, i, s| {
        let from = a.range().map_or(0, |(f, _)| f);
        if i == 0 {
            return ranged(a, s, &data);
        }
        if !n.fetch_add(1, Ordering::SeqCst).is_multiple_of(3) {
            return reply(s, "500 Internal Server Error", "", b"");
        }
        let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{FILE}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", FILE - 1, FILE - from).as_bytes());
        let _ = s.write_all(&data[from..(from + 50_000).min(FILE)]);
    });
    let (m, _d) = manager("further");
    m.spawn_scheduler();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    for round in 0..5 {
        let it = until(&m, id, "it waits", |i| i.retry_at().is_some()).await;
        assert_eq!(it.retry.unwrap().tries, 1, "round {round}, at {}", it.downloaded);
        m.retry_due(it.retry_at().unwrap());
        until(&m, id, "it runs", |i| i.retry_at().is_none()).await;
    }
    assert_eq!(ended(&m, id).await.status, Status::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_refused_at_the_same_moment_do_not_all_leave() {
    use std::collections::HashMap;
    use std::sync::Mutex;
    // Each of these downloads has two connections. Both ask, and are told "busy" at the same moment,
    // once; each may think that the other goes on.
    let data = vec![4; 2 << 20];
    type Pairs = Mutex<HashMap<String, (usize, Arc<std::sync::Barrier>)>>;
    let pairs: Pairs = Mutex::default();
    let srv = http(move |a, _, s| {
        if a.range() == Some((0, Some(0))) {
            return ranged(a, s, &data);
        }
        let (n, both) = {
            let mut p = pairs.lock().unwrap();
            let e = p.entry(a.path.clone()).or_insert_with(|| (0, Arc::new(std::sync::Barrier::new(2))));
            e.0 += 1;
            (e.0, e.1.clone())
        };
        if n <= 2 {
            both.wait();
            return reply(s, "503 Service Unavailable", "", b"");
        }
        ranged(a, s, &data)
    });
    let (m, _d) = manager("together");
    m.update_settings(SettingsPatch { connections: Some(2), max_concurrent: Some(40), ..Default::default() }).unwrap();
    let ids: Vec<u64> = (0..40).map(|i| m.add(Request { url: srv.url(&format!("/{i}.bin")), ..Default::default() }).unwrap()).collect();
    let mut failed = Vec::new();
    for id in ids {
        if let Status::Failed(e) = ended(&m, id).await.status {
            failed.push(e);
        }
    }
    assert!(failed.is_empty(), "{} of 40 gave up at once: {}", failed.len(), failed[0]);
    assert!(m.host_limits().is_empty(), "both were refused, so it wasn't their number: {:?}", m.host_limits());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_for_some_sites_is_used_for_those_and_no_others() {
    use reidm_core::{Proxy, ProxyMode};
    // What a proxy is asked for has the whole address in its first line.
    let s = http(|a, _, s| ranged(a, s, a.path.as_bytes()));
    let (m, _d) = manager("only");
    let proxy = |only: &[&str], bypass: &[&str]| Proxy {
        mode: ProxyMode::Manual,
        host: "127.0.0.1".into(),
        port: s.port,
        username: Some("me".into()),
        password: Some("p w".into()),
        only: only.iter().map(|s| s.to_string()).collect(),
        bypass: bypass.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    let set = |p: Proxy| m.update_settings(SettingsPatch { proxy: Some(p), ..Default::default() }).unwrap();
    let get = async |url: String| {
        let id = m.add(Request { url, ..Default::default() }).unwrap();
        ended(&m, id).await
    };
    set(proxy(&["https://Blocked.invalid/page", "*.other.invalid", ""], &["direct.blocked.invalid"]));
    assert_eq!(m.settings().proxy.only, ["blocked.invalid", "*.other.invalid"]);

    let it = get("http://cdn.blocked.invalid/a.bin".into()).await;
    assert_eq!((it.status, std::fs::read(&it.path).unwrap()), (Status::Done, b"http://cdn.blocked.invalid/a.bin".to_vec()));
    assert!(s.asked.lock().unwrap().iter().all(|a| a.header("proxy-authorization") == Some("Basic bWU6cCB3")), "with its password");
    let it = get(s.url("/b.bin")).await;
    assert_eq!(std::fs::read(&it.path).unwrap(), b"/b.bin", "not listed: asked directly");
    let n = s.count();
    // Not listed, or excepted: the name is looked up here, and isn't there.
    for u in ["http://notblocked.invalid/c.bin", "http://direct.blocked.invalid/d.bin"] {
        let it = get(u.into()).await;
        assert!(matches!(&it.status, Status::Failed(e) if !e.contains("proxy")), "{u}: {:?}", it.status);
    }
    assert_eq!(s.count(), n, "the proxy was not asked for them");
    // An empty list is every site, as before.
    set(proxy(&[], &[]));
    assert_eq!(get("http://notblocked.invalid/e.bin".into()).await.status, Status::Done);
}
