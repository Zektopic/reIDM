// A web server on 127.0.0.1 whose every answer the test writes itself, byte for byte: for servers
// that behave in ways a proper one doesn't.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// One request, as it came.
#[derive(Clone)]
pub struct Asked {
    #[allow(dead_code)]
    pub path: String,
    /// Every header, names in lower case.
    pub headers: Vec<(String, String)>,
}

impl Asked {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// `(first, last)` of a `Range` header; `last` is `None` when it was left open.
    #[allow(dead_code)]
    pub fn range(&self) -> Option<(usize, Option<usize>)> {
        let (a, b) = self.header("range")?.strip_prefix("bytes=")?.split_once('-')?;
        Some((a.parse().ok()?, b.parse().ok()))
    }
}

pub struct Http {
    pub port: u16,
    pub asked: Arc<Mutex<Vec<Asked>>>,
}

#[allow(dead_code)]
impl Http {
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn count(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// `answer` gets the request, its number (from 0) and the connection, which is closed when it
/// returns.
pub fn http(answer: impl Fn(&Asked, usize, &mut TcpStream) + Send + Sync + 'static) -> Http {
    http_on(TcpListener::bind("127.0.0.1:0").unwrap(), answer)
}

pub fn http_on(l: TcpListener, answer: impl Fn(&Asked, usize, &mut TcpStream) + Send + Sync + 'static) -> Http {
    let port = l.local_addr().unwrap().port();
    let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
    let (seen, answer, count) = (asked.clone(), Arc::new(answer), Arc::new(AtomicUsize::new(0)));
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let (seen, answer, count) = (seen.clone(), answer.clone(), count.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                    }
                }
                let a = Asked { path, headers };
                seen.lock().unwrap().push(a.clone());
                answer(&a, count.fetch_add(1, Ordering::SeqCst), &mut s);
            });
        }
    });
    Http { port, asked }
}

/// A whole answer: `status`, further `headers` (each ended by `\r\n`) and the body.
#[allow(dead_code)]
pub fn reply(s: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let _ = s.write_all(format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
    let _ = s.write_all(body);
}

/// A file, in the range asked for.
#[allow(dead_code)]
pub fn ranged(a: &Asked, s: &mut TcpStream, data: &[u8]) {
    match a.range() {
        Some((from, to)) => {
            let to = to.unwrap_or(usize::MAX).min(data.len() - 1);
            reply(s, "206 Partial Content", &format!("Content-Range: bytes {from}-{to}/{}\r\n", data.len()), &data[from..=to]);
        }
        None => reply(s, "200 OK", "", data),
    }
}
