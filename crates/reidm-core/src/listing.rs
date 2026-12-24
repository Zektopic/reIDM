//! A whole folder: a web server's "Index of" page, or a folder on an FTP server, with the folders
//! in it, to be saved with the same folders on disk.
//!
//! The address given is where it ends as well as where it begins. A page is asked for its direct
//! children only: an address one name further down on the same server. Links up, to other sites, to
//! the page's own sorting (`?C=N;O=D`) and names that hold a separator are passed over, so whatever a
//! page says, nothing outside the folder is fetched and nothing outside the chosen folder is written.
//!
//! A public folder of Google Drive's is read the same way, from the page Google gives other sites to
//! embed. Its entries are known by their numbers; of the page only those and the names are used.

use crate::grabber::{self, Found};
use crate::{accepted, ftp, sanitize_filename, shared, torrent, AddOptions, AddOutcome, Manager, Request};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use url::Url;

/// How deep the folders in the folder are followed when nobody says, and at most.
pub const DEPTH: u32 = 10;
pub const MOST_DEPTH: u32 = 20;
/// The most files one folder gives: as many as one batch holds.
pub const MOST_FILES: usize = 10_000;
/// The most folders that are opened, each of which is a request.
const MOST_FOLDERS: usize = 2_000;
/// How long looking may take in all. What was found until then is given.
const LONGEST: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 150 });

/// The files of a folder and of the folders in it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FolderFiles {
    /// What the folder is called: the first part of every [`Found::folder`].
    pub name: String,
    pub files: Vec<Found>,
    /// How many folders were looked into, this one included.
    pub folders: usize,
    /// Folders that could not be read, or answered with a page of their own instead of a list.
    pub skipped: usize,
    /// Why there may be more files than these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
}

/// One of a folder's direct children.
#[derive(Debug, PartialEq)]
pub(crate) struct Entry {
    /// Its name, decoded.
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
}

/// Whether a server's name for a file or folder is one name and nothing else.
pub(crate) fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']) && !name.chars().any(char::is_control)
}

fn decoded(s: &str) -> String {
    crate::text_of(&percent_encoding::percent_decode_str(s).collect::<Vec<u8>>())
}

/// `u` without what follows the last `/` of its path: the folder it is, or is in.
fn folder_of(u: &Url) -> Url {
    let mut f = u.clone();
    f.set_query(None);
    f.set_fragment(None);
    let path = f.path().to_string();
    f.set_path(&path[..path.rfind('/').map_or(0, |i| i + 1)]);
    f
}

/// The direct child of `folder` that a link to `u` means: its name as it is in the address, and
/// whether it is a folder. `None` for anything else.
fn child(folder: &Url, u: &Url) -> Option<(String, bool)> {
    // `http` and `https` have different origins, as have two ports.
    if u.origin() != folder.origin() || u.query().is_some() {
        return None;
    }
    let rest = u.path().strip_prefix(folder.path())?;
    let (name, is_folder) = rest.strip_suffix('/').map_or((rest, false), |n| (n, true));
    (!name.contains('/') && plain_name(&decoded(name))).then(|| (name.to_string(), is_folder))
}

/// A size as listings write it: `1048576`, `1.2M`, `340K`. Rounded, except for plain bytes: it says
/// how much is to come, and nothing is checked against it.
fn size_of(word: &str) -> Option<u64> {
    let (n, unit) = match word.char_indices().find(|(_, c)| !c.is_ascii_digit() && *c != '.') {
        Some((i, _)) => word.split_at(i),
        None => return word.parse().ok(),
    };
    let shift = match unit.trim_end_matches(['B', 'b', 'i']) {
        "K" | "k" => 10,
        "M" => 20,
        "G" => 30,
        "T" => 40,
        _ => return None,
    };
    Some((n.parse::<f64>().ok()? * (1u64 << shift) as f64) as u64)
}

/// The links of a page, each with the text after it as far as the next one, without tags.
fn anchors(html: &str) -> Vec<(String, String)> {
    let clean = grabber::blank_non_markup(html);
    let lower = clean.to_ascii_lowercase();
    let mut at: Vec<usize> = lower.match_indices("<a").map(|(i, _)| i).filter(|i| lower.as_bytes().get(i + 2).is_some_and(u8::is_ascii_whitespace)).collect();
    at.push(clean.len());
    at.windows(2)
        .filter_map(|w| {
            let part = &clean[w[0]..w[1]];
            let (tag, rest) = part.split_at(part.find('>')?);
            let href = grabber::extract_links(tag).0.into_iter().next()?;
            let after = rest.to_ascii_lowercase().find("</a>").map_or("", |i| &rest[i + 4..]);
            // Not further than its own line or row of a table.
            let row = after.to_ascii_lowercase().find("</tr").unwrap_or(after.len());
            let after = after[..row].trim_start_matches(['\r', '\n']).lines().next().filter(|l| !l.contains("<td")).unwrap_or(&after[..row]);
            let mut text = String::new();
            let mut tag = false;
            for c in after.chars() {
                match c {
                    '<' => (tag, text) = (true, text + " "),
                    '>' => tag = false,
                    c if !tag => text.push(c),
                    _ => {}
                }
            }
            Some((href, text))
        })
        .collect()
}

/// Whether a page is a server's list of a folder: Apache, nginx, lighttpd, IIS, Caddy and Python's
/// server each say so in the title, or begin with a link up or links that sort the list.
fn is_listing(html: &str, links: &[(String, String)]) -> bool {
    let lower = html.to_ascii_lowercase();
    ["<title>index of", "<h1>index of", "directory listing for", "[to parent directory]"].iter().any(|s| lower.contains(s))
        || links.iter().take(8).any(|(h, _)| matches!(h.as_str(), ".." | "../" | "./..") || h.starts_with("?C="))
}

/// What the list at `folder` holds, in its order, each once; `None` when the page is no list.
fn entries(html: &str, folder: &Url) -> Option<Vec<(Url, Entry)>> {
    let links = anchors(html);
    if !is_listing(html, &links) {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let list = links.into_iter().filter_map(|(href, after)| {
        let mut u = folder.join(href.trim()).ok()?;
        u.set_fragment(None);
        let (raw, is_folder) = child(folder, &u)?;
        if !seen.insert(raw.clone()) {
            return None;
        }
        let size = after.split_whitespace().last().filter(|_| !is_folder).and_then(size_of);
        Some((u, Entry { name: decoded(&raw), folder: is_folder, size }))
    });
    Some(list.collect())
}

/// What Google Drive's page of a folder shows.
struct DrivePage {
    title: String,
    /// A file with the address it is downloaded from.
    entries: Vec<(Url, Entry)>,
    /// How many are neither file nor folder.
    others: usize,
}

/// `None` when it is no such page.
fn drive_entries(html: &str, base: &str) -> Option<DrivePage> {
    let text = |s: &str| grabber::decode_entities(s).trim().to_string();
    let between = |s: &str, a: &str, b: &str| s.split_once(a).and_then(|(_, r)| r.split_once(b)).map(|(t, _)| text(t));
    let (head, list) = html.split_once("class=\"flip-entries\"")?;
    let title = between(head, "<title>", "</title>")?;
    let (mut entries, mut others) = (Vec::new(), 0);
    for e in list.split("class=\"flip-entry\"").skip(1) {
        let read = || {
            let (href, name) = (between(e, "href=\"", "\"")?, between(e, "class=\"flip-entry-title\">", "</div>")?);
            if let Some((id, key)) = shared::drive_folder(&href) {
                return Some((drive_page(base, &id, key.as_deref())?, Entry { name, folder: true, size: None }));
            }
            let (url, name) = match shared::exported(&href) {
                Some((u, ext)) if name.to_lowercase().ends_with(&format!(".{ext}")) => (u, name),
                Some((u, ext)) => (u, format!("{name}.{ext}")),
                None => (shared::direct(&href).filter(|u| u.starts_with("https://drive.usercontent.google.com/"))?, name),
            };
            Some((Url::parse(&url).ok()?, Entry { name, folder: false, size: None }))
        };
        match read().filter(|(_, e)| !e.name.is_empty()) {
            Some(e) => entries.push(e),
            None => others += 1,
        }
    }
    Some(DrivePage { title, entries, others })
}

fn drive_page(base: &str, id: &str, key: Option<&str>) -> Option<Url> {
    let mut u = Url::parse(base).ok()?;
    u.query_pairs_mut().append_pair("id", id).extend_pairs(key.map(|k| ("resourcekey", k)));
    Some(u)
}

/// Where a file of a folder goes: `folder` is as [`Found::folder`] gives it, and may come from
/// anywhere. Every part of it is made one safe name, and one that leads up is refused.
pub fn folder_under(root: &Path, folder: &str) -> Result<PathBuf> {
    let mut out = root.to_path_buf();
    let mut parts = 0;
    for p in folder.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".") {
        parts += 1;
        if p == ".." || parts > MOST_DEPTH + 2 {
            bail!("{folder:?} is not a folder inside the one the files are saved to");
        }
        out.push(sanitize_filename(p));
    }
    Ok(out)
}

impl Manager {
    /// The files of the folder at `start`, an "Index of" page or an `ftp://` address, and of the
    /// folders in it up to `depth` further down (0: this folder's own files only).
    pub async fn list_folder(&self, start: &str, depth: Option<u32>) -> Result<FolderFiles> {
        let u = Url::parse(start.trim()).context("invalid address")?;
        let depth = depth.unwrap_or(DEPTH).min(MOST_DEPTH);
        match u.scheme() {
            "http" | "https" if shared::drive_folder(start).is_some() => self.list_drive(shared::DRIVE_FOLDER, start, depth).await,
            "http" | "https" => self.walk(Server::Web, u, depth).await,
            "ftp" | "ftps" => {
                let mut u = u;
                if !u.path().ends_with('/') {
                    u.set_path(&format!("{}/", u.path()));
                }
                self.walk(Server::Ftp(None), u, depth).await
            }
            s => bail!("a folder is an http, https, ftp or ftps address, not {s}"),
        }
    }

    async fn list_drive(&self, base: &str, link: &str, depth: u32) -> Result<FolderFiles> {
        let (id, key) = shared::drive_folder(link).context("that is no folder of Google Drive's")?;
        let page = drive_page(base, &id, key.as_deref()).context("invalid address")?;
        self.walk(Server::Drive(Box::new(Drive { base: base.to_string(), ..Default::default() })), page, depth).await
    }

    async fn walk(&self, mut server: Server, start: Url, depth: u32) -> Result<FolderFiles> {
        let began = Instant::now();
        let (start, first) = self.open_folder(&mut server, &start, None).await?;
        let last = start.path().trim_end_matches('/').rsplit('/').next().map(decoded).unwrap_or_default();
        let name = match &server {
            Server::Drive(d) => sanitize_filename(&d.title),
            _ => sanitize_filename(if plain_name(&last) { &last } else { start.host_str().unwrap_or("folder") }),
        };
        let mut out = FolderFiles { name: name.clone(), folders: 1, ..Default::default() };
        // Folders still to look into: the address, where its files go, and how deep it is.
        let mut todo = std::collections::VecDeque::new();
        let mut now = Some((start.clone(), name, 0, first));
        while let Some((at, folder, level, list)) = now.take() {
            for (url, e) in list {
                if e.folder {
                    // One page can name more folders than will ever be opened.
                    if level < depth && todo.len() + out.folders > MOST_FOLDERS {
                        out.stopped = Some(format!("it holds more than {MOST_FOLDERS} folders, the most that are looked into"));
                    } else if level < depth {
                        todo.push_back((url, format!("{folder}/{}", sanitize_filename(&e.name)), level + 1));
                    } else {
                        out.stopped = Some(format!("there are folders deeper than {depth} below this one"));
                    }
                } else if out.files.len() < MOST_FILES {
                    let ext = Path::new(&e.name).extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                    out.files.push(Found { url: url.into(), filename: e.name, ext, size: e.size, found_on: at.to_string(), folder: folder.clone() });
                } else {
                    out.stopped = Some(format!("it holds more than {MOST_FILES} files, the most that are taken at once"));
                    return Ok(out);
                }
            }
            while let Some((url, folder, level)) = todo.pop_front() {
                if out.folders >= MOST_FOLDERS || began.elapsed() > LONGEST {
                    out.stopped = Some(format!("{} folders were looked into, and there are more", out.folders));
                    return Ok(out);
                }
                match self.open_folder(&mut server, &url, Some(&start)).await {
                    Ok((at, list)) => {
                        out.folders += 1;
                        now = Some((at, folder, level, list));
                        break;
                    }
                    Err(e) => {
                        tracing::info!("the folder {} is left out: {e:#}", url.path());
                        out.skipped += 1;
                    }
                }
            }
        }
        match server {
            Server::Ftp(Some(s)) => ftp::leave(s).await,
            Server::Drive(d) if d.others > 0 => {
                out.stopped.get_or_insert(format!("{} entries are neither files nor folders (forms, drawings, shortcuts to what isn't shared)", d.others));
            }
            _ => {}
        }
        Ok(out)
    }

    /// What the folder at `u` holds. `within`: where it may be; the first may be anywhere under the
    /// address that was asked for.
    async fn open_folder(&self, server: &mut Server, u: &Url, within: Option<&Url>) -> Result<(Url, Vec<(Url, Entry)>)> {
        match server {
            Server::Ftp(session) => {
                let list = self.ftp_folder(session, u.as_str()).await?;
                let join = |e: Entry| {
                    let mut c = u.clone();
                    c.path_segments_mut().ok()?.pop_if_empty().push(&e.name);
                    if e.folder {
                        c.path_segments_mut().ok()?.push("");
                    }
                    Some((c, e))
                };
                Ok((u.clone(), list.into_iter().filter_map(join).collect()))
            }
            Server::Drive(d) => {
                // A folder can hold a shortcut to one above it.
                if !d.seen.insert(u.to_string()) {
                    bail!("it was looked into already");
                }
                let s = self.settings();
                let ask = self.asker(&Request { url: u.to_string(), ..Default::default() });
                let say = |e: anyhow::Error| anyhow!("Google Drive doesn't show this folder; it has to be shared with everybody who has the link ({})", crate::trouble::explain(&e, false, &s.proxy));
                let r = Self::answer(u.as_str(), s.connect_timeout(), self.ask_for(&ask, &[])).await.and_then(accepted).map_err(|e| say(e.into()))?;
                if r.url().origin() != u.origin() || r.url().path() != u.path() {
                    bail!("this folder is only shown to somebody who is signed in to Google: it has to be shared with everybody who has the link");
                }
                let html = torrent::read_capped(r, grabber::MAX_PAGE, Duration::from_secs(20), "the page").await?;
                let page = drive_entries(&String::from_utf8_lossy(&html), &d.base).context("Google Drive's page of this folder isn't what it used to be, and reIDM can't read it")?;
                if d.title.is_empty() {
                    d.title = page.title;
                }
                d.others += page.others;
                Ok((u.clone(), page.entries))
            }
            Server::Web => {
                let s = self.settings();
                let ask = self.asker(&Request { url: u.to_string(), ..Default::default() });
                let say = |e: anyhow::Error| anyhow!(crate::trouble::explain(&e, false, &s.proxy));
                let r = Self::answer(u.as_str(), s.connect_timeout(), self.ask_for(&ask, &[])).await.and_then(accepted).map_err(|e| say(e.into()))?;
                // A server may add the `/` to a folder's name, or go on to https; no more than that.
                let at = folder_of(r.url());
                let asked = within.cloned().unwrap_or_else(|| folder_of(u));
                let safer = asked.scheme() == "http" && at.scheme() == "https" && asked.port().is_none() && at.port().is_none();
                if at.host_str() != asked.host_str() || at.origin() != asked.origin() && !(safer && within.is_none()) || !at.path().starts_with(asked.path()) {
                    bail!("the server sends on to {at}, which is outside the folder that was asked for");
                }
                let page = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.to_ascii_lowercase().contains("html"));
                if !page {
                    bail!("that is a file, not a folder's page");
                }
                let html = torrent::read_capped(r, grabber::MAX_PAGE, Duration::from_secs(20), "the page").await?;
                match entries(&String::from_utf8_lossy(&html), &at) {
                    Some(l) => Ok((at, l)),
                    None => bail!("that page is not a server's list of a folder (\"Index of …\"); the Site Grabber finds the files other pages link to"),
                }
            }
        }
    }

    /// Add files of a folder, each into its own folder under `dir` (the download folder when
    /// `None`). They keep the names they have there: as said, or by their address.
    pub fn add_folder(&self, files: Vec<(String, String, Option<String>)>, dir: Option<PathBuf>, opts: AddOptions) -> Result<Vec<(String, Result<AddOutcome>)>> {
        let root = dir.unwrap_or_else(|| self.settings().default_dir);
        let reqs = files
            .into_iter()
            .map(|(url, folder, said)| {
                let said = said.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
                let name = said.or_else(|| Url::parse(url.trim()).ok().and_then(|u| u.path_segments().and_then(|mut s| s.next_back()).map(decoded)).filter(|n| plain_name(n)));
                Ok(Request { dir: Some(folder_under(&root, &folder)?), filename: name, url, ..Default::default() })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(self.add_many_with(reqs, opts))
    }
}

/// Who is asked: an FTP server over one session, opened again when it was lost.
enum Server {
    Web,
    Ftp(Option<ftp::Session>),
    Drive(Box<Drive>),
}

#[derive(Default)]
struct Drive {
    /// Where a folder's page is; elsewhere only in the tests.
    base: String,
    /// The first folder's own name.
    title: String,
    seen: std::collections::HashSet<String>,
    /// Entries that can't be downloaded.
    others: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    const APACHE: &str = r#"<html><head><title>Index of /pub/x</title></head><body><h1>Index of /pub/x</h1><table>
<tr><th><a href="?C=N;O=D">Name</a></th><th><a href="?C=M;O=A">Last modified</a></th></tr>
<tr><td><img src="/icons/back.gif"></td><td><a href="/pub/">Parent Directory</a></td><td>&nbsp;</td><td align="right">  - </td></tr>
<tr><td><img src="/icons/folder.gif"></td><td><a href="sub%20dir/">sub dir/</a></td><td align="right">2024-01-02 10:00  </td><td align="right">  - </td></tr>
<tr><td><img src="/icons/compressed.gif"></td><td><a href="a%26b.zip">a&amp;b.zip</a></td><td align="right">2024-01-02 10:00  </td><td align="right">1.5M</td></tr></table></body></html>"#;
    const NGINX: &str = "<html>\r\n<head><title>Index of /pub/x/</title></head>\r\n<body>\r\n<h1>Index of /pub/x/</h1><hr><pre><a href=\"../\">../</a>\r\n<a href=\"sub/\">sub/</a>                    02-Jan-2024 10:00       -\r\n<a href=\"b.iso\">b.iso</a>          02-Jan-2024 10:00             1048576\r\n<a href=\"README\">README</a>          02-Jan-2024 10:00             12\r\n</pre>";
    const IIS: &str = r#"<html><head><title>h - /pub/x/</title></head><body><H1>h - /pub/x/</H1><hr><pre><A HREF="/pub/">[To Parent Directory]</A><br><br> 1/2/2024 10:00 AM        &lt;dir&gt; <A HREF="/pub/x/sub/">sub</A><br> 1/2/2024 10:00 AM         1234 <A HREF="/pub/x/c.exe">c.exe</A><br></pre>"#;
    const PYTHON: &str = "<!DOCTYPE HTML>\n<html>\n<head>\n<title>Directory listing for /pub/x/</title>\n</head>\n<body>\n<ul>\n<li><a href=\"d.txt\">d.txt</a></li>\n<li><a href=\"sub/\">sub/</a></li>\n</ul>";
    const LIGHTTPD: &str = r#"<title>Index of /pub/x/</title><table><tbody><tr class="d"><td class="n"><a href="../">..</a>/</td><td class="s">- &nbsp;</td></tr><tr><td class="n"><a href="e.gz">e.gz</a></td><td class="m">2024-Jan-02</td><td class="s">2.0K</td><td class="t">application/gzip</td></tr></tbody></table>"#;

    fn names(html: &str) -> Vec<(String, bool, Option<u64>)> {
        let at = Url::parse("https://h.example/pub/x/").unwrap();
        entries(html, &at).expect("a listing").into_iter().map(|(_, e)| (e.name, e.folder, e.size)).collect()
    }

    #[test]
    fn five_servers_lists_are_read_without_the_links_that_are_not_the_folders() {
        let own = |n: &str, f, s| (n.to_string(), f, s);
        assert_eq!(names(APACHE), [own("sub dir", true, None), own("a&b.zip", false, Some(3 << 19))]);
        assert_eq!(names(NGINX), [own("sub", true, None), own("b.iso", false, Some(1048576)), own("README", false, Some(12))]);
        assert_eq!(names(IIS), [own("sub", true, None), own("c.exe", false, None)]);
        assert_eq!(names(PYTHON), [own("d.txt", false, None), own("sub", true, None)]);
        assert_eq!(names(LIGHTTPD), [own("e.gz", false, None)]);
        assert!(entries("<title>Our products</title><a href=\"a.zip\">a</a>", &Url::parse("https://h/").unwrap()).is_none());
    }

    #[test]
    fn a_hostile_list_leads_nowhere_outside_the_folder() {
        let bad = [
            "../up.zip", "%2e%2e/up.zip", "/etc/passwd", "/pub/xx/a.zip", "https://evil.example/pub/x/a.zip", "http://h.example/pub/x/a.zip", "https://h.example:8443/pub/x/a.zip", "//evil.example/a.zip", "a%2F..%2F..%2Fb.zip",
            "a%5C..%5Cb.zip", "x.zip%0d%0a", "deep/er/a.zip", "?C=N;O=D", "a.php?file=/etc/passwd", "javascript:alert(1)", "", "#top", "file:///etc/passwd", "%2e%2e%5c", "sub/../../up/",
        ];
        let html = format!("<title>Index of /pub/x</title>{}<a href=\"fine.zip\">fine.zip</a>", bad.map(|h| format!("<a href=\"{h}\">x</a>\n")).concat());
        assert_eq!(names(&html), [("fine.zip".to_string(), false, None)]);
    }

    #[test]
    fn folders_on_disk_stay_under_the_chosen_one() {
        let root = Path::new("/dl");
        assert_eq!(folder_under(root, "pub/a b/c").unwrap(), root.join("pub").join("a b").join("c"));
        assert_eq!(folder_under(root, "/etc/./x").unwrap(), root.join("etc").join("x"), "never from the root");
        assert_eq!(folder_under(root, "CON/a:b").unwrap(), root.join("_CON").join("a_b"));
        assert_eq!(folder_under(root, "").unwrap(), root);
        for bad in ["..", "a/../../b", "a\\..\\b"] {
            assert!(folder_under(root, bad).is_err(), "{bad}");
        }
        assert!(folder_under(root, &"a/".repeat(60)).is_err());
    }

    fn drive_entry(href: &str, name: &str) -> String {
        format!("<div class=\"flip-entry\" id=\"entry-x\" tabindex=\"0\" role=\"link\"><div class=\"flip-entry-info\"><a href=\"{href}\" target=\"_blank\"><div class=\"flip-entry-visual\"></div><div class=\"flip-entry-title\">{name}</div></a></div><div class=\"flip-entry-last-modified\"><div>6/25/22</div></div></div>")
    }

    fn drive_html(title: &str, entries: &str) -> String {
        format!("<!DOCTYPE html><html><head><title>{title}</title></head><body><div class=\"flip-list-title-header\">TITLE</div><div class=\"flip-entries\">{entries}</div></body></html>")
    }

    mod http_server {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/http_server.rs"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_public_drive_folder_is_read_with_its_folders() {
        let dir = |id: &str| format!("https://drive.google.com/drive/folders/{id}");
        let file = |id: &str| format!("https://drive.google.com/file/d/{id}/view?usp=drive_web&amp;resourcekey=0-k{id}");
        let top = drive_html("Course &amp; notes", &[
            drive_entry(&dir("1subfolder"), "../Week 1/a"), drive_entry(&dir("1closed"), "closed"), drive_entry(&file("1fileone"), "one &lt;1&gt;.pdf"),
            drive_entry("https://docs.google.com/document/d/1docdoc/edit?usp=drive_web", "Plan"), drive_entry("https://docs.google.com/forms/d/1form99/edit", "Survey"),
            drive_entry("https://evil.example/file/d/1fileone/view", "evil.exe"), drive_entry("javascript:alert(1)", "x"),
        ].concat());
        let sub = drive_html("a", &[drive_entry(&file("1filetwo"), "two.zip"), drive_entry(&dir("1topfolder"), "back up")].concat());
        let srv = http_server::http(move |a, _, s| match a.path.as_str() {
            "/embed?id=1topfolder" => http_server::reply(s, "200 OK", "Content-Type: text/html\r\n", top.as_bytes()),
            "/embed?id=1subfolder" => http_server::reply(s, "200 OK", "Content-Type: text/html\r\n", sub.as_bytes()),
            "/embed?id=1changed" => http_server::reply(s, "200 OK", "Content-Type: text/html\r\n", b"<title>Drive</title><script>"),
            "/embed?id=1signin" => http_server::reply(s, "302 Found", "Location: /ServiceLogin\r\n", b""),
            "/ServiceLogin" => http_server::reply(s, "200 OK", "Content-Type: text/html\r\n", b"<title>Sign in</title>"),
            _ => http_server::reply(s, "404 Not Found", "", b""),
        });
        let d = std::env::temp_dir().join(format!("reidm-drive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let m = Manager::open(&d.join("data"), d.join("dl"), 2).unwrap();
        let list = |id: &str| { let (m, base, link) = (m.clone(), srv.url("/embed"), dir(id)); async move { m.list_drive(&base, &link, DEPTH).await } };
        let f = list("1topfolder").await.unwrap();
        let got: Vec<_> = f.files.iter().map(|f| (f.folder.as_str(), f.filename.as_str(), f.url.as_str())).collect();
        let at = |id: &str| format!("https://drive.usercontent.google.com/download?id={id}&export=download&confirm=t&resourcekey=0-k{id}");
        assert_eq!(got, [
            ("Course & notes", "one <1>.pdf", at("1fileone").as_str()),
            ("Course & notes", "Plan.docx", "https://docs.google.com/document/d/1docdoc/export?format=docx"),
            (format!("Course & notes/{}", sanitize_filename("../Week 1/a")).as_str(), "two.zip", at("1filetwo").as_str()),
        ]);
        assert!(!f.files[2].folder.contains(".."), "{}", f.files[2].folder);
        assert!(folder_under(Path::new("/dl"), &f.files[2].folder).unwrap().starts_with("/dl"));
        assert_eq!((f.folders, f.skipped), (2, 2), "one isn't shared, and one leads back up");
        assert!(f.stopped.unwrap().starts_with("3 entries"));
        // Each gets the name it has there, though its address ends in `download`.
        let added = m.add_folder(vec![(f.files[0].url.clone(), f.files[0].folder.clone(), Some(f.files[0].filename.clone()))], None, AddOptions { later: true, ..Default::default() }).unwrap();
        let path = m.get(added[0].1.as_ref().unwrap().id).unwrap().path;
        assert_eq!(path, d.join("dl").join("Course & notes").join(sanitize_filename("one <1>.pdf")));

        for (id, why) in [("1changed", "can't read it"), ("1signin", "signed in"), ("1missing", "shared with everybody")] {
            let e = list(id).await.unwrap_err().to_string();
            assert!(e.contains(why), "{id}: {e}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
