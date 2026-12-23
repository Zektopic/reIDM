//! RSS and Atom feeds: watch a feed, and download each new entry that matches its filter.
//!
//! A feed is checked every so many minutes. Its first check only remembers what is already there
//! (unless asked to take it), so adding a podcast or a release feed doesn't download its whole
//! history; after that, each entry not seen before whose title matches is added — into a queue,
//! or started at once. What was seen is kept per feed in `feeds.json` beside the list, so a
//! restart doesn't download anything twice.
//!
//! An entry's link is, in order: its enclosure (RSS `<enclosure>`, Atom `rel="enclosure"`), a
//! torrent feed's magnet link (`<magnetURI>`, `<torrent:magnetURI>`), `<media:content>`, and its
//! plain link. Magnet and `.torrent` links become torrents, as everywhere else, and a link to a video's
//! page the video ([`crate::pages`]).
//!
//! A YouTube channel or playlist can be watched by the address of its page: YouTube publishes a feed of
//! the newest fifteen videos for each, and reIDM knows where.

use crate::{yes, AddOptions, Manager, QueueDef, Request, DEFAULT_QUEUE};
use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The shortest time between two checks of a feed, in minutes: feeds are polite to poll slowly.
pub const MIN_EVERY: u32 = 5;
/// Entries remembered per feed, besides those it still lists: what a feed lists is never new again.
const KEPT: usize = 2000;
/// Downloads remembered per feed, to show what it took.
const RECENT: usize = 20;
/// The most of a feed read, so a wrong address can't fill memory.
const MAX_BYTES: usize = 8 << 20;

fn default_every() -> u32 {
    30
}

/// A feed to watch, as the settings keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedDef {
    pub id: u32,
    pub name: String,
    pub url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Minutes between checks, at least [`MIN_EVERY`].
    #[serde(default = "default_every")]
    pub every_mins: u32,
    /// Words the title must all contain, any case, separated by commas; `a|b` for either of two.
    /// Empty: every entry.
    #[serde(default)]
    pub include: String,
    /// Words none of which the title may contain, separated by commas.
    #[serde(default)]
    pub exclude: String,
    /// Into this queue, waiting for it (1 is *Download Later*); `None` starts each at once.
    #[serde(default)]
    pub queue: Option<u32>,
    /// Save into this folder rather than by category.
    #[serde(default)]
    pub dir: Option<PathBuf>,
    /// On the first check, take what already matches too, not only what comes after.
    #[serde(default)]
    pub take_existing: bool,
}

/// Refuse feeds that could never work, rather than saving them and silently doing nothing.
pub fn validate(feeds: &[FeedDef], queues: &[QueueDef]) -> Result<()> {
    let mut ids = HashSet::new();
    for f in feeds {
        let name = f.name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            bail!("a feed's name is 1 to 80 characters");
        }
        if f.id == 0 || !ids.insert(f.id) {
            bail!("two feeds can't share a number ({name})");
        }
        match url::Url::parse(f.url.trim()) {
            Ok(u) if matches!(u.scheme(), "http" | "https") => {}
            _ => bail!("feed {name}: {:?} is not an http(s) address", f.url),
        }
        if f.every_mins < MIN_EVERY {
            bail!("feed {name}: check it every {MIN_EVERY} minutes or more");
        }
        if let Some(q) = f.queue.filter(|q| *q != DEFAULT_QUEUE) {
            if !queues.iter().any(|d| d.id == q) {
                bail!("feed {name}: there is no queue {q}");
            }
        }
        if let Some(d) = &f.dir {
            if !d.as_os_str().is_empty() && !d.is_absolute() {
                bail!("feed {name}: the folder must be a full path, not {}", d.display());
            }
        }
    }
    Ok(())
}

/// One entry of a feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub title: String,
    /// What would be downloaded; `None` for an entry with no link at all.
    pub link: Option<String>,
    /// What tells this entry from the others: its guid or id, else its link, else its title.
    pub key: String,
    /// As the feed gives it (`pubDate`, `updated`, `published`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

/// An entry being read: what each kind of link said.
#[derive(Default)]
struct Partial {
    title: String,
    guid: Option<String>,
    enclosure: Option<String>,
    magnet: Option<String>,
    media: Option<String>,
    link: Option<String>,
    about: Option<String>,
    date: Option<String>,
}

impl Partial {
    fn finish(self) -> Entry {
        let link = self.enclosure.or(self.magnet).or(self.media).or(self.link).or(self.about).map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
        let title = self.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let key = self.guid.map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).or_else(|| link.clone()).unwrap_or_else(|| title.clone());
        Entry { title, link, key, date: self.date.map(|d| d.trim().to_string()) }
    }
}

fn attr(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name).and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()).map(|v| v.into_owned())
}

/// Read an RSS 2.0, RSS 1.0 (RDF) or Atom feed: its title and its entries, in the feed's order.
pub fn parse(xml: &str) -> Result<(String, Vec<Entry>)> {
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(false);
    let mut feed_title = String::new();
    let mut entries = Vec::new();
    let mut cur: Option<Partial> = None;
    // Element names from the root down, local names only (`torrent:magnetURI` is `magnetURI`).
    let mut path: Vec<Vec<u8>> = Vec::new();
    let mut text = String::new();
    let mut saw_root = false;
    loop {
        let ev = r.read_event().map_err(|e| anyhow!("not a feed: {e} (at byte {})", r.buffer_position()))?;
        match ev {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_vec();
                if path.is_empty() {
                    saw_root = true;
                    if !matches!(name.as_slice(), b"rss" | b"feed" | b"RDF") {
                        bail!("not an RSS or Atom feed (it starts with <{}>)", String::from_utf8_lossy(&name));
                    }
                }
                if matches!(name.as_slice(), b"item" | b"entry") {
                    cur = Some(Partial { about: attr(&e, b"about"), ..Default::default() });
                }
                start_link(&mut cur, &name, &e);
                path.push(name);
                text.clear();
            }
            Event::Empty(e) => {
                let name = e.local_name().as_ref().to_vec();
                start_link(&mut cur, &name, &e);
            }
            Event::Text(t) => text.push_str(&t.decode().map_err(|e| anyhow!("not a feed: {e}"))?),
            Event::CData(c) => text.push_str(&c.decode().map_err(|e| anyhow!("not a feed: {e}"))?),
            Event::GeneralRef(g) => match g.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => match g.decode().map_err(|e| anyhow!("not a feed: {e}"))?.as_ref() {
                    "amp" => text.push('&'),
                    "lt" => text.push('<'),
                    "gt" => text.push('>'),
                    "quot" => text.push('"'),
                    "apos" => text.push('\''),
                    other => {
                        text.push('&');
                        text.push_str(other);
                        text.push(';');
                    }
                },
            },
            Event::End(_) => {
                let name = path.pop().unwrap_or_default();
                let parent = path.last().map(Vec::as_slice);
                let value = std::mem::take(&mut text);
                match (name.as_slice(), cur.as_mut()) {
                    (b"item" | b"entry", Some(_)) => entries.push(cur.take().expect("in an entry").finish()),
                    (b"title", Some(p)) if matches!(parent, Some(b"item" | b"entry")) => p.title = value,
                    (b"guid" | b"id", Some(p)) if matches!(parent, Some(b"item" | b"entry")) => p.guid = Some(value),
                    (b"link", Some(p)) if matches!(parent, Some(b"item" | b"entry")) && !value.trim().is_empty() => p.link = Some(value),
                    (b"magnetURI", Some(p)) => p.magnet = Some(value),
                    (b"pubDate" | b"updated" | b"published" | b"date", Some(p)) if p.date.is_none() => p.date = Some(value),
                    (b"title", None) if matches!(parent, Some(b"channel" | b"feed")) => feed_title = value.trim().to_string(),
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_root {
        bail!("not a feed: it is empty");
    }
    Ok((feed_title, entries))
}

/// A start or empty tag that is itself a link: enclosure, Atom `<link href>`, media content.
fn start_link(cur: &mut Option<Partial>, name: &[u8], e: &BytesStart) {
    let Some(p) = cur.as_mut() else { return };
    // The first of each kind counts.
    match name {
        b"enclosure" if p.enclosure.is_none() => p.enclosure = attr(e, b"url"),
        // YouTube's own feeds still name a Flash player here, and the video's page as the plain link.
        b"content" if p.media.is_none() && attr(e, b"type").is_none_or(|t| t != "application/x-shockwave-flash") => p.media = attr(e, b"url"),
        b"link" => {
            if let Some(href) = attr(e, b"href") {
                match attr(e, b"rel").as_deref() {
                    Some("enclosure") if p.enclosure.is_none() => p.enclosure = Some(href),
                    None | Some("alternate") if p.link.is_none() => p.link = Some(href),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// The feed behind the address of a YouTube channel or playlist.
#[derive(Debug, PartialEq, Eq)]
enum YouTube {
    Feed(String),
    /// A channel by its name: the feed goes by its id, which this page has.
    Named(String),
}

/// `None` for any other address, a feed's own included.
fn youtube(address: &str) -> Option<YouTube> {
    const SITE: &str = "https://www.youtube.com";
    if let Some(id) = crate::pages::playlist_id(address) {
        return Some(YouTube::Feed(format!("{SITE}/feeds/videos.xml?playlist_id={id}")));
    }
    let u = url::Url::parse(address.trim()).ok()?;
    if !u.host_str().is_some_and(|h| h == "youtube.com" || h.ends_with(".youtube.com")) {
        return None;
    }
    let parts: Vec<&str> = u.path_segments()?.filter(|p| !p.is_empty()).collect();
    match parts[..] {
        ["channel", id, ..] if id.starts_with("UC") => Some(YouTube::Feed(format!("{SITE}/feeds/videos.xml?channel_id={id}"))),
        [name, ..] if name.starts_with('@') => Some(YouTube::Named(format!("{SITE}/{name}"))),
        [kind @ ("c" | "user"), name, ..] => Some(YouTube::Named(format!("{SITE}/{kind}/{name}"))),
        _ => None,
    }
}

/// Whether `title` passes a feed's filter: every `include` term (each `a|b` meaning either),
/// and no `exclude` term, any case.
pub fn matches(title: &str, include: &str, exclude: &str) -> bool {
    let t = title.to_lowercase();
    let terms = |s: &str| s.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    terms(include).iter().all(|term| term.split('|').map(str::trim).filter(|a| !a.is_empty()).any(|alt| t.contains(alt))) && !terms(exclude).iter().any(|w| t.contains(w.as_str()))
}

/// What a feed took: shown in the window so its filter can be checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    pub title: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// Why it couldn't be added, when it couldn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at: u64,
}

/// A feed's state between checks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedState {
    /// The address these entries were seen at: a feed given a new address starts again.
    #[serde(default)]
    pub url: String,
    /// Where the feed itself is, when `url` is the page of a YouTube channel or playlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The feed has been read once, so an entry not seen before is a new one. What it listed then
    /// doesn't say so: a search that finds nothing yet lists nothing.
    #[serde(default)]
    pub primed: bool,
    /// Keys of the entries seen, those longest off the feed first.
    #[serde(default)]
    pub seen: VecDeque<String>,
    /// When it was last checked (Unix seconds), whatever came of it.
    #[serde(default)]
    pub checked: Option<u64>,
    /// Why the last check failed, if it did.
    #[serde(default)]
    pub error: Option<String>,
    /// The feed's own title, as it last gave it.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub taken: VecDeque<Taken>,
}

/// Every feed's state, saved in `feeds.json`.
pub(crate) struct Store {
    file: PathBuf,
    pub(crate) states: Mutex<BTreeMap<u32, FeedState>>,
    /// Feeds being checked now, so the timer and a click don't check one twice at once.
    pub(crate) busy: Mutex<HashSet<u32>>,
    /// Held while the file is written: two checks ending together must not write it at once.
    saving: Mutex<()>,
}

/// A feed marked as being checked, until dropped: however the check ends, it can be checked again.
struct Busy(Manager, u32);

impl Busy {
    fn mark(m: &Manager, id: u32) -> Option<Busy> {
        m.0.feeds.busy.lock().unwrap().insert(id).then(|| Busy(m.clone(), id))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0 .0.feeds.busy.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1);
    }
}

impl Store {
    pub(crate) fn load(data_dir: &Path) -> Store {
        let file = data_dir.join("feeds.json");
        let mut states: BTreeMap<u32, FeedState> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // From before `primed` was kept: read once, if anything was seen or its check went well.
        for st in states.values_mut() {
            st.primed |= !st.seen.is_empty() || st.checked.is_some() && st.error.is_none();
        }
        Store { file, states: Mutex::new(states), busy: Mutex::default(), saving: Mutex::default() }
    }

    fn save(&self) {
        let _one = self.saving.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = serde_json::to_vec_pretty(&*self.states.lock().unwrap_or_else(|p| p.into_inner()));
        if let Ok(b) = bytes {
            if let Err(e) = crate::store::write_atomic(&self.file, &b) {
                tracing::warn!("cannot save the feeds' state: {e:#}");
            }
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What one check did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Checked {
    /// Entries in the feed now.
    pub entries: usize,
    /// Of those, not seen before.
    pub new: usize,
    /// Of those, added as downloads.
    pub added: usize,
    /// The first check: what was there is remembered, not downloaded.
    pub first: bool,
}

/// An entry, and whether the filter would take it.
#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    #[serde(flatten)]
    pub entry: Entry,
    pub matches: bool,
}

impl Manager {
    /// Where the feed at `address` is, when that is the page of a YouTube channel or playlist. A channel
    /// given by its name is looked up with yt-dlp.
    async fn feed_source(&self, address: &str) -> Result<Option<String>> {
        let page = match youtube(address) {
            None => return Ok(None),
            Some(YouTube::Feed(f)) => return Ok(Some(f)),
            Some(YouTube::Named(p)) => p,
        };
        let v = crate::media::ytdlp_json(self, &["--flat-playlist", "--playlist-items", "1"], &page).await.context("cannot look up that YouTube channel")?;
        let id = v["channel_id"].as_str().filter(|i| i.starts_with("UC")).context("yt-dlp finds no channel at that address")?;
        Ok(match youtube(&format!("https://www.youtube.com/channel/{id}")) {
            Some(YouTube::Feed(f)) => Some(f),
            _ => None,
        })
    }

    /// Fetch and read a feed.
    async fn fetch_feed(&self, url: &str) -> Result<(String, Vec<Entry>)> {
        let r = self.http().get(url.trim()).header(reqwest::header::ACCEPT, "application/rss+xml, application/atom+xml, application/xml;q=0.9, */*;q=0.8").send().await.context("cannot reach the feed")?;
        let status = r.status();
        if !status.is_success() {
            bail!("the feed answered {status}");
        }
        if r.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            bail!("the feed is larger than {} MiB", MAX_BYTES >> 20);
        }
        let mut body = Vec::new();
        let mut stream = r.bytes_stream();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            body.extend_from_slice(&chunk.context("the feed broke off")?);
            if body.len() > MAX_BYTES {
                bail!("the feed is larger than {} MiB", MAX_BYTES >> 20);
            }
        }
        let text = String::from_utf8_lossy(&body);
        parse(text.trim_start_matches('\u{feff}'))
    }

    /// A feed's entries, each marked with whether `include` and `exclude` would take it: for
    /// trying a filter before saving it.
    pub async fn preview_feed(&self, url: &str, include: &str, exclude: &str) -> Result<(String, Vec<Preview>)> {
        let source = self.feed_source(url).await?;
        let (title, entries) = self.fetch_feed(source.as_deref().unwrap_or(url)).await?;
        let list = entries.into_iter().map(|e| Preview { matches: e.link.is_some() && matches(&e.title, include, exclude), entry: e }).collect();
        Ok((title, list))
    }

    /// The feeds' states, by feed.
    pub fn feed_states(&self) -> BTreeMap<u32, FeedState> {
        self.0.feeds.states.lock().unwrap().clone()
    }

    /// Check feed `id` now: add each new entry that matches. Errors are kept in its state too. The
    /// check goes on to its end when its caller leaves (a window that was closed).
    pub async fn check_feed(&self, id: u32) -> Result<Checked> {
        let Some(def) = self.settings().feeds.into_iter().find(|f| f.id == id) else { bail!("there is no feed {id}") };
        let Some(busy) = Busy::mark(self, id) else { bail!("{} is being checked already", def.name) };
        let me = self.clone();
        let check = tokio::spawn(async move {
            let _busy = busy;
            let r = me.check_feed_inner(&def).await;
            {
                let mut states = me.0.feeds.states.lock().unwrap();
                let st = states.entry(id).or_default();
                st.checked = Some(now());
                st.error = r.as_ref().err().map(|e| format!("{e:#}"));
            }
            me.0.feeds.save();
            r
        });
        check.await.map_err(|e| anyhow!("the check stopped: {e}"))?
    }

    async fn check_feed_inner(&self, def: &FeedDef) -> Result<Checked> {
        let found = self.0.feeds.states.lock().unwrap().get(&def.id).filter(|s| s.url == def.url.trim()).and_then(|s| s.source.clone());
        let source = match found {
            Some(s) => Some(s),
            None => self.feed_source(&def.url).await?,
        };
        let (title, entries) = self.fetch_feed(source.as_deref().unwrap_or(&def.url)).await?;
        // Which entries are new is decided under the lock; the adding after.
        let (first, new, wanted) = {
            let mut states = self.0.feeds.states.lock().unwrap();
            let st = states.entry(def.id).or_default();
            if st.url != def.url.trim() {
                // A new address is a new feed: its entries are all unseen, and the first-check
                // rule applies again.
                *st = FeedState { url: def.url.trim().to_string(), ..Default::default() };
            }
            let first = !std::mem::replace(&mut st.primed, true);
            st.title = title;
            st.source = source;
            let known: HashSet<String> = st.seen.iter().cloned().collect();
            // What the feed still lists goes to the back, so that what is forgotten is always
            // something it no longer lists.
            let listed: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();
            st.seen.retain(|k| !listed.contains(k.as_str()));
            let (mut new, mut wanted, mut looked_at) = (0, Vec::new(), HashSet::new());
            for e in &entries {
                if !looked_at.insert(e.key.as_str()) {
                    continue;
                }
                if !known.contains(&e.key) {
                    new += 1;
                    // One to be added counts as seen once that is done, not before: reIDM may be
                    // closed in between, and nobody would have it.
                    if (!first || def.take_existing) && e.link.is_some() && matches(&e.title, &def.include, &def.exclude) {
                        wanted.push(e.clone());
                        continue;
                    }
                }
                st.seen.push_back(e.key.clone());
            }
            while st.seen.len() > KEPT.max(entries.len()) {
                st.seen.pop_front();
            }
            (first, new, wanted)
        };
        let mut out = Checked { entries: entries.len(), new, added: 0, first };
        if first && !def.take_existing {
            tracing::info!("feed {}: first check, {} entries remembered", def.name, entries.len());
            return Ok(out);
        }
        // Oldest first, as feeds list newest first: the queue then keeps the feed's order.
        for e in wanted.into_iter().rev() {
            let Some(link) = e.link.clone() else { continue };
            let req = Request { url: link.clone(), dir: def.dir.clone().filter(|d| !d.as_os_str().is_empty()), ..Default::default() };
            let opts = AddOptions { queue: def.queue, ..Default::default() };
            let me = self.clone();
            let added = tokio::task::spawn_blocking(move || me.add_with(me.pasted(req), opts)).await.map_err(|e| anyhow!("{e}")).and_then(|r| r);
            // The folder can't be written (a drive that isn't there now): tried again next time.
            let for_now = added.as_ref().is_err_and(|e| e.downcast_ref::<std::io::Error>().is_some());
            let taken = match &added {
                Ok(o) => {
                    out.added += 1;
                    Taken { title: e.title.clone(), url: link, id: Some(o.id), error: None, at: now() }
                }
                Err(err) => Taken { title: e.title.clone(), url: link, id: None, error: Some(format!("{err:#}")), at: now() },
            };
            tracing::info!("feed {}: {} — {}", def.name, e.title, taken.error.as_deref().unwrap_or("added"));
            let mut states = self.0.feeds.states.lock().unwrap();
            let st = states.entry(def.id).or_default();
            if !for_now {
                st.seen.push_back(e.key.clone());
            }
            // What an earlier try said of it is out of date.
            st.taken.retain(|t| t.id.is_some() || t.url != taken.url);
            st.taken.push_front(taken);
            st.taken.truncate(RECENT);
        }
        Ok(out)
    }

    /// The feeds whose time has come, enabled and not being checked: the scheduler's question.
    pub fn feeds_due(&self) -> Vec<u32> {
        let at = now();
        let states = self.0.feeds.states.lock().unwrap();
        let busy = self.0.feeds.busy.lock().unwrap();
        self.settings()
            .feeds
            .iter()
            .filter(|f| f.enabled && !busy.contains(&f.id))
            .filter(|f| states.get(&f.id).and_then(|s| s.checked).is_none_or(|c| at.saturating_sub(c) >= u64::from(f.every_mins) * 60))
            .map(|f| f.id)
            .collect()
    }

    /// Forget the state of feeds no longer in the settings.
    pub(crate) fn feeds_changed(&self) {
        let ids: Vec<u32> = self.settings().feeds.iter().map(|f| f.id).collect();
        let gone = {
            let mut states = self.0.feeds.states.lock().unwrap();
            let before = states.len();
            states.retain(|id, _| ids.contains(id));
            before != states.len()
        };
        if gone {
            self.0.feeds.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_atom_and_rdf_are_read_with_the_best_link() {
        let rss = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:torrent="http://xmlns.ezrss.it/0.1/" xmlns:media="http://search.yahoo.com/mrss/">
<channel><title>Releases &amp; more</title><link>https://example.com/</link>
<item><title>Episode 2 — 1080p</title><link>https://example.com/ep2</link><guid isPermaLink="false">ep-2</guid>
  <enclosure url="https://cdn.example.com/ep2.mp3?a=1&amp;b=2" length="1" type="audio/mpeg"/><pubDate>Thu, 10 Dec 2026 10:00:00 GMT</pubDate></item>
<item><title><![CDATA[Show S01E01 <720p>]]></title><link>https://example.com/t/1</link>
  <torrent:magnetURI>magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567</torrent:magnetURI></item>
<item><title>Clip</title><media:content url="https://cdn.example.com/clip.mp4" type="video/mp4"/></item>
<item><title>Just a page &#8211; read it</title><link>https://example.com/page</link></item>
</channel></rss>"#;
        let (title, e) = parse(rss).unwrap();
        assert_eq!(title, "Releases & more");
        assert_eq!(e.len(), 4);
        assert_eq!((e[0].title.as_str(), e[0].link.as_deref(), e[0].key.as_str()), ("Episode 2 — 1080p", Some("https://cdn.example.com/ep2.mp3?a=1&b=2"), "ep-2"));
        assert_eq!(e[0].date.as_deref(), Some("Thu, 10 Dec 2026 10:00:00 GMT"));
        assert_eq!(e[1].title, "Show S01E01 <720p>");
        assert!(e[1].link.as_deref().unwrap().starts_with("magnet:?xt=urn:btih:"), "a magnet link beats the page");
        assert_eq!(e[1].key, e[1].link.clone().unwrap(), "no guid: the link tells it apart");
        assert_eq!(e[2].link.as_deref(), Some("https://cdn.example.com/clip.mp4"));
        assert_eq!((e[3].title.as_str(), e[3].link.as_deref()), ("Just a page – read it", Some("https://example.com/page")));

        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title type="text">Builds</title>
<entry><title>v2.0</title><id>tag:example.com,2026:2</id><updated>2026-12-10T10:00:00Z</updated>
  <link rel="alternate" href="https://example.com/v2"/><link rel="enclosure" href="https://example.com/v2.zip"/></entry>
<entry><title>v1.0</title><id>tag:example.com,2026:1</id><link href="https://example.com/v1"/></entry></feed>"#;
        let (title, e) = parse(atom).unwrap();
        assert_eq!(title, "Builds");
        assert_eq!((e[0].link.as_deref(), e[0].key.as_str()), (Some("https://example.com/v2.zip"), "tag:example.com,2026:2"));
        assert_eq!(e[1].link.as_deref(), Some("https://example.com/v1"));

        let rdf = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/">
<channel rdf:about="https://example.com/"><title>Old style</title></channel>
<item rdf:about="https://example.com/a.pdf"><title>A</title></item></rdf:RDF>"#;
        let (title, e) = parse(rdf).unwrap();
        assert_eq!(title, "Old style");
        assert_eq!(e[0].link.as_deref(), Some("https://example.com/a.pdf"));

        assert!(parse("<html><body>Not found</body></html>").is_err());
        assert!(parse("").is_err());
        assert!(parse("{\"json\": true}").is_err());
    }

    #[test]
    fn a_youtube_channel_or_playlist_leads_to_its_feed() {
        let feed = |q: &str| Some(YouTube::Feed(format!("https://www.youtube.com/feeds/videos.xml?{q}")));
        let named = |p: &str| Some(YouTube::Named(format!("https://www.youtube.com/{p}")));
        for (address, want) in [
            ("https://www.youtube.com/channel/UCabc-_123/videos", feed("channel_id=UCabc-_123")),
            ("https://www.youtube.com/playlist?list=PLabc", feed("playlist_id=PLabc")),
            ("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLabc&index=2", feed("playlist_id=PLabc")),
            ("https://m.youtube.com/@some.body/videos", named("@some.body")),
            ("https://www.youtube.com/user/somebody", named("user/somebody")),
            ("https://www.youtube.com/feeds/videos.xml?channel_id=UCabc", None),
            ("https://www.youtube.com/watch?v=dQw4w9WgXcQ", None),
            ("https://example.com/@some.body", None),
            ("https://example.com/feed.xml", None),
        ] {
            assert_eq!(youtube(address), want, "{address}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_channel_by_its_name_is_looked_up_once() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("reidm-feed-channel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tools = dir.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        for (name, body) in [("yt-dlp", "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/runs.txt\"\necho '{\"channel_id\": \"UCabc\", \"title\": \"x\"}'\n"), ("deno", "#!/bin/sh\n")] {
            std::fs::write(tools.join(name), body).unwrap();
            std::fs::set_permissions(tools.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for stamp in ["yt-dlp.version", "deno.version"] {
            std::fs::write(tools.join(stamp), "test").unwrap();
        }
        let m = Manager::open(&dir, dir.join("dl"), 2).unwrap();
        assert_eq!(m.feed_source("https://www.youtube.com/@some.body/videos").await.unwrap().as_deref(), Some("https://www.youtube.com/feeds/videos.xml?channel_id=UCabc"));
        assert_eq!(m.feed_source("https://www.youtube.com/channel/UCxyz").await.unwrap().as_deref(), Some("https://www.youtube.com/feeds/videos.xml?channel_id=UCxyz"));
        assert_eq!(m.feed_source("https://example.com/rss").await.unwrap(), None);
        let runs = std::fs::read_to_string(tools.join("runs.txt")).unwrap();
        assert_eq!(runs.lines().count(), 1, "only the name needs yt-dlp: {runs}");
        assert!(runs.trim_end().ends_with("-- https://www.youtube.com/@some.body"), "{runs}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_filter_needs_every_word_and_none_of_the_others() {
        assert!(matches("Show S01E05 1080p WEB", "show, 1080p", ""));
        assert!(!matches("Show S01E05 720p WEB", "show, 1080p", ""));
        assert!(matches("Show S01E05 720p WEB", "show, 1080p|720p", ""));
        assert!(!matches("Show S01E05 1080p CAM", "show", "cam, ts"));
        assert!(matches("anything", "", ""));
        assert!(matches("Podcast Episode", " , ", " "), "empty terms are ignored");
    }

    #[test]
    fn feeds_that_could_never_work_are_refused() {
        let f = |id: u32, url: &str| FeedDef { id, name: format!("F{id}"), url: url.into(), enabled: true, every_mins: 30, include: String::new(), exclude: String::new(), queue: None, dir: None, take_existing: false };
        assert!(validate(&[f(1, "https://example.com/rss")], &[]).is_ok());
        assert!(validate(&[f(1, "ftp://example.com/rss")], &[]).is_err());
        assert!(validate(&[f(1, "https://a/rss"), f(1, "https://b/rss")], &[]).is_err());
        assert!(validate(&[FeedDef { every_mins: 1, ..f(1, "https://a/rss") }], &[]).is_err());
        assert!(validate(&[FeedDef { queue: Some(4), ..f(1, "https://a/rss") }], &[]).is_err());
        assert!(validate(&[FeedDef { queue: Some(1), ..f(1, "https://a/rss") }], &[]).is_ok());
        assert!(validate(&[FeedDef { dir: Some("relative".into()), ..f(1, "https://a/rss") }], &[]).is_err());
    }
}
