//! Metalink files (`.meta4`, RFC 5854, and the older `.metalink`): where a file can be had, best
//! server first, and its checksum. Linux distributions publish them.

use crate::{sanitize_filename, Checksum, Request};
use anyhow::{bail, Context, Result};
use quick_xml::events::Event;

const MOST_FILES: usize = 10_000;

#[derive(Default)]
struct File {
    name: String,
    sums: Vec<Checksum>,
    /// How much they are preferred (lower is better), and the addresses.
    urls: Vec<(i64, String)>,
}

/// Whether `text` looks like a Metalink file.
pub fn is_metalink(text: &str) -> bool {
    let head: String = text.chars().take(4096).collect();
    head.trim_start_matches('\u{feff}').trim_start().starts_with('<') && head.contains("<metalink")
}

/// The downloads a Metalink file describes: for each file the best server's address, the others as
/// its mirrors, and the strongest checksum given. Files that no web server has are left out.
pub fn parse(text: &str) -> Result<Vec<Request>> {
    let mut r = quick_xml::Reader::from_str(text);
    r.config_mut().trim_text(true);
    let (mut files, mut file): (Vec<File>, Option<File>) = (Vec::new(), None);
    // The elements around the one being read; and the attributes of that one.
    let (mut at, mut attrs): (Vec<String>, Vec<(String, String)>) = (Vec::new(), Vec::new());
    let mut said = String::new();
    loop {
        match r.read_event().context("not a Metalink file, or a damaged one")? {
            Event::Start(e) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                attrs = e
                    .attributes()
                    .flatten()
                    .map(|a| (String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(|v| v.into_owned()).unwrap_or_default()))
                    .collect();
                if name == "file" {
                    file = Some(File { name: attrs.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).unwrap_or_default(), ..Default::default() });
                }
                said.clear();
                at.push(name);
            }
            Event::Text(t) => said.push_str(&t.decode().unwrap_or_default()),
            Event::GeneralRef(g) => match g.decode().unwrap_or_default().as_ref() {
                "amp" => said.push('&'),
                "lt" => said.push('<'),
                "gt" => said.push('>'),
                "quot" => said.push('"'),
                "apos" => said.push('\''),
                _ => said.extend(g.resolve_char_ref().ok().flatten()),
            },
            Event::CData(t) => said.push_str(&t.decode().unwrap_or_default()),
            Event::End(_) => {
                let name = at.pop().unwrap_or_default();
                let attr = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
                if let Some(f) = &mut file {
                    match name.as_str() {
                        "file" => {
                            files.extend(file.take());
                            if files.len() > MOST_FILES {
                                bail!("this Metalink file lists more than {MOST_FILES} files");
                            }
                        }
                        // Those inside `<pieces>` are of parts of the file.
                        "hash" if at.last().is_some_and(|p| p != "pieces") => {
                            if let Some(c) = attr("type").and_then(|t| Checksum::parse(&format!("{t}:{}", said.trim())).ok()) {
                                f.sums.push(c);
                            }
                        }
                        "url" if said.trim().starts_with("http") => {
                            // `priority` counts from 1, the best; the older `preference` up to 100, the best.
                            let rank = attr("priority").and_then(|p| p.trim().parse().ok()).or_else(|| attr("preference").and_then(|p| p.trim().parse::<i64>().ok()).map(|p| 1_000_000 - p));
                            f.urls.push((rank.unwrap_or(i64::MAX), said.trim().to_string()));
                        }
                        _ => {}
                    }
                }
                said.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let found: Vec<Request> = files
        .into_iter()
        .filter_map(|mut f| {
            f.urls.sort_by_key(|(rank, _)| *rank);
            let mut urls = f.urls.into_iter().map(|(_, u)| u);
            let url = urls.next()?;
            // Folders in a name are not followed: it is one file.
            let name = f.name.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string();
            f.sums.sort_by_key(|c| std::cmp::Reverse(c.value.len()));
            Some(Request { url, mirrors: urls.collect(), filename: Some(name).filter(|n| !n.is_empty()).map(|n| sanitize_filename(&n)), checksum: f.sums.into_iter().next(), ..Default::default() })
        })
        .collect();
    if found.is_empty() {
        bail!("this Metalink file names no web address to download from");
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_kinds_are_read_best_server_first() {
        let sum = "a".repeat(64);
        let new = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink xmlns="urn:ietf:params:xml:ns:metalink"><generator>x</generator>
<file name="../dir/distro.iso"><size>14</size>
<hash type="md5">{}</hash><hash type="sha-256">{sum}</hash>
<pieces length="7" type="sha-512"><hash>{}</hash><hash>{}</hash></pieces>
<url location="de" priority="20">https://b.example/distro.iso?a=1&amp;b=2</url>
<url location="fr" priority="1">https://a.example/distro.iso</url>
<url priority="2">ftp://c.example/distro.iso</url>
<metaurl mediatype="torrent" priority="1">https://a.example/distro.torrent</metaurl></file>
<file name="only-ftp"><url>ftp://c.example/x</url></file></metalink>"#,
            "b".repeat(32),
            "c".repeat(128),
            "d".repeat(128)
        );
        assert!(is_metalink(&new));
        let f = parse(&new).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].url.as_str(), f[0].filename.as_deref()), ("https://a.example/distro.iso", Some("distro.iso")));
        assert_eq!(f[0].mirrors, ["https://b.example/distro.iso?a=1&b=2"]);
        assert_eq!(f[0].checksum.as_ref().unwrap().value, sum, "the file's own, not a piece's");

        let old = r#"<metalink version="3.0" xmlns="http://www.metalinker.org/"><files><file name="a.zip">
<verification><hash type="sha1">da39a3ee5e6b4b0d3255bfef95601890afd80709</hash></verification>
<resources><url type="http" preference="10">http://one/a.zip</url><url type="http" preference="90">http://two/a.zip</url></resources></file></files></metalink>"#;
        let f = parse(old).unwrap();
        assert_eq!((f[0].url.as_str(), f[0].mirrors.as_slice()), ("http://two/a.zip", &["http://one/a.zip".to_string()][..]));
        assert_eq!(f[0].checksum.as_ref().unwrap().algo, crate::checksum::Algo::Sha1);

        assert!(parse("<metalink></metalink>").is_err() && parse("<a><b></a>").is_err());
        assert!(!is_metalink("https://example.com/metalink"));
    }
}
