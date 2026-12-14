//! FTP downloads, against a small FTP server of the test's own on 127.0.0.1: what reIDM asks of
//! it, a transfer broken off part way and resumed with `REST`, and a file that changed on the
//! server between the two.

use reidm_core::{Manager, Request, Status};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Server {
    files: Mutex<std::collections::HashMap<String, (Vec<u8>, String)>>,
    /// Break the next transfer off after this many bytes.
    break_after: Mutex<Option<usize>>,
    /// The commands received, in order.
    log: Mutex<Vec<String>>,
    /// Answer `REST` with "not implemented".
    no_rest: std::sync::atomic::AtomicBool,
    /// Refuse a session (`421`) while this many are open.
    max_sessions: Mutex<Option<usize>>,
    open_sessions: std::sync::atomic::AtomicUsize,
    refused: std::sync::atomic::AtomicUsize,
}

struct Open<'a>(&'a std::sync::atomic::AtomicUsize);
impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn serve(s: Arc<Server>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let s = s.clone();
            std::thread::spawn(move || session(s, c));
        }
    });
    port
}

fn session(s: Arc<Server>, c: TcpStream) {
    let mut w = c.try_clone().unwrap();
    let mut r = BufReader::new(c);
    let say = |w: &mut TcpStream, m: &str| {
        let _ = w.write_all(format!("{m}\r\n").as_bytes());
    };
    let now = s.open_sessions.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let _open = Open(&s.open_sessions);
    if s.max_sessions.lock().unwrap().is_some_and(|m| now > m) {
        s.refused.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        say(&mut w, "421 Too many connections from your address");
        return;
    }
    say(&mut w, "220 test server");
    let mut data: Option<TcpListener> = None;
    let mut rest = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let cmd = line.trim_end().to_string();
        s.log.lock().unwrap().push(cmd.clone());
        let (verb, arg) = cmd.split_once(' ').map(|(a, b)| (a.to_ascii_uppercase(), b.to_string())).unwrap_or((cmd.to_ascii_uppercase(), String::new()));
        match verb.as_str() {
            "USER" => say(&mut w, if arg == "me" { "331 password please" } else { "530 who?" }),
            "PASS" => say(&mut w, if arg == "secret" { "230 in" } else { "530 wrong" }),
            "TYPE" => say(&mut w, "200 ok"),
            "SIZE" => match s.files.lock().unwrap().get(&arg) {
                Some((b, _)) => say(&mut w, &format!("213 {}", b.len())),
                None => say(&mut w, "550 no such file"),
            },
            "MDTM" => match s.files.lock().unwrap().get(&arg) {
                Some((_, t)) => say(&mut w, &format!("213 {t}")),
                None => say(&mut w, "550 no such file"),
            },
            "REST" if s.no_rest.load(std::sync::atomic::Ordering::SeqCst) => say(&mut w, "502 REST not implemented"),
            "REST" => {
                rest = arg.parse().unwrap_or(0);
                say(&mut w, "350 restarting");
            }
            "PASV" => {
                let d = TcpListener::bind("127.0.0.1:0").unwrap();
                let p = d.local_addr().unwrap().port();
                data = Some(d);
                say(&mut w, &format!("227 Entering Passive Mode (127,0,0,1,{},{})", p >> 8, p & 255));
            }
            "EPSV" => {
                let d = TcpListener::bind("127.0.0.1:0").unwrap();
                let p = d.local_addr().unwrap().port();
                data = Some(d);
                say(&mut w, &format!("229 Entering Extended Passive Mode (|||{p}|)"));
            }
            "RETR" => {
                let file = s.files.lock().unwrap().get(&arg).cloned();
                let (Some((body, _)), Some(d)) = (file, data.take()) else {
                    say(&mut w, "550 no such file");
                    continue;
                };
                say(&mut w, "150 sending");
                let (mut dc, _) = d.accept().unwrap();
                let from = rest.min(body.len());
                rest = 0;
                let cut = s.break_after.lock().unwrap().take();
                let to = cut.map(|n| (from + n).min(body.len())).unwrap_or(body.len());
                for chunk in body[from..to].chunks(16 * 1024) {
                    if dc.write_all(chunk).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                drop(dc);
                if cut.is_some() {
                    say(&mut w, "426 connection closed; transfer aborted");
                } else {
                    say(&mut w, "226 done");
                }
            }
            "QUIT" => {
                say(&mut w, "221 bye");
                return;
            }
            _ => say(&mut w, "502 not here"),
        }
    }
}

fn body(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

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
