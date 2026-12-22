//! What reIDM was asked to open from outside: `reidm-gui <link or .torrent file>…`, which is how
//! a desktop hands over a magnet link, a `.torrent` file or a `reidm://add?url=…` link.
//!
//! Any web page can point at such a link, so what arrives here is only ever filled into *Add URL*
//! or *Add torrent*, where the user decides; nothing here starts a download. Only addresses a
//! download can start from are taken, and nothing else a link could carry (a file name, a
//! folder).
//!
//! With a window open already, a second reIDM leaves what it was given in `open` in the data
//! folder for the first one, which looks there when it is asked to come forward.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// http, https or ftp.
    Link(String),
    Magnet(String),
    Torrent(PathBuf),
}

/// The longest address taken. Magnet links with many trackers run to a few thousand letters.
const LONGEST: usize = 16 * 1024;
/// The most things taken at once.
const MOST: usize = 100;

/// Letters that take no room or turn the text around: with them, the address the user reads in
/// the dialog isn't the one that would be fetched.
fn deceives(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// An address a download can start from.
fn address(s: &str) -> Option<Opened> {
    if s.len() > LONGEST || s.chars().any(|c| c.is_whitespace() || c.is_control() || deceives(c)) {
        return None;
    }
    let (scheme, rest) = s.split_once(':')?;
    // Lower case, as the rest of reIDM looks for it.
    match scheme.to_ascii_lowercase().as_str() {
        web @ ("http" | "https" | "ftp") if rest.strip_prefix("//").is_some_and(|r| !r.is_empty() && !r.starts_with('/')) => Some(Opened::Link(format!("{web}:{rest}"))),
        "magnet" if rest.starts_with('?') => Some(Opened::Magnet(format!("magnet:{rest}"))),
        _ => None,
    }
}

/// `%2F` → `/`. A `+` stays one: addresses have no spaces for it to stand for.
fn decoded(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// What one argument asks for; `None` when reIDM can't add it. `reidm://` alone asks for the
/// window and nothing more.
pub fn read(arg: &str) -> Option<Vec<Opened>> {
    let arg = arg.trim();
    let own = arg.get(..6).filter(|s| s.eq_ignore_ascii_case("reidm:")).map(|_| arg[6..].trim_start_matches('/'));
    if let Some(asked) = own {
        if asked.is_empty() {
            return Some(Vec::new());
        }
        let (what, query) = asked.split_once('?')?;
        if !what.trim_end_matches('/').eq_ignore_ascii_case("add") {
            return None;
        }
        let urls = query.split('#').next()?.split('&').filter_map(|p| p.strip_prefix("url="));
        let all: Option<Vec<Opened>> = urls.map(|u| address(&decoded(u)?)).collect();
        return all.filter(|a| !a.is_empty());
    }
    if let Some(found) = address(arg) {
        return Some(vec![found]);
    }
    let path = match arg.strip_prefix("file://") {
        // file:///home/me/x.torrent, as Linux desktops hand a file to a program that takes links.
        Some(rest) => PathBuf::from(decoded(rest.strip_prefix("localhost").unwrap_or(rest)).filter(|p| p.starts_with('/'))?),
        None => PathBuf::from(arg),
    };
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")).then(|| vec![Opened::Torrent(path)])
}

/// The program's arguments that aren't switches, with a file's path as another program would
/// find it.
pub fn from_args(args: &[String]) -> Vec<String> {
    let whole = |a: &String| match read(a).as_deref() {
        Some([Opened::Torrent(p)]) => std::path::absolute(p).unwrap_or(p.clone()).to_string_lossy().into_owned(),
        _ => a.clone(),
    };
    args.iter().filter(|a| !a.starts_with("--") && !a.trim().is_empty()).take(MOST).map(whole).collect()
}

/// Leave `args` for the window that is open already.
pub fn hand_over(data: &Path, args: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    if args.is_empty() {
        return Ok(());
    }
    let dir = data.join("open");
    std::fs::create_dir_all(&dir)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let name = format!("{now:032}-{}", std::process::id());
    let part = dir.join(format!("{name}.part"));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        // For the user alone, as the list itself is: a link can hold a password.
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&part)?.write_all(&serde_json::to_vec(args)?)?;
    // Under its own name only once it is whole: the window may be looking.
    std::fs::rename(&part, dir.join(format!("{name}.json")))
}

/// Take what was left for this window, oldest first.
pub fn take(data: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(data.join("open")) else { return Vec::new() };
    let mut files: Vec<PathBuf> = dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    let mut out: Vec<String> = Vec::new();
    for f in files {
        if let Some(args) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok()) {
            out.extend(args);
        }
        let _ = std::fs::remove_file(&f);
    }
    out.truncate(MOST);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(s: &str) -> Option<Vec<Opened>> {
        Some(vec![Opened::Link(s.into())])
    }

    #[test]
    fn links_magnets_and_torrent_files_are_told_apart() {
        assert_eq!(read("https://example.com/a.zip?x=1&y=2#z"), link("https://example.com/a.zip?x=1&y=2#z"));
        assert_eq!(read("FTP://example.com/a"), link("ftp://example.com/a"));
        assert_eq!(read("MAGNET:?xt=urn:btih:abc&dn=x"), Some(vec![Opened::Magnet("magnet:?xt=urn:btih:abc&dn=x".into())]));
        assert_eq!(read("/home/me/a b.Torrent"), Some(vec![Opened::Torrent("/home/me/a b.Torrent".into())]));
        assert_eq!(read("file:///home/me/a%20b.torrent"), Some(vec![Opened::Torrent("/home/me/a b.torrent".into())]));
        assert_eq!(read("file://server/a.torrent"), None, "another computer's");
        for no in ["", "/home/me/list.txt", "file:///etc/passwd", "ed2k://|file|x|", "https:///x", "http:example.com", "magnet:x"] {
            assert_eq!(read(no), None, "{no}");
        }
    }

    #[test]
    fn a_reidm_link_carries_addresses_and_nothing_else() {
        assert_eq!(read("reidm://add?url=https%3A%2F%2Fexample.com%2Fa.zip%3Fx%3D1%26y%3D2"), link("https://example.com/a.zip?x=1&y=2"));
        assert_eq!(read("REIDM://Add/?url=https://example.com/a+b.zip"), link("https://example.com/a+b.zip"), "as a browser may write it");
        assert_eq!(read("reidm:add?url=ftp%3A%2F%2Fh%2Fa&url=magnet%3A%3Fxt%3Durn%3Abtih%3Aabc").unwrap().len(), 2);
        assert_eq!(read("reidm://"), Some(vec![]), "just the window");
        // What else it says is not for a web page to choose.
        assert_eq!(read("reidm://add?dir=%2Fetc&filename=x.sh&url=https%3A%2F%2Fh%2Fa&start=1"), link("https://h/a"));
        for no in [
            "reidm://add",
            "reidm://add?url=",
            "reidm://remove?url=https%3A%2F%2Fh%2Fa",
            "reidm://add?url=file%3A%2F%2F%2Fetc%2Fpasswd",
            "reidm://add?url=%2Fhome%2Fme%2Fa.torrent",
            "reidm://add?url=javascript%3Aalert(1)",
            "reidm://add?url=data%3Atext%2Fhtml%2Cx",
            "reidm://add?url=ftps%3A%2F%2Fh%2Fa",
            "reidm://add?url=reidm%3A%2F%2Fadd%3Furl%3Dhttps%3A%2F%2Fh%2Fa",
            // A second line in the dialog, a blank to hide the rest behind, text turned around.
            "reidm://add?url=https%3A%2F%2Fh%2Fa%0Ahttps%3A%2F%2Fevil%2Fb",
            "reidm://add?url=https%3A%2F%2Fh%2Fa%20%20%20b",
            "reidm://add?url=https%3A%2F%2Fh%2F%E2%80%AEgpj.exe",
            "reidm://add?url=https%3A%2F%2Fh%2F%FF",
            "reidm://add?url=https%3A%2F%2Fh%2F%4",
            // One bad address and none is taken.
            "reidm://add?url=https%3A%2F%2Fh%2Fa&url=file%3A%2F%2F%2Fb",
        ] {
            assert_eq!(read(no), None, "{no}");
        }
        assert_eq!(read(&format!("reidm://add?url=https://h/{}", "a".repeat(LONGEST))), None);
        assert_eq!(read("reidm🙂"), None, "cut in the middle of a letter");
    }

    #[test]
    fn what_a_second_start_was_given_reaches_the_first_window_once() {
        let d = std::env::temp_dir().join(format!("reidm-gui-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(take(&d).is_empty());
        let args = from_args(&["--dark".into(), "magnet:?xt=urn:btih:a".into(), "x.torrent".into(), " ".into()]);
        assert_eq!(args.len(), 2);
        assert!(Path::new(&args[1]).is_absolute() && args[1].ends_with("x.torrent"), "{args:?}");
        hand_over(&d, &args).unwrap();
        hand_over(&d, &["https://h/b".into()]).unwrap();
        hand_over(&d, &[]).unwrap();
        std::fs::write(d.join("open/0.json"), "not a list").unwrap();
        std::fs::write(d.join("open/1.part"), "half").unwrap();
        assert_eq!(take(&d), [args[0].as_str(), args[1].as_str(), "https://h/b"]);
        assert!(take(&d).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
