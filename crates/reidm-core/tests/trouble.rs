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

/// Asked for as the browser, a server that finds out it isn't one hangs up or answers 403; under
/// reIDM's own name it gives the file.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_refuses_browsers_is_asked_under_reidms_own_name() {
    for hangs_up in [true, false] {
        let data = vec![8; 3 << 20];
        let sent = data.clone();
        let srv = http(move |a, _, s| match a.header("user-agent") {
            Some(n) if n.starts_with("reIDM/") => ranged(a, s, &sent),
            _ if hangs_up => {}
            _ => reply(s, "403 Forbidden", "", b""),
        });
        let (m, _d) = manager(if hangs_up { "hangs-up" } else { "forbids" });
        let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
        let it = ended(&m, id).await;
        assert_eq!(it.status, Status::Done, "hangs up: {hangs_up}");
        assert!(std::fs::read(&it.path).unwrap() == data);
        assert!(it.request.user_agent.unwrap().starts_with("reIDM/"), "kept, for its next start");
        // A name somebody chose is not changed behind their back.
        let n = srv.count();
        let id = m.add(Request { url: srv.url("/g.bin"), user_agent: Some("Mozilla/5.0 mine".into()), ..Default::default() }).unwrap();
        assert!(matches!(ended(&m, id).await.status, Status::Failed(_)));
        assert!(srv.asked.lock().unwrap()[n..].iter().all(|a| a.header("user-agent") == Some("Mozilla/5.0 mine")));
    }
}

/// Akamai's refusal of whatever isn't a browser: no expired link, so nobody is sent to look for a fresh one.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_everything_but_browsers_is_not_an_expired_link() {
    let srv = http(|_, _, s| reply(s, "403 Forbidden", "Server: AkamaiGHost\r\nContent-Type: text/html\r\n", b"<html>Access Denied</html>"));
    let (m, _dir) = manager("akamai");
    let id = m.add(Request { url: srv.url("/f.exe"), ..Default::default() }).unwrap();
    let Status::Failed(why) = ended(&m, id).await.status else { panic!() };
    assert!(why.contains("to a browser only"), "{why}");
}

/// An answer that doesn't say how long it is, cut off half way by the server or a proxy, ends as
/// a whole one does: the half was called finished.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_unknown_size_cut_short_is_not_called_finished() {

    let data: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
    let sent = data.clone();
    let cut = Arc::new(AtomicBool::new(true));
    let first = cut.clone();
    let srv = http(move |a, _, s| match a.range() {
        Some((from, _)) if from > 0 && from < sent.len() => reply(s, "206 Partial Content", &format!("Content-Range: bytes {from}-{}/{}\r\n", sent.len() - 1, sent.len()), &sent[from..]),
        Some((from, _)) if from > 0 => reply(s, "416 Range Not Satisfiable", "", b""),
        Some(_) => {
            let _ = s.write_all(b"HTTP/1.0 200 OK\r\n\r\n");
        }
        None => {
            let _ = s.write_all(b"HTTP/1.0 200 OK\r\n\r\n");
            let _ = s.write_all(if first.swap(false, Ordering::SeqCst) { &sent[..150_000] } else { &sent });
        }
    });
    let (m, _d) = manager("cut-short");
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data, "whole");
}

/// Some servers pack what nobody asked them to pack, and the installer saved was a gzip file.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_packed_for_the_way_is_unpacked() {

    let plain: Vec<u8> = (0..5_000_000u32).map(|i| ((i.wrapping_mul(2_654_435_761) >> 13) as u8) & 0x3f).collect();
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&plain).unwrap();
    let gz = z.finish().unwrap();
    for ranges in [true, false] {
        let sent = gz.clone();
        let srv = http(move |a, _, s| match a.range().filter(|_| ranges) {
            Some((from, to)) => {
                let to = to.unwrap_or(usize::MAX).min(sent.len() - 1);
                reply(s, "206 Partial Content", &format!("Content-Encoding: gzip\r\nContent-Range: bytes {from}-{to}/{}\r\n", sent.len()), &sent[from..=to]);
            }
            None => reply(s, "200 OK", "Content-Encoding: gzip\r\n", &sent),
        });
        let (m, _d) = manager("packed");
        let get = |f: &str| m.add(Request { url: srv.url(f), ..Default::default() }).unwrap();
        let it = ended(&m, get("/setup.exe")).await;
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == plain, "ranges: {ranges}");
        assert_eq!((it.size, it.downloaded), (Some(plain.len() as u64), plain.len() as u64));
        // A file that is packed by itself, with the same header, as servers often have it.
        let it = ended(&m, get("/a.tar.gz")).await;
        assert!(std::fs::read(&it.path).unwrap() == gz);
    }
    // The header alone doesn't make it so.
    let srv = http(|_, _, s| reply(s, "200 OK", "Content-Encoding: gzip\r\n", b"MZ not packed at all"));
    let (m, _d) = manager("not-packed");
    let it = ended(&m, m.add(Request { url: srv.url("/setup.exe"), ..Default::default() }).unwrap()).await;
    assert_eq!((it.status, std::fs::read(&it.path).unwrap()), (Status::Done, b"MZ not packed at all".to_vec()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_packed_with_brotli_is_unpacked_only_if_it_is() {
    let plain: Vec<u8> = (0..3_000_000u32).map(|i| ((i.wrapping_mul(2_654_435_761) >> 13) as u8) & 0x3f).collect();
    let mut br = Vec::new();
    brotli::BrotliCompress(&mut plain.as_slice(), &mut br, &brotli::enc::BrotliEncoderParams { quality: 1, ..Default::default() }).unwrap();
    // Bytes after its end, few and many; one cut short; one that is something else; next to nothing.
    let more = |n: usize| [br.clone(), vec![7; n]].concat();
    let cases: Vec<(&str, Vec<u8>, &[u8])> = vec![
        ("/setup.exe", br.clone(), &plain),
        ("/bundle.js.br", br.clone(), &br),
        ("/one-more.exe", more(1), &[]),
        ("/more.exe", more(200_000), &[]),
        ("/half.exe", br[..br.len() / 2].to_vec(), &[]),
        ("/other.exe", b"MZ not packed at all".to_vec(), &[]),
        ("/tiny.exe", vec![0x06], &[]),
    ];
    for (name, sent, want) in cases {
        let s = sent.clone();
        let srv = http(move |_, _, c| reply(c, "200 OK", "Content-Encoding: br\r\n", &s));
        let (m, _d) = manager("brotli");
        let it = ended(&m, m.add(Request { url: srv.url(name), ..Default::default() }).unwrap()).await;
        assert_eq!(it.status, Status::Done, "{name}");
        assert!(std::fs::read(&it.path).unwrap() == if want.is_empty() { &sent } else { want }, "{name}");
    }
}

/// "The connection broke off, try again" said nothing to somebody whose server is too old, and
/// reIDM tried again for two hours.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_no_encryption_in_common_is_named_as_such() {
    use std::io::Read;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let _ = s.read(&mut [0; 4096]);
            // A TLS alert, fatal: handshake_failure.
            let _ = s.write_all(&[0x15, 3, 3, 0, 2, 2, 40]);
        }
    });
    let (m, _d) = manager("old-tls");
    let id = m.add(Request { url: format!("https://127.0.0.1:{port}/f.bin"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("with the browser")), "{:?}", it.status);
    assert_eq!(it.retry_at(), None);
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
