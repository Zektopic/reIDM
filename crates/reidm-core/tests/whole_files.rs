//! What must hold about a finished file, against servers and folders that make it hard: it is
//! the file the server has, all of it and nothing else; what is here already is not fetched
//! again; and no file that isn't the download's own is ever touched.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply};
use reidm_core::{AddOptions, Checksum, CookieMode, CookiePolicy, Delete, Item, Manager, Outcome, Request, SettingsPatch, Status};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir, PathBuf) {
    let d = std::env::temp_dir().join(format!("reidm-whole-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let dl = d.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    let m = Manager::open(&d.join("state"), dl.clone(), 4).unwrap();
    m.update_settings(SettingsPatch { retry_wait_secs: Some(1), ..Default::default() }).unwrap();
    (m, Dir(d), dl)
}

fn body(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| ((i % 251) as u8).wrapping_add(seed)).collect()
}

async fn ended(m: &Manager, id: u64) -> Item {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if matches!(it.status, Status::Done | Status::Failed(_)) {
            return it;
        }
        assert!(Instant::now() < end, "still {:?} at {}", it.status, it.downloaded);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

const LATER: AddOptions = AddOptions { later: true, refuse_html: false, queue: None, expect_size: None, within_ms: None, if_exists: None };

#[tokio::test(flavor = "multi_thread")]
async fn removing_an_unfinished_download_leaves_another_file_at_its_path() {
    let (m, _d, dl) = manager("notmine");
    let how = if cfg!(target_os = "linux") { [Delete::ForGood, Delete::Trash] } else { [Delete::ForGood, Delete::ForGood] };
    for how in how {
        let id = m.add_with(Request { url: "http://127.0.0.1:9/f.zip".into(), dir: Some(dl.clone()), ..Default::default() }, LATER).unwrap().id;
        let path = m.get(id).unwrap().path;
        // The user fetched it with the browser meanwhile.
        std::fs::write(&path, b"the browser's copy").unwrap();
        m.remove_with(id, how);
        assert_eq!(std::fs::read(&path).ok().as_deref(), Some(&b"the browser's copy"[..]), "{how:?} took a file reIDM never made");
        std::fs::remove_file(&path).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_download_that_could_not_be_moved_is_not_fetched_again() {
    let data = body(400_000, 1);
    let sent = data.clone();
    let srv = http(move |_, _, s| reply(s, "200 OK", "", &sent));
    let (m, _d, dl) = manager("move");
    let id = m.add_with(Request { url: srv.url("/f.bin"), dir: Some(dl.clone()), ..Default::default() }, LATER).unwrap().id;
    // Its folder can't be made: something else has its name.
    std::fs::remove_dir_all(&dl).unwrap();
    std::fs::write(&dl, b"in the way").unwrap();
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(it.status, Status::Failed(_)) && it.downloaded == 400_000, "{:?}", it.status);
    let before = srv.count();
    std::fs::remove_file(&dl).unwrap();
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    assert_eq!(srv.count(), before, "every byte of it was here already");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shorter_second_answer_leaves_nothing_of_the_first() {
    let (long, short) = (body(3 << 20, 1), body(1 << 20, 77));
    let want = short.clone();
    // Made as it is sent, so its length is never said; the first answer breaks off.
    let srv = http(move |a, n, s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
        let data = if a.range().is_some() || n == 1 { &long } else { &short };
        for c in data.chunks(64 << 10) {
            if s.write_all(format!("{:x}\r\n", c.len()).as_bytes()).and_then(|_| s.write_all(c)).and_then(|_| s.write_all(b"\r\n")).is_err() {
                return;
            }
        }
        if n > 1 {
            let _ = s.write_all(b"0\r\n\r\n");
        }
    });
    let (m, _d, dl) = manager("shorter");
    let id = m.add(Request { url: srv.url("/export.csv"), dir: Some(dl), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    let got = std::fs::read(&it.path).unwrap();
    assert_eq!(got.len(), want.len(), "the end of the first answer is still there");
    assert!(got == want);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_range_is_not_an_empty_file() {
    let srv = http(|a, _, s| match a.range() {
        Some(_) => reply(s, "416 Range Not Satisfiable", "Content-Range: bytes */5\r\n", b""),
        None => reply(s, "200 OK", "", b"hello"),
    });
    let (m, _d, dl) = manager("416");
    let id = m.add_checked(Request { url: srv.url("/five.txt"), dir: Some(dl), ..Default::default() }, AddOptions::default()).await.unwrap().id;
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert_eq!(std::fs::read(&it.path).unwrap(), b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_in_place_is_only_checked_after_a_restart() {
    let data = body(300_000, 9);
    let sent = data.clone();
    let srv = http(move |a, _, s| ranged(a, s, &sent));
    let (m, d, dl) = manager("inplace");
    let sum = {
        let p = dl.join("sum");
        std::fs::write(&p, &data).unwrap();
        reidm_core::checksum::of_file(&p, reidm_core::checksum::Algo::Sha256).unwrap()
    };
    // A wrong checksum first, so the list is saved with the file in place and the download not done.
    let wrong = Checksum::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
    let id = m.add(Request { url: srv.url("/big.iso"), dir: Some(dl.clone()), checksum: Some(wrong), ..Default::default() }).unwrap();
    assert!(matches!(ended(&m, id).await.status, Status::Failed(_)));
    assert!(m.flush());
    drop(m);
    // The list as it was saved while the checksum was being worked out, and the PC shut down.
    let list = d.0.join("state/downloads.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&list).unwrap()).unwrap();
    let it = &mut v["items"][id.to_string()];
    it["status"] = serde_json::json!({ "state": "Running" });
    it.as_object_mut().unwrap().remove("checksum_ok");
    it["request"]["checksum"]["value"] = serde_json::json!(sum);
    std::fs::write(&list, serde_json::to_vec(&v).unwrap()).unwrap();

    let m = Manager::open(&d.0.join("state"), dl, 4).unwrap();
    let before = srv.count();
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert_eq!(it.path.file_name().unwrap(), "big.iso", "not a second copy");
    assert_eq!(it.checksum_ok, Some(true));
    assert_eq!(srv.count(), before, "the file was here already");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_ends_while_its_new_address_is_checked_stays_finished() {
    let data = body(300_000, 4);
    let (sent, go, held) = (data.clone(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (go2, held2) = (go.clone(), held.clone());
    let srv = http(move |a, _, s| {
        let wait = |b: &AtomicBool| while !b.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(5)) };
        // The old address sends once the new one has been asked, which answers after that.
        if a.path == "/new.bin" {
            held2.store(true, Ordering::SeqCst);
            wait(&go2);
        } else if a.range() != Some((0, Some(0))) {
            wait(&held2);
        }
        ranged(a, s, &sent);
    });
    let (m, _d, dl) = manager("refresh");
    let id = m.add(Request { url: srv.url("/old.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    let refreshed = tokio::spawn({
        let (m, url) = (m.clone(), srv.url("/new.bin"));
        async move { m.refresh_address(id, Request { url, ..Default::default() }).await }
    });
    assert_eq!(ended(&m, id).await.status, Status::Done);
    go.store(true, Ordering::SeqCst);
    let r = refreshed.await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let it = m.get(id).unwrap();
    assert_eq!(it.status, Status::Done, "it is not begun again");
    assert!(r.unwrap_err().to_string().contains("complete"));
    assert_eq!(std::fs::read_dir(&dl).unwrap().count(), 1, "one file");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_hosts_page_is_not_saved_as_the_file_when_the_debrid_service_cannot_be_asked() {
    use reidm_core::debrid::{Account, Service};
    let srv = http(|a, _, s| match a.path.starts_with("/api") {
        true => reply(s, "500 Internal Server Error", "", b""),
        false => reply(s, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", b"<html>wait 60 seconds</html>"),
    });
    let (m, _d, dl) = manager("debrid");
    m.update_settings(SettingsPatch { debrid: Some(vec![Account { service: Service::RealDebrid, token: "t".into(), enabled: true, endpoint: Some(srv.url("/api")) }]), ..Default::default() }).unwrap();
    let r = |path: &str| Request { url: srv.url(path), dir: Some(dl.clone()), ..Default::default() };
    let first = m.add(r("/abcdef")).unwrap();
    // The same when the address was looked at on being added.
    let second = m.add_checked(r("/ghijkl"), AddOptions::default()).await.unwrap().id;
    for id in [first, second] {
        let it = ended(&m, id).await;
        let Status::Failed(why) = &it.status else { panic!("{:?}: the page was saved as {}", it.status, it.path.display()) };
        assert!(why.contains("Real-Debrid") && why.contains("web page"), "{why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_busy_for_a_moment_is_not_held_to_one_connection() {
    let data = body(4 << 20, 6);
    let sent = data.clone();
    let start = Instant::now();
    let srv = http(move |a, n, s| {
        // The look at the address is answered; then a second of "busy" for everyone.
        if n > 0 && start.elapsed() < Duration::from_millis(1200) {
            reply(s, "503 Service Unavailable", "", b"");
        } else {
            ranged(a, s, &sent);
        }
    });
    let (m, _d, dl) = manager("busy");
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    assert!(m.host_limits().is_empty(), "nothing was learnt from it: {:?}", m.host_limits());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_address_elsewhere_is_not_sent_the_old_ones_cookies() {
    let data = body(50_000, 8);
    let sent = data.clone();
    let srv = http(move |a, _, s| ranged(a, s, &sent));
    let (m, _d, dl) = manager("elsewhere");
    let secret = Request { url: srv.url("/a.bin"), dir: Some(dl), cookie: Some("session=1".into()), authorization: Some("Bearer t".into()), referer: Some("http://page.example/".into()), ..Default::default() };
    let id = m.add_with(secret, LATER).unwrap().id;
    // The same server by another name, so another site to a browser.
    m.refresh_address(id, Request { url: srv.url("/b.bin").replace("127.0.0.1", "localhost"), ..Default::default() }).await.unwrap();
    assert_eq!(ended(&m, id).await.status, Status::Done);
    let asked = srv.asked.lock().unwrap().clone();
    assert!(!asked.is_empty());
    for a in asked {
        assert_eq!((a.header("cookie"), a.header("authorization")), (None, None), "{}", a.path);
        assert_eq!(a.header("referer"), Some("http://page.example/"), "the page it was on is no secret, and often needed");
    }
    // On the same site they stay, as before.
    let (m, _d, dl) = manager("samesite");
    let id = m.add_with(Request { url: srv.url("/c.bin"), dir: Some(dl), cookie: Some("session=1".into()), ..Default::default() }, LATER).unwrap().id;
    srv.asked.lock().unwrap().clear();
    m.refresh_address(id, Request { url: srv.url("/d.bin"), ..Default::default() }).await.unwrap();
    assert_eq!(ended(&m, id).await.status, Status::Done);
    assert!(srv.asked.lock().unwrap().iter().all(|a| a.header("cookie") == Some("session=1")));
    // The setting that keeps the browser's cookies from a site holds for a refreshed address too.
    m.update_settings(SettingsPatch { browser_cookies: Some(CookiePolicy { mode: CookieMode::None, ..Default::default() }), ..Default::default() }).unwrap();
    let id = m.add_with(Request { url: srv.url("/e.bin"), ..Default::default() }, LATER).unwrap().id;
    srv.asked.lock().unwrap().clear();
    m.refresh_address(id, Request { url: srv.url("/f.bin"), cookie: Some("session=2".into()), ..Default::default() }).await.unwrap();
    assert!(srv.asked.lock().unwrap().iter().all(|a| a.header("cookie").is_none()));
}

/// One file at any address, with an `ETag`, which the test can change or put behind a sign-in.
struct Shelf(Arc<Mutex<(Vec<u8>, String, bool)>>);

impl Shelf {
    fn open(data: Vec<u8>, etag: &str) -> (Shelf, http_server::Http) {
        let now = Arc::new(Mutex::new((data, etag.to_string(), true)));
        let seen = now.clone();
        let srv = http(move |a, _, s| {
            let (data, etag, open) = seen.lock().unwrap().clone();
            if !open {
                return reply(s, "403 Forbidden", "", b"sign in");
            }
            let etag = format!("ETag: \"{etag}\"\r\n");
            match a.range() {
                Some((from, to)) => {
                    let to = to.unwrap_or(usize::MAX).min(data.len() - 1);
                    reply(s, "206 Partial Content", &format!("{etag}Content-Range: bytes {from}-{to}/{}\r\n", data.len()), &data[from..=to]);
                }
                None => reply(s, "200 OK", &etag, &data),
            }
        });
        (Shelf(now), srv)
    }

    fn put(&self, data: Vec<u8>, etag: &str) {
        *self.0.lock().unwrap() = (data, etag.to_string(), true);
    }

    fn sign_in_needed(&self, needed: bool) {
        self.0.lock().unwrap().2 = !needed;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_version_at_a_known_address_is_not_already_downloaded() {
    let (old, new) = (body(5000, 1), body(5000, 2));
    let (shelf, srv) = Shelf::open(old.clone(), "v1");
    let (m, _d, dl) = manager("version");
    let ask = || Request { url: srv.url("/export.csv"), dir: Some(dl.clone()), cookie: Some("s=1".into()), ..Default::default() };
    let first = m.add_checked(ask(), AddOptions::default()).await.unwrap();
    assert_eq!(first.outcome, Outcome::New);
    let first = ended(&m, first.id).await;
    // Unchanged: it is here already.
    assert_eq!(m.add_checked(ask(), AddOptions::default()).await.unwrap().outcome, Outcome::AlreadyComplete);
    // Changed, though of the same length: another download, and the old file stays.
    shelf.put(new.clone(), "v2");
    let second = m.add_checked(ask(), AddOptions::default()).await.unwrap();
    assert_eq!(second.outcome, Outcome::New, "the browser would throw the new version away");
    let second = ended(&m, second.id).await;
    assert_eq!(second.status, Status::Done);
    assert!(std::fs::read(&second.path).unwrap() == new && std::fs::read(&first.path).unwrap() == old);
    // And that one is the one that is here from now on.
    let again = m.add_checked(ask(), AddOptions::default()).await.unwrap();
    assert_eq!((again.id, again.outcome), (second.id, Outcome::AlreadyComplete));
    // One whose file is gone is fetched again in its own row, as ever.
    std::fs::remove_file(&second.path).unwrap();
    let again = m.add_checked(ask(), AddOptions::default()).await.unwrap();
    assert_eq!((again.id, again.outcome), (second.id, Outcome::Existing));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_failed_is_only_taken_again_when_it_can_be_fetched() {
    let data = body(5000, 1);
    let (shelf, srv) = Shelf::open(data.clone(), "v1");
    shelf.sign_in_needed(true);
    let (m, _d, dl) = manager("failing");
    m.update_settings(SettingsPatch { retries: Some(1), ..Default::default() }).unwrap();
    let ask = || Request { url: srv.url("/f.bin"), dir: Some(dl.clone()), ..Default::default() };
    let id = m.add(ask()).unwrap();
    assert!(matches!(ended(&m, id).await.status, Status::Failed(_)));
    let e = m.add_checked(ask(), AddOptions::default()).await.expect_err("the browser, which may be able to fetch it, keeps it");
    assert!(format!("{e:#}").contains("403"), "{e:#}");
    assert!(matches!(m.get(id).unwrap().status, Status::Failed(_)));
    shelf.sign_in_needed(false);
    let r = m.add_checked(ask(), AddOptions::default()).await.unwrap();
    assert_eq!((r.id, r.outcome), (id, Outcome::Existing));
    assert_eq!(ended(&m, id).await.status, Status::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_another_size_than_the_browsers_is_refused() {
    let (_shelf, srv) = Shelf::open(body(5000, 1), "v1");
    let (m, _d, dl) = manager("size");
    let ask = || Request { url: srv.url("/report.pdf"), dir: Some(dl.clone()), ..Default::default() };
    let e = m.add_checked(ask(), AddOptions { expect_size: Some(812_345), ..Default::default() }).await.expect_err("an error page, most likely");
    assert!(e.to_string().contains("5000") && e.to_string().contains("812345"), "{e:#}");
    assert!(m.list().is_empty());
    let r = m.add_checked(ask(), AddOptions { expect_size: Some(5000), ..Default::default() }).await.unwrap();
    assert_eq!(ended(&m, r.id).await.status, Status::Done);
}

// ── names ────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_file_gets_the_name_the_server_gives_it_and_the_type_it_has() {
    // The path, what the server says of the file there, and the name it is to have.
    let cases: [(&str, &[u8], &str); 8] = [
        ("/get?id=1", "Content-Disposition: attachment; filename=\"résumé.pdf\"\r\n".as_bytes(), "résumé.pdf"),
        ("/get?id=2", b"Content-Disposition: attachment; filename=\"caf\xe9.pdf\"\r\n", "café.pdf"),
        ("/get?id=3", b"Content-Disposition: attachment; filename=\"a%20b.zip\"\r\n", "a b.zip"),
        ("/get?id=4", b"Content-Disposition: attachment; filename=\"report\"\r\nContent-Type: application/pdf; charset=binary\r\n", "report.pdf"),
        ("/latest", b"Content-Type: audio/ogg\r\n", "latest.ogg"),
        ("/download.php?id=5", b"Content-Type: application/pdf\r\n", "download.pdf"),
        ("/data", b"Content-Type: application/octet-stream\r\n", "data"),
        ("/setup.v2", b"Content-Type: application/zip\r\n", "setup.v2"),
    ];
    let srv = http(move |a, _, s| {
        let head = cases.iter().find(|(p, ..)| *p == a.path.trim_end_matches("&mine")).unwrap().1;
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n");
        let _ = s.write_all(head);
        let _ = s.write_all(b"\r\nok");
    });
    // Pasted (asked about when it runs), and handed over with a check.
    for checked in [false, true] {
        let (m, _d, dl) = manager(if checked { "names-checked" } else { "names" });
        for (path, _, name) in cases {
            let req = Request { url: srv.url(path), ..Default::default() };
            let id = if checked { m.add_checked(req, AddOptions::default()).await.unwrap().id } else { m.add(req).unwrap() };
            let it = ended(&m, id).await;
            assert_eq!(it.status, Status::Done);
            assert_eq!(it.path.file_name().unwrap().to_str().unwrap(), name, "{path}, checked: {checked}");
            // In its type's folder, as if the address had said so.
            assert_eq!(it.path.parent().unwrap(), m.settings().folder_for(name), "{path}");
        }
        // A name somebody chose stays as it is.
        let id = m.add(Request { url: srv.url("/get?id=4&mine"), filename: Some("mine".into()), dir: Some(dl), ..Default::default() }).unwrap();
        assert_eq!(ended(&m, id).await.path.file_name().unwrap(), "mine");
    }
}
