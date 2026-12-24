//! The headers a download is asked with: to see, to change, and to paste from the browser.
//!
//! Most are the request's own fields, as the browser gave them. Any other is kept in
//! [`Request::headers`], and treated as if it signed somebody in, since many do (`X-Api-Key`): it goes
//! to the host it was given for and no further (`follow.rs`, [`Request::hide_secrets`]), and what it
//! says is not shown again.

use crate::{ftp, Manager, Request, Status};
use anyhow::{anyhow, bail, Result};
use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

/// A header beyond those a [`Request`] has a field for.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl std::fmt::Debug for Header {
    /// Without its value, which may sign somebody in.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// A header as it is shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub name: String,
    /// `None` for one that is secret.
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub secret: bool,
}

/// The most headers, and the longest one, that a download may have.
const MOST: usize = 40;
const LONGEST: usize = 16 << 10;

/// Those reIDM sends or leaves out itself, for the download to work at all: which part of the file, how
/// it may be packed, where to. The browser's own copy of them is for another request.
fn is_reidms(name: &str) -> bool {
    matches!(
        name,
        "host" | "range" | "connection" | "content-length" | "content-type" | "transfer-encoding" | "accept-encoding" | "te" | "trailer" | "upgrade" | "expect" | "keep-alive"
    ) || name.starts_with("if-")
        || name.starts_with("proxy-")
        || name.starts_with(':')
}

/// Those that say nothing of who is asking, and can be shown.
fn is_harmless(name: &str) -> bool {
    matches!(name, "referer" | "user-agent" | "accept" | "accept-language" | "origin" | "dnt" | "pragma" | "cache-control" | "priority" | "x-requested-with" | "upgrade-insecure-requests") || name.starts_with("sec-")
}

fn checked(name: &str, value: &str) -> Result<()> {
    if HeaderName::from_bytes(name.as_bytes()).is_err() {
        bail!("{name:?} is not a header's name");
    }
    if is_reidms(&name.to_ascii_lowercase()) {
        bail!("reIDM decides about {name} itself: it says which part of the file is asked for, and how");
    }
    if value.len() > LONGEST || HeaderValue::from_bytes(value.as_bytes()).is_err() {
        bail!("what {name} is to say must be one line of at most {} KiB", LONGEST >> 10);
    }
    Ok(())
}

impl Request {
    /// The field for the header `name` (in lower case), where there is one.
    fn field(&mut self, name: &str) -> Option<&mut Option<String>> {
        Some(match name {
            "referer" => &mut self.referer,
            "user-agent" => &mut self.user_agent,
            "cookie" => &mut self.cookie,
            "authorization" => &mut self.authorization,
            _ => return None,
        })
    }

    fn put(&mut self, name: &str, value: Option<String>) {
        let lower = name.to_ascii_lowercase();
        if lower == "cookie" {
            // Those of the browser's that went along are the old ones.
            self.site_cookies.clear();
        }
        if let Some(f) = self.field(&lower) {
            *f = value;
            return;
        }
        self.headers.retain(|h| !h.name.eq_ignore_ascii_case(name));
        self.headers.extend(value.map(|value| Header { name: name.to_string(), value }));
    }

    fn all(&self) -> Vec<Header> {
        let fields = [("Referer", &self.referer), ("User-Agent", &self.user_agent), ("Cookie", &self.cookie), ("Authorization", &self.authorization)];
        let own = fields.into_iter().filter_map(|(name, v)| Some(Header { name: name.into(), value: v.clone()? }));
        own.chain(self.headers.iter().cloned()).collect()
    }

    /// Whether every header beyond the fields may be sent.
    pub(crate) fn check_headers(&self) -> Result<()> {
        if self.headers.len() > MOST {
            bail!("that is more than {MOST} headers");
        }
        self.headers.iter().try_for_each(|h| checked(&h.name, &h.value))
    }
}

/// What was pasted: headers, and the address they were for if it says one.
#[derive(Debug, Default, PartialEq)]
struct Pasted {
    headers: Vec<Header>,
    url: Option<String>,
}

/// `text` as a shell would take it apart: quotes, `\` and the line it continues, and `$'…'`.
fn words(text: &str) -> Vec<String> {
    // Chrome's "Copy as cURL (cmd)" puts `^` before every sign that means something to Windows.
    let text = if text.contains("^\"") {
        let mut out = String::new();
        let mut it = text.chars();
        while let Some(c) = it.next() {
            match c {
                '^' => out.extend(it.next().filter(|c| !matches!(c, '\r' | '\n'))),
                c => out.push(c),
            }
        }
        out
    } else {
        text.to_string()
    };
    let (mut out, mut word) = (Vec::new(), None::<String>);
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            c if c.is_whitespace() => out.extend(word.take()),
            '\'' => {
                let w = word.get_or_insert_default();
                w.extend(it.by_ref().take_while(|c| *c != '\''));
            }
            '$' if it.peek() == Some(&'\'') => {
                it.next();
                let w = word.get_or_insert_default();
                while let Some(c) = it.next().filter(|c| *c != '\'') {
                    if c != '\\' {
                        w.push(c);
                        continue;
                    }
                    match it.next() {
                        Some('u') => {
                            let hex: String = it.by_ref().take(4).collect();
                            w.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                        }
                        // A line break in a header is another header: it stays, and is refused later.
                        Some('n') => w.push('\n'),
                        Some('r') => w.push('\r'),
                        other => w.extend(other),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                while let Some(c) = it.next().filter(|c| *c != '"') {
                    w.extend(if c == '\\' { it.next() } else { Some(c) });
                }
            }
            '\\' => match it.next() {
                Some('\r') => _ = it.next_if_eq(&'\n'),
                Some('\n') | None => {}
                Some(c) => word.get_or_insert_default().push(c),
            },
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// Headers from what a browser's developer tools copy: `Name: value` lines, or a cURL command. Those
/// that are reIDM's to decide are passed over, as is what isn't a header.
fn parse(text: &str) -> Pasted {
    let mut out = Pasted::default();
    let mut take = |name: &str, value: &str| {
        let name = name.trim();
        if !name.is_empty() && !is_reidms(&name.to_ascii_lowercase()) {
            out.headers.push(Header { name: name.to_string(), value: value.trim().to_string() });
        }
    };
    let trimmed = text.trim_start();
    if !trimmed.get(..5).is_some_and(|c| c.eq_ignore_ascii_case("curl ")) {
        for line in text.lines() {
            // `:authority` and the like of HTTP/2 begin with the colon.
            // An address on a line of its own looks like one too.
            if let Some((name, value)) = line.split_once(':').filter(|(n, v)| !n.trim().is_empty() && !n.trim().contains(' ') && !v.starts_with("//")) {
                take(name, value);
            }
        }
        return out;
    }
    let mut it = words(trimmed).into_iter().skip(1);
    let mut url = None;
    while let Some(w) = it.next() {
        match w.as_str() {
            "-H" | "--header" => {
                if let Some((n, v)) = it.next().as_deref().and_then(|h| h.split_once(':')) {
                    take(n, v);
                }
            }
            "-b" | "--cookie" => take("Cookie", &it.next().unwrap_or_default()),
            "-A" | "--user-agent" => take("User-Agent", &it.next().unwrap_or_default()),
            "-e" | "--referer" => take("Referer", &it.next().unwrap_or_default()),
            "--url" => url = it.next(),
            // What takes a value that is no address.
            "-X" | "--request" | "-d" | "--data" | "--data-raw" | "--data-binary" | "-o" | "--output" | "-u" | "--user" | "-x" | "--proxy" => _ = it.next(),
            w if w.starts_with('-') => {}
            w => url = Some(w.to_string()),
        }
    }
    out.url = url;
    out
}

impl Manager {
    /// The headers download `id` is asked with, without what the secret ones say.
    pub fn headers_of(&self, id: u64) -> Result<Vec<Shown>> {
        let it = self.get(id).ok_or_else(|| anyhow!("no such download {id}"))?;
        let show = |h: Header| {
            let secret = !is_harmless(&h.name.to_ascii_lowercase());
            Shown { value: Some(h.value).filter(|_| !secret), name: h.name, secret }
        };
        Ok(it.request.all().into_iter().map(show).collect())
    }

    /// Ask with these headers from now on, and no others. A secret one without a value stays as it is.
    pub fn set_headers(&self, id: u64, list: Vec<Shown>) -> Result<()> {
        self.change_headers(id, |req| {
            let had = req.all();
            for h in &had {
                req.put(&h.name, None);
            }
            for h in list {
                let kept = had.iter().find(|o| o.name.eq_ignore_ascii_case(&h.name)).map(|o| o.value.clone());
                let value = match h.value {
                    Some(v) => v.trim().to_string(),
                    None => kept.ok_or_else(|| anyhow!("what is {} to say?", h.name))?,
                };
                checked(&h.name, &value)?;
                req.put(&h.name, Some(value).filter(|v| !v.is_empty()));
            }
            Ok(())
        })
    }

    /// Put pasted headers in, `Name: value` lines or a cURL command, in place of those of the same
    /// names; the others stay. How many there were.
    pub fn paste_headers(&self, id: u64, text: &str) -> Result<usize> {
        let new = parse(text);
        if new.headers.is_empty() {
            bail!("there are no headers in that: paste lines like \"Referer: https://example.com/\", or a request copied as cURL from the browser's developer tools");
        }
        let n = new.headers.len();
        self.change_headers(id, |req| {
            // A command for another server has that server's cookies in it.
            let host = |u: &str| url::Url::parse(u).ok().and_then(|u| u.host_str().map(str::to_string));
            if let Some(theirs) = new.url.as_deref().and_then(host).filter(|h| Some(h) != host(&req.url).as_ref()) {
                bail!("that command asks {theirs}, and this download is from {}: its cookies are for that server alone", host(&req.url).unwrap_or_default());
            }
            for h in new.headers {
                checked(&h.name, &h.value)?;
                req.put(&h.name, Some(h.value).filter(|v| !v.is_empty()));
            }
            Ok(())
        })?;
        Ok(n)
    }

    fn change_headers(&self, id: u64, change: impl FnOnce(&mut Request) -> Result<()>) -> Result<()> {
        {
            let mut db = self.0.db.lock().unwrap();
            let it = db.items.get(&id).ok_or_else(|| anyhow!("no such download {id}"))?;
            if it.request.torrent.is_some() || ftp::is_ftp(&it.request.url) {
                bail!("torrents and FTP have no headers");
            }
            // On a copy: a list with one bad header in it changes nothing.
            let mut req = it.request.clone();
            change(&mut req)?;
            req.check_headers()?;
            if req.media.is_some() && !req.headers.is_empty() {
                bail!("a video is asked for by yt-dlp, which takes Referer, User-Agent and Cookie from here and no others");
            }
            if let Some(it) = db.items.get_mut(&id) {
                it.request = req;
            }
            // Its connections ask with the old ones: it stops and goes on, unless that would cost what
            // it has.
            let again = db.items.get(&id).is_some_and(|i| i.status == Status::Running && i.resumable);
            if let Some(l) = self.0.live.lock().unwrap().get(&id).filter(|l| again && !l.cancel.load(Ordering::SeqCst)) {
                l.requeue.store(true, Ordering::SeqCst);
                l.cancel.set();
            }
        }
        self.save_now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(text: &str) -> Vec<(String, String)> {
        parse(text).headers.into_iter().map(|h| (h.name, h.value)).collect()
    }

    #[test]
    fn headers_are_read_from_what_browsers_copy() {
        let own = |l: &[(&str, &str)]| l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let raw = "GET /a.zip HTTP/1.1\r\nHost: h.example\r\n:authority: h.example\r\nReferer: https://h.example/p?a=b:c\r\nRange: bytes=0-\r\nAccept-Encoding: gzip, br\r\nX-Api-Key:  k1 \r\n\r\n";
        assert_eq!(pairs(raw), own(&[("Referer", "https://h.example/p?a=b:c"), ("X-Api-Key", "k1")]));
        let bash = "curl 'https://h.example/a.zip?x=1' \\\n  -H 'accept: */*' \\\n  -b 'sid=a'\\''b; t=\"1\"' \\\n  -H $'x-name: \\u00e9t\\'s' \\\n  -X 'GET' --data-raw 'q: no' \\\n  --compressed";
        assert_eq!(pairs(bash), own(&[("accept", "*/*"), ("Cookie", "sid=a'b; t=\"1\""), ("x-name", "ét's")]));
        assert_eq!(parse(bash).url.as_deref(), Some("https://h.example/a.zip?x=1"));
        let cmd = "curl ^\"https://h.example/a.zip?x=1^&y=2^\" ^\r\n  -H ^\"accept: */*^\" ^\r\n  -H ^\"sec-ch-ua: ^\\^\"Chromium^\\^\";v=^\\^\"140^\\^\"^\" ^\r\n  -A ^\"UA 1^\"";
        assert_eq!(pairs(cmd), own(&[("accept", "*/*"), ("sec-ch-ua", "\"Chromium\";v=\"140\""), ("User-Agent", "UA 1")]));
        assert_eq!(parse(cmd).url.as_deref(), Some("https://h.example/a.zip?x=1&y=2"));
        assert!(pairs("hello\nhttps://h.example/").is_empty());
    }

    #[test]
    fn what_would_break_the_request_is_refused() {
        for (n, v) in [("Range", "bytes=0-1"), ("Host", "x"), ("if-range", "x"), ("a b", "c"), ("X", "a\r\nHost: b"), ("", "x"), ("Proxy-Authorization", "x"), ("Accept-Encoding", "gzip")] {
            assert!(checked(n, v).is_err(), "{n}: {v}");
        }
        assert!(checked("X-Token", "naïve ✓").is_ok());
        assert_eq!(format!("{:?}", Header { name: "X-Token".into(), value: "s3cret".into() }), "X-Token");
    }
}
