//! The speed limit for what ffmpeg fetches. It has no limit of its own, so while it cuts a part out of a
//! video, it and yt-dlp connect through a small HTTP proxy in reIDM, which draws from the same allowances
//! as reIDM's own connections: a new limit counts at once, without starting the part again. What is
//! encrypted stays so; only bytes are counted. It listens on this computer only and takes nobody
//! without the password made up for that one run.

use crate::{Limiter, Live, Manager};
use anyhow::{bail, Context, Result};
use base64::Engine;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// How long a caller may take to say what it wants, and a server to be reached.
const PATIENCE: Duration = Duration::from_secs(30);

/// The most a request's head may have, and the most connections at once.
const HEAD: usize = 64 << 10;
const AT_ONCE: usize = 64;

/// The proxy of one run, which ends with it.
pub(crate) struct Meter {
    /// Its address, with the name and the password in it.
    pub url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Manager {
    /// A meter for a part of the video at `page`, where the way out is direct: another proxy, or one the
    /// computer names, would be left out by it. None then, and none when there can't be one.
    pub(crate) async fn meter(&self, live: &Live, page: &str) -> Option<Meter> {
        let direct = {
            let told = self.0.settings.lock().unwrap().proxy.for_videos(page);
            match told {
                Some(said) => said.is_empty(),
                None => crate::sysproxy::none_is_set(),
            }
        };
        if !direct {
            return None;
        }
        let limits = [Some(live.limiter.clone()), live.queue_limiter.clone(), Some(self.0.limiter.clone())].into_iter().flatten().collect();
        Meter::start(limits).await.inspect_err(|e| tracing::warn!("no speed limit for this part of a video: {e:#}")).ok()
    }
}

impl Meter {
    async fn start(limits: Vec<Arc<Limiter>>) -> Result<Meter> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let mut secret = [0u8; 24];
        crate::certs::random(&mut secret)?;
        let password = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret);
        let url = format!("http://reidm:{password}@{}", listener.local_addr()?);
        let sign_in: Arc<str> = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("reidm:{password}"))).into();
        let task = tokio::spawn(async move {
            // Dropped with the task, and every connection with it.
            let mut open = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    c = listener.accept(), if open.len() < AT_ONCE => match c {
                        Ok((c, _)) => {
                            let (sign_in, limits) = (sign_in.clone(), limits.clone());
                            open.spawn(async move {
                                if let Err(e) = serve(c, &sign_in, &limits).await {
                                    tracing::debug!("the meter: {e:#}");
                                }
                            });
                        }
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    },
                    Some(_) = open.join_next() => {}
                }
            }
        });
        Ok(Meter { url, task })
    }
}

/// One request: `CONNECT host:port` for what is encrypted, `GET http://host/…` for what isn't.
async fn serve(mut c: TcpStream, sign_in: &str, limits: &[Arc<Limiter>]) -> Result<()> {
    let _ = c.set_nodelay(true);
    let mut got = Vec::new();
    let end = tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(i);
            }
            if got.len() > HEAD {
                bail!("a request without an end");
            }
            if c.read_buf(&mut got).await? == 0 {
                bail!("closed before it asked for anything");
            }
        }
    })
    .await
    .context("a caller that says nothing")??;
    let rest = got.split_off(end + 4);
    let head = std::str::from_utf8(&got[..end]).context("not a request")?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) = (first.next(), first.next(), first.next(), first.next()) else { bail!("not a request") };
    let headers: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once(':')).collect();
    if !headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("proxy-authorization") && v.trim() == sign_in) {
        // ffmpeg gives its password only when it is asked for one.
        c.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"reIDM\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    }
    let tunnel = method == "CONNECT";
    let u = url::Url::parse(&if tunnel { format!("http://{target}") } else { target.to_string() }).context("no address")?;
    let (Some(host), "http") = (u.host_str(), u.scheme()) else { bail!("no address") };
    let port = u.port().unwrap_or(if tunnel { 443 } else { 80 });
    let mut server = match tokio::time::timeout(PATIENCE, crate::dial::connect(host, port)).await {
        Ok(Ok(s)) => s,
        r => {
            c.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
            bail!("{host}:{port} can't be reached: {r:?}");
        }
    };
    let _ = server.set_nodelay(true);
    if tunnel {
        c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
    } else {
        // One request to a connection: the next may be for another server.
        let mut ask = format!("{method} {} {version}\r\n", &u[url::Position::BeforePath..url::Position::AfterQuery]);
        for (n, v) in headers.iter().filter(|(n, _)| !["proxy-authorization", "proxy-connection", "connection", "keep-alive"].contains(&n.to_ascii_lowercase().as_str())) {
            ask += &format!("{n}:{v}\r\n");
        }
        server.write_all((ask + "Connection: close\r\n\r\n").as_bytes()).await?;
    }
    server.write_all(&rest).await?;
    let (mut from_caller, mut to_caller) = c.split();
    let (mut from_server, mut to_server) = server.split();
    let up = async {
        let r = tokio::io::copy(&mut from_caller, &mut to_server).await;
        let _ = to_server.shutdown().await;
        r.map(drop)
    };
    let down = async {
        let mut buf = vec![0u8; 16 << 10];
        loop {
            let n = from_server.read(&mut buf).await?;
            if n == 0 {
                return to_caller.shutdown().await;
            }
            for l in limits {
                l.take(n as u64, std::future::pending()).await;
            }
            to_caller.write_all(&buf[..n]).await?;
        }
    };
    tokio::pin!(up, down);
    // What the server says is all there is to wait for; a caller that has gone needs no more of it.
    tokio::select! {
        r = &mut down => r?,
        r = &mut up => {
            r?;
            down.await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    mod http_server {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/http_server.rs"));
    }

    async fn ask(at: &str, said: &str) -> Vec<u8> {
        let mut s = TcpStream::connect(at).await.unwrap();
        s.write_all(said.as_bytes()).await.unwrap();
        let mut all = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(60), s.read_to_end(&mut all)).await.expect("it ends");
        all
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_goes_through_the_meter_is_whole_and_takes_its_time() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        // It keeps the connection open, as servers do, unless it is told not to.
        let srv = http_server::http(move |a, _, s| http_server::reply(s, "200 OK", if a.header("proxy-authorization").is_some() || a.path != "/v?x=1" { "X-Wrong: yes\r\n" } else { "" }, &sent));
        let limit = Arc::new(Limiter::new(100_000));
        let m = Meter::start(vec![limit.clone()]).await.unwrap();
        let (sign_in, at) = m.url.strip_prefix("http://").unwrap().split_once('@').unwrap();
        let auth = format!("Proxy-Authorization: Basic {}\r\n", base64::engine::general_purpose::STANDARD.encode(sign_in));
        let here = format!("127.0.0.1:{}", srv.port);

        let began = Instant::now();
        let got = ask(at, &format!("GET http://{here}/v?x=1 HTTP/1.1\r\nHost: {here}\r\n{auth}Connection: keep-alive\r\n\r\n")).await;
        assert!(got.ends_with(&data) && !String::from_utf8_lossy(&got[..200]).contains("X-Wrong"), "{:?}", String::from_utf8_lossy(&got[..200.min(got.len())]));
        // 300 kB at 100 kB/s, less the half second that a limit lets through at once.
        assert!(began.elapsed() >= Duration::from_secs(2), "{:?}", began.elapsed());

        // A tunnel, as for https; a limit taken away counts from then on.
        limit.set_rate(0);
        let got = ask(at, &format!("CONNECT {here} HTTP/1.1\r\nHost: {here}\r\n{auth}\r\nGET /v?x=1 HTTP/1.1\r\nHost: {here}\r\nConnection: close\r\n\r\n")).await;
        assert!(got.starts_with(b"HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK") && got.ends_with(&data));

        // Nobody else gets through it: not without the password, nor with another.
        let before = srv.count();
        for wrong in ["", "Proxy-Authorization: Basic cmVpZG06\r\n"] {
            let got = ask(at, &format!("GET http://{here}/v?x=1 HTTP/1.1\r\nHost: {here}\r\n{wrong}\r\n")).await;
            assert!(got.starts_with(b"HTTP/1.1 407 ") && got.ends_with(b"\r\n\r\n"));
        }
        assert_eq!(srv.count(), before);
        // Gone with the run.
        let at = at.to_string();
        drop(m);
        let until = Instant::now() + Duration::from_secs(20);
        while TcpStream::connect(&at).await.is_ok() {
            assert!(Instant::now() < until, "it still listens");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The real ffmpeg, where there is one: it signs in to the meter, and what it reads is metered.
    #[tokio::test(flavor = "multi_thread")]
    async fn ffmpeg_fetches_through_the_meter() {
        let Some(ffmpeg) = crate::media::find_on_path("ffmpeg") else {
            eprintln!("SKIPPED: no ffmpeg");
            return;
        };
        // Silence, as the simplest file there is: 200 kB of samples.
        let mut wav = b"RIFF\x64\x0d\x03\x00WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x40\x0d\x03\0".to_vec();
        wav.resize(wav.len() + 200_000, 0);
        let srv = http_server::http(move |a, _, s| http_server::ranged(a, s, &wav));
        let m = Meter::start(vec![Arc::new(Limiter::new(100_000))]).await.unwrap();
        let run = |proxy: String| {
            let mut c = tokio::process::Command::new(&ffmpeg);
            c.args(["-nostdin", "-v", "error", "-i", &srv.url("/a.wav"), "-f", "null", "-"]).env("http_proxy", proxy).env_remove("no_proxy").env_remove("NO_PROXY").kill_on_drop(true);
            c
        };
        let began = Instant::now();
        let out = run(m.url.clone()).output().await.unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(srv.count() > 0 && began.elapsed() >= Duration::from_secs(1), "{:?}", began.elapsed());
        let wrong = m.url.replace("http://reidm:", "http://reidm:x");
        assert!(!run(wrong).output().await.unwrap().status.success());
        if let Ok(address) = std::env::var("REIDM_METER_BY_HAND") {
            let mut c = tokio::process::Command::new(&ffmpeg);
            let out = c.args(["-nostdin", "-v", "error", "-t", "1", "-i", &address, "-f", "null", "-"]).env("http_proxy", &m.url).output().await.unwrap();
            eprintln!("{address}: {} {}", out.status, String::from_utf8_lossy(&out.stderr));
        }
    }
}
