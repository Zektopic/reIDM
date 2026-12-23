//! The whole download list in one file, to keep or to take to another computer: each
//! download's address, where it was saved, whether it finished, and how it was set up. Imported,
//! a finished download whose file is there is listed as finished, without downloading it again;
//! the others come back paused, to start when the user says.
//!
//! Cookies, passwords and the browser's identity are left out: the file is meant to be copied
//! around, and they would be stale on another computer anyway. So is the password in an address
//! (`ftp://me:secret@…`), unless the user asks for it. An unfinished download starts
//! again from the beginning there, since its part file stays behind.

use super::*;

/// What the file says it is, so a list from something else is recognised and refused.
pub const FORMAT: &str = "reidm-list";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ListFile {
    pub format: String,
    pub version: u32,
    /// When it was written, in seconds since 1970.
    pub exported: u64,
    /// How many addresses had a password that isn't in this file.
    #[serde(default, skip_serializing_if = "is_none_left_out")]
    pub passwords_left_out: usize,
    pub downloads: Vec<Entry>,
}

fn is_none_left_out(n: &usize) -> bool {
    *n == 0
}

/// `url` without the password in it; `None` when it has none. The user name stays, to say whose
/// password is to be put back.
pub fn without_password(url: &str) -> Option<String> {
    let mut u = url::Url::parse(url).ok().filter(|u| u.password().is_some())?;
    u.set_password(None).ok()?;
    Some(u.to_string())
}

/// `urls`, each without its password, and how many had one.
pub fn without_passwords(urls: Vec<String>) -> (Vec<String>, usize) {
    let mut n = 0;
    let urls = urls
        .into_iter()
        .map(|u| {
            let bare = without_password(&u);
            n += usize::from(bare.is_some());
            bare.unwrap_or(u)
        })
        .collect();
    (urls, n)
}

/// One download as the file keeps it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Entry {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referer: Option<String>,
    /// Where its file is (or was to be) saved: a torrent of several files, its folder.
    pub path: PathBuf,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default)]
    pub added: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Media>,
    /// A torrent's files chosen, by index; all when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent_files: Option<Vec<usize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<Checksum>,
    /// In *Download Later*, or a named queue (by name: numbers differ between computers).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scheduled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<usize>,
}

/// What an import did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportReport {
    /// Listed as finished: their files are where the list says.
    pub finished: usize,
    /// Added paused, to download.
    pub paused: usize,
    /// Already in the list.
    pub already: usize,
    /// Those that could not be added, and why.
    pub failed: Vec<String>,
}

/// The file name in a path written on any system: a list from Windows names `C:\…\a.zip`, which
/// elsewhere is one long name.
pub(crate) fn name_of(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    s.rsplit(['/', '\\']).next().map(str::to_string).filter(|n| !n.is_empty())
}

impl ListFile {
    /// Whether this is a list, and one this reIDM can read.
    pub(crate) fn check(&self) -> Result<()> {
        if self.format != FORMAT {
            bail!("this is not a reIDM list (it says {:?})", self.format);
        }
        if self.version > 1 {
            bail!("this list was written by a newer reIDM (format {}); update reIDM to import it", self.version);
        }
        Ok(())
    }
}

impl Manager {
    /// The whole list, as [`ListFile`]; with the passwords that are part of addresses only when
    /// asked for.
    pub fn export_list(&self, passwords: bool) -> ListFile {
        let s = self.settings();
        let queue_name = |id: Option<u32>| id.and_then(|q| s.queues.iter().find(|d| d.id == q).map(|d| d.name.clone()));
        let mut items = self.list();
        items.sort_by_key(|i| i.id);
        let mut passwords_left_out = 0;
        if !passwords {
            for r in items.iter_mut().map(|i| &mut i.request) {
                if let Some(bare) = without_password(&r.url) {
                    r.url = bare;
                    passwords_left_out += 1;
                }
                if let Some(bare) = r.referer.as_deref().and_then(without_password) {
                    r.referer = Some(bare);
                }
            }
        }
        let downloads = items
            .iter()
            .map(|i| Entry {
                url: i.request.url.clone(),
                referer: i.request.referer.clone(),
                path: i.path.clone(),
                done: i.status == Status::Done,
                size: i.size,
                added: i.added,
                finished_at: i.finished_at,
                media: i.request.media.clone(),
                torrent_files: i.request.torrent.as_ref().and_then(|t| t.files.clone()),
                checksum: i.request.checksum.clone(),
                scheduled: i.scheduled,
                queue: queue_name(i.queue),
                speed_limit: i.speed_limit,
                max_connections: i.max_connections,
            })
            .collect();
        ListFile { format: FORMAT.into(), version: 1, exported: now_secs(), passwords_left_out, downloads }
    }

    /// Add a [`ListFile`]'s downloads to the list, each once.
    pub fn import_list(&self, file: &ListFile) -> Result<ImportReport> {
        self.import_list_with(file, |_, _, _| {})
    }

    /// The same; `new` hears of each download added: its place in the file, its number here, and
    /// whether it came back finished.
    pub(crate) fn import_list_with(&self, file: &ListFile, mut new: impl FnMut(usize, u64, bool)) -> Result<ImportReport> {
        file.check()?;
        let queues = self.settings().queues;
        // What is listed already is left exactly as it is. Asking `add` would not do: a
        // finished download whose file has moved would be set to download again.
        let mut known: HashSet<String> = self.list().iter().filter_map(|i| link_key(&i.request.url)).collect();
        let mut report = ImportReport::default();
        for (n, e) in file.downloads.iter().enumerate() {
            let key = link_key(&e.url);
            if key.as_ref().is_some_and(|k| known.contains(k)) {
                report.already += 1;
                continue;
            }
            known.extend(key);
            match self.import_entry(e, &queues) {
                Ok(None) => report.already += 1,
                Ok(Some((id, done))) => {
                    new(n, id, done);
                    *(if done { &mut report.finished } else { &mut report.paused }) += 1;
                }
                Err(err) => report.failed.push(format!("{}: {err:#}", e.url)),
            }
        }
        Ok(report)
    }

    /// `None` when it is already in the list; otherwise its number, and whether it came back finished.
    fn import_entry(&self, e: &Entry, queues: &[QueueDef]) -> Result<Option<(u64, bool)>> {
        // Its folder, if this computer has it; otherwise the download folder, by type.
        let dir = e.path.parent().filter(|d| d.is_absolute() && d.is_dir()).map(Path::to_path_buf);
        let req = Request {
            url: e.url.clone(),
            referer: e.referer.clone(),
            filename: name_of(&e.path),
            dir,
            media: e.media.clone(),
            torrent: e.torrent_files.clone().map(|files| TorrentRequest { files: Some(files), ..Default::default() }),
            checksum: e.checksum.clone(),
            ..Default::default()
        };
        let queue = e.queue.as_ref().and_then(|n| queues.iter().find(|q| q.name.eq_ignore_ascii_case(n)).map(|q| q.id));
        let o = self.add_with(req, AddOptions { later: true, queue, ..Default::default() })?;
        if !matches!(o.outcome, Outcome::New) {
            return Ok(None);
        }
        // Finished, with its file where the list says: listed as finished, where it is. Only a
        // torrent's download can be a folder; a list naming any other must not make it one,
        // since removing the download with its files would then take the folder.
        let torrent = e.torrent_files.is_some() || torrent::is_torrent_url(&e.url);
        let here = e.done && e.path.is_absolute() && e.path.metadata().is_ok_and(|m| m.is_file() || (torrent && m.is_dir()));
        {
            let mut db = self.0.db.lock().unwrap();
            if let Some(it) = db.items.get_mut(&o.id) {
                if e.added > 0 {
                    it.added = e.added;
                }
                it.speed_limit = e.speed_limit.filter(|l| *l > 0);
                it.max_connections = e.max_connections.map(|n| n.clamp(1, settings::MAX_CONNECTIONS));
                if here {
                    let len = std::fs::metadata(&e.path).ok().filter(|m| m.is_file()).map(|m| m.len());
                    it.path = e.path.clone();
                    it.status = Status::Done;
                    it.size = e.size.or(len);
                    it.downloaded = it.size.unwrap_or(0);
                    it.finished_at = e.finished_at.or(Some(now_secs()));
                    it.scheduled = false;
                    it.queue = None;
                } else {
                    it.scheduled = e.scheduled || queue.is_some();
                }
            }
        }
        self.save_now();
        Ok(Some((o.id, here)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_in_a_path_from_any_system() {
        assert_eq!(name_of(Path::new("C:\\Users\\me\\Downloads\\a b.zip")).as_deref(), Some("a b.zip"));
        assert_eq!(name_of(Path::new("/home/me/Downloads/c.iso")).as_deref(), Some("c.iso"));
        assert_eq!(name_of(Path::new("")), None);
    }
}
