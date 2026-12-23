//! One file on several servers: another takes over when one gives up, and what two servers sent is
//! never put together without a checksum to show that it is one file.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply, Http};
use reidm_core::{Checksum, Item, Manager, Request, SettingsPatch, Status};
use sha2::Digest;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const LEN: usize = 400_000;
const SENT: usize = 100_000;

fn data(seed: u8) -> Vec<u8> {
    (0..LEN).map(|i| ((i * 7 + i / 253) as u8).wrapping_add(seed)).collect()
}

/// Sends the first quarter, then says that the file is gone.
fn dying(d: Vec<u8>) -> Http {
    http(move |a, n, s| match a.range() {
        Some((0, Some(0))) if n == 0 => ranged(a, s, &d),
        Some((0, _)) if n == 1 => {
            let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nETag: \"one\"\r\nContent-Range: bytes 0-{}/{LEN}\r\nContent-Length: {LEN}\r\nConnection: close\r\n\r\n", LEN - 1).as_bytes());
            let _ = s.write_all(&d[..SENT]);
        }
        _ => reply(s, "404 Not Found", "", b""),
    })
}

fn whole(d: Vec<u8>) -> Http {
    http(move |a, _, s| ranged(a, s, &d))
}

fn sum(d: &[u8]) -> Option<Checksum> {
    let hex: String = sha2::Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect();
    Some(Checksum::parse(&format!("sha256:{hex}")).unwrap())
}

fn manager(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-mirrors-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = Manager::open(&d.join("state"), d.join("dl"), 1).unwrap();
    m.update_settings(SettingsPatch { retry_wait_secs: Some(1), retries: Some(1), ..Default::default() }).unwrap();
    (m, Dir(d))
}

async fn fetch(m: &Manager, urls: &[String], checksum: Option<Checksum>) -> Item {
    let id = m.add(Request { url: urls[0].clone(), mirrors: urls[1..].to_vec(), checksum, ..Default::default() }).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if matches!(it.status, Status::Done | Status::Failed(_)) {
            return it;
        }
        assert!(Instant::now() < end, "timed out: {:?} {:?}", it.status, it.note);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The first byte of every real request (not the one-byte checks).
fn starts(s: &Http) -> Vec<usize> {
    s.asked.lock().unwrap().iter().filter_map(|a| a.range()).filter(|r| *r != (0, Some(0))).map(|r| r.0).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_checksum_the_next_server_goes_on_where_the_first_stopped() {
    let d = data(0);
    let (a, gone, b) = (dying(d.clone()), http(|_, _, s| reply(s, "404 Not Found", "", b"")), whole(d.clone()));
    let (m, _dir) = manager("join");
    let it = fetch(&m, &[a.url("/f.bin"), gone.url("/f.bin"), b.url("/f.bin")], sum(&d)).await;
    assert_eq!((it.status, it.checksum_ok), (Status::Done, Some(true)));
    assert_eq!(std::fs::read(&it.path).unwrap(), d);
    assert!(starts(&b).iter().all(|s| *s >= SENT), "not from the beginning: {:?}", starts(&b));
    assert_eq!((it.request.url, it.request.mirrors.len()), (b.url("/f.bin"), 2), "the others are kept for another day");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_checksum_the_next_server_starts_from_the_first_byte() {
    // As long as the first server's, and another file: nothing would have told.
    let (a, b) = (dying(data(0)), whole(data(1)));
    let (m, _dir) = manager("fresh");
    let it = fetch(&m, &[a.url("/f.bin"), b.url("/f.bin")], None).await;
    assert_eq!(it.status, Status::Done);
    assert_eq!(std::fs::read(&it.path).unwrap(), data(1), "one server's file, whole");
    assert!(starts(&b).contains(&0));
}

#[tokio::test(flavor = "multi_thread")]
async fn parts_that_do_not_make_the_file_are_dropped_and_it_comes_from_one_server() {
    // The first server's quarter is of another file than the checksum's.
    let good = data(5);
    let (a, b) = (dying(data(0)), whole(good.clone()));
    let (m, _dir) = manager("wrong");
    let it = fetch(&m, &[a.url("/f.bin"), b.url("/f.bin")], sum(&good)).await;
    assert_eq!((it.status, it.checksum_ok), (Status::Done, Some(true)));
    assert_eq!(std::fs::read(&it.path).unwrap(), good);
    assert_eq!(std::fs::read_dir(it.path.parent().unwrap()).unwrap().count(), 1, "the wrong one isn't left beside it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_with_something_else_is_passed_over_and_the_failure_said() {
    let short = whole(data(0)[..LEN / 2].to_vec());
    let page = http(|_, _, s| reply(s, "200 OK", "Content-Type: text/html\r\n", b"<h1>not found</h1>"));
    let a = dying(data(0));
    let (m, _dir) = manager("none");
    let it = fetch(&m, &[a.url("/f.bin"), short.url("/f.bin"), page.url("/f.bin")], None).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("404")), "{:?}", it.status);
    assert_eq!((it.request.url, it.downloaded), (a.url("/f.bin"), SENT as u64), "what is here is kept, with its own address");
    // Asked by name only, a mirror's cookies are not the first server's.
    assert_eq!(it.request.mirrors.len(), 2);
}
