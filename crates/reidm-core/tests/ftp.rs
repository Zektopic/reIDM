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
