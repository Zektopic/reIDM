//! Asking a server for a file, and following it where it sends the request on.
//!
//! reqwest follows redirects by itself, but with fixed headers: it puts the address before in
//! place of the page's `Referer`, which sites that check it refuse; it hears no `Set-Cookie` on
//! the way, so a site that sets one and sends the request back to the same address is asked in
//! circles; and it can't give a cookie of a whole domain to another machine of that domain. So
//! each step is taken here, with the headers a browser would send there:
//!
//! - the request's own cookies and its password go to the very host and port they are for;
//! - cookies known to be a domain's, and those set on the way, go where their domain, path and
//!   `Secure` say, and nowhere else;
//! - headers given by hand go no further than the password does;
//! - of the page's address, another site is told only the origin, and an unsafe one nothing.

use crate::{Request, Trouble};
use base64::Engine;
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{redirect, Client, Response};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use url::Url;

/// How many times a server may send a request on.
const STEPS: usize = 10;

/// A cookie that is for a whole domain and not one host only, as the browser has it.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SiteCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
}

impl std::fmt::Debug for SiteCookie {
    /// Without its value, which signs somebody in.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} for {}", self.name, self.domain)
    }
}

tokio::task_local! {
    /// Set around a request whose redirects are followed here: see [`policy`].
    static BY_HAND: ();
}

/// `https` to `http`, both on one port: nothing legitimate is, and it would read the password.
fn opened(from: &Url, to: &Url) -> bool {
    from.scheme() == "https" && to.scheme() == "http" && from.port_or_known_default() == to.port_or_known_default()
}

const OPENED: &str = "sent on from https to http on the same port";

/// The client's own policy, for everything that isn't asked for through [`Asker`]. The client
/// takes cookies and sign-ins off a request that is sent on to another host or port, which for
/// `http` in place of `https` is another port.
pub(crate) fn policy() -> redirect::Policy {
    let some = redirect::Policy::limited(STEPS);
    redirect::Policy::custom(move |a| {
        if BY_HAND.try_with(|_| ()).is_ok() {
            return a.stop();
        }
        let open = a.previous().last().is_some_and(|p| opened(p, a.url()));
        if open { a.error(OPENED) } else { some.redirect(a) }
    })
}

/// What one download asks with, over all its connections: cookies set by one answer are there
/// for the next request.
pub(crate) struct Asker {
    pub(crate) url: String,
    headers: HeaderMap,
    /// Those of the headers that were given by hand: for the address's own host.
    by_hand: Vec<header::HeaderName>,
    jar: Jar,
    /// Whether reIDM's name was left to it, and whether it says its own now.
    free_name: bool,
    own_name: AtomicBool,
    /// Asked over IPv4 from now on, after a refusal over IPv6; and whether that was tried.
    over_v4: AtomicBool,
    tried_v4: AtomicBool,
}

/// What reIDM calls itself to a server that doesn't believe it to be a browser.
pub(crate) const OWN_NAME: &str = concat!("reIDM/", env!("CARGO_PKG_VERSION"));

fn same_place(a: &Url, b: &Url) -> bool {
    a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default()
}

impl Asker {
    /// For `req`, with the `headers` it is asked with.
    pub(crate) fn new(req: &Request, mut headers: HeaderMap) -> Self {
        let jar = Jar::default();
        if let Ok(u) = Url::parse(req.url.trim()) {
            // A password in the address itself. The client would send it with the first request
            // only, since the address of an answer no longer has it.
            if !headers.contains_key(header::AUTHORIZATION) && (!u.username().is_empty() || u.password().is_some()) {
                let plain = |s: &str| percent_encoding::percent_decode_str(s).collect::<Vec<u8>>();
                let both = [plain(u.username()), plain(u.password().unwrap_or_default())].join(&b':');
                if let Ok(mut v) = HeaderValue::from_str(&format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(both))) {
                    v.set_sensitive(true);
                    headers.insert(header::AUTHORIZATION, v);
                }
            }
            let plain = |s: &str| !s.contains([';', '\r', '\n', '\0']);
            for c in req.site_cookies.iter().filter(|c| plain(&c.name) && plain(&c.value) && plain(&c.domain) && plain(&c.path)) {
                let path = if c.path.starts_with('/') { &c.path } else { "/" };
                // The jar takes none that isn't for a domain this address is in.
                jar.add_cookie_str(&format!("{}={}; Domain={}; Path={path}{}", c.name, c.value, c.domain, if c.secure { "; Secure" } else { "" }), &u);
            }
        }
        let by_hand = req.headers.iter().filter_map(|h| header::HeaderName::from_bytes(h.name.as_bytes()).ok()).collect();
        Asker { url: req.url.trim().to_string(), headers, by_hand, jar, free_name: false, own_name: AtomicBool::new(false), over_v4: AtomicBool::new(false), tried_v4: AtomicBool::new(false) }
    }

    /// Nobody chose what reIDM calls itself for `req`: it may try another name.
    pub(crate) fn with_free_name(mut self, free: bool, req: &Request) -> Self {
        let own = self.headers.get(header::USER_AGENT).is_some_and(|a| a == OWN_NAME);
        self.free_name = free && !own && (req.agent_of_browser || !self.headers.contains_key(header::USER_AGENT));
        self
    }

    pub(crate) fn may_change_name(&self) -> bool {
        self.free_name && !self.own_name.load(Ordering::Relaxed)
    }

    pub(crate) fn use_own_name(&self, yes: bool) {
        self.own_name.store(yes, Ordering::Relaxed);
    }

    pub(crate) fn over_v4(&self) -> bool {
        self.over_v4.load(Ordering::Relaxed)
    }

    pub(crate) fn stay_over_v4(&self) {
        self.over_v4.store(true, Ordering::Relaxed);
    }

    /// Whether IPv4 is still to be tried; once for all of a download's connections.
    pub(crate) fn may_try_v4(&self) -> bool {
        !self.tried_v4.swap(true, Ordering::Relaxed)
    }

    /// The `Cookie` header for `to`, when `first` was asked first.
    fn cookies(&self, first: &Url, to: &Url) -> Option<HeaderValue> {
        // From `http` to `https` on the usual ports is the same host, only safer.
        let safer = first.host_str() == to.host_str() && (first.scheme(), to.scheme()) == ("http", "https") && first.port().is_none() && to.port().is_none();
        let own = self.headers.get(header::COOKIE).filter(|_| same_place(first, to) || safer);
        let Some(more) = self.jar.cookies(to) else { return own.cloned() };
        let Some(own) = own else { return Some(more) };
        // One set on the way is newer than the one of that name that came with the request.
        let name = |c: &[u8]| c.split(|b| *b == b'=').next().unwrap_or_default().trim_ascii().to_vec();
        let newer: Vec<Vec<u8>> = more.as_bytes().split(|b| *b == b';').map(name).collect();
        let mut all: Vec<&[u8]> = own.as_bytes().split(|b| *b == b';').map(<[u8]>::trim_ascii).filter(|c| !c.is_empty() && !newer.contains(&name(c))).collect();
        all.push(more.as_bytes());
        HeaderValue::from_bytes(&all.join(&b"; "[..])).ok()
    }

    /// The headers for `to`, asked `steps` redirects after `first`. `home`: it never left the
    /// host and port of the first address.
    fn headers_for(&self, first: &Url, to: &Url, steps: usize, home: bool) -> HeaderMap {
        let mut h = self.headers.clone();
        h.remove(header::COOKIE);
        if self.own_name.load(Ordering::Relaxed) {
            h.insert(header::USER_AGENT, HeaderValue::from_static(OWN_NAME));
        }
        if let Some(c) = self.cookies(first, to) {
            h.insert(header::COOKIE, c);
        }
        if steps > 0 {
            if !home {
                h.remove(header::AUTHORIZATION);
                self.by_hand.iter().for_each(|k| _ = h.remove(k));
            }
            let page = h.get(header::REFERER).and_then(|r| r.to_str().ok()).and_then(|r| Url::parse(r).ok());
            if let Some(page) = page.filter(|p| p.origin() != to.origin()) {
                h.remove(header::REFERER);
                let origin = page.origin();
                if origin.is_tuple() && !(page.scheme() == "https" && to.scheme() == "http") {
                    if let Ok(v) = HeaderValue::from_str(&format!("{}/", origin.ascii_serialization())) {
                        h.insert(header::REFERER, v);
                    }
                }
            }
        }
        h
    }

    /// Ask for the file with `extra` headers, and follow to the head of the last answer.
    pub(crate) async fn send(&self, http: &Client, extra: &[(header::HeaderName, String)]) -> Result<Response, Trouble> {
        let mut now = self.url.clone();
        let first = Url::parse(&now).ok();
        let (mut steps, mut home) = (0, true);
        loop {
            let mut rq = http.get(&now);
            rq = match first.as_ref().zip(Url::parse(&now).ok()) {
                Some((first, to)) => rq.headers(self.headers_for(first, &to, steps, home)),
                // The client says what is wrong with it.
                None => rq,
            };
            for (k, v) in extra {
                rq = rq.header(k, v);
            }
            let r = BY_HAND.scope((), rq.send()).await.map_err(|e| Trouble::broken(&now, e))?;
            if !matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(r);
            }
            let Some(next) = r.headers().get(header::LOCATION).and_then(|l| r.url().join(&crate::text_of(l.as_bytes())).ok()) else { return Ok(r) };
            let mut set = r.headers().get_all(header::SET_COOKIE).iter().peekable();
            if set.peek().is_some() {
                self.jar.set_cookies(&mut set, r.url());
            }
            if opened(r.url(), &next) {
                return Err(Trouble::Astray(OPENED));
            }
            steps += 1;
            if steps > STEPS {
                return Err(Trouble::Astray("too many redirects"));
            }
            home &= same_place(r.url(), &next);
            now = next.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn asker(cookie: &str, site: &[(&str, &str, &str, bool)]) -> Asker {
        let site_cookies = site.iter().map(|(n, d, p, secure)| SiteCookie { name: (*n).into(), value: "1".into(), domain: (*d).into(), path: (*p).into(), secure: *secure }).collect();
        let req = Request { url: "https://archive.example/dl/a".into(), site_cookies, ..Default::default() };
        let mut h = HeaderMap::new();
        if !cookie.is_empty() {
            h.insert(header::COOKIE, HeaderValue::from_str(cookie).unwrap());
        }
        h.insert(header::REFERER, HeaderValue::from_static("https://archive.example/details?key=secret"));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic x"));
        Asker::new(&req, h)
    }

    #[test]
    fn a_cookie_goes_where_it_is_for_and_nowhere_else() {
        let a = asker("host=1; site=1", &[("site", ".archive.example", "/", true), ("deep", "archive.example", "/private", false), ("evil", "other.example", "/", false)]);
        let first = u("https://archive.example/dl/a");
        let sent = |to: &str| a.cookies(&first, &u(to)).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        assert_eq!(sent("https://archive.example/dl/a"), "host=1; site=1");
        assert_eq!(sent("https://ia800.us.archive.example/a"), "site=1", "the domain's, not the host's");
        assert!(sent("https://cdn.archive.example/private/x").contains("deep=1"));
        for to in ["http://ia800.us.archive.example/a", "https://other.example/a", "https://archive.example.evil.org/", "https://notarchive.example/a", "https://example/"] {
            assert_eq!(sent(to), "", "{to}");
        }
        assert_eq!(sent("https://archive.example:8443/a"), "site=1", "another port is another server for what came as a header");
        // Set on the way: newer than what came along, and only for whoever set it.
        a.jar.add_cookie_str("host=2; Path=/", &first);
        assert_eq!(sent("https://archive.example/x").matches("host=").count(), 1);
        assert!(sent("https://archive.example/x").contains("host=2"));
        assert!(!sent("https://cdn.archive.example/x").contains("host"));
    }

    #[test]
    fn the_page_stays_the_referrer_and_another_site_learns_only_its_origin() {
        let a = asker("", &[]);
        let first = u("https://archive.example/dl/a");
        let sent = |to: &str, home| {
            let h = a.headers_for(&first, &u(to), 1, home);
            (h.get(header::REFERER).map(|v| v.to_str().unwrap().to_string()), h.contains_key(header::AUTHORIZATION))
        };
        assert_eq!(sent("https://archive.example/b", true), (Some("https://archive.example/details?key=secret".into()), true));
        assert_eq!(sent("https://cdn.example/b", false), (Some("https://archive.example/".into()), false));
        assert_eq!(sent("http://cdn.example/b", false), (None, false));
        let h = a.headers_for(&first, &first, 0, true);
        assert_eq!(h[header::REFERER], "https://archive.example/details?key=secret", "the first address gets what the request says");
    }
}
