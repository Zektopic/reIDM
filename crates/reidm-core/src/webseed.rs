//! Web seeds (BEP 19): a torrent that nobody is sharing, fetched from the web site that has a copy of
//! its files. Every torrent of the Internet Archive names one.
//!
//! The torrent engine knows nothing of them. When a torrent has brought nothing for a while, the
//! pieces it lacks are fetched here, each is compared with its hash in the torrent, and only one that
//! matches is written, to where the engine would have. Then the torrent is given to the engine anew,
//! which checks all of it itself: whatever happened here, nothing counts that it hasn't hashed.
//!
//! The addresses are a stranger's words, so they lead to the public internet only: not to this
//! computer, nor to one on the local network, whatever a name or a redirect says.

use crate::{http_builder, torrent::is_magnet, Live, Manager};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use reqwest::header;
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How many of a torrent's web seeds are looked at.
const MOST_SEEDS: usize = 20;
/// The most asked for in one request, so that one cut off costs little.
const MOST_AT_ONCE: u64 = 64 << 20;

// ── what a torrent says ───────────────────────────────────────────────────

/// The end of the bencoded value that starts at `at`.
fn value_end(b: &[u8], at: usize, depth: usize) -> Option<usize> {
    match *b.get(at)? {
        b'i' => Some(at + b[at..].iter().position(|c| *c == b'e')? + 1),
        b'l' | b'd' if depth < 32 => {
            let mut i = at + 1;
            while *b.get(i)? != b'e' {
                i = value_end(b, i, depth + 1)?;
            }
            Some(i + 1)
        }
        b'0'..=b'9' => text_at(b, at).map(|(_, end)| end),
        _ => None,
    }
}

/// The byte string at `at`, and its end.
fn text_at(b: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let colon = at + b[at..].iter().take(12).position(|c| *c == b':')?;
    let n: usize = std::str::from_utf8(&b[at..colon]).ok()?.parse().ok()?;
    let end = (colon + 1).checked_add(n)?;
    Some((b.get(colon + 1..end)?, end))
}

/// `url-list` of a `.torrent`: one address, or a list of them.
fn url_list(torrent: &[u8]) -> Vec<String> {
    let find = || -> Option<Vec<&[u8]>> {
        let mut i = 1;
        while *torrent.get(i)? != b'e' {
            let (key, value) = text_at(torrent, i)?;
            let end = value_end(torrent, value, 0)?;
            if key == b"url-list" {
                if *torrent.get(value)? != b'l' {
                    return Some(vec![text_at(torrent, value)?.0]);
                }
                let (mut all, mut i) = (Vec::new(), value + 1);
                while let Some((u, next)) = text_at(torrent, i) {
                    all.push(u);
                    i = next;
                }
                return Some(all);
            }
            i = end;
        }
        None
    };
    if torrent.first() != Some(&b'd') {
        return Vec::new();
    }
    find().unwrap_or_default().into_iter().map(|u| String::from_utf8_lossy(u).trim().to_string()).collect()
}

/// The web addresses that have a torrent's files: from its `.torrent`, and from its link (`ws=`).
pub(crate) fn seeds_of(torrent: &[u8], link: &str) -> Vec<url::Url> {
    let named = link.split_once('?').filter(|_| is_magnet(link)).map_or("", |(_, q)| q);
    let in_link = named.split('&').filter_map(|kv| kv.strip_prefix("ws=")).map(|v| percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned());
    let mut seen = HashSet::new();
    url_list(torrent)
        .into_iter()
        .chain(in_link)
        .filter_map(|u| url::Url::parse(&u).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none() && seen.insert(u.clone()))
        .take(MOST_SEEDS)
        .collect()
}

/// Where the seed has the file at `path` in a torrent called `name`. A torrent of one file has no
/// `path`, and the seed's address may be the file's own.
fn file_url(seed: &url::Url, name: &str, path: Option<&[String]>) -> url::Url {
    let mut u = seed.clone();
    if path.is_none() && !seed.path().ends_with('/') {
        return u;
    }
    if let Ok(mut s) = u.path_segments_mut() {
        s.pop_if_empty().push(name).extend(path.unwrap_or_default());
    }
    u
}

// ── only the public internet ──────────────────────────────────────────────

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback() || v.is_private() || v.is_link_local() || v.is_multicast() || v.is_broadcast() || o[0] == 0 || o[0] >= 240 || (o[0] == 100 && (64..128).contains(&o[1])))
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            // An IPv4 address in an IPv6 one's clothes: mapped, or for a network's NAT64.
            let inner = v.to_ipv4_mapped().or((s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]).then(|| std::net::Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7]))));
            match inner {
                Some(v4) => is_public(IpAddr::V4(v4)),
                None => !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80),
            }
        }
    }
}

/// The hosts that must be public: the seeds', and every one a redirect leads to. Not the user's own
/// proxy, which may well be on the local network, and which looks the others up itself.
#[derive(Clone, Default)]
struct Strangers {
    hosts: Arc<Mutex<HashSet<String>>>,
    /// For the tests, whose servers are on this computer.
    lan: bool,
}

impl Strangers {
    fn check(&self, u: &url::Url) -> Result<()> {
        let bad = match u.host() {
            _ if !matches!(u.scheme(), "http" | "https") => true,
            Some(url::Host::Ipv4(ip)) => !self.lan && !is_public(ip.into()),
            Some(url::Host::Ipv6(ip)) => !self.lan && !is_public(ip.into()),
            Some(url::Host::Domain(d)) => {
                self.hosts.lock().unwrap().insert(d.to_ascii_lowercase());
                false
            }
            None => true,
        };
        if bad {
            bail!("the torrent's web address leads to {}, which is not a public web site", u.host_str().unwrap_or("nowhere"));
        }
        Ok(())
    }
}

impl reqwest::dns::Resolve for Strangers {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let guarded = !self.lan && self.hosts.lock().unwrap().contains(&name.as_str().to_ascii_lowercase());
        Box::pin(async move {
            let all: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| !guarded || is_public(a.ip())).collect();
            if all.is_empty() {
                return Err("the name leads to no public address".into());
            }
            Ok(Box::new(all.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

// ── fetching pieces ───────────────────────────────────────────────────────

struct File {
    /// Where it is on the disk, and at the seed; no address for padding, which is zeros.
    path: PathBuf,
    url: Option<url::Url>,
    start: u64,
    len: u64,
}

/// What is to be fetched of a torrent.
pub(crate) struct Work {
    seeds: Vec<url::Url>,
    name: String,
    /// Path in the torrent (none for a torrent of one file), where it is on disk, start, length,
    /// and whether it is padding.
    files: Vec<(Option<Vec<String>>, PathBuf, u64, u64, bool)>,
    piece: u64,
    total: u64,
    /// Those lacking, in order, and the hash each must have.
    want: Vec<(u32, [u8; 20])>,
}

impl Work {
    /// What torrent `h` lacks of the files chosen; `None` when there is nothing to fetch, or it is
    /// being checked.
    pub(crate) fn of(s: &Arc<librqbit::Session>, h: &librqbit::ManagedTorrent, seeds: Vec<url::Url>) -> Option<Work> {
        let (have, _) = librqbit::Api::new(s.clone(), None).api_dump_haves(h.id().into()).ok()?;
        let chosen: Option<HashSet<usize>> = h.only_files().map(|f| f.into_iter().collect());
        let folder = h.output_folder().to_path_buf();
        h.with_metadata(|m| {
            let single = m.info.info().files.is_none();
            // A link inside a torrent points somewhere: not to be written through.
            if m.file_infos.iter().any(|f| f.attrs.symlink) {
                return None;
            }
            let mut want: Vec<u32> = m.file_infos.iter().enumerate().filter(|(i, f)| !f.attrs.padding && f.len > 0 && chosen.as_ref().is_none_or(|c| c.contains(i))).flat_map(|(_, f)| f.piece_range.clone()).filter(|p| !have.get(*p as usize).is_some_and(|b| *b)).collect();
            want.sort_unstable();
            want.dedup();
            let want: Vec<(u32, [u8; 20])> = want.into_iter().filter_map(|p| Some((p, m.info.info().pieces.as_ref().get(p as usize * 20..p as usize * 20 + 20)?.try_into().ok()?))).collect();
            let names = m.info.iter_file_details().map(|d| (!single).then(|| d.filename.to_vec()));
            let files: Vec<_> = m.file_infos.iter().zip(names).map(|(f, n)| (n, folder.join(&f.relative_filename), f.offset_in_torrent, f.len, f.attrs.padding)).collect();
            let total = files.iter().map(|f| f.3).sum();
            (!want.is_empty()).then(|| Work { seeds: seeds.clone(), name: m.info.name().map(|n| n.into_owned()).unwrap_or_default(), files, piece: m.info.info().piece_length.into(), total, want })
        })
        .ok()?
    }

    fn piece_len(&self, p: u32) -> u64 {
        self.piece.min(self.total - u64::from(p) * self.piece)
    }

    fn at(&self, seed: &url::Url) -> Vec<File> {
        self.files.iter().map(|(name, path, start, len, padding)| File { path: path.clone(), url: (!padding).then(|| file_url(seed, &self.name, name.as_deref())), start: *start, len: *len }).collect()
    }
}

impl Manager {
    /// Fetch what `w` says from the torrent's web seeds, one after the other as each gives up; how
    /// many pieces were written. `got` counts the bytes as they come.
    pub(crate) async fn fetch_from_web_seeds(&self, id: u64, live: &Live, mut w: Work, got: &AtomicU64) -> Result<usize> {
        let strangers = Strangers { lan: cfg!(test), ..Default::default() };
        let guard = strangers.clone();
        let http = http_builder(&self.settings())?
            .dns_resolver(Arc::new(strangers.clone()))
            .redirect(reqwest::redirect::Policy::custom(move |a| match guard.check(a.url()) {
                Err(e) => a.error(e.to_string()),
                Ok(()) if a.previous().len() > 10 => a.error("too many redirects"),
                Ok(()) => a.follow(),
            }))
            .build()?;
        let (mut written, mut last) = (0, anyhow::anyhow!("no web seed"));
        for seed in w.seeds.clone() {
            if let Err(e) = strangers.check(&seed) {
                last = e;
                continue;
            }
            tracing::info!("download {id}: nobody is sharing it; fetching {} piece(s) from {}", w.want.len(), seed.host_str().unwrap_or_default());
            match self.fetch_from(live, &http, &mut w, &seed, got, &mut written).await {
                Ok(()) => return Ok(written),
                Err(e) => {
                    tracing::info!("download {id}: the copy at {}: {e:#}", seed.host_str().unwrap_or_default());
                    last = e;
                }
            }
        }
        if written > 0 { Ok(written) } else { Err(last) }
    }

    /// Fetch pieces from one seed until none is lacking. A piece written is taken off the list.
    async fn fetch_from(&self, live: &Live, http: &reqwest::Client, w: &mut Work, seed: &url::Url, got: &AtomicU64, written: &mut usize) -> Result<()> {
        let files = Arc::new(w.at(seed));
        while let Some((first, _)) = w.want.first().copied() {
            // The pieces that follow on it, up to a request's worth.
            let most = (MOST_AT_ONCE / w.piece).max(1) as usize;
            let run = w.want.iter().take(most).enumerate().take_while(|(i, (p, _))| *p == first + *i as u32).count();
            let (mut buf, mut at) = (Vec::new(), u64::from(first) * w.piece);
            let end = at + (0..run).map(|i| w.piece_len(first + i as u32)).sum::<u64>();
            for f in files.iter().filter(|f| f.len > 0) {
                let (from, to) = (at.max(f.start), end.min(f.start + f.len));
                if from >= to || from != at {
                    continue;
                }
                let mut body = match &f.url {
                    None => futures_util::stream::iter([Ok(vec![0; (to - from) as usize])]).boxed(),
                    Some(u) => {
                        let (a, b) = (from - f.start, to - f.start - 1);
                        let r = http.get(u.clone()).header(header::RANGE, format!("bytes={a}-{b}")).send().await?.error_for_status()?;
                        let whole = r.status() == reqwest::StatusCode::OK && a == 0 && r.content_length().is_none_or(|n| n == f.len);
                        let part = r.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim() == format!("bytes {a}-{b}/{}", f.len));
                        if !whole && !part {
                            bail!("it doesn't give parts of files, or has another file at {}", u.path());
                        }
                        r.bytes_stream().map(|c| c.map(|b| b.to_vec())).boxed()
                    }
                };
                while at < to {
                    let chunk = tokio::time::timeout(Duration::from_secs(60), body.next()).await.context("it stopped answering")?.context("it ended the file early")??;
                    let chunk = &chunk[..chunk.len().min((to - at) as usize)];
                    let n = chunk.len() as u64;
                    live.limiter.take(n, live.cancel.cancelled()).await;
                    self.0.limiter.take(n, live.cancel.cancelled()).await;
                    got.fetch_add(n, Ordering::Relaxed);
                    at += n;
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        let (p, hash) = w.want[0];
                        let need = w.piece_len(p) as usize - buf.len();
                        let (now, later) = rest.split_at(need.min(rest.len()));
                        buf.extend_from_slice(now);
                        rest = later;
                        if now.len() == need {
                            if Sha1::digest(&buf)[..] != hash {
                                bail!("what it has is not this torrent's (piece {p} differs)");
                            }
                            let (piece, files, start) = (std::mem::take(&mut buf), files.clone(), u64::from(p) * w.piece);
                            tokio::task::spawn_blocking(move || write_piece(&files, start, &piece)).await.map_err(std::io::Error::other)??;
                            w.want.remove(0);
                            *written += 1;
                        }
                    }
                }
            }
            if at != end {
                bail!("the torrent's files don't add up");
            }
        }
        Ok(())
    }
}

/// Put a piece that begins at `start` of the torrent into the files it is in.
fn write_piece(files: &[File], start: u64, piece: &[u8]) -> std::io::Result<()> {
    let end = start + piece.len() as u64;
    for f in files.iter().filter(|f| f.url.is_some()) {
        let (from, to) = (start.max(f.start), end.min(f.start + f.len));
        if from < to {
            if let Some(d) = f.path.parent() {
                std::fs::create_dir_all(d)?;
            }
            let out = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&f.path)?;
            crate::disk::write_at(&out, &piece[(from - start) as usize..(to - start) as usize], from - f.start)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SettingsPatch, Status};
    use std::collections::HashMap;
    use std::io::{Read, Write};

    #[test]
    fn web_seeds_are_read_from_the_torrent_and_the_link() {
        let of = |t: &[u8]| seeds_of(t, "").into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(of(b"d8:announce3:foo4:infod4:name1:ae8:url-list14:http://a.b/c/de"), ["http://a.b/c/d"]);
        assert_eq!(of(b"d4:infod1:xli1ei2eee8:url-listl11:http://a.b/12:https://a.b/ee"), ["http://a.b/", "https://a.b/"]);
        for bad in [&b"d8:url-listi5ee"[..], b"d8:url-list99:http://a.b/e", b"i5e", b"", b"d", b"d8:url-listl16:ftp://a.b/c/d/ee17:x", b"d8:url-list15:http://u:p@a.b/e"] {
            assert!(of(bad).is_empty(), "{}", String::from_utf8_lossy(bad));
        }
        assert!(value_end(&vec![b'l'; 100_000], 0, 0).is_none(), "nested without end");
        let link = "magnet:?xt=urn:btih:00&ws=https%3A%2F%2Fa.b%2Fx%20y%2F&ws=file%3A%2F%2F%2Fetc";
        assert_eq!(seeds_of(b"", link).len(), 1);

        let u = |s: &str| url::Url::parse(s).unwrap();
        let path = ["sub dir".to_string(), "a#1.txt".to_string()];
        assert_eq!(file_url(&u("https://a.b/dl/"), "it em", Some(&path)).as_str(), "https://a.b/dl/it%20em/sub%20dir/a%231.txt");
        assert_eq!(file_url(&u("https://a.b/dl"), "item", Some(&path[..1])).as_str(), "https://a.b/dl/item/sub%20dir");
        assert_eq!(file_url(&u("https://a.b/dl/"), "f.iso", None).as_str(), "https://a.b/dl/f.iso");
        assert_eq!(file_url(&u("https://a.b/f.iso"), "other", None).as_str(), "https://a.b/f.iso");
    }

    #[tokio::test]
    async fn a_torrent_can_not_send_reidm_into_the_local_network() {
        let s = Strangers::default();
        for bad in ["http://127.0.0.1/", "http://192.168.1.1/x", "http://10.0.0.1/", "http://169.254.169.254/latest", "http://100.64.0.1/", "http://0.0.0.0/", "http://[::1]/", "http://[fd00::1]/", "http://[fe80::1]/", "http://[::ffff:10.0.0.1]/", "http://[64:ff9b::a00:1]/", "http://2130706433/", "file:///etc/passwd"] {
            assert!(s.check(&url::Url::parse(bad).unwrap()).is_err(), "{bad}");
        }
        assert!(s.check(&url::Url::parse("https://archive.org/download/").unwrap()).is_ok() && s.check(&url::Url::parse("http://[2606:4700::1111]/").unwrap()).is_ok());
        // A name is looked at once it is looked up.
        use reqwest::dns::Resolve;
        s.check(&url::Url::parse("http://localhost/").unwrap()).unwrap();
        assert!(s.resolve("localhost".parse().unwrap()).await.is_err());
    }

    /// Serves files by path, parts of them too.
    fn site(files: HashMap<String, Vec<u8>>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, asked) = (l.local_addr().unwrap().port(), Arc::new(Mutex::new(Vec::new())));
        let log = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).to_lowercase();
                let path = String::from_utf8_lossy(&b[..n]).split(' ').nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(path.clone());
                let range = head.split("range: bytes=").nth(1).and_then(|r| r.split("\r\n").next()).and_then(|r| r.split_once('-')).and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
                let _ = match (files.get(&path), range) {
                    (Some(d), Some((a, z))) if z < d.len() => {
                        let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{z}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", d.len(), z - a + 1).as_bytes());
                        s.write_all(&d[a..=z])
                    }
                    _ => s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                };
            }
        });
        (port, asked)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_torrent_nobody_shares_comes_from_its_web_seed_checked_piece_by_piece() {
        let d = std::env::temp_dir().join(format!("reidm-webseed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let src = d.join("src").join("item");
        std::fs::create_dir_all(src.join("sub dir")).unwrap();
        let data = |n: usize, by: u8| (0..n).map(|i| (i % 251) as u8 ^ by).collect::<Vec<u8>>();
        // No file ends where a piece does.
        let files = [("a.bin", data(100_001, 1)), ("b.txt", data(17, 2)), ("sub dir/c.bin", data(300_000, 3))];
        files.iter().for_each(|(n, b)| std::fs::write(src.join(n), b).unwrap());
        let made = librqbit::create_torrent(&src, librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16384) }, &librqbit::spawn_utils::BlockingSpawner::new(1)).await.unwrap();

        let served = |f: &dyn Fn(&[u8]) -> Vec<u8>| files.iter().map(|(n, b)| (format!("/dl/item/{}", n.replace(' ', "%20")), f(b))).collect::<HashMap<_, _>>();
        // The first site has files of the same names and sizes that are others from some point on.
        let (wrong, wrong_asked) = site(served(&|b| b.iter().enumerate().map(|(i, x)| if i < 50_000 { *x } else { !*x }).collect()));
        let (right, right_asked) = site(served(&|b| b.to_vec()));
        let mut bytes = made.as_bytes().unwrap().to_vec();
        let list: String = [wrong, right].iter().map(|p| format!("http://127.0.0.1:{p}/dl/")).map(|u| format!("{}:{u}", u.len())).collect();
        bytes.splice(bytes.len() - 1.., format!("8:url-listl{list}ee").into_bytes());

        let m = Manager::open(&d.join("data"), d.join("dl"), 2).unwrap();
        m.update_settings(SettingsPatch { torrent_dht: Some(false), torrent_port: Some(0), seed_ratio: Some(0.0), sort_by_category: Some(false), ..Default::default() }).unwrap();
        let id = m.add_torrent_file(&bytes, None, vec![], None, Default::default()).unwrap().id;
        let end = std::time::Instant::now() + Duration::from_secs(40);
        while m.get(id).unwrap().status != Status::Done {
            assert!(std::time::Instant::now() < end, "{:?} {:?} {:?}", m.get(id).unwrap().status, m.get(id).unwrap().note, right_asked.lock().unwrap());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let folder = m.get(id).unwrap().torrent.unwrap().folder.unwrap();
        for (n, b) in &files {
            assert!(std::fs::read(folder.join(n)).unwrap() == *b, "{n}");
        }
        assert!(!wrong_asked.lock().unwrap().is_empty(), "the first was tried first");
        assert!(!right_asked.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
