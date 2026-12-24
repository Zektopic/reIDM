//! Browser integration on disk: the native-messaging host manifest, and the copy of reIDM's
//! own extension that browsers load.
//!
//! `com.zektopic.reidm` is served by `reidm-host` and lets reIDM's extension start reIDM on
//! demand. Chromium-family browsers find a host through a JSON manifest: in a per-browser
//! directory on Linux and macOS, through a registry key pointing at the file on Windows.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// reIDM's own extension and its host. The Chromium ID is fixed by the `key` in the extension
/// manifest; Firefox has no such key, so its `browser_specific_settings.gecko.id` names it, and
/// the native host admits that ID in `allowed_extensions`.
pub const REIDM_HOST_NAME: &str = "com.zektopic.reidm";
pub const REIDM_EXTENSION_ID: &str = "pgeonmdaagbiccimgojpafdjcipcfnlc";
pub const REIDM_FIREFOX_ID: &str = "reidm@zektopic.in";

#[cfg(not(windows))]
struct Target {
    browser: &'static str,
    firefox: bool,
    dir: PathBuf,
}

#[cfg(not(windows))]
fn targets() -> Vec<Target> {
    targets_in(&directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()).unwrap_or_default())
}

/// Where each browser of the user whose folder is `home` looks for hosts. A browser is there when the
/// folder around that one is.
#[cfg(not(windows))]
fn targets_in(home: &Path) -> Vec<Target> {
    #[allow(unused_mut)]
    let mut t = Vec::new();
    #[cfg(target_os = "linux")]
    {
        let c = home.join(".config");
        for (b, d) in [
            ("chrome", "google-chrome"),
            ("chrome-beta", "google-chrome-beta"),
            ("chrome-dev", "google-chrome-unstable"),
            ("chromium", "chromium"),
            ("edge", "microsoft-edge"),
            ("edge-beta", "microsoft-edge-beta"),
            ("edge-dev", "microsoft-edge-dev"),
            ("brave", "BraveSoftware/Brave-Browser"),
            ("brave-beta", "BraveSoftware/Brave-Browser-Beta"),
            ("brave-nightly", "BraveSoftware/Brave-Browser-Nightly"),
            ("opera", "opera"),
            ("opera-beta", "opera-beta"),
            ("vivaldi", "vivaldi"),
            ("vivaldi-snapshot", "vivaldi-snapshot"),
        ] {
            t.push(Target { browser: b, firefox: false, dir: c.join(d).join("NativeMessagingHosts") });
        }
        // Firefox's relatives look in a folder of their own, not in Firefox's.
        for (b, d) in [("firefox", ".mozilla"), ("librewolf", ".librewolf"), ("waterfox", ".waterfox")] {
            t.push(Target { browser: b, firefox: true, dir: home.join(d).join("native-messaging-hosts") });
        }
    }
    #[cfg(target_os = "macos")]
    {
        let a = home.join("Library/Application Support");
        for (b, d) in [
            ("chrome", "Google/Chrome"),
            ("chrome-beta", "Google/Chrome Beta"),
            ("chrome-dev", "Google/Chrome Dev"),
            ("chrome-canary", "Google/Chrome Canary"),
            ("chromium", "Chromium"),
            ("edge", "Microsoft Edge"),
            ("edge-beta", "Microsoft Edge Beta"),
            ("edge-dev", "Microsoft Edge Dev"),
            ("brave", "BraveSoftware/Brave-Browser"),
            ("brave-beta", "BraveSoftware/Brave-Browser-Beta"),
            ("brave-nightly", "BraveSoftware/Brave-Browser-Nightly"),
            ("vivaldi", "Vivaldi"),
            ("opera", "com.operasoftware.Opera"),
        ] {
            t.push(Target { browser: b, firefox: false, dir: a.join(d).join("NativeMessagingHosts") });
        }
        for (b, d) in [("firefox", "Mozilla"), ("librewolf", "LibreWolf"), ("waterfox", "Waterfox")] {
            t.push(Target { browser: b, firefox: true, dir: a.join(d).join("NativeMessagingHosts") });
        }
    }
    t
}

/// Registry keys under which Chromium-family browsers on Windows look up native hosts.
#[cfg(windows)]
const WINDOWS_BROWSERS: [(&str, &str); 4] = [
    ("chrome", r"HKCU\Software\Google\Chrome\NativeMessagingHosts"),
    ("edge", r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts"),
    ("brave", r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts"),
    ("vivaldi", r"HKCU\Software\Vivaldi\NativeMessagingHosts"),
];

fn reidm_manifest(host_path: &Path, firefox: bool) -> serde_json::Value {
    let mut m = serde_json::json!({
        "name": REIDM_HOST_NAME,
        "description": "Starts reIDM for the reIDM browser extension",
        "type": "stdio",
        "path": host_path,
    });
    if firefox {
        m["allowed_extensions"] = serde_json::json!([REIDM_FIREFOX_ID]);
    } else {
        m["allowed_origins"] = serde_json::json!([format!("chrome-extension://{REIDM_EXTENSION_ID}/")]);
    }
    m
}

fn host_binary() -> Result<PathBuf> {
    // Resolved first, so a `reidm` symlinked onto the PATH still finds the host beside the real
    // binary (inside reIDM.app, on macOS).
    let exe = reidm_core::this_program()?.canonicalize()?;
    // Opened inside a ZIP, Windows runs a copy in a temporary folder, which is gone when it ends.
    if cfg!(windows) && std::env::temp_dir().canonicalize().is_ok_and(|t| exe.starts_with(t)) {
        anyhow::bail!("reIDM runs from a temporary folder, so the browsers aren't told of it: unpack the ZIP first, or use the installer");
    }
    let name = if cfg!(windows) { "reidm-host.exe" } else { "reidm-host" };
    let p = exe.with_file_name(name);
    p.canonicalize().map(plain_path).with_context(|| format!("{} not found next to reidm", p.display()))
}

/// `canonicalize` on Windows returns an extended-length path (`\\?\C:\…`). Browsers can't start
/// a native host by such a path — Chrome reports only "Error when communicating with the native
/// messaging host" — and it reads oddly anywhere a person sees it, so drop the prefix.
fn plain_path(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(strip_verbatim) {
        Some(s) => PathBuf::from(s),
        None => p,
    }
}

fn strip_verbatim(s: &str) -> Option<String> {
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{unc}"));
    }
    let rest = s.strip_prefix(r"\\?\")?;
    // Only a drive path has a plain spelling; leave `\\?\Volume{…}` and the like alone.
    let b = rest.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\').then(|| rest.to_string())
}

/// Write `value` to `path` unless it already holds exactly that. Returns whether it wrote.
fn write_if_changed(path: &Path, value: &serde_json::Value) -> Result<bool> {
    let bytes = serde_json::to_vec_pretty(value)?;
    if std::fs::read(path).ok().as_deref() == Some(bytes.as_slice()) {
        return Ok(false);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, bytes)?;
    Ok(true)
}

#[cfg(windows)]
use crate::registry::{default_value as reg_default_value, default_value_32 as reg_value_32, set_default as reg_set_default};

pub fn install() -> Result<()> {
    let host = host_binary()?;
    for line in ensure_reidm_host()? {
        println!("{line}");
    }
    let on = reidm_core::other_extensions_on(&reidm_core::default_data_dir());
    for line in ensure_other_hosts(on)? {
        println!("{line}");
    }
    println!("host binary: {}", host.display());
    if !on {
        println!("other download managers' extensions: off (Options › Advanced)");
    }
    Ok(())
}

/// `reidm install-host --dir <folder>`: every host's manifest into one folder, for a browser
/// whose folder reIDM doesn't know (a profile of its own, a portable or Flatpak browser) and for
/// the browser tests. The same rules as for the browsers reIDM knows: another app's working
/// manifest is left alone.
pub fn install_into(dir: &Path, firefox: bool) -> Result<()> {
    let host = host_binary()?;
    std::fs::create_dir_all(dir)?;
    let f = dir.join(format!("{REIDM_HOST_NAME}.json"));
    if write_if_changed(&f, &reidm_manifest(&host, firefox))? {
        println!("wrote {}", f.display());
    }
    // The folder's parent is the browser's user-data folder: its profiles count too.
    let mut awesome = awesome_unpacked_ids();
    if let Some(root) = dir.parent() {
        for p in [root.join("Default"), root.to_path_buf()] {
            for id in awesome_in_profile(&p) {
                if !awesome.contains(&id) {
                    awesome.push(id);
                }
            }
        }
    }
    for h in &OTHER_HOSTS {
        if let Some(line) = place(dir, h, firefox, &host, true, &awesome, false)? {
            println!("{line}");
        }
    }
    Ok(())
}

/// Register `com.zektopic.reidm` for every installed Chromium-family browser, for this user.
/// Idempotent and quiet: it only writes what is missing or stale, so the daemon runs it at
/// every start — which is what keeps the registration right after reIDM moves or is updated.
/// Returns a line per change.
pub fn ensure_reidm_host() -> Result<Vec<String>> {
    let host = host_binary()?;
    let mut changed = Vec::new();
    #[cfg(windows)]
    {
        let dir = reidm_core::default_data_dir();
        let chromium = dir.join(format!("{REIDM_HOST_NAME}.json"));
        if write_if_changed(&chromium, &reidm_manifest(&host, false))? {
            changed.push(format!("wrote {}", chromium.display()));
        }
        let firefox = dir.join(format!("{REIDM_HOST_NAME}.firefox.json"));
        if write_if_changed(&firefox, &reidm_manifest(&host, true))? {
            changed.push(format!("wrote {}", firefox.display()));
        }
        for (browser, base) in WINDOWS_BROWSERS {
            let key = format!(r"{base}\{REIDM_HOST_NAME}");
            // The installer registers its own manifest; leave any registration that already
            // leads to this host, so the two do not take turns rewriting the key.
            let current = reg_default_value(&key);
            if current.as_deref().is_some_and(|m| manifest_points_at(Path::new(m), &host)) {
                continue;
            }
            if reg_set_default(&key, &chromium) {
                changed.push(format!("{browser}: registered {REIDM_HOST_NAME}"));
            }
        }
        let key = format!(r"HKCU\Software\Mozilla\NativeMessagingHosts\{REIDM_HOST_NAME}");
        let current = reg_default_value(&key);
        if !current.as_deref().is_some_and(|m| manifest_points_at(Path::new(m), &host)) && reg_set_default(&key, &firefox) {
            changed.push(format!("firefox: registered {REIDM_HOST_NAME}"));
        }
    }
    #[cfg(not(windows))]
    changed.extend(register_in(&targets(), &host)?);
    Ok(changed)
}

/// Write the host's manifest for each of `targets` whose browser is there.
#[cfg(not(windows))]
fn register_in(targets: &[Target], host: &Path) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for t in targets {
        if !t.dir.parent().is_some_and(Path::exists) {
            continue;
        }
        let f = t.dir.join(format!("{REIDM_HOST_NAME}.json"));
        if write_if_changed(&f, &reidm_manifest(host, t.firefox))? {
            changed.push(format!("{}: wrote {}", t.browser, f.display()));
        }
    }
    Ok(changed)
}

/// Take the host's manifest away from each of `targets` that has it.
#[cfg(not(windows))]
fn unregister_in(targets: &[Target]) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for t in targets {
        let f = t.dir.join(format!("{REIDM_HOST_NAME}.json"));
        if f.exists() {
            std::fs::remove_file(&f)?;
            changed.push(format!("{}: removed {}", t.browser, f.display()));
        }
    }
    Ok(changed)
}

/// Does the host manifest at `manifest` name `host`? A relative `path` is relative to the
/// manifest's own folder, which is how the Windows installer writes it.
#[cfg_attr(not(windows), allow(dead_code))]
fn manifest_points_at(manifest: &Path, host: &Path) -> bool {
    let Ok(bytes) = std::fs::read(manifest) else { return false };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return false };
    let Some(p) = v["path"].as_str() else { return false };
    let p = Path::new(p);
    let p = if p.is_absolute() { p.to_path_buf() } else { manifest.parent().unwrap_or(Path::new(".")).join(p) };
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    let chrome = v["allowed_origins"].as_array().is_some_and(|o| o.iter().any(|x| x.as_str() == Some(&format!("chrome-extension://{REIDM_EXTENSION_ID}/"))));
    let firefox = v["allowed_extensions"].as_array().is_some_and(|o| o.iter().any(|x| x.as_str() == Some(REIDM_FIREFOX_ID)));
    (chrome || firefox) && same(&p, host)
}

pub fn uninstall() -> Result<()> {
    for line in ensure_other_hosts(false)? {
        println!("{line}");
    }
    #[cfg(windows)]
    {
        for (_, base) in WINDOWS_BROWSERS {
            crate::registry::delete(&format!(r"{base}\{REIDM_HOST_NAME}"));
        }
        crate::registry::delete(&format!(r"HKCU\Software\Mozilla\NativeMessagingHosts\{REIDM_HOST_NAME}"));
        // The manifests the keys pointed at, which `install` wrote into the data folder.
        let dir = reidm_core::default_data_dir();
        for f in [format!("{REIDM_HOST_NAME}.json"), format!("{REIDM_HOST_NAME}.firefox.json")] {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }
    #[cfg(not(windows))]
    for line in unregister_in(&targets())? {
        println!("{line}");
    }
    Ok(())
}

// ── other download managers' extensions ──────────────────────────────────
//
// Prism, Mister Download Manager and Awesome Downloader each have a browser extension that hands
// downloads to its app through a native host of the app's own name. Where that app isn't
// installed, reIDM registers `reidm-host` under the name, and the extension's downloads come to
// reIDM instead (the host translates; see `reidm-host`'s `compat`). Where the app *is* installed
// — its manifest names a program that exists, in the user's or the system's folders — its
// registration is left alone: reIDM never takes an extension away from its own app.

/// One of the other download managers' native hosts.
pub struct OtherHost {
    /// The host's name, as the extension asks for it.
    pub name: &'static str,
    pub product: &'static str,
    /// Its extension's fixed Chromium IDs (store, and unpacked where the manifest has a key).
    pub chromium_ids: &'static [&'static str],
    pub firefox_id: &'static str,
    /// Its unpacked extension has no fixed ID: the IDs found in the browsers' profiles count too.
    pub unpacked_found: bool,
}

pub const OTHER_HOSTS: [OtherHost; 3] = [
    OtherHost { name: "dev.prism.host", product: "Prism", chromium_ids: &["mmcdeiglkbfbicdjboocmhehodogilfl"], firefox_id: "prism@prismdl.site", unpacked_found: false },
    OtherHost {
        name: "com.misterdownloadmanager.host",
        product: "Mister Download Manager",
        chromium_ids: &["oogbclbbninliongijffeeggalppliok", "ejoleppdfgjdndddcjoehopknmlglojp"],
        firefox_id: "integration@misterdownloadmanager.com",
        unpacked_found: false,
    },
    OtherHost { name: "com.awesome.downloader", product: "Awesome Downloader", chromium_ids: &["dnolinbkicmedadaigcedkmndcpahmml"], firefox_id: "awesome-downloader@morluto.local", unpacked_found: true },
];

/// The manifest that sends `h`'s extension to `host_path`.
fn other_manifest(h: &OtherHost, host_path: &Path, firefox: bool, found: &[String]) -> serde_json::Value {
    let mut m = serde_json::json!({
        "name": h.name,
        "description": format!("reIDM, taking downloads from {}'s browser extension", h.product),
        "type": "stdio",
        "path": host_path,
    });
    if firefox {
        m["allowed_extensions"] = serde_json::json!([h.firefox_id]);
    } else {
        let mut ids: Vec<String> = h.chromium_ids.iter().map(|i| i.to_string()).collect();
        if h.unpacked_found {
            for id in found {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        m["allowed_origins"] = serde_json::json!(ids.iter().map(|i| format!("chrome-extension://{i}/")).collect::<Vec<_>>());
    }
    m
}

/// Who holds a manifest file.
#[derive(Debug, PartialEq)]
enum Holder {
    /// Nobody: no file.
    Free,
    /// reIDM: it names `reidm-host`.
    Ours,
    /// The other app: it names a program that exists.
    Theirs,
    /// A file naming a program that is gone (its app was uninstalled), or no manifest at all.
    Stale,
}

fn holder(manifest: &Path, host: &Path) -> Holder {
    let Ok(bytes) = std::fs::read(manifest) else {
        return if manifest.exists() { Holder::Stale } else { Holder::Free };
    };
    let Some(p) = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|v| v["path"].as_str().map(PathBuf::from)) else {
        return Holder::Stale;
    };
    let p = if p.is_absolute() { p } else { manifest.parent().unwrap_or(Path::new(".")).join(p) };
    match (p.canonicalize(), host.canonicalize()) {
        (Ok(a), Ok(b)) if a == b => Holder::Ours,
        (Ok(_), _) => Holder::Theirs,
        _ => Holder::Stale,
    }
}

/// Folders browsers read for every user, where an app's package puts its manifest: one there
/// means the app is installed, whatever the user's own folder holds. (Windows has the registry's
/// HKLM instead, read in `ensure_other_hosts`.)
#[cfg(not(windows))]
fn system_dirs(firefox: bool) -> Vec<PathBuf> {
    let d: &[&str] = match (std::env::consts::OS, firefox) {
        ("linux", true) => &["/usr/lib/mozilla/native-messaging-hosts", "/usr/lib64/mozilla/native-messaging-hosts"],
        ("linux", false) => &[
            "/etc/opt/chrome/native-messaging-hosts",
            "/etc/chromium/native-messaging-hosts",
            "/etc/opt/edge/native-messaging-hosts",
            "/etc/opt/brave.com/brave/native-messaging-hosts",
            "/etc/opt/vivaldi/native-messaging-hosts",
        ],
        ("macos", true) => &["/Library/Application Support/Mozilla/NativeMessagingHosts"],
        ("macos", false) => &[
            "/Library/Google/Chrome/NativeMessagingHosts",
            "/Library/Application Support/Chromium/NativeMessagingHosts",
            "/Library/Microsoft/Edge/NativeMessagingHosts",
            "/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts",
        ],
        _ => &[],
    };
    d.iter().map(PathBuf::from).collect()
}

/// Is `h` registered for every user by its own app?
#[cfg(not(windows))]
fn installed_for_everyone(h: &OtherHost, firefox: bool, host: &Path) -> bool {
    system_dirs(firefox).iter().any(|d| holder(&d.join(format!("{}.json", h.name)), host) == Holder::Theirs)
}

/// Bring `h`'s manifest in `dir` to what it should be: reIDM's while `on` and the app isn't
/// installed, otherwise not reIDM's. A stale manifest that reIDM replaces is kept beside as
/// `.json.before-reidm`. Returns a line when something changed.
fn place(dir: &Path, h: &OtherHost, firefox: bool, host: &Path, on: bool, found: &[String], elsewhere: bool) -> Result<Option<String>> {
    let f = dir.join(format!("{}.json", h.name));
    match (on, holder(&f, host)) {
        (_, Holder::Theirs) => Ok(None),
        (true, _) if elsewhere => {
            // The app is installed for every user; a manifest of ours here would win over its.
            if holder(&f, host) == Holder::Ours {
                std::fs::remove_file(&f)?;
                return Ok(Some(format!("{}: left to {} (installed)", f.display(), h.product)));
            }
            Ok(None)
        }
        (true, held) => {
            if held == Holder::Stale {
                let _ = std::fs::copy(&f, dir.join(format!("{}.json.before-reidm", h.name)));
            }
            Ok(write_if_changed(&f, &other_manifest(h, host, firefox, found))?.then(|| format!("wrote {} for {}'s extension", f.display(), h.product)))
        }
        (false, Holder::Ours) => {
            std::fs::remove_file(&f)?;
            Ok(Some(format!("removed {}", f.display())))
        }
        (false, _) => Ok(None),
    }
}

/// The IDs Awesome Downloader's unpacked extension has in the browsers' profiles: an unpacked
/// extension without a key gets an ID from the folder it was loaded from. Only the extensions'
/// own settings are read, never history, cookies or anything a page left.
pub fn awesome_unpacked_ids() -> Vec<String> {
    let mut ids = Vec::new();
    for root in chromium_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        let mut profiles: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| e.file_name().to_str().is_some_and(|n| n == "Default" || n.starts_with("Profile ")))
            .map(|e| e.path())
            .collect();
        // Opera keeps its one profile in the root itself.
        profiles.push(root.clone());
        for p in profiles {
            for id in awesome_in_profile(&p) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    ids
}

fn awesome_in_profile(profile: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for file in ["Preferences", "Secure Preferences"] {
        let Some(v) = std::fs::read(profile.join(file)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
        let Some(settings) = v["extensions"]["settings"].as_object() else { continue };
        for (id, e) in settings {
            let Some(dir) = e["path"].as_str().map(PathBuf::from).filter(|d| d.is_absolute()) else { continue };
            let valid = id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b));
            if valid && !ids.contains(id) && is_awesome_extension(&dir) {
                ids.push(id.clone());
            }
        }
    }
    ids
}

/// Is the extension in `dir` Awesome Downloader's? Its name, and the host it talks to.
fn is_awesome_extension(dir: &Path) -> bool {
    let named = std::fs::read(dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|m| m["name"] == "Awesome Downloader Integration");
    named && std::fs::read_to_string(dir.join("background.js")).is_ok_and(|b| b.contains("'com.awesome.downloader'"))
}

/// The Chromium-family browsers' user-data folders, whose profiles hold their extensions.
fn chromium_roots() -> Vec<PathBuf> {
    #[cfg(not(windows))]
    {
        targets().into_iter().filter(|t| !t.firefox).filter_map(|t| t.dir.parent().map(Path::to_path_buf)).collect()
    }
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
        let mut r = Vec::new();
        if let Some(l) = local {
            for d in ["Google/Chrome/User Data", "Microsoft/Edge/User Data", "BraveSoftware/Brave-Browser/User Data", "Vivaldi/User Data"] {
                r.push(l.join(d));
            }
        }
        if let Some(a) = roaming {
            r.push(a.join("Opera Software/Opera Stable"));
        }
        r
    }
}

/// Register the other download managers' hosts as reIDM's where their apps aren't installed
/// (`on`), or take reIDM's registrations of them away (`!on`). Idempotent, like
/// [`ensure_reidm_host`], and run at every start of the service. Returns a line per change.
pub fn ensure_other_hosts(on: bool) -> Result<Vec<String>> {
    let host = host_binary()?;
    let found = if on { awesome_unpacked_ids() } else { Vec::new() };
    let mut changed = Vec::new();
    #[cfg(not(windows))]
    for t in targets() {
        let Some(parent) = t.dir.parent() else { continue };
        if !parent.exists() {
            continue;
        }
        for h in &OTHER_HOSTS {
            let elsewhere = installed_for_everyone(h, t.firefox, &host);
            if let Some(line) = place(&t.dir, h, t.firefox, &host, on, &found, elsewhere)? {
                changed.push(format!("{}: {line}", t.browser));
            }
        }
    }
    #[cfg(windows)]
    {
        let dir = reidm_core::default_data_dir();
        let keys: Vec<(&str, String, bool)> = WINDOWS_BROWSERS
            .iter()
            .map(|(b, base)| (*b, base.to_string(), false))
            .chain(std::iter::once(("firefox", r"HKCU\Software\Mozilla\NativeMessagingHosts".to_string(), true)))
            .collect();
        for h in &OTHER_HOSTS {
            let chromium = dir.join(format!("{}.json", h.name));
            let firefox = dir.join(format!("{}.firefox.json", h.name));
            for (browser, base, ff) in &keys {
                let key = format!(r"{base}\{}", h.name);
                let current = reg_default_value(&key);
                let held = current.as_deref().map(|m| holder(Path::new(m), &host)).unwrap_or(Holder::Free);
                // The app's own registration, for this user or for everyone (HKLM, both views).
                let machine = key.replacen("HKCU", "HKLM", 1);
                let theirs = held == Holder::Theirs
                    || [reg_default_value(&machine), reg_value_32(&machine)].iter().flatten().any(|m| holder(Path::new(m), &host) == Holder::Theirs);
                let file = if *ff { &firefox } else { &chromium };
                if on && !theirs {
                    write_if_changed(file, &other_manifest(h, &host, *ff, &found))?;
                    if current.as_deref() != Some(&*file.to_string_lossy()) && reg_set_default(&key, file) {
                        changed.push(format!("{browser}: registered {} for {}'s extension", h.name, h.product));
                    }
                } else if held == Holder::Ours {
                    crate::registry::delete(&key);
                    changed.push(format!("{browser}: removed {}", h.name));
                }
            }
            if !on {
                let _ = std::fs::remove_file(&chromium);
                let _ = std::fs::remove_file(&firefox);
            }
        }
    }
    Ok(changed)
}

/// Log what a registration changed, for the service's log.
pub fn log_changes(r: Result<Vec<String>>) {
    match r {
        Ok(changes) => {
            for c in changes {
                tracing::info!("native host: {c}");
            }
        }
        Err(e) => tracing::debug!("native hosts not registered: {e:#}"),
    }
}

// ── the extension itself ─────────────────────────────────────────────────

/// Where the installer put reIDM's extension, if anywhere: next to the binaries on Windows,
/// in the app bundle's resources on macOS, under `/usr/share` on Linux, or the source tree when
/// running a development build from the build directory.
pub fn bundled_extension_dir() -> Option<PathBuf> {
    let exe = reidm_core::this_program().ok()?.canonicalize().ok()?;
    let bin = exe.parent()?.to_path_buf();
    let mut candidates = vec![
        bin.join("extension"),
        bin.join("../Resources/extension"),
        bin.join("../share/reidm/extension"),
        PathBuf::from("/usr/share/reidm/extension"),
    ];
    // target/debug/reidm -> the repository's own copy. Development builds only: from an
    // installed `C:\Program Files\reIDM\reidm.exe` the same path is `C:\extension`, a folder
    // any user can create, whose contents would then be offered as reIDM's extension.
    if cfg!(debug_assertions) {
        candidates.push(bin.join("../../extension"));
    }
    candidates.into_iter().find(|d| d.join("manifest.json").is_file()).and_then(|d| d.canonicalize().ok()).map(plain_path)
}

/// The folder to point a browser's *Load unpacked* at: a per-user copy of the bundled extension.
///
/// A copy rather than the installed files because those can sit where a folder picker cannot
/// reach (inside a macOS app bundle) or be replaced wholesale by an update. The copy lives at a
/// stable path, and refreshing it in place means an update to reIDM updates the extension the
/// next time the browser starts, without loading it again.
pub fn extension_dir() -> Option<PathBuf> {
    let staged = reidm_core::default_data_dir().join("browser-extension");
    staged.join("manifest.json").is_file().then_some(staged)
}

/// Bring the per-user copy up to date with the bundled extension. Returns the folder, and
/// whether anything changed.
pub fn stage_extension() -> Result<(PathBuf, bool)> {
    let src = bundled_extension_dir().context("this installation does not include the browser extension")?;
    let dst = reidm_core::default_data_dir().join("browser-extension");
    let changed = sync_dir(&src, &dst)?;
    Ok((dst, changed))
}

/// Copy `src` over `dst`, writing only files whose bytes differ and deleting files `src` no
/// longer has. Returns whether anything changed.
fn sync_dir(src: &Path, dst: &Path) -> Result<bool> {
    std::fs::create_dir_all(dst)?;
    let mut changed = false;
    let mut keep = std::collections::HashSet::new();
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        keep.insert(name.clone());
        let (from, to) = (e.path(), dst.join(&name));
        if e.file_type()?.is_dir() {
            changed |= sync_dir(&from, &to)?;
        } else {
            let bytes = std::fs::read(&from)?;
            if std::fs::read(&to).ok().as_deref() != Some(bytes.as_slice()) {
                std::fs::write(&to, bytes)?;
                changed = true;
            }
        }
    }
    for e in std::fs::read_dir(dst)? {
        let e = e?;
        if !keep.contains(&e.file_name()) {
            let p = e.path();
            if e.file_type()?.is_dir() {
                std::fs::remove_dir_all(&p)?;
            } else {
                std::fs::remove_file(&p)?;
            }
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_length_paths_lose_their_prefix() {
        assert_eq!(strip_verbatim(r"\\?\C:\Users\a\reidm-host.exe").as_deref(), Some(r"C:\Users\a\reidm-host.exe"));
        assert_eq!(strip_verbatim(r"\\?\UNC\server\share\reidm-host.exe").as_deref(), Some(r"\\server\share\reidm-host.exe"));
        assert_eq!(strip_verbatim(r"\\?\Volume{0b1c}\x"), None);
        assert_eq!(strip_verbatim(r"C:\already\plain"), None);
        assert_eq!(strip_verbatim("/usr/bin/reidm-host"), None);
    }

    #[test]
    fn sync_copies_updates_and_prunes() {
        let root = std::env::temp_dir().join(format!("reidm-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (src, dst) = (root.join("src"), root.join("dst"));
        std::fs::create_dir_all(src.join("icons")).unwrap();
        std::fs::write(src.join("manifest.json"), b"{}").unwrap();
        std::fs::write(src.join("icons/16.png"), b"png").unwrap();
        assert!(sync_dir(&src, &dst).unwrap());
        assert!(!sync_dir(&src, &dst).unwrap(), "a second sync changes nothing");
        std::fs::write(src.join("manifest.json"), b"{\"v\":2}").unwrap();
        std::fs::write(dst.join("stale.js"), b"old").unwrap();
        assert!(sync_dir(&src, &dst).unwrap());
        assert_eq!(std::fs::read(dst.join("manifest.json")).unwrap(), b"{\"v\":2}");
        assert!(!dst.join("stale.js").exists());
        assert!(dst.join("icons/16.png").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_host_path_is_resolved_against_the_manifest() {
        let root = std::env::temp_dir().join(format!("reidm-mf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let host = root.join("reidm-host");
        std::fs::write(&host, b"").unwrap();
        let mf = root.join("m.json");
        let mut m = reidm_manifest(Path::new("reidm-host"), false);
        std::fs::write(&mf, serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(manifest_points_at(&mf, &host));
        m["allowed_origins"] = serde_json::json!(["chrome-extension://someoneelse/"]);
        std::fs::write(&mf, serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(!manifest_points_at(&mf, &host), "a manifest for another extension does not count");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reidm_host_admits_only_reidms_extension() {
        let m = reidm_manifest(Path::new("/usr/bin/reidm-host"), false);
        assert_eq!(m["name"], REIDM_HOST_NAME);
        assert_eq!(m["allowed_origins"], serde_json::json!([format!("chrome-extension://{REIDM_EXTENSION_ID}/")]));
    }

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("reidm-other-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn another_apps_working_registration_is_left_alone() {
        let root = scratch("theirs");
        let host = root.join("reidm-host");
        let prism = root.join("prism-native-host");
        std::fs::write(&host, b"").unwrap();
        std::fs::write(&prism, b"").unwrap();
        let dir = root.join("NativeMessagingHosts");
        std::fs::create_dir_all(&dir).unwrap();
        let theirs = serde_json::json!({ "name": "dev.prism.host", "path": prism, "type": "stdio", "allowed_origins": [] });
        std::fs::write(dir.join("dev.prism.host.json"), theirs.to_string()).unwrap();
        let h = &OTHER_HOSTS[0];
        assert_eq!(place(&dir, h, false, &host, true, &[], false).unwrap(), None);
        assert_eq!(std::fs::read_to_string(dir.join("dev.prism.host.json")).unwrap(), theirs.to_string());
        // Turning the option off doesn't touch it either.
        assert_eq!(place(&dir, h, false, &host, false, &[], false).unwrap(), None);
        assert!(dir.join("dev.prism.host.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_free_or_stale_name_is_taken_and_given_back() {
        let root = scratch("free");
        let host = root.join("reidm-host");
        std::fs::write(&host, b"").unwrap();
        let dir = root.join("NativeMessagingHosts");
        std::fs::create_dir_all(&dir).unwrap();
        let mister = &OTHER_HOSTS[1];
        let f = dir.join("com.misterdownloadmanager.host.json");
        assert!(place(&dir, mister, false, &host, true, &[], false).unwrap().is_some());
        let m: serde_json::Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(m["allowed_origins"], serde_json::json!(["chrome-extension://oogbclbbninliongijffeeggalppliok/", "chrome-extension://ejoleppdfgjdndddcjoehopknmlglojp/"]));
        assert_eq!(holder(&f, &host), Holder::Ours);
        assert_eq!(place(&dir, mister, false, &host, true, &[], false).unwrap(), None, "a second run changes nothing");
        // The app was uninstalled and left its manifest naming a program that is gone.
        let stale = serde_json::json!({ "name": "dev.prism.host", "path": root.join("gone/prism-native-host"), "type": "stdio" });
        std::fs::write(dir.join("dev.prism.host.json"), stale.to_string()).unwrap();
        assert!(place(&dir, &OTHER_HOSTS[0], true, &host, true, &[], false).unwrap().is_some());
        assert!(dir.join("dev.prism.host.json.before-reidm").exists());
        // Off: reIDM's registrations go.
        assert!(place(&dir, mister, false, &host, false, &[], false).unwrap().is_some());
        assert!(!f.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_app_installed_for_everyone_wins_over_reidm() {
        let root = scratch("everyone");
        let host = root.join("reidm-host");
        std::fs::write(&host, b"").unwrap();
        let dir = root.join("NativeMessagingHosts");
        std::fs::create_dir_all(&dir).unwrap();
        let h = &OTHER_HOSTS[2];
        assert_eq!(place(&dir, h, false, &host, true, &[], true).unwrap(), None);
        assert!(!dir.join("com.awesome.downloader.json").exists());
        // A manifest of ours from before the app was installed goes, or it would win over the app's.
        place(&dir, h, false, &host, true, &[], false).unwrap();
        assert!(place(&dir, h, false, &host, true, &[], true).unwrap().is_some());
        assert!(!dir.join("com.awesome.downloader.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn awesome_downloaders_unpacked_ids_are_found_and_admitted() {
        let root = scratch("awesome");
        let ext = root.join("awesome-extension");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("manifest.json"), r#"{"name":"Awesome Downloader Integration","background":{"service_worker":"background.js"}}"#).unwrap();
        std::fs::write(ext.join("background.js"), "const HOST = 'com.awesome.downloader';").unwrap();
        let other = root.join("other-extension");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("manifest.json"), r#"{"name":"Something else"}"#).unwrap();
        let profile = root.join("Default");
        std::fs::create_dir_all(&profile).unwrap();
        let prefs = serde_json::json!({ "extensions": { "settings": {
            "abcdefghijklmnopabcdefghijklmnop": { "path": ext },
            "ponmlkjihgfedcbaponmlkjihgfedcba": { "path": other },
            "not-an-id": { "path": ext }
        }}});
        std::fs::write(profile.join("Secure Preferences"), prefs.to_string()).unwrap();
        let ids = awesome_in_profile(&profile);
        assert_eq!(ids, vec!["abcdefghijklmnopabcdefghijklmnop".to_string()]);
        let m = other_manifest(&OTHER_HOSTS[2], Path::new("/usr/bin/reidm-host"), false, &ids);
        assert_eq!(m["allowed_origins"], serde_json::json!(["chrome-extension://dnolinbkicmedadaigcedkmndcpahmml/", "chrome-extension://abcdefghijklmnopabcdefghijklmnop/"]));
        // Only Awesome Downloader's host admits IDs found this way.
        let m = other_manifest(&OTHER_HOSTS[0], Path::new("/usr/bin/reidm-host"), false, &ids);
        assert_eq!(m["allowed_origins"], serde_json::json!(["chrome-extension://mmcdeiglkbfbicdjboocmhehodogilfl/"]));
        let m = other_manifest(&OTHER_HOSTS[0], Path::new("/usr/bin/reidm-host"), true, &ids);
        assert_eq!(m["allowed_extensions"], serde_json::json!(["prism@prismdl.site"]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_firefox_host_admits_only_reidms_firefox_id() {
        let m = reidm_manifest(Path::new("/usr/bin/reidm-host"), true);
        assert_eq!(m["allowed_extensions"], serde_json::json!([REIDM_FIREFOX_ID]));
        assert!(m.get("allowed_origins").is_none(), "Firefox hosts use allowed_extensions, not origins");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn firefoxs_relatives_and_beta_browsers_get_the_host_only_where_they_are() {
        let home = std::env::temp_dir().join(format!("reidm-browsers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for d in [".librewolf", ".waterfox", ".config/microsoft-edge-beta", ".config/BraveSoftware/Brave-Browser-Nightly"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let t = targets_in(&home);
        let changed = register_in(&t, Path::new("/opt/reidm-host")).unwrap();
        assert_eq!(changed.len(), 4, "{changed:?}");
        assert!(!home.join(".mozilla").exists() && !home.join(".config/google-chrome").exists(), "no folder is made for a browser that isn't there");
        let read = |d: &str| -> serde_json::Value { serde_json::from_slice(&std::fs::read(home.join(d).join(format!("{REIDM_HOST_NAME}.json"))).unwrap()).unwrap() };
        for d in [".librewolf", ".waterfox"] {
            let m = read(&format!("{d}/native-messaging-hosts"));
            assert_eq!(m["allowed_extensions"][0], REIDM_FIREFOX_ID, "{d}");
        }
        assert!(read(".config/microsoft-edge-beta/NativeMessagingHosts")["allowed_origins"][0].as_str().unwrap().contains(REIDM_EXTENSION_ID));
        assert_eq!(unregister_in(&t).unwrap().len(), 4);
        assert!(!home.join(".librewolf/native-messaging-hosts").join(format!("{REIDM_HOST_NAME}.json")).exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
