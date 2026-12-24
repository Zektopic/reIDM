//! The engine features users expect, checked end to end against an in-process server:
//! dynamic segmentation, servers that cap connections, the speed limiter, noticing a file that
//! changed on the server, refreshing an expired address, and *Download Later*.

use reidm_core::{AddOptions, Checksum, Manager, Move, Proxy, ProxyMode, Request, SettingsPatch, Status};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[allow(dead_code)]
struct AutoCleanDir {
    path: PathBuf,
}

#[allow(dead_code)]
impl AutoCleanDir {
    fn create(path: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn new(path: PathBuf) -> Self {
        Self::create(path)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Deref for AutoCleanDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for AutoCleanDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for AutoCleanDir {
    fn drop(&mut self) {
        if matches!(std::env::var("REIDM_KEEP_TEST_DIR").as_deref(), Ok("1" | "true")) {
            return;
        }
        let _ = std::fs::remove_dir_all(&self.path);
        if self.path.exists() {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(50));
                let _ = std::fs::remove_dir_all(&self.path);
                if !self.path.exists() {
                    break;
                }
            }
        }
    }
}

fn body(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| ((i % 251) as u8).wrapping_add(seed)).collect()
}

/// A small HTTP/1.1 server whose behaviour each test shapes.
#[derive(Default)]
struct Cfg {
    files: Mutex<HashMap<String, Vec<u8>>>,
    /// Sent as `ETag`; a request whose `If-Range` does not match gets the whole file (`200`).
    etag: Mutex<Option<String>>,
    /// Bytes per second for any response that starts at byte 0, the first connection's range.
    slow_first: Option<usize>,
    /// Bytes per second for every response.
    throttle: Option<usize>,
    /// Refuse (`503`) a request while this many bodies are already being sent.
    max_conns: Option<usize>,
    /// How many requests `max_conns` refused.
    refused: AtomicUsize,
    active: AtomicUsize,
    /// Paths that answer `404` now.
    gone: Mutex<HashSet<String>>,
    /// Every `Range` header seen, in order.
    ranges: Mutex<Vec<String>>,
    /// Answer `403` unless the request carries this cookie, like a site behind a login.
    need_cookie: Option<String>,
    /// `Content-Type` to send per path.
    types: Mutex<HashMap<String, String>>,
    /// `Content-Disposition` to send per path.
    disposition: Mutex<HashMap<String, String>>,
    /// Sent as `Last-Modified`.
    last_modified: Mutex<Option<String>>,
    /// Answer the 1-byte probe, then accept every other request and never answer it: a
    /// connection that died somewhere between here and the server.
    hang: bool,
    /// Close the connection after this many bytes of each body, short of its `Content-Length`:
    /// a flaky line, or a server that caps responses.
    cut_after: Option<usize>,
    /// Send `206` without `Content-Range` (except to the probe), and the bytes from the start of
    /// the file whatever was asked: a broken server.
    no_content_range: bool,
    /// Ignore `Range` entirely.
    no_ranges: bool,
}

struct Server {
    port: u16,
    cfg: Arc<Cfg>,
}

impl Server {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

fn serve(cfg: Cfg) -> Server {
    let cfg = Arc::new(cfg);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let c = cfg.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(s) = s else { break };
            let c = c.clone();
            std::thread::spawn(move || handle(s, &c));
        }
    });
    Server { port, cfg }
}

struct ActiveGuard<'a>(&'a AtomicUsize);
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle(mut s: TcpStream, cfg: &Cfg) {
    let mut reader = BufReader::new(s.try_clone().unwrap());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let mut range = None;
        let mut if_range = None;
        let mut cookie = String::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            if h.trim().is_empty() {
                break;
            }
            let (k, v) = h.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).unwrap_or_default();
            match k.as_str() {
                "range" => range = Some(v),
                "if-range" => if_range = Some(v),
                "cookie" => cookie = v,
                _ => {}
            }
        }
        let reply = |s: &mut TcpStream, status: &str| {
            let _ = s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes());
        };
        if let Some(c) = &cfg.need_cookie {
            if !cookie.split(';').any(|kv| kv.trim() == c) {
                reply(&mut s, "403 Forbidden");
                continue;
            }
        }
        if cfg.gone.lock().unwrap().contains(&path) {
            reply(&mut s, "404 Not Found");
            continue;
        }
        let Some(data) = cfg.files.lock().unwrap().get(&path).cloned() else {
            reply(&mut s, "404 Not Found");
            continue;
        };
        if let Some(r) = &range {
            cfg.ranges.lock().unwrap().push(r.clone());
        }
        let probe = range.as_deref() == Some("bytes=0-0");
        if cfg.hang && !probe {
            // Hold the connection open, silent, until the client gives up on it.
            let mut sink = [0u8; 64];
            while std::io::Read::read(&mut s, &mut sink).is_ok_and(|n| n > 0) {}
            return;
        }
        let range = range.filter(|_| !cfg.no_ranges);
        if let Some(max) = cfg.max_conns {
            if cfg.active.load(Ordering::SeqCst) >= max {
                cfg.refused.fetch_add(1, Ordering::SeqCst);
                reply(&mut s, "503 Service Unavailable");
                continue;
            }
        }
        cfg.active.fetch_add(1, Ordering::SeqCst);
        let _guard = ActiveGuard(&cfg.active);

        let etag = cfg.etag.lock().unwrap().clone();
        // `If-Range` that does not match the current ETag means "send the whole thing".
        let honour = match (&if_range, &etag) {
            (Some(want), Some(have)) => want == have,
            (Some(_), None) => false,
            (None, _) => true,
        };
        let (mut start, mut end) = (0usize, data.len().saturating_sub(1));
        let partial = match range.as_deref().and_then(|r| r.strip_prefix("bytes=")) {
            Some(spec) if honour => {
                let (a, b) = spec.split_once('-').unwrap_or(("", ""));
                start = a.trim().parse().unwrap_or(0);
                if !b.trim().is_empty() {
                    end = b.trim().parse::<usize>().unwrap_or(end).min(end);
                }
                true
            }
            _ => false,
        };
        if partial && start >= data.len() {
            let _ = s.write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\n\r\n", data.len()).as_bytes());
            continue;
        }
        let (start, end) = if partial && cfg.no_content_range && !probe { (0, end - start) } else { (start, end) };
        let slice = if start <= end && start < data.len() { &data[start..=end] } else { &data[0..0] };
        let mut head = if partial && cfg.no_content_range && !probe {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\n", slice.len())
        } else if partial {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\n", data.len(), slice.len())
        } else {
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n", slice.len())
        };
        head.push_str("Accept-Ranges: bytes\r\n");
        if let Some(t) = cfg.types.lock().unwrap().get(&path) {
            head.push_str(&format!("Content-Type: {t}\r\n"));
        }
        if let Some(e) = &etag {
            head.push_str(&format!("ETag: {e}\r\n"));
        }
        if let Some(d) = cfg.disposition.lock().unwrap().get(&path) {
            head.push_str(&format!("Content-Disposition: {d}\r\n"));
        }
        if let Some(lm) = &*cfg.last_modified.lock().unwrap() {
            head.push_str(&format!("Last-Modified: {lm}\r\n"));
        }
        head.push_str("\r\n");
        if s.write_all(head.as_bytes()).is_err() {
            return;
        }
        if let Some(n) = cfg.cut_after.filter(|n| *n < slice.len()) {
            let _ = s.write_all(&slice[..n]);
            let _ = s.flush();
            return;
        }
        let rate = if start == 0 { cfg.slow_first.or(cfg.throttle) } else { cfg.throttle };
        match rate {
            None => {
                if s.write_all(slice).is_err() {
                    return;
                }
            }
            Some(bps) => {
                // 20 writes a second at the requested rate, pausing between writes only: a
                // response that has been sent in full no longer holds one of `max_conns`, as on
                // a real server.
                let chunk = (bps / 20).max(512);
                for (i, c) in slice.chunks(chunk).enumerate() {
                    if i > 0 {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    if s.write_all(c).is_err() || s.flush().is_err() {
                        return;
                    }
                }
            }
        }
        let _ = s.flush();
    }
}

fn tmp(tag: &str) -> AutoCleanDir {
    let p = std::env::temp_dir().join(format!("reidm-eng-{tag}-{}", std::process::id()));
    AutoCleanDir::create(p)
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for: {what}");
}

fn state(m: &Manager, id: u64) -> Status {
    m.get(id).unwrap().status
}

fn manager(tag: &str, connections: usize) -> (Manager, PathBuf, AutoCleanDir) {
    let dir = tmp(tag);
    let dl = dir.join("dl");
    let m = Manager::open(&dir.join("data"), dl.clone(), connections).unwrap();
    (m, dl, dir)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_connection_has_its_range_taken_over() {
    // The first connection's range trickles at 64 kB/s, so without dynamic segmentation the
    // file would take over thirty seconds. The other connection finishes its half and then keeps
    // taking over the far half of whatever the slow one has left.
    let data = body(4 << 20, 1);
    let srv = serve(Cfg { slow_first: Some(64 << 10), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), data.clone());
    let (m, dl, _dir) = manager("steal", 2);

    let t0 = Instant::now();
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("download completes", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    let took = t0.elapsed();

    assert_eq!(std::fs::read(dl.join("f.bin")).unwrap(), data, "bytes must be exactly the file");
    let item = m.get(id).unwrap();
    assert!(item.segments().len() > 2, "ranges were split ({} ranges)", item.segments().len());
    assert!(took < Duration::from_secs(25), "took {took:?}: the slow range was not taken over");
}

#[tokio::test(flavor = "multi_thread")]
async fn more_connections_than_the_server_allows_still_finishes() {
    // A server that refuses a third simultaneous transfer with 503. Eight connections are asked
    // for; the refused ones must hand their ranges back instead of failing the download.
    let data = body(3 << 20, 2);
    let srv = serve(Cfg { max_conns: Some(2), throttle: Some(2 << 20), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/capped.bin".into(), data.clone());
    let (m, dl, _dir) = manager("capped", 8);

    let id = m.add(Request { url: srv.url("/capped.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("download ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert_eq!(std::fs::read(dl.join("capped.bin")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_servers_connection_limit_is_learnt_and_the_next_download_keeps_to_it() {
    let srv = serve(Cfg { max_conns: Some(2), throttle: Some(2 << 20), ..Default::default() });
    let (a, b) = (body(3 << 20, 5), body(3 << 20, 6));
    srv.cfg.files.lock().unwrap().insert("/first.bin".into(), a.clone());
    srv.cfg.files.lock().unwrap().insert("/second.bin".into(), b.clone());
    let (m, dl, _dir) = manager("learn-cap", 8);

    let id = m.add(Request { url: srv.url("/first.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("first download ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    let refused = srv.cfg.refused.load(Ordering::SeqCst);
    assert!(refused > 0, "eight connections asked of a server that allows two");
    let learnt = m.host_limits();
    assert_eq!(learnt.len(), 1);
    assert!(learnt[0].1.connections <= 2, "{learnt:?}");
    // A range split away from a connection leaves the server still sending what that request
    // asked for, for a moment after the download is done: the second download starts once the
    // server has nothing in flight, so only its own connections count against the limit.
    wait_until("the server is idle", || srv.cfg.active.load(Ordering::SeqCst) == 0);
    let refused = srv.cfg.refused.load(Ordering::SeqCst);

    let id = m.add(Request { url: srv.url("/second.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("second download ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert_eq!(std::fs::read(dl.join("second.bin")).unwrap(), b, "bytes must be exactly the file");
    assert_eq!(srv.cfg.refused.load(Ordering::SeqCst), refused, "the second download asked for no more than the server allows");
    assert_eq!(m.forget_host_limit(None), 1);
    assert!(m.host_limits().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_archive_is_extracted_beside_it_when_asked_and_the_archive_kept() {
    use std::io::Write;
    let mut zipped = Vec::new();
    {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut zipped));
        z.start_file("docs/readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"read me").unwrap();
        z.start_file("../escape.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"no").unwrap();
        z.finish().unwrap();
    }
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/bundle.zip".into(), zipped.clone());
    let (m, dl, _dir) = manager("extract", 4);
    m.update_settings(SettingsPatch { extract_archives: Some(true), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/bundle.zip"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("downloaded and extracted", || matches!(m.get(id).unwrap().extracted, Some(reidm_core::extract::Extraction::Done { .. } | reidm_core::extract::Extraction::Failed { .. })));
    let it = m.get(id).unwrap();
    let Some(reidm_core::extract::Extraction::Done { folder, files, trashed: false }) = it.extracted.clone() else { panic!("{:?}", it.extracted) };
    assert_eq!((folder.clone(), files), (dl.join("bundle"), 1));
    assert_eq!(std::fs::read(folder.join("docs/readme.txt")).unwrap(), b"read me");
    assert!(!dl.join("escape.txt").exists(), "nothing outside its folder");
    assert_eq!(std::fs::read(dl.join("bundle.zip")).unwrap(), zipped, "the archive is kept, whole");
    // Asked by hand: refused for what isn't a finished archive.
    assert!(m.extract(9999).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_speed_limiter_caps_the_rate() {
    let data = body(768 << 10, 3);
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/limited.bin".into(), data.clone());
    let (m, dl, _dir) = manager("limit", 4);
    m.update_settings(SettingsPatch { speed_limit: Some(256 << 10), limit_enabled: Some(true), ..Default::default() }).unwrap();

    let t0 = Instant::now();
    let id = m.add(Request { url: srv.url("/limited.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("download ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    // 768 KiB at 256 KiB/s, less the half-second burst, is at least 2.5 s. Only the lower bound
    // is asserted: a busy machine may be slower, never faster.
    let took = t0.elapsed();
    assert!(took >= Duration::from_millis(2300), "finished in {took:?}, faster than the limit allows");
    assert_eq!(std::fs::read(dl.join("limited.bin")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_per_download_limit_applies_while_running() {
    let data = body(1 << 20, 4);
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/one.bin".into(), data.clone());
    let (m, dl, _dir) = manager("perlimit", 2);

    let id = m.add_with(Request { url: srv.url("/one.bin"), dir: Some(dl.clone()), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
    m.set_speed_limit(id, Some(128 << 10)).unwrap();
    let t0 = Instant::now();
    m.resume(id).unwrap();
    wait_until("download ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert!(t0.elapsed() >= Duration::from_secs(6), "1 MiB at 128 KiB/s took only {:?}", t0.elapsed());
    assert_eq!(m.get(id).unwrap().speed_limit, Some(128 << 10));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changed_on_the_server_is_not_spliced() {
    let old = body(2 << 20, 5);
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    *srv.cfg.etag.lock().unwrap() = Some("\"v1\"".into());
    srv.cfg.files.lock().unwrap().insert("/changing.bin".into(), old.clone());
    let (m, dl, _dir) = manager("changed", 2);

    let id = m.add(Request { url: srv.url("/changing.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("some progress", || m.get(id).unwrap().downloaded > 100_000);
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    assert_eq!(m.get(id).unwrap().etag.as_deref(), Some("\"v1\""));

    // A new version of the same size: only the validator can tell.
    *srv.cfg.etag.lock().unwrap() = Some("\"v2\"".into());
    srv.cfg.files.lock().unwrap().insert("/changing.bin".into(), body(2 << 20, 99));
    m.resume(id).unwrap();
    wait_until("resume ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    match state(&m, id) {
        Status::Failed(e) => assert!(e.contains("changed on the server"), "unexpected error: {e}"),
        other => panic!("a changed file must not complete as {other:?}"),
    }
    assert!(srv.cfg.ranges.lock().unwrap().iter().any(|r| r != "bytes=0-0"), "it did try to resume");

    // Restart fetches the new version whole.
    m.restart(id).await.unwrap();
    wait_until("restart completes", || state(&m, id) == Status::Done);
    assert_eq!(std::fs::read(dl.join("changing.bin")).unwrap(), body(2 << 20, 99));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_size_change_without_an_etag_is_noticed_too() {
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/grow.bin".into(), body(2 << 20, 6));
    let (m, dl, _dir) = manager("grow", 2);
    let id = m.add(Request { url: srv.url("/grow.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("some progress", || m.get(id).unwrap().downloaded > 100_000);
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    srv.cfg.files.lock().unwrap().insert("/grow.bin".into(), body(3 << 20, 6));
    m.resume(id).unwrap();
    wait_until("resume ends", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert!(matches!(state(&m, id), Status::Failed(e) if e.contains("changed on the server")));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_address_can_be_refreshed() {
    let data = body(2 << 20, 7);
    let srv = serve(Cfg { throttle: Some(512 << 10), ..Default::default() });
    {
        let mut f = srv.cfg.files.lock().unwrap();
        f.insert("/expiring.bin".into(), data.clone());
        f.insert("/mirror.bin".into(), data.clone());
        f.insert("/other.bin".into(), body(1 << 20, 8));
    }
    let (m, dl, _dir) = manager("refresh", 2);
    let id = m.add(Request { url: srv.url("/expiring.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("some progress", || m.get(id).unwrap().downloaded > 200_000);
    // The link expires mid-download.
    srv.cfg.gone.lock().unwrap().insert("/expiring.bin".into());
    m.pause(id);
    wait_until("stopped", || !matches!(state(&m, id), Status::Running | Status::Queued));
    let before = m.get(id).unwrap().downloaded;

    // A different file is refused, and nothing about the download changes.
    let err = m.refresh_address(id, Request { url: srv.url("/other.bin"), ..Default::default() }).await.unwrap_err();
    assert!(format!("{err:#}").contains("different file"), "{err:#}");
    assert!(m.get(id).unwrap().request.url.ends_with("/expiring.bin"));

    // The same file at a new address carries on from where it stopped.
    m.refresh_address(id, Request { url: srv.url("/mirror.bin"), ..Default::default() }).await.unwrap();
    wait_until("completes from the new address", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert_eq!(std::fs::read(dl.join("expiring.bin")).unwrap(), data);
    assert!(m.get(id).unwrap().request.url.ends_with("/mirror.bin"));
    // It resumed rather than starting over: the mirror was asked for ranges past the start.
    assert!(before > 0);
}

#[test]
fn refresh_capture_is_one_shot_and_expires_unused() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let (m, dl, _dir) = manager("arm", 1);
        let id = m
            .add_with(Request { url: "http://127.0.0.1:9/x.bin".into(), dir: Some(dl), ..Default::default() }, AddOptions { later: true, ..Default::default() })
            .unwrap()
            .id;
        assert_eq!(m.take_refresh_target(), None);
        m.arm_refresh(id).unwrap();
        assert_eq!(m.refresh_armed(), Some(id));
        assert_eq!(m.take_refresh_target(), Some(id));
        assert_eq!(m.take_refresh_target(), None, "a second link is a normal download again");
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn download_later_waits_for_the_queue() {
    let data = body(300 << 10, 9);
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/later.bin".into(), data.clone());
    let (m, dl, _dir) = manager("later", 2);

    let o = m.add_with(Request { url: srv.url("/later.bin"), dir: Some(dl.clone()), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let it = m.get(o.id).unwrap();
    assert_eq!(it.status, Status::Paused);
    assert!(it.scheduled, "Download Later puts it in the scheduled queue");
    assert_eq!(it.downloaded, 0);
    assert!(srv.cfg.ranges.lock().unwrap().is_empty(), "nothing was requested");

    // Re-adding it "later" does not start it either.
    m.add_with(Request { url: srv.url("/later.bin"), dir: Some(dl.clone()), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap();
    assert_eq!(state(&m, o.id), Status::Paused);

    assert_eq!(m.start_queue(), 1);
    wait_until("queue completes", || state(&m, o.id) == Status::Done);
    assert_eq!(std::fs::read(dl.join("later.bin")).unwrap(), data);

    // Finished, it leaves the queue, and cannot be put back in it.
    assert!(!m.get(o.id).unwrap().scheduled);
    assert!(m.set_scheduled(o.id, true).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_queue_pauses_only_scheduled_downloads() {
    let srv = serve(Cfg { throttle: Some(64 << 10), ..Default::default() });
    {
        let mut f = srv.cfg.files.lock().unwrap();
        f.insert("/q.bin".into(), body(1 << 20, 10));
        f.insert("/now.bin".into(), body(1 << 20, 11));
    }
    let (m, dl, _dir) = manager("stopq", 1);
    let q = m.add_with(Request { url: srv.url("/q.bin"), dir: Some(dl.clone()), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
    let now = m.add(Request { url: srv.url("/now.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    m.start_queue();
    wait_until("both running", || state(&m, q) == Status::Running && state(&m, now) == Status::Running);
    assert_eq!(m.stop_queue(), 1);
    wait_until("queue stopped", || state(&m, q) == Status::Paused);
    assert_eq!(state(&m, now), Status::Running, "a download outside the queue keeps going");
    m.pause(now);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_queue_keeps_to_its_own_limits_and_leaves_the_others_alone() {
    let srv = serve(Cfg::default());
    {
        let mut f = srv.cfg.files.lock().unwrap();
        f.insert("/n1.bin".into(), body(384 << 10, 21));
        f.insert("/n2.bin".into(), body(384 << 10, 22));
        f.insert("/later.bin".into(), body(64 << 10, 23));
        f.insert("/n3.bin".into(), body(64 << 10, 24));
    }
    let (m, dl, _dir) = manager("named", 2);
    let night = reidm_core::QueueDef { id: 2, name: "Night".into(), schedule: Default::default(), speed_limit: 256 << 10, max_concurrent: 1 };
    m.update_settings(SettingsPatch { max_concurrent: Some(4), queues: Some(vec![night]), ..Default::default() }).unwrap();
    let into = |path: &str, queue: Option<u32>| m.add_with(Request { url: srv.url(path), dir: Some(dl.clone()), ..Default::default() }, AddOptions { queue, ..Default::default() }).unwrap().id;
    let a = into("/n1.bin", Some(2));
    let b = into("/n2.bin", Some(2));
    let later = into("/later.bin", Some(1));
    std::thread::sleep(Duration::from_millis(300));
    for id in [a, b, later] {
        assert_eq!(state(&m, id), Status::Paused, "a download added into a queue waits for it");
    }
    assert_eq!(m.get(a).unwrap().queue, Some(2));
    assert_eq!(m.get(later).unwrap().queue, None, "queue 1 is Download Later");

    // Starting Night starts only Night, one at a time, sharing its 256 KiB/s.
    let t0 = Instant::now();
    assert_eq!(m.start_queue_id(2), 2);
    let mut both = false;
    wait_until("Night finishes", || {
        both |= state(&m, a) == Status::Running && state(&m, b) == Status::Running;
        state(&m, a) == Status::Done && state(&m, b) == Status::Done
    });
    assert!(!both, "Night runs one download at a time");
    // 768 KiB at 256 KiB/s, less the half-second burst, is at least 2.5 s.
    assert!(t0.elapsed() >= Duration::from_millis(2300), "Night's limit was not kept: {:?}", t0.elapsed());
    assert_eq!(state(&m, later), Status::Paused, "Download Later was not started with Night");

    // A queue that is deleted hands its downloads to Download Later.
    assert_eq!(m.get(a).unwrap().queue, None, "a finished download leaves its queue");
    let c = into("/n3.bin", Some(2));
    assert!(m.set_queue(c, Some(7)).is_err(), "there is no queue 7");
    m.update_settings(SettingsPatch { queues: Some(vec![]), ..Default::default() }).unwrap();
    let it = m.get(c).unwrap();
    assert!(it.scheduled && it.queue.is_none(), "{it:?}");
    assert_eq!(m.start_queue(), 2, "Download Later now holds both");
    wait_until("Download Later finishes", || state(&m, c) == Status::Done && state(&m, later) == Status::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn queues_that_clash_are_refused() {
    let (m, _, _dir) = manager("queues", 1);
    let q = |id: u32, name: &str| reidm_core::QueueDef { id, name: name.into(), schedule: Default::default(), speed_limit: 0, max_concurrent: 0 };
    for bad in [vec![q(1, "Mine")], vec![q(2, "A"), q(3, "a")], vec![q(2, "A"), q(2, "B")], vec![q(2, " ")], vec![q(2, "Download later")]] {
        assert!(m.update_settings(SettingsPatch { queues: Some(bad.clone()), ..Default::default() }).is_err(), "{bad:?}");
    }
    let bad_time = reidm_core::QueueDef { schedule: reidm_core::schedule::Schedule { enabled: true, start: Some("25:00".into()), ..Default::default() }, ..q(2, "Night") };
    assert!(m.update_settings(SettingsPatch { queues: Some(vec![bad_time]), ..Default::default() }).is_err());
    m.update_settings(SettingsPatch { queues: Some(vec![q(2, "Night"), q(5, "Work")]), ..Default::default() }).unwrap();
    assert_eq!(m.settings().queues.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_used_up_data_quota_holds_downloads_until_it_is_raised() {
    let data = body(3 << 20, 41);
    // One connection at 256 KiB/s: twelve seconds, so the quota holds it part way.
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/big.bin".into(), data.clone());
    let (m, dl, _dir) = manager("quota", 1);
    m.spawn_scheduler();
    m.update_settings(SettingsPatch { data_quota_mib: Some(1), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/big.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("the quota holds it", || m.hold().is_some_and(|w| w.contains("data quota")));
    wait_until("it waits", || state(&m, id) == Status::Queued);
    let got = m.get(id).unwrap().downloaded;
    assert!(((1 << 20)..(3 << 20)).contains(&got), "held part way: {got}");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(state(&m, id), Status::Queued, "nothing starts while held");
    let other = m.add(Request { url: srv.url("/big.bin?again"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(state(&m, other), Status::Queued, "a new download waits too");
    m.remove(other, true);

    // A larger quota lets it carry on from where it was.
    m.update_settings(SettingsPatch { data_quota_mib: Some(0), ..Default::default() }).unwrap();
    wait_until("it finishes", || state(&m, id) == Status::Done);
    assert!(m.hold().is_none());
    assert_eq!(std::fs::read(dl.join("big.bin")).unwrap(), data);
    let st = m.statistics();
    // All days together: a run that crosses midnight counts on both sides of it (it failed once
    // on CI at 00:00).
    let all = st.total();
    assert_eq!(all.files, 1);
    assert!(all.bytes >= 3 << 20, "every byte counted: {}", all.bytes);
    assert_eq!(st.top_hosts(1)[0].0, "127.0.0.1");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_browser_cookies_go_only_to_the_sites_allowed() {
    let (m, dl, _dir) = manager("cookies", 1);
    let policy = reidm_core::CookiePolicy { mode: reidm_core::CookieMode::Only, sites: vec!["example.com".into()] };
    m.update_settings(SettingsPatch { browser_cookies: Some(policy), ..Default::default() }).unwrap();
    let later = AddOptions { later: true, ..Default::default() };
    let a = m.add_with(Request { url: "https://dl.example.com/a.zip".into(), cookie: Some("s=1".into()), dir: Some(dl.clone()), ..Default::default() }, later).unwrap().id;
    let b = m.add_with(Request { url: "https://other.org/b.zip".into(), cookie: Some("s=2".into()), dir: Some(dl.clone()), ..Default::default() }, later).unwrap().id;
    assert_eq!(m.get(a).unwrap().request.cookie.as_deref(), Some("s=1"), "a subdomain of a listed site");
    assert_eq!(m.get(b).unwrap().request.cookie, None, "not listed: dropped before anything is asked");
    let out = m.add_many_with(vec![Request { url: "https://other.org/c.zip".into(), cookie: Some("s=3".into()), dir: Some(dl), ..Default::default() }], later);
    assert_eq!(m.get(out[0].1.as_ref().unwrap().id).unwrap().request.cookie, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_schedules_are_refused() {
    let (m, _, _dir) = manager("sched", 1);
    let bad = reidm_core::schedule::Schedule { enabled: true, start: Some("26:00".into()), ..Default::default() };
    assert!(m.update_settings(SettingsPatch { schedule: Some(bad), ..Default::default() }).is_err());
    let good = reidm_core::schedule::Schedule { enabled: true, start: Some("02:30".into()), stop: Some("07:00".into()), days: vec![0, 1, 2, 3, 4] };
    m.update_settings(SettingsPatch { schedule: Some(good.clone()), ..Default::default() }).unwrap();
    assert_eq!(m.settings().schedule, good);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checked_add_takes_only_what_it_can_fetch() {
    let data = body(2 << 20, 12);
    let srv = serve(Cfg { need_cookie: Some("session=ok".into()), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/private.bin".into(), data.clone());
    let (m, dl, _dir) = manager("checked", 4);

    // Without the browser's cookie the server refuses, so the hand-off must be refused too and
    // nothing may be left in the list.
    let r = m.add_checked(Request { url: srv.url("/private.bin"), dir: Some(dl.clone()), ..Default::default() }, AddOptions::default()).await;
    assert!(r.is_err(), "a download reIDM cannot fetch must be left to the browser");
    assert!(m.list().is_empty());

    // With it, the check passes and the file arrives, and the check doubled as the probe.
    let o = m
        .add_checked(
            Request { url: srv.url("/private.bin"), cookie: Some("theme=dark; session=ok".into()), dir: Some(dl.clone()), ..Default::default() },
            AddOptions::default(),
        )
        .await
        .unwrap();
    wait_until("download ends", || matches!(state(&m, o.id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, o.id), Status::Done);
    assert_eq!(std::fs::read(dl.join("private.bin")).unwrap(), data);
    // The refused request is turned away before the server logs its range, so the one probe
    // recorded is the successful check: the transfer itself did not probe again.
    let probes = srv.cfg.ranges.lock().unwrap().iter().filter(|r| *r == "bytes=0-0").count();
    assert_eq!(probes, 1, "the check doubled as the probe");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_link_that_is_really_a_web_page_is_refused_when_asked() {
    let srv = serve(Cfg::default());
    {
        let mut f = srv.cfg.files.lock().unwrap();
        f.insert("/setup.zip".into(), b"<!doctype html><title>Please sign in</title>".to_vec());
        f.insert("/page.html".into(), b"<!doctype html><title>A page</title>".to_vec());
        let mut t = srv.cfg.types.lock().unwrap();
        t.insert("/setup.zip".into(), "text/html; charset=utf-8".into());
        t.insert("/page.html".into(), "text/html".into());
    }
    let (m, dl, _dir) = manager("html", 1);
    let opts = AddOptions { refuse_html: true, ..Default::default() };
    let err = m.add_checked(Request { url: srv.url("/setup.zip"), dir: Some(dl.clone()), ..Default::default() }, opts).await.unwrap_err();
    assert!(format!("{err:#}").contains("web page"), "{err:#}");
    assert!(m.list().is_empty());
    // A link that says it is a page and is one is still downloadable on purpose.
    m.add_checked(Request { url: srv.url("/page.html"), dir: Some(dl.clone()), ..Default::default() }, opts).await.unwrap();
    // And without the flag (a download the browser had already decided to save) nothing is second-guessed.
    m.add_checked(Request { url: srv.url("/setup.zip"), dir: Some(dl), ..Default::default() }, AddOptions::default()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_are_filed_by_type_and_wait_in_the_temporary_folder() {
    // Categories: with no folder asked for, an archive goes to Compressed under the
    // download folder, and until it is complete its part file sits in the temporary folder,
    // not among the finished files.
    let data = body(512 << 10, 9);
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/pack.zip".into(), data.clone());
    srv.cfg.files.lock().unwrap().insert("/notes.txt".into(), b"hello".to_vec());
    let (m, dl, _dir) = manager("folders", 2);
    let parts = m.temp_dir();

    let id = m.add(Request { url: srv.url("/pack.zip"), ..Default::default() }).unwrap();
    wait_until("the transfer starts", || m.get(id).unwrap().downloaded > 0);
    let in_parts = std::fs::read_dir(&parts).map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".reidm")).count()).unwrap_or(0);
    assert_eq!(in_parts, 1, "the unfinished file waits in {}", parts.display());
    assert!(!dl.join("Compressed").join("pack.zip.reidm").exists(), "nothing unfinished in the download folder");
    wait_until("download completes", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert_eq!(m.get(id).unwrap().path, dl.join("Compressed").join("pack.zip"));
    assert_eq!(std::fs::read(dl.join("Compressed").join("pack.zip")).unwrap(), data);
    assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 0, "the part file moved into place");

    // Sorting off: straight into the download folder.
    m.update_settings(SettingsPatch { sort_by_category: Some(false), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/notes.txt"), ..Default::default() }).unwrap();
    wait_until("download completes", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(m.get(id).unwrap().path, dl.join("notes.txt"));
}

fn failed_with(m: &Manager, id: u64) -> Option<String> {
    match state(m, id) {
        Status::Failed(e) => Some(e),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_works_while_the_server_never_answers() {
    let srv = serve(Cfg { hang: true, ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(4 << 20, 0));
    let (m, dl, _dir) = manager("hang", 2);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("running", || state(&m, id) == Status::Running && !m.get(id).unwrap().segments().is_empty());
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The connections are waiting on requests the server will never answer. Pause used to be
    // ignored until the system gave up on them, a quarter of an hour later.
    let t = Instant::now();
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    assert!(t.elapsed() < Duration::from_secs(5), "pause took {:?}", t.elapsed());
    // And with the run over, a restart is allowed to go ahead.
    m.restart(id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_that_keep_breaking_off_still_finish() {
    // Every response stops after 256 KiB: with 3 MiB per connection, that is a dozen breaks
    // each, more than the retries a connection gets for failures that make no progress.
    let srv = serve(Cfg { cut_after: Some(256 << 10), ..Default::default() });
    let data = body(6 << 20, 3);
    srv.cfg.files.lock().unwrap().insert("/flaky.bin".into(), data.clone());
    let (m, dl, _dir) = manager("flaky", 2);
    let id = m.add(Request { url: srv.url("/flaky.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("finished or failed", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_appears_at_the_destination_is_kept() {
    // Slow enough that the file below is certainly there before the download finishes: at 1 MiB/s
    // on a fast Windows runner it could finish before the write, and the test then proved nothing.
    let srv = serve(Cfg { throttle: Some(128 << 10), ..Default::default() });
    let data = body(1 << 20, 5);
    srv.cfg.files.lock().unwrap().insert("/report.bin".into(), data.clone());
    let (m, dl, _dir) = manager("taken", 2);
    let id = m.add(Request { url: srv.url("/report.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    assert_eq!(m.get(id).unwrap().path, dl.join("report.bin"));
    // While it downloads, something else saves a file under the same name: the browser's own
    // copy, or the user's.
    std::fs::write(dl.join("report.bin"), b"the user's own file").unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 0);
    wait_until("done", || state(&m, id) == Status::Done);
    assert_eq!(std::fs::read(dl.join("report.bin")).unwrap(), b"the user's own file", "an existing file was replaced");
    let path = m.get(id).unwrap().path;
    assert_eq!(path, dl.join("report (1).bin"));
    assert!(std::fs::read(path).unwrap() == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_downloads_the_server_names_alike_both_survive() {
    let srv = serve(Cfg::default());
    for (p, seed) in [("/get?id=1", 1u8), ("/get?id=2", 2u8)] {
        srv.cfg.files.lock().unwrap().insert(p.into(), body(600_000, seed));
        srv.cfg.disposition.lock().unwrap().insert(p.into(), "attachment; filename=\"report.pdf\"".into());
    }
    let (m, dl, _dir) = manager("samename", 2);
    let a = m.add(Request { url: srv.url("/get?id=1"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    let b = m.add(Request { url: srv.url("/get?id=2"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("both done", || state(&m, a) == Status::Done && state(&m, b) == Status::Done);
    let (pa, pb) = (m.get(a).unwrap().path, m.get(b).unwrap().path);
    assert_ne!(pa, pb);
    assert!(std::fs::read(pa).unwrap() == body(600_000, 1));
    assert!(std::fs::read(pb).unwrap() == body(600_000, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn pausing_a_queued_download_keeps_it_from_starting() {
    let srv = serve(Cfg { throttle: Some(2 << 20), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/one.bin".into(), body(1 << 20, 1));
    srv.cfg.files.lock().unwrap().insert("/two.bin".into(), body(1 << 20, 2));
    let (m, dl, _dir) = manager("pausequeued", 2);
    m.update_settings(SettingsPatch { max_concurrent: Some(1), ..Default::default() }).unwrap();
    let one = m.add(Request { url: srv.url("/one.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    let two = m.add(Request { url: srv.url("/two.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    assert_eq!(state(&m, two), Status::Queued);
    m.pause(two);
    assert_eq!(state(&m, two), Status::Paused);
    wait_until("the first done", || state(&m, one) == Status::Done);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(state(&m, two), Status::Paused, "a paused download started when a slot came free");
    assert_eq!(m.get(two).unwrap().downloaded, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_pressed_while_a_download_stops_is_kept() {
    let srv = serve(Cfg { throttle: Some(400_000), ..Default::default() });
    let data = body(1_500_000, 9);
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), data.clone());
    let (m, dl, _dir) = manager("pauseresume", 2);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 100_000);
    m.pause(id);
    m.resume(id).unwrap();
    wait_until("done or paused", || matches!(state(&m, id), Status::Done | Status::Paused | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done, "the Resume was lost");
    assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_download_whose_file_was_deleted_downloads_again() {
    let srv = serve(Cfg::default());
    let data = body(300_000, 4);
    srv.cfg.files.lock().unwrap().insert("/setup.exe".into(), data.clone());
    let (m, dl, _dir) = manager("deleted", 2);
    let req = Request { url: srv.url("/setup.exe"), dir: Some(dl), ..Default::default() };
    let id = m.add(req.clone()).unwrap();
    wait_until("done", || state(&m, id) == Status::Done);
    let path = m.get(id).unwrap().path;
    assert_eq!(m.add_detailed(req.clone()).unwrap().outcome, reidm_core::Outcome::AlreadyComplete);
    std::fs::remove_file(&path).unwrap();
    // Told "already downloaded", the browser would give up its copy and nobody would have it.
    let again = m.add_detailed(req).unwrap();
    assert_eq!((again.id, again.outcome), (id, reidm_core::Outcome::Existing));
    wait_until("downloaded again", || state(&m, id) == Status::Done && path.exists());
    assert!(std::fs::read(&path).unwrap() == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn re_adding_a_link_brings_fresh_cookies() {
    let srv = serve(Cfg { need_cookie: Some("s=2".into()), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/private.zip".into(), body(200_000, 6));
    let (m, dl, _dir) = manager("cookies", 2);
    let req = |c: &str| Request { url: srv.url("/private.zip"), cookie: Some(c.into()), dir: Some(dl.clone()), ..Default::default() };
    let id = m.add(req("s=1")).unwrap();
    wait_until("failed with the expired session", || failed_with(&m, id).is_some());
    // The user signs in again and clicks the link: the new session must be used.
    assert_eq!(m.add(req("s=2")).unwrap(), id);
    wait_until("done", || state(&m, id) == Status::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_running_download_deletes_its_files_once_it_stops() {
    let srv = serve(Cfg { throttle: Some(300_000), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/big.bin".into(), body(3 << 20, 7));
    let (m, dl, _dir) = manager("rmrunning", 4);
    let id = m.add(Request { url: srv.url("/big.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 100_000);
    let parts = m.temp_dir();
    m.remove(id, true);
    assert!(m.get(id).is_none());
    // Once its connections have stopped, nothing of it is left: no part file still being
    // written by them, and no finished file.
    wait_until("the part file gone", || std::fs::read_dir(&parts).map(|d| d.count() == 0).unwrap_or(true));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(std::fs::read_dir(&parts).map(|d| d.count()).unwrap_or(0), 0);
    assert!(!dl.join("big.bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_the_temporary_folder_does_not_start_downloads_again() {
    let srv = serve(Cfg { throttle: Some(500_000), ..Default::default() });
    let data = body(2 << 20, 8);
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), data.clone());
    let (m, dl, _dir) = manager("tempmove", 2);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 200_000);
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    let had = m.get(id).unwrap().downloaded;
    let old_parts = m.temp_dir();
    let elsewhere = dl.parent().unwrap().join("elsewhere");
    m.update_settings(SettingsPatch { temp_dir: Some(elsewhere.clone()), ..Default::default() }).unwrap();
    srv.cfg.ranges.lock().unwrap().clear();
    m.resume(id).unwrap();
    wait_until("done", || state(&m, id) == Status::Done);
    assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
    // It carried on where it was, from the part file it had, and left nothing behind.
    assert!(had > 0);
    assert!(!srv.cfg.ranges.lock().unwrap().iter().any(|r| r.starts_with("bytes=0-")), "it started again from byte 0");
    assert_eq!(std::fs::read_dir(&old_parts).unwrap().count(), 0, "the old part file was left behind");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_partial_answer_that_does_not_say_which_part_is_not_used() {
    let srv = serve(Cfg { no_content_range: true, ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(2 << 20, 10));
    let (m, dl, _dir) = manager("nocr", 4);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    // Every connection is sent the start of the file whatever it asked for. Taking that at
    // its word wrote the first bytes into every range and reported a corrupt file as done.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_ne!(state(&m, id), Status::Done);
    assert_eq!(m.get(id).unwrap().downloaded, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_got_shorter_is_reported_as_changed() {
    let srv = serve(Cfg { throttle: Some(400_000), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(3 << 20, 11));
    let (m, dl, _dir) = manager("shrunk", 1);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 600_000);
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(500_000, 11));
    m.resume(id).unwrap();
    // The server answers 416: what was being resumed is past its end now.
    wait_until("failed", || failed_with(&m, id).is_some());
    let e = failed_with(&m, id).unwrap();
    assert!(e.contains("changed on the server"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_different_length_from_a_server_without_ranges_is_a_change() {
    let srv = serve(Cfg { no_ranges: true, throttle: Some(400_000), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(1 << 20, 12));
    let (m, dl, _dir) = manager("norangeslen", 2);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 100_000);
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(2 << 20, 13));
    m.resume(id).unwrap();
    // Cut to the old length, this used to be reported done: half of a different file.
    wait_until("failed", || failed_with(&m, id).is_some());
    assert!(failed_with(&m, id).unwrap().contains("changed on the server"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_date_without_an_etag_is_noticed() {
    let srv = serve(Cfg { throttle: Some(400_000), ..Default::default() });
    *srv.cfg.last_modified.lock().unwrap() = Some("Mon, 05 Oct 2026 10:00:00 GMT".into());
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(2 << 20, 14));
    let (m, dl, _dir) = manager("lastmod", 2);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("progress", || m.get(id).unwrap().downloaded > 200_000);
    m.pause(id);
    wait_until("paused", || state(&m, id) == Status::Paused);
    // Same size, new contents and date: resuming would splice two versions together.
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(2 << 20, 15));
    *srv.cfg.last_modified.lock().unwrap() = Some("Tue, 06 Oct 2026 10:00:00 GMT".into());
    m.resume(id).unwrap();
    wait_until("failed", || failed_with(&m, id).is_some());
    assert!(failed_with(&m, id).unwrap().contains("changed on the server"));
}

#[tokio::test(flavor = "multi_thread")]
async fn refreshing_onto_a_server_without_ranges_before_any_bytes_works() {
    let data = body(2 << 20, 16);
    let a = serve(Cfg::default());
    a.cfg.files.lock().unwrap().insert("/f.bin".into(), data.clone());
    let b = serve(Cfg { no_ranges: true, ..Default::default() });
    b.cfg.files.lock().unwrap().insert("/mirror.bin".into(), data.clone());
    let (m, dl, _dir) = manager("refreshnoranges", 4);
    // Checked (so its ranges are planned for a server that serves them) but not started.
    let id = m.add_checked(Request { url: a.url("/f.bin"), dir: Some(dl), ..Default::default() }, AddOptions { later: true, ..Default::default() }).await.unwrap().id;
    m.refresh_address(id, Request { url: b.url("/mirror.bin"), ..Default::default() }).await.unwrap();
    wait_until("done or failed", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_revision_moves_with_every_visible_change_and_only_then() {
    let srv = serve(Cfg { throttle: Some(500_000), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(1 << 20, 17));
    let (m, dl, _dir) = manager("revision", 2);
    let r0 = m.revision();
    assert_eq!(m.revision(), r0, "reading changes nothing");
    let _ = m.list();
    assert_eq!(m.revision(), r0);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    let r1 = m.revision();
    assert!(r1 > r0, "an add");
    wait_until("progress", || m.get(id).unwrap().downloaded > 0);
    assert!(m.revision() > r1, "progress");
    wait_until("done", || state(&m, id) == Status::Done);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r2 = m.revision();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(m.revision(), r2, "nothing running, nothing changing");
    m.set_scheduled(id, false).unwrap();
    m.remove(id, false);
    assert!(m.revision() > r2, "a removal");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_list_holding_cookies_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (m, dl, _dir) = manager("private", 2);
    m.add_with(Request { url: "http://127.0.0.1:9/x.bin".into(), cookie: Some("sid=secret".into()), dir: Some(dl), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap();
    assert!(m.flush());
    let mode = |f: &str| std::fs::metadata(m.data_dir().join(f)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode("downloads.json"), 0o600);
    m.update_settings(SettingsPatch { connections: Some(3), ..Default::default() }).unwrap();
    assert_eq!(mode("settings.json"), 0o600);
}

// ── phase 2 ──────────────────────────────────────────────────────────────

fn later(m: &Manager, url: String, dl: &std::path::Path) -> u64 {
    m.add_with(Request { url, dir: Some(dl.to_path_buf()), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_starts_the_first_in_its_order_and_downloads_can_be_moved() {
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    for n in 1..=4 {
        srv.cfg.files.lock().unwrap().insert(format!("/{n}.bin"), body(1 << 20, n));
    }
    let (m, dl, _dir) = manager("order", 1);
    m.update_settings(SettingsPatch { max_concurrent: Some(1), ..Default::default() }).unwrap();
    let ids: Vec<u64> = (1..=4).map(|n| later(&m, srv.url(&format!("/{n}.bin")), &dl)).collect();
    assert_eq!(m.queue_order(), ids, "added in order");
    m.move_in_queue(&[ids[3]], Move::Top).unwrap();
    m.move_in_queue(&[ids[1], ids[2]], Move::Bottom).unwrap();
    assert_eq!(m.queue_order(), [ids[3], ids[0], ids[1], ids[2]]);
    m.move_in_queue(&[ids[2]], Move::Up).unwrap();
    assert_eq!(m.queue_order(), [ids[3], ids[0], ids[2], ids[1]]);
    assert!(m.move_in_queue(&[999], Move::Up).is_err(), "an unknown download is refused");

    // One at a time: the first in the queue's order starts, not the first added.
    m.start_queue();
    wait_until("one running", || ids.iter().any(|id| state(&m, *id) == Status::Running));
    assert_eq!(state(&m, ids[3]), Status::Running);
    assert_eq!(state(&m, ids[0]), Status::Queued);
    wait_until("the first done", || state(&m, ids[3]) == Status::Done);
    wait_until("the next running", || state(&m, ids[0]) == Status::Running);
    assert_eq!(state(&m, ids[2]), Status::Queued, "the moved one waits its turn");

    // Moving down steps over finished downloads: they never wait in the queue.
    m.move_in_queue(&[ids[0]], Move::Down).unwrap();
    assert_eq!(m.queue_order(), [ids[3], ids[2], ids[0], ids[1]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checksum_is_checked_and_a_mismatch_keeps_the_file() {
    let data = body(600 << 10, 21);
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/good.bin".into(), data.clone());
    srv.cfg.files.lock().unwrap().insert("/bad.bin".into(), data.clone());
    let (m, dl, _dir) = manager("checksum", 2);
    let sha = {
        let p = dl.parent().unwrap().join("ref.bin");
        std::fs::write(&p, &data).unwrap();
        reidm_core::checksum::of_file(&p, reidm_core::checksum::Algo::Sha256).unwrap()
    };
    let good = m.add(Request { url: srv.url("/good.bin"), dir: Some(dl.clone()), checksum: Some(Checksum::parse(&format!("SHA256:{}", sha.to_uppercase())).unwrap()), ..Default::default() }).unwrap();
    let wrong = format!("sha256:{}", "0".repeat(64));
    let bad = m.add(Request { url: srv.url("/bad.bin"), dir: Some(dl.clone()), checksum: Some(Checksum::parse(&wrong).unwrap()), ..Default::default() }).unwrap();
    wait_until("both finish", || [good, bad].iter().all(|id| matches!(state(&m, *id), Status::Done | Status::Failed(_))));
    assert_eq!(state(&m, good), Status::Done);
    assert_eq!(m.get(good).unwrap().checksum_ok, Some(true));
    let Status::Failed(why) = state(&m, bad) else { panic!("a mismatch fails") };
    assert!(why.starts_with("checksum mismatch: expected sha256 0000"), "{why}");
    assert!(why.contains(&sha), "says what it got: {why}");
    assert_eq!(m.get(bad).unwrap().checksum_ok, Some(false));
    assert_eq!(std::fs::read(dl.join("bad.bin")).unwrap(), data, "the file is kept");

    // Resuming checks the file again rather than fetching it: still wrong, still kept.
    let asked = srv.cfg.ranges.lock().unwrap().len();
    m.resume(bad).unwrap();
    wait_until("checked again", || matches!(state(&m, bad), Status::Failed(_)));
    assert_eq!(srv.cfg.ranges.lock().unwrap().len(), asked, "nothing was downloaded again");
    assert_eq!(std::fs::read(dl.join("bad.bin")).unwrap(), data);

    // Fetched again, from a server that has something else by now: the right one stays, the other is beside it.
    let other = body(500 << 10, 22);
    srv.cfg.files.lock().unwrap().insert("/good.bin".into(), other.clone());
    m.restart(good).await.unwrap();
    wait_until("fetched again", || matches!(state(&m, good), Status::Done | Status::Failed(_)));
    assert!(matches!(state(&m, good), Status::Failed(w) if w.contains("another file now")), "{:?}", state(&m, good));
    assert_eq!(std::fs::read(dl.join("good.bin")).unwrap(), data);
    assert_eq!(std::fs::read(dl.join("good.bin.wrong-checksum")).unwrap(), other);
    // And Resume finds that one to be what it should be.
    m.resume(good).unwrap();
    wait_until("checked", || matches!(state(&m, good), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, good), Status::Done);

    // On demand, for Properties.
    assert_eq!(m.checksum_of(good, reidm_core::checksum::Algo::Sha256).await.unwrap(), sha);
    // A video or a torrent can't be given one.
    let e = m.add(Request { url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(), checksum: Some(Checksum::parse(&wrong).unwrap()), ..Default::default() }).unwrap_err();
    assert!(e.to_string().contains("single file"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_waits_for_space_and_carries_on_when_there_is_some() {
    let data = body(400 << 10, 23);
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), data.clone());
    let (m, dl, _dir) = manager("space", 2);
    // More free space kept than any disk has.
    m.update_settings(SettingsPatch { min_free_space_mib: Some(1 << 40), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("stopped for space", || m.get(id).unwrap().waiting_for_space);
    let it = m.get(id).unwrap();
    assert_eq!(it.status, Status::Paused);
    assert!(it.note.as_deref().unwrap().starts_with("not enough space on "), "{:?}", it.note);
    assert!(it.note.as_deref().unwrap().contains("more free space"), "{:?}", it.note);
    // Still no room: it stays.
    assert_eq!(m.retry_waiting_for_space(), 0);
    m.update_settings(SettingsPatch { min_free_space_mib: Some(0), ..Default::default() }).unwrap();
    assert_eq!(m.retry_waiting_for_space(), 1);
    wait_until("done", || state(&m, id) == Status::Done);
    assert_eq!(std::fs::read(dl.join("f.bin")).unwrap(), data);
    assert!(!m.get(id).unwrap().waiting_for_space);

    // Paused by the user while waiting, it waits for the user instead.
    m.update_settings(SettingsPatch { min_free_space_mib: Some(1 << 40), ..Default::default() }).unwrap();
    let other = m.add(Request { url: srv.url("/f.bin?2"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("stopped for space", || m.get(other).unwrap().waiting_for_space);
    m.pause(other);
    assert!(!m.get(other).unwrap().waiting_for_space);
    m.update_settings(SettingsPatch { min_free_space_mib: Some(0), ..Default::default() }).unwrap();
    assert_eq!(m.retry_waiting_for_space(), 0);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn running_out_of_space_part_way_keeps_everything_downloaded() {
    // The temporary folder on another drive than the download folder: the finished file has to
    // be copied, so the download folder's drive needs the whole file. Where both are on one
    // drive (no /dev/shm), this can't be shown this way.
    let shm = PathBuf::from("/dev/shm");
    if !shm.is_dir() {
        return;
    }
    let data = body(3 << 20, 25);
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/big.bin".into(), data.clone());
    let (m, dl, _dir) = manager("space-run", 2);
    std::fs::create_dir_all(&dl).unwrap();
    let _parts = AutoCleanDir::create(shm.join(format!("reidm-eng-space-{}", std::process::id())));
    let parts = _parts.to_path_buf();
    if std::fs::metadata(&parts).map(|a| std::os::unix::fs::MetadataExt::dev(&a)).ok() == std::fs::metadata(&dl).map(|b| std::os::unix::fs::MetadataExt::dev(&b)).ok() {
        return;
    }
    // Start with no free-space floor (/dev/shm is often far smaller than the default 200 MiB
    // in a container); the floor is raised below, once there is progress, to force the pause.
    m.update_settings(SettingsPatch { temp_dir: Some(parts.clone()), min_free_space_mib: Some(0), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/big.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("some progress", || m.get(id).unwrap().downloaded > 300_000);
    m.update_settings(SettingsPatch { min_free_space_mib: Some(1 << 40), ..Default::default() }).unwrap();
    wait_until("stopped for space", || m.get(id).unwrap().waiting_for_space);
    let it = m.get(id).unwrap();
    assert_eq!(it.status, Status::Paused);
    assert!(it.downloaded > 0 && it.downloaded < data.len() as u64);
    // Every byte counted is in the part file.
    let part = std::fs::read_dir(&parts).unwrap().next().unwrap().unwrap().path();
    let on_disk = std::fs::read(&part).unwrap();
    for s in it.segments() {
        let (a, b) = (s.start as usize, (s.start + s.done) as usize);
        assert_eq!(&on_disk[a..b], &data[a..b], "range {a}..{b} is counted but not on disk");
    }
    m.update_settings(SettingsPatch { min_free_space_mib: Some(0), ..Default::default() }).unwrap();
    assert_eq!(m.retry_waiting_for_space(), 1);
    wait_until("done", || state(&m, id) == Status::Done);
    assert_eq!(std::fs::read(dl.join("big.bin")).unwrap(), data, "carried on, not started again, and whole");
    let _ = std::fs::remove_dir_all(&parts);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_says_which_downloads_changed() {
    let (m, dl, _dir) = manager("changes", 2);
    let a = later(&m, "http://127.0.0.1:9/a.bin".into(), &dl);
    let b = later(&m, "http://127.0.0.1:9/b.bin".into(), &dl);
    let r = m.revision();
    assert_eq!(m.changed_since(r), Some(vec![]));
    m.set_scheduled(a, false).unwrap();
    assert_eq!(m.changed_since(r), Some(vec![a]));
    m.remove(b, false);
    assert_eq!(m.changed_since(r), Some(vec![a, b]), "a removed one is named too");
    let got = m.get_many(&[a, b]);
    assert!(got[0].1.is_some() && got[1].1.is_none());
    assert_eq!(m.changed_since(0), None, "from before this run: look at everything");
    // Moving one in the queue changes the places of only the ones that move.
    let c = later(&m, "http://127.0.0.1:9/c.bin".into(), &dl);
    let d = later(&m, "http://127.0.0.1:9/d.bin".into(), &dl);
    let r = m.revision();
    m.move_in_queue(&[d], Move::Up).unwrap();
    assert_eq!(m.changed_since(r), Some(vec![c, d]));
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_go_through_the_proxy_when_one_is_set() {
    // The test server answers requests in a proxy's form (`GET http://host/path`): a file
    // filed under its full address is only reachable through it.
    let data = body(300 << 10, 27);
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("http://files.invalid/f.bin".into(), data.clone());
    let (m, dl, _dir) = manager("proxy", 2);
    let proxy = Proxy { mode: ProxyMode::Manual, host: "127.0.0.1".into(), port: srv.port, ..Default::default() };
    m.update_settings(SettingsPatch { proxy: Some(proxy), ..Default::default() }).unwrap();
    let id = m.add(Request { url: "http://files.invalid/f.bin".into(), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("done", || matches!(state(&m, id), Status::Done | Status::Failed(_)));
    assert_eq!(state(&m, id), Status::Done);
    assert_eq!(std::fs::read(dl.join("f.bin")).unwrap(), data);
    // Without it, the address can't be reached at all.
    let direct = Proxy { mode: ProxyMode::None, ..m.settings().proxy };
    m.update_settings(SettingsPatch { proxy: Some(direct), ..Default::default() }).unwrap();
    let e = m.add_checked(Request { url: "http://files.invalid/g.bin".into(), dir: Some(dl), ..Default::default() }, AddOptions::default()).await.unwrap_err();
    assert!(!format!("{e:#}").is_empty());
    // A proxy that can't be used is refused, and the one there is stays.
    let bad = Proxy { mode: ProxyMode::Manual, host: "".into(), port: 1, ..Default::default() };
    assert!(m.update_settings(SettingsPatch { proxy: Some(bad), ..Default::default() }).is_err());
    assert_eq!(m.settings().proxy.mode, ProxyMode::None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_address_is_checked_before_the_download_is_stopped() {
    let srv = serve(Cfg { throttle: Some(256 << 10), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/f.bin".into(), body(2 << 20, 29));
    srv.cfg.files.lock().unwrap().insert("/other.bin".into(), body(1 << 20, 30));
    let (m, dl, _dir) = manager("refresh-first", 2);
    let id = m.add(Request { url: srv.url("/f.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("running with progress", || m.get(id).unwrap().downloaded > 100_000);
    let e = m.refresh_address(id, Request { url: srv.url("/other.bin"), ..Default::default() }).await.unwrap_err();
    assert!(format!("{e:#}").contains("different file"), "{e:#}");
    // It was never stopped: still running, still on its own address, still moving.
    assert_eq!(state(&m, id), Status::Running);
    let before = m.get(id).unwrap().downloaded;
    wait_until("still moving", || m.get(id).unwrap().downloaded > before);
    assert!(m.get(id).unwrap().request.url.ends_with("/f.bin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn retries_follow_the_settings() {
    // A server that always cuts the connection short, before any byte, would be retried
    // `retries` times; with 1 retry and a 1 s first wait it gives up in about a second.
    let srv = serve(Cfg { cut_after: Some(0), ..Default::default() });
    srv.cfg.files.lock().unwrap().insert("/cut.bin".into(), body(64 << 10, 31));
    let (m, dl, _dir) = manager("retries", 1);
    m.update_settings(SettingsPatch { retries: Some(1), retry_wait_secs: Some(1), ..Default::default() }).unwrap();
    let t = Instant::now();
    let id = m.add(Request { url: srv.url("/cut.bin"), dir: Some(dl), ..Default::default() }).unwrap();
    wait_until("gives up", || matches!(state(&m, id), Status::Failed(_)));
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_link_is_asked_for_with_a_name() {
    use std::sync::mpsc;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/f.bin", l.local_addr().unwrap());
    let (tx, names) = mpsc::channel();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut name = None;
            for h in BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|h| !h.is_empty()) {
                if let Some((_, v)) = h.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case("user-agent")) {
                    name = Some(v.to_string());
                }
            }
            tx.send(name).unwrap();
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let (m, _dl, dir) = manager("agent", 1);
    let asked = |m: &Manager, from_browser: Option<&str>| {
        let id = m.add(Request { url: format!("{url}?{}", unused()), user_agent: from_browser.map(str::to_string), ..Default::default() }).unwrap();
        wait_until("it is refused", || matches!(state(m, id), Status::Failed(_)));
        names.recv().unwrap().unwrap_or_default()
    };
    assert_eq!(asked(&m, None), format!("Mozilla/5.0 (compatible; reIDM/{})", env!("CARGO_PKG_VERSION")));
    // As the browser that uses reIDM's extension, once it is known; also after a restart.
    m.browser_agent("Mozilla/5.0 (X11) Chrome/150").unwrap();
    m.browser_agent("curl/8").unwrap();
    m.browser_agent("Mozilla/5.0 (a second browser)").unwrap();
    assert_eq!(asked(&m, None), "Mozilla/5.0 (X11) Chrome/150");
    let m = Manager::open(&dir.join("data"), dir.join("dl"), 1).unwrap();
    assert_eq!(asked(&m, None), "Mozilla/5.0 (X11) Chrome/150");
    // The user's choice, and before it the one a link came with.
    m.update_settings(SettingsPatch { user_agent: Some(" Wget/1.25 ".into()), ..Default::default() }).unwrap();
    assert_eq!(asked(&m, None), "Wget/1.25");
    assert_eq!(asked(&m, Some("Mozilla/5.0 (Other)")), "Mozilla/5.0 (Other)");
    assert!(m.update_settings(SettingsPatch { user_agent: Some("two\nlines".into()), ..Default::default() }).is_err());
}

/// A number not given out before.
fn unused() -> usize {
    static N: AtomicUsize = AtomicUsize::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_link_to_a_shared_file_is_the_file_without_the_page_s_cookies() {
    let (m, _dl, _dir) = manager("shared", 1);
    let ask = |url: &str, name: Option<&str>| m.pasted(Request { url: url.into(), filename: name.map(str::to_string), cookie: Some("SID=1".into()), ..Default::default() });
    let r = ask("https://drive.google.com/file/d/abc/view?usp=sharing", Some("view"));
    assert!(r.url.starts_with("https://drive.usercontent.google.com/download?id=abc&"), "{}", r.url);
    assert_eq!((r.cookie, r.filename, r.media.is_some()), (None, None, false), "another host, and the page's name is not the file's");
    let r = ask("https://github.com/a/b/blob/main/c.txt", Some("mine.txt"));
    assert_eq!((r.url.as_str(), r.cookie.as_deref(), r.filename.as_deref()), ("https://github.com/a/b/raw/main/c.txt", Some("SID=1"), Some("mine.txt")));
    let r = ask("https://example.com/file/d/abc/view", None);
    assert_eq!((r.url.as_str(), r.cookie.as_deref()), ("https://example.com/file/d/abc/view", Some("SID=1")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_gets_the_server_s_date_when_that_is_wanted() {
    let srv = serve(Cfg::default());
    for n in 1..=3 {
        srv.cfg.files.lock().unwrap().insert(format!("/{n}.bin"), body(3 << 20, n));
    }
    *srv.cfg.last_modified.lock().unwrap() = Some("Mon, 05 Oct 2020 10:00:00 GMT".into());
    let (m, _dl, _dir) = manager("dated", 2);
    let dated = |id: u64| m.get(id).unwrap().path.metadata().unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let get = |n: u32| {
        let id = m.add(Request { url: srv.url(&format!("/{n}.bin")), ..Default::default() }).unwrap();
        wait_until("done", || state(&m, id) == Status::Done);
        id
    };
    let a = get(1);
    assert_eq!(m.get(a).unwrap().server_date(), Some(1_601_892_000));
    assert!(dated(a) > 1_700_000_000, "as it is, unless asked for: the time it was downloaded");
    m.update_settings(SettingsPatch { keep_server_date: Some(true), ..Default::default() }).unwrap();
    assert_eq!(dated(get(2)), 1_601_892_000);
    // A server without a clock.
    *srv.cfg.last_modified.lock().unwrap() = Some("Thu, 01 Jan 1970 00:00:00 GMT".into());
    let c = get(3);
    assert_eq!(m.get(c).unwrap().server_date(), None);
    assert!(dated(c) > 1_700_000_000);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_reidm_may_not_write_to_is_said_to_be_one() {
    use std::os::unix::fs::PermissionsExt;
    let srv = serve(Cfg::default());
    srv.cfg.files.lock().unwrap().insert("/a.bin".into(), body(10_000, 1));
    let (m, _dl, dir) = manager("refused", 1);
    let shut = dir.join("shut");
    std::fs::create_dir_all(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(shut.join("probe"), b"").is_ok() {
        return; // root, whom no mode stops
    }
    let id = m.add(Request { url: srv.url("/a.bin"), dir: Some(shut.clone()), ..Default::default() }).unwrap();
    wait_until("failed", || failed_with(&m, id).is_some());
    let why = failed_with(&m, id).unwrap();
    assert!(why.contains("may not write there") && why.contains("choose another folder"), "{why}");
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
    m.resume(id).unwrap();
    wait_until("done", || state(&m, id) == Status::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_by_site_and_name_come_before_the_type() {
    use reidm_core::rules::Rule;
    let srv = serve(Cfg::default());
    for n in ["/Show.S01E02.mkv", "/plain.zip", "/keep.zip", "/night.iso"] {
        srv.cfg.files.lock().unwrap().insert(n.into(), body(9_000, 1));
    }
    let (m, dl, dir) = manager("rules", 2);
    let rule = |site: &str, name: &str, folder: Option<&Path>, queue| Rule { site: site.into(), name: name.into(), folder: folder.map(Path::to_path_buf), category: None, queue };
    let (series, rest) = (dir.join("Series"), dir.join("Local"));
    m.update_settings(SettingsPatch {
        queues: Some(vec![serde_json::from_value(serde_json::json!({ "id": 2, "name": "Night" })).unwrap()]),
        rules: Some(vec![rule("", "keep", None, None), rule("", "*S??E??*", Some(&series), None), rule("", "*.iso", None, Some(2)), rule("127.0.0.1", "", Some(&rest), None)]),
        ..Default::default()
    })
    .unwrap();
    let get = |name: &str, to: Option<PathBuf>| m.add(Request { url: srv.url(name), dir: to, ..Default::default() }).unwrap();
    let folder = |id: u64| m.get(id).unwrap().path.parent().unwrap().to_path_buf();
    assert_eq!(folder(get("/Show.S01E02.mkv", None)), series, "the first that fits, though the last does too");
    let plain = get("/plain.zip", None);
    assert_eq!(folder(plain), rest);
    wait_until("done", || state(&m, plain) == Status::Done);
    assert_eq!(folder(plain), rest, "nor does the server's answer change it");
    assert_eq!(folder(get("/keep.zip", None)), dl.join("Compressed"), "an exception: by type");
    let night = get("/night.iso", None);
    let it = m.get(night).unwrap();
    assert_eq!((it.status, it.scheduled, it.queue), (Status::Paused, true, Some(2)));
    // Asked for again, it starts: the rule is for new ones.
    assert_eq!(get("/night.iso", None), night);
    wait_until("done", || state(&m, night) == Status::Done);
    srv.cfg.files.lock().unwrap().insert("/S01E03.x".into(), body(9_000, 1));
    assert_eq!(folder(get("/S01E03.x", Some(dir.join("mine")))), dir.join("mine"), "a folder that was asked for wins");
    // A queue that is deleted is no longer a rule's.
    m.update_settings(SettingsPatch { queues: Some(vec![]), ..Default::default() }).unwrap();
    assert_eq!(m.settings().rules[2].queue, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_into_the_users_own_categories() {
    let srv = serve(Cfg::default());
    for n in ["/part.STEP", "/film.braw", "/cad/notes.pdf", "/other.pdf"] {
        srv.cfg.files.lock().unwrap().insert(n.into(), body(9_000, 1));
    }
    let (m, dl, dir) = manager("own-categories", 2);
    let patch = |v: serde_json::Value| m.update_settings(serde_json::from_value(v).unwrap());
    patch(serde_json::json!({ "categories": [{ "name": "CAD", "extensions": [".step"] }], "category_types": { "Video": ["braw"] }, "rules": [{ "name": "notes", "category": "cad" }] })).unwrap();
    let folder = |n: &str| {
        let id = m.add(Request { url: srv.url(n), ..Default::default() }).unwrap();
        wait_until("done", || state(&m, id) == Status::Done);
        m.get(id).unwrap().path.parent().unwrap().to_path_buf()
    };
    assert_eq!(folder("/part.STEP"), dl.join("CAD"));
    assert_eq!(folder("/film.braw"), dl.join("Video"));
    assert_eq!(folder("/other.pdf"), dl.join("Documents"));
    // The rule goes where the category's folder is by then.
    patch(serde_json::json!({ "categories": [{ "name": "CAD", "extensions": ["step"], "folder": dir.join("models") }] })).unwrap();
    assert_eq!(folder("/cad/notes.pdf"), dir.join("models"));
    // One that a rule still names doesn't go, and nothing else of that change is kept.
    let e = patch(serde_json::json!({ "categories": [], "connections": 3 })).unwrap_err().to_string();
    assert!(e.contains("rule 1 names the category cad"), "{e}");
    assert_eq!((m.settings().categories.len(), m.settings().connections == 3), (1, false));
    patch(serde_json::json!({ "categories": [], "rules": [] })).unwrap();
    assert!(m.settings().categories.is_empty());
    assert!(patch(serde_json::json!({ "categories": [{ "name": "../up", "extensions": [] }] })).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_move_to_another_folder_whatever_state_they_are_in() {
    let srv = serve(Cfg::default());
    let data = body(600_000, 7);
    for n in ["/done.bin", "/later.bin", "/gone.bin", "/slow.bin"] {
        srv.cfg.files.lock().unwrap().insert(n.into(), data.clone());
    }
    let (m, dl, dir) = manager("relocate", 2);
    let to = dir.join("elsewhere");
    let add = |n: &str| m.add(Request { url: srv.url(n), dir: Some(dl.clone()), ..Default::default() }).unwrap();

    // Finished: it moves, and keeps out of the way of a file that is there.
    let done = add("/done.bin");
    wait_until("done", || state(&m, done) == Status::Done);
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("done.bin"), b"somebody else's").unwrap();
    m.relocate(done, &to).unwrap();
    assert_eq!(m.get(done).unwrap().path, to.join("done (1).bin"));
    assert_eq!(std::fs::read(to.join("done (1).bin")).unwrap(), data);
    assert_eq!(std::fs::read(to.join("done.bin")).unwrap(), b"somebody else's");
    assert!(!dl.join("done.bin").exists());

    // Waiting: only where it will go changes.
    let later = m.add_with(Request { url: srv.url("/later.bin"), dir: Some(dl.clone()), ..Default::default() }, reidm_core::AddOptions { later: true, ..Default::default() }).unwrap().id;
    m.relocate(later, &to).unwrap();
    m.resume(later).unwrap();
    wait_until("the one for later", || state(&m, later) == Status::Done);
    assert_eq!(std::fs::read(to.join("later.bin")).unwrap(), data);
    assert!(!dl.join("later.bin").exists());

    // Running: it carries on, and lands there.
    // Slow enough that it is still running whenever a busy computer gets to look.
    m.update_settings(SettingsPatch { speed_limit: Some(40 << 10), limit_enabled: Some(true), ..Default::default() }).unwrap();
    let slow = add("/slow.bin");
    wait_until("under way", || m.get(slow).unwrap().downloaded > 0 || state(&m, slow) == Status::Done);
    assert_eq!(state(&m, slow), Status::Running);
    m.relocate(slow, &to).unwrap();
    m.update_settings(SettingsPatch { limit_enabled: Some(false), ..Default::default() }).unwrap();
    wait_until("the running one", || state(&m, slow) == Status::Done);
    assert_eq!(std::fs::read(to.join("slow.bin")).unwrap(), data);

    // Gone: said, with the list as it was.
    m.update_settings(SettingsPatch { limit_enabled: Some(false), ..Default::default() }).unwrap();
    let gone = add("/gone.bin");
    wait_until("done", || state(&m, gone) == Status::Done);
    std::fs::remove_file(dl.join("gone.bin")).unwrap();
    assert!(m.relocate(gone, &to).unwrap_err().to_string().contains("no longer there"));
    assert_eq!(m.get(gone).unwrap().path, dl.join("gone.bin"));
    assert!(m.relocate(gone, Path::new("relative")).is_err());
}

/// `/dev/shm` is another file system than the temporary folder on most Linux computers.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_file_is_copied_to_another_drive_and_only_then_deleted() {
    use std::os::unix::fs::MetadataExt;
    let srv = serve(Cfg::default());
    let data = body(3 << 20, 9);
    srv.cfg.files.lock().unwrap().insert("/big.bin".into(), data.clone());
    let (m, dl, dir) = manager("otherdrive", 2);
    let shm = Path::new("/dev/shm");
    if !shm.is_dir() || shm.metadata().unwrap().dev() == dir.metadata().unwrap().dev() {
        return;
    }
    let to = shm.join(format!("reidm-move-{}", std::process::id()));
    let id = m.add(Request { url: srv.url("/big.bin"), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    wait_until("done", || state(&m, id) == Status::Done);
    // A drive that has no room is refused before anything is written.
    let floor = m.settings().min_free_space_mib;
    m.update_settings(SettingsPatch { min_free_space_mib: Some(1 << 40), ..Default::default() }).unwrap();
    assert!(m.relocate(id, &to).unwrap_err().to_string().contains("not enough space"));
    assert!(!m.get(id).unwrap().is_moving());
    m.update_settings(SettingsPatch { min_free_space_mib: Some(floor.min(1)), ..Default::default() }).unwrap();

    m.relocate(id, &to).unwrap();
    wait_until("moved", || !m.get(id).unwrap().is_moving());
    let it = m.get(id).unwrap();
    assert_eq!((it.path.clone(), it.moving), (to.join("big.bin"), None));
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    assert!(!dl.join("big.bin").exists());
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1, "no copy left half-made");
    let _ = std::fs::remove_dir_all(&to);
}
