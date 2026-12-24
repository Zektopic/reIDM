//! Everything of reIDM's in one ZIP file, to keep or to take to another computer: the list, the
//! options, queues, rules and feeds, and, if wanted, what unfinished downloads have so far.
//!
//! Left out: cookies, passwords and tokens, which don't belong in a file that is copied around, and
//! the options that open reIDM to others or belong to this computer (remote control, aria2 RPC,
//! the proxy, the temporary folder). See [`OPTIONS`].
//!
//! A backup that is restored comes from outside. Nothing in it names a place to write to: part
//! files go into reIDM's own folder under names made here, folders are used only when this
//! computer has them, and every size is checked against what is really in the file.

use super::*;
use crate::category::OwnCategory;
use crate::listfile::{self, ImportReport, ListFile};
use std::io::{Read, Write};
use zip::write::SimpleFileOptions;

const LIST: &str = "list.json";
const SETTINGS: &str = "settings.json";
/// More than any list or options come to: a file that unpacks to more is made to.
const MOST_JSON: u64 = 256 << 20;
const MOST_RANGES: usize = 100_000;

/// The options that go along; any other in a file is passed over.
const OPTIONS: &[&str] = &[
    "connections", "max_concurrent", "speed_limit", "limit_enabled", "schedule", "sort_by_category", "seed_ratio", "torrents", "seed_hours", "seed_idle_minutes", "upload_limit", "torrent_leave_out", "torrent_trackers", "keep_server_date", "keep_statistics", "forget_finished_after_days",
    "performance", "write_buffer_kib", "retries", "retry_wait_secs", "idle_timeout_secs", "connect_timeout_secs", "continue_at_start", "retry_failed", "keep_awake", "keep_awake_seeding",
    "min_free_space_mib", "video_subtitles", "video_auto_subtitles", "video_embed_subtitles", "video_sponsorblock", "video_default", "video_metadata", "video_name", "ytdlp_nightly", "extract_archives", "extract_then_trash", "browser_cookies", "pause_when_metered",
    "data_quota_mib", "data_quota_per",
];

/// What an unfinished download has: the ranges, whose bytes are in the entry beside this one, one
/// after the other.
#[derive(Serialize, Deserialize)]
struct Part {
    /// Whose it is, by its place in the list.
    download: usize,
    size: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    /// First byte, last byte, and how many of them are there.
    ranges: Vec<(u64, u64, u64)>,
}

/// The parts of the settings that are lists: joined to what there is, not put in its place.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Lists {
    default_dir: Option<PathBuf>,
    category_dirs: BTreeMap<Category, PathBuf>,
    categories: Vec<OwnCategory>,
    category_types: BTreeMap<Category, Vec<String>>,
    queues: Vec<QueueDef>,
    rules: Vec<rules::Rule>,
    feeds: Vec<feeds::FeedDef>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackupReport {
    pub downloads: usize,
    /// Unfinished downloads whose data is in the file.
    pub parts: usize,
    /// Addresses that had a password.
    pub passwords_left_out: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RestoreReport {
    #[serde(flatten)]
    pub list: ImportReport,
    /// Unfinished downloads that carry on where they were.
    pub carried_on: usize,
    /// Whether the options were taken over.
    pub options: bool,
}

fn json<T: serde::de::DeserializeOwned>(z: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Result<T> {
    let e = z.by_name(name).with_context(|| format!("this is not a backup of reIDM's: it has no {name}"))?;
    let mut b = Vec::new();
    e.take(MOST_JSON + 1).read_to_end(&mut b).context("the backup is damaged")?;
    if b.len() as u64 > MOST_JSON {
        bail!("{name} in the backup is too large to be reIDM's");
    }
    serde_json::from_slice(&b).with_context(|| format!("{name} in the backup can't be read"))
}

/// Whether `ranges` can be what is there of a file of `size` bytes: in order, apart, within it.
fn sound(p: &Part) -> bool {
    let mut next = 0;
    p.size > 0
        && i64::try_from(p.size).is_ok()
        && (1..=MOST_RANGES).contains(&p.ranges.len())
        && p.ranges.iter().all(|&(a, b, done)| {
            // Without a gap: what no range covers would never be fetched.
            let ok = a == next && a <= b && b < p.size && done <= b - a + 1;
            next = b.saturating_add(1);
            ok
        })
        && next == p.size
}

impl Manager {
    /// Write the backup to `to`; over what is there only with `replace`. With `unfinished`, the data of unfinished
    /// downloads too; not that of videos and torrents, which their own programs keep.
    pub fn back_up(&self, to: &Path, unfinished: bool, replace: bool) -> Result<BackupReport> {
        if !to.is_absolute() {
            bail!("the backup needs a full path, not {}", to.display());
        }
        if !replace && to.symlink_metadata().is_ok() {
            bail!("{} exists already", to.display());
        }
        // Under another name until it is whole: one that fails half way must not cost the last one.
        let mut half = to.as_os_str().to_owned();
        half.push(".part");
        let half = PathBuf::from(half);
        // Private from the start: addresses can hold a key to what they lead to.
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let r = o.open(&half).map_err(anyhow::Error::from).and_then(|f| self.write_backup(f, unfinished)).and_then(|r| Ok(std::fs::rename(&half, to).map(|_| r)?));
        if r.is_err() {
            let _ = std::fs::remove_file(&half);
        }
        r.with_context(|| format!("cannot write the backup to {}", to.display()))
    }

    fn write_backup(&self, f: std::fs::File, unfinished: bool) -> Result<BackupReport> {
        let list = self.export_list(false);
        let s = self.settings();
        let mut report = BackupReport { downloads: list.downloads.len(), parts: 0, passwords_left_out: list.passwords_left_out };
        let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
        let packed = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file(LIST, packed)?;
        z.write_all(&serde_json::to_vec_pretty(&list)?)?;

        let mut lists = Lists { default_dir: Some(s.default_dir.clone()), category_dirs: s.category_dirs.clone(), categories: s.categories.clone(), category_types: s.category_types.clone(), queues: s.queues.clone(), rules: s.rules.clone(), feeds: s.feeds.clone() };
        for f in &mut lists.feeds {
            if let Some(bare) = listfile::without_password(&f.url) {
                f.url = bare;
                report.passwords_left_out += 1;
            }
        }
        let mut options = serde_json::to_value(&s)?;
        let options = options.as_object_mut().context("no settings")?;
        options.retain(|k, _| OPTIONS.contains(&k.as_str()));
        if let serde_json::Value::Object(l) = serde_json::to_value(&lists)? {
            options.extend(l);
        }
        z.start_file(SETTINGS, packed)?;
        z.write_all(&serde_json::to_vec_pretty(&options)?)?;

        if unfinished {
            // As the list has them, not as a running transfer does: what it says is on disk.
            let items: Vec<Item> = self.0.db.lock().unwrap().items.values().map(|i| (**i).clone()).collect();
            for it in &items {
                // The list may have changed since it was written above.
                let Some(n) = list.downloads.iter().position(|e| e.path == it.path) else { continue };
                let Some((part, mut from)) = self.part_to_keep(it) else { continue };
                let ranges = part.ranges.clone();
                z.start_file(format!("parts/{}.json", report.parts), packed)?;
                z.write_all(&serde_json::to_vec(&Part { download: n, ..part })?)?;
                z.start_file(format!("parts/{}.data", report.parts), SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true))?;
                for (a, _, done) in ranges {
                    std::io::Seek::seek(&mut from, std::io::SeekFrom::Start(a))?;
                    let n = std::io::copy(&mut (&mut from).take(done), &mut z)?;
                    if n != done {
                        bail!("the unfinished data of {} could not be read whole", it.path.display());
                    }
                }
                report.parts += 1;
            }
        }
        let f = z.finish()?.into_inner().map_err(|e| e.into_error())?;
        crate::disk::flush(&f)?;
        Ok(report)
    }

    /// What there is of `it` for a backup, with its open file.
    fn part_to_keep(&self, it: &Item) -> Option<(Part, std::fs::File)> {
        let plain = it.request.media.is_none() && it.request.torrent.is_none();
        let had: u64 = it.segments.iter().map(|s| s.done).sum();
        if !plain || it.status == Status::Done || it.placed || !it.resumable || had == 0 {
            return None;
        }
        let mut ranges: Vec<_> = it.segments.iter().map(|s| (s.start, s.end, s.done)).collect();
        ranges.sort_unstable();
        let part = Part { download: 0, size: it.size?, etag: it.etag.clone(), last_modified: it.last_modified.clone(), ranges };
        // Opened now: moved into place meanwhile, the file is the same one.
        let f = std::fs::File::open(self.begun(it)?).ok()?;
        sound(&part).then_some((part, f))
    }

    /// Put the backup at `from` into this reIDM. Nothing in the list is replaced: a download that
    /// is there already stays as it is. With `options`, the options become the backup's; queues,
    /// rules and feeds are added to those there are.
    pub fn restore(&self, from: &Path, options: bool) -> Result<RestoreReport> {
        let f = std::fs::File::open(from).with_context(|| format!("cannot read {}", from.display()))?;
        let mut z = zip::ZipArchive::new(f).context("this is not a backup of reIDM's: it is no ZIP file, or a damaged one")?;
        let list: ListFile = json(&mut z, LIST)?;
        list.check()?;
        if options {
            // Before the list, whose downloads name queues.
            let saved: serde_json::Map<String, serde_json::Value> = json(&mut z, SETTINGS)?;
            self.restore_options(saved)?;
        }
        let mut added: HashMap<usize, u64> = HashMap::new();
        let report = self.import_list_with(&list, |n, id, done| {
            if !done {
                added.insert(n, id);
            }
        })?;
        let mut carried_on = 0;
        for n in 0.. {
            let name = format!("parts/{n}.json");
            if z.index_for_name(&name).is_none() {
                break;
            }
            // One that can't be used costs that download its head start, and nothing else.
            match json::<Part>(&mut z, &name).and_then(|p| match added.remove(&p.download) {
                Some(id) => self.restore_part(&mut z, n, id, p).map(|_| true),
                None => Ok(false),
            }) {
                Ok(carries_on) => carried_on += usize::from(carries_on),
                Err(e) => tracing::warn!("a backup's unfinished download starts again: {e:#}"),
            }
        }
        self.save_now();
        Ok(RestoreReport { list: report, carried_on, options })
    }

    fn restore_part(&self, z: &mut zip::ZipArchive<std::fs::File>, n: usize, id: u64, p: Part) -> Result<()> {
        if !sound(&p) {
            bail!("the ranges of part {n} don't fit its size");
        }
        let it = self.get(id).ok_or_else(|| anyhow!("vanished"))?;
        if it.request.media.is_some() || it.request.torrent.is_some() || it.part.is_some() {
            bail!("part {n} is not a file's");
        }
        let had: u64 = p.ranges.iter().map(|r| r.2).sum();
        let mut data = z.by_name(&format!("parts/{n}.data"))?;
        if data.size() != had {
            bail!("part {n} has {} bytes, not {had}", data.size());
        }
        let dir = self.data_dir().join("parts");
        let keep = self.settings().min_free_space_mib.saturating_mul(1 << 20);
        if disk::free_space(&dir).is_ok_and(|free| free < had.saturating_add(keep)) {
            bail!("no room for part {n}");
        }
        let part = (0..100)
            .map(|k| dir.join(part_name(&it, k)))
            .find_map(|p| match disk::create_part(&p, false) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                r => Some(r.map(|_| p)),
            })
            .context("no free name")??;
        let written = (|| -> Result<()> {
            let mut f = std::fs::OpenOptions::new().write(true).open(&part)?;
            for &(a, _, done) in &p.ranges {
                std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(a))?;
                if std::io::copy(&mut (&mut data).take(done), &mut f)? != done {
                    bail!("part {n} ends early");
                }
            }
            // To its end, where the ZIP's own checksum is compared.
            if std::io::copy(&mut (&mut data).take(1), &mut std::io::sink())? != 0 {
                bail!("part {n} is longer than it says");
            }
            crate::disk::flush(&f)?;
            Ok(())
        })();
        let mut db = self.0.db.lock().unwrap();
        match (written, db.items.get_mut(&id)) {
            // Unless it was started or removed meanwhile.
            (Ok(()), Some(slot)) if slot.status == Status::Paused && slot.segments.is_empty() && slot.part.is_none() => {
                slot.segments = p.ranges.iter().map(|&(a, b, done)| Segment { done, finished: done == b - a + 1, ..Segment::new(a, b) }).collect();
                slot.size = Some(p.size);
                slot.downloaded = had;
                slot.resumable = true;
                (slot.etag, slot.last_modified) = (p.etag, p.last_modified);
                slot.part = Some(part);
                Ok(())
            }
            (r, _) => {
                drop(db);
                let _ = std::fs::remove_file(&part);
                r.and_then(|_| bail!("the download changed meanwhile"))
            }
        }
    }

    fn restore_options(&self, mut saved: serde_json::Map<String, serde_json::Value>) -> Result<()> {
        let lists: Lists = serde_json::from_value(serde_json::Value::Object(saved.clone())).context("the backup's options can't be read")?;
        saved.retain(|k, _| OPTIONS.contains(&k.as_str()));
        let mut patch: SettingsPatch = serde_json::from_value(serde_json::Value::Object(saved)).context("the backup's options can't be read")?;
        let mine = self.settings();
        let here = |d: &PathBuf| d.is_absolute() && d.is_dir();
        patch.default_dir = lists.default_dir.filter(here);
        let dirs: BTreeMap<Category, PathBuf> = lists.category_dirs.into_iter().filter(|(_, d)| here(d)).collect();
        if !dirs.is_empty() {
            patch.category_dirs = Some(mine.category_dirs.clone().into_iter().chain(dirs).collect());
        }
        // Queues by name: their numbers are each computer's own.
        let mut queues = mine.queues.clone();
        let mut number: HashMap<u32, u32> = HashMap::from([(DEFAULT_QUEUE, DEFAULT_QUEUE)]);
        for q in lists.queues {
            let id = match queues.iter().find(|m| m.name.eq_ignore_ascii_case(q.name.trim())) {
                Some(m) => m.id,
                None => {
                    let id = queues.iter().map(|m| m.id).max().unwrap_or(DEFAULT_QUEUE) + 1;
                    queues.push(QueueDef { id, ..q.clone() });
                    id
                }
            };
            number.insert(q.id, id);
        }
        // A folder this computer doesn't have becomes one of that name among the downloads.
        let downloads = patch.default_dir.clone().unwrap_or(mine.default_dir.clone());
        let folder = |d: PathBuf| if here(&d) { Some(d) } else { listfile::name_of(&d).map(|n| downloads.join(sanitize_filename(&n))) };
        // Categories by name, like the queues; a type that has its place here keeps it.
        let (mut own, mut further) = (mine.categories.clone(), mine.category_types.clone());
        let mut taken: HashSet<String> = own.iter().flat_map(|c| &c.extensions).chain(further.values().flatten()).cloned().collect();
        for c in lists.categories.into_iter().map(OwnCategory::tidy) {
            if !own.iter().any(|m| m.name.eq_ignore_ascii_case(&c.name)) {
                let extensions = c.extensions.iter().filter(|e| taken.insert((*e).clone())).cloned().collect();
                own.push(OwnCategory { extensions, folder: c.folder.clone().filter(here), ..c });
            }
        }
        for (c, types) in crate::category::tidy_types(lists.category_types) {
            further.entry(c).or_default().extend(types.into_iter().filter(|e| taken.insert(e.clone())));
        }
        let named = |n: &String| crate::category::ALL.iter().map(|c| c.name()).chain(own.iter().map(|c| c.name.as_str())).any(|c| c.eq_ignore_ascii_case(n));
        let mut rules = mine.rules.clone();
        for r in lists.rules {
            let r = rules::Rule { folder: r.folder.and_then(folder), category: r.category.filter(named), queue: r.queue.and_then(|q| number.get(&q).copied()), ..r };
            if !rules.contains(&r) {
                rules.push(r);
            }
        }
        let mut feeds = mine.feeds.clone();
        for f in lists.feeds {
            if !feeds.iter().any(|m| m.url == f.url) {
                let id = feeds.iter().map(|m| m.id).max().unwrap_or(0) + 1;
                // What is in the feed now was there for the other computer, which has had it.
                feeds.push(feeds::FeedDef { id, dir: f.dir.and_then(folder), queue: f.queue.and_then(|q| number.get(&q).copied()), take_existing: false, ..f });
            }
        }
        (patch.queues, patch.rules, patch.feeds) = (Some(queues), Some(rules), Some(feeds));
        (patch.categories, patch.category_types) = (Some(own), Some(further));
        self.update_settings(patch).context("the backup's options were not taken over")
    }
}
