//! FTP downloads, against a small FTP server of the test's own on 127.0.0.1: what reIDM asks of
//! it, a transfer broken off part way and resumed with `REST`, and a file that changed on the
//! server between the two.

#[path = "common/ftp_server.rs"]
mod ftp_server;

use ftp_server::{body, serve, Server};
use reidm_core::{AddOptions, Manager, Request, SettingsPatch, Status};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn manager(name: &str) -> (Manager, PathBuf) {
    let d = std::env::temp_dir().join(format!("reidm-ftp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    (Manager::open(&d.join("state"), d.join("dl"), 4).unwrap(), d)
}

async fn until(m: &Manager, id: u64, what: impl Fn(&Status) -> bool) -> reidm_core::Item {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if what(&it.status) {
            return it;
        }
        assert!(Instant::now() < end, "still {:?}", it.status);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_fetched_over_ftp_byte_for_byte() {
    let s = Arc::new(Server::default());
    let data = body(700_000, 3);
    s.files.lock().unwrap().insert("/pub/a file.bin".into(), (data.clone(), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("ok");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/pub/a%20file.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    assert_eq!(it.path.file_name().unwrap(), "a file.bin");
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    assert_eq!((it.size, it.downloaded), (Some(700_000), 700_000));
    let log = s.log.lock().unwrap().join("\n");
    assert!(log.contains("USER me") && log.contains("TYPE I") && log.contains("RETR /pub/a file.bin"), "{log}");
    // A wrong password is a failure that says so.
    s.files.lock().unwrap().insert("/other.bin".into(), (body(10, 1), "20261201120000".into()));
    let id = m.add(Request { url: format!("ftp://me:nope@127.0.0.1:{port}/other.bin"), dir: Some(d.join("dl2")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    let Status::Failed(why) = it.status else { panic!("{:?}", it.status) };
    assert!(why.contains("refused to sign in"), "{why}");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_saved_for_the_server_signs_in() {
    let s = Arc::new(Server::default());
    s.files.lock().unwrap().insert("/f.bin".into(), (body(9_000, 3), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("saved");
    let sign_ins = vec![reidm_core::SignIn { site: format!("ftp://127.0.0.1:{port}"), user: "me".into(), password: "secret".into() }];
    m.update_settings(SettingsPatch { sign_ins: Some(sign_ins), ..Default::default() }).unwrap();
    // Without a name in the address, and with only the name, as an exported list has it.
    for url in [format!("ftp://127.0.0.1:{port}/f.bin"), format!("ftp://me@127.0.0.1:{port}/f.bin")] {
        let id = m.add_checked(Request { url, ..Default::default() }, AddOptions::default()).await.unwrap().id;
        assert_eq!(until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await.status, Status::Done);
        m.remove(id, true);
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_transfer_resumes_where_it_stopped() {
    let s = Arc::new(Server::default());
    let data = body(900_000, 7);
    s.files.lock().unwrap().insert("/big.bin".into(), (data.clone(), "20261201120000".into()));
    *s.break_after.lock().unwrap() = Some(300_000);
    let port = serve(s.clone());
    let (m, d) = manager("resume");
    let url = format!("ftp://me:secret@127.0.0.1:{port}/big.bin");
    let id = m.add(Request { url, dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert!(matches!(it.status, Status::Failed(_)), "the first transfer was broken off: {:?}", it.status);
    assert!(it.downloaded >= 100_000 && it.downloaded <= 300_000, "kept what arrived: {}", it.downloaded);
    m.resume(id).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data, "bytes must be exactly the file");
    assert!(s.log.lock().unwrap().iter().any(|c| c.starts_with("REST ") && c != "REST 0"), "resumed with REST");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_changed_on_the_server_is_never_continued() {
    let s = Arc::new(Server::default());
    s.files.lock().unwrap().insert("/v.bin".into(), (body(600_000, 1), "20261201120000".into()));
    *s.break_after.lock().unwrap() = Some(200_000);
    let port = serve(s.clone());
    let (m, d) = manager("changed");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/v.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    // A new version, same size, another date.
    s.files.lock().unwrap().insert("/v.bin".into(), (body(600_000, 9), "20261205090000".into()));
    m.resume(id).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    let Status::Failed(why) = it.status else { panic!("continued onto a different file: {:?}", it.status) };
    assert!(why.contains("changed on the server"), "{why}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The ranges each `REST` asked for, in order.
fn rests(s: &Server) -> Vec<u64> {
    s.log.lock().unwrap().iter().filter_map(|c| c.strip_prefix("REST ").and_then(|n| n.parse().ok())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_big_file_comes_over_several_connections() {
    let s = Arc::new(Server::default());
    let data = body(3 << 20, 5);
    s.files.lock().unwrap().insert("/iso/big.iso".into(), (data.clone(), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("several");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/iso/big.iso"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data, "bytes must be exactly the file");
    let r = rests(&s);
    let quarter = (3u64 << 20) / 4;
    for start in [quarter, 2 * quarter, 3 * quarter] {
        assert!(r.contains(&start), "a connection began at {start}: {r:?}");
    }
    let retrs = s.log.lock().unwrap().iter().filter(|c| c.starts_with("RETR ")).count();
    assert!(retrs >= 4, "a transfer per range: {retrs}");
    let logins = s.log.lock().unwrap().iter().filter(|c| c.as_str() == "USER me").count();
    assert!(logins >= 4, "four sessions: {logins}");

    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_lets_in_two_still_gives_the_file_and_is_remembered() {
    let s = Arc::new(Server::default());
    *s.max_sessions.lock().unwrap() = Some(2);
    let data = body(3 << 20, 6);
    s.files.lock().unwrap().insert("/a.bin".into(), (data.clone(), "20261201120000".into()));
    s.files.lock().unwrap().insert("/b.bin".into(), (body(2 << 20, 8), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("two");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/a.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    let refused = s.refused.load(std::sync::atomic::Ordering::SeqCst);
    assert!(refused > 0, "four asked of a server that lets in two");
    assert_eq!(m.host_limits().first().map(|(_, l)| l.connections), Some(2), "{:?}", m.host_limits());
    // Wait for the test server's worker threads from the first download to observe EOF
    // and decrement open_sessions before starting the second download.
    let settle = Instant::now() + Duration::from_secs(5);
    while s.open_sessions.load(std::sync::atomic::Ordering::SeqCst) > 0 && Instant::now() < settle {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(s.open_sessions.load(std::sync::atomic::Ordering::SeqCst), 0, "first download sessions did not close");
    // The next download from it asks for no more than two.
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/b.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(s.refused.load(std::sync::atomic::Ordering::SeqCst), refused, "none refused the second time");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_range_cut_off_is_taken_up_again_in_the_same_run() {
    let s = Arc::new(Server::default());
    let data = body(3 << 20, 9);
    s.files.lock().unwrap().insert("/cut.bin".into(), (data.clone(), "20261201120000".into()));
    *s.break_after.lock().unwrap() = Some(200_000);
    let port = serve(s.clone());
    let (m, d) = manager("cut");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/cut.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "carried on without being resumed by hand: {:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data, "bytes must be exactly the file");
    let quarter = (3u64 << 20) / 4;
    assert!(rests(&s).iter().any(|r| r % quarter != 0), "the cut range went on from where it stopped: {:?}", rests(&s));
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_rest_gets_one_plain_connection() {
    let s = Arc::new(Server::default());
    s.no_rest.store(true, std::sync::atomic::Ordering::SeqCst);
    let data = body(2 << 20, 4);
    s.files.lock().unwrap().insert("/plain.bin".into(), (data.clone(), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("norest");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/plain.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    let retrs = s.log.lock().unwrap().iter().filter(|c| c.starts_with("RETR ")).count();
    assert_eq!(retrs, 1, "one transfer, from the start");
    let _ = std::fs::remove_dir_all(&d);
}

/// Where the unfinished data of download `id` is.
fn part_of(d: &std::path::Path, id: u64) -> PathBuf {
    let parts = d.join("state/parts");
    std::fs::read_dir(&parts).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&format!("{id}-"))).expect("a part file")
}

#[tokio::test(flavor = "multi_thread")]
async fn over_several_connections_a_lost_part_file_means_starting_again() {
    let s = Arc::new(Server::default());
    let data = body(8 << 20, 11);
    s.files.lock().unwrap().insert("/lost.bin".into(), (data.clone(), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("lost");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/lost.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while m.get(id).unwrap().downloaded < 1 << 20 {
        assert!(Instant::now() < end, "it never got going");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    m.pause(id);
    let it = until(&m, id, |s| *s == Status::Paused).await;
    assert!(it.segments().len() > 1 && it.downloaded < 8 << 20, "paused part way over several connections: {}", it.downloaded);
    std::fs::remove_file(part_of(&d, id)).unwrap();
    m.resume(id).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data, "the part of the file that was lost was never fetched again");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_never_sends_the_file_is_given_up_on() {
    let s = Arc::new(Server::default());
    s.no_retr.store(true, std::sync::atomic::Ordering::SeqCst);
    s.files.lock().unwrap().insert("/no.bin".into(), (body(2 << 20, 1), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("never");
    m.update_settings(SettingsPatch { retries: Some(1), retry_wait_secs: Some(1), ..Default::default() }).unwrap();
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/no.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    let Status::Failed(why) = it.status else { panic!("{:?}", it.status) };
    assert!(why.contains("would not send") && why.contains("550"), "{why}");
    let logins = s.log.lock().unwrap().iter().filter(|c| c.as_str() == "USER me").count();
    assert!(logins <= 8, "two tries for each of four connections, not {logins}");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_goes_quiet_ends_the_download_and_pause_does_not_wait_for_it() {
    let s = Arc::new(Server::default());
    s.files.lock().unwrap().insert("/quiet.bin".into(), (body(2 << 20, 1), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("quiet");
    m.update_settings(SettingsPatch { connect_timeout_secs: Some(5), retries: Some(1), retry_wait_secs: Some(1), ..Default::default() }).unwrap();
    let url = format!("ftp://me:secret@127.0.0.1:{port}/quiet.bin");
    *s.silent_on.lock().unwrap() = Some("SIZE".into());
    let id = m.add(Request { url, dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    let Status::Failed(why) = it.status else { panic!("{:?}", it.status) };
    assert!(why.contains("did not answer"), "{why}");
    // Whatever it goes quiet on, a Pause ends the wait at once.
    for verb in ["PASS", "SIZE", "MDTM", "REST", "RETR"] {
        *s.silent_on.lock().unwrap() = Some(verb.into());
        s.log.lock().unwrap().clear();
        m.resume(id).unwrap();
        let end = Instant::now() + Duration::from_secs(4);
        while !s.log.lock().unwrap().iter().any(|c| c.starts_with(verb)) {
            assert!(Instant::now() < end, "{verb} was never asked");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let asked = Instant::now();
        m.pause(id);
        until(&m, id, |s| *s == Status::Paused).await;
        assert!(asked.elapsed() < Duration::from_secs(1), "quiet on {verb}: {:?} to pause", asked.elapsed());
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_file_is_not_held_up_by_a_missing_goodbye() {
    let s = Arc::new(Server::default());
    s.no_226.store(true, std::sync::atomic::Ordering::SeqCst);
    let data = body(300_000, 2);
    s.files.lock().unwrap().insert("/bye.bin".into(), (data.clone(), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("bye");
    let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/bye.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "every byte SIZE promised is here");
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_file_that_could_not_be_moved_is_not_fetched_again() {
    let s = Arc::new(Server::default());
    // A server that can't resume, so the bytes can't be asked for a second time in part.
    s.no_rest.store(true, std::sync::atomic::Ordering::SeqCst);
    let data = body(300_000, 2);
    s.files.lock().unwrap().insert("/move.bin".into(), (data.clone(), "20261201120000".into()));
    let port = serve(s.clone());
    let (m, d) = manager("move");
    let dl = d.join("dl");
    let opts = AddOptions { later: true, ..Default::default() };
    let id = m.add_with(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/move.bin"), dir: Some(dl.clone()), ..Default::default() }, opts).unwrap().id;
    // Its folder can't be made: something else has its name.
    std::fs::remove_dir_all(&dl).unwrap();
    std::fs::write(&dl, b"in the way").unwrap();
    m.resume(id).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert!(matches!(it.status, Status::Failed(_)), "{:?}", it.status);
    std::fs::remove_file(&dl).unwrap();
    m.resume(id).unwrap();
    let it = until(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    let retrs = s.log.lock().unwrap().iter().filter(|c| c.starts_with("RETR ")).count();
    assert_eq!(retrs, 1, "it was here already");
    let _ = std::fs::remove_dir_all(&d);
}
