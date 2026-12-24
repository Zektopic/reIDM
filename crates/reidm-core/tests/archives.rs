//! Archives extracted as they finish: the saved passwords, and the archive to the Trash once it is
//! out. One test in its own binary: it points the Trash and the PATH at its own folders.
#![cfg(target_os = "linux")]

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged};
use reidm_core::extract::Extraction;
use reidm_core::{Manager, Request, SettingsPatch, Status};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

fn zipped(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut out));
    for (name, data) in entries {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_goes_to_the_trash_once_all_of_it_came_out_and_not_before() {
    let dir = std::env::temp_dir().join(format!("reidm-archives-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (dl, bin) = (dir.join("dl"), dir.join("bin"));
    std::fs::create_dir_all(&dl).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    // A stand-in 7-Zip whose archives all want the password "open sesame".
    std::fs::write(
        bin.join("7zz"),
        "#!/bin/sh\np=; case \" $* \" in *' -p '*) ;; *) read p ;; esac\n[ \"$p\" = 'open sesame' ] || { echo 'Wrong password?' >&2; exit 2; }\n\
         [ \"$1\" = l ] && exit 0\nfor a in \"$@\"; do case \"$a\" in -o*) o=\"${a#-o}\" ;; esac; done\necho out > \"$o/f\"\n",
    )
    .unwrap();
    std::fs::set_permissions(bin.join("7zz"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY (for the setter's newer `unsafe`): the only test in this binary, before any thread of
    // reIDM's reads the environment.
    std::env::set_var("XDG_DATA_HOME", dir.join("home-data"));
    std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));

    let (good, part) = (zipped(&[("a.txt", b"1")]), zipped(&[("a.txt", b"1"), ("../out.txt", b"2")]));
    let srv = http(move |a, _, s| {
        let data: &[u8] = match a.path.as_str() {
            "/good.zip" => &good,
            "/part.zip" => &part,
            _ => b"7z",
        };
        ranged(a, s, data)
    });
    let m = Manager::open(&dir.join("state"), dl.clone(), 1).unwrap();
    m.update_settings(SettingsPatch { extract_archives: Some(true), extract_then_trash: Some(true), ..Default::default() }).unwrap();
    let extracted = |id: u64| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let it = m.get(id).unwrap();
            match it.extracted {
                Some(e) if e != Extraction::Running => return e,
                _ => assert!(Instant::now() < end, "never extracted: {:?}", it.status),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let get = |name: &str| m.add(Request { url: srv.url(name), dir: Some(dl.clone()), ..Default::default() }).unwrap();
    let trashed = |name: &str| dir.join("home-data/Trash/files").join(name).exists();

    assert_eq!(extracted(get("/good.zip")), Extraction::Done { folder: dl.join("good"), files: 1, trashed: true });
    assert!(!dl.join("good.zip").exists() && trashed("good.zip") && dl.join("good/a.txt").exists());
    // Something in it was left out: the archive is the only place that has it.
    assert_eq!(extracted(get("/part.zip")), Extraction::Done { folder: dl.join("part"), files: 1, trashed: false });
    assert!(dl.join("part.zip").exists());

    // A split archive, the first volume last; it wants a password nobody has given yet.
    let second = get("/set.7z.002");
    while m.get(second).unwrap().status != Status::Done {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let first = get("/set.7z.001");
    let Extraction::Failed { error } = extracted(first) else { panic!("without its password") };
    assert!(error.contains("password") && dl.join("set.7z.001").exists(), "{error}");
    // Given by hand and remembered; extracted by hand, the archive stays.
    m.extract_with(first, Some("open sesame".into()), true).unwrap();
    assert!(matches!(extracted(first), Extraction::Done { trashed: false, .. }));
    assert_eq!(m.settings().archive_passwords, ["open sesame"]);
    assert!(m.extract_with(first, Some("two\nlines".into()), true).is_err());

    // The next one opens by itself, and all its volumes go.
    let second = get("/next.7z.002");
    while m.get(second).unwrap().status != Status::Done {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let gone = extracted(get("/next.7z.001"));
    assert_eq!(gone, Extraction::Done { folder: dl.join("next"), files: 1, trashed: true });
    assert_eq!(m.get(second).unwrap().extracted, Some(gone), "the other volume's row knows where its file went");
    assert!(trashed("next.7z.001") && trashed("next.7z.002") && !dl.join("next.7z.002").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
