//! The Options dialog's service settings, as edited, and what *Save* sends.
//!
//! Save sends only what the user changed, compared with the settings the dialog was opened
//! with. Sending every field instead meant that a dialog opened while the settings could not be
//! loaded — its fields at their defaults — wrote those defaults over the user's folders, torrent
//! settings and limits on the first Save. Without loaded settings there is nothing to compare
//! with, so the window offers no Save at all.
//!
//! A setting an older service doesn't report is `None` here: the dialog hides it, and Save never
//! sends it, so a 0.8 window works with a 0.7 service and shows only what that one can do.

use crate::model::{Performance, Proxy, ProxyKind, ProxyMode, Settings};
use reidm_core::media::VideoCodec;
use reidm_core::VideoDefault;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// The ranges the service accepts (`reidm_core::Manager::update_settings` clamps to them). A
/// slider narrower than this would quietly lower a value set elsewhere on the next Save.
pub const CONNECTIONS: std::ops::RangeInclusive<usize> = 1..=32;
pub const AT_ONCE: std::ops::RangeInclusive<usize> = 1..=64;

/// What videos come in when nobody chose, and what goes into their files. Read from the service on its own
/// when the dialog opens; `None` from one before 0.31, and then none of it is shown.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Videos {
    #[serde(rename = "video_default")]
    pub quality: VideoDefault,
    #[serde(rename = "video_metadata")]
    pub metadata: bool,
}

impl Videos {
    /// What nearly every phone, TV and editor plays.
    pub fn plays_anywhere() -> VideoDefault {
        VideoDefault { height: 1080, codec: VideoCodec::H264, container: "mp4".into() }
    }

    /// What changed since `base`, for the service.
    pub fn changes(&self, base: &Videos) -> Map<String, Value> {
        let mut m = Map::new();
        if self.quality != base.quality {
            m.insert("video_default".into(), json!(self.quality));
        }
        if self.metadata != base.metadata {
            m.insert("video_metadata".into(), self.metadata.into());
        }
        m
    }
}

/// The write buffer when the service doesn't say (its default).
const BUFFER_DEFAULT: u32 = 256;

/// The three knobs a performance preset sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Knobs {
    pub connections: usize,
    pub at_once: usize,
    pub buffer_kib: u32,
}

impl Performance {
    pub const PRESETS: [Performance; 3] = [Performance::Light, Performance::Balanced, Performance::Maximum];

    pub fn label(self) -> &'static str {
        match self {
            Performance::Light => "Light",
            Performance::Balanced => "Balanced",
            Performance::Maximum => "Maximum",
            Performance::Custom => "Custom",
        }
    }

    pub fn caption(self) -> &'static str {
        match self {
            Performance::Light => "Few connections and two downloads at a time. For a slow computer, a shared connection, or a metered one.",
            Performance::Balanced => "Fast on most connections without crowding out the rest of what you do online.",
            Performance::Maximum => "Many connections and eight downloads at a time. For a fast line that one connection can't fill.",
            Performance::Custom => "Set by hand in Advanced settings. Pick a preset to go back to it.",
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Performance::Light => "light",
            Performance::Balanced => "balanced",
            Performance::Maximum => "maximum",
            Performance::Custom => "custom",
        }
    }
}

/// The proxy as edited. The password is write-only: the service only says whether one is set,
/// so the field starts empty, and an empty field keeps the saved password.
#[derive(Clone, Debug, PartialEq)]
pub struct ProxyForm {
    pub mode: ProxyMode,
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// A new password, typed here. Empty keeps the one saved.
    pub password: String,
    /// The service has a password saved, and the user hasn't asked to forget it.
    pub password_set: bool,
    /// One pattern per line (or comma-separated): `*.lan`, `10.0.0.0/8`.
    pub bypass: String,
    /// The only sites to use it for, one a line; empty for all. `None` from a service that can't.
    pub only: Option<String>,
    pub remote_dns: bool,
    pub torrents: bool,
    pub videos: bool,
}

impl ProxyForm {
    pub fn from_proxy(p: &Proxy) -> ProxyForm {
        ProxyForm {
            mode: p.mode,
            kind: p.kind.unwrap_or_default(),
            host: p.host.clone().unwrap_or_default(),
            port: p.port.unwrap_or(0),
            username: p.username.clone().unwrap_or_default(),
            password: String::new(),
            password_set: p.password_set,
            bypass: p.bypass.join("\n"),
            only: p.only.as_ref().map(|l| l.join("\n")),
            remote_dns: p.remote_dns.unwrap_or(true),
            torrents: p.torrents.unwrap_or(false),
            videos: p.videos.unwrap_or(true),
        }
    }

    /// Accept an address pasted whole: `socks5://proxy.lan:1080` sets the type, the host and
    /// the port at once.
    pub fn tidy_host(&mut self) {
        let mut h = self.host.trim().to_string();
        if let Some((scheme, rest)) = h.split_once("://") {
            match scheme.to_ascii_lowercase().as_str() {
                "http" => self.kind = ProxyKind::Http,
                "https" => self.kind = ProxyKind::Https,
                "socks5" | "socks5h" | "socks" => self.kind = ProxyKind::Socks5,
                _ => {}
            }
            h = rest.to_string();
        }
        let h = h.trim_end_matches('/').to_string();
        // `host:port`, but not a bare IPv6 address.
        let split = match h.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && !host.contains(':') || host.ends_with(']') => port.parse::<u16>().ok().map(|p| (host.to_string(), p)),
            _ => None,
        };
        match split {
            Some((host, port)) => {
                self.host = host;
                self.port = port;
            }
            None => self.host = h,
        }
    }

    /// The bypass list as the service takes it.
    pub fn bypass_list(&self) -> Vec<String> {
        self.bypass.split(['\n', ',']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
    }

    /// What stops this proxy from being saved, in words for the user. The address is judged as
    /// Save will send it, after `tidy_host`, so a pasted `socks5://host:1080` isn't an error.
    pub fn problem(&self) -> Option<&'static str> {
        if self.mode != ProxyMode::Manual {
            return None;
        }
        let mut tidy = self.clone();
        tidy.tidy_host();
        let host = tidy.host.trim();
        if host.is_empty() {
            Some("Enter the proxy's address, or choose another proxy setting.")
        } else if !host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c)) {
            Some("The proxy's address is a name or an IP address only, like proxy.example.com, without a path or spaces.")
        } else if tidy.port == 0 {
            Some("Enter the proxy's port.")
        } else {
            None
        }
    }

    /// The `proxy` object for `POST /api/settings`. The whole object goes, as the service
    /// replaces it whole; the password only when one was typed, or as empty to forget it.
    fn patch(&self, base: &ProxyForm) -> Value {
        let username = self.username.trim();
        let mut v = json!({
            "mode": self.mode,
            "kind": self.kind,
            "host": self.host.trim(),
            "port": self.port,
            "username": (!username.is_empty()).then_some(username),
            "bypass": self.bypass_list(),
            "remote_dns": self.remote_dns,
            "torrents": self.torrents,
            "videos": self.videos,
        });
        if let Some(only) = &self.only {
            v["only"] = only.split(['\n', ',', ' ']).map(str::trim).filter(|s| !s.is_empty()).collect();
        }
        if !self.password.is_empty() {
            v["password"] = self.password.clone().into();
        } else if base.password_set && !self.password_set {
            v["password"] = "".into();
        }
        v
    }
}

/// A category of the user's own, as edited: see [`reidm_core::category::OwnCategory`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OwnForm {
    pub name: String,
    /// `step, iges`.
    pub types: String,
    pub folder: String,
}

impl OwnForm {
    fn blank(&self) -> bool {
        [&self.name, &self.types, &self.folder].iter().all(|s| s.trim().is_empty())
    }
}

/// A rule being written: see [`reidm_core::rules::Rule`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleForm {
    pub site: String,
    pub name: String,
    /// A folder, or the name of a category.
    pub folder: String,
    pub queue: Option<u32>,
}

impl RuleForm {
    fn blank(&self) -> bool {
        [&self.site, &self.name, &self.folder].iter().all(|s| s.trim().is_empty()) && self.queue.is_none()
    }
}

/// One of the site logins as edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignInForm {
    pub site: String,
    pub user: String,
    /// As typed; empty keeps the one saved.
    pub password: String,
    /// The site and user the service has a password for. It is no other's.
    saved: Option<(String, String)>,
}

impl SignInForm {
    fn blank(&self) -> bool {
        [&self.site, &self.user, &self.password].iter().all(|s| s.trim().is_empty())
    }

    pub fn has_saved(&self) -> bool {
        self.saved.as_ref().is_some_and(|(s, u)| s == self.site.trim() && u == self.user.trim())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OptionsForm {
    pub dir: String,
    pub conn: usize,
    pub max: usize,
    pub sort: bool,
    /// Category name and its folder, as edited; empty is its default.
    pub folders: Vec<(&'static str, String)>,
    pub temp: String,
    /// Seed until this ratio; 0 not at all, below 0 forever.
    pub seed: f64,
    /// Upload limit in KB/s; 0 none.
    pub up_kb: u64,
    pub port: u16,
    pub dht: bool,
    /// The folder watched for `.torrent` files; empty for none.
    pub watch_dir: Option<String>,
    /// Names of torrents' files to leave out, one pattern a line.
    pub leave_out: Option<String>,
    pub limit_on: bool,
    /// The total speed limit in KB/s, kept while the limiter is off.
    pub limit_kb: u64,
    /// The performance preset, when the service has them: as loaded, then as chosen here, or
    /// worked out again when a knob it sets is changed by hand.
    pub performance: Option<Performance>,
    /// What each preset sets, from the service.
    pub profiles: Vec<(Performance, Knobs)>,
    pub buffer_kib: Option<u32>,
    pub retries: Option<u32>,
    pub retry_wait: Option<u32>,
    pub idle_timeout: Option<u32>,
    pub connect_timeout: Option<u32>,
    pub min_free_mib: Option<u64>,
    pub user_agent: Option<String>,
    pub sign_ins: Option<Vec<SignInForm>>,
    pub rules: Option<Vec<RuleForm>>,
    /// The user's categories, and what is added to reIDM's; `None` from a service that knows none.
    pub own: Option<Vec<OwnForm>>,
    pub further: Option<Vec<(&'static str, String)>>,
    pub retry_failed: Option<bool>,
    pub continue_at_start: Option<bool>,
    pub keep_awake: Option<bool>,
    pub keep_awake_seeding: Option<bool>,
    pub other_extensions: Option<bool>,
    pub aria2_rpc: Option<bool>,
    pub aria2_port: Option<u16>,
    pub aria2_web_pages: Option<bool>,
    pub click_n_load: Option<bool>,
    pub video_subtitles: Option<String>,
    pub video_auto_subtitles: Option<bool>,
    pub video_embed_subtitles: Option<bool>,
    pub video_sponsorblock: Option<bool>,
    pub video_cookie_file: Option<String>,
    pub extract_archives: Option<bool>,
    pub keep_server_date: Option<bool>,
    pub mark_downloads: Option<bool>,
    pub keep_statistics: Option<bool>,
    pub forget_finished_after_days: Option<u32>,
    pub remote_access: Option<bool>,
    pub remote_port: Option<u16>,
    pub pause_when_metered: Option<bool>,
    pub quota_mib: Option<u64>,
    /// The quota counts per month, not per day.
    pub quota_monthly: Option<bool>,
    /// The sites whose cookies may be used, comma-separated; empty for every site.
    pub cookie_sites: Option<String>,
    /// … every site but those.
    pub cookie_except: Option<bool>,
    pub proxy: Option<ProxyForm>,
    /// Settings that are one value and nothing else (see [`MORE`]), those the service has.
    pub more: BTreeMap<&'static str, More>,
    /// The certificates allowed for a server, as the service has them, when it can.
    pub certificates: Option<Vec<Value>>,
    /// An archive password to save with those there are, when the service keeps any.
    pub new_archive_password: Option<String>,
    /// Forget the saved archive passwords; `None` when there are none.
    pub forget_archive_passwords: Option<bool>,
}

/// The settings kept in [`OptionsForm::more`], by their name in the API. A flag, a number, a line of
/// text, or a list of lines.
pub const MORE: &[&str] = &["torrents", "torrent_dir", "torrent_trackers", "extract_then_trash", "if_exists", "run_after", "run_after_args", "seed_hours", "seed_idle_minutes", "video_name", "ytdlp_nightly"];

/// One of [`MORE`]'s values, as edited.
#[derive(Clone, Debug, PartialEq)]
pub struct More {
    pub value: AdvValue,
    /// The service has a list of texts; here they are one a line.
    list: bool,
}

impl More {
    fn read(v: &Value) -> Option<More> {
        let of = |value| Some(More { value, list: false });
        match v {
            Value::Bool(b) => of(AdvValue::Flag(*b)),
            Value::Number(n) => of(AdvValue::Num(n.as_u64()?)),
            Value::String(s) => of(AdvValue::Text(s.clone())),
            Value::Array(l) => Some(More { value: AdvValue::Text(l.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")), list: true }),
            _ => None,
        }
    }

    fn wire(&self) -> Value {
        match &self.value {
            AdvValue::Flag(b) => (*b).into(),
            AdvValue::Num(n) => (*n).into(),
            AdvValue::Text(t) if self.list => t.lines().map(str::trim).filter(|l| !l.is_empty()).collect(),
            AdvValue::Text(t) => t.trim().into(),
        }
    }
}

impl OptionsForm {
    pub fn from_settings(s: &Settings) -> OptionsForm {
        OptionsForm {
            dir: s.default_dir.clone(),
            conn: s.connections.clamp(*CONNECTIONS.start(), *CONNECTIONS.end()),
            max: s.max_concurrent.clamp(*AT_ONCE.start(), *AT_ONCE.end()),
            sort: s.folders.sort,
            // Only the folders the user chose are shown filled in; the rest follow the
            // download folder, and show it greyed as their hint.
            folders: reidm_core::category::ALL
                .iter()
                .map(|c| (c.name(), if s.folders.custom.iter().any(|n| n == c.name()) { s.folders.dirs.get(c.name()).cloned().unwrap_or_default() } else { String::new() }))
                .collect(),
            temp: if s.folders.temp_custom { s.folders.temp_dir.clone() } else { String::new() },
            seed: s.seed_ratio,
            up_kb: s.upload_limit / 1024,
            port: s.torrent_port,
            dht: s.torrent_dht,
            watch_dir: s.torrent_watch_dir.clone(),
            leave_out: s.torrent_leave_out.as_ref().map(|l| l.join("\n")),
            limit_on: s.limit_enabled,
            // With no rate chosen yet, offer 1 MB/s rather than a limit of nothing.
            limit_kb: if s.speed_limit >= 1024 { s.speed_limit / 1024 } else { 1024 },
            profiles: Performance::PRESETS
                .into_iter()
                .filter_map(|p| {
                    let pr = s.profiles.get(p.wire())?;
                    Some((p, Knobs { connections: pr.connections, at_once: pr.max_concurrent, buffer_kib: pr.write_buffer_kib }))
                })
                .collect(),
            // Presets need the service's table too: without it there is nothing to choose from.
            performance: s.performance.filter(|_| Performance::PRESETS.iter().all(|p| s.profiles.contains_key(p.wire()))),
            buffer_kib: s.write_buffer_kib,
            retries: s.retries,
            retry_wait: s.retry_wait_secs,
            idle_timeout: s.idle_timeout_secs,
            connect_timeout: s.connect_timeout_secs,
            min_free_mib: s.min_free_space_mib,
            user_agent: s.user_agent.clone(),
            rules: s.rules.as_ref().map(|l| l.iter().map(|r| RuleForm { site: r.site.clone(), name: r.name.clone(), folder: r.folder.as_ref().map(|f| f.display().to_string()).or_else(|| r.category.clone()).unwrap_or_default(), queue: r.queue }).collect()),
            own: s.categories.as_ref().map(|l| l.iter().map(|c| OwnForm { name: c.name.clone(), types: c.extensions.join(", "), folder: c.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_default() }).collect()),
            further: s.category_types.as_ref().map(|t| reidm_core::category::ALL.iter().filter(|c| **c != reidm_core::Category::General).map(|c| (c.name(), t.get(c.name()).map(|l| l.join(", ")).unwrap_or_default())).collect()),
            sign_ins: s.sign_ins.as_ref().map(|l| l.iter().map(|a| SignInForm { site: a.site.clone(), user: a.user.clone(), password: String::new(), saved: Some((a.site.clone(), a.user.clone())) }).collect()),
            retry_failed: s.retry_failed,
            continue_at_start: s.continue_at_start,
            keep_awake: s.keep_awake,
            keep_awake_seeding: s.keep_awake_seeding,
            other_extensions: s.other_extensions,
            aria2_rpc: s.aria2_rpc,
            aria2_port: s.aria2_port,
            aria2_web_pages: s.aria2_web_pages,
            click_n_load: s.click_n_load,
            video_subtitles: s.video_subtitles.clone(),
            video_auto_subtitles: s.video_auto_subtitles,
            video_embed_subtitles: s.video_embed_subtitles,
            video_sponsorblock: s.video_sponsorblock,
            video_cookie_file: s.video_cookie_file.clone(),
            extract_archives: s.extract_archives,
            keep_server_date: s.keep_server_date,
            mark_downloads: s.mark_downloads,
            keep_statistics: s.keep_statistics,
            forget_finished_after_days: s.forget_finished_after_days,
            remote_access: s.remote_access,
            remote_port: s.remote_port,
            pause_when_metered: s.pause_when_metered,
            quota_mib: s.data_quota_mib,
            quota_monthly: s.data_quota_per.map(|p| p == reidm_core::QuotaPer::Month),
            cookie_sites: s.browser_cookies.as_ref().map(|c| c.sites.join(", ")),
            cookie_except: s.browser_cookies.as_ref().map(|c| c.mode == reidm_core::CookieMode::Except),
            proxy: s.proxy.as_ref().map(ProxyForm::from_proxy),
            more: MORE.iter().filter_map(|k| Some((*k, More::read(s.rest.get(*k)?)?))).collect(),
            certificates: s.rest.get("allowed_certificates").and_then(Value::as_array).cloned(),
            new_archive_password: s.rest.get("archive_passwords").map(|_| String::new()),
            forget_archive_passwords: s.rest.get("archive_passwords").and_then(Value::as_u64).filter(|n| *n > 0).map(|_| false),
        }
    }

    fn knobs(&self) -> Knobs {
        Knobs { connections: self.conn, at_once: self.max, buffer_kib: self.buffer_kib.unwrap_or(BUFFER_DEFAULT) }
    }

    /// The preset, when the service has them.
    pub fn performance(&self) -> Option<Performance> {
        self.performance
    }

    /// Choose a preset: its knobs too, so Advanced shows what it means.
    pub fn set_performance(&mut self, p: Performance) {
        self.performance = self.performance.map(|_| p);
        if let Some((_, k)) = self.profiles.iter().find(|(q, _)| *q == p) {
            self.conn = k.connections;
            self.max = k.at_once;
            if self.buffer_kib.is_some() {
                self.buffer_kib = Some(k.buffer_kib);
            }
        }
    }

    /// A knob a preset sets was changed by hand: the preset is whichever one the knobs now
    /// match, or `Custom`.
    pub fn knob_changed(&mut self) {
        if self.performance.is_some() {
            let k = self.knobs();
            self.performance = Some(self.profiles.iter().find(|(_, pk)| *pk == k).map(|(p, _)| *p).unwrap_or(Performance::Custom));
        }
    }

    /// The value of one of [`MORE`]; `None` from a service that doesn't have it.
    pub fn more(&self, key: &str) -> Option<AdvValue> {
        self.more.get(key).map(|m| m.value.clone())
    }

    pub fn set_more(&mut self, key: &str, v: AdvValue) {
        if let Some(m) = self.more.get_mut(key) {
            m.value = v;
        }
    }

    /// The text of one of [`MORE`], to edit in place.
    pub fn more_text(&mut self, key: &str) -> Option<&mut String> {
        match self.more.get_mut(key) {
            Some(More { value: AdvValue::Text(t), .. }) => Some(t),
            _ => None,
        }
    }

    /// What stops Save, in words for the user.
    pub fn problem(&self) -> Option<&'static str> {
        let half = |s: &SignInForm| !s.blank() && (s.site.trim().is_empty() || s.user.trim().is_empty() || s.password.is_empty() && !s.has_saved());
        let logins = self.sign_ins.iter().flatten().any(half).then_some("A site login needs the site, a user name and a password (again, when the site or the name changes).");
        let aimless = |r: &RuleForm| !r.blank() && r.site.trim().is_empty() && r.name.trim().is_empty();
        let rules = self.rules.iter().flatten().any(aimless).then_some("A rule in Folders needs a site or a name to go by.");
        let nameless = self.own.iter().flatten().any(|c| !c.blank() && c.name.trim().is_empty()).then_some("A category in Folders needs a name.");
        self.proxy.as_ref().and_then(ProxyForm::problem).or(logins).or(rules).or(nameless)
    }

    /// The names a rule can send downloads to: reIDM's categories, and the user's as they are being edited.
    pub fn category_names(&self) -> Vec<String> {
        let own = self.own.iter().flatten().map(|c| c.name.trim().to_string()).filter(|n| !n.is_empty());
        reidm_core::category::ALL.iter().map(|c| c.name().to_string()).chain(own).collect()
    }

    /// A category got another name: the rules that send downloads there follow.
    pub fn renamed(&mut self, old: &str, new: &str) {
        // On the way to another name it may be that of one of reIDM's, whose rules are not its own.
        if reidm_core::category::ALL.iter().any(|c| c.name() == old.trim()) {
            return;
        }
        for r in self.rules.iter_mut().flatten().filter(|r| !old.trim().is_empty() && r.folder.trim() == old.trim()) {
            r.folder = new.to_string();
        }
    }

    /// The settings patch for `POST /api/settings`: the fields that differ from `base`, the
    /// settings as loaded. Empty when nothing changed.
    pub fn changes(&self, base: &OptionsForm) -> Map<String, Value> {
        let mut m = Map::new();
        let mut put = |k: &str, changed: bool, v: Value| {
            if changed {
                m.insert(k.into(), v);
            }
        };
        put("default_dir", self.dir.trim() != base.dir.trim(), self.dir.trim().into());
        // A preset sets its own knobs, and a knob sent with it would win over it: so a preset
        // goes alone, and changed knobs go only when they are the user's own (`custom`).
        let preset = self.performance.filter(|p| *p != Performance::Custom && self.performance != base.performance);
        let knobs = preset.is_none();
        put("performance", self.performance != base.performance, self.performance.map(Performance::wire).into());
        put("connections", knobs && self.conn != base.conn, self.conn.into());
        put("max_concurrent", knobs && self.max != base.max, self.max.into());
        put("sort_by_category", self.sort != base.sort, self.sort.into());
        // The service takes the folders as a whole ("replaces every choice"), so a change to any
        // one sends all of them.
        let trimmed = |f: &[(&str, String)]| f.iter().map(|(n, d)| (n.to_string(), d.trim().to_string())).collect::<Vec<_>>();
        let dirs: Map<String, Value> = trimmed(&self.folders).into_iter().filter(|(_, d)| !d.is_empty()).map(|(n, d)| (n, d.into())).collect();
        put("category_dirs", trimmed(&self.folders) != trimmed(&base.folders), dirs.into());
        put("temp_dir", self.temp.trim() != base.temp.trim(), self.temp.trim().into());
        put("seed_ratio", self.seed != base.seed, self.seed.into());
        put("upload_limit", self.up_kb != base.up_kb, (self.up_kb * 1024).into());
        put("torrent_port", self.port != base.port, self.port.into());
        put("torrent_dht", self.dht != base.dht, self.dht.into());
        let trim = |v: &Option<String>| v.as_deref().map(str::trim).map(String::from);
        put("torrent_watch_dir", self.watch_dir.is_some() && trim(&self.watch_dir) != trim(&base.watch_dir), trim(&self.watch_dir).unwrap_or_default().into());
        let patterns = |v: &Option<String>| v.as_deref().unwrap_or("").lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect::<Vec<_>>();
        put("torrent_leave_out", self.leave_out.is_some() && patterns(&self.leave_out) != patterns(&base.leave_out), patterns(&self.leave_out).into());
        // Both or neither: turning the limiter on must carry the rate shown, which may be the
        // suggested 1 MB/s rather than anything the service has (a limit of 0 limits nothing).
        let limit = self.limit_on != base.limit_on || self.limit_kb != base.limit_kb;
        put("limit_enabled", limit, self.limit_on.into());
        put("speed_limit", limit, (self.limit_kb * 1024).into());
        let opt = |a: Option<u64>, b: Option<u64>| a.is_some() && a != b;
        let n = |v: Option<u32>| v.map(u64::from);
        put("write_buffer_kib", knobs && opt(n(self.buffer_kib), n(base.buffer_kib)), self.buffer_kib.into());
        put("retries", opt(n(self.retries), n(base.retries)), self.retries.into());
        put("retry_wait_secs", opt(n(self.retry_wait), n(base.retry_wait)), self.retry_wait.into());
        put("idle_timeout_secs", opt(n(self.idle_timeout), n(base.idle_timeout)), self.idle_timeout.into());
        put("connect_timeout_secs", opt(n(self.connect_timeout), n(base.connect_timeout)), self.connect_timeout.into());
        put("min_free_space_mib", opt(self.min_free_mib, base.min_free_mib), self.min_free_mib.into());
        put("continue_at_start", self.continue_at_start.is_some() && self.continue_at_start != base.continue_at_start, self.continue_at_start.into());
        put("retry_failed", self.retry_failed.is_some() && self.retry_failed != base.retry_failed, self.retry_failed.into());
        put("user_agent", self.user_agent.is_some() && trim(&self.user_agent) != trim(&base.user_agent), trim(&self.user_agent).unwrap_or_default().into());
        if let Some(list) = self.sign_ins.as_ref().filter(|_| self.sign_ins != base.sign_ins) {
            let list: Vec<Value> = list
                .iter()
                .filter(|s| !s.blank())
                .map(|s| {
                    let mut v = serde_json::json!({ "site": s.site.trim(), "user": s.user.trim() });
                    if !s.password.is_empty() {
                        v["password"] = s.password.clone().into();
                    }
                    v
                })
                .collect();
            put("sign_ins", true, list.into());
        }
        if let Some(list) = self.own.as_ref().filter(|_| self.own != base.own) {
            let own = |c: &OwnForm| serde_json::json!({ "name": c.name.trim(), "extensions": reidm_core::category::extensions_typed(&c.types), "folder": Some(c.folder.trim()).filter(|f| !f.is_empty()) });
            put("categories", true, list.iter().filter(|c| !c.blank()).map(own).collect());
        }
        if let Some(list) = self.further.as_ref().filter(|_| self.further != base.further) {
            let types: Map<String, Value> = list.iter().map(|(n, t)| (n.to_string(), reidm_core::category::extensions_typed(t).into())).collect();
            put("category_types", true, types.into());
        }
        if let Some(list) = self.rules.as_ref().filter(|_| self.rules != base.rules) {
            let categories = if self.own.is_some() { self.category_names() } else { Vec::new() };
            let rule = |r: &RuleForm| {
                let category = categories.iter().find(|c| c.eq_ignore_ascii_case(r.folder.trim()));
                let mut v = serde_json::json!({ "site": r.site.trim(), "name": r.name.trim(), "folder": Some(r.folder.trim()).filter(|f| !f.is_empty() && category.is_none()), "queue": r.queue });
                if let Some(c) = category {
                    v["category"] = c.clone().into();
                }
                v
            };
            put("rules", true, list.iter().filter(|r| !r.blank()).map(rule).collect());
        }
        put("keep_awake", self.keep_awake.is_some() && self.keep_awake != base.keep_awake, self.keep_awake.into());
        put("keep_awake_seeding", self.keep_awake_seeding.is_some() && self.keep_awake_seeding != base.keep_awake_seeding, self.keep_awake_seeding.into());
        put("other_extensions", self.other_extensions.is_some() && self.other_extensions != base.other_extensions, self.other_extensions.into());
        put("aria2_rpc", self.aria2_rpc.is_some() && self.aria2_rpc != base.aria2_rpc, self.aria2_rpc.into());
        put("aria2_port", self.aria2_port.is_some() && self.aria2_port != base.aria2_port, self.aria2_port.into());
        put("aria2_web_pages", self.aria2_web_pages.is_some() && self.aria2_web_pages != base.aria2_web_pages, self.aria2_web_pages.into());
        put("click_n_load", self.click_n_load.is_some() && self.click_n_load != base.click_n_load, self.click_n_load.into());
        put("video_subtitles", self.video_subtitles.is_some() && self.video_subtitles != base.video_subtitles, self.video_subtitles.clone().into());
        put("video_auto_subtitles", self.video_auto_subtitles.is_some() && self.video_auto_subtitles != base.video_auto_subtitles, self.video_auto_subtitles.into());
        put("video_embed_subtitles", self.video_embed_subtitles.is_some() && self.video_embed_subtitles != base.video_embed_subtitles, self.video_embed_subtitles.into());
        put("video_sponsorblock", self.video_sponsorblock.is_some() && self.video_sponsorblock != base.video_sponsorblock, self.video_sponsorblock.into());
        let trimmed = |v: &Option<String>| v.as_deref().map(str::trim).map(String::from);
        put("video_cookie_file", self.video_cookie_file.is_some() && trimmed(&self.video_cookie_file) != trimmed(&base.video_cookie_file), trimmed(&self.video_cookie_file).unwrap_or_default().into());
        put("extract_archives", self.extract_archives.is_some() && self.extract_archives != base.extract_archives, self.extract_archives.into());
        put("keep_server_date", self.keep_server_date.is_some() && self.keep_server_date != base.keep_server_date, self.keep_server_date.into());
        put("mark_downloads", self.mark_downloads.is_some() && self.mark_downloads != base.mark_downloads, self.mark_downloads.into());
        put("keep_statistics", self.keep_statistics.is_some() && self.keep_statistics != base.keep_statistics, self.keep_statistics.into());
        put("forget_finished_after_days", self.forget_finished_after_days.is_some() && self.forget_finished_after_days != base.forget_finished_after_days, self.forget_finished_after_days.into());
        put("remote_access", self.remote_access.is_some() && self.remote_access != base.remote_access, self.remote_access.into());
        put("remote_port", self.remote_port.is_some() && self.remote_port != base.remote_port, self.remote_port.into());
        put("pause_when_metered", self.pause_when_metered.is_some() && self.pause_when_metered != base.pause_when_metered, self.pause_when_metered.into());
        put("data_quota_mib", opt(self.quota_mib, base.quota_mib), self.quota_mib.into());
        put("data_quota_per", self.quota_monthly.is_some() && self.quota_monthly != base.quota_monthly, (if self.quota_monthly == Some(true) { "month" } else { "day" }).into());
        if self.cookie_sites.is_some() && (self.cookie_sites != base.cookie_sites || self.cookie_except != base.cookie_except) {
            let sites: Vec<String> = self.cookie_sites.as_deref().unwrap_or("").split([',', ' ', '\n']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let mode = match (sites.is_empty(), self.cookie_except == Some(true)) {
                (true, _) => "all",
                (false, true) => "except",
                (false, false) => "only",
            };
            put("browser_cookies", true, serde_json::json!({ "mode": mode, "sites": sites }));
        }
        if let (Some(p), Some(b)) = (&self.proxy, &base.proxy) {
            put("proxy", p != b, p.patch(b));
        }
        for (k, v) in &self.more {
            put(k, base.more.get(k).is_some_and(|b| b.wire() != v.wire()), v.wire());
        }
        put("allowed_certificates", self.certificates.is_some() && self.certificates != base.certificates, self.certificates.clone().into());
        put("archive_passwords_forget", self.forget_archive_passwords == Some(true), true.into());
        if let Some(p) = self.new_archive_password.as_deref().filter(|p| !p.is_empty()) {
            put("archive_passwords_add", true, vec![p].into());
        }
        m
    }
}

/// What one row of the *Advanced* grid holds.
#[derive(Clone, Debug, PartialEq)]
pub enum AdvValue {
    Num(u64),
    Flag(bool),
    Text(String),
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Num { min: u64, max: u64, default: u64 },
    Flag { default: bool },
    /// One of these: the service's word for it, and the user's. The first is the default.
    Choice(&'static [(&'static str, &'static str)]),
    /// A short line of text; `hint` shows while it is empty.
    Text { default: &'static str, hint: &'static str },
}

/// One row of the *Advanced* grid: a name, its value, a unit and a reset to the default. A row
/// whose setting the service doesn't report isn't shown.
pub struct Advanced {
    /// The settings field, for tests and egui ids.
    pub key: &'static str,
    /// What it does, with "requires restart" when it only applies once reIDM starts again. At
    /// most about 50 characters: the grid's first column has a fixed width.
    pub label: &'static str,
    pub unit: &'static str,
    /// One sentence more, shown on hover.
    pub hint: &'static str,
    pub kind: Kind,
    get: fn(&OptionsForm) -> Option<AdvValue>,
    set: fn(&mut OptionsForm, AdvValue),
    /// Whether the row applies right now (the proxy's switches only with a manual proxy).
    applies: fn(&OptionsForm) -> bool,
}

impl Advanced {
    pub fn get(&self, f: &OptionsForm) -> Option<AdvValue> {
        (self.get)(f)
    }

    pub fn set(&self, f: &mut OptionsForm, v: AdvValue) {
        (self.set)(f, v)
    }

    pub fn applies(&self, f: &OptionsForm) -> bool {
        (self.applies)(f)
    }

    pub fn default(&self) -> AdvValue {
        match self.kind {
            Kind::Num { default, .. } => AdvValue::Num(default),
            Kind::Flag { default } => AdvValue::Flag(default),
            Kind::Choice(of) => AdvValue::Text(of[0].0.to_string()),
            Kind::Text { default, .. } => AdvValue::Text(default.to_string()),
        }
    }

    pub fn is_default(&self, f: &OptionsForm) -> bool {
        self.get(f).is_none_or(|v| v == self.default())
    }
}

fn num(v: AdvValue) -> u64 {
    match v {
        AdvValue::Num(n) => n,
        AdvValue::Flag(b) => b as u64,
        AdvValue::Text(t) => t.trim().parse().unwrap_or(0),
    }
}

fn text(v: AdvValue) -> String {
    match v {
        AdvValue::Text(t) => t,
        AdvValue::Num(n) => n.to_string(),
        AdvValue::Flag(b) => b.to_string(),
    }
}

fn flag(v: AdvValue) -> bool {
    match v {
        AdvValue::Flag(b) => b,
        AdvValue::Num(n) => n != 0,
        AdvValue::Text(t) => !t.trim().is_empty(),
    }
}

fn always(_: &OptionsForm) -> bool {
    true
}

fn manual_proxy(f: &OptionsForm) -> bool {
    f.proxy.as_ref().is_some_and(|p| p.mode == ProxyMode::Manual)
}

/// Every row of the *Advanced* grid, in the order shown. The defaults and ranges are the
/// service's (`docs/design/0.8-phase2.md`).
pub const ADVANCED: &[Advanced] = &[
    Advanced {
        key: "connections",
        label: "Connections per download",
        unit: "",
        hint: "When a connection finishes early it takes over half of the slowest one's remaining part, so more connections rarely hurt. Part of the performance preset.",
        kind: Kind::Num { min: 1, max: 32, default: 8 },
        get: |f| Some(AdvValue::Num(f.conn as u64)),
        set: |f, v| {
            f.conn = num(v) as usize;
            f.knob_changed();
        },
        applies: always,
    },
    Advanced {
        key: "write_buffer_kib",
        label: "Memory per connection before writing to disk",
        unit: "KiB",
        hint: "Bigger means fewer, larger writes: easier on a hard disk, harder on a computer short of memory. Part of the performance preset.",
        kind: Kind::Num { min: 64, max: 4096, default: 256 },
        get: |f| f.buffer_kib.map(|v| AdvValue::Num(v.into())),
        set: |f, v| {
            f.buffer_kib = Some(num(v) as u32);
            f.knob_changed();
        },
        applies: always,
    },
    Advanced {
        key: "retries",
        label: "Retries per connection without progress",
        unit: "times (0 = forever)",
        hint: "A connection that gets data starts counting again from zero.",
        kind: Kind::Num { min: 0, max: 99, default: 5 },
        get: |f| f.retries.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.retries = Some(num(v) as u32),
        applies: always,
    },
    Advanced {
        key: "retry_wait_secs",
        label: "First wait between retries (then doubles)",
        unit: "s",
        hint: "How long to wait before trying a failed connection again. Each further wait is twice as long, up to a minute.",
        kind: Kind::Num { min: 1, max: 600, default: 3 },
        get: |f| f.retry_wait.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.retry_wait = Some(num(v) as u32),
        applies: always,
    },
    Advanced {
        key: "idle_timeout_secs",
        label: "Retry a connection that sends nothing for",
        unit: "s",
        hint: "Then it is retried, so a server that stalls doesn't hold a download up for ever.",
        kind: Kind::Num { min: 10, max: 3600, default: 60 },
        get: |f| f.idle_timeout.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.idle_timeout = Some(num(v) as u32),
        applies: always,
    },
    Advanced {
        key: "connect_timeout_secs",
        label: "Give up on a server that doesn't answer after",
        unit: "s",
        hint: "How long to wait for a server to accept a connection.",
        kind: Kind::Num { min: 5, max: 300, default: 30 },
        get: |f| f.connect_timeout.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.connect_timeout = Some(num(v) as u32),
        applies: always,
    },
    Advanced {
        key: "min_free_space_mib",
        label: "Pause downloads when the disk has less free than",
        unit: "MiB",
        hint: "It resumes by itself when there is room again, instead of failing half-way with a full disk.",
        kind: Kind::Num { min: 0, max: 1_048_576, default: 200 },
        get: |f| f.min_free_mib.map(AdvValue::Num),
        set: |f, v| f.min_free_mib = Some(num(v)),
        applies: always,
    },
    Advanced {
        key: "if_exists",
        label: "When a file of that name is there already",
        unit: "",
        hint: "Ask: the download goes on meanwhile, under a name with a number, and the window asks. Replace: the old file goes once the new one is whole and its checksum right, and not if it was changed since. Mind that any page can offer a file under a name you have. Not for videos and torrents, which are always numbered.",
        kind: Kind::Choice(&[("number", "Number the new one"), ("ask", "Ask"), ("replace", "Replace the old one")]),
        get: |f| f.more("if_exists"),
        set: |f, v| f.set_more("if_exists", v),
        applies: always,
    },
    Advanced {
        key: "forget_finished_after_days",
        label: "Take finished downloads off the list after",
        unit: "days (0 = never)",
        hint: "Only the entries in the list: the files stay. Torrents still sharing, and downloads that failed, stay in the list too. An address added again after that is downloaded again, since reIDM no longer knows it.",
        kind: Kind::Num { min: 0, max: 3650, default: 0 },
        get: |f| f.forget_finished_after_days.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.forget_finished_after_days = Some(num(v) as u32),
        applies: always,
    },
    Advanced {
        key: "continue_at_start",
        label: "Carry on with downloads when reIDM starts",
        unit: "",
        hint: "What was running or waiting when the computer or reIDM was shut down goes on by itself. What you paused stays paused, and a queue keeps to its schedule.",
        kind: Kind::Flag { default: true },
        get: |f| f.continue_at_start.map(AdvValue::Flag),
        set: |f, v| f.continue_at_start = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "retry_failed",
        label: "Try downloads that failed again later",
        unit: "",
        hint: "A busy server, or a connection that was down: reIDM starts the download again after 1, 5, 15, 30 and 60 minutes, then gives up. Not when the server said no, the file changed or the disk is full.",
        kind: Kind::Flag { default: true },
        get: |f| f.retry_failed.map(AdvValue::Flag),
        set: |f, v| f.retry_failed = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "keep_awake_seeding",
        label: "Keep the computer awake while sharing too",
        unit: "",
        hint: "Normally only downloading keeps it awake.",
        kind: Kind::Flag { default: false },
        get: |f| f.keep_awake_seeding.map(AdvValue::Flag),
        set: |f, v| f.keep_awake_seeding = Some(flag(v)),
        applies: |f| f.keep_awake != Some(false),
    },
    Advanced {
        key: "other_extensions",
        label: "Take downloads from other managers' extensions",
        unit: "",
        hint: "Prism's, Mister Download Manager's and Awesome Downloader's extensions send their downloads to reIDM when that app isn't installed. An installed one keeps its extension.",
        kind: Kind::Flag { default: true },
        get: |f| f.other_extensions.map(AdvValue::Flag),
        set: |f, v| f.other_extensions = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "remote_access",
        label: "Remote control from the local network",
        unit: "",
        hint: "A phone or another computer at home signs in with a password and adds, pauses or removes downloads. Help › Browser integration sets the password and shows the address to open.",
        kind: Kind::Flag { default: false },
        get: |f| f.remote_access.map(AdvValue::Flag),
        set: |f, v| f.remote_access = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "remote_port",
        label: "Remote control's port",
        unit: "",
        hint: "Where devices on the local network reach reIDM.",
        kind: Kind::Num { min: 1024, max: 65535, default: 61080 },
        get: |f| f.remote_port.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.remote_port = Some(num(v) as u16),
        applies: |f| f.remote_access == Some(true),
    },
    Advanced {
        key: "pause_when_metered",
        label: "Wait while the connection is metered",
        unit: "",
        hint: "On a phone's hotspot or a capped plan, as the system marks it (Linux with NetworkManager, Windows), downloads wait and carry on by themselves on another connection.",
        kind: Kind::Flag { default: false },
        get: |f| f.pause_when_metered.map(AdvValue::Flag),
        set: |f, v| f.pause_when_metered = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "data_quota_mib",
        label: "Data quota",
        unit: "MiB",
        hint: "Once this much was downloaded today (or this month), downloads wait until the next day (or month), or until the quota is raised. 0 for none. Tasks › Statistics shows what was used.",
        kind: Kind::Num { min: 0, max: 1 << 40, default: 0 },
        get: |f| f.quota_mib.map(AdvValue::Num),
        set: |f, v| f.quota_mib = Some(num(v)),
        applies: always,
    },
    Advanced {
        key: "data_quota_per",
        label: "Count the quota per month",
        unit: "",
        hint: "Off: per day.",
        kind: Kind::Flag { default: false },
        get: |f| f.quota_monthly.map(AdvValue::Flag),
        set: |f, v| f.quota_monthly = Some(flag(v)),
        applies: |f| f.quota_mib.is_some_and(|q| q > 0),
    },
    Advanced {
        key: "browser_cookies",
        label: "Use the browser's sign-in cookies only for",
        unit: "",
        hint: "Sites, separated by commas (example.com covers its subdomains). Empty: every site, as usual. A download from another site arrives without the browser's cookies.",
        kind: Kind::Text { default: "", hint: "every site" },
        get: |f| f.cookie_sites.clone().map(AdvValue::Text),
        set: |f, v| f.cookie_sites = Some(text(v)),
        applies: always,
    },
    Advanced {
        key: "browser_cookies_except",
        label: "… for every site except those instead",
        unit: "",
        hint: "Turns the list above around: the browser's cookies for every site but these.",
        kind: Kind::Flag { default: false },
        get: |f| f.cookie_except.map(AdvValue::Flag),
        set: |f, v| f.cookie_except = Some(flag(v)),
        applies: |f| f.cookie_sites.as_deref().is_some_and(|s| !s.trim().is_empty()),
    },
    Advanced {
        key: "user_agent",
        label: "Introduce reIDM to sites as (User-Agent)",
        unit: "",
        hint: "For links that don't come from the browser. Empty: as the browser with reIDM's extension introduces itself, so that a pasted link works as a clicked one does. For videos, yt-dlp's own unless you set one.",
        kind: Kind::Text { default: "", hint: "as your browser" },
        get: |f| f.user_agent.clone().map(AdvValue::Text),
        set: |f, v| f.user_agent = Some(text(v)),
        applies: always,
    },
    Advanced {
        key: "extract_archives",
        label: "Extract archives when they finish",
        unit: "",
        hint: "ZIP and tar.gz into a folder beside the archive, which is kept; 7z and RAR too when 7-Zip is installed. Properties has Extract for any finished archive.",
        kind: Kind::Flag { default: false },
        get: |f| f.extract_archives.map(AdvValue::Flag),
        set: |f, v| f.extract_archives = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "extract_then_trash",
        label: "… and move them to the Trash afterwards",
        unit: "",
        hint: "Every volume of a split archive too. Only when everything in it came out, and only for archives extracted by themselves as they finish; one that can't go to the Trash is kept.",
        kind: Kind::Flag { default: false },
        get: |f| f.more("extract_then_trash"),
        set: |f, v| f.set_more("extract_then_trash", v),
        applies: |f| f.extract_archives == Some(true),
    },
    Advanced {
        key: "archive_passwords_add",
        label: "… and save this password for archives",
        unit: "",
        hint: "An archive with a password is tried with the ones saved, up to 20 of them. They are kept by the service and never shown again. One you type under Archive in a download's Properties can be saved there too. Needs 7-Zip.",
        kind: Kind::Text { default: "", hint: "add a password" },
        get: |f| f.new_archive_password.clone().map(AdvValue::Text),
        set: |f, v| f.new_archive_password = Some(text(v)),
        applies: always,
    },
    Advanced {
        key: "archive_passwords_forget",
        label: "… and forget the archive passwords saved so far",
        unit: "",
        hint: "All of them, when you press Save.",
        kind: Kind::Flag { default: false },
        get: |f| f.forget_archive_passwords.map(AdvValue::Flag),
        set: |f, v| f.forget_archive_passwords = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "keep_statistics",
        label: "Keep download statistics",
        unit: "",
        hint: "How much was downloaded each day and from which sites (Tasks › Statistics). Off, none is kept and what there was is deleted; the data quota then counts from when reIDM started.",
        kind: Kind::Flag { default: true },
        get: |f| f.keep_statistics.map(AdvValue::Flag),
        set: |f, v| f.keep_statistics = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "keep_server_date",
        label: "Give files the server's date",
        unit: "",
        hint: "A finished file is dated when the server last changed it, not when it was downloaded. In a folder sorted by date, a new download may then not be on top. Properties shows the server's date either way.",
        kind: Kind::Flag { default: false },
        get: |f| f.keep_server_date.map(AdvValue::Flag),
        set: |f, v| f.keep_server_date = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "mark_downloads",
        label: "Mark downloads as from the internet",
        unit: "",
        hint: "As the browser would: Windows and macOS then warn before running a downloaded program, and Office opens documents in Protected View. Off only for a reason, such as files you trust that the warning gets in the way of.",
        kind: Kind::Flag { default: true },
        get: |f| f.mark_downloads.map(AdvValue::Flag),
        set: |f, v| f.mark_downloads = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "video_subtitles",
        label: "Save videos' subtitles in these languages",
        unit: "",
        hint: "Language codes, separated by commas: en, de, pt-BR. Saved beside the video. Empty for none.",
        kind: Kind::Text { default: "", hint: "en, de" },
        get: |f| f.video_subtitles.clone().map(AdvValue::Text),
        set: |f, v| f.video_subtitles = Some(text(v)),
        applies: always,
    },
    Advanced {
        key: "video_auto_subtitles",
        label: "… and automatic subtitles where there are none",
        unit: "",
        hint: "The site's own machine-made captions (YouTube's automatic subtitles), when a video has none in those languages.",
        kind: Kind::Flag { default: false },
        get: |f| f.video_auto_subtitles.map(AdvValue::Flag),
        set: |f, v| f.video_auto_subtitles = Some(flag(v)),
        applies: |f| f.video_subtitles.as_deref().is_some_and(|s| !s.trim().is_empty()),
    },
    Advanced {
        key: "video_embed_subtitles",
        label: "… inside the video, not beside it",
        unit: "",
        hint: "One file, with a named track for each language. MKV takes every kind of subtitles, MP4 text only. Subtitles that don't go in, and those of sound alone, are saved beside it. Needs ffmpeg.",
        kind: Kind::Flag { default: false },
        get: |f| f.video_embed_subtitles.map(AdvValue::Flag),
        set: |f, v| f.video_embed_subtitles = Some(flag(v)),
        applies: |f| f.video_subtitles.as_deref().is_some_and(|s| !s.trim().is_empty()),
    },
    Advanced {
        key: "video_cookie_file",
        label: "Cookies file for video sites",
        unit: "",
        hint: "The full path of a cookies.txt (Netscape format, as browser add-ons export it), for sites that want you signed in. Used when the browser doesn't hand over its own cookies with the video. Empty for none.",
        kind: Kind::Text { default: "", hint: "/home/me/cookies.txt" },
        get: |f| f.video_cookie_file.clone().map(AdvValue::Text),
        set: |f, v| f.video_cookie_file = Some(text(v)),
        applies: always,
    },
    Advanced {
        key: "video_sponsorblock",
        label: "Cut sponsor segments out of YouTube videos",
        unit: "",
        hint: "SponsorBlock's community-marked sponsor, self-promotion and interaction reminders are removed. Needs ffmpeg.",
        kind: Kind::Flag { default: false },
        get: |f| f.video_sponsorblock.map(AdvValue::Flag),
        set: |f, v| f.video_sponsorblock = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "ytdlp_nightly",
        label: "Use yt-dlp's nightly builds",
        unit: "",
        hint: "For when a site's videos stopped working and the newest release doesn't help: mended the next day, but tested less. Fetched with the next video, or by Update now in Downloads, and checked like the releases; off, the newest release comes back.",
        kind: Kind::Flag { default: false },
        get: |f| f.more("ytdlp_nightly"),
        set: |f, v| f.set_more("ytdlp_nightly", v),
        applies: always,
    },
    Advanced {
        key: "aria2_rpc",
        label: "Answer aria2 RPC calls",
        unit: "",
        hint: "AriaNg, browser add-ons made for aria2 and scripts send their downloads to reIDM. Help › Browser integration shows the address and secret to give them.",
        kind: Kind::Flag { default: false },
        get: |f| f.aria2_rpc.map(AdvValue::Flag),
        set: |f, v| f.aria2_rpc = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "aria2_port",
        label: "aria2 RPC port",
        unit: "",
        hint: "aria2's own is 6800, the one its programs try first. Choose another if aria2 itself runs here.",
        kind: Kind::Num { min: 1024, max: 65535, default: 6800 },
        get: |f| f.aria2_port.map(|v| AdvValue::Num(v.into())),
        set: |f, v| f.aria2_port = Some(num(v) as u16),
        applies: |f| f.aria2_rpc == Some(true),
    },
    Advanced {
        key: "aria2_web_pages",
        label: "Let web pages use aria2 RPC (AriaNg in a tab)",
        unit: "",
        hint: "Programs and browser add-ons can whether or not. Every call still needs the secret.",
        kind: Kind::Flag { default: false },
        get: |f| f.aria2_web_pages.map(AdvValue::Flag),
        set: |f, v| f.aria2_web_pages = Some(flag(v)),
        applies: |f| f.aria2_rpc == Some(true),
    },
    Advanced {
        key: "click_n_load",
        label: "Answer Click'n'Load (port 9666)",
        unit: "",
        hint: "Link sites' Click'n'Load buttons send their links to reIDM. They wait in Links from the browser: nothing is downloaded before you pick.",
        kind: Kind::Flag { default: false },
        get: |f| f.click_n_load.map(AdvValue::Flag),
        set: |f, v| f.click_n_load = Some(flag(v)),
        applies: always,
    },
    Advanced {
        key: "seed_hours",
        label: "Stop sharing a torrent after",
        unit: "h (0 = no limit)",
        hint: "Whichever comes first, this or the ratio under Torrents. Only hours it was really shared count; Seed again starts from zero.",
        kind: Kind::Num { min: 0, max: 87_600, default: 0 },
        get: |f| f.more("seed_hours"),
        set: |f, v| f.set_more("seed_hours", v),
        applies: always,
    },
    Advanced {
        key: "seed_idle_minutes",
        label: "Stop sharing a torrent nobody took from for",
        unit: "min (0 = go on)",
        hint: "Once it has sent nothing for this long.",
        kind: Kind::Num { min: 0, max: 525_600, default: 0 },
        get: |f| f.more("seed_idle_minutes"),
        set: |f, v| f.set_more("seed_idle_minutes", v),
        applies: always,
    },
    Advanced {
        key: "torrent_port",
        label: "Torrent listening port (requires restart)",
        unit: "0 = any free port",
        hint: "Where other peers connect to you; reIDM asks your router to forward it.",
        kind: Kind::Num { min: 0, max: 65535, default: 6881 },
        get: |f| Some(AdvValue::Num(f.port.into())),
        set: |f, v| f.port = num(v) as u16,
        applies: always,
    },
    Advanced {
        key: "torrent_dht",
        label: "Use the DHT to find peers (requires restart)",
        unit: "",
        hint: "Not only through trackers. Most magnet links need it.",
        kind: Kind::Flag { default: true },
        get: |f| Some(AdvValue::Flag(f.dht)),
        set: |f, v| f.dht = flag(v),
        applies: always,
    },
    Advanced {
        key: "proxy.remote_dns",
        label: "Look up names through the SOCKS5 proxy",
        unit: "",
        hint: "The proxy, not this computer, turns server names into addresses (socks5h).",
        kind: Kind::Flag { default: true },
        get: |f| f.proxy.as_ref().map(|p| AdvValue::Flag(p.remote_dns)),
        set: |f, v| {
            if let Some(p) = &mut f.proxy {
                p.remote_dns = flag(v)
            }
        },
        applies: |f| manual_proxy(f) && f.proxy.as_ref().is_some_and(|p| p.kind == ProxyKind::Socks5),
    },
    Advanced {
        key: "proxy.torrents",
        label: "Torrents use the proxy (requires restart)",
        unit: "",
        hint: "Only a SOCKS5 proxy can carry torrent traffic.",
        kind: Kind::Flag { default: false },
        get: |f| f.proxy.as_ref().map(|p| AdvValue::Flag(p.torrents)),
        set: |f, v| {
            if let Some(p) = &mut f.proxy {
                p.torrents = flag(v)
            }
        },
        applies: |f| manual_proxy(f) && f.proxy.as_ref().is_some_and(|p| p.kind == ProxyKind::Socks5),
    },
    Advanced {
        key: "proxy.videos",
        label: "Videos use the proxy",
        unit: "",
        hint: "Passes the proxy to yt-dlp, which fetches videos.",
        kind: Kind::Flag { default: true },
        get: |f| f.proxy.as_ref().map(|p| AdvValue::Flag(p.videos)),
        set: |f, v| {
            if let Some(p) = &mut f.proxy {
                p.videos = flag(v)
            }
        },
        applies: manual_proxy,
    },
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn loaded() -> Settings {
        serde_json::from_value(json!({
            "default_dir": "/home/me/Downloads", "connections": 8, "max_concurrent": 32,
            "speed_limit": 0, "limit_enabled": false,
            "folders": { "sort": true, "dirs": { "Video": "/media/films", "Music": "/home/me/Downloads/Music" }, "custom": ["Video"], "temp_dir": "/fast/tmp", "temp_custom": true },
            "seed_ratio": 2.0, "upload_limit": 102400, "torrent_port": 51413, "torrent_dht": false,
        }))
        .unwrap()
    }

    /// The same settings from a current service: everything phase 2 adds, 0.9's switch for
    /// other download managers' extensions, and aria2 RPC and Click'n'Load.
    pub(crate) fn loaded_08() -> Settings {
        serde_json::from_value(json!({
            "default_dir": "/home/me/Downloads", "connections": 8, "max_concurrent": 4,
            "speed_limit": 2097152, "limit_enabled": false,
            "folders": { "sort": true, "dirs": {}, "custom": [], "temp_dir": "", "temp_custom": false },
            "seed_ratio": 1.0, "upload_limit": 0, "torrent_port": 6881, "torrent_dht": true,
            "performance": "balanced", "write_buffer_kib": 256, "retries": 5, "retry_wait_secs": 3,
            "idle_timeout_secs": 60, "connect_timeout_secs": 30, "keep_awake": true, "keep_awake_seeding": false,
            "min_free_space_mib": 200, "user_agent": "", "continue_at_start": true, "retry_failed": true, "other_extensions": true,
            "aria2_rpc": false, "aria2_port": 6800, "aria2_secret": "", "aria2_web_pages": false, "click_n_load": false,
            "video_subtitles": "", "video_auto_subtitles": false, "video_embed_subtitles": false, "video_sponsorblock": false, "video_cookie_file": "", "video_name": "", "ytdlp_nightly": false, "extract_archives": false,
            "remote_access": false, "remote_port": 61080, "remote_password_set": false,
            "pause_when_metered": false, "data_quota_mib": 0, "data_quota_per": "day", "browser_cookies": { "mode": "all", "sites": [] },
            "keep_server_date": false, "mark_downloads": true, "keep_statistics": true, "forget_finished_after_days": 0,
            "extract_then_trash": false, "if_exists": "number", "run_after": "", "run_after_args": [], "archive_passwords": 2,
            "allowed_certificates": [{ "host": "nas.lan", "sha256": "ab", "added": 1 }],
            "torrents": true, "seed_hours": 0, "seed_idle_minutes": 0, "torrent_dir": "", "torrent_trackers": [],
            "profiles": { "light": { "connections": 4, "max_concurrent": 2, "write_buffer_kib": 64, "torrent_peers": 40 },
                          "balanced": { "connections": 8, "max_concurrent": 4, "write_buffer_kib": 256, "torrent_peers": 100 },
                          "maximum": { "connections": 16, "max_concurrent": 8, "write_buffer_kib": 1024, "torrent_peers": 200 } },
            "proxy": { "mode": "manual", "kind": "socks5", "host": "proxy.lan", "port": 1080, "username": "me",
                       "password_set": true, "bypass": ["*.lan", "10.0.0.0/8"], "remote_dns": true, "torrents": false, "videos": true },
        }))
        .unwrap()
    }

    #[test]
    fn the_videos_part_is_read_on_its_own_and_sends_only_changes() {
        let read = |v: Value| serde_json::from_value::<Videos>(v).ok();
        assert_eq!(read(json!({ "connections": 8 })), None, "a service that knows nothing of it");
        let base = read(json!({ "connections": 8, "video_default": { "height": 0, "codec": "Any", "container": "" }, "video_metadata": true })).unwrap();
        assert!(base.changes(&base).is_empty());
        let new = Videos { quality: Videos::plays_anywhere(), ..base.clone() };
        assert_eq!(Value::Object(new.changes(&base)), json!({ "video_default": { "height": 1080, "codec": "H264", "container": "mp4" } }));
    }

    #[test]
    fn plain_settings_go_as_they_came_and_only_when_changed() {
        let mut s = loaded_08();
        s.rest.insert("a_list".into(), json!(["one", "two"]));
        let mut base = OptionsForm::from_settings(&s);
        base.more.insert("a_list", More::read(&s.rest["a_list"]).unwrap());
        let mut f = base.clone();
        f.set_more("extract_then_trash", AdvValue::Flag(true));
        f.more_text("a_list").unwrap().push_str("\n three \n\n");
        f.new_archive_password = Some("open, sesame ".into());
        let c = Value::Object(f.changes(&base));
        assert_eq!(c, json!({ "extract_then_trash": true, "a_list": ["one", "two", "three"], "archive_passwords_add": ["open, sesame "] }), "a password as it was typed");
        // A blank line more is no change.
        let mut f = base.clone();
        f.more_text("a_list").unwrap().push('\n');
        assert!(f.changes(&base).is_empty());
        f.forget_archive_passwords = Some(true);
        assert_eq!(Value::Object(f.changes(&base)), json!({ "archive_passwords_forget": true }));
        assert!(OptionsForm::from_settings(&loaded()).more.is_empty(), "an older service has none of them");
    }

    #[test]
    fn saving_unchanged_options_sends_nothing() {
        for s in [loaded(), loaded_08()] {
            let base = OptionsForm::from_settings(&s);
            assert!(base.clone().changes(&base).is_empty());
        }
        assert_eq!(OptionsForm::from_settings(&loaded()).max, 32, "a value above the old slider's 16 survives loading");
    }

    #[test]
    fn only_what_changed_is_sent() {
        let base = OptionsForm::from_settings(&loaded());
        let mut f = base.clone();
        f.max = 6;
        let c = f.changes(&base);
        assert_eq!(c.len(), 1);
        assert_eq!(c["max_concurrent"], 6);

        // One folder changed: every chosen folder goes, since the service replaces them all.
        let mut f = base.clone();
        f.folders.iter_mut().find(|(n, _)| *n == "Music").unwrap().1 = "/music".into();
        let c = f.changes(&base);
        assert_eq!(c.len(), 1);
        assert_eq!(c["category_dirs"], json!({ "Video": "/media/films", "Music": "/music" }));
    }

    #[test]
    fn an_older_service_is_sent_nothing_it_does_not_know() {
        let s = loaded();
        let base = OptionsForm::from_settings(&s);
        assert_eq!(base.performance(), None, "no presets without the service's support");
        assert!(base.proxy.is_none() && base.retries.is_none() && base.keep_awake.is_none());
        let mut f = base.clone();
        f.max = 2;
        f.knob_changed();
        let c = f.changes(&base);
        assert_eq!(serde_json::Value::Object(c), json!({ "max_concurrent": 2 }), "no performance for a service without presets");
        // And no Advanced row for what it lacks.
        let shown: Vec<&str> = ADVANCED.iter().filter(|a| a.get(&base).is_some()).map(|a| a.key).collect();
        assert_eq!(shown, ["connections", "torrent_port", "torrent_dht"]);
    }

    #[test]
    fn the_watched_folder_and_names_left_out_go_only_to_a_service_that_has_them() {
        let old = OptionsForm::from_settings(&loaded_08());
        assert!(old.watch_dir.is_none() && old.leave_out.is_none(), "a 0.24 service has neither: both are hidden");
        let mut s = loaded_08();
        s.torrent_watch_dir = Some(String::new());
        s.torrent_leave_out = Some(vec!["*.nfo".into()]);
        let base = OptionsForm::from_settings(&s);
        assert_eq!(base.leave_out.as_deref(), Some("*.nfo"));
        let mut f = base.clone();
        f.watch_dir = Some(" /home/me/Torrents ".into());
        f.leave_out = Some("*.nfo\n\n  sample*  \n".into());
        let c = f.changes(&base);
        assert_eq!(serde_json::Value::Object(c), json!({ "torrent_watch_dir": "/home/me/Torrents", "torrent_leave_out": ["*.nfo", "sample*"] }));
        // Blank lines and spaces alone are no change.
        let mut f = base.clone();
        f.leave_out = Some("  *.nfo\n".into());
        assert!(f.changes(&base).is_empty());
    }

    #[test]
    fn a_site_login_is_sent_without_the_password_the_service_has() {
        let mut s = loaded_08();
        assert_eq!(OptionsForm::from_settings(&s).sign_ins, None, "a service that saves none");
        s.sign_ins = Some(vec![crate::model::SignIn { site: "https://nas.lan".into(), user: "me".into() }]);
        let base = OptionsForm::from_settings(&s);
        let mut f = base.clone();
        f.sign_ins.as_mut().unwrap().push(SignInForm::default());
        assert_eq!(f.problem(), None, "an empty line is nothing");
        f.sign_ins.as_mut().unwrap()[1] = SignInForm { site: " ftp://files.lan ".into(), user: "anna".into(), ..Default::default() };
        assert!(f.problem().is_some(), "without a password");
        f.sign_ins.as_mut().unwrap()[1].password = "x".into();
        assert_eq!(f.problem(), None);
        let c = f.changes(&base);
        assert_eq!(serde_json::Value::Object(c), json!({ "sign_ins": [{ "site": "https://nas.lan", "user": "me" }, { "site": "ftp://files.lan", "user": "anna", "password": "x" }] }));
        // The saved password belongs to its site: another one needs its own.
        let mut f = base.clone();
        f.sign_ins.as_mut().unwrap()[0].site = "https://evil.example".into();
        assert!(!f.sign_ins.as_ref().unwrap()[0].has_saved() && f.problem().is_some());
        f.sign_ins = Some(vec![]);
        assert_eq!(serde_json::Value::Object(f.changes(&base)), json!({ "sign_ins": [] }), "forgotten");
    }

    #[test]
    fn a_preset_goes_alone_and_hand_set_knobs_make_it_custom() {
        let base = OptionsForm::from_settings(&loaded_08());
        assert_eq!(base.performance(), Some(Performance::Balanced));
        let mut f = base.clone();
        f.set_performance(Performance::Maximum);
        assert_eq!((f.conn, f.max, f.buffer_kib), (16, 8, Some(1024)), "the service's table, shown in Advanced");
        let c = f.changes(&base);
        // A knob sent with the preset would win over it: the preset sets its own.
        assert_eq!(serde_json::Value::Object(c), json!({ "performance": "maximum" }));

        // A knob changed by hand afterwards makes it custom, and goes with it.
        f.conn = 12;
        f.knob_changed();
        assert_eq!(f.performance(), Some(Performance::Custom));
        let c = f.changes(&base);
        assert_eq!((c["performance"].clone(), c["connections"].clone(), c["max_concurrent"].clone()), (json!("custom"), json!(12), json!(8)));
        // Knobs that match a preset again are that preset.
        f.conn = 16;
        f.knob_changed();
        assert_eq!(f.performance(), Some(Performance::Maximum));
        // And back where it started, nothing at all is sent.
        f.set_performance(Performance::Balanced);
        assert!(f.changes(&base).is_empty());
    }

    #[test]
    fn presets_need_the_services_table() {
        let mut s = loaded_08();
        s.profiles.clear();
        let f = OptionsForm::from_settings(&s);
        assert_eq!(f.performance(), None, "nothing to choose from without it");
        let mut g = f.clone();
        g.set_performance(Performance::Light);
        assert!(g.changes(&f).is_empty(), "and nothing is sent");
    }

    #[test]
    fn unknown_values_from_a_newer_service_still_load() {
        let mut v = serde_json::to_value(loaded_08().default_dir).unwrap();
        v = json!({ "default_dir": v, "performance": "eco", "proxy": { "mode": "pac", "kind": "socks4" } });
        let s: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(s.performance, Some(Performance::Custom));
        let p = s.proxy.unwrap();
        assert_eq!((p.mode, p.kind), (ProxyMode::System, Some(ProxyKind::Http)));
    }

    #[test]
    fn turning_the_limiter_on_sends_the_rate_shown() {
        let base = OptionsForm::from_settings(&loaded());
        assert_eq!(base.limit_kb, 1024, "no rate yet: 1 MB/s is suggested");
        let mut f = base.clone();
        f.limit_on = true;
        let c = f.changes(&base);
        assert_eq!((c["limit_enabled"].clone(), c["speed_limit"].clone()), (json!(true), json!(1024 * 1024)));
        // Changing only the rate of a limiter that is off keeps it off, with the new rate.
        let base = OptionsForm::from_settings(&loaded_08());
        assert_eq!(base.limit_kb, 2048);
        let mut f = base.clone();
        f.limit_kb = 512;
        let c = f.changes(&base);
        assert_eq!((c["limit_enabled"].clone(), c["speed_limit"].clone()), (json!(false), json!(512 * 1024)));
    }

    #[test]
    fn the_proxy_password_is_write_only() {
        let base = OptionsForm::from_settings(&loaded_08());
        let p = base.proxy.clone().unwrap();
        assert!(p.password.is_empty() && p.password_set);
        assert_eq!(p.bypass, "*.lan\n10.0.0.0/8");

        // Another host: the whole proxy goes, without a password, so the saved one is kept.
        let mut f = base.clone();
        f.proxy.as_mut().unwrap().host = "other.lan".into();
        let c = f.changes(&base);
        assert_eq!(c.len(), 1);
        assert_eq!(c["proxy"]["host"], "other.lan");
        assert_eq!(c["proxy"]["bypass"], json!(["*.lan", "10.0.0.0/8"]));
        assert!(c["proxy"].get("password").is_none(), "{c:?}");

        // A typed password goes; forgetting it sends an empty one.
        let mut f = base.clone();
        f.proxy.as_mut().unwrap().password = "s3cret".into();
        assert_eq!(f.changes(&base)["proxy"]["password"], "s3cret");
        let mut f = base.clone();
        f.proxy.as_mut().unwrap().password_set = false;
        assert_eq!(f.changes(&base)["proxy"]["password"], "");
    }

    #[test]
    fn a_manual_proxy_needs_an_address() {
        let mut f = OptionsForm::from_settings(&loaded_08());
        assert_eq!(f.problem(), None);
        f.proxy.as_mut().unwrap().host = "proxy.lan/path".into();
        assert!(f.problem().is_some(), "the service refuses anything but a name or an address");
        f.proxy.as_mut().unwrap().host = "socks5://127.0.0.1:1080".into();
        assert_eq!(f.problem(), None, "a whole proxy address, as pasted, is taken apart on Save");
        let p = f.proxy.as_mut().unwrap();
        p.host.clear();
        assert!(f.problem().is_some());
        f.proxy.as_mut().unwrap().mode = ProxyMode::System;
        assert_eq!(f.problem(), None, "only a manual proxy needs one");
    }

    #[test]
    fn a_pasted_proxy_address_is_taken_apart() {
        let mut p = ProxyForm::from_proxy(&Proxy::default());
        p.host = " socks5h://proxy.lan:1080/ ".into();
        p.tidy_host();
        assert_eq!((p.kind, p.host.as_str(), p.port), (ProxyKind::Socks5, "proxy.lan", 1080));
        p.host = "[::1]:3128".into();
        p.tidy_host();
        assert_eq!((p.host.as_str(), p.port), ("[::1]", 3128));
        p.host = "fe80::1".into();
        p.port = 8080;
        p.tidy_host();
        assert_eq!((p.host.as_str(), p.port), ("fe80::1", 8080), "a bare IPv6 address keeps its colons");
    }

    #[test]
    fn the_cookie_rows_become_one_setting() {
        let base = OptionsForm::from_settings(&loaded_08());
        let mut f = base.clone();
        f.cookie_sites = Some("a.com, b.org".into());
        assert_eq!(f.changes(&base)["browser_cookies"], json!({ "mode": "only", "sites": ["a.com", "b.org"] }));
        f.cookie_except = Some(true);
        assert_eq!(f.changes(&base)["browser_cookies"]["mode"], "except");
        f.cookie_sites = Some("  ".into());
        assert_eq!(f.changes(&base)["browser_cookies"], json!({ "mode": "all", "sites": [] }), "empty is every site");
        let mut q = base.clone();
        q.quota_mib = Some(5120);
        q.quota_monthly = Some(true);
        let c = q.changes(&base);
        assert_eq!((c["data_quota_mib"].as_u64(), c["data_quota_per"].as_str()), (Some(5120), Some("month")));
    }

    #[test]
    fn advanced_rows_reset_to_the_services_defaults() {
        let mut f = OptionsForm::from_settings(&loaded_08());
        for a in ADVANCED {
            assert!(a.get(&f).is_some(), "{} is reported by a current service", a.key);
            if let Kind::Num { min, max, default } = a.kind {
                assert!(min <= default && default <= max, "{}", a.key);
            }
        }
        let retries = ADVANCED.iter().find(|a| a.key == "retries").unwrap();
        retries.set(&mut f, AdvValue::Num(0));
        assert!(!retries.is_default(&f));
        assert_eq!(f.retries, Some(0));
        retries.set(&mut f, retries.default());
        assert!(retries.is_default(&f));
        // The SOCKS5-only switches apply only to a manual SOCKS5 proxy.
        let torrents = ADVANCED.iter().find(|a| a.key == "proxy.torrents").unwrap();
        assert!(torrents.applies(&f));
        f.proxy.as_mut().unwrap().kind = ProxyKind::Http;
        assert!(!torrents.applies(&f));
    }

    #[test]
    fn advanced_labels_fit_their_column() {
        for a in ADVANCED {
            assert!(a.label.chars().count() <= 52, "{}: {} characters", a.key, a.label.chars().count());
        }
    }

    #[test]
    fn ranges_match_the_service() {
        // `reidm_core::Manager::update_settings` clamps connections to 1..=32 and downloads at
        // once to 1..=64.
        assert_eq!(CONNECTIONS, 1..=32);
        assert_eq!(AT_ONCE, 1..=64);
        let conn = ADVANCED.iter().find(|a| a.key == "connections").unwrap();
        assert!(matches!(conn.kind, Kind::Num { min: 1, max: 32, .. }));
    }

    #[test]
    fn categories_are_sent_whole_and_rules_follow_their_names() {
        let mut s = loaded_08();
        let old = OptionsForm::from_settings(&s);
        assert_eq!((old.own.clone(), old.further.clone()), (None, None), "a service that knows none");
        s.rules = Some(vec![reidm_core::rules::Rule { site: "cad.example".into(), category: Some("CAD".into()), ..Default::default() }]);
        s.categories = Some(vec![reidm_core::category::OwnCategory { name: "CAD".into(), extensions: vec!["step".into(), "stl".into()], folder: None }]);
        s.category_types = Some(Default::default());
        let base = OptionsForm::from_settings(&s);
        let mut f = base.clone();
        assert!(f.changes(&base).is_empty());
        assert_eq!((f.own.as_ref().unwrap()[0].types.as_str(), f.rules.as_ref().unwrap()[0].folder.as_str()), ("step, stl", "CAD"));
        f.own.as_mut().unwrap()[0].name = "Models".into();
        f.renamed("CAD", "Models");
        f.own.as_mut().unwrap().push(OwnForm::default());
        f.further.as_mut().unwrap().iter_mut().find(|(n, _)| *n == "Video").unwrap().1 = ".braw r3d".into();
        assert_eq!(f.problem(), None);
        let sent = serde_json::Value::Object(f.changes(&base));
        assert_eq!(sent["categories"], json!([{ "name": "Models", "extensions": ["step", "stl"], "folder": null }]));
        assert_eq!((&sent["category_types"]["Video"], &sent["category_types"]["Music"]), (&json!(["braw", "r3d"]), &json!([])));
        assert_eq!(sent["rules"], json!([{ "site": "cad.example", "name": "", "folder": null, "queue": null, "category": "Models" }]));
        f.own.as_mut().unwrap()[1].types = "x".into();
        assert!(f.problem().unwrap().contains("name"));
    }

    #[test]
    fn rules_are_sent_whole_and_in_order() {
        let mut s = loaded_08();
        assert_eq!(OptionsForm::from_settings(&s).rules, None, "a service that knows none");
        s.rules = Some(vec![reidm_core::rules::Rule { site: "uni.example".into(), folder: Some("/home/me/Study".into()), ..Default::default() }]);
        let base = OptionsForm::from_settings(&s);
        let mut f = base.clone();
        assert!(f.changes(&base).is_empty());
        f.rules.as_mut().unwrap().insert(0, RuleForm { name: " *.iso ".into(), queue: Some(2), ..Default::default() });
        f.rules.as_mut().unwrap().push(RuleForm::default());
        assert_eq!(f.problem(), None, "an empty line is no rule");
        let want = json!({ "rules": [{ "site": "", "name": "*.iso", "folder": null, "queue": 2 }, { "site": "uni.example", "name": "", "folder": "/home/me/Study", "queue": null }] });
        assert_eq!(serde_json::Value::Object(f.changes(&base)), want);
        f.rules.as_mut().unwrap()[2].folder = "/x".into();
        assert!(f.problem().is_some());
    }
}
