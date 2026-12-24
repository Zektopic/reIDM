//! Categories: each download is filed by its type into a folder of its own — Compressed,
//! Documents, Images, Music, Programs, Video — under the download folder unless the user moved
//! one. Anything else is *General* and goes to the download folder itself. The user can add categories
//! of their own, and further types to these: theirs come first.

use crate::Settings;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Category {
    General,
    Compressed,
    Documents,
    Images,
    Music,
    Programs,
    Video,
}

/// Every category, in the order the folder settings list them.
pub const ALL: [Category; 7] = [
    Category::General,
    Category::Compressed,
    Category::Documents,
    Category::Images,
    Category::Music,
    Category::Programs,
    Category::Video,
];

const COMPRESSED: &[&str] = &["7z", "ace", "arj", "bz2", "cab", "gz", "gzip", "lz", "lzh", "lzma", "r00", "r01", "rar", "sit", "sitx", "tar", "tbz", "tgz", "txz", "xz", "z", "zip", "zipx", "zst"];
const DOCUMENTS: &[&str] = &["azw3", "chm", "csv", "djvu", "doc", "docx", "epub", "md", "mobi", "odp", "ods", "odt", "pdf", "pps", "ppsx", "ppt", "pptx", "rtf", "txt", "xls", "xlsx", "xps"];
const IMAGES: &[&str] = &["avif", "bmp", "gif", "heic", "heif", "ico", "jfif", "jpeg", "jpg", "png", "psd", "raw", "svg", "tif", "tiff", "webp"];
const MUSIC: &[&str] = &["aac", "aif", "aiff", "alac", "ape", "flac", "m4a", "mka", "mp3", "mpa", "oga", "ogg", "opus", "ra", "wav", "wma"];
const PROGRAMS: &[&str] = &["apk", "appimage", "appinstaller", "appx", "appxbundle", "bin", "deb", "dmg", "exe", "flatpak", "flatpakref", "img", "iso", "jar", "msi", "msix", "msixbundle", "msu", "pkg", "rpm", "run", "sh", "snap", "xapk"];
const VIDEO: &[&str] = &["3g2", "3gp", "asf", "avi", "f4v", "flv", "m2ts", "m4v", "mkv", "mov", "mp4", "mpe", "mpeg", "mpg", "mts", "ogv", "qt", "rm", "rmvb", "ts", "vob", "webm", "wmv"];

impl Category {
    /// The category for a file name, by its extension.
    pub fn of(file_name: &str) -> Category {
        let ext = file_name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        ALL.into_iter().find(|c| c.extensions().contains(&ext.as_str())).unwrap_or(Category::General)
    }

    /// The extensions that make a file this category, lower case.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Category::General => &[],
            Category::Compressed => COMPRESSED,
            Category::Documents => DOCUMENTS,
            Category::Images => IMAGES,
            Category::Music => MUSIC,
            Category::Programs => PROGRAMS,
            Category::Video => VIDEO,
        }
    }

    /// Its name, which is also its folder's name under the download folder.
    pub fn name(self) -> &'static str {
        match self {
            Category::General => "General",
            Category::Compressed => "Compressed",
            Category::Documents => "Documents",
            Category::Images => "Images",
            Category::Music => "Music",
            Category::Programs => "Programs",
            Category::Video => "Video",
        }
    }
}

/// A category the user made.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnCategory {
    /// Also its folder's name under the download folder, unless `folder` is another.
    pub name: String,
    /// The types filed in it: `blend`, `step`.
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

/// The most of the user's own categories, and of the types in one.
pub const MOST: usize = 50;
const MOST_TYPES: usize = 200;

/// What a file is filed under: a category of the user's, or one of reIDM's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind<'a> {
    Own(&'a OwnCategory),
    Built(Category),
}

impl Kind<'_> {
    pub fn name(&self) -> &str {
        match self {
            Kind::Own(c) => &c.name,
            Kind::Built(c) => c.name(),
        }
    }
}

/// An extension as it is compared: `*.STEP` and `.step` are `step`.
pub fn tidy_extension(e: &str) -> String {
    let e = e.trim();
    e.strip_prefix('*').unwrap_or(e).trim_start_matches('.').to_lowercase()
}

/// `blend, .fbx *.obj` as a list.
pub fn extensions_typed(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for e in text.split([',', ';', ' ', '\n', '\t']).map(tidy_extension).filter(|e| !e.is_empty()) {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

impl OwnCategory {
    pub(crate) fn tidy(mut self) -> OwnCategory {
        self.name = self.name.trim().to_string();
        self.extensions = extensions_typed(&self.extensions.join(" "));
        self.folder = self.folder.filter(|f| !f.as_os_str().is_empty());
        self
    }
}

pub(crate) fn tidy_types(t: BTreeMap<Category, Vec<String>>) -> BTreeMap<Category, Vec<String>> {
    t.into_iter().map(|(c, e)| (c, extensions_typed(&e.join(" ")))).filter(|(_, e)| !e.is_empty()).collect()
}

/// Whether the user's categories and further types can be kept: every name a folder's and nobody else's,
/// every type in one place.
pub(crate) fn validate(own: &[OwnCategory], further: &BTreeMap<Category, Vec<String>>) -> Result<()> {
    if own.len() > MOST {
        bail!("{} categories are more than reIDM keeps ({MOST})", own.len());
    }
    let mut names: Vec<String> = ALL.iter().map(|c| c.name().to_lowercase()).collect();
    let mut taken: HashMap<String, String> = HashMap::new();
    let own: Vec<OwnCategory> = own.iter().cloned().map(OwnCategory::tidy).collect();
    for c in &own {
        if c.name.is_empty() || c.name.chars().count() > 40 || crate::sanitize_filename(&c.name) != c.name {
            bail!("a category's name is a folder's too: at most 40 characters, and none that a file can't have, not {:?}", c.name);
        }
        if names.contains(&c.name.to_lowercase()) {
            bail!("there is a category called {} already", c.name);
        }
        names.push(c.name.to_lowercase());
        if let Some(f) = c.folder.as_ref().filter(|f| !f.is_absolute()) {
            bail!("the {} folder must be a full path, not {}", c.name, f.display());
        }
    }
    if further.keys().any(|c| *c == Category::General) {
        bail!("General is for what no category has, so it can't be given types");
    }
    let lists = own.iter().map(|c| (c.name.as_str(), extensions_typed(&c.extensions.join(" ")))).chain(further.iter().map(|(c, e)| (c.name(), extensions_typed(&e.join(" ")))));
    for (name, list) in lists {
        if list.len() > MOST_TYPES {
            bail!("{} types in {name} are more than reIDM keeps ({MOST_TYPES})", list.len());
        }
        for e in list {
            if e.chars().count() > 20 || !e.chars().all(|c| c.is_alphanumeric() || "_-+~".contains(c)) {
                bail!("{e:?} in {name} is not a file's extension, such as blend or step");
            }
            if let Some(other) = taken.insert(e.clone(), name.to_string()) {
                bail!("{e} files can't be in both {other} and {name}");
            }
        }
    }
    Ok(())
}

impl Settings {
    /// What a file of this name is filed under. The user's word comes before reIDM's own lists.
    pub fn kind_of(&self, file_name: &str) -> Kind<'_> {
        let ext = file_name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        let has = |l: &[String]| !ext.is_empty() && l.contains(&ext);
        if let Some(c) = self.categories.iter().find(|c| has(&c.extensions)) {
            return Kind::Own(c);
        }
        let further = self.category_types.iter().find(|(_, l)| has(l)).map(|(c, _)| *c);
        Kind::Built(further.unwrap_or_else(|| Category::of(file_name)))
    }

    /// Every category: reIDM's, then the user's.
    pub fn kinds(&self) -> impl Iterator<Item = Kind<'_>> {
        ALL.into_iter().map(Kind::Built).chain(self.categories.iter().map(Kind::Own))
    }

    pub fn kind_named(&self, name: &str) -> Option<Kind<'_>> {
        self.kinds().find(|k| k.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The types filed under it, each in one category only.
    pub fn types_of(&self, k: Kind) -> Vec<String> {
        let c = match k {
            Kind::Own(c) => return c.extensions.clone(),
            Kind::Built(c) => c,
        };
        let further = self.category_types.get(&c).into_iter().flatten().cloned();
        let mut all: Vec<String> = c.extensions().iter().map(|e| e.to_string()).filter(|e| self.kind_of(&format!("x.{e}")) == Kind::Built(c)).chain(further).collect();
        all.dedup();
        all
    }

    /// The folder of a category, whether files are sorted into it or not.
    pub fn folder_of(&self, k: Kind) -> PathBuf {
        match k {
            Kind::Own(c) => c.folder.clone().unwrap_or_else(|| self.default_dir.join(&c.name)),
            Kind::Built(c) => self.folder(c),
        }
    }
}

/// The extension a file of this media type has. Only types that say what the file is (never
/// `application/octet-stream`, nor `text/plain`, which servers say of anything), and never a
/// program's: a server's word doesn't make a file one that runs.
fn extension_of(media_type: &str) -> Option<&'static str> {
    Some(match media_type {
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" | "application/x-rar-compressed" => "rar",
        "application/x-tar" => "tar",
        "application/epub+zip" => "epub",
        "application/json" => "json",
        "application/msword" => "doc",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "text/csv" => "csv",
        "text/html" | "application/xhtml+xml" => "html",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/aac" => "aac",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-msvideo" => "avi",
        "video/mpeg" => "mpg",
        "video/mp2t" => "ts",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/heic" => "heic",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "image/tiff" => "tif",
        _ => return None,
    })
}

/// `name` with the extension of its media type, when it has none: `latest`, a server says
/// `audio/ogg`, is `latest.ogg`. In an address (`from_address`) the name may also be that of the
/// script that answers, `download.php`, whose extension isn't the file's.
pub(crate) fn typed_name(name: String, media_type: Option<&str>, from_address: bool) -> String {
    const SCRIPTS: &[&str] = &["php", "asp", "aspx", "ashx", "jsp", "cgi", "do"];
    let Some(ext) = media_type.and_then(extension_of) else { return name };
    match name.rsplit_once('.') {
        Some((stem, e)) if from_address && !stem.is_empty() && SCRIPTS.contains(&e.to_ascii_lowercase().as_str()) => format!("{stem}.{ext}"),
        // `1.2` ends in a number, not in an extension.
        Some((stem, e)) if !stem.is_empty() && e.len() <= 10 && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic()) => name,
        _ => format!("{name}.{ext}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_filed_by_extension() {
        assert_eq!(Category::of("setup.EXE"), Category::Programs);
        assert_eq!(Category::of("App.msixbundle"), Category::Programs);
        assert_eq!(Category::of("talk 1080p.mp4"), Category::Video);
        assert_eq!(Category::of("song.m4a"), Category::Music);
        assert_eq!(Category::of("photos.tar.gz"), Category::Compressed);
        assert_eq!(Category::of("report.pdf"), Category::Documents);
        assert_eq!(Category::of("cat.webp"), Category::Images);
        assert_eq!(Category::of("README"), Category::General);
        assert_eq!(Category::of("data.json"), Category::General);
    }

    #[test]
    fn a_name_gets_the_extension_of_its_type_only_when_it_has_none() {
        let of = |n: &str, t: &str, addr| typed_name(n.into(), Some(t), addr);
        assert_eq!(of("latest", "audio/ogg", true), "latest.ogg");
        assert_eq!(of("report 1.2", "application/pdf", false), "report 1.2.pdf");
        assert_eq!(of("download.php", "application/zip", true), "download.zip");
        assert_eq!(of("source.php", "application/zip", false), "source.php", "the server gave that name");
        assert_eq!(of("photo.jpeg", "image/png", true), "photo.jpeg");
        assert_eq!(of("setup", "application/octet-stream", true), "setup");
        assert_eq!(of("setup", "application/x-msdownload", true), "setup", "no server's word makes it a program");
        assert_eq!(typed_name("x".into(), None, true), "x");
    }

    #[test]
    fn the_users_categories_come_before_reidms() {
        let own = |name: &str, types: &[&str], folder: Option<&str>| OwnCategory { name: name.into(), extensions: types.iter().map(|t| t.to_string()).collect(), folder: folder.map(Into::into) };
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let s = Settings {
            default_dir: format!("{root}dl").into(),
            categories: vec![own("CAD", &["step", "zip"], None), own("Books", &["epub"], Some(&format!("{root}books")))],
            category_types: BTreeMap::from([(Category::Video, vec!["braw".into(), "iso".into()])]),
            ..Settings::new("/".into(), 8, 4)
        };
        for (file, kind, dir) in [("Part.STEP", "CAD", "dl/CAD"), ("a.zip", "CAD", "dl/CAD"), ("b.epub", "Books", "books"), ("c.braw", "Video", "dl/Video"), ("d.iso", "Video", "dl/Video"), ("e.7z", "Compressed", "dl/Compressed"), ("none", "General", "dl"), ("dot.", "General", "dl")] {
            assert_eq!(s.kind_of(file).name(), kind, "{file}");
            assert_eq!(s.folder_for(file), PathBuf::from(format!("{root}{dir}")), "{file}");
        }
        assert_eq!(s.kind_named("cad").map(|k| s.folder_of(k)), Some(format!("{root}dl/CAD").into()));
        assert!(s.kind_named("Films").is_none());
        // Each type is in one list only, so whoever looks through them finds the same.
        let all: Vec<String> = s.kinds().flat_map(|k| s.types_of(k)).collect();
        assert_eq!(all.len(), all.iter().collect::<std::collections::HashSet<_>>().len());
        assert!(!s.types_of(Kind::Built(Category::Compressed)).contains(&"zip".to_string()));

        assert_eq!(extensions_typed(" .Blend, *.fbx;obj blend\n"), ["blend", "fbx", "obj"]);
        let none = BTreeMap::new();
        assert!(validate(&s.categories, &s.category_types).is_ok());
        for (bad, why) in [(own("video", &[], None), "already"), (own("../x", &[], None), "folder's"), (own("con", &[], None), "folder's"), (own(" ", &[], None), "folder's"), (own("a", &["x/y"], None), "extension"), (own("a", &[], Some("rel")), "full path")] {
            let e = validate(std::slice::from_ref(&bad), &none).unwrap_err().to_string();
            assert!(e.contains(why), "{bad:?}: {e}");
        }
        assert!(validate(&[own("a", &["x"], None), own("A", &["y"], None)], &none).is_err());
        assert!(validate(&[own("a", &["x"], None), own("b", &[".X"], None)], &none).unwrap_err().to_string().contains("both a and b"));
        assert!(validate(&[own("a", &["x"], None)], &BTreeMap::from([(Category::Video, vec!["x".into()])])).is_err());
        assert!(validate(&[], &BTreeMap::from([(Category::General, vec!["x".into()])])).is_err());
    }

    #[test]
    fn no_extension_is_in_two_categories() {
        let mut seen = std::collections::HashSet::new();
        for c in ALL {
            for e in c.extensions() {
                assert!(seen.insert(*e), "{e} is listed twice");
            }
        }
    }
}
