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
    Ok(Target { host, port: u.port().unwrap_or(21), secure, user, password, path })
}

fn tls() -> Result<AsyncRustlsConnector> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .context("TLS is not available")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(Arc::new(cfg))))
}

/// Connect, sign in, and switch to binary transfers.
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
        let mut file = tokio::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&part).await.map_err(|e| write_error(e, &part))?;
        // Continue only from bytes that are on disk.
        let on_disk = file.metadata().await?.len();
        let mut offset = if item.downloaded > 0 && on_disk >= item.downloaded { item.downloaded } else { 0 };
        if offset > 0 && ftp.resume_transfer(offset as usize).await.is_err() {
            tracing::info!("download {id}: the server can't resume; starting again from the beginning");
            offset = 0;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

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
