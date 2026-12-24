//! What the user can set, how a partial change is applied, and the presets and proxy that
//! several settings are made from.
//!
//! Everything added after 0.7 has a serde default, so a settings file from any earlier version
//! loads unchanged and gets the defaults for what it doesn't mention.

use crate::{category::{Category, Kind, OwnCategory}, schedule, yes, SignIn};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

/// A preset for the settings that decide how hard reIDM works the network, the disk and the
/// computer: one choice for most people instead of four numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Performance {
    /// For an old computer, or a line shared with others.
    Light,
    #[default]
    Balanced,
    /// For a fast line and a fast disk.
    Maximum,
    /// The numbers were set by hand.
    Custom,
}

/// The numbers a [`Performance`] preset stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub connections: usize,
    pub max_concurrent: usize,
    pub write_buffer_kib: usize,
    /// Peers per torrent (librqbit's `peer_limit`), from the next time the torrent session starts.
    pub torrent_peers: usize,
}

impl Performance {
    /// The preset's numbers; `None` for [`Performance::Custom`].
    pub fn profile(self) -> Option<Profile> {
        let p = |connections, max_concurrent, write_buffer_kib, torrent_peers| Profile { connections, max_concurrent, write_buffer_kib, torrent_peers };
        match self {
            Performance::Light => Some(p(4, 2, 64, 40)),
            Performance::Balanced => Some(p(8, 4, 256, 100)),
            Performance::Maximum => Some(p(16, 8, 1024, 200)),
            Performance::Custom => None,
        }
    }

    /// Write the preset's numbers into `s`, and make it the preset in force. Custom leaves the
    /// numbers as they are.
    pub fn apply(self, s: &mut Settings) {
        s.performance = self;
        if let Some(p) = self.profile() {
            s.connections = p.connections;
            s.max_concurrent = p.max_concurrent;
            s.write_buffer_kib = p.write_buffer_kib;
        }
    }

    /// Peers per torrent. Custom has no number of its own for this, so it takes Balanced's.
    pub fn torrent_peers(self) -> usize {
        self.profile().or(Performance::Balanced.profile()).map_or(100, |p| p.torrent_peers)
    }

    /// Whether `s`'s numbers are this preset's.
    fn matches(self, s: &Settings) -> bool {
        self.profile().is_some_and(|p| p.connections == s.connections && p.max_concurrent == s.max_concurrent && p.write_buffer_kib == s.write_buffer_kib)
    }
}

/// How reIDM reaches the internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    /// What the system says (the environment's `HTTPS_PROXY` and friends, Windows' settings).
    #[default]
    System,
    /// Directly, whatever the system says.
    None,
    /// Through the proxy described in [`Proxy`].
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    #[default]
    Http,
    Https,
    Socks5,
}

/// A proxy. The password is kept in the settings file (readable by its owner only, like the
/// list) but never sent back over the API: see [`Proxy::without_password`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proxy {
    #[serde(default)]
    pub mode: ProxyMode,
    #[serde(default)]
    pub kind: ProxyKind,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// In a change: `None` keeps the password there is, an empty one removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Hosts reached directly: names (`*.lan` and `.lan` both mean the domain and every name
    /// under it), addresses, and networks (`10.0.0.0/8`).
    #[serde(default)]
    pub bypass: Vec<String>,
    /// The only hosts reached through the proxy, when there are any: names, each with every name
    /// under it. The others are reached directly, and so is one that `bypass` names too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// SOCKS5: let the proxy look up host names, so the local network's resolver never sees them.
    #[serde(default = "yes")]
    pub remote_dns: bool,
    /// Torrents through the proxy too (SOCKS5 only); from the next time the torrent session starts.
    #[serde(default)]
    pub torrents: bool,
    /// Videos through the proxy too (yt-dlp's `--proxy`).
    #[serde(default = "yes")]
    pub videos: bool,
}

impl Default for Proxy {
    fn default() -> Self {
        Proxy {
            mode: ProxyMode::System,
            kind: ProxyKind::Http,
            host: String::new(),
            port: 0,
            username: None,
            password: None,
            bypass: Vec::new(),
            only: Vec::new(),
            remote_dns: true,
            torrents: false,
            videos: true,
        }
    }
}

/// The characters a user name or password must have encoded inside a URL.
const USERINFO: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// Whether `host` is one of the names in `list`, or under one.
fn named(list: &[String], host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    list.iter().map(|b| b.trim().trim_start_matches('*').trim_start_matches('.').to_ascii_lowercase()).any(|b| !b.is_empty() && (host == b || host.strip_suffix(&b).is_some_and(|h| h.ends_with('.'))))
}

/// Whether `host` is an address in one of the networks of `list` (`10.0.0.0/8`).
fn in_network(list: &[String], host: &str) -> bool {
    use std::net::IpAddr;
    let bits = |ip: IpAddr| match ip {
        IpAddr::V4(v) => (u128::from(u32::from(v)) << 96, 32),
        IpAddr::V6(v) => (u128::from(v), 128),
    };
    let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() else { return false };
    list.iter().filter_map(|n| n.trim().split_once('/')).any(|(net, len)| {
        let (Ok(net), Ok(len)) = (net.parse::<IpAddr>(), len.parse::<u32>()) else { return false };
        let ((a, all), (b, _)) = (bits(ip), bits(net));
        ip.is_ipv4() == net.is_ipv4() && len <= all && (len == 0 || (a ^ b) >> (128 - len) == 0)
    })
}

impl Proxy {
    /// The same, with the password replaced by whether there is one: what the API shows.
    pub fn without_password(&self) -> (Proxy, bool) {
        let set = self.password.as_deref().is_some_and(|p| !p.is_empty());
        (Proxy { password: None, ..self.clone() }, set)
    }

    fn validate(&self) -> Result<()> {
        if self.mode != ProxyMode::Manual {
            return Ok(());
        }
        let host = self.host.trim();
        if host.is_empty() {
            bail!("the proxy needs a server name or address");
        }
        if !host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']')) {
            bail!("{host:?} is not a server name or address: give just the name (like proxy.lan), without http:// or a port");
        }
        if self.port == 0 {
            bail!("the proxy needs a port (3128 and 8080 are common for HTTP proxies, 1080 for SOCKS)");
        }
        Ok(())
    }

    /// The proxy's address with its user name and password, for a manual proxy. `socks` is the
    /// scheme a SOCKS5 proxy is given as.
    fn address(&self, socks: &str) -> Option<String> {
        if self.mode != ProxyMode::Manual {
            return None;
        }
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Https => "https",
            ProxyKind::Socks5 => socks,
        };
        let enc = |s: &str| percent_encoding::utf8_percent_encode(s, USERINFO).to_string();
        let auth = match (self.username.as_deref().filter(|u| !u.is_empty()), self.password.as_deref().filter(|p| !p.is_empty())) {
            (Some(u), Some(p)) => format!("{}:{}@", enc(u), enc(p)),
            (Some(u), None) => format!("{}@", enc(u)),
            _ => String::new(),
        };
        let host = self.host.trim();
        // An IPv6 address goes in brackets in a URL.
        let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
        Some(format!("{scheme}://{auth}{host}:{}", self.port))
    }

    /// Whether `host` is reached directly.
    pub(crate) fn passes_by(&self, host: &str) -> bool {
        named(&self.bypass, host) || in_network(&self.bypass, host) || !self.only.is_empty() && !named(&self.only, host)
    }

    /// The address reIDM's own connections use.
    pub fn url(&self) -> Option<String> {
        self.address(if self.remote_dns { "socks5h" } else { "socks5" })
    }

    /// What yt-dlp is told with `--proxy` for the videos of `page`: the proxy, `""` for "connect directly",
    /// or nothing (it then follows the system, as reIDM does). `only` is asked of the page alone: its videos
    /// come from servers of other names, which nobody would think of listing.
    pub fn for_videos(&self, page: &str) -> Option<String> {
        if !self.videos {
            return None;
        }
        match self.mode {
            // yt-dlp finds a server the system names, but can't run a script.
            ProxyMode::System => crate::sysproxy::by_script(page),
            ProxyMode::None => Some(String::new()),
            ProxyMode::Manual if self.passes_by_page(page) => Some(String::new()),
            ProxyMode::Manual => self.url(),
        }
    }

    fn passes_by_page(&self, page: &str) -> bool {
        url::Url::parse(page.trim()).ok().and_then(|u| u.host_str().map(|h| self.passes_by(h))).unwrap_or(false)
    }

    /// The SOCKS5 proxy for torrents' peer connections, when torrents are to use it. librqbit
    /// takes `socks5://` only, and resolves nothing through it (peers are addresses).
    pub fn for_torrents(&self) -> Option<String> {
        (self.torrents && self.kind == ProxyKind::Socks5).then(|| self.address("socks5")).flatten()
    }

    /// Set `b` up to connect the way this says.
    pub(crate) fn configure(&self, b: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder> {
        Ok(match self.mode {
            // reqwest reads the environment, and macOS' settings, unless told otherwise.
            ProxyMode::System => crate::sysproxy::follow(b),
            ProxyMode::None => b.no_proxy(),
            ProxyMode::Manual => {
                let url = self.url().unwrap_or_default();
                let bypass: Vec<String> = self.bypass.iter().map(|h| h.trim()).filter(|h| !h.is_empty()).map(|h| h.strip_prefix('*').unwrap_or(h).to_string()).collect();
                let mut p = reqwest::Proxy::all(&url).map_err(|e| anyhow::anyhow!("the proxy {}:{} can't be used: {e}", self.host, self.port))?;
                if !self.only.is_empty() {
                    // The client doesn't look at the list of exceptions for a proxy like this one.
                    let me = self.clone();
                    p = reqwest::Proxy::custom(move |u| u.host_str().is_some_and(|h| !me.passes_by(h)).then(|| url.clone()));
                }
                b.proxy(p.no_proxy(reqwest::NoProxy::from_string(&bypass.join(","))))
            }
        })
    }
}

pub(crate) fn default_max_concurrent() -> usize {
    4
}

fn default_seed_ratio() -> f64 {
    1.0
}

fn default_torrent_port() -> u16 {
    6881
}

fn default_write_buffer() -> usize {
    256
}

fn default_retries() -> u32 {
    5
}

fn default_retry_wait() -> u64 {
    3
}

fn default_idle_timeout() -> u64 {
    60
}

fn default_connect_timeout() -> u64 {
    30
}

fn default_min_free_space() -> u64 {
    200
}

/// The most connections one download may have.
pub const MAX_CONNECTIONS: usize = 32;

/// User-adjustable options, persisted next to the download list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub default_dir: PathBuf,
    pub connections: usize,
    /// How many downloads may transfer at once. The rest wait as `Queued`, which is what
    /// makes adding a hundred links at once reasonable.
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: usize,
    /// The global speed cap in bytes per second, applied while `limit_enabled` is on. Kept when
    /// the limiter is switched off, so switching it back on restores the same cap.
    #[serde(default)]
    pub speed_limit: u64,
    #[serde(default)]
    pub limit_enabled: bool,
    #[serde(default)]
    pub schedule: schedule::Schedule,
    /// File each download into its category's folder.
    #[serde(default = "yes")]
    pub sort_by_category: bool,
    /// A category's folder where the user moved it; otherwise `<default_dir>/<Category>`, and
    /// the download folder itself for *General*.
    #[serde(default)]
    pub category_dirs: BTreeMap<Category, PathBuf>,
    /// Categories of the user's own, which come before the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<OwnCategory>,
    /// Further types for reIDM's categories.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub category_types: BTreeMap<Category, Vec<String>>,
    /// Where unfinished downloads are kept until they are complete; `None` is the `parts`
    /// folder in the data folder.
    #[serde(default)]
    pub temp_dir: Option<PathBuf>,
    /// When a file of a download's name is there already.
    #[serde(default)]
    pub if_exists: crate::IfExists,
    /// Seed a finished torrent until it has uploaded this many times its size: 0 not at all,
    /// below 0 for as long as reIDM runs.
    #[serde(default = "default_seed_ratio")]
    pub seed_ratio: f64,
    /// Torrent uploads' cap in bytes per second; 0 for none.
    #[serde(default)]
    pub upload_limit: u64,
    /// The port torrents listen on for peers; 0 for any free one.
    #[serde(default = "default_torrent_port")]
    pub torrent_port: u16,
    /// Find torrents' peers through the DHT too, not only their trackers.
    #[serde(default = "yes")]
    pub torrent_dht: bool,
    /// Torrents and magnet links may be used at all. Off, the torrent engine doesn't run: nothing listens,
    /// nothing is announced or shared, and new torrents are refused.
    #[serde(default = "yes")]
    pub torrents: bool,
    /// Stop sharing a finished torrent once nobody has taken anything of it for this long; 0 to go on.
    #[serde(default)]
    pub seed_idle_minutes: u32,
    /// Stop sharing a finished torrent after this many hours of it, whatever its ratio; 0 for no limit.
    #[serde(default)]
    pub seed_hours: u32,
    /// Trackers every new torrent is announced to besides its own; never a private one.
    #[serde(default)]
    pub torrent_trackers: Vec<String>,
    /// The folder torrents go to instead of the download folder; with `sort_by_category`, into its
    /// type's folder inside. `None`: with the other downloads.
    #[serde(default)]
    pub torrent_dir: Option<PathBuf>,
    /// A folder watched for `.torrent` files: each one put there is added, then renamed to
    /// `….torrent.added` so it is added once. `None`: no folder is watched.
    #[serde(default)]
    pub torrent_watch_dir: Option<PathBuf>,
    /// Files of a torrent not to download unless chosen by hand: shell-style patterns (`*.nfo`,
    /// `sample*`), matched against each file's name, or against its path in the torrent when the
    /// pattern has a `/`.
    #[serde(default)]
    pub torrent_leave_out: Vec<String>,
    /// Finished files keep the date the server gives them, instead of when they were downloaded.
    #[serde(default)]
    pub keep_server_date: bool,
    /// Mark finished downloads as from the internet (Windows' Mark of the Web, macOS's
    /// quarantine), as the browser would have, so the system warns before running them.
    #[serde(default = "yes")]
    pub mark_downloads: bool,
    /// Keep download statistics (`stats.json`): how much each day, from which sites. Off, none
    /// is kept; the data quota counts from when reIDM started.
    #[serde(default = "yes")]
    pub keep_statistics: bool,
    /// Take finished downloads off the list this many days after they finished; 0 never. The files stay.
    #[serde(default)]
    pub forget_finished_after_days: u32,
    /// The preset `connections`, `max_concurrent` and `write_buffer_kib` come from.
    #[serde(default)]
    pub performance: Performance,
    /// What each connection collects before writing it to the disk, in KiB.
    #[serde(default = "default_write_buffer")]
    pub write_buffer_kib: usize,
    /// How often a connection tries again without getting anywhere; 0 for ever.
    #[serde(default = "default_retries")]
    pub retries: u32,
    /// The first wait before trying again, in seconds; it doubles each time, up to a minute.
    #[serde(default = "default_retry_wait")]
    pub retry_wait_secs: u64,
    /// Give up on a connection that has sent nothing for this long.
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    /// Give up on a server that doesn't answer within this long.
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: u64,
    /// Carry on at the start with what was running or waiting when reIDM last stopped.
    #[serde(default = "yes")]
    pub continue_at_start: bool,
    /// Start a download that failed for a passing reason again by itself, a few times.
    #[serde(default = "yes")]
    pub retry_failed: bool,
    #[serde(default)]
    pub proxy: Proxy,
    /// User names and passwords for sites that ask for them.
    #[serde(default)]
    pub sign_ins: Vec<SignIn>,
    /// Certificates that nobody vouches for, each allowed by the user for one server.
    #[serde(default)]
    pub allowed_certificates: Vec<crate::AllowedCertificate>,
    /// What reIDM calls itself to servers (`User-Agent`) where whoever handed over the link didn't
    /// say; empty for [`Settings::agent`]'s choice.
    #[serde(default)]
    pub user_agent: String,
    /// What the browser with reIDM's extension calls itself, as last heard. Not an option.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) browser_agent: String,
    /// Keep the computer from sleeping while a download transfers.
    #[serde(default = "yes")]
    pub keep_awake: bool,
    /// ...and while a torrent is only seeding.
    #[serde(default)]
    pub keep_awake_seeding: bool,
    /// Stop a download before it would leave less than this much free space, in MiB.
    #[serde(default = "default_min_free_space")]
    pub min_free_space_mib: u64,
    /// Take downloads from other download managers' browser extensions (Prism, Mister Download
    /// Manager, Awesome Downloader) where that manager isn't installed: their native hosts are
    /// registered as reIDM's.
    #[serde(default = "yes")]
    pub other_extensions: bool,
    /// Answer aria2's JSON-RPC (AriaNg, browser add-ons made for aria2, scripts) on
    /// `127.0.0.1:aria2_port`, for callers that know `aria2_secret`.
    #[serde(default)]
    pub aria2_rpc: bool,
    #[serde(default = "default_aria2_port")]
    pub aria2_port: u16,
    /// What every call must carry (`token:<secret>`). Made the first time aria2 RPC is turned
    /// on; never empty while it is on.
    #[serde(default)]
    pub aria2_secret: String,
    /// Let web pages of other sites call it (AriaNg opened in a browser tab). Programs and
    /// browser add-ons can whether or not.
    #[serde(default)]
    pub aria2_web_pages: bool,
    /// Answer Click'n'Load on `127.0.0.1:9666`: links a web page sends wait in *Links from the
    /// browser*, never downloaded before the user picks them.
    #[serde(default)]
    pub click_n_load: bool,
    /// Subtitle languages to save beside each video ("en, de"); none when empty.
    #[serde(default)]
    pub video_subtitles: String,
    /// With `video_subtitles`: the site's automatic subtitles too, where there are no others.
    #[serde(default)]
    pub video_auto_subtitles: bool,
    /// Put `video_subtitles` into the video, instead of beside it (needs ffmpeg).
    #[serde(default)]
    pub video_embed_subtitles: bool,
    /// Cut sponsor segments out of YouTube videos (SponsorBlock; needs ffmpeg).
    #[serde(default)]
    pub video_sponsorblock: bool,
    /// The quality of a video nobody chose one for.
    #[serde(default)]
    pub video_default: VideoDefault,
    /// Put the title, artist and chapters into videos and music, and the cover into music (needs ffmpeg).
    #[serde(default = "yes")]
    pub video_metadata: bool,
    /// How the files of videos are named ([`crate::media::output_template`]), where nobody named one; empty for
    /// the title, id and quality.
    #[serde(default)]
    pub video_name: String,
    /// yt-dlp's nightly builds instead of its releases.
    #[serde(default)]
    pub ytdlp_nightly: bool,
    /// A cookies file (the Netscape `cookies.txt` a browser add-on exports) for video sites that
    /// want you signed in, used when the browser didn't hand over cookies of its own.
    #[serde(default)]
    pub video_cookie_file: Option<PathBuf>,
    /// Extract a downloaded archive into a folder beside it when it is done.
    #[serde(default)]
    pub extract_archives: bool,
    /// With `extract_archives`: the archive goes to the Trash once everything in it came out.
    #[serde(default)]
    pub extract_then_trash: bool,
    /// Passwords to try on archives that want one, in this order. Kept like the proxy's, and like
    /// it never sent back over the API.
    #[serde(default)]
    pub archive_passwords: Vec<String>,
    /// A program to run for each finished download, by its full path; see [`crate::after`].
    #[serde(default)]
    pub run_after: Option<PathBuf>,
    /// Its arguments, with `{file}` for the file; without one, the file comes last.
    #[serde(default)]
    pub run_after_args: Vec<String>,
    /// Answer devices on the local network (a phone) on `remote_port`, after a password.
    #[serde(default)]
    pub remote_access: bool,
    #[serde(default = "default_remote_port")]
    pub remote_port: u16,
    /// The password's salted hash (`pbkdf2-sha256$…`); empty until one is set. Never the password.
    #[serde(default)]
    pub remote_password_hash: String,
    /// Named queues besides *Download Later*.
    #[serde(default)]
    pub queues: Vec<QueueDef>,
    /// Folders and queues by site and name, before sorting by type; the first that fits.
    #[serde(default)]
    pub rules: Vec<crate::rules::Rule>,
    /// RSS and Atom feeds to watch.
    #[serde(default)]
    pub feeds: Vec<crate::feeds::FeedDef>,
    /// Debrid accounts, for file hosts' links.
    #[serde(default)]
    pub debrid: Vec<crate::debrid::Account>,
    /// Which sites the browser's sign-in cookies may be used for.
    #[serde(default)]
    pub browser_cookies: CookiePolicy,
    /// Hold downloads while the connection is metered.
    #[serde(default)]
    pub pause_when_metered: bool,
    /// Hold downloads once this much was downloaded in the period; 0 for no quota.
    #[serde(default)]
    pub data_quota_mib: u64,
    #[serde(default)]
    pub data_quota_per: QuotaPer,
}

/// A named queue besides *Download Later* (queue 1): its own schedule, a speed limit its running
/// downloads share, and how many of them run at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueDef {
    /// 2 and up; 1 is *Download Later*.
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub schedule: schedule::Schedule,
    /// Bytes per second shared by the queue's running downloads; 0 for none.
    #[serde(default)]
    pub speed_limit: u64,
    /// How many of its downloads run at once; 0 for no limit of its own.
    #[serde(default)]
    pub max_concurrent: usize,
}

/// What a video comes in when nobody chose: a link pasted or picked, a feed's new entry, *Best* from
/// anywhere but a list of qualities.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoDefault {
    /// At most this tall; 0 for the best there is.
    pub height: u32,
    /// Preferred, where the video has it.
    pub codec: crate::media::VideoCodec,
    /// One of [`crate::media::CONTAINERS`]; empty for whatever it comes in.
    pub container: String,
}

/// Which sites the browser's sign-in cookies may be used for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookiePolicy {
    #[serde(default)]
    pub mode: CookieMode,
    /// Sites (`example.com` also means its subdomains).
    #[serde(default)]
    pub sites: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CookieMode {
    /// Every site's (as before).
    #[default]
    All,
    /// Only these sites'.
    Only,
    /// Every site's but these.
    Except,
    /// No site's.
    None,
}

impl CookiePolicy {
    fn listed(&self, host: &str) -> bool {
        let h = host.trim_start_matches("www.").to_ascii_lowercase();
        self.sites.iter().map(|s| s.trim().trim_start_matches("www.").trim_start_matches("*.").to_ascii_lowercase()).filter(|s| !s.is_empty()).any(|s| h == s || h.ends_with(&format!(".{s}")))
    }

    /// Whether a download from `url` may carry the browser's cookies.
    pub fn allows(&self, url: &str) -> bool {
        let host = crate::hosts::host_of(url).unwrap_or_default();
        match self.mode {
            CookieMode::All => true,
            CookieMode::None => false,
            CookieMode::Only => self.listed(&host),
            CookieMode::Except => !self.listed(&host),
        }
    }
}

/// What a data quota counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuotaPer {
    #[default]
    Day,
    Month,
}

/// The default queue's id: *Download Later*, whose schedule is `Settings::schedule`.
pub const DEFAULT_QUEUE: u32 = 1;

fn default_remote_port() -> u16 {
    61080
}

fn default_aria2_port() -> u16 {
    6800
}

/// Whether `v` can be sent as a header's value.
pub(crate) fn is_header(v: &str) -> bool {
    v.len() <= 512 && v.is_ascii() && reqwest::header::HeaderValue::from_str(v).is_ok()
}

/// 7-Zip is told a password as one line.
pub(crate) fn check_archive_password(p: &str) -> Result<()> {
    if p.is_empty() || p.len() > 512 || p.chars().any(char::is_control) {
        bail!("an archive's password is one line of at most 512 bytes");
    }
    Ok(())
}

impl Settings {
    /// A first run's settings.
    pub(crate) fn new(default_dir: PathBuf, connections: usize, max_concurrent: usize) -> Self {
        let mut s = Settings {
            default_dir,
            connections,
            max_concurrent,
            speed_limit: 0,
            limit_enabled: false,
            schedule: Default::default(),
            sort_by_category: true,
            category_dirs: BTreeMap::new(),
            categories: Vec::new(),
            category_types: BTreeMap::new(),
            temp_dir: None,
            if_exists: Default::default(),
            seed_ratio: default_seed_ratio(),
            upload_limit: 0,
            torrent_port: default_torrent_port(),
            torrent_dht: true,
            torrents: true,
            seed_idle_minutes: 0,
            seed_hours: 0,
            torrent_trackers: Vec::new(),
            torrent_dir: None,
            torrent_watch_dir: None,
            torrent_leave_out: Vec::new(),
            keep_server_date: false,
            mark_downloads: true,
            keep_statistics: true,
            forget_finished_after_days: 0,
            performance: Performance::Balanced,
            write_buffer_kib: default_write_buffer(),
            retries: default_retries(),
            retry_wait_secs: default_retry_wait(),
            idle_timeout_secs: default_idle_timeout(),
            connect_timeout_secs: default_connect_timeout(),
            continue_at_start: true,
            retry_failed: true,
            proxy: Proxy::default(),
            sign_ins: Vec::new(),
            allowed_certificates: Vec::new(),
            user_agent: String::new(),
            browser_agent: String::new(),
            keep_awake: true,
            keep_awake_seeding: false,
            min_free_space_mib: default_min_free_space(),
            other_extensions: true,
            aria2_rpc: false,
            aria2_port: default_aria2_port(),
            aria2_secret: String::new(),
            aria2_web_pages: false,
            click_n_load: false,
            video_subtitles: String::new(),
            video_auto_subtitles: false,
            video_embed_subtitles: false,
            video_sponsorblock: false,
            video_default: VideoDefault::default(),
            video_metadata: true,
            video_name: String::new(),
            ytdlp_nightly: false,
            video_cookie_file: None,
            extract_archives: false,
            extract_then_trash: false,
            archive_passwords: Vec::new(),
            run_after: None,
            run_after_args: Vec::new(),
            remote_access: false,
            remote_port: default_remote_port(),
            remote_password_hash: String::new(),
            queues: Vec::new(),
            rules: Vec::new(),
            feeds: Vec::new(),
            debrid: Vec::new(),
            browser_cookies: CookiePolicy::default(),
            pause_when_metered: false,
            data_quota_mib: 0,
            data_quota_per: QuotaPer::Day,
        };
        s.normalize();
        s
    }

    /// Bring every number into its range, and say "custom" when the numbers are not the
    /// preset's — a file from before presets, or one edited by hand.
    pub(crate) fn normalize(&mut self) {
        self.connections = self.connections.clamp(1, MAX_CONNECTIONS);
        self.max_concurrent = self.max_concurrent.clamp(1, 64);
        self.write_buffer_kib = self.write_buffer_kib.clamp(64, 4096);
        self.retries = self.retries.min(99);
        self.retry_wait_secs = self.retry_wait_secs.clamp(1, 600);
        self.idle_timeout_secs = self.idle_timeout_secs.clamp(10, 3600);
        self.connect_timeout_secs = self.connect_timeout_secs.clamp(5, 300);
        if self.performance != Performance::Custom && !self.performance.matches(self) {
            self.performance = Performance::Custom;
        }
    }

    /// The folder for a category: the user's choice, else its own folder under the download
    /// folder (the download folder itself for *General*).
    pub fn folder(&self, c: Category) -> PathBuf {
        match self.category_dirs.get(&c) {
            Some(d) => d.clone(),
            None if c == Category::General => self.default_dir.clone(),
            None => self.default_dir.join(c.name()),
        }
    }

    /// Where a file with this name goes when no folder was asked for.
    pub fn folder_for(&self, file_name: &str) -> PathBuf {
        if self.sort_by_category {
            self.folder_of(self.kind_of(file_name))
        } else {
            self.default_dir.clone()
        }
    }

    /// Where a torrent called `name` goes when no folder was asked for.
    pub fn torrent_folder_for(&self, name: &str) -> PathBuf {
        match &self.torrent_dir {
            None => self.folder_for(name),
            Some(d) => match self.kind_of(name) {
                c if self.sort_by_category && c != Kind::Built(Category::General) => d.join(c.name()),
                _ => d.clone(),
            },
        }
    }

    /// The cap actually in force, in bytes per second; 0 means none.
    pub fn effective_limit(&self) -> u64 {
        if self.limit_enabled {
            self.speed_limit
        } else {
            0
        }
    }

    /// What reIDM calls itself to servers: what the user chose, else what the user's browser does,
    /// so that a link works pasted as it does clicked. Many servers refuse a request that has no
    /// name, or one they have never heard of.
    pub fn agent(&self) -> &str {
        [&self.user_agent, &self.browser_agent].into_iter().find(|a| !a.is_empty()).map_or(concat!("Mozilla/5.0 (compatible; reIDM/", env!("CARGO_PKG_VERSION"), ")"), |a| a)
    }

    /// How long a server may take to answer.
    pub fn connect_timeout(&self) -> Duration {
        Duration::from_secs(self.connect_timeout_secs)
    }

    /// How long a connection may go without sending anything.
    pub fn idle_timeout(&self) -> Duration {
        Duration::from_secs(self.idle_timeout_secs)
    }

    /// How long to wait before try number `attempt` (1, 2, …): the first wait, doubling each
    /// time, up to a minute (or the first wait, if that is longer).
    pub fn retry_wait(&self, attempt: u32) -> Duration {
        let first = self.retry_wait_secs.max(1);
        let secs = first.saturating_mul(1u64 << attempt.saturating_sub(1).min(16)).min(first.max(60));
        Duration::from_secs(secs)
    }

    /// Whether a connection that has failed `attempt` times in a row should give up.
    pub fn out_of_retries(&self, attempt: u32) -> bool {
        self.retries != 0 && attempt > self.retries
    }

    /// Apply `patch`, after checking it. What the HTTP client is built from (the proxy and
    /// time limits) is compared, so the caller knows whether to build a new one.
    pub(crate) fn apply(&mut self, mut patch: SettingsPatch) -> Result<Applied> {
        if let Some(list) = &mut patch.sign_ins {
            crate::signin::validate(list)?;
        }
        if let Some(list) = &mut patch.allowed_certificates {
            crate::certs::validate(list)?;
        }
        if let Some(p) = &patch.proxy {
            p.validate()?;
        }
        if patch.if_exists == Some(crate::IfExists::Skip) {
            bail!("skipping can only be asked for with a download: a setting would have the browser's downloads vanish. Use number, ask or replace");
        }
        for t in patch.torrent_trackers.iter().flatten().map(|t| t.trim()).filter(|t| !t.is_empty()) {
            let ok = url::Url::parse(t).is_ok_and(|u| matches!(u.scheme(), "udp" | "http" | "https") && u.host_str().is_some());
            if !ok {
                bail!("{t:?} is not a tracker's address: one looks like udp://tracker.example.org:1337/announce, or begins with http:// or https://");
            }
        }
        if patch.torrent_trackers.as_ref().is_some_and(|l| l.len() > 100) {
            bail!("that is more than 100 trackers: every torrent would ask each of them");
        }
        patch.archive_passwords.iter().flatten().try_for_each(|p| check_archive_password(p))?;
        if patch.run_after.is_some() || patch.run_after_args.is_some() {
            let args = patch.run_after_args.as_ref().unwrap_or(&self.run_after_args);
            crate::after::check(patch.run_after.as_deref().unwrap_or(std::path::Path::new("")), args)?;
        }
        if let Some(s) = &patch.schedule {
            s.validate()?;
        }
        if let Some(s) = &patch.aria2_secret {
            let s = s.trim();
            if s.len() < 16 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
                bail!("an aria2 secret is at least 16 characters, without spaces");
            }
        }
        if patch.aria2_port.is_some_and(|p| p < 1024) {
            bail!("the aria2 port must be 1024 or above");
        }
        if patch.remote_port.is_some_and(|p| p < 1024) {
            bail!("the remote control's port must be 1024 or above");
        }
        if patch.user_agent.as_deref().is_some_and(|a| !is_header(a.trim())) {
            bail!("what reIDM calls itself (its User-Agent) is one line of plain letters, digits and signs");
        }
        if let Some(qs) = &patch.queues {
            let mut ids = std::collections::HashSet::new();
            let mut names = std::collections::HashSet::new();
            for q in qs {
                if q.id <= DEFAULT_QUEUE {
                    bail!("queue {} can't be changed here: queues besides Download Later are numbered from 2", q.id);
                }
                let name = q.name.trim();
                if name.is_empty() || name.chars().count() > 60 {
                    bail!("a queue's name is 1 to 60 characters");
                }
                if !ids.insert(q.id) || !names.insert(name.to_lowercase()) || name.eq_ignore_ascii_case("Download Later") {
                    bail!("two queues can't share a number or a name ({name})");
                }
                q.schedule.validate().map_err(|e| anyhow::anyhow!("queue {name}: {e:#}"))?;
            }
        }
        if let Some(d) = &patch.debrid {
            crate::debrid::validate(d)?;
        }
        if let Some(v) = &patch.video_default {
            if v.height != 0 && !(100..=8640).contains(&v.height) {
                bail!("a video's height is 0 (the best there is) or 100 to 8640, not {}", v.height);
            }
            if !v.container.is_empty() && !crate::media::CONTAINERS.contains(&v.container.as_str()) {
                bail!("videos can be saved as {}, not {:?}", crate::media::CONTAINERS.join(", "), v.container);
            }
        }
        if let Some(n) = patch.video_name.as_deref().filter(|n| !n.trim().is_empty()) {
            crate::media::name_preview(n).map_err(|e| anyhow::anyhow!("the names of videos: {e}"))?;
        }
        let categories = patch.categories.as_ref().unwrap_or(&self.categories);
        if patch.categories.is_some() || patch.category_types.is_some() {
            crate::category::validate(categories, patch.category_types.as_ref().unwrap_or(&self.category_types))?;
        }
        if patch.rules.is_some() || patch.categories.is_some() {
            let queues = patch.queues.as_ref().unwrap_or(&self.queues);
            let named = |n: &str| crate::category::ALL.iter().map(|c| c.name()).chain(categories.iter().map(|c| c.name.trim())).any(|c| c.eq_ignore_ascii_case(n));
            // The rules there are, when only the categories change: one may still name a category that goes.
            let every = patch.rules.is_none();
            crate::rules::validate(patch.rules.as_ref().unwrap_or(&self.rules), |q| every || q == DEFAULT_QUEUE || queues.iter().any(|d| d.id == q), named)?;
        }
        if let Some(fs) = &patch.feeds {
            crate::feeds::validate(fs, patch.queues.as_ref().unwrap_or(&self.queues))?;
        }
        let of_client = |s: &Settings| (s.proxy.clone(), s.allowed_certificates.clone(), s.connect_timeout_secs, s.idle_timeout_secs, s.agent().to_string());
        let before = of_client(self);
        // The preset first: numbers given in the same change are the user's own and win.
        if let Some(p) = patch.performance {
            p.apply(self);
        }
        let set = |slot: &mut usize, v: Option<usize>| {
            if let Some(v) = v {
                *slot = v;
            }
        };
        set(&mut self.connections, patch.connections);
        set(&mut self.max_concurrent, patch.max_concurrent);
        set(&mut self.write_buffer_kib, patch.write_buffer_kib);
        if let Some(d) = patch.default_dir {
            self.default_dir = d;
        }
        if let Some(v) = patch.speed_limit {
            self.speed_limit = v;
        }
        if let Some(v) = patch.limit_enabled {
            self.limit_enabled = v;
        }
        if let Some(v) = patch.schedule {
            self.schedule = v;
        }
        if let Some(v) = patch.sort_by_category {
            self.sort_by_category = v;
        }
        if let Some(v) = patch.category_dirs {
            self.category_dirs = v;
        }
        if let Some(v) = patch.categories {
            self.categories = v.into_iter().map(OwnCategory::tidy).collect();
        }
        if let Some(v) = patch.category_types {
            self.category_types = crate::category::tidy_types(v);
        }
        if let Some(v) = patch.temp_dir {
            self.temp_dir = (!v.as_os_str().is_empty()).then_some(v);
        }
        if let Some(v) = patch.if_exists {
            self.if_exists = v;
        }
        if let Some(v) = patch.seed_ratio.filter(|v| v.is_finite()) {
            self.seed_ratio = v;
        }
        if let Some(v) = patch.upload_limit {
            self.upload_limit = v;
        }
        if let Some(v) = patch.torrent_port {
            self.torrent_port = v;
        }
        if let Some(v) = patch.torrent_dht {
            self.torrent_dht = v;
        }
        if let Some(v) = patch.torrents {
            self.torrents = v;
        }
        if let Some(v) = patch.seed_idle_minutes {
            self.seed_idle_minutes = v;
        }
        if let Some(v) = patch.seed_hours {
            self.seed_hours = v;
        }
        if let Some(v) = patch.torrent_trackers {
            self.torrent_trackers = v.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).map(String::from).collect();
        }
        if let Some(v) = patch.torrent_dir {
            self.torrent_dir = (!v.as_os_str().is_empty()).then_some(v);
        }
        if let Some(v) = patch.torrent_watch_dir {
            self.torrent_watch_dir = (!v.as_os_str().is_empty()).then_some(v);
        }
        if let Some(v) = patch.keep_server_date {
            self.keep_server_date = v;
        }
        if let Some(v) = patch.mark_downloads {
            self.mark_downloads = v;
        }
        if let Some(v) = patch.keep_statistics {
            self.keep_statistics = v;
        }
        if let Some(v) = patch.forget_finished_after_days {
            self.forget_finished_after_days = v.min(3650);
        }
        if let Some(v) = patch.torrent_leave_out {
            self.torrent_leave_out = v.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).map(String::from).collect();
        }
        if let Some(v) = patch.retries {
            self.retries = v;
        }
        if let Some(v) = patch.retry_wait_secs {
            self.retry_wait_secs = v;
        }
        if let Some(v) = patch.idle_timeout_secs {
            self.idle_timeout_secs = v;
        }
        if let Some(v) = patch.connect_timeout_secs {
            self.connect_timeout_secs = v;
        }
        if let Some(v) = patch.continue_at_start {
            self.continue_at_start = v;
        }
        if let Some(v) = patch.retry_failed {
            self.retry_failed = v;
        }
        if let Some(mut p) = patch.proxy {
            p.password = match p.password {
                None => self.proxy.password.take(),
                Some(pw) if pw.is_empty() => None,
                Some(pw) => Some(pw),
            };
            p.host = p.host.trim().to_string();
            // An address pasted whole stands for its site.
            p.only = p.only.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).map(|s| url::Url::parse(s).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| s.trim_end_matches('/').to_string())).collect();
            self.proxy = p;
        }
        if let Some(v) = patch.sign_ins {
            self.sign_ins = v;
        }
        if let Some(v) = patch.allowed_certificates {
            self.allowed_certificates = v;
        }
        if let Some(v) = patch.user_agent {
            self.user_agent = v.trim().to_string();
        }
        if let Some(v) = patch.keep_awake {
            self.keep_awake = v;
        }
        if let Some(v) = patch.keep_awake_seeding {
            self.keep_awake_seeding = v;
        }
        if let Some(v) = patch.min_free_space_mib {
            self.min_free_space_mib = v;
        }
        if let Some(v) = patch.other_extensions {
            self.other_extensions = v;
        }
        if let Some(s) = &patch.aria2_secret {
            self.aria2_secret = s.trim().to_string();
        }
        if let Some(v) = patch.aria2_port {
            self.aria2_port = v;
        }
        if let Some(v) = patch.aria2_web_pages {
            self.aria2_web_pages = v;
        }
        if let Some(v) = patch.aria2_rpc {
            self.aria2_rpc = v;
        }
        if let Some(v) = patch.click_n_load {
            self.click_n_load = v;
        }
        if let Some(v) = &patch.video_subtitles {
            self.video_subtitles = crate::media::subtitle_languages(v).join(", ");
        }
        if let Some(v) = patch.video_auto_subtitles {
            self.video_auto_subtitles = v;
        }
        if let Some(v) = patch.video_embed_subtitles {
            self.video_embed_subtitles = v;
        }
        if let Some(v) = patch.video_sponsorblock {
            self.video_sponsorblock = v;
        }
        if let Some(v) = patch.video_default {
            self.video_default = v;
        }
        if let Some(v) = patch.video_metadata {
            self.video_metadata = v;
        }
        if let Some(v) = &patch.video_name {
            self.video_name = v.trim().to_string();
        }
        if let Some(v) = patch.ytdlp_nightly {
            self.ytdlp_nightly = v;
        }
        if let Some(v) = patch.video_cookie_file {
            self.video_cookie_file = (!v.as_os_str().is_empty()).then_some(v);
        }
        if let Some(v) = patch.extract_archives {
            self.extract_archives = v;
        }
        if let Some(v) = patch.extract_then_trash {
            self.extract_then_trash = v;
        }
        if let Some(v) = patch.archive_passwords {
            self.archive_passwords.clear();
            for p in v {
                if !self.archive_passwords.contains(&p) {
                    self.archive_passwords.push(p);
                }
            }
        }
        if let Some(v) = patch.run_after {
            self.run_after = (!v.as_os_str().is_empty()).then_some(v);
        }
        if let Some(v) = patch.run_after_args {
            self.run_after_args = v.into_iter().filter(|a| !a.is_empty()).collect();
        }
        if let Some(v) = patch.remote_access {
            self.remote_access = v;
        }
        if let Some(v) = patch.remote_port {
            self.remote_port = v;
        }
        if let Some(v) = patch.remote_password_hash {
            self.remote_password_hash = v;
        }
        if let Some(q) = patch.queues {
            self.queues = q;
        }
        if let Some(r) = patch.rules {
            self.rules = r.into_iter().map(crate::rules::Rule::tidy).collect();
        }
        if let Some(f) = patch.feeds {
            self.feeds = f;
        }
        if let Some(d) = patch.debrid {
            self.debrid = d;
        }
        if let Some(c) = patch.browser_cookies {
            self.browser_cookies = CookiePolicy { mode: c.mode, sites: c.sites.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() };
        }
        if let Some(v) = patch.pause_when_metered {
            self.pause_when_metered = v;
        }
        if let Some(v) = patch.data_quota_mib {
            self.data_quota_mib = v;
        }
        if let Some(v) = patch.data_quota_per {
            self.data_quota_per = v;
        }
        // A rule whose queue was deleted no longer names one.
        for r in &mut self.rules {
            r.queue = r.queue.filter(|q| *q == DEFAULT_QUEUE || self.queues.iter().any(|d| d.id == *q));
        }
        // A feed whose queue was deleted fills Download Later instead.
        for f in &mut self.feeds {
            if f.queue.is_some_and(|q| q != DEFAULT_QUEUE && !self.queues.iter().any(|d| d.id == q)) {
                f.queue = Some(DEFAULT_QUEUE);
            }
        }
        self.normalize();
        Ok(Applied { client: before != of_client(self) })
    }
}

/// What applying a [`SettingsPatch`] changed that needs more than the new values.
#[derive(Debug)]
pub(crate) struct Applied {
    /// The HTTP client has to be built again (the proxy, a time limit or the name changed).
    pub(crate) client: bool,
}

/// A partial update to [`Settings`]: `None` leaves a field as it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SettingsPatch {
    #[serde(default)]
    pub default_dir: Option<PathBuf>,
    #[serde(default)]
    pub connections: Option<usize>,
    #[serde(default)]
    pub max_concurrent: Option<usize>,
    #[serde(default)]
    pub speed_limit: Option<u64>,
    #[serde(default)]
    pub limit_enabled: Option<bool>,
    #[serde(default)]
    pub schedule: Option<schedule::Schedule>,
    #[serde(default)]
    pub sort_by_category: Option<bool>,
    /// Replaces every category's folder; a category left out goes back to its default.
    #[serde(default)]
    pub category_dirs: Option<BTreeMap<Category, PathBuf>>,
    /// Every category of the user's own, all at once; one left out is no more.
    #[serde(default)]
    pub categories: Option<Vec<OwnCategory>>,
    /// Every further type for reIDM's categories, all at once.
    #[serde(default)]
    pub category_types: Option<BTreeMap<Category, Vec<String>>>,
    /// The temporary folder; an empty path goes back to the default.
    #[serde(default)]
    pub temp_dir: Option<PathBuf>,
    #[serde(default)]
    pub if_exists: Option<crate::IfExists>,
    #[serde(default)]
    pub seed_ratio: Option<f64>,
    #[serde(default)]
    pub upload_limit: Option<u64>,
    /// Takes effect when the torrent session next starts, as does `torrent_dht`.
    #[serde(default)]
    pub torrent_port: Option<u16>,
    #[serde(default)]
    pub torrent_dht: Option<bool>,
    #[serde(default)]
    pub torrents: Option<bool>,
    #[serde(default)]
    pub seed_idle_minutes: Option<u32>,
    #[serde(default)]
    pub seed_hours: Option<u32>,
    #[serde(default)]
    pub torrent_trackers: Option<Vec<String>>,
    #[serde(default)]
    pub torrent_dir: Option<PathBuf>,
    /// The folder to watch for `.torrent` files; an empty path watches none.
    #[serde(default)]
    pub torrent_watch_dir: Option<PathBuf>,
    /// Replaces the whole list; blank patterns are dropped.
    #[serde(default)]
    pub torrent_leave_out: Option<Vec<String>>,
    #[serde(default)]
    pub keep_server_date: Option<bool>,
    pub mark_downloads: Option<bool>,
    #[serde(default)]
    pub keep_statistics: Option<bool>,
    #[serde(default)]
    pub forget_finished_after_days: Option<u32>,
    /// A preset other than `custom` sets `connections`, `max_concurrent` and
    /// `write_buffer_kib`; any of those given as well wins, and makes it `custom`.
    #[serde(default)]
    pub performance: Option<Performance>,
    #[serde(default)]
    pub write_buffer_kib: Option<usize>,
    #[serde(default)]
    pub retries: Option<u32>,
    #[serde(default)]
    pub retry_wait_secs: Option<u64>,
    #[serde(default)]
    pub idle_timeout_secs: Option<u64>,
    #[serde(default)]
    pub connect_timeout_secs: Option<u64>,
    #[serde(default)]
    pub continue_at_start: Option<bool>,
    #[serde(default)]
    pub retry_failed: Option<bool>,
    /// The whole proxy; its `password` left out keeps the one there is.
    #[serde(default)]
    pub proxy: Option<Proxy>,
    /// Every saved sign-in, all at once; one left out is forgotten.
    #[serde(default)]
    pub sign_ins: Option<Vec<SignIn>>,
    #[serde(default)]
    pub allowed_certificates: Option<Vec<crate::AllowedCertificate>>,
    /// What reIDM calls itself to servers; empty for its own choice.
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub keep_awake: Option<bool>,
    #[serde(default)]
    pub keep_awake_seeding: Option<bool>,
    #[serde(default)]
    pub min_free_space_mib: Option<u64>,
    #[serde(default)]
    pub other_extensions: Option<bool>,
    #[serde(default)]
    pub aria2_rpc: Option<bool>,
    #[serde(default)]
    pub aria2_port: Option<u16>,
    /// A new secret; at least 16 characters, no spaces.
    #[serde(default)]
    pub aria2_secret: Option<String>,
    #[serde(default)]
    pub aria2_web_pages: Option<bool>,
    #[serde(default)]
    pub click_n_load: Option<bool>,
    #[serde(default)]
    pub video_subtitles: Option<String>,
    #[serde(default)]
    pub video_auto_subtitles: Option<bool>,
    #[serde(default)]
    pub video_embed_subtitles: Option<bool>,
    #[serde(default)]
    pub video_sponsorblock: Option<bool>,
    /// The whole of it.
    #[serde(default)]
    pub video_default: Option<VideoDefault>,
    #[serde(default)]
    pub video_metadata: Option<bool>,
    /// An empty one for the usual name.
    #[serde(default)]
    pub video_name: Option<String>,
    #[serde(default)]
    pub ytdlp_nightly: Option<bool>,
    /// The cookies file for video sites; an empty path for none.
    #[serde(default)]
    pub video_cookie_file: Option<PathBuf>,
    #[serde(default)]
    pub extract_archives: Option<bool>,
    #[serde(default)]
    pub extract_then_trash: Option<bool>,
    /// All of them: one left out is forgotten.
    #[serde(default)]
    pub archive_passwords: Option<Vec<String>>,
    /// The program to run for each finished download; an empty path for none.
    #[serde(default)]
    pub run_after: Option<PathBuf>,
    #[serde(default)]
    pub run_after_args: Option<Vec<String>>,
    #[serde(default)]
    pub remote_access: Option<bool>,
    #[serde(default)]
    pub remote_port: Option<u16>,
    /// Already hashed (see the service's `remote::hash_password`).
    #[serde(default)]
    pub remote_password_hash: Option<String>,
    /// Every named queue besides *Download Later*, all at once; one left out is deleted (its
    /// downloads move to *Download Later*).
    #[serde(default)]
    pub queues: Option<Vec<QueueDef>>,
    /// Every rule, all at once and in order.
    #[serde(default)]
    pub rules: Option<Vec<crate::rules::Rule>>,
    /// Every feed, all at once; one left out is deleted.
    #[serde(default)]
    pub feeds: Option<Vec<crate::feeds::FeedDef>>,
    /// Every debrid account, all at once; one left out is deleted.
    #[serde(default)]
    pub debrid: Option<Vec<crate::debrid::Account>>,
    #[serde(default)]
    pub browser_cookies: Option<CookiePolicy>,
    #[serde(default)]
    pub pause_when_metered: Option<bool>,
    #[serde(default)]
    pub data_quota_mib: Option<u64>,
    #[serde(default)]
    pub data_quota_per: Option<QuotaPer>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Settings {
        Settings::new(PathBuf::from("/dl"), 8, 4)
    }

    #[test]
    fn a_preset_sets_its_numbers_and_a_number_set_by_hand_makes_it_custom() {
        let mut s = fresh();
        assert_eq!(s.performance, Performance::Balanced);
        s.apply(SettingsPatch { performance: Some(Performance::Light), ..Default::default() }).unwrap();
        assert_eq!((s.connections, s.max_concurrent, s.write_buffer_kib), (4, 2, 64));
        assert_eq!(s.performance, Performance::Light);
        s.apply(SettingsPatch { connections: Some(12), ..Default::default() }).unwrap();
        assert_eq!(s.performance, Performance::Custom);
        assert_eq!(s.connections, 12);
        // A preset and a number in one change: the number is the user's, so it wins.
        s.apply(SettingsPatch { performance: Some(Performance::Maximum), max_concurrent: Some(3), ..Default::default() }).unwrap();
        assert_eq!((s.connections, s.max_concurrent, s.write_buffer_kib, s.performance), (16, 3, 1024, Performance::Custom));
        // Setting a number to what the preset has anyway changes nothing.
        s.apply(SettingsPatch { performance: Some(Performance::Maximum), connections: Some(16), ..Default::default() }).unwrap();
        assert_eq!(s.performance, Performance::Maximum);
        // Custom chosen by hand stays custom, even on a preset's numbers.
        s.apply(SettingsPatch { performance: Some(Performance::Custom), ..Default::default() }).unwrap();
        assert_eq!(s.performance, Performance::Custom);
        assert_eq!(Performance::Custom.torrent_peers(), 100);
        assert_eq!(Performance::Light.torrent_peers(), 40);
    }

    #[test]
    fn numbers_are_kept_in_range() {
        let mut s = fresh();
        s.apply(SettingsPatch {
            write_buffer_kib: Some(1),
            retries: Some(500),
            retry_wait_secs: Some(0),
            idle_timeout_secs: Some(100_000),
            connect_timeout_secs: Some(1),
            connections: Some(99),
            ..Default::default()
        })
        .unwrap();
        assert_eq!((s.write_buffer_kib, s.retries, s.retry_wait_secs, s.idle_timeout_secs, s.connect_timeout_secs, s.connections), (64, 99, 1, 3600, 5, 32));
    }

    #[test]
    fn retries_wait_longer_each_time_up_to_a_minute() {
        let s = fresh();
        let waits: Vec<u64> = (1..=6).map(|a| s.retry_wait(a).as_secs()).collect();
        assert_eq!(waits, [3, 6, 12, 24, 48, 60]);
        assert!(!s.out_of_retries(5) && s.out_of_retries(6));
        let forever = Settings { retries: 0, ..fresh() };
        assert!(!forever.out_of_retries(10_000));
        assert_eq!(forever.retry_wait(u32::MAX).as_secs(), 60, "no overflow on a long outage");
        let slow = Settings { retry_wait_secs: 300, ..fresh() };
        assert_eq!(slow.retry_wait(3).as_secs(), 300, "a first wait over a minute is not cut");
    }

    #[test]
    fn the_password_is_kept_unless_changed_and_never_shown() {
        let mut s = fresh();
        let manual = Proxy { mode: ProxyMode::Manual, kind: ProxyKind::Socks5, host: " proxy.lan ".into(), port: 1080, username: Some("me".into()), password: Some("p@ss:w/rd".into()), ..Default::default() };
        assert!(s.apply(SettingsPatch { proxy: Some(manual.clone()), ..Default::default() }).unwrap().client, "a new proxy needs a new client");
        assert_eq!(s.proxy.url().unwrap(), "socks5h://me:p%40ss%3Aw%2Frd@proxy.lan:1080");
        // The window sends the proxy back as it got it: without the password.
        let (shown, set) = s.proxy.without_password();
        assert!(set && shown.password.is_none());
        assert!(!s.apply(SettingsPatch { proxy: Some(shown.clone()), ..Default::default() }).unwrap().client, "nothing changed");
        assert_eq!(s.proxy.password.as_deref(), Some("p@ss:w/rd"));
        s.apply(SettingsPatch { proxy: Some(Proxy { password: Some(String::new()), ..shown }), ..Default::default() }).unwrap();
        assert_eq!(s.proxy.password, None);
        assert_eq!(s.proxy.url().unwrap(), "socks5h://me@proxy.lan:1080");
    }

    #[test]
    fn a_proxy_that_cannot_work_is_refused_with_a_reason() {
        let mut s = fresh();
        for (host, port, says) in [("", 3128, "server name"), ("http://proxy.lan", 3128, "without http://"), ("proxy.lan", 0, "port")] {
            let p = Proxy { mode: ProxyMode::Manual, host: host.into(), port, ..Default::default() };
            let e = s.apply(SettingsPatch { proxy: Some(p), ..Default::default() }).unwrap_err().to_string();
            assert!(e.contains(says), "{e}");
        }
        assert_eq!(s.proxy, Proxy::default(), "nothing was applied");
    }

    #[test]
    fn each_kind_of_proxy_becomes_the_right_address_for_each_user() {
        let p = Proxy { mode: ProxyMode::Manual, kind: ProxyKind::Http, host: "10.0.0.1".into(), port: 3128, ..Default::default() };
        assert_eq!(p.url().unwrap(), "http://10.0.0.1:3128");
        let page = "https://www.videos.example/watch?v=1";
        assert_eq!(p.for_videos(page).unwrap(), "http://10.0.0.1:3128");
        let only = |site: &str| Proxy { only: vec![site.into()], ..p.clone() }.for_videos(page).unwrap();
        assert_eq!((only("videos.example").as_str(), only("other.example").as_str()), ("http://10.0.0.1:3128", ""), "by the page's site");
        assert_eq!(Proxy { bypass: vec!["*.videos.example".into()], ..p.clone() }.for_videos(page).as_deref(), Some(""));
        assert_eq!(p.for_torrents(), None, "torrents only go through SOCKS5");
        let v6 = Proxy { host: "::1".into(), kind: ProxyKind::Https, ..p.clone() };
        assert_eq!(v6.url().unwrap(), "https://[::1]:3128");
        let socks = Proxy { kind: ProxyKind::Socks5, remote_dns: false, torrents: true, ..p.clone() };
        assert_eq!(socks.url().unwrap(), "socks5://10.0.0.1:3128");
        assert_eq!(socks.for_torrents().unwrap(), "socks5://10.0.0.1:3128");
        let direct = Proxy { mode: ProxyMode::None, ..p.clone() };
        assert_eq!(direct.for_videos(page).as_deref(), Some(""), "yt-dlp's way of saying no proxy");
        assert_eq!(Proxy::default().for_videos(page), None);
        assert_eq!(Proxy { videos: false, ..p.clone() }.for_videos(page), None);
        // Every mode makes a client.
        for mode in [ProxyMode::System, ProxyMode::None, ProxyMode::Manual] {
            let q = Proxy { mode, bypass: vec!["*.lan".into(), "10.0.0.0/8".into(), " ".into()], ..p.clone() };
            q.configure(reqwest::Client::builder()).unwrap().build().unwrap();
        }
    }

    #[test]
    fn settings_from_before_presets_load_with_the_new_defaults() {
        // 0.8 phase 1 wrote exactly these fields.
        let old = r#"{"default_dir":"/home/u/Downloads","connections":8,"max_concurrent":4,"speed_limit":0,"limit_enabled":false,
            "schedule":{"enabled":false,"start":null,"stop":null,"days":[]},"sort_by_category":true,"category_dirs":{},"temp_dir":null,
            "seed_ratio":1.0,"upload_limit":0,"torrent_port":6881,"torrent_dht":true}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        s.normalize();
        assert_eq!(s.performance, Performance::Balanced, "8 and 4 are the balanced preset");
        assert_eq!((s.write_buffer_kib, s.retries, s.retry_wait_secs, s.idle_timeout_secs, s.connect_timeout_secs), (256, 5, 3, 60, 30));
        assert!(s.keep_awake && !s.keep_awake_seeding);
        assert_eq!(s.min_free_space_mib, 200);
        assert_eq!(s.proxy, Proxy::default());
        let tuned: Settings = serde_json::from_str(&old.replace(r#""connections":8"#, r#""connections":16"#)).unwrap();
        let mut tuned = tuned;
        tuned.normalize();
        assert_eq!(tuned.performance, Performance::Custom, "numbers set by hand before presets stay as they were");
        assert_eq!(tuned.connections, 16);
    }
}
