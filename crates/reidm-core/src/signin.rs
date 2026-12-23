//! User names and passwords saved for sites that ask for them (HTTP Basic, FTP). A password goes
//! to the site it was given for and nowhere else: site means scheme, name and port together, so
//! one given for `https://` never travels over `http://`.

use crate::Request;
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use url::Url;

/// Kept in the settings file like the proxy's password, and never sent back over the API.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    /// `https://nas.example.com`, `ftp://files.example.com:2121`: see [`site`].
    pub site: String,
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SignIn({} at {})", self.user, self.site)
    }
}

/// The site `u` is on, written one way; `None` for an address nobody signs in to like this.
fn site_of(u: &Url) -> Option<String> {
    let usual = match u.scheme() {
        "http" => 80,
        "https" => 443,
        "ftp" | "ftps" => 21,
        _ => return None,
    };
    let host = u.host_str().filter(|h| !h.is_empty())?.to_ascii_lowercase();
    let port = u.port().filter(|p| *p != usual).map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{}://{host}{port}", u.scheme()))
}

/// What the user wrote as the site: an address on it will do, and a name alone means `https://`.
pub fn site(text: &str) -> Result<String> {
    let t = text.trim();
    let u = Url::parse(&if t.contains("://") { t.to_string() } else { format!("https://{t}") }).with_context(|| format!("{t:?} is not a site: write it like https://nas.example.com"))?;
    site_of(&u).with_context(|| format!("{t:?} is not a site that is signed in to with a user name and password (http, https, ftp, ftps)"))
}

pub(crate) fn validate(list: &mut [SignIn]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for s in list {
        s.site = site(&s.site)?;
        s.user = s.user.trim().to_string();
        if s.user.is_empty() || s.password.is_empty() {
            bail!("{} needs a user name and a password", s.site);
        }
        // Each is a line of its own to an FTP server, and HTTP ends the name at the first colon.
        if s.user.contains(':') || s.user.chars().chain(s.password.chars()).any(char::is_control) {
            bail!("a user name can't hold a colon, nor it or the password a line break");
        }
        if !seen.insert(s.site.clone()) {
            bail!("{} is there twice: one user name and password for each site", s.site);
        }
    }
    Ok(())
}

/// The sign-in saved for `url`: for its very site, and not when the address has a password of its
/// own, or names another user.
pub(crate) fn find<'a>(list: &'a [SignIn], url: &str) -> Option<&'a SignIn> {
    let u = Url::parse(url.trim()).ok()?;
    let site = site_of(&u)?;
    let named = percent_encoding::percent_decode_str(u.username()).decode_utf8_lossy();
    list.iter().find(|s| s.site == site && u.password().is_none() && (named.is_empty() || named == s.user.as_str()))
}

/// The `Authorization` header for `req`, when one is saved for its site and it has none.
pub(crate) fn header(list: &[SignIn], req: &Request) -> Option<reqwest::header::HeaderValue> {
    let s = find(list, &req.url).filter(|_| req.authorization.is_none())?;
    let mut v = reqwest::header::HeaderValue::from_str(&format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", s.user, s.password)))).ok()?;
    v.set_sensitive(true);
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_for_one_site_only() {
        let mut list = vec![SignIn { site: "NAS.example.com".into(), user: "me".into(), password: "secret".into() }, SignIn { site: "ftp://files.example.com:21/pub".into(), user: "anna".into(), password: "x".into() }];
        validate(&mut list).unwrap();
        assert_eq!((list[0].site.as_str(), list[1].site.as_str()), ("https://nas.example.com", "ftp://files.example.com"));
        let user = |url: &str| find(&list, url).map(|s| s.user.as_str());
        for url in ["https://nas.example.com/a.zip", "https://NAS.example.com:443/b", "https://me@nas.example.com/c"] {
            assert_eq!(user(url), Some("me"), "{url}");
        }
        assert_eq!(user("ftp://files.example.com/pub/a.iso"), Some("anna"));
        for url in [
            "http://nas.example.com/a.zip",
            "http://nas.example.com:443/a.zip",
            "https://nas.example.com:8443/a.zip",
            "https://example.com/a.zip",
            "https://nas.example.com.evil.org/a.zip",
            "https://evil.org/https://nas.example.com",
            "https://nas.example.com@evil.org/a.zip",
            "https://other@nas.example.com/a.zip",
            "https://me:own@nas.example.com/a.zip",
            "ftps://files.example.com/a.iso",
        ] {
            assert_eq!(user(url), None, "{url}");
        }
        assert!(!format!("{list:?}").contains("secret"), "not in a log either");
    }

    #[test]
    fn what_cannot_work_is_refused() {
        let s = |site: &str, user: &str, password: &str| SignIn { site: site.into(), user: user.into(), password: password.into() };
        for bad in [s("gopher://a.org", "a", "b"), s("", "a", "b"), s("a.org", "", "b"), s("a.org", "a", ""), s("a.org", "a:b", "c"), s("ftp://a.org", "a", "b\r\nDELE x")] {
            assert!(validate(&mut [bad.clone()]).is_err(), "{bad:?}");
        }
        assert!(validate(&mut [s("a.org", "a", "b"), s("https://a.org:443/", "c", "d")]).is_err(), "the same site twice");
    }
}
