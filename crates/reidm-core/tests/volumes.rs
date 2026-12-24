//! A split archive is extracted by itself when the last of its volumes is here, whichever that is.
//! 7-Zip is a script here, so Unix only; in a file of its own since it changes the PATH.
#![cfg(unix)]

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, reply};
use reidm_core::extract::Extraction;
use reidm_core::{Manager, Request, SettingsPatch, Status};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

async fn until(what: &str, ok: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_split_archive_waits_for_its_last_volume() {
    let d = std::env::temp_dir().join(format!("reidm-volumes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    // Wants three volumes; without them it leaves half of the files and says so, as 7-Zip does.
    let sz = d.join("bin/7zz");
    std::fs::write(
        &sz,
        format!("#!/bin/sh\n[ \"$1\" = l ] && {{ echo 'Size = 3'; exit 0; }}\necho run >> '{}/runs'\nfor a in \"$@\"; do case \"$a\" in -o*) o=\"${{a#-o}}\" ;; esac; first=\"$a\"; done\necho one > \"$o/one.txt\"\n[ -f \"${{first%1.rar}}2.rar\" ] && [ -f \"${{first%1.rar}}3.rar\" ] || {{ echo 'ERROR: Missing volume' >&2; exit 2; }}\necho two > \"$o/two.txt\"\n", d.display()),
    )
    .unwrap();
    std::fs::set_permissions(&sz, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("PATH", format!("{}:{}", d.join("bin").display(), std::env::var("PATH").unwrap()));
    let runs = || std::fs::read_to_string(d.join("runs")).unwrap_or_default().lines().count();

    let gate = Arc::new(AtomicBool::new(false));
    let g = gate.clone();
    let srv = http(move |a, _, s| {
        // The second volume is slow.
        while a.path.contains("film.part2") && !g.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
        reply(s, "200 OK", "", b"rar");
    });
    let m = Manager::open(&d.join("state"), d.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { sort_by_category: Some(false), extract_archives: Some(true), ..Default::default() }).unwrap();
    let add = |n: &str| m.add(Request { url: srv.url(&format!("/{n}")), ..Default::default() }).unwrap();
    let done = |id: u64| m.get(id).unwrap().status == Status::Done;
    let (one, two, three) = (add("film.part1.rar"), add("film.part2.rar"), add("film.part3.rar"));
    until("the first and the last", || done(one) && done(three)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(), 0, "a volume is still to come");
    gate.store(true, Ordering::SeqCst);
    let out = |id: u64| matches!(m.get(id).unwrap().extracted, Some(Extraction::Done { files: 2, .. }));
    until("extracted, and all three say so", || out(one) && out(two) && out(three)).await;
    assert_eq!(runs(), 1);
    assert_eq!(std::fs::read(d.join("dl/film/two.txt")).unwrap(), b"two\n");

    // Added one after the other: what is here is tried, leaves nothing behind when it is not all, and
    // is tried again with the next.
    let failed = |id: u64| matches!(m.get(id).unwrap().extracted, Some(Extraction::Failed { .. }));
    let a = add("show.part1.rar");
    until("not whole yet", || failed(a)).await;
    let b = add("show.part2.rar");
    until("nor now", || failed(b)).await;
    let left: Vec<_> = std::fs::read_dir(d.join("dl")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.starts_with("show") && !n.ends_with(".rar")).collect();
    assert!(left.is_empty(), "{left:?}");
    let c = add("show.part3.rar");
    until("whole", || out(a) && out(b) && out(c)).await;
    assert!(d.join("dl/show/two.txt").exists());

    // By hand, from any of its volumes.
    m.extract(c).unwrap();
    until("again", || d.join("dl/show (2)/two.txt").exists()).await;
    let _ = std::fs::remove_dir_all(&d);
}
