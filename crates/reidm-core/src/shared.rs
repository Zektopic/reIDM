//! Links to files that people share: the address in the browser is a page about the file, with the
//! file behind a button. For a link that somebody pasted or picked, this is the file's own address.
//!
//! Only by the forms the services themselves give, and only by the address: nothing is asked of
//! them here. A link that needs an account answers with that service's sign-in page as before.

/// The file behind the shared link `link`, when it is one of a service known here.
pub fn direct(link: &str) -> Option<String> {
    let u = url::Url::parse(link.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let host = u.host_str()?.to_ascii_lowercase();
    let parts: Vec<&str> = u.path_segments()?.collect();
    let param = |name: &str| u.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty());
    match host.as_str() {
        "drive.google.com" => {
            let id = match parts[..] {
                ["file", "d", id, ..] => id.to_string(),
                ["open" | "uc"] => param("id")?,
                _ => return None,
            };
            // What the page's *Download anyway* leads to. `confirm`: without it, a file too large for
            // Google to look for viruses in is answered with a page that says so.
            let mut d = url::Url::parse("https://drive.usercontent.google.com/download").ok()?;
            d.query_pairs_mut().append_pair("id", &id).append_pair("export", "download").append_pair("confirm", "t");
            if let Some(k) = param("resourcekey") {
                d.query_pairs_mut().append_pair("resourcekey", &k);
            }
            Some(d.into())
        }
        // A file (`/s/`, `/scl/fi/`) or a folder, which comes as a ZIP file (`/sh/`, `/scl/fo/`).
        "dropbox.com" | "www.dropbox.com" if matches!(parts[..], ["s" | "sh", _, ..] | ["scl", "fi" | "fo", _, ..]) => Some(with_param(&u, "dl", "1", &["raw"])),
        // SharePoint, and OneDrive for work and school: `/:w:/g/personal/…`, whose letter is the type.
        // A folder (`:f:`) can't be had this way.
        h if h.ends_with(".sharepoint.com") && parts[0].len() == 3 && parts[0].starts_with(':') && parts[0].ends_with(':') && parts[0] != ":f:" => {
            Some(with_param(&u, "download", "1", &["web"]))
        }
        "github.com" | "www.github.com" => match parts[..] {
            [owner, repo, "blob", reference, first, ..] if !first.is_empty() => {
                let rest = u.path().splitn(5, '/').nth(4)?.split_once('/')?.1;
                Some(format!("https://github.com/{owner}/{repo}/raw/{reference}/{rest}"))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Where a public folder of Google Drive's is shown as a plain page, for other sites to embed: the one
/// form of it that needs neither a script nor a key, and it has every entry.
pub(crate) const DRIVE_FOLDER: &str = "https://drive.google.com/embeddedfolderview";

/// The number of the Google Drive folder that `link` shows, and the key that older ones have besides.
pub fn drive_folder(link: &str) -> Option<(String, Option<String>)> {
    let u = url::Url::parse(link.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str() == Some("drive.google.com"))?;
    let param = |name: &str| u.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned()).filter(|v| is_id(v));
    let parts: Vec<&str> = u.path_segments()?.collect();
    let id = match parts[..] {
        ["drive", "folders", id, ..] | ["drive", "u", _, "folders", id, ..] => id.to_string(),
        ["embeddedfolderview" | "folderview"] => param("id")?,
        _ => return None,
    };
    is_id(&id).then(|| (id, param("resourcekey")))
}

fn is_id(s: &str) -> bool {
    (5..=200).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A document made in Google's own editors is no file; this is it as one, with the type that gives it.
pub(crate) fn exported(link: &str) -> Option<(String, &'static str)> {
    let u = url::Url::parse(link.trim()).ok().filter(|u| u.scheme() == "https" && u.host_str() == Some("docs.google.com"))?;
    let parts: Vec<&str> = u.path_segments()?.collect();
    let [kind, "d", id, ..] = parts[..] else { return None };
    let ext = match kind {
        "document" => "docx",
        "spreadsheets" => "xlsx",
        "presentation" => "pptx",
        _ => return None,
    };
    is_id(id).then(|| (format!("https://docs.google.com/{kind}/d/{id}/export?format={ext}"), ext))
}

/// Whether Google Drive has answered with a page of its own in place of the file. It does so with a plain
/// *200 OK*, and the page must not be saved under the file's name.
pub(crate) fn is_drives_page(url: &str, content_type: Option<&str>, named: bool, size: Option<u64>) -> bool {
    !named && size != Some(0) && content_type == Some("text/html") && url::Url::parse(url).is_ok_and(|u| u.host_str() == Some("drive.usercontent.google.com"))
}

/// `u` with the parameter `name` set to `value`, and without those in `drop`.
fn with_param(u: &url::Url, name: &str, value: &str, drop: &[&str]) -> String {
    let kept: Vec<(String, String)> = u.query_pairs().filter(|(k, _)| k != name && !drop.contains(&&**k)).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    let mut u = u.clone();
    u.query_pairs_mut().clear().extend_pairs(kept).append_pair(name, value);
    u.set_fragment(None);
    u.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_folder_is_known_by_its_address() {
        let id = "1gd3xLkmjT8IckN6WtMbyFZvLR4exRIkn";
        for link in ["https://drive.google.com/drive/folders/ID?usp=sharing", "https://drive.google.com/drive/u/0/folders/ID", "https://drive.google.com/embeddedfolderview?id=ID#list", "http://drive.google.com/folderview?id=ID"] {
            assert_eq!(drive_folder(&link.replace("ID", id)), Some((id.to_string(), None)), "{link}");
        }
        assert_eq!(drive_folder("https://drive.google.com/drive/folders/1abcdef?resourcekey=0-abc_D"), Some(("1abcdef".into(), Some("0-abc_D".into()))));
        for no in ["https://drive.google.com/drive/my-drive", "https://drive.google.com/file/d/1abcdef/view", "https://drive.google.com.evil.example/drive/folders/1abcdef", "https://drive.google.com/drive/folders/..%2Fx", "https://drive.google.com/drive/folders/"] {
            assert_eq!(drive_folder(no), None, "{no}");
        }
        assert_eq!(exported("https://docs.google.com/spreadsheets/d/1h6wQX7/edit?usp=drive_web"), Some(("https://docs.google.com/spreadsheets/d/1h6wQX7/export?format=xlsx".into(), "xlsx")));
        assert_eq!(exported("https://docs.google.com/forms/d/1h6wQX7/edit"), None);

        let at = "https://drive.usercontent.google.com/download?id=1abcdef&export=download&confirm=t";
        assert!(is_drives_page(at, Some("text/html"), false, Some(2040)));
        assert!(!is_drives_page(at, Some("text/html"), true, Some(2040)), "somebody's own page, which comes with its name");
        assert!(!is_drives_page(at, Some("text/html"), false, Some(0)) && !is_drives_page(at, Some("application/pdf"), false, None) && !is_drives_page("https://example.com/", Some("text/html"), false, None));
    }

    #[test]
    fn a_shared_link_leads_to_its_file() {
        let drive = "https://drive.usercontent.google.com/download?id=1l_5RK28-x&export=download&confirm=t";
        for (link, file) in [
            ("https://drive.google.com/file/d/1l_5RK28-x/view?usp=sharing", drive),
            ("https://drive.google.com/open?id=1l_5RK28-x", drive),
            ("https://drive.google.com/uc?export=download&id=1l_5RK28-x", drive),
            ("https://drive.google.com/file/d/1l_5RK28-x/view?resourcekey=0-ab", "https://drive.usercontent.google.com/download?id=1l_5RK28-x&export=download&confirm=t&resourcekey=0-ab"),
            ("https://www.dropbox.com/s/abc/My%20file.zip?dl=0", "https://www.dropbox.com/s/abc/My%20file.zip?dl=1"),
            ("https://www.dropbox.com/scl/fi/abc/a.pdf?rlkey=k9&st=x&dl=0", "https://www.dropbox.com/scl/fi/abc/a.pdf?rlkey=k9&st=x&dl=1"),
            ("https://contoso-my.sharepoint.com/:w:/g/personal/me/Eabc?e=4aB", "https://contoso-my.sharepoint.com/:w:/g/personal/me/Eabc?e=4aB&download=1"),
            ("https://github.com/rust-lang/rust/blob/HEAD/library/std/src/lib.rs#L10", "https://github.com/rust-lang/rust/raw/HEAD/library/std/src/lib.rs"),
        ] {
            assert_eq!(direct(link).as_deref(), Some(file), "{link}");
        }
        for page in [
            "https://drive.google.com/drive/folders/1abc",
            "https://drive.google.com/",
            "https://docs.google.com/document/d/1abc/edit",
            "https://www.dropbox.com/home",
            "https://contoso.sharepoint.com/:f:/g/personal/me/Eabc",
            "https://contoso.sharepoint.com/sites/team",
            "https://github.com/rust-lang/rust",
            "https://github.com/rust-lang/rust/blob/HEAD",
            "https://github.com/rust-lang/rust/releases/download/1.0/a.zip",
            "https://github.com.evil.example/a/b/blob/c/d",
            "ftp://drive.google.com/file/d/1abc/view",
        ] {
            assert_eq!(direct(page), None, "{page}");
        }
    }
}
