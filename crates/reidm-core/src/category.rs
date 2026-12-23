//! Categories: each download is filed by its type into a folder of its own — Compressed,
//! Documents, Images, Music, Programs, Video — under the download folder unless the user moved
//! one. Anything else is *General* and goes to the download folder itself.

use serde::{Deserialize, Serialize};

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
    fn no_extension_is_in_two_categories() {
        let mut seen = std::collections::HashSet::new();
        for c in ALL {
            for e in c.extensions() {
                assert!(seen.insert(*e), "{e} is listed twice");
            }
        }
    }
}
