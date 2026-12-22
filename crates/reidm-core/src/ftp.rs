//! FTP and FTPS downloads.
//!
//! An `ftp://` or `ftps://` address is fetched over one connection, resuming with `REST` where
//! it stopped. Its size (`SIZE`) and modification time (`MDTM`) are recorded the first time and
//! checked on every resume: FTP has no `ETag`, and a file that changed on the server must never
//! be continued onto the old one's bytes. `ftps://` is explicit FTPS (`AUTH TLS` on the control
//! connection, `PROT P` on the data), checked against the usual web certificate roots.
//!
//! The address's user name and password are used to sign in; without them, `anonymous`. FTP
//! goes directly to the server: the HTTP proxy in Options doesn't carry it.

use super::*;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Is `url` an address for this module?
pub fn is_ftp(url: &str) -> bool {
    let l = url.trim_start().to_ascii_lowercase();
    l.starts_with("ftp://") || l.starts_with("ftps://")
}

/// What signing in and finding the file needs, from the address.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub host: String,
    pub port: u16,
    pub secure: bool,
    pub user: String,
    pub password: String,
    pub path: String,
}

pub(crate) fn target(url: &str) -> Result<Target> {
    let u = url::Url::parse(url.trim()).context("invalid URL")?;
    let secure = match u.scheme() {
        "ftp" => false,
        "ftps" => true,
        s => bail!("not an FTP address ({s})"),
    };
    let host = u.host_str().context("the address has no server")?.trim_matches(['[', ']']).to_string();
    let decode = |s: &str| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned();
    let path = decode(u.path());
    if path.is_empty() || path.ends_with('/') {
        bail!("the address names a folder, not a file");
    }
    let user = if u.username().is_empty() { "anonymous".to_string() } else { decode(u.username()) };
    let password = match u.password() {
        Some(p) => decode(p),
        None if user == "anonymous" => "anonymous@".to_string(),
        None => String::new(),
    };
    // Each is sent as a line of its own: a line break in one (`%0D%0A` in the address) would
    // begin another command, of the link's choosing.
    if [&user, &password, &path].iter().any(|s| s.chars().any(char::is_control)) {
        bail!("the address holds a line break or another control character");
    }
    Ok(Target { host, port: u.port().unwrap_or(21), secure, user, password, path })
}

fn tls() -> Result<AsyncRustlsConnector> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // rustls deprecates *ring* for lacking post-quantum key exchange; the rest of reIDM's TLS
    // (reqwest) uses *ring* too, and aws-lc would need a C toolchain on every platform.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .context("TLS is not available")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(Arc::new(cfg))))
}

/// Connect, sign in, and switch to binary transfers.
/// Whether the server takes `REST` (restarting a transfer part way): asked outright, since the
/// library only sends it with the next transfer.
async fn takes_rest(ftp: &mut AsyncRustlsFtpStream) -> bool {
    ftp.custom_command("REST 0", &[suppaftp::Status::RequestFilePending]).await.is_ok()
}

/// A new session for the next range: the server may still be closing the one just left (and
/// refuse with "too many connections" meanwhile), so a few tries over a few seconds.
async fn reopen(t: &Target, within: Duration) -> Result<AsyncRustlsFtpStream> {
    let mut last = None;
    for wait in [0u64, 200, 400, 800, 1600, 3200] {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        match open(t, within).await {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("tried at least once"))
}

async fn open(t: &Target, within: Duration) -> Result<AsyncRustlsFtpStream> {
    let connect = async {
        let addr = tokio::net::lookup_host((t.host.as_str(), t.port)).await?.next().context("the server's name doesn't resolve")?;
        let mut ftp = AsyncRustlsFtpStream::connect(addr).await.map_err(|e| anyhow!("cannot connect to {}:{}: {e}", t.host, t.port))?;
        if t.secure {
            ftp = ftp.into_secure(tls()?, &t.host).await.map_err(|e| anyhow!("the server would not secure the connection: {e}"))?;
        }
        Ok::<_, anyhow::Error>(ftp)
    };
    let mut ftp = tokio::time::timeout(within, connect).await.map_err(|_| anyhow!("the server did not answer within {}s", within.as_secs()))??;
    // Servers behind NAT often name a private address for the data connection: use theirs.
    ftp.set_passive_nat_workaround(true);
    ftp.login(&t.user, &t.password).await.map_err(|e| anyhow!("the server refused to sign in {}: {e}", t.user))?;
    ftp.transfer_type(FileType::Binary).await.map_err(|e| anyhow!("{e}"))?;
    Ok(ftp)
}

/// Sign in and ask the file's size: what checking an FTP address before taking it means.
pub(crate) async fn check(url: &str, within: Duration) -> Result<Option<u64>> {
    let t = target(url)?;
    let mut ftp = open(&t, within).await?;
    let size = match ftp.size(&t.path).await {
        Ok(s) => Some(s as u64),
        // No SIZE: the file may still be there; MDTM or a listing would say, but RETR will.
        Err(e) if e.to_string().contains("550") => bail!("the server has no file {}", t.path),
        Err(_) => None,
    };
    let _ = ftp.quit().await;
    Ok(size)
}

impl Manager {
    pub(crate) async fn run_ftp(&self, id: u64, live: Live, mut item: Item) -> Result<bool> {
        let t = target(&item.request.url)?;
        let opts = self.settings();
        live.limiter.set_rate(item.speed_limit.unwrap_or(0));
        let mut ftp = tokio::select! {
            r = open(&t, opts.connect_timeout()) => r?,
            _ = live.cancel.cancelled() => return Ok(false),
        };
        let size = ftp.size(&t.path).await.ok().map(|s| s as u64);
        let modified = ftp.mdtm(&t.path).await.ok().map(|m| m.to_string());

        // The first run records what the file is; a later one checks it is still that file.
        let begun = item.downloaded > 0;
        if begun && (item.size != size || (item.last_modified.is_some() && modified.is_some() && item.last_modified != modified)) {
            return Err(ChangedOnServer(format!("its size or date is not what it was: {} bytes, {}", size.map(|s| s.to_string()).unwrap_or("?".into()), modified.clone().unwrap_or("?".into()))).into());
        }
        if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
            slot.size = size;
            slot.last_modified = modified.clone();
            slot.resumable = true;
            if slot.segments.is_empty() {
                slot.segments = vec![Segment::new(0, size.map(|s| s.saturating_sub(1)).unwrap_or(u64::MAX))];
            }
            item = (**slot).clone();
        }
        if let Some(why) = self.short_of_space(&item).await {
            live.stop_for_space(why);
            return Ok(false);
        }

        let part = self.part_for(&item);
        if item.part.as_ref() != Some(&part) {
            if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
                slot.part = Some(part.clone());
            }
        }
        if let Some(d) = part.parent() {
            tokio::fs::create_dir_all(d).await?;
        }
        // Several connections, as for a web download: when the file is big enough, more than one
        // is allowed (and the server hasn't been seen to refuse them), and the server resumes.
        let allowed = crate::hosts::host_of(&item.request.url).and_then(|h| self.0.hosts.limit(&h));
        let conns = allowed.map_or(opts.connections, |a| a.min(opts.connections)).max(1);
        if let Some(sz) = size.filter(|s| *s >= MIN_SPLIT) {
            let several = item.segments.len() > 1;
            if (conns > 1 || several) && takes_rest(&mut ftp).await {
                let ranges = ranges_for(&item.segments, sz, conns as u64);
                return self.run_ftp_parallel(id, &live, &t, ftp, sz, conns, &part, ranges, &item.request.url).await;
            }
        }
        let mut file = tokio::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&part).await.map_err(|e| write_error(e, &part))?;
        // Continue only from bytes that are on disk.
        let on_disk = file.metadata().await?.len();
        let mut offset = if item.downloaded > 0 && on_disk >= item.downloaded { item.downloaded } else { 0 };
        if offset > 0 && !takes_rest(&mut ftp).await {
            tracing::info!("download {id}: the server can't resume; starting again from the beginning");
            offset = 0;
        }
        let _ = ftp.resume_transfer(offset as usize).await;
        file.set_len(offset).await.map_err(|e| write_error(e, &part))?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        live.progress.store(offset, Ordering::Relaxed);

        let mut stream = ftp.retr_as_stream(&t.path).await.map_err(|e| anyhow!("the server would not send {}: {e}", t.path))?;
        let idle_limit = opts.idle_timeout();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = offset;
        let mut recorded = Instant::now();
        let ended = loop {
            let n = tokio::select! {
                biased;
                _ = live.cancel.cancelled() => break Ok(false),
                r = tokio::time::timeout(idle_limit, stream.read(&mut buf)) => match r {
                    Err(_) => break Err(anyhow!("no data received for {}s", idle_limit.as_secs())),
                    Ok(Err(e)) => break Err(anyhow!("the transfer broke off: {e}")),
                    Ok(Ok(n)) => n,
                },
            };
            if n == 0 {
                break Ok(true);
            }
            live.limiter.take(n as u64, live.cancel.cancelled()).await;
            if let Some(q) = &live.queue_limiter {
                q.take(n as u64, live.cancel.cancelled()).await;
            }
            self.0.limiter.take(n as u64, live.cancel.cancelled()).await;
            if let Err(e) = file.write_all(&buf[..n]).await {
                break Err(write_error(e, &part));
            }
            done += n as u64;
            live.progress.store(done, Ordering::Relaxed);
            if recorded.elapsed() >= CHECKPOINT_EVERY {
                // Recorded only once it is on disk, as for every download.
                if let Err(e) = file.sync_data().await {
                    break Err(write_error(e, &part));
                }
                self.record_ftp(id, done, false);
                recorded = Instant::now();
            }
        };
        // What arrived is kept, however the transfer ended.
        file.flush().await?;
        file.sync_data().await.map_err(|e| write_error(e, &part))?;
        drop(file);
        match ended {
            Ok(true) => {
                // What is on disk is recorded before the server is asked how the transfer
                // ended: a transfer it cut short keeps its bytes for the resume.
                self.record_ftp(id, done, false);
                if let Some(s) = size.filter(|s| *s != done) {
                    bail!("the transfer ended at {done} of {s} bytes; resume to fetch the rest");
                }
                stream.finish().await.map_err(|e| anyhow!("the server did not confirm the transfer: {e}"))?;
                let _ = ftp.quit().await;
                self.record_ftp(id, done, true);
                self.finalize(id, &part, &live).await?;
                self.verify_checksum(id).await?;
                Ok(true)
            }
            Ok(false) => {
                self.record_ftp(id, done, false);
                Ok(false)
            }
            Err(e) => {
                self.record_ftp(id, done, false);
                Err(e)
            }
        }
    }

    /// Record an FTP download's progress: one range, `done` bytes of it on disk.
    fn record_ftp(&self, id: u64, done: u64, finished: bool) {
        if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
            slot.downloaded = done;
            let end = slot.size.map(|s| s.saturating_sub(1)).unwrap_or(u64::MAX);
            let mut seg = Segment::new(0, end);
            seg.done = done;
            seg.finished = finished;
            slot.segments = vec![seg];
            if finished && slot.size.is_none() {
                slot.size = Some(done);
            }
        }
    }
}

/// The ranges several connections fetch, from what a download has: ranges from an earlier run of
/// several are kept; a single range has its unfinished part cut into `n` (what is done stays
/// done, as the first range).
pub(crate) fn ranges_for(segs: &[Segment], size: u64, n: u64) -> Vec<Segment> {
    if segs.len() > 1 {
        return segs.iter().map(|s| Segment { active: false, ..s.clone() }).collect();
    }
    let done = segs.first().map_or(0, |s| s.done.min(size));
    let mut out = Vec::new();
    if done > 0 {
        let mut first = Segment::new(0, done - 1);
        first.done = done;
        first.finished = true;
        out.push(first);
    }
    let rest = size - done;
    if rest == 0 {
        return out;
    }
    let chunk = rest.div_ceil(n.max(1));
    let mut start = done;
    while start < size {
        let end = (start + chunk - 1).min(size - 1);
        out.push(Segment::new(start, end));
        start = end + 1;
    }
    out
}

/// The next range nobody is fetching, marked as being fetched.
fn claim_range(segs: &Mutex<Vec<Segment>>) -> Option<(usize, u64, u64)> {
    let mut s = segs.lock().unwrap();
    let i = s.iter().position(|x| !x.active && !x.complete())?;
    s[i].active = true;
    Some((i, s[i].start + s[i].done, s[i].end))
}

impl Manager {
    /// An FTP download over several connections, each with a session of its own, `REST` at its
    /// range's start and reading only to its range's end. A connection the server refuses leaves
    /// its ranges to the others (and the server's limit is learnt); a range whose connection
    /// breaks goes back for another to take.
    #[allow(clippy::too_many_arguments)]
    async fn run_ftp_parallel(&self, id: u64, live: &Live, t: &Target, first: AsyncRustlsFtpStream, size: u64, conns: usize, part: &Path, segs: Vec<Segment>, url: &str) -> Result<bool> {
        let opts = self.settings();
        let file = {
            let p = part.to_path_buf();
            tokio::task::spawn_blocking(move || -> std::io::Result<std::fs::File> {
                let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&p)?;
                // Room for the whole file, keeping what is there.
                if f.metadata()?.len() < size {
                    f.set_len(size)?;
                }
                Ok(f)
            })
            .await
            .map_err(|e| anyhow!("{e}"))?
            .map_err(|e| write_error(e, part))?
        };
        let file = Arc::new(file);
        let segs = Arc::new(Mutex::new(segs));
        let sum = |s: &[Segment]| s.iter().map(|x| x.done).sum::<u64>();
        live.progress.store(sum(&segs.lock().unwrap()), Ordering::Relaxed);

        // Sessions: the one already open, and as many more as the server lets in.
        let mut sessions = vec![first];
        let extra = futures_util::future::join_all((1..conns).map(|_| open(t, opts.connect_timeout()))).await;
        let mut refused = None;
        for r in extra {
            match r {
                Ok(s) => sessions.push(s),
                Err(e) => refused = Some(e),
            }
        }
        if let Some(e) = refused {
            tracing::info!("download {id}: the server let in {} of {conns} connections ({e:#})", sessions.len());
            if let Some(h) = crate::hosts::host_of(url) {
                self.0.hosts.learn(&h, sessions.len());
            }
        }
        tracing::info!("download {id}: {} FTP connections", sessions.len());

        let idle_limit = opts.idle_timeout();
        let connect = opts.connect_timeout();
        let worker = |first: AsyncRustlsFtpStream| {
            let (segs, file, live) = (segs.clone(), file.clone(), live.clone());
            async move {
                let mut last_err: Option<anyhow::Error> = None;
                let mut session = Some(first);
                while let Some((i, from, end)) = claim_range(&segs) {
                    // A session that cut a transfer short was closed; a new one does the next range.
                    let mut ftp = match session.take() {
                        Some(s) => s,
                        None => match reopen(t, connect).await {
                            Ok(s) => s,
                            Err(e) => {
                                segs.lock().unwrap()[i].active = false;
                                return Err(e);
                            }
                        },
                    };
                    let r: Result<()> = async {
                        ftp.resume_transfer(from as usize).await.map_err(|e| anyhow!("the server can't resume at {from}: {e}"))?;
                        let mut stream = ftp.retr_as_stream(&t.path).await.map_err(|e| anyhow!("the server would not send {}: {e}", t.path))?;
                        let mut buf = vec![0u8; 64 * 1024];
                        let mut off = from;
                        while off <= end {
                            let n = tokio::select! {
                                biased;
                                _ = live.cancel.cancelled() => return Ok(()),
                                r = tokio::time::timeout(idle_limit, stream.read(&mut buf)) => match r {
                                    Err(_) => bail!("no data received for {}s", idle_limit.as_secs()),
                                    Ok(Err(e)) => bail!("the transfer broke off: {e}"),
                                    Ok(Ok(n)) => n,
                                },
                            };
                            if n == 0 {
                                bail!("the server stopped sending at {off} of {}", end + 1);
                            }
                            // Only this range: the server sends on to the end of the file.
                            let take = (n as u64).min(end + 1 - off) as usize;
                            live.limiter.take(take as u64, live.cancel.cancelled()).await;
                            if let Some(q) = &live.queue_limiter {
                                q.take(take as u64, live.cancel.cancelled()).await;
                            }
                            self.0.limiter.take(take as u64, live.cancel.cancelled()).await;
                            crate::disk::write_at(&file, &buf[..take], off).map_err(|e| write_error(e, part))?;
                            off += take as u64;
                            let total = {
                                let mut s = segs.lock().unwrap();
                                s[i].done += take as u64;
                                sum(&s)
                            };
                            live.progress.store(total, Ordering::Relaxed);
                        }
                        Ok(())
                    }
                    .await;
                    // Closed now, before another session is asked for: a server allowing only so
                    // many counts this one until it goes.
                    drop(ftp);
                    let mut s = segs.lock().unwrap();
                    s[i].active = false;
                    if s[i].complete() {
                        s[i].finished = true;
                    }
                    drop(s);
                    if let Err(e) = r {
                        tracing::debug!("download {id}: a connection gave up its range ({e:#})");
                        last_err = Some(e);
                        // This session is in no state to go on; the next range opens a new one.
                        if live.cancel.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    if live.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                }
                match last_err {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            }
        };
        let all = futures_util::future::join_all(sessions.into_iter().map(worker));
        tokio::pin!(all);
        let results = loop {
            tokio::select! {
                r = &mut all => break r,
                _ = tokio::time::sleep(CHECKPOINT_EVERY) => {
                    // Recorded only once it is on disk, as for every download.
                    let f = file.clone();
                    if tokio::task::spawn_blocking(move || f.sync_data()).await.map(|r| r.is_ok()).unwrap_or(false) {
                        self.record_ftp_ranges(id, &segs.lock().unwrap(), false);
                    }
                }
            }
        };
        let f = file.clone();
        tokio::task::spawn_blocking(move || f.sync_data()).await.map_err(|e| anyhow!("{e}"))?.map_err(|e| write_error(e, part))?;
        drop(file);
        let segs = segs.lock().unwrap().clone();
        let complete = segs.iter().all(Segment::complete);
        self.record_ftp_ranges(id, &segs, complete);
        if live.cancel.load(Ordering::SeqCst) && !complete {
            return Ok(false);
        }
        if !complete {
            let why = results.into_iter().rev().find_map(Result::err).unwrap_or_else(|| anyhow!("the connections ended with ranges left"));
            return Err(why);
        }
        self.finalize(id, part, live).await?;
        self.verify_checksum(id).await?;
        Ok(true)
    }

    /// Record an FTP download's ranges, each with what of it is on disk.
    fn record_ftp_ranges(&self, id: u64, segs: &[Segment], finished: bool) {
        if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
            slot.downloaded = segs.iter().map(|s| s.done).sum();
            slot.segments = segs.iter().map(|s| Segment { active: false, finished: s.finished || (finished && s.complete()), ..s.clone() }).collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_cannot_slip_the_server_another_command() {
        for bad in ["ftp://h/a.zip%0D%0ADELE%20b.zip", "ftp://h/a%0Ab.zip", "ftp://me%0D%0ASITE%20x@h/a.zip", "ftp://me:p%0Aw@h/a.zip", "ftp://h/a%00.zip"] {
            let e = target(bad).unwrap_err();
            assert!(e.to_string().contains("control character"), "{bad}: {e}");
        }
        assert!(target("ftp://h/caf%C3%A9%20%23%201.zip").is_ok(), "accents, spaces and signs are fine");
    }

    #[test]
    fn the_address_gives_the_server_the_sign_in_and_the_file() {
        let t = target("ftp://ftp.example.org/pub/My%20File.iso").unwrap();
        assert_eq!(t, Target { host: "ftp.example.org".into(), port: 21, secure: false, user: "anonymous".into(), password: "anonymous@".into(), path: "/pub/My File.iso".into() });
        let t = target("ftps://me:p%40ss@[::1]:2121/x.bin").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.secure, t.user.as_str(), t.password.as_str()), ("::1", 2121, true, "me", "p@ss"));
        assert!(target("ftp://h/dir/").is_err(), "a folder is not a file");
        assert!(target("http://h/x").is_err());
        assert!(is_ftp("FTP://h/x") && is_ftp("ftps://h/x") && !is_ftp("https://h/x"));
    }
}
