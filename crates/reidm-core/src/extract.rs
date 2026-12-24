//! Extracting downloaded archives: ZIP and `.tar.gz` by reIDM itself, 7z and RAR (and anything
//! else 7-Zip reads) by 7-Zip when it is installed.
//!
//! An archive is extracted into a folder of its own beside it, named after it (`photos.zip` →
//! `photos/`, or `photos (2)/` when that exists). The archive itself is kept. Nothing is written
//! outside that folder: entries with absolute paths, `..`, drive letters or links are skipped,
//! and what an archive says it holds is checked against the free space first.
//!
//! Split archives are extracted from their first volume (`.part1.rar`, `.7z.001`, `.zip.001`)
//! once it is complete; the later volumes are left alone.
//!
//! 7-Zip decrypts, with the passwords the user has saved. It is told them on its standard input,
//! never on its command line.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What became of extracting a download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Extraction {
    Running,
    Done {
        folder: PathBuf,
        files: usize,
        /// The archive went to the Trash afterwards, as [`crate::Settings::extract_then_trash`] asks.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        trashed: bool,
    },
    Failed { error: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    TarGz,
    Tar,
    /// 7z, RAR and the rest: 7-Zip's to read.
    SevenZip,
}

/// What kind of archive `path` is, by its name; `None` for anything else, and for the second and
/// later volumes of a split archive.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    // `x.7z.001`, `x.zip.001`: the first volume only.
    if let Some((stem, vol)) = name.rsplit_once('.') {
        if vol.len() == 3 && vol.chars().all(|c| c.is_ascii_digit()) {
            return (vol == "001" && (stem.ends_with(".7z") || stem.ends_with(".zip") || stem.ends_with(".rar"))).then_some(Kind::SevenZip);
        }
    }
    if name.ends_with(".rar") {
        // `x.part2.rar` and later are volumes of `x.part1.rar`.
        if let Some(p) = name.strip_suffix(".rar").and_then(|s| s.rsplit_once(".part")).map(|(_, n)| n) {
            if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() {
                return (p.trim_start_matches('0') == "1").then_some(Kind::SevenZip);
            }
        }
        return Some(Kind::SevenZip);
    }
    if name.ends_with(".zip") {
        return Some(Kind::Zip);
    }
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        return Some(Kind::TarGz);
    }
    if name.ends_with(".tar") {
        return Some(Kind::Tar);
    }
    if [".7z", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tar.zst", ".cab", ".iso"].iter().any(|e| name.ends_with(e)) {
        // An ISO is a disc image people burn or mount more often than unpack: not by itself.
        return (!name.ends_with(".iso")).then_some(Kind::SevenZip);
    }
    None
}

/// The folder an archive is extracted into: beside it, named after it, not one that exists.
pub fn folder_for(archive: &Path) -> PathBuf {
    let name = archive.file_name().and_then(|n| n.to_str()).unwrap_or("archive");
    let lower = name.to_ascii_lowercase();
    let mut stem = name.to_string();
    for suffix in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".7z.001", ".zip.001", ".rar.001", ".tgz", ".txz", ".tbz2", ".tar", ".zip", ".7z", ".rar", ".cab"] {
        if lower.ends_with(suffix) {
            stem.truncate(name.len() - suffix.len());
            break;
        }
    }
    // `x.part1` of `x.part1.rar`.
    if let Some((s, n)) = stem.rsplit_once(".part") {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            stem = s.to_string();
        }
    }
    if stem.is_empty() {
        stem = "archive".into();
    }
    let dir = archive.parent().unwrap_or(Path::new("."));
    let first = dir.join(&stem);
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{stem} ({n})"))).find(|p| !p.exists()).unwrap_or(first)
}

/// The files `archive` is made of: itself, and for a split one the volumes after it, as far as they
/// follow on one another.
pub fn volumes(archive: &Path) -> Vec<PathBuf> {
    let mut all = vec![archive.to_path_buf()];
    let Some(name) = archive.file_name().and_then(|n| n.to_str()) else { return all };
    // What the name is before and after the volume's number, and how many digits that has.
    let lower = name.to_ascii_lowercase();
    let numbered = if lower.ends_with(".001") {
        Some((&name[..name.len() - 3], "", 3, 2))
    } else if let Some(at) = lower.strip_suffix(".rar").and_then(|s| s.rfind(".part")).map(|i| i + 5) {
        let digits = name.len() - 4 - at;
        name[at..at + digits].bytes().all(|b| b.is_ascii_digit()).then_some((&name[..at], &name[name.len() - 4..], digits, 2))
    } else if lower.ends_with(".rar") {
        // The old way: x.rar, x.r00, x.r01, …
        Some((&name[..name.len() - 2], "", 2, 0))
    } else {
        None
    };
    if let Some((before, after, digits, first)) = numbered {
        all.extend((first..).map(|n| archive.with_file_name(format!("{before}{n:0digits$}{after}"))).take_while(|p| p.is_file()));
    }
    all
}

/// The split archive the file at `path` is a volume of, as a path that all its volumes share, and which
/// one it is; their first volume is the one [`kind_of`] knows. An `x.rar` may be a whole archive as well.
pub fn volume_of(path: &Path) -> Option<(PathBuf, u32)> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let digits = |s: &str| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit());
    let (stem, last) = name.rsplit_once('.')?;
    let (set, n) = match last {
        n if n.len() == 3 && digits(n) => ([".7z", ".zip", ".rar"].iter().any(|e| stem.ends_with(e)).then(|| format!("{stem}.*"))?, n.parse().ok()?),
        "rar" => match stem.rsplit_once(".part").filter(|(_, n)| digits(n)) {
            Some((s, n)) => (format!("{s}.part*.rar"), n.parse().ok()?),
            None => (name.clone(), 0),
        },
        // x.rar, x.r00, x.r01, …
        r if r.len() == 3 && r.starts_with('r') && digits(&r[1..]) => (format!("{stem}.rar"), r[1..].parse::<u32>().ok()? + 1),
        _ => return None,
    };
    Some((path.with_file_name(set), n))
}

/// Where an entry called `name` goes under `root`, if it stays under it. One stored with its full
/// path (`/home/me/a.txt`, `C:\Users\me\a.txt`) keeps the path's folders, as in other archivers; one
/// that climbs out (`..`) goes nowhere.
pub fn safe_path(root: &Path, name: &str) -> Option<PathBuf> {
    let mut parts = name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").peekable();
    parts.next_if(|p| matches!(p.as_bytes(), [d, b':'] if d.is_ascii_alphabetic()));
    let mut out = root.to_path_buf();
    let mut any = false;
    for p in parts {
        if p == ".." {
            return None;
        }
        // Each is one name in its folder, whatever a system reads into it.
        out.push(if cfg!(windows) { windows_name(p) } else { p.to_string() });
        any = true;
    }
    any.then_some(out)
}

/// `name` as Windows can store it: `a:b` is a hidden stream of `a` there, `CON` a device, and a dot
/// or space at the end disappears.
fn windows_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let n = n.trim_end_matches(['.', ' ']);
    let device = crate::is_reserved_device(n.split('.').next().unwrap_or("").trim_end());
    if n.is_empty() || device { format!("_{n}") } else { n.to_string() }
}

/// What came out of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub folder: PathBuf,
    pub files: usize,
    /// Everything the archive held came out: nothing was skipped (links, names leading outside).
    pub whole: bool,
    /// Which of the passwords opened it.
    pub password: Option<usize>,
}

/// How many saved passwords an archive is tried with: each try reads some of it.
const MOST_PASSWORDS: usize = 20;

/// The archive wants a password, and it is none of those that were tried.
#[derive(Debug)]
struct Locked;

impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the archive is protected by a password: type it in under Archive in the download's Properties")
    }
}

impl std::error::Error for Locked {}

/// How many files there are, and whether that is all of them.
type Out = (usize, bool);

/// What to say of an archive none of whose files could be put into its folder.
fn some_or_say(files: usize, outside: usize, left_out: usize) -> Result<Out> {
    if files == 0 && outside > 0 {
        bail!("its {outside} file(s) would all land outside the archive's folder, so none was extracted");
    }
    Ok((files, outside + left_out == 0))
}

/// Extract `archive` into a new folder beside it. `free` is the space the folder's drive may use
/// (what is free less what reIDM keeps free); `seven_zip` is 7-Zip's program, when there is one;
/// `passwords` are tried in turn on an archive that wants one.
pub fn extract(archive: &Path, free: Option<u64>, seven_zip: Option<&Path>, passwords: &[String]) -> Result<Extracted> {
    extract_or(archive, free, seven_zip, passwords, true)
}

/// [`extract`]; without `keep_half`, what came out before it failed is taken away again. For a split
/// archive that may only lack a volume still to come, and is then tried again.
pub(crate) fn extract_or(archive: &Path, free: Option<u64>, seven_zip: Option<&Path>, passwords: &[String], keep_half: bool) -> Result<Extracted> {
    let kind = kind_of(archive).context("not an archive reIDM extracts")?;
    let dest = folder_for(archive);
    let mut password = None;
    let mut seven = |sz: &Path| {
        let (out, which) = seven(sz, archive, &dest, free, passwords)?;
        password = which;
        Ok(out)
    };
    let r = match (kind, seven_zip) {
        // reIDM's own reader doesn't decrypt.
        (Kind::Zip, Some(sz)) if zip_locked(archive) => seven(sz),
        (Kind::Zip, None) if zip_locked(archive) => bail!("the archive is protected by a password, which needs 7-Zip (7-zip.org; on Linux the 7zip or p7zip package): install it, then choose Extract again"),
        (Kind::Zip, _) => zip(archive, &dest, free),
        (Kind::TarGz, _) => tar(archive, &dest, free, true),
        (Kind::Tar, _) => tar(archive, &dest, free, false),
        (Kind::SevenZip, Some(sz)) => seven(sz),
        (Kind::SevenZip, None) => bail!("7z and RAR archives need 7-Zip (7-zip.org; on Linux the 7zip or p7zip package): install it, then choose Extract again"),
    };
    match r {
        Ok((files, whole)) => Ok(Extracted { folder: dest, files, whole, password }),
        Err(e) => {
            // Half an archive in a folder named after it would look like all of it.
            if dest.exists() && !keep_half {
                let _ = std::fs::remove_dir_all(&dest);
            } else if dest.exists() {
                let _ = std::fs::rename(&dest, dest.with_file_name(format!("{} (incomplete)", dest.file_name().and_then(|n| n.to_str()).unwrap_or("archive"))));
            }
            Err(e)
        }
    }
}

fn room(needed: u64, free: Option<u64>) -> Result<()> {
    if let Some(f) = free {
        if needed > f {
            bail!("the archive holds {} MiB, more than the {} MiB the drive has to spare", needed >> 20, f >> 20);
        }
    }
    Ok(())
}

/// Whether a file in the ZIP is encrypted.
fn zip_locked(archive: &Path) -> bool {
    let Some(mut z) = std::fs::File::open(archive).ok().and_then(|f| ::zip::ZipArchive::new(f).ok()) else { return false };
    (0..z.len()).any(|i| z.by_index_raw(i).is_ok_and(|e| e.encrypted()))
}

fn zip(archive: &Path, dest: &Path, free: Option<u64>) -> Result<Out> {
    let f = std::fs::File::open(archive)?;
    let mut z = ::zip::ZipArchive::new(f).context("not a ZIP archive, or a damaged one")?;
    let total: u64 = (0..z.len()).filter_map(|i| z.by_index_raw(i).ok().map(|e| e.size())).sum();
    room(total, free)?;
    std::fs::create_dir_all(dest)?;
    let (mut files, mut outside, mut links) = (0, 0, 0);
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        // Names come from the archive's directory, as other programs read them, and must stay
        // under the folder; a name that can't be decoded means a damaged archive.
        let name = e.name().context("the archive is damaged: an entry's name can't be read")?.into_owned();
        let Some(out) = safe_path(dest, &name) else {
            tracing::warn!("{}: skipped {:?}, which would land outside its folder", archive.display(), name);
            outside += 1;
            continue;
        };
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if e.is_symlink() {
            links += 1;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut w = std::fs::File::create(&out).with_context(|| format!("cannot create {}", out.display()))?;
        // Never more than the entry said: a lying header doesn't fill the disk.
        let size = e.size();
        let copied = std::io::copy(&mut (&mut e).take(size.saturating_add(1)), &mut w)?;
        if copied > size {
            bail!("{name} is larger than the archive says; the archive is damaged");
        }
        files += 1;
    }
    some_or_say(files, outside, links)
}

use std::io::Read;

fn tar(archive: &Path, dest: &Path, free: Option<u64>, gz: bool) -> Result<Out> {
    let open = || -> Result<::tar::Archive<Box<dyn Read>>> {
        let f = std::fs::File::open(archive)?;
        let r: Box<dyn Read> = if gz { Box::new(flate2::read::GzDecoder::new(f)) } else { Box::new(f) };
        Ok(::tar::Archive::new(r))
    };
    // A first pass for the sizes. The entry's, not its header's: a large file's is in an extended
    // header before it, and the plain one may say anything.
    let total: u64 = open()?.entries()?.filter_map(|e| e.ok().map(|e| e.size())).fold(0, u64::saturating_add);
    room(total, free)?;
    std::fs::create_dir_all(dest)?;
    let mut a = open()?;
    let (mut files, mut outside, mut others) = (0, 0, 0);
    for e in a.entries()? {
        let mut e = e?;
        let name = e.path()?.to_string_lossy().into_owned();
        let Some(out) = safe_path(dest, &name) else {
            tracing::warn!("{}: skipped {name:?}, which would land outside its folder", archive.display());
            outside += 1;
            continue;
        };
        match e.header().entry_type() {
            ::tar::EntryType::Directory => std::fs::create_dir_all(&out)?,
            ::tar::EntryType::Regular | ::tar::EntryType::Continuous => {
                if let Some(p) = out.parent() {
                    std::fs::create_dir_all(p)?;
                }
                let mut w = std::fs::File::create(&out).with_context(|| format!("cannot create {}", out.display()))?;
                std::io::copy(&mut e, &mut w)?;
                files += 1;
            }
            // Links, devices, FIFOs: never.
            _ => others += 1,
        }
    }
    some_or_say(files, outside, others)
}

/// 7-Zip on this computer: `7zz`, `7z` or `7za` on the PATH, or where its Windows installer
/// puts it.
pub fn find_seven_zip() -> Option<PathBuf> {
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in ["7zz", "7z", "7za"] {
        for d in std::env::split_paths(&path) {
            let p = d.join(format!("{name}{exe}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // A service started at sign-in on a Mac has a short PATH, without Homebrew's folders.
    if cfg!(target_os = "macos") {
        let known = ["/opt/homebrew/bin/7zz", "/usr/local/bin/7zz", "/opt/homebrew/bin/7z", "/usr/local/bin/7z"];
        if let Some(p) = known.iter().map(PathBuf::from).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(pf) = std::env::var_os(var) {
                // 7-Zip's own, or the one PeaZip brings along.
                let pf = PathBuf::from(pf);
                if let Some(p) = [pf.join("7-Zip").join("7z.exe"), pf.join("PeaZip").join("res").join("bin").join("7z").join("7z.exe")].into_iter().find(|p| p.is_file()) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// 7-Zip's program, without a window. With a password it asks for one, and reads it from its input:
/// on its command line every user of the computer could read it. Without, an empty `-p` makes an
/// encrypted archive fail at once.
fn seven_command(sz: &Path, what: &[&str], password: Option<&str>) -> std::process::Command {
    let mut c = std::process::Command::new(sz);
    c.args(what);
    if password.is_none() {
        c.arg("-p").stdin(std::process::Stdio::null());
    } else {
        c.stdin(std::process::Stdio::piped());
        // The older p7zip asks at the terminal, if there is one (a service started by hand): in a
        // session of its own there is none, and it reads its input like the others.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: `setsid` may be called between fork and exec, and takes nothing.
            unsafe {
                c.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                })
            };
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// Start 7-Zip and type the password in.
fn seven_start(sz: &Path, mut c: std::process::Command, password: Option<&str>) -> Result<std::process::Child> {
    let mut child = c.stderr(std::process::Stdio::piped()).spawn().with_context(|| format!("cannot run {}", sz.display()))?;
    if let (Some(p), Some(mut input)) = (password, child.stdin.take()) {
        use std::io::Write;
        // It may not have needed it, and have ended already.
        let _ = input.write_all(format!("{p}\n").as_bytes());
    }
    Ok(child)
}

/// Why 7-Zip failed, from what it wrote to its error output.
fn seven_failed(stderr: &[u8]) -> anyhow::Error {
    let err = String::from_utf8_lossy(stderr);
    if err.contains("Wrong password") || err.contains("password") {
        return Locked.into();
    }
    let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    anyhow::anyhow!("7-Zip could not extract it{}", if line.is_empty() { String::new() } else { format!(": {line}") })
}

/// How much the archive says it holds: the sizes in 7-Zip's technical listing, added up.
fn seven_total(sz: &Path, archive: &Path, password: Option<&str>) -> Result<u64> {
    use std::io::BufRead;
    let mut c = seven_command(sz, &["l", "-slt"], password);
    c.arg("--").arg(archive).stdout(std::process::Stdio::piped());
    let mut child = seven_start(sz, c, password)?;
    let (err, _) = drain(child.stderr.take());
    // Read as it comes: an archive of a million files lists as a gigabyte of text.
    let mut total = 0u64;
    let (mut out, mut line) = (std::io::BufReader::new(child.stdout.take().context("no output")?), Vec::new());
    while out.by_ref().take(64 << 10).read_until(b'\n', &mut line)? > 0 {
        if let Some(n) = line.strip_prefix(b"Size = ").and_then(|n| std::str::from_utf8(n).ok()).and_then(|n| n.trim().parse::<u64>().ok()) {
            total = total.saturating_add(n);
        }
        line.clear();
    }
    let ok = child.wait()?.success();
    let err = err.join().unwrap_or_default();
    if !ok {
        return Err(seven_failed(&err));
    }
    Ok(total)
}

/// Read `pipe` to its end on a thread of its own, keeping the first megabyte: a pipe nobody
/// reads fills up, and the program then waits on it for ever. The flag says that 7-Zip has
/// complained about the password.
fn drain(pipe: Option<std::process::ChildStderr>) -> (std::thread::JoinHandle<Vec<u8>>, Arc<AtomicBool>) {
    let wrong = Arc::new(AtomicBool::new(false));
    let flag = wrong.clone();
    let t = std::thread::spawn(move || {
        let (mut v, mut buf) = (Vec::new(), [0u8; 4096]);
        let Some(mut p) = pipe else { return v };
        while let Ok(n) = p.read(&mut buf) {
            if n == 0 {
                break;
            }
            if v.len() < 1 << 20 {
                v.extend_from_slice(&buf[..n]);
                if !flag.load(Ordering::Relaxed) && String::from_utf8_lossy(&v).contains("Wrong password") {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        }
        v
    });
    (t, wrong)
}

/// Extract with 7-Zip, without a password and then with each of `passwords`; which one it was.
fn seven(sz: &Path, archive: &Path, dest: &Path, free: Option<u64>, passwords: &[String]) -> Result<(Out, Option<usize>)> {
    let tries = std::iter::once(None).chain((0..passwords.len().min(MOST_PASSWORDS)).map(Some));
    for which in tries {
        match seven_once(sz, archive, dest, free, which.map(|i| passwords[i].as_str())) {
            // What the wrong password made of it, in a folder that wasn't there before.
            Err(e) if e.is::<Locked>() => {
                let _ = std::fs::remove_dir_all(dest);
            }
            r => return r.map(|out| (out, which)),
        }
    }
    Err(Locked.into())
}

fn seven_once(sz: &Path, archive: &Path, dest: &Path, free: Option<u64>, password: Option<&str>) -> Result<Out> {
    if free.is_some() {
        room(seven_total(sz, archive, password)?, free)?;
    }
    std::fs::create_dir_all(dest)?;
    let before = crate::disk::free_space(dest).ok();
    // `-snl-` stores no links; `--` so an archive's name can never be read as a switch.
    let mut c = seven_command(sz, &["x", "-y", "-bd", "-snl-"], password);
    c.arg(format!("-o{}", dest.display())).arg("--").arg(archive).stdout(std::process::Stdio::null());
    let mut child = seven_start(sz, c, password)?;
    let (err, wrong) = drain(child.stderr.take());
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        // The rest of a large archive would only be read for nothing.
        if wrong.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Locked.into());
        }
        // What an archive says it holds is its own word. Should more come out, it is stopped
        // before it has taken the space the drive had to spare.
        let used = before.zip(crate::disk::free_space(dest).ok()).map(|(was, now)| was.saturating_sub(now));
        if let (Some(used), Some(spare)) = (used, free) {
            if used > spare {
                let _ = child.kill();
                let _ = child.wait();
                bail!("the drive ran out of room to spare while extracting; the archive may hold far more than it says");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let err = err.join().unwrap_or_default();
    if !status.success() {
        return Err(seven_failed(&err));
    }
    // What landed there: and nothing that leads outside.
    let (mut files, mut links) = (0, 0);
    let mut stack = vec![dest.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let t = e.file_type()?;
            if t.is_symlink() {
                let _ = std::fs::remove_file(e.path());
                links += 1;
            } else if t.is_dir() {
                stack.push(e.path());
            } else {
                files += 1;
            }
        }
    }
    Ok((files, links == 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn extract(archive: &Path, free: Option<u64>, seven_zip: Option<&Path>) -> Result<(PathBuf, usize)> {
        super::extract(archive, free, seven_zip, &[]).map(|x| (x.folder, x.files))
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("reidm-extract-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn archives_are_known_by_their_names_and_only_first_volumes_count() {
        let k = |n: &str| kind_of(Path::new(n));
        assert_eq!(k("a.zip"), Some(Kind::Zip));
        assert_eq!(k("a.TAR.GZ"), Some(Kind::TarGz));
        assert_eq!(k("a.tgz"), Some(Kind::TarGz));
        assert_eq!(k("a.7z"), Some(Kind::SevenZip));
        assert_eq!(k("a.rar"), Some(Kind::SevenZip));
        assert_eq!(k("a.part1.rar"), Some(Kind::SevenZip));
        assert_eq!(k("a.part01.rar"), Some(Kind::SevenZip));
        assert_eq!(k("a.part2.rar"), None);
        assert_eq!(k("a.7z.001"), Some(Kind::SevenZip));
        assert_eq!(k("a.7z.002"), None);
        assert_eq!(k("a.iso"), None);
        assert_eq!(k("a.exe"), None);
        assert_eq!(folder_for(Path::new("/x/photos.tar.gz")), PathBuf::from("/x/photos"));
        assert_eq!(folder_for(Path::new("/x/film.part1.rar")), PathBuf::from("/x/film"));
    }

    #[test]
    fn nothing_lands_outside_the_folder() {
        let root = Path::new("/out");
        assert_eq!(safe_path(root, "a/b.txt"), Some(PathBuf::from("/out/a/b.txt")));
        assert_eq!(safe_path(root, "./a.txt"), Some(PathBuf::from("/out/a.txt")));
        // Stored with its full path: inside the folder all the same.
        assert_eq!(safe_path(root, "/etc/passwd"), Some(PathBuf::from("/out/etc/passwd")));
        assert_eq!(safe_path(root, "C:\\x\\b.txt"), Some(PathBuf::from("/out/x/b.txt")));
        assert_eq!(safe_path(root, "\\\\server\\share\\b.txt"), Some(PathBuf::from("/out/server/share/b.txt")));
        assert_eq!(safe_path(root, "src/.gitignore"), Some(PathBuf::from("/out/src/.gitignore")));
        for bad in ["../x", "a/../../x", "a/..", "..\\x", "/../x", "C:\\..\\x", "C:", "/", ".", ""] {
            assert_eq!(safe_path(root, bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_windows_reads_something_into_is_only_a_name() {
        for (name, is) in [("a:b", "a_b"), ("CON", "_CON"), ("nul.txt", "_nul.txt"), ("end. ", "end"), ("...", "_"), ("C:x", "C_x"), (".gitignore", ".gitignore"), ("très bien.txt", "très bien.txt")] {
            assert_eq!(windows_name(name), is, "{name}");
        }
    }

    #[test]
    fn an_archive_of_full_paths_is_extracted_into_its_folder() {
        let d = dir("full");
        let a = d.join("backup.zip");
        make_zip(&a, &[("/abs/a.txt", b"1"), ("C:\\x\\b.txt", b"22"), ("../evil", b"x")]);
        let (folder, n) = extract(&a, None, None).unwrap();
        assert_eq!(n, 2);
        assert_eq!(std::fs::read(folder.join("abs/a.txt")).unwrap(), b"1");
        assert_eq!(std::fs::read(folder.join("x/b.txt")).unwrap(), b"22");

        let a = d.join("etc.tar");
        {
            let mut t = ::tar::Builder::new(std::fs::File::create(&a).unwrap());
            let mut h = ::tar::Header::new_gnu();
            h.as_gnu_mut().unwrap().name[..6].copy_from_slice(b"/etc/x");
            h.set_size(3);
            h.set_mode(0o644);
            h.set_entry_type(::tar::EntryType::Regular);
            h.set_cksum();
            t.append(&h, &b"tar"[..]).unwrap();
            t.finish().unwrap();
        }
        let (folder, n) = extract(&a, None, None).unwrap();
        assert_eq!((n, std::fs::read(folder.join("etc/x")).unwrap()), (1, b"tar".to_vec()));

        // Nothing but entries that climb out: that is not "extracted 0 files".
        let a = d.join("evil.zip");
        make_zip(&a, &[("../one", b"x"), ("..\\two", b"x")]);
        let e = extract(&a, None, None).unwrap_err().to_string();
        assert!(e.contains("2 file(s)") && e.contains("outside"), "{e}");
        assert!(!d.join("one").exists() && !d.join("two").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = ::zip::ZipWriter::new(f);
        for (name, data) in entries {
            z.start_file(*name, ::zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn a_zip_is_extracted_beside_it_and_a_hostile_entry_is_skipped() {
        let d = dir("zip");
        let a = d.join("photos.zip");
        make_zip(&a, &[("one.txt", b"1"), ("sub/two.txt", b"22"), ("../evil.txt", b"x")]);
        let (folder, n) = extract(&a, None, None).unwrap();
        assert_eq!(folder, d.join("photos"));
        assert_eq!(n, 2);
        assert_eq!(std::fs::read(folder.join("sub/two.txt")).unwrap(), b"22");
        assert!(!d.join("evil.txt").exists(), "nothing outside the folder");
        assert!(a.exists(), "the archive is kept");
        // Again: a folder of its own, not over the first.
        let (again, _) = extract(&a, None, None).unwrap();
        assert_eq!(again, d.join("photos (2)"));
        // Too big for the space there is: nothing written.
        let err = extract(&a, Some(1), None).unwrap_err().to_string();
        assert!(err.contains("more than"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_tar_whose_real_size_is_in_an_extended_header_is_measured_by_it() {
        let d = dir("pax");
        let a = d.join("big.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(std::fs::File::create(&a).unwrap(), flate2::Compression::fast());
            let mut t = ::tar::Builder::new(gz);
            t.append_pax_extensions([("size", b"3000000".as_slice())]).unwrap();
            // The plain header says there is nothing in it.
            let mut h = ::tar::Header::new_ustar();
            h.set_size(0);
            h.set_mode(0o644);
            h.set_entry_type(::tar::EntryType::Regular);
            t.append_data(&mut h, "zeros.bin", std::io::repeat(0).take(3_000_000)).unwrap();
            t.into_inner().unwrap().finish().unwrap();
        }
        let e = extract(&a, Some(1_000_000), None).unwrap_err().to_string();
        assert!(e.contains("more than"), "{e}");
        assert!(!d.join("big").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_tar_gz_is_extracted_and_links_are_not() {
        let d = dir("tgz");
        let a = d.join("src.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(std::fs::File::create(&a).unwrap(), flate2::Compression::fast());
            let mut t = ::tar::Builder::new(gz);
            let mut h = ::tar::Header::new_gnu();
            h.set_size(5);
            h.set_mode(0o644);
            h.set_cksum();
            t.append_data(&mut h, "pkg/readme.md", &b"hello"[..]).unwrap();
            let mut l = ::tar::Header::new_gnu();
            l.set_entry_type(::tar::EntryType::Symlink);
            l.set_size(0);
            t.append_link(&mut l, "pkg/passwd", "/etc/passwd").unwrap();
            t.into_inner().unwrap().finish().unwrap();
        }
        let (folder, n) = extract(&a, None, None).unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read(folder.join("pkg/readme.md")).unwrap(), b"hello");
        assert!(std::fs::symlink_metadata(folder.join("pkg/passwd")).is_err(), "links are not made");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn seven_and_rar_need_7zip_and_say_so() {
        let d = dir("7z");
        let a = d.join("x.7z");
        std::fs::write(&a, b"7z").unwrap();
        let err = extract(&a, None, None).unwrap_err().to_string();
        assert!(err.contains("need 7-Zip"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn seven_zip_is_run_with_safe_arguments_and_its_links_removed() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("7zrun");
        let a = d.join("film.part1.rar");
        std::fs::write(&a, b"rar").unwrap();
        // A stand-in 7-Zip: records its arguments, makes a file and a link to outside.
        let sz = d.join("7z");
        std::fs::write(&sz, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\nfor a in \"$@\"; do case \"$a\" in -o*) o=\"${a#-o}\" ;; esac; done\nmkdir -p \"$o/sub\"; printf ok > \"$o/sub/f.txt\"; ln -s /etc/passwd \"$o/link\"\n").unwrap();
        std::fs::set_permissions(&sz, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (folder, n) = extract(&a, None, Some(&sz)).unwrap();
        assert_eq!(folder, d.join("film"));
        assert_eq!(n, 1);
        assert!(std::fs::symlink_metadata(folder.join("link")).is_err(), "a link 7-Zip made is taken away");
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(&args[..5], ["x", "-y", "-bd", "-snl-", "-p"]);
        assert_eq!(args[args.len() - 2], "--", "the archive's name after `--`");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_7z_archive_larger_than_the_room_to_spare_is_refused_or_stopped() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("7zroom");
        let sz = d.join("7z");
        let fake = |says: &str, does: &str| {
            std::fs::write(&sz, format!("#!/bin/sh\ncase \"$1\" in l) printf 'Path = a\\nPhysical Size = 99\\nSize = {says}\\nPacked Size = 1\\n\\nPath = b\\nSize = 5\\n'; exit 0 ;; esac\nfor a in \"$@\"; do case \"$a\" in -o*) o=\"${{a#-o}}\" ;; esac; done\n{does}\n")).unwrap();
            std::fs::set_permissions(&sz, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let a = d.join("big.7z");
        std::fs::write(&a, b"7z").unwrap();
        fake("5000000000", "touch \"$o/started\"");
        let e = extract(&a, Some(1 << 30), Some(&sz)).unwrap_err();
        assert!(format!("{e:#}").contains("more than the 1024 MiB"), "{e:#}");
        assert!(!d.join("big").exists(), "refused before anything is written");

        // One that says little and holds much is stopped part way, and doesn't pass as whole.
        fake("10", "head -c 60000000 /dev/zero > \"$o/bomb\"; sync \"$o/bomb\"; exec sleep 30");
        let t = std::time::Instant::now();
        let e = extract(&a, Some(8 << 20), Some(&sz)).unwrap_err();
        assert!(format!("{e:#}").contains("ran out of room"), "{e:#}");
        assert!(t.elapsed() < std::time::Duration::from_secs(20), "stopped, not waited for");
        assert!(!d.join("big").exists() && d.join("big (incomplete)").exists());

        // One that fits comes out as before.
        fake("10", "printf ok > \"$o/f.txt\"");
        assert_eq!(extract(&a, Some(1 << 30), Some(&sz)).unwrap().1, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn an_archive_with_a_password_is_opened_by_the_one_that_fits_told_out_of_sight() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("7zpass");
        let sz = d.join("7z");
        // A stand-in that wants "third": it asks on its input unless `-p` came along, and leaves
        // a damaged file behind when the password is wrong, as 7-Zip does.
        std::fs::write(
            &sz,
            "#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/args\"\np=; case \" $* \" in *' -p '*) ;; *) read p ;; esac\n[ \"$1\" = l ] && exit 0\n\
             for a in \"$@\"; do case \"$a\" in -o*) o=\"${a#-o}\" ;; esac; done\n\
             [ \"$p\" = third ] || { echo junk > \"$o/f\"; echo 'ERROR: Wrong password : f' >&2; exec sleep 30; }\necho good > \"$o/f\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&sz, std::fs::Permissions::from_mode(0o755)).unwrap();
        let a = d.join("x.rar");
        std::fs::write(&a, b"rar").unwrap();
        let t = std::time::Instant::now();
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let x = super::extract(&a, Some(1 << 40), Some(&sz), &list(&["first", "second", "third", "fourth"])).unwrap();
        assert_eq!((x.password, x.files, x.whole), (Some(2), 1, true));
        assert_eq!(x.folder, d.join("x"), "the wrong tries left nothing in the way");
        assert_eq!(std::fs::read(x.folder.join("f")).unwrap(), b"good\n");
        assert!(t.elapsed() < std::time::Duration::from_secs(20), "a wrong password is not worked through to the end");
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        assert!(!["first", "second", "third", "fourth"].iter().any(|p| args.contains(p)), "{args}");

        let e = super::extract(&a, None, Some(&sz), &list(&["nope"])).unwrap_err().to_string();
        assert!(e.contains("protected by a password") && !e.contains("nope"), "{e}");
        assert!(!d.join("x (2)").exists() && !d.join("x (2) (incomplete)").exists());
        std::fs::remove_file(d.join("args")).unwrap();
        assert!(super::extract(&a, None, Some(&sz), &vec!["no".to_string(); 50]).is_err());
        assert_eq!(std::fs::read_to_string(d.join("args")).unwrap().lines().count(), 1 + MOST_PASSWORDS);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_split_archives_volumes_are_known_by_their_names() {
        let d = dir("volumes");
        let made = ["a.part01.rar", "a.part02.rar", "a.part03.rar", "a.part05.rar", "a.rar", "b.7z.001", "b.7z.002", "c.rar", "c.r00", "c.r01", "c.r03", "d.zip", "d.zip.bak"];
        made.iter().for_each(|n| std::fs::write(d.join(n), b"x").unwrap());
        let of = |n: &str| volumes(&d.join(n)).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(of("a.part01.rar"), ["a.part01.rar", "a.part02.rar", "a.part03.rar"], "not those after a gap");
        assert_eq!(of("b.7z.001"), ["b.7z.001", "b.7z.002"]);
        assert_eq!(of("c.rar"), ["c.rar", "c.r00", "c.r01"]);
        assert_eq!((of("d.zip"), of("a.rar")), (vec!["d.zip".to_string()], vec!["a.rar".to_string()]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_volume_knows_its_set_and_its_number() {
        let of = |n: &str| volume_of(&Path::new("/d").join(n)).map(|(p, n)| (p.file_name().unwrap().to_str().unwrap().to_string(), n));
        let set = |s: &str, n| Some((s.to_string(), n));
        assert_eq!((of("A.part01.rar"), of("a.part12.RAR")), (set("a.part*.rar", 1), set("a.part*.rar", 12)));
        assert_eq!((of("b.7z.001"), of("b.7z.002"), of("b.zip.010")), (set("b.7z.*", 1), set("b.7z.*", 2), set("b.zip.*", 10)));
        assert_eq!((of("c.rar"), of("c.r00"), of("c.r41")), (set("c.rar", 0), set("c.rar", 1), set("c.rar", 42)));
        for n in ["a.zip", "a.7z", "photo.001", "a.part.rar.txt", "rar", "notes.r1", "x.r+1", "a.partx.rar.gz"] {
            assert_eq!(of(n), None, "{n}");
        }
        assert_ne!(volume_of(Path::new("/d/a.r00")).unwrap().0, volume_of(Path::new("/e/a.r00")).unwrap().0, "another folder's is another's");
    }

    /// With the real 7-Zip, where there is one: `REIDM_TEST_7Z=/path/to/7zz cargo test …`.
    #[test]
    fn the_real_7zip_reads_the_password_from_its_input() {
        let Some(sz) = std::env::var_os("REIDM_TEST_7Z").map(PathBuf::from).or_else(find_seven_zip) else { return };
        let d = dir("7zreal");
        std::fs::write(d.join("f.txt"), b"hello").unwrap();
        for (name, more) in [("hidden.7z", &["-mhe=on"][..]), ("plain.7z", &[]), ("old.zip", &["-tzip"])] {
            let a = d.join(name);
            let made = std::process::Command::new(&sz).args(["a", "-psecret one"]).args(more).arg(&a).arg(d.join("f.txt")).output().unwrap();
            assert!(made.status.success(), "{made:?}");
            assert!(super::extract(&a, Some(1 << 40), Some(&sz), &["wrong".into()]).unwrap_err().is::<Locked>(), "{name}");
            let x = super::extract(&a, Some(1 << 40), Some(&sz), &["wrong".into(), "secret one".into()]).unwrap();
            assert_eq!((x.password, std::fs::read(x.folder.join("f.txt")).unwrap()), (Some(1), b"hello".to_vec()), "{name}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
