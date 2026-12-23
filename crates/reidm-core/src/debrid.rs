//! Debrid accounts: a file host's link (1fichier, Rapidgator, Uploaded and hundreds more)
//! downloaded at full speed through the user's own account with Real-Debrid, AllDebrid,
//! Premiumize, TorBox or Debrid-Link.
//!
//! The list keeps the file host's link. Each time such a download starts or resumes, the account
//! turns it into a direct link on the service's servers (`unrestrict`), and that run fetches the
//! direct link — over many connections, like any other file. Direct links expire within hours;
//! asking again at every start means a download resumed tomorrow still works.
//!
//! Which links go through an account: those whose host the service lists as supported (asked
//! once every six hours), for the first enabled account that supports it. Written from each
//! service's public API documentation.

use crate::trouble::Trouble;
use anyhow::{anyhow, bail, Context, Result};
use reqwest::header;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a service's list of hosts is trusted before it is asked again.
const HOSTS_FOR: Duration = Duration::from_secs(6 * 3600);
/// How long one call to a service may take.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
/// How long a service may take to fetch a file to its own servers first (AllDebrid's delayed
/// links, TorBox's web downloads).
const READY_WITHIN: Duration = Duration::from_secs(300);
const AGENT: &str = "reIDM";
/// The most read of one answer; a list of supported hosts is kilobytes.
const MAX_ANSWER: usize = 8 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Service {
    #[serde(rename = "real-debrid")]
    RealDebrid,
    #[serde(rename = "alldebrid")]
    AllDebrid,
    #[serde(rename = "premiumize")]
    Premiumize,
    #[serde(rename = "torbox")]
    TorBox,
    #[serde(rename = "debrid-link")]
    DebridLink,
}

impl Service {
    pub const ALL: [Service; 5] = [Service::RealDebrid, Service::AllDebrid, Service::Premiumize, Service::TorBox, Service::DebridLink];

    pub fn name(self) -> &'static str {
        match self {
            Service::RealDebrid => "Real-Debrid",
            Service::AllDebrid => "AllDebrid",
            Service::Premiumize => "Premiumize",
            Service::TorBox => "TorBox",
            Service::DebridLink => "Debrid-Link",
        }
    }

    /// `real-debrid`, `RealDebrid`, `alldebrid`… → the service.
    pub fn from_name(s: &str) -> Option<Service> {
        let k: String = s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        Service::ALL.into_iter().find(|v| v.name().chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase() == k)
    }

    /// Where its API is.
    pub fn api(self) -> &'static str {
        match self {
            Service::RealDebrid => "https://api.real-debrid.com/rest/1.0",
            Service::AllDebrid => "https://api.alldebrid.com/v4",
            Service::Premiumize => "https://www.premiumize.me/api",
            Service::TorBox => "https://api.torbox.app/v1/api",
            Service::DebridLink => "https://debrid-link.com/api/v2",
        }
    }

    /// Where the user finds the token to paste.
    pub fn token_page(self) -> &'static str {
        match self {
            Service::RealDebrid => "https://real-debrid.com/apitoken",
            Service::AllDebrid => "https://alldebrid.com/apikeys/",
            Service::Premiumize => "https://www.premiumize.me/account",
            Service::TorBox => "https://torbox.app/settings",
            Service::DebridLink => "https://debrid-link.com/webapp/apikey",
        }
    }
}

/// An account, as the settings keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub service: Service,
    /// The API token (or key) from the service's site.
    pub token: String,
    #[serde(default = "crate::yes")]
    pub enabled: bool,
    /// Another address for the service's API, when its usual one is blocked where the user is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

impl Account {
    fn base(&self) -> String {
        self.endpoint.as_deref().filter(|e| !e.trim().is_empty()).unwrap_or(self.service.api()).trim_end_matches('/').to_string()
    }
}

/// Refuse accounts that could never work.
pub fn validate(accounts: &[Account]) -> Result<()> {
    let mut seen = HashSet::new();
    for a in accounts {
        if !seen.insert(a.service) {
            bail!("only one {} account", a.service.name());
        }
        let t = a.token.trim();
        if t.is_empty() || t.len() > 512 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
            bail!("the {} token doesn't look right: paste the token from {}", a.service.name(), a.service.token_page());
        }
        if let Some(e) = a.endpoint.as_deref().filter(|e| !e.trim().is_empty()) {
            match url::Url::parse(e.trim()) {
                Ok(u) if matches!(u.scheme(), "http" | "https") => {}
                _ => bail!("the {} address must be http(s)", a.service.name()),
            }
        }
    }
    Ok(())
}

/// A file host's link, made direct by an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Direct {
    pub link: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub service: Service,
}

/// What a service says about an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountInfo {
    pub service: Service,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub premium: bool,
    /// When the subscription ends, as the service says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
}

/// The services' host lists, asked once every [`HOSTS_FOR`].
#[derive(Default)]
pub(crate) struct Hosts {
    lists: Mutex<BTreeMap<Service, (Instant, HashSet<String>)>>,
}

/// `www.1fichier.com` → `1fichier.com`; a host matches a listed domain or any of its subdomains.
fn host_matches(host: &str, listed: &HashSet<String>) -> bool {
    let h = host.trim_start_matches("www.").to_ascii_lowercase();
    let mut rest = h.as_str();
    loop {
        if listed.contains(rest) {
            return true;
        }
        match rest.split_once('.') {
            Some((_, r)) if r.contains('.') => rest = r,
            _ => return false,
        }
    }
}

/// Every string anywhere in `v` that looks like a domain: the services list hosts in different
/// shapes (a list, a map of lists, objects with `domains`).
fn domains(v: &serde_json::Value, out: &mut HashSet<String>) {
    match v {
        serde_json::Value::String(s) => {
            let s = s.trim().trim_start_matches("www.").to_ascii_lowercase();
            if s.contains('.') && !s.contains('/') && !s.contains(' ') && s.len() < 100 {
                out.insert(s);
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| domains(x, out)),
        serde_json::Value::Object(o) => o.values().for_each(|x| domains(x, out)),
        _ => {}
    }
}

/// Debrid-Link's errors are bare codes; what its documentation says of them.
fn debrid_link_error(code: &str) -> Option<&'static str> {
    Some(match code {
        "floodDetected" => "too many requests; it answers again in about an hour",
        "unverifiedEmail" => "confirm your e-mail address on its site first",
        "infringingFile" => "the file is not available, for legal reasons",
        "notDebrid" => "it can't make a link for this file now; try again later",
        "hostNotValid" => "it doesn't support this site",
        "fileNotFound" => "the file is no longer at its host",
        "fileNotAvailable" => "the file's host can't give it now; try again later",
        "badFileUrl" => "the link is not one of a file",
        "badFilePassword" => "the file wants a password",
        "notFreeHost" => "this site needs a premium account",
        "freeServerOverload" => "its free servers are busy; try again later",
        "maintenanceHost" => "it is working on its support of this site; try again later",
        "maxLink" | "maxLinkHost" => "today's number of links is used up",
        "maxData" | "maxDataHost" => "today's amount of data is used up",
        "server_error" | "internalError" => "it made a mistake; try again later",
        _ => return None,
    })
}

/// The message a service's error answer carries.
fn service_error(service: Service, v: &serde_json::Value, status: reqwest::StatusCode) -> anyhow::Error {
    if let Some(why) = v["error"].as_str().filter(|_| service == Service::DebridLink).and_then(debrid_link_error) {
        return anyhow!("Debrid-Link: {why}");
    }
    let msg = v["error"]["message"].as_str().or(v["error"].as_str()).or(v["message"].as_str()).or(v["detail"].as_str()).unwrap_or("");
    let code = v["error_code"].as_i64().map(|c| c.to_string()).or(v["error"]["code"].as_str().map(str::to_string));
    match (msg.is_empty(), code) {
        (true, None) => anyhow!("{} answered {status}", service.name()),
        (false, None) => anyhow!("{}: {msg}", service.name()),
        (_, Some(c)) => anyhow!("{}: {} ({c})", service.name(), if msg.is_empty() { status.to_string() } else { msg.to_string() }),
    }
}

/// One call: the answer as JSON, or the service's error.
async fn call(a: &Account, rq: reqwest::RequestBuilder) -> Result<serde_json::Value> {
    let r = tokio::time::timeout(ANSWER_WITHIN, rq.header(header::USER_AGENT, concat!("reIDM/", env!("CARGO_PKG_VERSION"))).send()).await
        .map_err(|_| Trouble::Quiet(format!("{} did not answer", a.service.name())))?
        .map_err(|e| Trouble::Quiet(format!("cannot reach {} ({:#})", a.service.name(), anyhow!(e.without_url()))))?;
    let status = r.status();
    let body = crate::torrent::read_capped(r, MAX_ANSWER, ANSWER_WITHIN, a.service.name()).await.unwrap_or_default();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    let failed = !status.is_success() || v["status"].as_str() == Some("error") || v["success"].as_bool() == Some(false);
    if failed {
        let bad = a.service == Service::DebridLink && matches!(v["error"].as_str(), Some("badToken" | "access_denied" | "expired_token"));
        if bad || status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN && v.is_null() {
            bail!("{} refused the token: paste a new one from {}", a.service.name(), a.service.token_page());
        }
        return Err(service_error(a.service, &v, status));
    }
    Ok(v)
}

fn get(http: &reqwest::Client, a: &Account, path: &str) -> reqwest::RequestBuilder {
    http.get(format!("{}{path}", a.base())).bearer_auth(a.token.trim())
}

fn post(http: &reqwest::Client, a: &Account, path: &str, form: &[(&str, &str)]) -> reqwest::RequestBuilder {
    http.post(format!("{}{path}", a.base())).bearer_auth(a.token.trim()).form(form)
}

/// The hosts `a`'s service supports.
pub(crate) async fn fetch_hosts(http: &reqwest::Client, a: &Account) -> Result<HashSet<String>> {
    let v = match a.service {
        Service::RealDebrid => call(a, get(http, a, "/hosts/domains")).await?,
        Service::AllDebrid => call(a, get(http, a, &format!("/hosts/domains?agent={AGENT}"))).await?["data"]["hosts"].clone(),
        Service::Premiumize => {
            let v = call(a, get(http, a, &format!("/services/list?apikey={}", urlencode(a.token.trim())))).await?;
            v["directdl"].clone()
        }
        Service::TorBox => call(a, get(http, a, "/webdl/hosters")).await?["data"].clone(),
        Service::DebridLink => call(a, get(http, a, "/downloader/hosts?keys=domains")).await?["value"].clone(),
    };
    let mut out = HashSet::new();
    domains(&v, &mut out);
    if out.is_empty() {
        bail!("{} gave no list of supported hosts", a.service.name());
    }
    Ok(out)
}

fn urlencode(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The account's owner, and whether it is premium.
pub async fn account_info(http: &reqwest::Client, a: &Account) -> Result<AccountInfo> {
    let s = |v: &serde_json::Value| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string()));
    Ok(match a.service {
        Service::RealDebrid => {
            let v = call(a, get(http, a, "/user")).await?;
            AccountInfo { service: a.service, user: s(&v["username"]), premium: v["type"].as_str() == Some("premium"), expires: s(&v["expiration"]) }
        }
        Service::AllDebrid => {
            let v = call(a, get(http, a, &format!("/user?agent={AGENT}"))).await?;
            let u = &v["data"]["user"];
            AccountInfo { service: a.service, user: s(&u["username"]), premium: u["isPremium"].as_bool().unwrap_or(false), expires: s(&u["premiumUntil"]) }
        }
        Service::Premiumize => {
            let v = call(a, get(http, a, &format!("/account/info?apikey={}", urlencode(a.token.trim())))).await?;
            let until = v["premium_until"].as_i64().filter(|t| *t > 0);
            AccountInfo { service: a.service, user: s(&v["customer_id"]), premium: until.is_some(), expires: until.map(|t| t.to_string()) }
        }
        Service::TorBox => {
            let v = call(a, get(http, a, "/user/me")).await?;
            let d = &v["data"];
            AccountInfo { service: a.service, user: s(&d["email"]), premium: d["plan"].as_i64().unwrap_or(0) > 0, expires: s(&d["premium_expires_at"]) }
        }
        Service::DebridLink => {
            let v = call(a, get(http, a, "/account/infos")).await?;
            // 0 is free, 1 premium, 2 premium for life, for which no time is left to say.
            let (u, left) = (&v["value"], v["value"]["premiumLeft"].as_u64().unwrap_or(0));
            AccountInfo { service: a.service, user: s(&u["username"]), premium: u["accountType"].as_i64().unwrap_or(0) > 0, expires: (left > 0).then(|| chrono::Local::now() + chrono::Duration::seconds(left.min(1 << 32) as i64)).map(|t| t.format("%Y-%m-%d").to_string()) }
        }
    })
}

/// Turn a file host's link into a direct one through `a`.
pub async fn unrestrict(http: &reqwest::Client, a: &Account, link: &str) -> Result<Direct> {
    let s = |v: &serde_json::Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let n = |v: &serde_json::Value| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()));
    let direct = match a.service {
        Service::RealDebrid => {
            let v = call(a, post(http, a, "/unrestrict/link", &[("link", link)])).await?;
            Direct { link: s(&v["download"]).context("Real-Debrid gave no download link")?, filename: s(&v["filename"]), size: n(&v["filesize"]), service: a.service }
        }
        Service::AllDebrid => {
            let v = call(a, get(http, a, &format!("/link/unlock?agent={AGENT}&link={}", urlencode(link)))).await?;
            let d = &v["data"];
            let mut direct = Direct { link: s(&d["link"]).unwrap_or_default(), filename: s(&d["filename"]), size: n(&d["filesize"]), service: a.service };
            // Some hosts are fetched by AllDebrid first: wait for it, a few seconds at a time.
            if direct.link.is_empty() {
                let id = s(&d["delayed"]).or_else(|| d["delayed"].as_i64().map(|i| i.to_string())).context("AllDebrid gave no download link")?;
                let until = Instant::now() + READY_WITHIN;
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let v = call(a, get(http, a, &format!("/link/delayed?agent={AGENT}&id={id}"))).await?;
                    match v["data"]["status"].as_i64() {
                        Some(2) => {
                            direct.link = s(&v["data"]["link"]).context("AllDebrid gave no download link")?;
                            break;
                        }
                        Some(3) => bail!("AllDebrid could not get the file from its host"),
                        _ if Instant::now() > until => bail!("AllDebrid took longer than {} minutes to get the file", READY_WITHIN.as_secs() / 60),
                        _ => {}
                    }
                }
            }
            direct
        }
        Service::Premiumize => {
            let v = call(a, post(http, a, "/transfer/directdl", &[("src", link), ("apikey", a.token.trim())])).await?;
            // A folder's link lists every file; a file's, one.
            let files = v["content"].as_array().cloned().unwrap_or_default();
            let f = files.iter().max_by_key(|f| n(&f["size"]).unwrap_or(0)).context("Premiumize gave no download link")?;
            Direct { link: s(&f["link"]).context("Premiumize gave no download link")?, filename: s(&f["path"]).map(|p| p.rsplit('/').next().unwrap_or(&p).to_string()), size: n(&f["size"]), service: a.service }
        }
        Service::TorBox => {
            let v = call(a, post(http, a, "/webdl/createwebdownload", &[("link", link)])).await?;
            let id = v["data"]["webdownload_id"].as_i64().map(|i| i.to_string()).or_else(|| s(&v["data"]["webdownload_id"])).context("TorBox gave no download number")?;
            // TorBox fetches the file to its own servers first; ask until it has it.
            let until = Instant::now() + READY_WITHIN;
            loop {
                let r = call(a, get(http, a, &format!("/webdl/requestdl?token={}&web_id={id}&zip_link=false", urlencode(a.token.trim())))).await;
                match r {
                    Ok(v) if s(&v["data"]).is_some() => break Direct { link: s(&v["data"]).unwrap_or_default(), filename: None, size: None, service: a.service },
                    Err(e) if Instant::now() > until => return Err(e.context(format!("TorBox took longer than {} minutes to get the file", READY_WITHIN.as_secs() / 60))),
                    _ if Instant::now() > until => bail!("TorBox took longer than {} minutes to get the file", READY_WITHIN.as_secs() / 60),
                    _ => tokio::time::sleep(Duration::from_secs(5)).await,
                }
            }
        }
        Service::DebridLink => {
            // A folder's link gives a list, a file's one.
            let one = |v: &serde_json::Value| match v.as_array() {
                Some(all) => all.iter().max_by_key(|f| n(&f["size"]).unwrap_or(0)).cloned().unwrap_or_default(),
                None => v.clone(),
            };
            let mut f = one(&call(a, post(http, a, "/downloader/add", &[("url", link)])).await?["value"]);
            // Some files it has to work on first: ask about this one until it is done.
            let until = Instant::now() + READY_WITHIN;
            while f["isProcessing"].as_bool() == Some(true) {
                if Instant::now() > until {
                    bail!("Debrid-Link took longer than {} minutes to get the file ready", READY_WITHIN.as_secs() / 60);
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
                let id = s(&f["id"]).context("Debrid-Link gave no number for the file")?;
                f = one(&call(a, get(http, a, &format!("/downloader/list?ids={}", urlencode(&id)))).await?["value"]);
            }
            // Its size may be an estimate: left to the server to say.
            Direct { link: s(&f["downloadUrl"]).context("Debrid-Link gave no download link")?, filename: s(&f["name"]), size: None, service: a.service }
        }
    };
    match url::Url::parse(&direct.link) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => Ok(direct),
        _ => bail!("{} gave a link that isn't http(s)", a.service.name()),
    }
}

impl Hosts {
    /// The first enabled account among `accounts` whose service supports `url`'s host, or `None`
    /// when none does. An error says which service could not be asked, when no other supports it.
    pub(crate) async fn account_for(&self, http: &reqwest::Client, accounts: &[Account], url: &str) -> std::result::Result<Option<Account>, String> {
        let Some(host) = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)) else { return Ok(None) };
        let mut unasked = None;
        for a in accounts.iter().filter(|a| a.enabled) {
            let fresh = self.lists.lock().unwrap().get(&a.service).filter(|(at, _)| at.elapsed() < HOSTS_FOR).map(|(_, h)| host_matches(&host, h));
            let supported = match fresh {
                Some(s) => s,
                None => match fetch_hosts(http, a).await {
                    Ok(h) => {
                        let s = host_matches(&host, &h);
                        self.lists.lock().unwrap().insert(a.service, (Instant::now(), h));
                        s
                    }
                    Err(e) => {
                        tracing::warn!("{}: {e:#}", a.service.name());
                        // The hosts change rarely: an old list is a far better guess than none.
                        match self.lists.lock().unwrap().get(&a.service) {
                            Some((_, old)) => host_matches(&host, old),
                            None => {
                                unasked.get_or_insert(format!("{e:#}"));
                                false
                            }
                        }
                    }
                },
            };
            if supported {
                return Ok(Some(a.clone()));
            }
        }
        unasked.map_or(Ok(None), Err)
    }

    /// Forget the lists, after the accounts changed.
    pub(crate) fn clear(&self) {
        self.lists.lock().unwrap().clear();
    }
}

impl crate::Manager {
    /// What `service`'s account says about itself: whether the token works, and until when.
    pub async fn debrid_check(&self, service: Service) -> Result<AccountInfo> {
        let a = self.settings().debrid.into_iter().find(|a| a.service == service).with_context(|| format!("there is no {} account", service.name()))?;
        account_info(&self.http(), &a).await
    }

    /// `url` made direct by the account that supports its host, or `None` when none does.
    pub async fn debrid_unrestrict(&self, url: &str) -> Result<Option<Direct>> {
        let accounts = self.settings().debrid;
        let http = self.http();
        match self.0.debrid_hosts.account_for(&http, &accounts, url).await {
            Ok(Some(a)) => unrestrict(&http, &a, url).await.map(Some),
            Ok(None) => Ok(None),
            Err(why) => bail!("it is not known whether your account supports that link's site: {why}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_old_list_of_hosts_is_used_when_the_service_cannot_be_reached() {
        let http = reqwest::Client::new();
        // Nothing listens there.
        let a = Account { service: Service::RealDebrid, token: "t".into(), enabled: true, endpoint: Some("http://127.0.0.1:9".into()) };
        let hosts = Hosts::default();
        assert!(hosts.account_for(&http, std::slice::from_ref(&a), "https://1fichier.com/x").await.unwrap_err().contains("Real-Debrid"), "unknown, not unsupported");
        // Without a moment that far back (a computer just started), there is nothing to try.
        let Some(old) = Instant::now().checked_sub(HOSTS_FOR + Duration::from_secs(1)) else { return };
        hosts.lists.lock().unwrap().insert(a.service, (old, HashSet::from(["1fichier.com".to_string()])));
        assert_eq!(hosts.account_for(&http, std::slice::from_ref(&a), "https://1fichier.com/x").await, Ok(Some(a.clone())));
        assert_eq!(hosts.account_for(&http, std::slice::from_ref(&a), "https://example.org/x").await, Ok(None));
    }
}
