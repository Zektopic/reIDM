//! What went wrong between reIDM and a server: whether another try may help, and how to say it so
//! that the user knows what to do.
//!
//! These errors carry the server's name and never the address: its query often holds a key that
//! gives the file to whoever has it, and messages end up in screenshots and bug reports.

use crate::{hosts, Proxy, ProxyMode};
use reqwest::{header, StatusCode};
use std::error::Error;
use std::time::Duration;

#[derive(Debug)]
pub(crate) enum Trouble {
    /// The server answered, but not with the file.
    Refused {
        status: StatusCode,
        /// How long it asks to be left alone (`Retry-After`).
        after: Option<Duration>,
        /// It wants a browser that runs its page's scripts (Cloudflare says so in a header).
        challenge: bool,
        /// It asks for a user name and password of the kind reIDM can give (HTTP Basic).
        password: bool,
    },
    /// Asked for a part, the server sends the whole file, or says that it has no such part.
    NoParts,
    /// Sent on from address to address without end, or to one that isn't safe.
    Astray(&'static str),
    /// No answer, or one that broke off.
    /// `via`: the environment variable that names a proxy for it, and that proxy.
    Broken { host: String, error: reqwest::Error, via: Option<(String, String)> },
    /// Not a word from the server in all the time it had.
    Silent { host: String, within: Duration },
    /// The connection failed part way, as noticed here: the server went quiet, or sent less than
    /// it had said.
    Quiet(String),
}

/// Why there was no answer, as far as the error says.
#[derive(Debug, PartialEq, Eq)]
enum Cause {
    /// What is wrong with the certificate.
    Certificate(&'static str),
    NotFound,
    /// The system, or a program on this computer, doesn't let reIDM connect.
    Blocked,
    Offline,
    Refused,
    ProxySignIn,
    ProxyFailed,
    /// It offers no way to encrypt that reIDM has.
    OldServer,
    Silent,
    BrokeOff,
}

/// `e` and what caused it. An `io::Error` made from another error doesn't name that one as its
/// source, only that one's own source; TLS errors arrive that way.
fn causes<'a>(e: &'a (dyn Error + 'static)) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    std::iter::successors(Some(e), |&e| match e.downcast_ref::<std::io::Error>().and_then(|i| i.get_ref()) {
        Some(inner) => Some(inner as &(dyn Error + 'static)),
        None => e.source(),
    })
}

pub(crate) fn certificate(e: &rustls::Error) -> Option<&'static str> {
    use rustls::CertificateError as C;
    let rustls::Error::InvalidCertificate(c) = e else { return None };
    Some(match c {
        C::Expired | C::ExpiredContext { .. } => "has expired",
        C::NotValidYet | C::NotValidYetContext { .. } => "is not valid yet (is this computer's clock right?)",
        C::NotValidForName | C::NotValidForNameContext { .. } => "is another site's",
        C::Revoked => "was revoked",
        C::Other(o) if o.0.is::<crate::certs::Changed>() => "is not the one you allowed for it: the server has a new one, or somebody else is answering in its place",
        C::UnknownIssuer => "was issued by somebody this computer doesn't know",
        _ => "is not right",
    })
}

/// The server and reIDM found no way to encrypt that both know.
fn nothing_in_common(e: &rustls::Error) -> bool {
    use rustls::AlertDescription as A;
    matches!(e, rustls::Error::PeerIncompatible(_) | rustls::Error::AlertReceived(A::HandshakeFailure | A::ProtocolVersion | A::InsufficientSecurity))
}

impl Cause {
    /// By the types in the chain first; the name lookup and the proxy only say it in words.
    fn of(e: &reqwest::Error) -> Cause {
        use std::io::ErrorKind as K;
        for c in causes(e) {
            if let Some(why) = c.downcast_ref::<rustls::Error>().and_then(certificate) {
                return Cause::Certificate(why);
            }
            if c.downcast_ref::<rustls::Error>().is_some_and(nothing_in_common) {
                return Cause::OldServer;
            }
            let said = c.to_string();
            if said.contains("dns error") {
                return Cause::NotFound;
            }
            if said.contains("proxy authorization required") {
                return Cause::ProxySignIn;
            }
            // The proxy's own no; where it could not be reached itself, the next cause says why.
            if (said.contains("tunnel error") || said.contains("SOCKS")) && !said.contains("underlying connection") {
                return Cause::ProxyFailed;
            }
            if let Some(io) = c.downcast_ref::<std::io::Error>().filter(|_| e.is_connect()) {
                match io.kind() {
                    K::PermissionDenied => return Cause::Blocked,
                    K::NetworkUnreachable | K::HostUnreachable | K::NetworkDown | K::AddrNotAvailable => return Cause::Offline,
                    K::ConnectionRefused => return Cause::Refused,
                    _ => {}
                }
            }
        }
        if e.is_timeout() {
            Cause::Silent
        } else {
            Cause::BrokeOff
        }
    }
}

fn host(url: &str) -> String {
    hosts::host_of(url).unwrap_or_else(|| "the server".into())
}

/// `Retry-After`: seconds, or the time to come back.
fn retry_after(h: &header::HeaderMap) -> Option<Duration> {
    let v = h.get(header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(s) = v.parse() {
        return Some(Duration::from_secs(s));
    }
    let at = chrono::DateTime::parse_from_rfc2822(v).ok()?;
    (at.to_utc() - chrono::Utc::now()).to_std().ok()
}

/// The answer, unless its status says that it isn't the file.
pub(crate) fn accepted(r: reqwest::Response) -> Result<reqwest::Response, Trouble> {
    let status = r.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return Ok(r);
    }
    let says = |h: header::HeaderName, what: &str| r.headers().get(h).is_some_and(|v| v.as_bytes().to_ascii_lowercase().starts_with(what.as_bytes()));
    // Cloudflare says so; Akamai refuses with a page of its own whatever isn't a browser to it.
    let challenge = r.headers().get("cf-mitigated").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"challenge"))
        || status == StatusCode::FORBIDDEN && says(header::SERVER, "akamaighost") && says(header::CONTENT_TYPE, "text/html");
    let password = r.headers().get_all(header::WWW_AUTHENTICATE).iter().any(|v| v.as_bytes().get(..5).is_some_and(|k| k.eq_ignore_ascii_case(b"basic")));
    Err(Trouble::Refused { status, after: retry_after(r.headers()), challenge, password })
}

impl Trouble {
    /// A request to `url` that got no answer.
    pub(crate) fn broken(url: &str, error: reqwest::Error) -> Self {
        Trouble::Broken { host: host(url), via: crate::sysproxy::of_environment(url), error: error.without_url() }
    }

    pub(crate) fn silent(url: &str, within: Duration) -> Self {
        Trouble::Silent { host: host(url), within }
    }

    /// `429 Too Many Requests` / `503 Service Unavailable`: how servers that cap connections per
    /// client usually refuse an extra one. Some send it the whole file instead.
    pub(crate) fn busy(&self) -> bool {
        matches!(self, Trouble::NoParts) || matches!(self, Trouble::Refused { status, .. } if matches!(status.as_u16(), 429 | 503))
    }

    /// The server took the request, and closed the connection without a word.
    pub(crate) fn hung_up(&self) -> bool {
        matches!(self, Trouble::Broken { error, .. } if !error.is_connect() && !error.is_builder() && Cause::of(error) == Cause::BrokeOff)
    }

    /// Whether the same request may well work later: the server is busy or in trouble, or the
    /// connection failed. Not when the server has said no, or can't be trusted.
    pub(crate) fn may_pass(&self) -> bool {
        match self {
            Trouble::Refused { status, .. } => status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429),
            Trouble::Broken { error, .. } => !(error.is_builder() || matches!(Cause::of(error), Cause::Certificate(_) | Cause::ProxySignIn | Cause::OldServer)),
            Trouble::NoParts | Trouble::Astray(_) => false,
            Trouble::Silent { .. } | Trouble::Quiet(_) => true,
        }
    }

    /// How long the server asked to be left alone.
    pub(crate) fn after(&self) -> Option<Duration> {
        match self {
            Trouble::Refused { after, .. } => *after,
            _ => None,
        }
    }

    /// What happened, and what the user can do about it. `begun`: part of the file is here
    /// already.
    pub(crate) fn explain(&self, begun: bool, proxy: &Proxy) -> (String, &'static str) {
        const FRESH: &str = "get a fresh link with Refresh download address; what is here so far is kept";
        const LATER: &str = "try again later";
        const SILENT: &str = "check that the computer is online; the site may be down, or a VPN, proxy or security program is in the way";
        match self {
            Trouble::Refused { status, challenge, password, .. } => {
                let code = status.as_u16();
                let (what, todo) = match code {
                    _ if *challenge => ("the site gives this file to a browser only", "download it there"),
                    401 if *password => ("the site wants a user name and password", "save the right ones for it in Options › Network or with reidm sign-in, and resume the download"),
                    401 | 403 | 410 if begun => ("the link has expired", FRESH),
                    404 if begun => ("the file is not at this address any more", FRESH),
                    401 => ("the site wants you signed in", "sign in there with the browser, and click the download link again"),
                    403 => ("the site refuses this link", "it may have expired, or need you signed in: click it again on its page in the browser"),
                    404 | 410 => ("the file is not there any more", "look for a new link on the page it came from"),
                    407 => ("the proxy wants a user name and password", "see Options › Network"),
                    429 | 503 => ("the server is busy", "try again later, or with fewer connections"),
                    451 => ("the site may not give this file to your country", "ask the site"),
                    408 | 425 | 500.. => ("the site is having trouble", LATER),
                    _ => ("the server refused the request", "check the address"),
                };
                (format!("{what} (HTTP {code})"), todo)
            }
            Trouble::NoParts => ("the server now sends this file only whole".into(), "this download can't go on from where it is; try again later, or restart it to begin again"),
            Trouble::Astray(_) => ("the link leads in circles".into(), "look for a new link on the page it came from"),
            Trouble::Broken { host, error, via } => {
                let own = (proxy.mode == ProxyMode::Manual && !proxy.passes_by(host)).then(|| format!("{}:{}", proxy.host, proxy.port));
                match (Cause::of(error), own) {
                    (Cause::Certificate(why), _) => (
                        format!("the certificate of {host} {why}"),
                        "the connection would not be safe, so reIDM asked for nothing. If a security program or your company checks your connections, its certificate has to be among the system's. For a server you know, Properties shows this one and lets you allow it",
                    ),
                    (Cause::OldServer, _) => (format!("{host} encrypts in no way that reIDM knows"), "it is probably an old server, or one that wants something special: download the file with the browser"),
                    (Cause::Blocked, _) => (
                        "this computer does not let reIDM connect".into(),
                        if cfg!(windows) { "allow reidm.exe in the firewall or security program" } else { "allow reidm in the firewall or security program" },
                    ),
                    (Cause::ProxySignIn, _) => ("the proxy wants a user name and password".into(), "see Options › Network"),
                    (Cause::ProxyFailed, _) => (format!("the proxy could not reach {host}"), "check the address, or see Options › Network"),
                    (Cause::NotFound | Cause::Offline | Cause::Refused | Cause::Silent, Some(p)) if error.is_connect() => (format!("the proxy {p} does not answer"), "start it, or see Options › Network"),
                    // Set there by another program, perhaps one that is long gone; the browser may not follow it.
                    (Cause::NotFound | Cause::Offline | Cause::Refused | Cause::Silent, _) if error.is_connect() && proxy.mode == ProxyMode::System && via.is_some() => {
                        let (var, at) = via.clone().unwrap_or_default();
                        (format!("the proxy {at} of the {var} environment variable does not answer"), "start it, remove the variable, or choose No proxy in Options › Network")
                    }
                    (Cause::NotFound, _) => (format!("{host} could not be found"), "check the address, and that the computer is online"),
                    (Cause::Offline, _) => (format!("there is no way to {host}"), "check that the computer is online"),
                    (Cause::Refused, _) => (format!("{host} does not take the connection"), "the site may be down, or a VPN, proxy or security program is in the way"),
                    (Cause::Silent, _) => (format!("{host} does not answer"), SILENT),
                    (Cause::BrokeOff, _) => (format!("the connection to {host} broke off"), "resume the download to try again"),
                }
            }
            Trouble::Silent { host, .. } => (format!("{host} does not answer"), SILENT),
            Trouble::Quiet(what) => (what.clone(), "resume the download to try again"),
        }
    }
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Refused { status, .. } => write!(f, "HTTP {status}"),
            Trouble::NoParts => f.write_str("the server doesn't serve this part of the file"),
            Trouble::Astray(what) => f.write_str(what),
            Trouble::Broken { host, .. } => write!(f, "no answer from {host}"),
            Trouble::Silent { host, within } => write!(f, "{host} did not answer within {}s", within.as_secs()),
            Trouble::Quiet(what) => f.write_str(what),
        }
    }
}

impl Error for Trouble {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Trouble::Broken { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// `e` in words for the user: what happened, then what to do. An error with something to add of
/// its own (a debrid service that can't be reached, say) is left as it is.
pub(crate) fn explain(e: &anyhow::Error, begun: bool, proxy: &Proxy) -> String {
    match (**e).downcast_ref::<Trouble>() {
        Some(t) => {
            let (what, todo) = t.explain(begun, proxy);
            format!("{what}: {todo}")
        }
        None => format!("{e:#}"),
    }
}

/// Only what happened, for a download that is tried again without the user.
pub(crate) fn what(e: &anyhow::Error, proxy: &Proxy) -> String {
    match (**e).downcast_ref::<Trouble>() {
        Some(t) => t.explain(false, proxy).0,
        None => format!("{e:#}"),
    }
}

pub(crate) fn may_pass(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Trouble>().is_some_and(Trouble::may_pass)
}

/// A refusal with a code of the server's own (HTTP 468): what it means nobody knows, and to a download
/// that it was serving a moment before it says less than a proper no.
pub(crate) fn unheard_of(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<Trouble>(), Some(Trouble::Refused { status, challenge: false, .. }) if status.is_client_error() && status.canonical_reason().is_none())
}

/// `403 Forbidden` or `401`: a no, unless others are being served at that moment.
pub(crate) fn is_forbidden(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<Trouble>(), Some(Trouble::Refused { status, .. }) if matches!(status.as_u16(), 401 | 403))
}

/// What the server says of an address that was good for a while only.
pub(crate) fn is_gone(e: &anyhow::Error) -> bool {
    is_forbidden(e) || matches!(e.downcast_ref::<Trouble>(), Some(Trouble::Refused { status, .. }) if matches!(status.as_u16(), 404 | 410))
}

pub(crate) fn is_busy(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Trouble>().is_some_and(Trouble::busy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: u16, challenge: bool) -> Trouble {
        Trouble::Refused { status: StatusCode::from_u16(code).unwrap(), after: None, challenge, password: false }
    }

    #[test]
    fn a_refusal_says_what_to_do_next() {
        let say = |t: Trouble, begun| explain(&t.into(), begun, &Proxy::default());
        for code in [401, 403, 404, 410] {
            let begun = say(refused(code, false), true);
            assert!(begun.contains("Refresh download address") && begun.contains("is kept") && begun.contains(&code.to_string()), "{begun}");
            assert!(!say(refused(code, false), false).contains("Refresh download address"), "there is nothing to carry on with yet");
        }
        assert!(say(refused(401, false), false).contains("signed in"));
        assert!(say(refused(404, false), false).contains("not there any more"));
        assert!(say(refused(403, true), false).contains("browser only"));
        assert!(say(refused(407, false), false).contains("Options › Network"));
        assert!(say(refused(503, false), true).contains("busy"));
        assert!(say(refused(502, false), true).contains("having trouble"));
        assert!(say(refused(468, false), false).contains("HTTP 468"));
    }

    #[test]
    fn only_what_may_pass_is_tried_again() {
        for code in [408, 425, 429, 500, 502, 503, 504, 522] {
            assert!(refused(code, false).may_pass(), "{code}");
        }
        for code in [400, 401, 403, 404, 407, 410, 416, 451, 468] {
            assert!(!refused(code, false).may_pass(), "{code}");
        }
        assert!(!may_pass(&anyhow::Error::from(crate::ChangedOnServer::new("x"))));
        assert!(!may_pass(&std::io::Error::from(std::io::ErrorKind::StorageFull).into()));
    }

    /// What asking `url` through `proxy` comes to.
    async fn ask(url: &str, proxy: &Proxy) -> Trouble {
        // Windows tries a refused connection again for two seconds before it says so.
        let c = proxy.configure(reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(10))).unwrap().build().unwrap();
        Trouble::broken(url, c.get(url).send().await.unwrap_err())
    }

    #[tokio::test]
    async fn no_answer_is_explained_by_its_cause_and_without_the_address() {
        // A port nobody listens on.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let direct = Proxy { mode: ProxyMode::None, ..Default::default() };
        let t = ask(&format!("http://127.0.0.1:{closed}/f.zip?key=SECRET"), &direct).await;
        assert!(t.may_pass());
        let (what, todo) = t.explain(false, &direct);
        assert!(what.contains("127.0.0.1 does not take the connection") && todo.contains("may be down"), "{what}: {todo}");
        for text in [format!("{:#}", anyhow::Error::from(t)), what, todo.to_string()] {
            assert!(!text.contains("SECRET"), "{text}");
        }

        let t = ask("http://no-such-host.invalid/f.zip?key=SECRET", &direct).await;
        assert!(t.may_pass(), "it may be this computer that is offline");
        assert!(t.explain(false, &direct).0.contains("no-such-host.invalid could not be found"), "{:?}", t.explain(false, &direct));

        let proxy = Proxy { mode: ProxyMode::Manual, host: "127.0.0.1".into(), port: closed, bypass: vec!["*.lan".into()], ..Default::default() };
        let t = ask("http://example.com/f.zip", &proxy).await;
        let (what, todo) = t.explain(false, &proxy);
        assert!(what.contains(&format!("the proxy 127.0.0.1:{closed} does not answer")) && todo.contains("Options › Network"), "{what}: {todo}");
        let nets = Proxy { bypass: vec!["10.0.0.0/8".into(), "fd00::/7".into(), "192.168.1.7".into(), "x/99".into()], ..proxy.clone() };
        assert!(["10.255.0.1", "[fd12::1]", "192.168.1.7"].iter().all(|h| nets.passes_by(h)) && !["11.0.0.1", "192.168.1.70", "2606::1"].iter().any(|h| nets.passes_by(h)));
        assert!(proxy.passes_by("nas.lan") && proxy.passes_by("lan") && !proxy.passes_by("wlan"));
    }

    #[tokio::test]
    async fn a_dead_proxy_of_the_environment_is_named() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let through = Proxy { mode: ProxyMode::Manual, host: "127.0.0.1".into(), port: closed.port(), ..Default::default() };
        let Trouble::Broken { host, error, .. } = ask("https://example.com/f.zip", &through).await else { panic!() };
        let t = Trouble::Broken { host, error, via: Some(("ALL_PROXY".into(), closed.to_string())) };
        let (what, todo) = t.explain(false, &Proxy::default());
        assert!(what.contains(&format!("the proxy {closed} of the ALL_PROXY environment variable")) && todo.contains("No proxy"), "{what}: {todo}");
        assert!(!t.explain(false, &Proxy { mode: ProxyMode::None, ..Default::default() }).0.contains("ALL_PROXY"));
        assert!(unheard_of(&refused(468, false).into()) && !unheard_of(&refused(404, false).into()) && !unheard_of(&refused(520, false).into()));
    }

    #[test]
    fn the_servers_wish_to_be_left_alone_is_read_both_ways() {
        let h = |v: &str| header::HeaderMap::from_iter([(header::RETRY_AFTER, v.parse().unwrap())]);
        assert_eq!(retry_after(&h("120")), Some(Duration::from_secs(120)));
        let at = (chrono::Utc::now() + chrono::Duration::seconds(90)).format("%a, %d %b %Y %H:%M:%S GMT").to_string();
        assert!(retry_after(&h(&at)).is_some_and(|d| (80..=90).contains(&d.as_secs())), "{at}");
        assert_eq!(retry_after(&h("Wed, 21 Oct 2015 07:28:00 GMT")), None, "the past");
        assert_eq!(retry_after(&h("soon")), None);
    }
}
