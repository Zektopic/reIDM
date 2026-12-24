// A small FTP server of the tests' own on 127.0.0.1. Included both by the tests in this folder and
// by the engine's own (src/ftp.rs), which can make a disk fail or stall.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
pub struct Server {
    pub files: Mutex<std::collections::HashMap<String, (Vec<u8>, String)>>,
    /// Break the next transfer off after this many bytes.
    pub break_after: Mutex<Option<usize>>,
    /// The commands received, in order.
    pub log: Mutex<Vec<String>>,
    /// Answer `REST` with "not implemented".
    pub no_rest: AtomicBool,
    /// Refuse a session (`421`) while this many are open.
    pub max_sessions: Mutex<Option<usize>>,
    pub open_sessions: AtomicUsize,
    pub refused: AtomicUsize,
    /// Never answer this command, though the connection stays open.
    pub silent_on: Mutex<Option<String>>,
    /// Refuse every `RETR` with `550`.
    pub no_retr: AtomicBool,
    /// Send the file, but never the `226` that says it was sent.
    pub no_226: AtomicBool,
    /// Folders' lists for `MLSD`, by path; without one it is "not implemented".
    pub mlsd: Mutex<std::collections::HashMap<String, String>>,
    /// The same for `LIST`.
    pub list: Mutex<std::collections::HashMap<String, String>>,
}

struct Open<'a>(&'a AtomicUsize);
impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn serve(s: Arc<Server>) -> u16 {
    serve_on(TcpListener::bind("127.0.0.1:0").unwrap(), s)
}

pub fn serve_on(l: TcpListener, s: Arc<Server>) -> u16 {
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
    let now = s.open_sessions.fetch_add(1, Ordering::SeqCst) + 1;
    let _open = Open(&s.open_sessions);
    if s.max_sessions.lock().unwrap().is_some_and(|m| now > m) {
        s.refused.fetch_add(1, Ordering::SeqCst);
        say(&mut w, "421 Too many connections from your address");
        return;
    }
    say(&mut w, "220 test server");
    let mut data: Option<TcpListener> = None;
    let mut rest = 0usize;
    let mut cwd = String::from("/");
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let cmd = line.trim_end().to_string();
        s.log.lock().unwrap().push(cmd.clone());
        let (verb, arg) = cmd.split_once(' ').map(|(a, b)| (a.to_ascii_uppercase(), b.to_string())).unwrap_or((cmd.to_ascii_uppercase(), String::new()));
        if s.silent_on.lock().unwrap().as_deref() == Some(verb.as_str()) {
            continue;
        }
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
            "REST" if s.no_rest.load(Ordering::SeqCst) => say(&mut w, "502 REST not implemented"),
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
                let d = TcpListener::bind((w.local_addr().unwrap().ip(), 0)).unwrap();
                let p = d.local_addr().unwrap().port();
                data = Some(d);
                say(&mut w, &format!("229 Entering Extended Passive Mode (|||{p}|)"));
            }
            "RETR" if s.no_retr.load(Ordering::SeqCst) => say(&mut w, "550 not now"),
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
                if s.no_226.load(Ordering::SeqCst) {
                    continue;
                }
                if cut.is_some() {
                    say(&mut w, "426 connection closed; transfer aborted");
                } else {
                    say(&mut w, "226 done");
                }
            }
            "CWD" if s.mlsd.lock().unwrap().contains_key(&arg) || s.list.lock().unwrap().contains_key(&arg) => {
                cwd = arg;
                say(&mut w, "250 there");
            }
            "CWD" => say(&mut w, "550 no such folder"),
            "MLSD" | "LIST" => {
                let lists = if verb == "MLSD" { &s.mlsd } else { &s.list };
                let text = lists.lock().unwrap().get(&cwd).cloned();
                let (Some(text), Some(d)) = (text, data.take()) else {
                    say(&mut w, "502 not implemented");
                    continue;
                };
                say(&mut w, "150 sending");
                let (mut dc, _) = d.accept().unwrap();
                let _ = dc.write_all(text.as_bytes());
                drop(dc);
                say(&mut w, "226 done");
            }
            "QUIT" => {
                say(&mut w, "221 bye");
                return;
            }
            _ => say(&mut w, "502 not here"),
        }
    }
}

#[allow(dead_code)]
pub fn body(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}
