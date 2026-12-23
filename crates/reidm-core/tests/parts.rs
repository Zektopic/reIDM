//! Servers that make fetching a file in parts hard: several machines that name one file each in
//! its own way, and servers that don't like ranges. They may cost speed, never the file, and
//! never a file put together from two.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply, Asked, Http};
use reidm_core::{Item, Manager, Request, SettingsPatch, Status};
use std::io::Write;
use std::net::TcpStream;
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
    let d = std::env::temp_dir().join(format!("reidm-parts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = Manager::open(&d.join("state"), d.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { retry_wait_secs: Some(1), retries: Some(2), ..Default::default() }).unwrap();
    (m, Dir(d))
}

fn body(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| ((i / 7 % 251) as u8).wrapping_add(seed)).collect()
}

const SIZE: usize = 4 << 20;

async fn until(m: &Manager, id: u64, what: &str, ok: impl Fn(&Item) -> bool) -> Item {
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        let it = m.get(id).unwrap();
        if ok(&it) {
            return it;
        }
        assert!(Instant::now() < end, "timed out: {what}: {:?} at {}", it.status, it.downloaded);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn ended(m: &Manager, id: u64) -> Item {
    until(m, id, "the end", |i| matches!(i.status, Status::Done | Status::Failed(_))).await
}

/// `data` as one machine serves it that names it `etag`: in the range asked for, unless that was
/// asked of another version (`If-Range`).
fn named(a: &Asked, s: &mut TcpStream, data: &[u8], etag: &str) {
    match a.range().filter(|_| a.header("if-range").is_none_or(|v| v == etag)) {
        Some((from, to)) => {
            let to = to.unwrap_or(usize::MAX).min(data.len() - 1);
            slowly(s, &format!("HTTP/1.1 206 Partial Content\r\nETag: {etag}\r\nContent-Range: bytes {from}-{to}/{}\r\n", data.len()), &data[from..=to]);
        }
        None => slowly(s, &format!("HTTP/1.1 200 OK\r\nETag: {etag}\r\n"), data),
    }
}

/// About 10 MB/s, so that several connections are at work at the same time.
fn slowly(s: &mut TcpStream, head: &str, data: &[u8]) {
    let _ = s.write_all(format!("{head}Content-Length: {}\r\nConnection: close\r\n\r\n", data.len()).as_bytes());
    for c in data.chunks(100_000) {
        if s.write_all(c).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

async fn whole(srv: &Http, m: &Manager, data: &[u8]) -> Item {
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = ended(m, id).await;
    assert_eq!(it.status, Status::Done);
    let got = std::fs::read(&it.path).unwrap();
    let first = got.iter().zip(data).position(|(a, b)| a != b);
    assert!(got == data, "not the file the server has: {} bytes of {}, other from {first:?}", got.len(), data.len());
    it
}

// ── several machines ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn machines_that_name_one_file_differently_do_not_end_a_download() {
    let data = body(SIZE, 1);
    let sent = data.clone();
    // Three machines take turns.
    let srv = http(move |a, n, s| named(a, s, &sent, ["\"a\"", "\"b\"", "\"c\""][n % 3]));
    let (m, _d) = manager("names");
    let it = whole(&srv, &m, &data).await;
    assert!(it.segments().len() > 1, "in parts");
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_of_another_version_are_never_taken() {
    // The same with another version on the second machine, as while a new one is rolled out; and
    // that machine gives parts of it without looking at which version was asked for.
    let (old, new) = (body(SIZE, 1), body(SIZE, 90));
    let (a_file, b_file) = (old.clone(), new.clone());
    let srv = http(move |a, n, s| {
        if n % 2 == 0 {
            named(a, s, &a_file, "\"a\"");
        } else {
            let careless = Asked { path: a.path.clone(), headers: a.headers.iter().filter(|(k, _)| k != "if-range").cloned().collect() };
            named(&careless, s, &b_file, "\"b\"");
        }
    });
    let (m, _d) = manager("versions");
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    if it.status == Status::Done {
        let got = std::fs::read(&it.path).unwrap();
        assert!(got == old || got == new, "put together from two versions");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_version_ends_a_download_that_has_part_of_the_old_one() {
    let (old, new) = (body(SIZE, 1), body(SIZE, 90));
    let changed = Arc::new(AtomicBool::new(false));
    let now = changed.clone();
    let srv = http(move |a, _, s| if now.load(Ordering::SeqCst) { named(a, s, &new, "\"new\"") } else { named(a, s, &old, "\"old\"") });
    let (m, _d) = manager("changed");
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    until(&m, id, "progress", |i| i.downloaded > 1 << 20).await;
    m.pause(id);
    until(&m, id, "it stops", |i| i.status == Status::Paused).await;
    changed.store(true, Ordering::SeqCst);
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("changed on the server")), "{:?}", it.status);
    assert!(it.downloaded > 1 << 20, "what it has is kept: {}", it.downloaded);
}

// ── ranges ───────────────────────────────────────────────────────────────

/// Checks a server that serves its file whole, or from its start, but not from further on:
/// `other` answers those.
async fn no_parts(name: &str, other: impl Fn(&Asked, &mut TcpStream, &[u8]) + Send + Sync + 'static) {
    let data = body(SIZE, 5);
    let sent = data.clone();
    let srv = http(move |a, _, s| match a.range() {
        Some((from, _)) if from > 0 => other(a, s, &sent),
        _ => named(a, s, &sent, "\"v\""),
    });
    let (m, _d) = manager(name);
    let began = Instant::now();
    whole(&srv, &m, &data).await;
    assert!(began.elapsed() < Duration::from_secs(10), "{name}: it took {:?}", began.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_parts_with_the_whole_file_costs_only_speed() {
    no_parts("whole", |_, s, data| slowly(s, "HTTP/1.1 200 OK\r\nETag: \"v\"\r\n", data)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_refuses_parts_from_further_on_costs_only_speed() {
    no_parts("416", |_, s, data| reply(s, "416 Range Not Satisfiable", &format!("Content-Range: bytes */{}\r\n", data.len()), b"")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_changes_with_every_answer_costs_only_speed() {
    let data = body(SIZE, 5);
    let sent = data.clone();
    // It gives parts whatever version is asked for, and never says the same one twice.
    let srv = http(move |a, n, s| {
        let any = Asked { path: a.path.clone(), headers: a.headers.iter().filter(|(k, _)| k != "if-range").cloned().collect() };
        named(&any, s, &sent, &format!("\"{n}\""));
    });
    let (m, _d) = manager("everynew");
    whole(&srv, &m, &data).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn extra_connections_turned_away_leave_the_work_to_the_others() {
    let data = body(SIZE * 4, 5);
    let (sent, serving, hurry) = (data.clone(), AtomicUsize::new(0), Arc::new(AtomicBool::new(false)));
    let now = hurry.clone();
    // One at a time; the others are answered 403. Slow at first: a part, 4 MB, takes 4 seconds.
    let srv = http(move |a, n, s| {
        if n == 0 {
            return ranged(a, s, &sent); // the first look, which is over before the rest begin
        }
        if serving.fetch_add(1, Ordering::SeqCst) > 0 {
            reply(s, "403 Forbidden", "", b"");
        } else {
            let (from, to) = a.range().map(|(f, t)| (f, t.unwrap())).unwrap();
            let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", sent.len(), to + 1 - from).as_bytes());
            for c in sent[from..=to].chunks(50_000) {
                if s.write_all(c).is_err() {
                    break;
                }
                if !now.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        serving.fetch_sub(1, Ordering::SeqCst);
    });
    let (m, _d) = manager("403");
    // No end to the tries: only being turned away while another is served ends them.
    m.update_settings(SettingsPatch { retries: Some(0), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = until(&m, id, "only one is left", |i| i.downloaded > 0 && i.segments().iter().filter(|s| s.active).count() == 1).await;
    assert!(it.downloaded < SIZE as u64, "they held on to their parts until {}", it.downloaded);
    hurry.store(true, Ordering::SeqCst);
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_with_data_is_not_thrown_away_for_a_server_that_stopped_giving_parts() {
    let data = body(SIZE, 5);
    let whole_only = Arc::new(AtomicBool::new(false));
    let now = whole_only.clone();
    let srv = http(move |a, _, s| if now.load(Ordering::SeqCst) { slowly(s, "HTTP/1.1 200 OK\r\nETag: \"v\"\r\n", &data) } else { ranged(a, s, &data) });
    let (m, _d) = manager("stopped");
    m.update_settings(SettingsPatch { speed_limit: Some(2 << 20), limit_enabled: Some(true), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    until(&m, id, "progress", |i| i.downloaded > 1 << 20).await;
    m.pause(id);
    let had = until(&m, id, "it stops", |i| i.status == Status::Paused).await.downloaded;
    whole_only.store(true, Ordering::SeqCst);
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("only whole")), "{:?}", it.status);
    assert_eq!(it.downloaded, had);
}

/// The server that a download began with is gone for good, and the site's others name the file
/// differently. Resume stayed stuck; with the user's word, and pieces that are alike, it goes on.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_file_from_another_server_goes_on_with_the_users_word_only() {
    let data = body(SIZE, 1);
    let mut near = data.clone();
    // As long, and of the same beginning but for one byte.
    near[1000] ^= 1;
    let now = Arc::new(std::sync::Mutex::new((data.clone(), "\"a\"")));
    let seen = now.clone();
    let srv = http(move |a, _, s| {
        let (data, etag) = seen.lock().unwrap().clone();
        named(a, s, &data, etag)
    });
    let (m, _d) = manager("same-file");
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    until(&m, id, "a good part of it", |i| i.downloaded > SIZE as u64 / 3).await;
    m.pause(id);
    until(&m, id, "the pause", |i| i.status == Status::Paused).await;

    *now.lock().unwrap() = (near, "\"b\"");
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("Same file: check and carry on")), "{:?}", it.status);
    let e = m.same_file_after_all(id).await.unwrap_err().to_string();
    assert!(e.contains("another file"), "{e}");
    assert_eq!(m.get(id).unwrap().downloaded, it.downloaded, "what is here is kept");

    now.lock().unwrap().0 = data.clone();
    m.resume(id).unwrap();
    assert!(matches!(ended(&m, id).await.status, Status::Failed(_)), "never by itself");
    let before = srv.count();
    m.same_file_after_all(id).await.unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    let first = srv.asked.lock().unwrap()[before + 4..].iter().filter_map(|a| a.range()).map(|r| r.0).min();
    assert!(first > Some(0), "it went on from where it was");
}
