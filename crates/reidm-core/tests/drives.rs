//! Downloads to another drive than the one reIDM's data folder is on: they are put together on
//! the drive they are for, and nothing is left there when they are done or taken away. Linux's
//! `/dev/shm` is a drive of its own; where it isn't (some containers) there is nothing to show.
#![cfg(target_os = "linux")]

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, Http};
use reidm_core::{Item, Manager, Request, SettingsPatch, Status};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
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

/// A server that takes a second or two over the file, in the ranges asked for.
fn slow() -> Http {
    http(|a, _, s| {
        let data = body();
        let (from, to) = a.range().map_or((0, SIZE - 1), |(f, t)| (f, t.unwrap_or(SIZE - 1).min(SIZE - 1)));
        let _ = write!(s, "HTTP/1.1 206 Partial Content\r\nETag: \"a\"\r\nContent-Range: bytes {from}-{to}/{SIZE}\r\nContent-Length: {}\r\n\r\n", to - from + 1);
        for piece in data[from..=to].chunks(16 << 10) {
            if s.write_all(piece).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    })
}

/// reIDM with its data on one drive and the downloads on another.
fn two_drives(name: &str) -> Option<(Manager, PathBuf, [Dir; 2])> {
    let tag = format!("reidm-drives-{name}-{}", std::process::id());
    let (here, there) = (std::env::temp_dir().join(&tag), Path::new("/dev/shm").join(&tag));
    for d in [&here, &there] {
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).ok()?;
    }
    let dirs = [Dir(here.clone()), Dir(there.clone())];
    if here.metadata().ok()?.dev() == there.metadata().ok()?.dev() {
        return None;
    }
    let dl = there.join("dl");
    let m = Manager::open(&here.join("state"), dl.clone(), 4).unwrap();
    m.update_settings(SettingsPatch { min_free_space_mib: Some(0), sort_by_category: Some(false), ..Default::default() }).unwrap();
    Some((m, dl, dirs))
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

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

async fn done(m: &Manager, id: u64) -> Item {
    let it = until(m, id, "the end", |i| matches!(i.status, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == body(), "the file is whole");
    it
}

fn get(m: &Manager, srv: &Http, name: &str) -> u64 {
    m.add(Request { url: srv.url(name), ..Default::default() }).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_is_written_on_the_drive_it_is_for() {
    let Some((m, dl, _dirs)) = two_drives("there") else { return };
    let srv = slow();
    let id = get(&m, &srv, "/film.bin");
    until(&m, id, "progress", |i| i.downloaded > 0).await;
    assert_eq!(names(&dl), [".reidm-parts"]);
    assert_eq!(names(&dl.join(".reidm-parts")), [format!("{id}-film.bin.reidm")]);
    assert_eq!(names(&m.temp_dir()), [""; 0], "nothing on the drive of reIDM's data");
    done(&m, id).await;
    assert_eq!(names(&dl), ["film.bin"], "the folder went with the last unfinished download");
    assert_eq!(m.free_space().len(), 1, "one drive matters here");

    // To a folder on that drive that isn't among the downloads: the one folder is used still.
    let id = m.add(Request { url: srv.url("/other.bin"), dir: Some(dl.with_file_name("else")), ..Default::default() }).unwrap();
    until(&m, id, "progress", |i| i.downloaded > 0).await;
    assert_eq!(names(&dl.join(".reidm-parts")).len(), 1);
    m.remove(id, false);
    let end = Instant::now() + Duration::from_secs(10);
    while names(&dl) != ["film.bin"] {
        assert!(Instant::now() < end, "left behind: {:?}", names(&dl.join(".reidm-parts")));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_temporary_folder_is_obeyed_and_one_begun_stays_where_it_is() {
    let Some((m, dl, dirs)) = two_drives("chosen") else { return };
    let srv = slow();
    let temp = dirs[0].0.join("temp");
    m.update_settings(SettingsPatch { temp_dir: Some(temp.clone()), ..Default::default() }).unwrap();
    let id = get(&m, &srv, "/a.bin");
    until(&m, id, "progress", |i| i.downloaded > 0).await;
    assert_eq!((names(&temp).len(), names(&dl).len()), (1, 0));
    m.pause(id);
    let had = until(&m, id, "paused", |i| i.status == Status::Paused).await.downloaded;
    m.update_settings(SettingsPatch { temp_dir: Some(PathBuf::new()), ..Default::default() }).unwrap();
    m.resume(id).unwrap();
    assert!(until(&m, id, "more", |i| i.downloaded > had).await.downloaded > had);
    assert_eq!((names(&temp).len(), names(&dl).len()), (1, 0), "still there");
    done(&m, id).await;
    assert_eq!((names(&temp).len(), names(&dl).len()), (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_takes_no_parts_is_not_used_and_another_s_are_left_alone() {
    let Some((m, dl, _dirs)) = two_drives("refused") else { return };
    let srv = slow();
    let beside = dl.join(".reidm-parts");
    // Another reIDM's part, of the same number and name.
    std::fs::create_dir_all(&beside).unwrap();
    std::fs::write(beside.join("1-a.bin.reidm"), b"another's").unwrap();
    let a = get(&m, &srv, "/a.bin");
    assert_eq!(a, 1);
    until(&m, a, "progress", |i| i.downloaded > 0).await;
    assert_eq!(names(&beside), ["1-a.bin.reidm", "1.1-a.bin.reidm"]);
    done(&m, a).await;
    m.remove(a, true);
    let waiting = m.add_with(Request { url: srv.url("/w.bin"), ..Default::default() }, reidm_core::AddOptions { later: true, ..Default::default() }).unwrap().id;
    std::fs::write(beside.join(format!("{waiting}-w.bin.reidm")), b"another's").unwrap();
    m.remove(waiting, true);
    assert_eq!(names(&beside), ["1-a.bin.reidm".to_string(), format!("{waiting}-w.bin.reidm")], "neither is this reIDM's to delete");
    assert_eq!(std::fs::read(beside.join("1-a.bin.reidm")).unwrap(), b"another's");
    // One that nobody else may write to.
    std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root is stopped by no mode: nothing to show then.
    if std::fs::write(beside.join("probe"), b"").is_err() {
        let b = get(&m, &srv, "/b.bin");
        until(&m, b, "progress", |i| i.downloaded > 0).await;
        assert_eq!(names(&m.temp_dir()), [format!("{b}-b.bin.reidm")]);
        done(&m, b).await;
        assert_eq!(names(&m.temp_dir()), [""; 0]);
    }
    // For the test's own cleaning up.
    std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drive_that_is_not_connected_does_not_start_the_download_again() {
    let Some((m, dl, _dirs)) = two_drives("away") else { return };
    let srv = slow();
    let id = get(&m, &srv, "/a.bin");
    until(&m, id, "progress", |i| i.downloaded > 0).await;
    m.pause(id);
    let had = until(&m, id, "paused", |i| i.status == Status::Paused).await.downloaded;
    let away = dl.with_file_name("away");
    std::fs::rename(&dl, &away).unwrap();
    m.resume(id).unwrap();
    let it = until(&m, id, "the end", |i| matches!(i.status, Status::Done | Status::Failed(_))).await;
    let Status::Failed(why) = &it.status else { panic!("{:?}", it.status) };
    assert!(why.contains("connect the drive"), "{why}");
    assert_eq!(it.downloaded, had, "what it has still counts");
    let _ = std::fs::remove_dir_all(&dl);
    std::fs::rename(&away, &dl).unwrap();
    m.resume(id).unwrap();
    done(&m, id).await;
    assert_eq!(names(&dl), ["a.bin"]);
}
