//! The whole list exported and imported back, and removed files sent to the Trash. One test in
//! its own binary: it points the Trash at its own folder through the environment.

use reidm_core::listfile::{Entry, ListFile, FORMAT};
use reidm_core::{Manager, Status};

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_list_comes_back_as_it_was_and_removed_files_go_to_the_trash() {
    let dir = std::env::temp_dir().join(format!("reidm-listfile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dl = dir.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    std::fs::write(dl.join("done.iso"), b"finished bytes").unwrap();
    // SAFETY (for the setter's newer `unsafe`): the only test in this binary, before any thread
    // of reIDM's reads the environment.
    std::env::set_var("XDG_DATA_HOME", dir.join("home-data"));

    // A list as another computer would write it.
    let list = ListFile {
        format: FORMAT.into(),
        version: 1,
        exported: 1_790_000_000,
        passwords_left_out: 0,
        downloads: vec![
            Entry { url: "https://example.com/done.iso".into(), path: dl.join("done.iso"), done: true, size: Some(14), added: 1_700_000_000, finished_at: Some(1_700_000_100), ..Default::default() },
            Entry { url: "https://example.com/later.zip?b=2&a=1".into(), path: dl.join("later.zip"), speed_limit: Some(100_000), max_connections: Some(3), scheduled: true, ..Default::default() },
            Entry { url: "https://example.com/gone.bin".into(), path: dl.join("gone.bin"), done: true, ..Default::default() },
            Entry { url: "https://example.com/win.zip".into(), path: "C:\\Users\\me\\Downloads\\win.zip".into(), ..Default::default() },
        ],
    };
    let a = Manager::open(&dir.join("a"), dl.clone(), 4).unwrap();
    let r = a.import_list(&list).unwrap();
    assert_eq!((r.finished, r.paused, r.already, r.failed.len()), (1, 3, 0, 0), "{r:?}");
    let by = |m: &Manager, end: &str| m.list().into_iter().find(|i| i.request.url.contains(end)).unwrap();
    let done = by(&a, "done.iso");
    assert_eq!((done.status.clone(), done.path.clone(), done.size, done.finished_at, done.added), (Status::Done, dl.join("done.iso"), Some(14), Some(1_700_000_100), 1_700_000_000), "listed as finished, where it is, not downloaded again");
    let later = by(&a, "later.zip");
    assert_eq!((later.status.clone(), later.scheduled, later.speed_limit, later.max_connections), (Status::Paused, true, Some(100_000), Some(3)));
    assert_eq!(by(&a, "gone.bin").status, Status::Paused, "finished elsewhere, but its file isn't here: paused, to download");
    let win = by(&a, "win.zip");
    assert_eq!(win.path.file_name().unwrap(), "win.zip", "a path from Windows gives its name, and the folder here");
    assert!(win.path.starts_with(&dl));

    // Imported again, or with its query in another order: already in the list.
    let r = a.import_list(&list).unwrap();
    assert_eq!(r.already, 4);

    // Exported and taken to "another computer": the same list.
    let back = a.export_list(false);
    assert_eq!(back.format, FORMAT);
    assert_eq!(back.downloads.len(), 4);
    assert!(back.downloads.iter().all(|e| !serde_json::to_string(e).unwrap().contains("cookie")));
    let b = Manager::open(&dir.join("b"), dl.clone(), 4).unwrap();
    let r = b.import_list(&serde_json::from_str(&serde_json::to_string(&back).unwrap()).unwrap()).unwrap();
    assert_eq!((r.finished, r.paused), (1, 3));
    // A list says what it likes: a number of connections nobody could mean, and a folder of the
    // user's as a download's "finished file".
    std::fs::create_dir_all(dir.join("Documents")).unwrap();
    std::fs::write(dir.join("Documents").join("thesis.odt"), b"mine").unwrap();
    let odd = ListFile {
        format: FORMAT.into(),
        version: 1,
        exported: 0,
        passwords_left_out: 0,
        downloads: vec![
            Entry { url: "https://example.com/many.zip".into(), path: dl.join("many.zip"), max_connections: Some(1_000_000_000), ..Default::default() },
            Entry { url: "https://example.com/folder.zip".into(), path: dir.join("Documents"), done: true, ..Default::default() },
        ],
    };
    b.import_list(&odd).unwrap();
    assert_eq!(by(&b, "many.zip").max_connections, Some(32));
    let folder = by(&b, "folder.zip");
    assert_eq!(folder.status, Status::Paused, "a folder is no finished file");
    assert_ne!(folder.path, dir.join("Documents"));
    b.remove_with(folder.id, reidm_core::Delete::ForGood);
    assert_eq!(std::fs::read(dir.join("Documents").join("thesis.odt")).unwrap(), b"mine");

    let mut wrong = back.clone();
    wrong.format = "something-else".into();
    assert!(b.import_list(&wrong).is_err());

    // Removed with its file: to the Trash, from where it can be got back.
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        a.remove_with(done.id, reidm_core::Delete::Trash);
        assert!(!dl.join("done.iso").exists());
        assert_eq!(std::fs::read(dir.join("home-data/Trash/files/done.iso")).unwrap(), b"finished bytes");
        assert!(std::fs::read_to_string(dir.join("home-data/Trash/info/done.iso.trashinfo")).unwrap().contains("/dl/done.iso"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exported_list_leaves_out_the_passwords_in_addresses_unless_asked() {
    let dir = std::env::temp_dir().join(format!("reidm-listpw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let m = Manager::open(&dir.join("a"), dir.join("dl"), 4).unwrap();
    let later = reidm_core::AddOptions { later: true, ..Default::default() };
    for url in ["ftp://me:s%40cret@ftp.example.org/f.iso", "https://example.com/plain.zip?a=1", "ftp://anna@ftp.example.org/g.iso"] {
        m.add_with(reidm_core::Request { url: url.into(), ..Default::default() }, later).unwrap();
    }
    let list = m.export_list(false);
    let text = serde_json::to_string(&list).unwrap();
    assert!(!text.contains("cret") && text.contains("ftp://me@ftp.example.org/f.iso"), "{text}");
    assert_eq!(list.passwords_left_out, 1);
    assert_eq!(list.downloads[1].url, "https://example.com/plain.zip?a=1", "the others as they are");
    let whole = m.export_list(true);
    assert_eq!((whole.downloads[0].url.as_str(), whole.passwords_left_out), ("ftp://me:s%40cret@ftp.example.org/f.iso", 0));
    // The one without its password is still the same download.
    assert_eq!(m.import_list(&list).unwrap().already, 3);
    let _ = std::fs::remove_dir_all(&dir);
}
