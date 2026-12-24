//! The user's program for each finished download: what it is given, what its answer does, and that it
//! is told nothing a file's name could turn into more. The programs are scripts, so Unix only.
#![cfg(unix)]

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, reply};
use reidm_core::{Item, Manager, Request, SettingsPatch, Status};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-after-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = Manager::open(&d.join("state"), d.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { sort_by_category: Some(false), ..Default::default() }).unwrap();
    (m, Dir(d))
}

fn program(d: &Path, text: &str) -> PathBuf {
    let p = d.join("program.sh");
    std::fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

async fn until(m: &Manager, id: u64, what: impl Fn(&Item) -> bool) -> Item {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let it = m.get(id).unwrap();
        if what(&it) {
            return it;
        }
        assert!(Instant::now() < end, "still {:?} {:?}", it.status, it.program_said);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_finished_file_is_handed_over_whole_and_as_one_argument() {
    let srv = http(|_, _, s| reply(s, "200 OK", "Content-Disposition: attachment; filename=\"-x $(touch pwned) ; a'b.txt\"\r\n", b"hello"));
    let (m, d) = manager("args");
    let log = d.0.join("log");
    let p = program(&d.0, &format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{0}.tmp'; cat \"$3\" >> '{0}.tmp'; pwd >> '{0}.pwd'; mv '{0}.tmp' '{0}'", log.display()));
    assert!(m.settings().run_after.is_none(), "off to begin with");
    m.update_settings(SettingsPatch { run_after: Some(p.clone()), run_after_args: Some(vec!["--in".into(), "a b".into()]), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/x"), ..Default::default() }).unwrap();
    let it = until(&m, id, |i| i.status == Status::Done && log.exists()).await;
    let said = std::fs::read_to_string(&log).unwrap();
    assert_eq!(said, format!("--in\na b\n{}\nhello", it.path.display()));
    assert_eq!(it.path.file_name().unwrap().to_str(), Some("-x $(touch pwned) ; a'b.txt"));
    assert!(!d.0.join("pwned").exists() && !d.0.join("dl/pwned").exists());
    assert_eq!(it.program_said, None);
    // Changed or gone since it was chosen: said, and the download is done all the same.
    std::fs::remove_file(&p).unwrap();
    let id = m.add(Request { url: srv.url("/y"), ..Default::default() }).unwrap();
    let it = until(&m, id, |i| i.program_said.is_some()).await;
    assert!(it.status == Status::Done && it.program_said.unwrap().contains("there is no program"));
    m.update_settings(SettingsPatch { run_after: Some("".into()), ..Default::default() }).unwrap();
    assert!(m.settings().run_after.is_none());
}

/// Among the downloads, what a web site puts there would be run with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_among_the_downloads_is_not_run() {
    let srv = http(|_, _, s| reply(s, "200 OK", "", b"hello"));
    let (m, d) = manager("among");
    let dl = d.0.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    let ran = d.0.join("ran");
    let p = program(&dl, &format!("touch '{}'", ran.display()));
    m.update_settings(SettingsPatch { run_after: Some(p.clone()), ..Default::default() }).unwrap();
    let id = m.add(Request { url: srv.url("/x"), dir: Some(d.0.join("other")), ..Default::default() }).unwrap();
    let it = until(&m, id, |i| i.program_said.is_some()).await;
    assert!(it.program_said.unwrap().contains("folder of its own") && !ran.exists());
    // Nor does a download take its place, whatever it is called there.
    std::fs::create_dir_all(d.0.join("tools")).unwrap();
    let p = program(&d.0.join("tools"), "exit 0");
    std::os::unix::fs::symlink(d.0.join("tools"), d.0.join("same")).unwrap();
    m.update_settings(SettingsPatch { run_after: Some(p.clone()), ..Default::default() }).unwrap();
    let was = std::fs::read(&p).unwrap();
    let opts = reidm_core::AddOptions { if_exists: Some(reidm_core::IfExists::Replace), ..Default::default() };
    let id = m.add_with(Request { url: srv.url("/program.sh"), dir: Some(d.0.join("same")), ..Default::default() }, opts).unwrap().id;
    let it = until(&m, id, |i| i.status == Status::Done && i.there.is_none()).await;
    assert_eq!((std::fs::read(&p).unwrap(), it.path.file_name().unwrap().to_str()), (was, Some("program (1).sh")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scanner_that_says_no_is_heard_and_the_archive_stays_shut() {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    z.start_file("in.txt", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut z, b"x").unwrap();
    let data = z.finish().unwrap().into_inner();
    let srv = http(move |_, _, s| reply(s, "200 OK", "", &data));
    let (m, d) = manager("no");
    let p = program(&d.0, "case \"$1\" in *bad*) echo FOUND; exit 1;; esac");
    m.update_settings(SettingsPatch { run_after: Some(p), extract_archives: Some(true), ..Default::default() }).unwrap();
    let bad = m.add(Request { url: srv.url("/bad.zip"), ..Default::default() }).unwrap();
    let it = until(&m, bad, |i| i.program_said.is_some()).await;
    assert!(it.status == Status::Done && it.program_said.as_ref().unwrap().contains("exit code 1"), "{it:?}");
    let good = m.add(Request { url: srv.url("/good.zip"), ..Default::default() }).unwrap();
    until(&m, good, |i| matches!(i.extracted, Some(reidm_core::extract::Extraction::Done { .. }))).await;
    assert_eq!(m.get(bad).unwrap().extracted, None);
    assert!(!d.0.join("dl/bad").exists() && d.0.join("dl/good/in.txt").exists());
}
