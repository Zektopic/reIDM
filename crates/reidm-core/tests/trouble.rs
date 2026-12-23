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
