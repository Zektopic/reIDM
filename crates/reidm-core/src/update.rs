//! Update checking against GitHub Releases.
//!
//! Nothing is downloaded or executed automatically: a check only reports that a newer release exists. When the user asks for it,
//! [`fetch`] gets the release's installer into reIDM's own folder and checks it, and when they ask again
//! it is opened, as if they had double-clicked it.
//!
//! What the check is worth: the release's description comes from GitHub over HTTPS, with the SHA-256 GitHub
//! worked out for each file when it was uploaded. A file that was damaged or swapped on its way, or in a
//! cache, isn't installed. Somebody who can publish releases of this repository could publish a bad one
//! with a digest that fits: only signed installers would guard against that, and reIDM's aren't signed.

use crate::Settings;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Where releases live.
pub const REPO: &str = "Zektopic/reIDM";

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    /// `sha256:…`, worked out by GitHub when the file was uploaded.
    #[serde(default)]
    pub digest: Option<String>,
}

impl Asset {
    /// The SHA-256 GitHub gives for it, in lower case.
    pub fn sha256(&self) -> Option<String> {
        let h = self.digest.as_deref()?.strip_prefix("sha256:")?;
        (h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| h.to_ascii_lowercase())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    /// The version without a leading `v`, e.g. `0.2.0`.
    pub fn version(&self) -> &str {
        self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name)
    }

    /// The downloadable asset for a platform, if the release carries one.
    pub fn asset_for(&self, platform: &str) -> Option<&Asset> {
        let suffix = match platform {
            "windows" => ".exe",
            "macos" => ".dmg",
            "linux" => ".deb",
            _ => return None,
        };
        self.assets.iter().find(|a| a.name.ends_with(suffix))
    }
}

/// How this copy of reIDM is brought up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// By the installer it came from, which reIDM can fetch and open.
    Installer,
    /// By hand, as this says.
    ByHand(&'static str),
}

/// The way for this copy, as it is installed.
pub fn way() -> Way {
    let Ok(exe) = std::env::current_exe() else { return Way::ByHand(BY_WHERE_IT_CAME_FROM) };
    way_for(std::env::consts::OS, std::env::consts::ARCH, &exe, crate::portable_dir().is_some(), &|p| p.exists())
}

const BY_WHERE_IT_CAME_FROM: &str = "Update it where this copy came from: your distribution's packages, or the source.";

fn way_for(os: &str, arch: &str, exe: &Path, portable: bool, there: &dyn Fn(&Path) -> bool) -> Way {
    if portable {
        return Way::ByHand("This is a portable copy: quit reIDM, and unzip the new portable zip over this folder. Your list and settings, in its data folder, stay.");
    }
    let dir = exe.parent().unwrap_or(Path::new(""));
    match os {
        // Setup leaves its uninstaller beside the program.
        "windows" if there(&dir.join("unins000.exe")) => Way::Installer,
        "macos" if exe.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".app")) => Way::Installer,
        "linux" if exe.starts_with("/usr/bin") && there(Path::new("/var/lib/dpkg/info/reidm.list")) => match arch {
            "x86_64" => Way::Installer,
            _ => Way::ByHand(BY_WHERE_IT_CAME_FROM),
        },
        "linux" if there(&dir.join("../share/reidm/INSTALLED-FROM-ARCHIVE")) => Way::ByHand("Unpack the new linux-x64.tar.gz and run its install.sh, which replaces this copy. Your list and settings stay."),
        "linux" if exe.starts_with("/usr/bin") => Way::ByHand("Install the new package the way this one was: from your distribution, or the release's .rpm with sudo dnf install or sudo zypper install."),
        _ => Way::ByHand(BY_WHERE_IT_CAME_FROM),
    }
}

/// Where installers are kept: a folder only this user can open, among reIDM's own files.
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("update")
}

/// Remove installers for versions that are not newer than `current`: installed since, or given up.
pub fn clean(data_dir: &Path, current: &str) {
    for e in std::fs::read_dir(dir(data_dir)).into_iter().flatten().flatten() {
        if !e.file_name().to_str().is_some_and(|v| is_newer(v, current)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Where the installer of `rel` for `os` is saved, or why it can't be fetched from here.
pub fn place(rel: &Release, os: &str, data_dir: &Path) -> Result<PathBuf> {
    let a = rel.asset_for(os).context("this release has no installer for this system")?;
    let plain = |s: &str| !s.is_empty() && s.len() <= 100 && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c));
    ensure!(plain(&a.name) && plain(rel.version()), "the release's file has a name reIDM doesn't expect");
    Ok(dir(data_dir).join(rel.version()).join(&a.name))
}

/// Download the installer of `rel` for `os` into reIDM's own folder and check it against the SHA-256 that
/// GitHub gives for it. Only from this project's releases, over HTTPS all the way. What has arrived so far
/// is in `<place>.part`; setting `cancel` stops it. Nothing unchecked is left behind. Connects the way `s` says.
pub fn fetch(rel: &Release, os: &str, data_dir: &Path, cancel: &AtomicBool, s: &Settings) -> Result<PathBuf> {
    fetch_from(&format!("https://github.com/{REPO}/releases/download/"), rel, os, data_dir, cancel, s)
}

fn fetch_from(releases: &str, rel: &Release, os: &str, data_dir: &Path, cancel: &AtomicBool, s: &Settings) -> Result<PathBuf> {
    let a = rel.asset_for(os).context("this release has no installer for this system")?;
    let path = place(rel, os, data_dir)?;
    let want = a.sha256().context("GitHub gives no SHA-256 for the file, so it can't be checked; download it from the release's page if you trust it")?;
    ensure!(a.browser_download_url == format!("{releases}{}/{}", rel.tag_name, a.name), "the file is not where this project's releases are: {}", a.browser_download_url);
    // From an earlier try.
    if matches(&path, &want) {
        return Ok(path);
    }
    let folder = path.parent().context("no folder")?;
    private_dir(&dir(data_dir))?;
    std::fs::create_dir_all(folder)?;
    let part = PathBuf::from(format!("{}.part", path.display()));
    let https = releases.starts_with("https://");
    let http = crate::http_builder(s)?
        .https_only(https)
        .user_agent(crate::follow::OWN_NAME)
        .connect_timeout(Duration::from_secs(20))
        // GitHub sends the file from another of its hosts, and from nowhere else.
        .redirect(reqwest::redirect::Policy::custom(move |to| {
            let host = to.url().host_str().unwrap_or("").to_string();
            if to.previous().len() > 5 {
                to.error("too many redirects")
            } else if !https || host == "github.com" || host.ends_with(".githubusercontent.com") {
                to.follow()
            } else {
                to.error(format!("sent to {host}, which isn't GitHub's"))
            }
        }))
        .build()?;
    let got = tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        tokio::select! {
            biased;
            _ = async { while !cancel.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(100)).await } } => Err(anyhow::anyhow!("stopped")),
            r = crate::media::fetch_to(&http, &a.browser_download_url, &part) => r,
        }
    });
    let checked = got.and_then(|got| {
        ensure!(got == want, "the file doesn't match the SHA-256 GitHub gives for it, so it was deleted: it was damaged or changed on its way");
        std::fs::rename(&part, &path).context("saving the installer")
    });
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(path)
}

/// Whether the file at `path` has this SHA-256. Asked again right before an installer is opened, which can be
/// long after it was fetched.
pub fn matches(path: &Path, sha256: &str) -> bool {
    use sha2::{Digest, Sha256};
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).is_ok() && h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == sha256
}

/// `dir`, made if it isn't there, for this user alone. On Windows it is under the user's profile, which is
/// theirs already.
fn private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if std::fs::symlink_metadata(dir)?.is_symlink() {
        bail!("{} is a link to somewhere else", dir.display());
    }
    Ok(())
}

/// `true` when `candidate` is a strictly newer `x.y.z` than `current`.
///
/// Components are compared numerically, so `0.10.0` is correctly newer than `0.9.0`.
/// Unparsable components are treated as 0, and any pre-release suffix is ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.trim().parse::<u64>().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Look for a newer release, connecting the way `s` says. Returns `Ok(None)` when this build is already the
/// newest.
///
/// Blocking, and safe to call from anywhere — including from inside a tokio runtime, as the
/// `reidm update-check` command does: a runtime can't be waited for on another one's thread, so the
/// request runs on a thread of its own.
pub fn check(repo: &str, current: &str, token: Option<&str>, s: &Settings) -> Result<Option<Release>> {
    check_at("https://api.github.com", "https://github.com", repo, current, token, s)
}

fn check_at(api: &str, web: &str, repo: &str, current: &str, token: Option<&str>, s: &Settings) -> Result<Option<Release>> {
    std::thread::scope(|t| t.spawn(|| tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(check_here(api, web, repo, current, token, s))).join()).map_err(|_| anyhow::anyhow!("the update check stopped unexpectedly"))?
}

async fn check_here(api: &str, web: &str, repo: &str, current: &str, token: Option<&str>, s: &Settings) -> Result<Option<Release>> {
    let client = crate::http_builder(s)?
        .timeout(Duration::from_secs(15))
        .https_only(api.starts_with("https://"))
        .user_agent(crate::follow::OWN_NAME)
        .build()
        .context("building the HTTP client")?;

    let ask = |token: Option<&str>| {
        let req = client
            .get(format!("{api}/repos/{repo}/releases/latest"))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        match token {
            Some(t) => req.bearer_auth(t),
            None => req,
        }
        .send()
    };
    let mut resp = ask(token).await.context("contacting api.github.com")?;
    // A token that has run out is refused even for what everybody may read.
    if token.is_some() && resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        resp = ask(None).await.context("contacting api.github.com")?;
    }
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        // Either no releases yet, or a private repo without a usable token: GitHub answers
        // 404 rather than 403 so as not to leak that the repository exists.
        bail!("no published release found for {repo} (a private repository needs a token)");
    }
    // Its API answers so many questions an hour for one address, which a provider or a campus shares
    // among many people. The site itself says which release is the newest without counting.
    if matches!(status.as_u16(), 403 | 429) {
        let rel = from_the_site(&client, web, repo).await.with_context(|| format!("GitHub refused the request ({status})"))?;
        return Ok(is_newer(rel.version(), current).then_some(rel));
    }
    let rel: Release = resp.error_for_status().context("GitHub returned an error")?.json().await.context("reading the release")?;

    Ok(is_newer(rel.version(), current).then_some(rel))
}

/// The newest release as GitHub's site has it: where its address for it leads, and the checksums published
/// with it, which name its files.
async fn from_the_site(client: &reqwest::Client, web: &str, repo: &str) -> Result<Release> {
    let page = client.get(format!("{web}/{repo}/releases/latest")).send().await?.error_for_status()?.url().to_string();
    let tag = crate::media::tag_in(&page).context("no release was named")?.to_string();
    let files = format!("{web}/{repo}/releases/download/{tag}");
    // Without them there is still a newer release to tell of.
    let sums = match client.get(format!("{files}/SHA256SUMS")).send().await.and_then(|r| r.error_for_status()) {
        Ok(r) => r.text().await.unwrap_or_default(),
        Err(_) => String::new(),
    };
    let assets = sums
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(sum, name)| Asset { name: name.to_string(), browser_download_url: format!("{files}/{name}"), size: 0, digest: Some(format!("sha256:{sum}")) })
        .collect();
    Ok(Release { tag_name: tag, html_url: page, name: String::new(), body: String::new(), assets })
}

/// A token from the environment, if one is set for reIDM. Used only to read the releases; it is never
/// written anywhere or sent to anyone but api.github.com. One set for other programs is theirs.
pub fn token_from_env() -> Option<String> {
    std::env::var("REIDM_GH_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Settings {
        crate::saved_settings(Path::new("there is no such folder"))
    }

    #[test]
    fn version_comparison() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("v0.2.1", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.0"), "numeric, not lexicographic");
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("v0.2.0-beta.1", "0.2.0"), "a pre-release of the same version is not newer");
    }

    #[tokio::test]
    async fn checking_from_inside_the_runtime_does_not_panic() {
        // `reidm update-check` runs inside `#[tokio::main]`.
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut req = [0u8; 2048];
            let _ = s.read(&mut req);
            let body = r#"{"tag_name":"v99.0.0","html_url":"https://example.invalid/r","assets":[]}"#;
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        let r = check_at(&api, &api, "o/r", "0.1.0", None, &plain()).unwrap().expect("a newer release");
        assert_eq!(r.version(), "99.0.0");
    }

    #[test]
    fn asset_picking() {
        let r = Release {
            tag_name: "v9.9.9".into(),
            html_url: "x".into(),
            name: String::new(),
            body: String::new(),
            assets: vec![
                Asset { name: "reIDM-setup-9.9.9.exe".into(), browser_download_url: "a".into(), size: 1, digest: None },
                Asset { name: "reIDM-9.9.9-universal.dmg".into(), browser_download_url: "b".into(), size: 2, digest: None },
            ],
        };
        assert_eq!(r.version(), "9.9.9");
        assert_eq!(r.asset_for("windows").unwrap().browser_download_url, "a");
        assert_eq!(r.asset_for("macos").unwrap().browser_download_url, "b");
        assert!(r.asset_for("linux").is_none());
    }

    #[test]
    fn each_kind_of_copy_is_updated_its_own_way() {
        let way = |os, exe: &str, portable, there: &[&str]| way_for(os, "x86_64", Path::new(exe), portable, &|p| there.iter().any(|t| Path::new(t) == p));
        let deb = ["/var/lib/dpkg/info/reidm.list"];
        assert_eq!(way("linux", "/usr/bin/reidm-gui", false, &deb), Way::Installer);
        assert_eq!(way_for("linux", "aarch64", Path::new("/usr/bin/reidm-gui"), false, &|_| true), Way::ByHand(BY_WHERE_IT_CAME_FROM), "there is no .deb for it");
        assert_eq!(way("macos", "/Applications/reIDM.app/Contents/MacOS/reidm-gui", false, &[]), Way::Installer);
        let by_hand = |w, word: &str| assert!(matches!(w, Way::ByHand(t) if t.contains(word)), "{w:?}");
        by_hand(way("linux", "/usr/bin/reidm-gui", false, &[]), ".rpm");
        by_hand(way("linux", "/home/me/.local/bin/reidm-gui", false, &["/home/me/.local/bin/../share/reidm/INSTALLED-FROM-ARCHIVE"]), "install.sh");
        by_hand(way("linux", "/home/me/reIDM/target/debug/reidm-gui", false, &deb), "source");
        by_hand(way("windows", "reidm-gui.exe", false, &[]), "source");
        by_hand(way("linux", "/media/stick/reIDM/reidm-gui", true, &deb), "portable");
        assert_eq!(way("windows", "reidm-gui.exe", false, &["unins000.exe"]), Way::Installer);
    }

    /// A site that answers each request as `say` does, and what it was asked.
    fn site(say: impl Fn(&str) -> String + Send + 'static) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut req = [0u8; 4096];
                let n = s.read(&mut req).unwrap_or(0);
                let req = String::from_utf8_lossy(&req[..n]).into_owned();
                let _ = s.write_all(say(&req).as_bytes());
                let _ = tx.send(req);
            }
        });
        (base, rx)
    }

    fn answer(status: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    #[test]
    fn a_check_goes_through_the_proxy_of_options() {
        let (proxy, asked) = site(|_| answer("200 OK", r#"{"tag_name":"v99.0.0","html_url":"x"}"#));
        let mut s = plain();
        s.proxy.mode = crate::ProxyMode::Manual;
        s.proxy.host = "127.0.0.1".into();
        s.proxy.port = proxy.rsplit(':').next().unwrap().parse().unwrap();
        // A name that is nowhere: only the proxy could know it.
        let r = check_at("http://api.invalid", "http://web.invalid", "o/r", "0.1.0", None, &s).unwrap().expect("a newer release");
        assert_eq!(r.version(), "99.0.0");
        assert!(asked.try_recv().unwrap().starts_with("GET http://api.invalid/repos/o/r/releases/latest "));
        let rel = Release { tag_name: "v99.0.0".into(), html_url: String::new(), name: String::new(), body: String::new(), assets: vec![Asset { name: "x.deb".into(), browser_download_url: "http://web.invalid/v99.0.0/x.deb".into(), size: 1, digest: Some(format!("sha256:{}", "0".repeat(64))) }] };
        let data = std::env::temp_dir().join(format!("reidm-update-proxy-{}", std::process::id()));
        let e = fetch_from("http://web.invalid/", &rel, "linux", &data, &AtomicBool::new(false), &s).unwrap_err();
        assert!(format!("{e:#}").contains("doesn't match"), "it arrived: {e:#}");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_shared_address_that_has_asked_too_often_still_hears_of_a_new_release() {
        let sum = "ab".repeat(32);
        let sums = format!("{sum}  reidm_99.0.0_amd64.deb\n");
        let (base, _asked) = site(move |r| match r.split(' ').nth(1).unwrap() {
            "/repos/o/r/releases/latest" => "HTTP/1.1 403 Forbidden\r\nx-ratelimit-remaining: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "/o/r/releases/latest" => "HTTP/1.1 302 Found\r\nLocation: /o/r/releases/tag/v99.0.0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "/o/r/releases/download/v99.0.0/SHA256SUMS" => answer("200 OK", &sums),
            _ => answer("200 OK", "a page"),
        });
        let r = check_at(&base, &base, "o/r", "0.1.0", None, &plain()).unwrap().expect("a newer release");
        assert_eq!((r.version(), r.html_url.as_str()), ("99.0.0", format!("{base}/o/r/releases/tag/v99.0.0").as_str()));
        let a = r.asset_for("linux").unwrap();
        assert_eq!(a.sha256().unwrap(), sum);
        assert_eq!(a.browser_download_url, format!("{base}/o/r/releases/download/v99.0.0/reidm_99.0.0_amd64.deb"));
        assert!(check_at(&base, &base, "o/r", "99.0.0", None, &plain()).unwrap().is_none());
    }

    #[test]
    fn a_token_that_has_run_out_is_left_away() {
        let (base, asked) = site(|r| if r.to_ascii_lowercase().contains("authorization") { answer("401 Unauthorized", "{}") } else { answer("200 OK", r#"{"tag_name":"v99.0.0","html_url":"x"}"#) });
        assert!(check_at(&base, &base, "o/r", "0.1.0", Some("old"), &plain()).unwrap().is_some());
        assert_eq!(asked.try_iter().count(), 2);
    }

    /// Serves `body` for everything but `/away…`, which it redirects to `to`.
    fn server(body: &'static [u8], to: &'static str) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut req = [0u8; 2048];
                let n = s.read(&mut req).unwrap_or(0);
                if String::from_utf8_lossy(&req[..n]).contains("GET /away") {
                    let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                } else {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = s.write_all(body);
                }
            }
        });
        base
    }

    #[test]
    fn only_a_checked_installer_of_this_projects_releases_is_kept() {
        const BODY: &[u8] = b"an installer";
        let sum = {
            use sha2::{Digest, Sha256};
            Sha256::digest(BODY).iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let base = server(BODY, "http://127.0.0.1:9/elsewhere");
        let data = std::env::temp_dir().join(format!("reidm-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let go = AtomicBool::new(false);
        let rel = |name: &str, url: String, digest: Option<String>| Release {
            tag_name: "v99.0.0".into(),
            html_url: String::new(),
            name: String::new(),
            body: String::new(),
            assets: vec![Asset { name: name.into(), browser_download_url: url, size: BODY.len() as u64, digest }],
        };
        let url = |name: &str| format!("{base}v99.0.0/{name}");
        let deb = "reidm_99.0.0_amd64.deb";
        let get = |r: &Release| fetch_from(&base, r, "linux", &data, &go, &plain());
        let at = dir(&data).join("99.0.0").join(deb);
        // No digest, one that isn't one, one of another file, another address, a name that is a path.
        for (r, why) in [
            (rel(deb, url(deb), None), "no SHA-256"),
            (rel(deb, url(deb), Some("sha256:abc".into())), "no SHA-256"),
            (rel(deb, url(deb), Some(format!("sha256:{}", "0".repeat(64)))), "doesn't match"),
            (rel(deb, format!("https://example.com/{deb}"), Some(format!("sha256:{sum}"))), "not where this project's releases are"),
            (rel("../../x.deb", url("../../x.deb"), Some(format!("sha256:{sum}"))), "a name reIDM doesn't expect"),
        ] {
            let e = get(&r).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{why}: {e:#}");
            assert!(!at.exists() && !at.with_extension("deb.part").exists());
        }
        let good = rel(deb, url(deb), Some(format!("sha256:{}", sum.to_uppercase())));
        assert!(fetch_from(&base, &good, "linux", &data, &AtomicBool::new(true), &plain()).is_err() && !at.exists(), "stopped");
        assert_eq!(get(&good).unwrap(), at);
        assert_eq!(std::fs::read(&at).unwrap(), BODY);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir(&data)).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(matches(&at, &sum));
        std::fs::write(&at, b"another file").unwrap();
        assert!(!matches(&at, &sum), "changed since");
        // The real one takes nothing over plain HTTP, whatever the release says.
        assert!(fetch(&good, "linux", &data, &go, &plain()).is_err());
        clean(&data, "98.0.0");
        assert!(at.exists(), "still to be installed");
        clean(&data, "99.0.0");
        assert!(!at.exists());
        let _ = std::fs::remove_dir_all(&data);
    }
}
