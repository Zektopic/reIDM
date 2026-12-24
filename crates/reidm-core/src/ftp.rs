//! FTP and FTPS downloads.
//!
//! An `ftp://` or `ftps://` address is fetched over one connection, resuming with `REST` where
//! it stopped. Its size (`SIZE`) and modification time (`MDTM`) are recorded the first time and
//! checked on every resume: FTP has no `ETag`, and a file that changed on the server must never
//! be continued onto the old one's bytes. `ftps://` is explicit FTPS (`AUTH TLS` on the control
//! connection, `PROT P` on the data), checked against the certificates the web's connections are.
//!
//! The address's user name and password are used to sign in, else those saved for the site
//! (`signin.rs`); without them, `anonymous`. FTP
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

/// A signed-in connection.
pub(crate) type Session = AsyncRustlsFtpStream;

/// What signing in and finding the file needs, from the address.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub host: String,
    pub port: u16,
    pub secure: bool,
    pub user: String,
    pub password: String,
    pub path: String,
    /// Certificates the user has allowed, for `ftps`.
    pub allowed: Vec<AllowedCertificate>,
}

pub(crate) fn target(url: &str) -> Result<Target> {
    let t = parts(url)?;
    if t.path.is_empty() || t.path.ends_with('/') {
        bail!("the address names a folder, not a file: Site Grabber takes a whole folder");
    }
    Ok(t)
}

fn parts(url: &str) -> Result<Target> {
    let u = url::Url::parse(url.trim()).context("invalid URL")?;
    let secure = match u.scheme() {
        "ftp" => false,
        "ftps" => true,
        s => bail!("not an FTP address ({s})"),
    };
    let host = u.host_str().context("the address has no server")?.trim_matches(['[', ']']).to_string();
    let decode = |s: &str| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned();
    let path = decode(u.path());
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
    Ok(Target { host, port: u.port().unwrap_or(21), secure, user, password, path, allowed: Vec::new() })
}

/// Where a refused certificate is written down.
type Refused = Arc<Mutex<Option<RefusedCertificate>>>;

/// TLS as the web's connections have it, the certificates allowed by hand among them.
fn tls(t: &Target, refused: Refused) -> Result<AsyncRustlsConnector> {
    let mut cfg = crate::certs::tls(&t.allowed, Some(refused))?;
    // That names HTTP, which is not what is spoken here.
    cfg.alpn_protocols.clear();
    Ok(AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(Arc::new(cfg))))
}

/// How long to wait for a server's goodbye, which nothing depends on.
const GOODBYE: Duration = Duration::from_secs(2);

fn silent(within: Duration) -> anyhow::Error {
    Trouble::Quiet(format!("the server did not answer within {}s", within.as_secs())).into()
}

/// `e`, met while doing `what`. A broken connection and an answer in the four hundreds (*too many
/// users*, *file busy*), which is how FTP says "not now", may pass; a five hundred is a no.
fn failed(what: impl std::fmt::Display, e: suppaftp::FtpError) -> anyhow::Error {
    let not_now = match &e {
        suppaftp::FtpError::ConnectionError(_) => true,
        suppaftp::FtpError::UnexpectedResponse(r) => (400..500).contains(&r.status.code()),
        _ => false,
    };
    if not_now {
        Trouble::Quiet(format!("{what}: {e}")).into()
    } else {
        anyhow!("{what}: {e}")
    }
}

/// One exchange with the server. The library waits for an answer for as long as the connection
/// lives, so a server that goes quiet would keep the download, and its place among those running,
/// for ever: `None` when the download is stopped meanwhile, an error when no answer came `within`.
/// Either way the session is out of step with its server, and good for nothing but closing.
async fn ask<T>(within: Duration, cancel: &Cancel, exchange: impl std::future::Future<Output = T>) -> Result<Option<T>> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(None),
        r = tokio::time::timeout(within, exchange) => r.map(Some).map_err(|_| silent(within)),
    }
}

/// What the server said about the file, or `None` when it wouldn't say. A connection that broke is
/// neither: taken for "no size", it would make a resume believe the file had changed.
fn said<T>(answer: suppaftp::FtpResult<T>) -> Result<Option<T>> {
    match answer {
        Ok(v) => Ok(Some(v)),
        Err(suppaftp::FtpError::ConnectionError(e)) => Err(failed("the connection broke off", suppaftp::FtpError::ConnectionError(e))),
        Err(_) => Ok(None),
    }
}

/// End a session without letting a server that never says goodbye hold anything up.
pub(crate) async fn leave(mut ftp: AsyncRustlsFtpStream) {
    let _ = tokio::time::timeout(GOODBYE, ftp.quit()).await;
}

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

/// The addresses of a server, IPv4 first: many FTP servers that have both kinds answer over IPv6 and
/// then have no data connection to offer there.
async fn addresses(t: &Target) -> Result<Vec<std::net::SocketAddr>> {
    #[cfg(test)]
    if t.host == "two.example" {
        return Ok(vec![([127, 0, 0, 1], 9).into(), (std::net::Ipv6Addr::LOCALHOST, t.port).into()]);
    }
    let mut all: Vec<_> = tokio::net::lookup_host((t.host.as_str(), t.port)).await.map(Iterator::collect).unwrap_or_default();
    all.sort_by_key(|a| !a.ip().to_canonical().is_ipv4());
    all.truncate(6);
    if all.is_empty() {
        return Err(Trouble::Quiet(format!("{} could not be found", t.host)).into());
    }
    Ok(all)
}

/// Connect to the first of the server's addresses that answers, tried side by side, and secure the connection.
async fn connect(t: &Target, within: Duration, refused: Refused) -> Result<Session> {
    let connect = async {
        let mut all = addresses(t).await?;
        // One that takes the connection and then says nothing must leave time for the next.
        let each = within / all.len() as u32;
        let mut last = None;
        let mut ftp = None;
        while !all.is_empty() {
            let (stream, addr) = match crate::dial::race(&all).await.and_then(|s| s.peer_addr().map(|a| (s, a))) {
                Ok(there) => there,
                Err(e) => {
                    last.get_or_insert(failed(format_args!("cannot connect to {}:{}", t.host, t.port), suppaftp::FtpError::ConnectionError(e)));
                    break;
                }
            };
            all.retain(|a| *a != addr);
            match tokio::time::timeout(each, Session::connect_with_stream(stream)).await {
                Ok(Ok(mut s)) => {
                    if addr.ip().to_canonical().is_ipv6() {
                        // `PASV` can only name an address of the old kind.
                        s.set_mode(suppaftp::types::Mode::ExtendedPassive);
                    }
                    ftp = Some(s);
                    break;
                }
                Ok(Err(e)) => last = Some(failed(format_args!("cannot connect to {}:{}", t.host, t.port), e)),
                Err(_) => last = Some(silent(each)),
            }
        }
        let Some(mut ftp) = ftp else { return Err(last.expect("there was at least one address")) };
        if t.secure {
            ftp = ftp.into_secure(tls(t, refused.clone())?, &t.host).await.map_err(|e| match refused.lock().unwrap().clone() {
                // In the words of the web's, which Properties looks for to show the certificate.
                Some(c) => anyhow!("the certificate of {} {}: the connection would not be safe, so reIDM did not sign in. For a server you know, Properties shows this one and lets you allow it", c.host, if c.changed { "is not the one you allowed for it: the server has a new one, or somebody else is answering in its place" } else { c.why.as_str() }),
                None => failed("the server would not secure the connection", e),
            })?;
        }
        Ok::<_, anyhow::Error>(ftp)
    };
    tokio::time::timeout(within, connect).await.map_err(|_| silent(within))?
}

/// Connect, sign in, and switch to binary transfers.
async fn open(t: &Target, within: Duration) -> Result<AsyncRustlsFtpStream> {
    let mut ftp = connect(t, within, Refused::default()).await?;
    // Servers behind NAT often name a private address for the data connection: use theirs.
    ftp.set_passive_nat_workaround(true);
    let sign_in = async {
        ftp.login(&t.user, &t.password).await.map_err(|e| failed(format_args!("the server refused to sign in {}", t.user), e))?;
        ftp.transfer_type(FileType::Binary).await.map_err(|e| anyhow!("{e}"))
    };
    tokio::time::timeout(within, sign_in).await.map_err(|_| silent(within))??;
    Ok(ftp)
}

/// Sign in and ask the file's size: what checking an FTP address before taking it means.
async fn check(t: Target, within: Duration) -> Result<Option<u64>> {
    let mut ftp = open(&t, within).await?;
    let size = match ftp.size(&t.path).await {
        Ok(s) => Some(s as u64),
        // No SIZE: the file may still be there; MDTM or a listing would say, but RETR will.
        Err(e) if e.to_string().contains("550") => bail!("the server has no file {}", t.path),
        Err(_) => None,
    };
    leave(ftp).await;
    Ok(size)
}

/// The most of a folder's list that is read.
const MOST_LIST: u64 = 16 << 20;

/// The lines a listing command answers with.
async fn lines(ftp: &mut Session, command: &str) -> suppaftp::FtpResult<Vec<String>> {
    let (_, stream) = ftp.custom_data_command(command, &[suppaftp::Status::AboutToSend, suppaftp::Status::AlreadyOpen]).await?;
    let mut stream = stream.take(MOST_LIST);
    let mut all = Vec::new();
    stream.read_to_end(&mut all).await.map_err(suppaftp::FtpError::ConnectionError)?;
    stream.into_inner().finish().await?;
    // Each line by itself, as one name in an old encoding is no reason to misread the others.
    Ok(all.split(|b| *b == b'\n').map(|l| text_of(l.strip_suffix(b"\r").unwrap_or(l))).filter(|l| !l.is_empty()).collect())
}

/// A line of `MLSD`: `type=file;size=12;modify=20261201120000; name`.
fn mlsd_entry(line: &str) -> Option<crate::listing::Entry> {
    let (facts, name) = line.split_once(' ')?;
    let fact = |want: &str| facts.split(';').filter_map(|f| f.split_once('=')).find(|(k, _)| k.eq_ignore_ascii_case(want)).map(|(_, v)| v);
    let kind = fact("type")?.to_ascii_lowercase();
    // `cdir` and `pdir` are the folder itself and the one above; `OS.unix=slink` is a link.
    let folder = kind == "dir";
    ((folder || kind == "file") && crate::listing::plain_name(name)).then(|| crate::listing::Entry { name: name.to_string(), folder, size: fact("size").filter(|_| !folder).and_then(|s| s.parse().ok()) })
}

/// A line of `LIST`, which every system writes its own way: Unix' or Windows'.
fn list_entry(line: &str) -> Option<crate::listing::Entry> {
    use suppaftp::list::ListParser;
    let f = ListParser::parse_posix(line).or_else(|_| ListParser::parse_dos(line)).ok()?;
    ((f.is_directory() || f.is_file()) && crate::listing::plain_name(f.name())).then(|| crate::listing::Entry { name: f.name().to_string(), folder: f.is_directory(), size: f.is_file().then(|| f.size() as u64) })
}

impl Manager {
    /// [`target`], with the password saved for the site where the address has none.
    fn ftp_target(&self, url: &str) -> Result<Target> {
        Ok(self.with_saved_password(target(url)?, url))
    }

    fn with_saved_password(&self, mut t: Target, url: &str) -> Target {
        let settings = self.0.settings.lock().unwrap();
        t.allowed.clone_from(&settings.allowed_certificates);
        if let Some(s) = signin::find(&settings.sign_ins, url) {
            (t.user, t.password) = (s.user.clone(), s.password.clone());
        }
        t
    }

    /// The certificate an `ftps` server is refused for, as [`Manager::refused_certificate`] tells it.
    pub(crate) async fn refused_by_ftp(&self, url: &str) -> Result<RefusedCertificate> {
        let t = self.with_saved_password(parts(url)?, url);
        if !t.secure {
            bail!("an ftp:// address is not encrypted, so its server shows no certificate");
        }
        let seen = Refused::default();
        let r = connect(&t, self.settings().connect_timeout(), seen.clone()).await;
        let found = seen.lock().unwrap().take();
        match (found, r) {
            (Some(c), _) => Ok(c),
            (None, Ok(ftp)) => {
                leave(ftp).await;
                bail!("nothing is wrong with the server's certificate")
            }
            (None, Err(e)) => Err(e),
        }
    }

    /// What the folder at `url` holds. Links on the server are left out: they may lead anywhere,
    /// in a circle among other places. `session` is used when there is one, and kept for the next.
    pub(crate) async fn ftp_folder(&self, session: &mut Option<Session>, url: &str) -> Result<Vec<crate::listing::Entry>> {
        let t = self.with_saved_password(parts(url)?, url);
        let within = self.settings().connect_timeout();
        let mut ftp = match session.take() {
            Some(s) => s,
            None => open(&t, within).await?,
        };
        // A server says no to one folder and goes on; one that says nothing is out of step.
        let quiet = |_| silent(within);
        if let Err(e) = tokio::time::timeout(within, ftp.cwd(&t.path)).await.map_err(quiet)? {
            *session = Some(ftp);
            return Err(failed(format_args!("the server would not open {}", t.path), e));
        }
        // Without its name in the command: some servers take a name with a space or a dash apart.
        let precise = tokio::time::timeout(within, lines(&mut ftp, "MLSD")).await.map_err(quiet)?;
        let list = match precise {
            Ok(l) => l.iter().filter_map(|l| mlsd_entry(l)).collect(),
            Err(suppaftp::FtpError::ConnectionError(e)) => return Err(failed("the connection broke off", suppaftp::FtpError::ConnectionError(e))),
            Err(_) => tokio::time::timeout(within, lines(&mut ftp, "LIST")).await.map_err(quiet)?.map_err(|e| failed(format_args!("the server would not list {}", t.path), e))?.iter().filter_map(|l| list_entry(l)).collect(),
        };
        *session = Some(ftp);
        Ok(list)
    }

    pub(crate) async fn check_ftp(&self, url: &str, within: Duration) -> Result<Option<u64>> {
        check(self.ftp_target(url)?, within).await
    }

    pub(crate) async fn run_ftp(&self, id: u64, live: Live, mut item: Item) -> Result<bool> {
        let t = self.ftp_target(&item.request.url)?;
        let opts = self.settings();
        live.limiter.set_rate(item.speed_limit.unwrap_or(0));
        let Some(mut ftp) = self.patiently(id, &live, || open(&t, opts.connect_timeout())).await? else { return Ok(false) };
        let within = opts.connect_timeout();
        let Some(size) = ask(within, &live.cancel, ftp.size(&t.path)).await? else { return Ok(false) };
        let size = said(size)?.map(|s| s as u64);
        let Some(modified) = ask(within, &live.cancel, ftp.mdtm(&t.path)).await? else { return Ok(false) };
        let modified = said(modified)?.map(|m| m.to_string());

        // The first run records what the file is; a later one checks it is still that file.
        let begun = item.downloaded > 0;
        if begun && (item.size != size || (item.last_modified.is_some() && modified.is_some() && item.last_modified != modified)) {
            return Err(ChangedOnServer::new(format!("its size or date is not what it was: {} bytes, {}", size.map(|s| s.to_string()).unwrap_or("?".into()), modified.clone().unwrap_or("?".into()))).into());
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

        let part = self.begin_part(&mut item).await?;
        // Several connections, as for a web download: when the file is big enough, more than one
        // is allowed (and the server hasn't been seen to refuse them), and the server resumes.
        let allowed = crate::hosts::host_of(&item.request.url).and_then(|h| self.0.hosts.limit(&h));
        let conns = allowed.map_or(opts.connections, |a| a.min(opts.connections)).max(1);
        let several = item.segments.len() > 1;
        if let Some(sz) = size.filter(|s| *s >= MIN_SPLIT && (conns > 1 || several)) {
            let Some(rest) = ask(within, &live.cancel, takes_rest(&mut ftp)).await? else { return Ok(false) };
            if rest {
                let ranges = ranges_for(&item.segments, sz, conns as u64);
                return self.run_ftp_parallel(id, &live, &t, ftp, sz, conns, &part, ranges, &item.request.url).await;
            }
        }
        let (p, some) = (part.clone(), item.downloaded > 0);
        let file = tokio::task::spawn_blocking(move || disk::open_part(&p, some)).await.map_err(|e| anyhow!("{e}"))?.map_err(|e| write_error(e, &part))?;
        let mut file = tokio::fs::File::from_std(file);
        // Continue only from bytes that are on disk, and only when they are the file's first ones:
        // what several connections fetched is spread over the file.
        let on_disk = file.metadata().await?.len();
        let mut offset = if !several && item.downloaded > 0 && on_disk >= item.downloaded { item.downloaded } else { 0 };
        if offset > 0 && size == Some(offset) {
            // All of it came in an earlier run, which could not move it into place.
            drop(file);
            leave(ftp).await;
            self.record_ftp(id, offset, true);
            self.finalize(id, &part, &live).await?;
            self.verify_checksum(id).await?;
            return Ok(true);
        }
        if offset > 0 {
            let Some(rest) = ask(within, &live.cancel, takes_rest(&mut ftp)).await? else { return Ok(false) };
            if !rest {
                tracing::info!("download {id}: the server can't resume; starting again from the beginning");
                offset = 0;
            }
        }
        let _ = ftp.resume_transfer(offset as usize).await;
        file.set_len(offset).await.map_err(|e| write_error(e, &part))?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        live.progress.store(offset, Ordering::Relaxed);

        let Some(stream) = ask(within, &live.cancel, ftp.retr_as_stream(&t.path)).await? else { return Ok(false) };
        let mut stream = stream.map_err(|e| failed(format_args!("the server would not send {}", t.path), e))?;
        let idle_limit = opts.idle_timeout();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = offset;
        let mut recorded = Instant::now();
        let ended = loop {
            let n = tokio::select! {
                biased;
                _ = live.cancel.cancelled() => break Ok(false),
                r = tokio::time::timeout(idle_limit, stream.read(&mut buf)) => match r {
                    Err(_) => break Err(Trouble::Quiet(format!("no data received for {}s", idle_limit.as_secs())).into()),
                    Ok(Err(e)) => break Err(Trouble::Quiet(format!("the transfer broke off: {e}")).into()),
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
                if let Err(e) = disk::flush_async(&mut file).await {
                    break Err(write_error(e, &part));
                }
                self.record_ftp(id, done, false);
                recorded = Instant::now();
            }
        };
        // What arrived is kept, however the transfer ended.
        disk::flush_async(&mut file).await.map_err(|e| write_error(e, &part))?;
        drop(file);
        match ended {
            Ok(true) => {
                // What is on disk is recorded before the server is asked how the transfer
                // ended: a transfer it cut short keeps its bytes for the resume.
                self.record_ftp(id, done, false);
                if let Some(s) = size.filter(|s| *s != done) {
                    return Err(Trouble::Quiet(format!("the transfer ended at {done} of {s} bytes")).into());
                }
                // Its word that this was all is needed only where the size isn't known. With every
                // byte here, a server that never says so doesn't get to hold up the file.
                if size.is_none() {
                    let Some(end) = ask(within, &live.cancel, stream.finish()).await? else { return Ok(false) };
                    end.map_err(|e| failed("the server did not confirm the transfer", e))?;
                } else {
                    let _ = tokio::time::timeout(GOODBYE, stream.finish()).await;
                }
                leave(ftp).await;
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

impl Manager {
    /// An FTP download over several connections, each with a session of its own, `REST` at its
    /// range's start and reading only to its range's end. A connection the server refuses leaves
    /// its ranges to the others (and the server's limit is learnt); a range whose connection
    /// breaks goes back for another to take.
    #[allow(clippy::too_many_arguments)]
    async fn run_ftp_parallel(&self, id: u64, live: &Live, t: &Target, first: AsyncRustlsFtpStream, size: u64, conns: usize, part: &Path, mut segs: Vec<Segment>, url: &str) -> Result<bool> {
        let opts = self.settings();
        let within = opts.connect_timeout();
        let need = segs.iter().filter(|s| s.done > 0).map(|s| s.start + s.done).max().unwrap_or(0);
        let (file, lost) = {
            let p = part.to_path_buf();
            tokio::task::spawn_blocking(move || -> std::io::Result<(std::fs::File, bool)> {
                let f = disk::open_part(&p, need > 0)?;
                let len = f.metadata()?.len();
                // Room for the whole file, keeping what is there.
                if len < size {
                    f.set_len(size)?;
                }
                Ok((f, len < need))
            })
            .await
            .map_err(|e| anyhow!("{e}"))?
            .map_err(|e| write_error(e, part))?
        };
        if lost {
            // Deleted or cut short between runs. Its length is the whole file's again now, so
            // from here on nothing would show that what the list counts is only zeros.
            tracing::warn!("saved progress for download {id} is not on disk; restarting it");
            for s in &mut segs {
                s.done = 0;
                s.finished = false;
            }
            if let Some(slot) = self.0.db.lock().unwrap().items.get_mut(&id) {
                slot.segments = segs.clone();
                slot.downloaded = 0;
            }
        }
        let file = Arc::new(file);
        live.progress.store(segs.iter().map(|s| s.done).sum(), Ordering::Relaxed);

        // Sessions: the one already open, and as many more as the server lets in, up to one for
        // each range still to fetch.
        let conns = conns.min(segs.iter().filter(|s| !s.complete()).count());
        let mut sessions = vec![first];
        let extra = tokio::select! {
            r = futures_util::future::join_all((1..conns).map(|_| open(t, within))) => r,
            _ = live.cancel.cancelled() => return Ok(false),
        };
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

        {
            let mut p = live.plan.lock().unwrap();
            p.segs = segs;
            p.workers = sessions.len();
            p.target = conns;
        }
        let worker = |first: AsyncRustlsFtpStream| {
            let (file, live, opts) = (&file, live, &opts);
            async move {
                let mut session = Some(first);
                // Tries in a row that brought nothing.
                let mut attempt = 0;
                loop {
                    let (i, from, end) = {
                        let mut p = live.plan.lock().unwrap();
                        let next = if live.cancel.load(Ordering::SeqCst) { None } else { claim(&mut p.segs, false) };
                        let Some(i) = next else {
                            p.workers -= 1;
                            return Ok(());
                        };
                        (i, p.segs[i].start + p.segs[i].done, p.segs[i].end)
                    };
                    let mut refused = false;
                    let r = async {
                        // A session that cut a transfer short was closed; a new one does the next range.
                        let ftp = match session.take() {
                            Some(s) => s,
                            None => tokio::select! {
                                r = reopen(t, within) => r.inspect_err(|_| refused = true)?,
                                _ = live.cancel.cancelled() => return Ok(()),
                            },
                        };
                        self.fetch_ftp_range(live, ftp, t, file, part, (i, from, end), opts).await
                    }
                    .await;
                    let wait = {
                        let mut p = live.plan.lock().unwrap();
                        p.segs[i].active = false;
                        let moved = p.segs[i].start + p.segs[i].done > from;
                        let Err(e) = r else {
                            attempt = 0;
                            continue;
                        };
                        // No other try, and no other connection, can do anything about a full disk.
                        if is_fatal(&e) {
                            p.workers -= 1;
                            live.cancel.set();
                            return Err(e);
                        }
                        attempt = if moved { 0 } else { attempt + 1 };
                        // One the server won't let back in leaves the rest to those that are; the
                        // last one standing keeps trying, as does any whose transfer failed.
                        if refused && p.workers > 1 || opts.out_of_retries(attempt) {
                            p.workers -= 1;
                            return Err(e);
                        }
                        tracing::debug!("download {id}: a connection gave up its range ({e:#}); try {attempt}");
                        if moved { Duration::ZERO } else { opts.retry_wait(attempt) }
                    };
                    nap(wait, &live.cancel).await;
                }
            }
        };
        let all = futures_util::future::join_all(sessions.into_iter().map(worker));
        // Beside the connections, not between their turns: they carry on while the disk flushes.
        let record = async {
            let mut saved = None;
            loop {
                tokio::time::sleep(CHECKPOINT_EVERY).await;
                if let Err(e) = self.checkpoint(id, live, &file, &mut saved).await {
                    tracing::warn!("download {id}: progress not recorded this time: {e:#}");
                }
            }
        };
        let results: Vec<Result<()>> = tokio::select! {
            r = all => r,
            () = record => unreachable!("it never ends"),
        };
        // What arrived is kept, however the transfer ended.
        let recorded = self.checkpoint(id, live, &file, &mut None).await;
        drop(file);
        let mut errors: Vec<anyhow::Error> = results.into_iter().filter_map(Result::err).collect();
        if let Some(i) = errors.iter().position(is_fatal) {
            return Err(errors.swap_remove(i));
        }
        let complete = live.plan.lock().unwrap().segs.iter().all(Segment::complete);
        if live.cancel.load(Ordering::SeqCst) && !complete {
            return Ok(false);
        }
        recorded?;
        if !complete {
            return Err(errors.pop().unwrap_or_else(|| anyhow!("the connections ended with ranges left")));
        }
        self.finalize(id, part, live).await?;
        self.verify_checksum(id).await?;
        Ok(true)
    }

    /// Fetch range `i` of an FTP download, from byte `from` to `end`, over `ftp`, which is closed
    /// afterwards: the server sends on to the end of the file. Returns early, with what arrived
    /// counted, when the download is stopped.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_ftp_range(&self, live: &Live, mut ftp: AsyncRustlsFtpStream, t: &Target, file: &std::fs::File, part: &Path, (i, from, end): (usize, u64, u64), opts: &Settings) -> Result<()> {
        let idle_limit = opts.idle_timeout();
        ftp.resume_transfer(from as usize).await.map_err(|e| failed(format_args!("the server can't resume at {from}"), e))?;
        let Some(stream) = ask(opts.connect_timeout(), &live.cancel, ftp.retr_as_stream(&t.path)).await? else { return Ok(()) };
        let mut stream = stream.map_err(|e| failed(format_args!("the server would not send {}", t.path), e))?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut off = from;
        while off <= end {
            let n = tokio::select! {
                biased;
                _ = live.cancel.cancelled() => return Ok(()),
                r = tokio::time::timeout(idle_limit, stream.read(&mut buf)) => match r {
                    Err(_) => return Err(Trouble::Quiet(format!("no data received for {}s", idle_limit.as_secs())).into()),
                    Ok(Err(e)) => return Err(Trouble::Quiet(format!("the transfer broke off: {e}")).into()),
                    Ok(Ok(n)) => n,
                },
            };
            if n == 0 {
                return Err(Trouble::Quiet(format!("the server stopped sending at {off} of {}", end + 1)).into());
            }
            // Only this range: the server sends on to the end of the file.
            let take = (n as u64).min(end + 1 - off);
            live.limiter.take(take, live.cancel.cancelled()).await;
            if let Some(q) = &live.queue_limiter {
                q.take(take, live.cancel.cancelled()).await;
            }
            self.0.limiter.take(take, live.cancel.cancelled()).await;
            self.write_part(file, &buf[..take as usize], off).map_err(|e| write_error(e, part))?;
            off += take;
            live.plan.lock().unwrap().segs[i].done += take;
            live.progress.add(take);
        }
        Ok(())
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
        assert_eq!(t, Target { host: "ftp.example.org".into(), port: 21, secure: false, user: "anonymous".into(), password: "anonymous@".into(), path: "/pub/My File.iso".into(), allowed: vec![] });
        let t = target("ftps://me:p%40ss@[::1]:2121/x.bin").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.secure, t.user.as_str(), t.password.as_str()), ("::1", 2121, true, "me", "p@ss"));
        assert!(target("ftp://h/dir/").is_err(), "a folder is not a file");
        assert!(target("http://h/x").is_err());
        assert!(is_ftp("FTP://h/x") && is_ftp("ftps://h/x") && !is_ftp("https://h/x"));
    }

    mod ftp_server {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/ftp_server.rs"));
    }
    use ftp_server::{body, serve, Server};

    #[tokio::test(flavor = "multi_thread")]
    async fn the_next_address_is_tried_when_one_does_not_answer() {
        // `two.example` has an IPv4 address where nothing listens, and an IPv6 one.
        let Ok(l) = std::net::TcpListener::bind("[::1]:0") else {
            eprintln!("SKIPPED: this computer has no IPv6");
            return;
        };
        let s = Arc::new(Server::default());
        let data = body(300_000, 9);
        s.files.lock().unwrap().insert("/f.bin".into(), (data.clone(), "20261201120000".into()));
        let port = ftp_server::serve_on(l, s.clone());
        let d = std::env::temp_dir().join(format!("reidm-ftp-unit-six-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let m = Manager::open(&d.join("data"), d.join("dl"), 4).unwrap();
        let id = m.add(Request { url: format!("ftp://me:secret@two.example:{port}/f.bin"), ..Default::default() }).unwrap();
        let it = ended(&m, id).await;
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == data);
        assert!(s.log.lock().unwrap().iter().any(|c| c.starts_with("EPSV")), "PASV has no word for an IPv6 address");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A download of `size` bytes from a server of the test's own, over four connections.
    fn started(name: &str, size: usize, before: impl Fn(&Manager)) -> (Manager, PathBuf, u64, Vec<u8>, Arc<Server>) {
        let s = Arc::new(Server::default());
        let data = body(size, 5);
        s.files.lock().unwrap().insert("/f.bin".into(), (data.clone(), "20261201120000".into()));
        let port = serve(s.clone());
        let d = std::env::temp_dir().join(format!("reidm-ftp-unit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let m = Manager::open(&d.join("data"), d.join("dl"), 4).unwrap();
        before(&m);
        let id = m.add(Request { url: format!("ftp://me:secret@127.0.0.1:{port}/f.bin"), dir: Some(d.join("dl")), ..Default::default() }).unwrap();
        (m, d, id, data, s)
    }

    async fn ended(m: &Manager, id: u64) -> Item {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let it = m.get(id).unwrap();
            if matches!(it.status, Status::Done | Status::Failed(_)) {
                return it;
            }
            assert!(Instant::now() < end, "still {:?} at {}", it.status, it.downloaded);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_disk_ends_an_ftp_download_and_says_so() {
        let (m, d, id, data, s) = started("full", 4 << 20, |m| m.0.faults.fail_after.store(1_000_000, Ordering::SeqCst));
        let it = ended(&m, id).await;
        let Status::Failed(why) = &it.status else { panic!("{:?}", it.status) };
        assert!(why.contains("disk is full"), "{why}");
        let logins = s.log.lock().unwrap().iter().filter(|c| c.starts_with("USER")).count();
        assert!(logins <= 8, "the server is not signed in to again and again: {logins}");
        assert!(it.downloaded > 0 && it.downloaded <= 1_000_000, "what fitted is kept: {}", it.downloaded);
        m.0.faults.fail_after.store(0, Ordering::SeqCst);
        m.resume(id).unwrap();
        let it = ended(&m, id).await;
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == data);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_flush_neither_holds_up_the_connections_nor_counts_what_it_does_not_cover() {
        // Slowed down to take about eight seconds: the first flush comes after three.
        let (m, d, id, data, _s) = started("flush", 32 << 20, |m| {
            m.0.faults.sync_ms.store(1500, Ordering::SeqCst);
            m.update_settings(SettingsPatch { speed_limit: Some(4 << 20), limit_enabled: Some(true), ..Default::default() }).unwrap();
        });
        let recorded = |m: &Manager| m.0.db.lock().unwrap().items.get(&id).unwrap().downloaded;
        let now = |m: &Manager| m.get(id).unwrap().downloaded;
        let end = Instant::now() + Duration::from_secs(20);
        while !m.0.faults.syncing.load(Ordering::SeqCst) {
            assert!(Instant::now() < end, "never flushed");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // Read once the flush has begun, so at least what it covers.
        let covered = now(&m);
        assert!(covered < 28 << 20, "still downloading: {covered}");
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(now(&m) > covered, "the connections carry on during a flush");
        while recorded(&m) == 0 {
            assert!(Instant::now() < end, "never recorded");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(recorded(&m) <= covered, "{} recorded, {covered} flushed", recorded(&m));
        m.0.faults.sync_ms.store(0, Ordering::SeqCst);
        let it = ended(&m, id).await;
        assert_eq!(it.status, Status::Done);
        assert!(std::fs::read(&it.path).unwrap() == data);
        let _ = std::fs::remove_dir_all(&d);
    }
}
