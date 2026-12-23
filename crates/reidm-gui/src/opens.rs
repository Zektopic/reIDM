//! Which finished downloads open by themselves: the types in Options › General, and the ones
//! ticked in their Properties.
//!
//! A web page can start a download without being asked, so nothing that could run may ever open
//! this way, whatever was typed. It is a list of what may, not of what may not: a list of every
//! kind of program and script on three systems would always miss one.

use crate::model::{Item, Status};
use reidm_core::Category;

/// Opened at once when more finish together: the rest are in the list.
pub const AT_ONCE: usize = 3;

/// Of the kinds that may open, the types that can hold scripts all the same: Windows help
/// books, and SVG pictures, which open in the browser as a web page does.
const WITH_SCRIPTS: [&str; 2] = ["chm", "svg"];

/// `.PDF ` → `pdf`.
fn tidy(ext: &str) -> String {
    ext.trim().trim_start_matches(['*', '.']).to_ascii_lowercase()
}

/// May files of this type open by themselves? Documents, pictures, music and videos.
fn may_open(ext: &str) -> bool {
    matches!(Category::of(&format!("x.{ext}")), Category::Documents | Category::Images | Category::Music | Category::Video) && !WITH_SCRIPTS.contains(&ext)
}

/// The types typed in Options, separated by commas or spaces.
fn typed(types: &str) -> impl Iterator<Item = String> + '_ {
    types.split([',', ';', ' ']).map(tidy).filter(|t| !t.is_empty())
}

/// The types typed that never open by themselves, to say so.
pub fn refused(types: &str) -> Vec<String> {
    typed(types).filter(|t| !may_open(t)).collect()
}

/// The type of what a download saves, if it may open by itself: of a single file, not of a
/// torrent's folder.
fn type_of(it: &Item) -> Option<String> {
    if it.on_disk() != it.path {
        return None;
    }
    // As written: `report.pdf ` or `report.pdf.` is no PDF to Windows.
    let ext = it.file_name().rsplit_once('.')?.1.to_ascii_lowercase();
    may_open(&ext).then_some(ext)
}

/// Can this one be asked to open when it finishes?
pub fn can(it: &Item) -> bool {
    type_of(it).is_some()
}

/// Which of the downloads that have just finished to open. `asked`: ticked in its Properties.
pub fn now<'a>(finished: impl Iterator<Item = &'a Item>, types: &str, asked: impl Fn(u64) -> bool) -> Vec<u64> {
    let wanted = |it: &Item| type_of(it).is_some_and(|ext| asked(it.id) || typed(types).any(|t| t == ext));
    finished.filter(|it| it.status == Status::Done && wanted(it)).map(|it| it.id).take(AT_ONCE).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::row;

    #[test]
    fn only_the_types_asked_for_open_and_never_a_program() {
        let opens = |name: &str, types: &str| !now([row(1, name, "Done", 1000)].iter(), types, |_| false).is_empty();
        assert!(opens("Report.PDF", "epub, .pdf") && opens("song.mp3", "*.mp3;flac"));
        assert!(!opens("report.pdf", "") && !opens("report.pdf", "mp3") && !opens("README", "readme, pdf"));
        for name in ["setup.exe", "setup.pdf.exe", "run.sh", "x.lnk", "x.desktop", "x.html", "x.svg", "x.chm", "x.zip", "x.iso", "x.docm", "x.js", "x.exe ", "x.pdf ", "x.pdf."] {
            let ext = name.rsplit('.').next().unwrap();
            assert!(!opens(name, &format!("pdf, {ext}")), "{name}");
            assert!(now([row(1, name, "Done", 1000)].iter(), "", |_| true).is_empty(), "{name}, ticked in Properties");
        }
        assert_eq!(refused("pdf, .EXE sh, mp3"), ["exe", "sh"]);
    }

    #[test]
    fn a_few_at_once_and_one_ticked_by_itself() {
        let many: Vec<Item> = (1..=9).map(|i| row(i, &format!("{i}.pdf"), "Done", 1000)).collect();
        assert_eq!(now(many.iter(), "pdf", |_| false), [1, 2, 3]);
        assert_eq!(now(many.iter(), "", |id| id == 7), [7]);
        let mut t = many[0].clone();
        t.torrent = Some(crate::model::TorrentRow { folder: Some("/dl/1.pdf".into()), files: 4, ..Default::default() });
        t.path = "/dl/1.pdf/a.pdf".into();
        assert!(now([t].iter(), "pdf", |_| true).is_empty(), "a folder");
        assert!(now([row(1, "a.pdf", "Failed", 1000)].iter(), "pdf", |_| true).is_empty());
    }
}
