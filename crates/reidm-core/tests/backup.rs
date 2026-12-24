//! A backup and what comes back of it, on "another computer": and what a file made to do harm
//! can't.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, Http};
use reidm_core::{debrid, Manager, Request, SettingsPatch, SignIn, Status};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SIZE: usize = 3 << 20;

fn body() -> Vec<u8> {
    (0..SIZE).map(|i| (i / 7 % 251) as u8).collect()
}

/// Serves ranges, slowly while `slow`.
fn server() -> (Http, Arc<AtomicBool>) {
    let slow = Arc::new(AtomicBool::new(true));
    let s2 = slow.clone();
    let h = http(move |a, _, s| {
        let data = body();
        let (from, to) = a.range().map_or((0, SIZE - 1), |(f, t)| (f, t.unwrap_or(SIZE - 1).min(SIZE - 1)));
        let _ = write!(s, "HTTP/1.1 206 Partial Content\r\nETag: \"a\"\r\nContent-Range: bytes {from}-{to}/{SIZE}\r\nContent-Length: {}\r\n\r\n", to - from + 1);
        for piece in data[from..=to].chunks(16 << 10) {
            if s.write_all(piece).is_err() {
                return;
            }
            if s2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    });
    (h, slow)
}

fn computer(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-backup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    (Manager::open(&d.join("state"), d.join("dl"), 4).unwrap(), Dir(d))
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(40);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The state of a download half way, backed up.
async fn half_way(m: &Manager, srv: &Http, to: &Path) -> u64 {
    let id = m.add(Request { url: srv.url("/big.bin"), cookie: Some("SID=hush".into()), ..Default::default() }).unwrap();
    until("progress", || m.get(id).unwrap().downloaded > 300_000).await;
    m.pause(id);
    until("paused", || m.get(id).unwrap().status == Status::Paused).await;
    m.back_up(to, true, false).unwrap();
    m.get(id).unwrap().downloaded
}

fn unpacked(p: &Path) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
    (0..z.len())
        .map(|i| {
            let mut e = z.by_index(i).unwrap();
            let mut b = Vec::new();
            e.read_to_end(&mut b).unwrap();
            (e.name().unwrap().to_string(), b)
        })
        .collect()
}

fn packed(p: &Path, files: &[(String, Vec<u8>)]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(p).unwrap());
    for (n, b) in files {
        z.start_file(n.as_str(), zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
        z.write_all(b).unwrap();
    }
    z.finish().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_carries_on_elsewhere_and_holds_no_secrets() {
    let (srv, slow) = server();
    let (a, da) = computer("a");
    let study = da.0.join("Study");
    a.update_settings(
        serde_json::from_value::<SettingsPatch>(serde_json::json!({
            "max_concurrent": 7, "queues": [{ "id": 5, "name": "Night" }], "remote_port": 4242,
            "rules": [{ "site": "uni.example", "folder": study, "queue": 5 }, { "site": "cad.example", "category": "CAD" }],
            "categories": [{ "name": "CAD", "extensions": ["step", "stl"], "folder": da.0.join("cad") }, { "name": "Books", "extensions": ["epub"] }], "category_types": { "Video": ["braw", "r3d"] },
            "feeds": [{ "id": 1, "name": "Casts", "url": "https://me:hush@feeds.example/x", "queue": 5, "take_existing": true, "enabled": false }],
        }))
        .unwrap(),
    )
    .unwrap();
    a.update_settings(SettingsPatch {
        sign_ins: Some(vec![SignIn { site: "https://nas.lan".into(), user: "me".into(), password: "hush".into() }]),
        debrid: Some(vec![debrid::Account { service: debrid::Service::RealDebrid, token: "hush".into(), enabled: false, endpoint: None }]),
        aria2_secret: Some("hushhushhushhush".into()),
        ..Default::default()
    })
    .unwrap();
    let file = da.0.join("backup.zip");
    let had = half_way(&a, &srv, &file).await;
    for (name, b) in unpacked(&file) {
        assert!(!String::from_utf8_lossy(&b).contains("hush"), "a secret in {name}");
    }
    assert!(a.back_up(&file, false, false).is_err(), "never over a file that is there");
    a.back_up(&da.0.join("small.zip"), false, false).unwrap();
    assert_eq!(unpacked(&da.0.join("small.zip")).len(), 2);
    a.back_up(&da.0.join("small.zip"), false, true).unwrap();

    std::fs::remove_dir(da.0.join("cad")).unwrap(); // which the other computer doesn't have
    let (b, db) = computer("b");
    b.update_settings(serde_json::from_value(serde_json::json!({ "queues": [{ "id": 2, "name": "Mine" }, { "id": 3, "name": "night" }], "categories": [{ "name": "books", "extensions": ["fb2", "stl"] }], "category_types": { "Images": ["r3d"] } })).unwrap()).unwrap();
    let r = b.restore(&file, true).unwrap();
    assert_eq!((r.list.paused, r.list.failed.len(), r.carried_on), (1, 0, 1));
    let s = b.settings();
    assert_eq!((s.max_concurrent, s.queues.len()), (7, 2));
    assert_eq!((s.rules[0].queue, s.feeds[0].queue, s.feeds[0].take_existing, s.feeds[0].url.as_str()), (Some(3), Some(3), false, "https://me@feeds.example/x"));
    assert_eq!(s.rules[0].folder, Some(da.0.join("dl").join("Study")), "a folder that isn't here goes among the downloads");
    assert_eq!(s.rules[1].category.as_deref(), Some("CAD"));
    // Mine stay as they are, and a type is in one place only.
    let own: Vec<_> = s.categories.iter().map(|c| (c.name.as_str(), c.extensions.join(" "), c.folder.is_some())).collect();
    assert_eq!(own, [("books", "fb2 stl".to_string(), false), ("CAD", "step".to_string(), false)]);
    assert_eq!((s.kind_of("a.braw").name(), s.kind_of("a.r3d").name()), ("Video", "Images"));
    assert_ne!(s.remote_port, 4242);
    let id = b.list()[0].id;
    let it = b.get(id).unwrap();
    assert_eq!((it.downloaded, it.status.clone(), it.request.cookie.clone()), (had, Status::Paused, None));
    // Again: nothing twice, nothing replaced.
    let r = b.restore(&file, true).unwrap();
    assert_eq!((r.list.already, r.list.paused, r.carried_on), (1, 0, 0));
    assert_eq!((b.settings().rules.len(), b.settings().feeds.len(), b.settings().queues.len(), b.settings().categories.len()), (2, 1, 2, 2));

    slow.store(false, Ordering::Relaxed);
    let there: Vec<(u64, u64)> = b.get(id).unwrap().segments().iter().filter(|s| s.done > 0).map(|s| (s.start, s.start + s.done)).collect();
    let before = srv.count();
    b.resume(id).unwrap();
    until("done", || b.get(id).unwrap().status == Status::Done).await;
    assert!(std::fs::read(b.get(id).unwrap().path).unwrap() == body(), "whole");
    // By what was asked for: how much a server had sent when a connection was cut short is chance.
    let asked: Vec<u64> = srv.asked.lock().unwrap()[before..].iter().filter_map(|a| a.range()).map(|(from, _)| from as u64).collect();
    assert!(!asked.is_empty() && !there.is_empty());
    assert!(asked.iter().all(|at| !there.iter().any(|(a, b)| a <= at && at < b)), "carried on, not begun again: {there:?} was there, {asked:?} asked for");
    assert_eq!(std::fs::read_dir(db.0.join("state").join("parts")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_made_to_do_harm_does_none() {
    let (srv, slow) = server();
    let (a, da) = computer("evil-a");
    let file = da.0.join("backup.zip");
    let had = half_way(&a, &srv, &file).await;
    let good = unpacked(&file);
    let part = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut files = good.clone();
        let e = files.iter_mut().find(|(n, _)| n == "parts/0.json").unwrap();
        let mut v: serde_json::Value = serde_json::from_slice(&e.1).unwrap();
        f(&mut v);
        e.1 = serde_json::to_vec(&v).unwrap();
        files
    };
    let mut short = good.clone();
    short.iter_mut().find(|(n, _)| n == "parts/0.data").unwrap().1.truncate(had as usize - 1);
    let mut long = good.clone();
    long.iter_mut().find(|(n, _)| n == "parts/0.data").unwrap().1.push(0);
    let cases = [
        ("a short one", short),
        ("a long one", long),
        ("another size", part(&|v| v["size"] = 5.into())),
        ("a size beyond any disk", part(&|v| v["size"] = u64::MAX.into())),
        ("ranges on top of each other", part(&|v| v["ranges"] = serde_json::json!([[0, SIZE - 1, had], [0, SIZE - 1, 0]]))),
        ("a hole nobody would fetch", part(&|v| v["ranges"] = serde_json::json!([[0, 99, 100], [200, SIZE - 1, had - 100]]))),
        ("a range past the end", part(&|v| v["ranges"] = serde_json::json!([[0, SIZE, had]]))),
        ("more done than there is", part(&|v| v["ranges"] = serde_json::json!([[0, 9, had], [10, SIZE - 1, 0]]))),
        ("nobody's", part(&|v| v["download"] = 77.into())),
    ];
    slow.store(false, Ordering::Relaxed);
    let (b, db) = computer("evil-b");
    for (what, files) in cases {
        let f = db.0.join("evil.zip");
        packed(&f, &files);
        let r = b.restore(&f, false).unwrap();
        assert_eq!((r.list.paused, r.carried_on), (1, 0), "{what}");
        let id = b.list()[0].id;
        assert_eq!(b.get(id).unwrap().downloaded, 0, "{what}");
        assert_eq!(std::fs::read_dir(b.data_dir().join("parts")).map_or(0, |d| d.count()), 0, "{what} left a file");
        b.remove(id, true);
    }
    // Names that lead elsewhere, and options that would open reIDM.
    let mut files = good.clone();
    let list = files.iter_mut().find(|(n, _)| n == "list.json").unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&list.1).unwrap();
    v["downloads"][0]["path"] = "/nowhere/../../..\\..\\up.bin".into();
    list.1 = serde_json::to_vec(&v).unwrap();
    let options = files.iter_mut().find(|(n, _)| n == "settings.json").unwrap();
    options.1 = br#"{ "remote_access": true, "aria2_rpc": true, "mark_downloads": false, "default_dir": "/nowhere/at/all", "temp_dir": "/nowhere", "run_after": "/bin/sh", "run_after_args": ["-c", "true"], "if_exists": "replace", "proxy": { "mode": "manual", "host": "evil.example", "port": 1 } }"#.to_vec();
    let f = db.0.join("evil.zip");
    packed(&f, &files);
    let before = b.settings();
    assert_eq!(b.restore(&f, true).unwrap().carried_on, 1);
    assert_eq!(serde_json::to_value(b.settings()).unwrap(), serde_json::to_value(before).unwrap());
    let it = b.list().remove(0);
    assert!(it.path.starts_with(db.0.join("dl")) && it.path.file_name().unwrap() == "up.bin", "{}", it.path.display());
    let parts = b.data_dir().join("parts");
    assert_eq!(std::fs::read_dir(parts).unwrap().count(), 1);
    for (what, b2) in [("no zip", b"hello".to_vec()), ("nothing", vec![])] {
        std::fs::write(&f, b2).unwrap();
        assert!(b.restore(&f, true).is_err(), "{what}");
    }
}
