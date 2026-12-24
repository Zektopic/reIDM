//! *Open magnet links, .torrent files and reidm:// links with reIDM*: telling the desktop that
//! this program takes them. For the current user only, when the user (or, on Windows, a box in
//! the installer) asks for it, and undone completely by unticking it. What is opened that way
//! is `crate::opened`'s.
//!
//! On Linux a desktop entry of its own, put first among the programs for these types in
//! `mimeapps.list`; the program that was there before stays second, and is back when ours goes.
//! On Windows the registry entries that list reIDM under *Default apps*, where Windows leaves the
//! choice to the user. Not on macOS, which tells a program about a link in a way the window
//! toolkit doesn't pass on.

/// Whether reIDM opens these; `None` where it can't be asked to, a portable copy among them.
pub fn enabled() -> Option<bool> {
    if reidm_core::portable_dir().is_some() {
        return None;
    }
    imp::enabled()
}

/// Name this program in the entry when the one it names isn't there any more.
pub fn mend() {
    #[cfg(all(unix, not(target_os = "macos")))]
    imp::mend();
}

/// Turn it on or off.
pub fn set(on: bool) -> Result<(), String> {
    if reidm_core::portable_dir().is_some() {
        return Err("a portable copy of reIDM registers nothing with the computer".into());
    }
    imp::set(on)
}

#[cfg_attr(not(any(test, all(unix, not(target_os = "macos")))), allow(dead_code))]
mod mimeapps {
    pub const ENTRY: &str = "reidm-links.desktop";
    pub const TYPES: [&str; 3] = ["x-scheme-handler/magnet", "x-scheme-handler/reidm", "application/x-bittorrent"];
    const DEFAULTS: &str = "[Default Applications]";

    pub fn entry(exec: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName=reIDM\nComment=Adds magnet links, .torrent files and reidm:// links\nExec={exec} %U\nIcon=reidm\nTerminal=false\nNoDisplay=true\nMimeType={};\n",
            TYPES.join(";")
        )
    }

    /// The programs of a line `type=a.desktop;b.desktop;`, without ours.
    fn others(list: &str) -> Vec<&str> {
        list.split(';').map(str::trim).filter(|p| !p.is_empty() && *p != ENTRY).collect()
    }

    /// Is ours the first for magnet links?
    pub fn first(text: &str) -> bool {
        let mut inside = false;
        text.lines().map(str::trim).any(|l| {
            if l.starts_with('[') {
                inside = l == DEFAULTS;
            }
            inside && l.split_once('=').is_some_and(|(k, v)| k.trim() == TYPES[0] && v.split(';').next().is_some_and(|p| p.trim() == ENTRY))
        })
    }

    /// `mimeapps.list` with ours first for its types, or without it anywhere. Every other line
    /// stays as it is.
    pub fn with(text: &str, on: bool) -> String {
        let mut out: Vec<String> = Vec::new();
        let mut inside = false;
        // Which types had a line, and where the section's first line goes.
        let (mut had, mut start) = (Vec::new(), None);
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with('[') {
                inside = l == DEFAULTS;
                out.push(line.to_string());
                if inside {
                    start.get_or_insert(out.len());
                }
                continue;
            }
            let ours = l.split_once('=').and_then(|(k, v)| TYPES.iter().find(|t| **t == k.trim()).map(|t| (*t, v)));
            match ours {
                Some((t, list)) if inside => {
                    let mut programs = others(list);
                    if on {
                        programs.insert(0, ENTRY);
                    }
                    had.push(t);
                    if !programs.is_empty() {
                        out.push(format!("{t}={}", programs.join(";")));
                    }
                }
                _ => out.push(line.to_string()),
            }
        }
        if on {
            let at = start.unwrap_or_else(|| {
                if out.last().is_some_and(|l| !l.trim().is_empty()) {
                    out.push(String::new());
                }
                out.push(DEFAULTS.to_string());
                out.len()
            });
            for t in TYPES.iter().filter(|t| !had.contains(*t)).rev() {
                out.insert(at, format!("{t}={ENTRY}"));
            }
        }
        out.join("\n") + "\n"
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::mimeapps;
    use crate::autostart::{desktop_exec, exec_of, program, program_in, write_or_remove};
    use std::path::PathBuf;

    fn dir(var: &str, home: &str) -> Option<PathBuf> {
        std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(home)))
    }

    fn files() -> Option<(PathBuf, PathBuf)> {
        Some((dir("XDG_DATA_HOME", ".local/share")?.join("applications").join(mimeapps::ENTRY), dir("XDG_CONFIG_HOME", ".config")?.join("mimeapps.list")))
    }

    pub fn enabled() -> Option<bool> {
        let (entry, list) = files()?;
        Some(entry.is_file() && std::fs::read_to_string(list).is_ok_and(|t| mimeapps::first(&t)))
    }

    /// As [`crate::autostart::mend`], for the entry that opens links.
    pub fn mend() {
        let Some((entry, _)) = files() else { return };
        let dead = std::fs::read_to_string(entry).ok().and_then(|t| exec_of(&t)).and_then(|c| program_in(&c)).is_some_and(|p| p.is_absolute() && !p.exists());
        if dead && enabled() == Some(true) {
            let _ = set(true);
        }
    }

    pub fn set(on: bool) -> Result<(), String> {
        let (entry, list) = files().ok_or("can't find your settings folder: HOME is not set")?;
        let before = match std::fs::read_to_string(&list) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            // Written over, everything else the user has chosen would be gone.
            Err(e) => return Err(format!("can't read {}: {e}", list.display())),
        };
        let after = mimeapps::with(&before, on);
        if on {
            write_or_remove(&entry, Some(mimeapps::entry(&desktop_exec(&[&program()?.to_string_lossy()]))))?;
        }
        if after != before && (on || !before.is_empty()) {
            // Beside it and then in its place, so that it is never half written; where the list
            // is a link to a file kept elsewhere, in that file's place.
            let to = std::fs::canonicalize(&list).unwrap_or(list);
            let part = to.with_extension("list.reidm-part");
            write_or_remove(&part, Some(after))?;
            std::fs::rename(&part, &to).map_err(|e| format!("can't write {}: {e}", to.display()))?;
        }
        if !on {
            write_or_remove(&entry, None)?;
        }
        // Some desktops read an index of the entries rather than the entries.
        if let Some(d) = entry.parent() {
            let _ = std::process::Command::new("update-desktop-database").arg(d).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn enabled() -> Option<bool> {
        None
    }

    pub fn set(_on: bool) -> Result<(), String> {
        Err("not on macOS".into())
    }
}

#[cfg(windows)]
mod imp {
    use crate::autostart::program;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

    /// The name reIDM has under *Default apps*.
    const REGISTERED: &str = r"Software\RegisteredApplications";
    const ABOUT: &str = r"Software\reIDM\Capabilities";
    /// What a link or a file opened with reIDM is called, and runs.
    const LINK: &str = r"Software\Classes\reIDM.Link";
    const FILE: &str = r"Software\Classes\reIDM.Torrent";
    /// Nobody else's: reIDM's own kind of link.
    const OWN: &str = r"Software\Classes\reidm";
    const MAGNET: &str = r"Software\Classes\magnet";
    const TORRENTS: &str = r"Software\Classes\.torrent\OpenWithProgids";

    fn put(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
        let (key, name, value) = (HSTRING::from(key), name.map(HSTRING::from), HSTRING::from(value));
        let bytes = (value.len() + 1) * 2; // UTF-16 with its terminating zero
        let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
        // SAFETY: zero-terminated UTF-16 strings, all alive for the call; `value` has `bytes` bytes.
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, name, REG_SZ.0, Some(value.as_ptr().cast()), bytes as u32) };
        if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("Windows refused to register reIDM (error {})", r.0)) }
    }

    fn there(root: HKEY, key: &str, name: PCWSTR) -> bool {
        let mut len = 0u32;
        // SAFETY: a size query: no buffer, `len` receives the size.
        unsafe { RegGetValueW(root, &HSTRING::from(key), name, RRF_RT_REG_SZ, None, None, Some(&mut len)) == ERROR_SUCCESS }
    }

    /// Ours, rather than another torrent program's: it says which class it stands for.
    fn magnet_is_ours() -> bool {
        there(HKEY_CURRENT_USER, MAGNET, w!("reIDM"))
    }

    pub fn enabled() -> Option<bool> {
        Some(there(HKEY_CURRENT_USER, REGISTERED, w!("reIDM")))
    }

    pub fn set(on: bool) -> Result<(), String> {
        let done = if on { register() } else { remove() };
        // SAFETY: no item is named; Windows and open programs look the types up again.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        done
    }

    fn register() -> Result<(), String> {
        let exe = program()?;
        // Quoted, so that what is opened is always one argument.
        let (run, icon) = (format!("\"{}\" \"%1\"", exe.display()), format!("{},0", exe.display()));
        let class = |key: &str, name: &str, scheme: bool| -> Result<(), String> {
            put(key, None, name)?;
            if scheme {
                put(key, Some("URL Protocol"), "")?;
            }
            put(&format!(r"{key}\DefaultIcon"), None, &icon)?;
            put(&format!(r"{key}\shell\open\command"), None, &run)
        };
        class(LINK, "Download link", true)?;
        class(FILE, "Torrent", false)?;
        class(OWN, "URL:reIDM link", true)?;
        // Without any program for magnet links Windows asks nothing and does nothing; where there
        // is one, choosing between them is left to the user.
        if magnet_is_ours() || !there(HKEY_CLASSES_ROOT, r"magnet\shell\open\command", PCWSTR::null()) {
            class(MAGNET, "URL:Magnet link", true)?;
            put(MAGNET, Some("reIDM"), "")?;
        }
        put(TORRENTS, Some("reIDM.Torrent"), "")?;
        put(ABOUT, Some("ApplicationName"), "reIDM")?;
        put(ABOUT, Some("ApplicationDescription"), "Download manager")?;
        put(ABOUT, Some("ApplicationIcon"), &icon)?;
        put(&format!(r"{ABOUT}\URLAssociations"), Some("magnet"), "reIDM.Link")?;
        put(&format!(r"{ABOUT}\URLAssociations"), Some("reidm"), "reIDM.Link")?;
        put(&format!(r"{ABOUT}\FileAssociations"), Some(".torrent"), "reIDM.Torrent")?;
        // Last: this is what `enabled` goes by.
        put(REGISTERED, Some("reIDM"), ABOUT)
    }

    fn remove() -> Result<(), String> {
        let mut keys = vec![LINK, FILE, OWN, ABOUT];
        if magnet_is_ours() {
            keys.push(MAGNET);
        }
        let mut failed = None;
        // All of it, even when one is refused.
        let mut check = |r: windows::Win32::Foundation::WIN32_ERROR| {
            if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
                failed.get_or_insert(r.0);
            }
        };
        for key in keys {
            // SAFETY: a zero-terminated key name, alive for the call; one of reIDM's own keys.
            check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) });
        }
        for (key, name) in [(TORRENTS, w!("reIDM.Torrent")), (REGISTERED, w!("reIDM"))] {
            // SAFETY: zero-terminated key and value names, alive for the call.
            check(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name) });
        }
        failed.map_or(Ok(()), |e| Err(format!("Windows refused to remove some of reIDM's entries (error {e})")))
    }
}

#[cfg(test)]
mod tests {
    use super::mimeapps::{entry, first, with};

    #[test]
    fn the_program_before_ours_is_back_when_ours_goes() {
        let before = "[Added Associations]\nx-scheme-handler/magnet=qbittorrent.desktop;\n\n[Default Applications]\ntext/html=firefox.desktop\nx-scheme-handler/magnet=transmission.desktop\n# mine\n\n[Removed Associations]\nx/y=z.desktop\n";
        let on = with(before, true);
        assert!(first(&on) && !first(before));
        assert!(on.contains("\nx-scheme-handler/magnet=reidm-links.desktop;transmission.desktop\n"), "{on}");
        assert!(on.contains("[Default Applications]\nx-scheme-handler/reidm=reidm-links.desktop\napplication/x-bittorrent=reidm-links.desktop\ntext/html"), "{on}");
        assert_eq!(with(&on, true), on, "twice is once");
        assert_eq!(with(&on, false), before);
        assert_eq!(with(before, false), before);
    }

    #[test]
    fn a_list_without_defaults_gets_them() {
        for empty in ["", "[Added Associations]\na/b=c.desktop"] {
            let on = with(empty, true);
            assert!(first(&on), "{on}");
            assert_eq!(on.matches("reidm-links.desktop").count(), 3, "{on}");
            assert!(on.starts_with(empty));
        }
        assert!(!first("[Added Associations]\nx-scheme-handler/magnet=reidm-links.desktop\n"));
        assert!(!first("[Default Applications]\nx-scheme-handler/magnet=a.desktop;reidm-links.desktop\n"), "second");
        assert!(entry("/usr/bin/reidm-gui").contains("\nExec=/usr/bin/reidm-gui %U\n"));
    }
}
