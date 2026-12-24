//! What reIDM has learnt about servers: how many connections each allows at once.
//!
//! Many servers refuse a client's extra connections with `429` or `503`. A download notices
//! (it hands the refused connection's range to the others and carries on), and now remembers:
//! the next download from that host opens only as many connections as worked, instead of being
//! refused all over again. What is learnt is kept in `hosts.json` in the data folder for two
//! weeks, after which the server is asked for the full number again, in case it allows more.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a learnt limit is kept.
pub const KEPT: Duration = Duration::from_secs(14 * 24 * 3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Limit {
    /// Connections that worked when the server refused one more.
    pub connections: usize,
    /// When it was learnt, unix seconds.
    pub learnt: u64,
}

pub struct Hosts {
    file: PathBuf,
    map: Mutex<BTreeMap<String, Limit>>,
    /// How many downloads a host served when it refused another, and when that was.
    crowds: Mutex<BTreeMap<String, (usize, Instant)>>,
}

/// How long a host that refused a download beside others is given no more of them.
const CROWDED_FOR: Duration = Duration::from_secs(30 * 60);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The host of `url`, lower-case, as the limits are kept.
pub fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(|h| h.to_ascii_lowercase())
}

impl Hosts {
    pub fn load(data_dir: &Path) -> Hosts {
        let file = data_dir.join("hosts.json");
        let map: BTreeMap<String, Limit> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Hosts { file, map: Mutex::new(map), crowds: Mutex::default() }
    }

    fn fresh(l: &Limit, at: u64) -> bool {
        at.saturating_sub(l.learnt) < KEPT.as_secs()
    }

    /// The connections `host` allows, if reIDM has learnt it lately.
    pub fn limit(&self, host: &str) -> Option<usize> {
        let at = now();
        self.map.lock().unwrap_or_else(|p| p.into_inner()).get(host).filter(|l| Self::fresh(l, at)).map(|l| l.connections)
    }

    /// `host` refused a connection while `working` others carried on. Only ever lowers what is
    /// known: a refusal with more connections working says nothing new.
    pub fn learn(&self, host: &str, working: usize) {
        if working == 0 {
            return;
        }
        let at = now();
        let mut map = self.map.lock().unwrap_or_else(|p| p.into_inner());
        let lower = match map.get(host) {
            Some(l) if Self::fresh(l, at) => working < l.connections,
            _ => true,
        };
        if !lower {
            return;
        }
        map.insert(host.to_string(), Limit { connections: working, learnt: at });
        tracing::info!("{host} allows {working} connection(s) at once; later downloads from it use that many");
        self.save(&map);
    }

    /// `host` is serving `working` connections at once. A limit learnt below that was no limit: the
    /// server was only busy at the time.
    pub fn serves(&self, host: &str, working: usize) {
        let mut map = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(l) = map.get_mut(host).filter(|l| l.connections < working) {
            l.connections = working;
            tracing::info!("{host} allows {working} connection(s) after all");
            self.save(&map);
        }
    }

    /// `host` refused a download while `others` from it were being served: so many it allows at once, for as
    /// long as that isn't an old story. Only in memory, as the limit may be the visitor's of the moment.
    pub fn crowded(&self, host: &str, others: usize) {
        tracing::info!("{host} serves {others} download(s) at once; its others wait for those");
        self.crowds.lock().unwrap_or_else(|p| p.into_inner()).insert(host.to_string(), (others, Instant::now()));
    }

    /// How many downloads `host` serves at once, if it was seen to refuse more lately.
    pub fn at_once(&self, host: &str) -> Option<usize> {
        self.crowds.lock().unwrap_or_else(|p| p.into_inner()).get(host).filter(|(_, at)| at.elapsed() < CROWDED_FOR).map(|(n, _)| *n)
    }

    /// Forget what was learnt about `host` (all hosts for `None`).
    pub fn forget(&self, host: Option<&str>) -> usize {
        let mut map = self.map.lock().unwrap_or_else(|p| p.into_inner());
        let n = match host {
            Some(h) => usize::from(map.remove(&h.to_ascii_lowercase()).is_some()),
            None => std::mem::take(&mut *map).len(),
        };
        self.save(&map);
        n
    }

    /// What is known, for the API and the command line; old limits are left out.
    pub fn list(&self) -> Vec<(String, Limit)> {
        let at = now();
        self.map.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(_, l)| Self::fresh(l, at)).map(|(h, l)| (h.clone(), *l)).collect()
    }

    fn save(&self, map: &BTreeMap<String, Limit>) {
        let at = now();
        let kept: BTreeMap<&String, &Limit> = map.iter().filter(|(_, l)| Self::fresh(l, at)).collect();
        let Ok(bytes) = serde_json::to_vec_pretty(&kept) else { return };
        let tmp = self.file.with_extension("json.tmp");
        // Losing this file loses nothing but a few refused connections, so a failure is logged.
        if let Err(e) = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &self.file)) {
            tracing::debug!("could not keep what was learnt about servers: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(name: &str) -> (Hosts, PathBuf) {
        let d = std::env::temp_dir().join(format!("reidm-hosts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        (Hosts::load(&d), d)
    }

    #[test]
    fn a_limit_is_learnt_kept_and_only_lowered() {
        let (h, d) = hosts("learn");
        assert_eq!(h.limit("dl.example.com"), None);
        h.learn("dl.example.com", 4);
        h.learn("dl.example.com", 6);
        assert_eq!(h.limit("dl.example.com"), Some(4), "a refusal with more working says nothing new");
        h.learn("dl.example.com", 2);
        assert_eq!(h.limit("dl.example.com"), Some(2));
        h.serves("dl.example.com", 1);
        assert_eq!(h.limit("dl.example.com"), Some(2), "fewer at work says nothing new either");
        h.serves("dl.example.com", 3);
        assert_eq!(h.limit("dl.example.com"), Some(3), "three at once: it allows three");
        h.learn("dl.example.com", 2);
        h.serves("other.example", 5);
        h.learn("other.example", 0);
        assert_eq!(h.limit("other.example"), None, "nothing worked: nothing learnt");
        // Kept across a restart of the service.
        assert_eq!(Hosts::load(&d).limit("dl.example.com"), Some(2));
        assert_eq!(h.forget(Some("DL.example.com")), 1);
        assert_eq!(Hosts::load(&d).limit("dl.example.com"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_old_limit_is_asked_again() {
        let (h, d) = hosts("old");
        h.map.lock().unwrap().insert("slow.example".into(), Limit { connections: 1, learnt: now() - KEPT.as_secs() - 1 });
        assert_eq!(h.limit("slow.example"), None);
        h.learn("slow.example", 3);
        assert_eq!(h.limit("slow.example"), Some(3), "an old limit doesn't hold a new one down");
        assert!(h.list().iter().all(|(host, _)| host == "slow.example"));
        assert_eq!(host_of("https://DL.Example.com:8443/a.zip").as_deref(), Some("dl.example.com"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
