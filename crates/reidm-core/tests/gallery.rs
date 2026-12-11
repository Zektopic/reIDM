//! Image galleries end to end, against a stand-in for gallery-dl (a shell script that prints a
//! listing) and a local web server with the images. Unix only, since the stand-in is a script.
#![cfg(unix)]

use reidm_core::gallery::GalleryAdd;
use reidm_core::{AddOptions, Manager, Status};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const STAND_IN: &str = r#"#!/bin/sh
dir=$(dirname "$0")
printf '%s\n' "$@" > "$dir/gdl-args.txt"
if [ "$(cat "$dir/mode")" = fail ]; then
  echo "[gallery-dl][error] No suitable extractor found for 'https://example.com/nothing'" >&2
  exit 64
fi
cat "$dir/listing.json"
"#;

type Files = Arc<Mutex<HashMap<String, (Vec<u8>, Option<String>)>>>;

/// A web server answering each path from `files`, noting the Referer each got.
fn serve() -> (String, Files) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let files: Files = Arc::default();
    let f = files.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let f = f.clone();
            std::thread::spawn(move || {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let mut referer = None;
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = h.split_once(':') {
                            if k.eq_ignore_ascii_case("referer") {
                                referer = Some(v.trim().to_string());
                            }
                        }
                    }
                    let body = {
                        let mut m = f.lock().unwrap();
                        m.get_mut(&path).map(|(b, seen)| {
                            *seen = referer.clone();
                            b.clone()
                        })
                    };
                    let ok = match &body {
                        Some(b) => s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", b.len()).as_bytes()).and_then(|_| s.write_all(b)),
                        None => s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"),
                    };
                    if ok.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, files)
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn exe(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gallery_is_listed_and_each_image_downloaded_into_its_folder() {
    let dir = Dir(std::env::temp_dir().join(format!("reidm-gallery-{}", std::process::id())));
    let (base, files) = serve();
    let (a, b): (Vec<u8>, Vec<u8>) = ((0..70_000u32).map(|i| (i % 251) as u8).collect(), vec![9u8; 50_000]);
    files.lock().unwrap().insert("/img/one.jpg".into(), (a.clone(), None));
    files.lock().unwrap().insert("/img/two.png".into(), (b.clone(), None));
    let tools = dir.0.join("data").join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    exe(&tools.join("gallery-dl"), STAND_IN);
    std::fs::write(tools.join("gallery-dl.version"), "test").unwrap();
    std::fs::write(tools.join("mode"), "ok").unwrap();
    let listing = serde_json::json!([
        [2, { "category": "examplesite", "title": "Trip: Day 1" }],
        [3, format!("{base}/img/one.jpg"), { "filename": "one", "extension": "jpg" }],
        [3, format!("{base}/img/two.png"), { "filename": "two", "extension": "png", "_http_headers": { "Referer": "https://site.example/r" } }],
    ]);
    std::fs::write(tools.join("listing.json"), listing.to_string()).unwrap();
    let m = Manager::open(&dir.0.join("data"), dir.0.join("dl"), 2).unwrap();
    let page = "https://site.example/gallery/1";

    let g = m.gallery(page, Some("session=abc")).await.unwrap();
    assert_eq!((g.title.as_str(), g.folder.as_str(), g.files.len()), ("Trip: Day 1", "examplesite/Trip_ Day 1", 2));
    let args = std::fs::read_to_string(tools.join("gdl-args.txt")).unwrap();
    assert!(args.contains("--resolve-json") && args.ends_with(&format!("--\n{page}\n")), "{args}");
    assert!(args.contains("--cookies"), "the browser's cookies go in a file: {args}");
    let leftover: Vec<_> = std::fs::read_dir(dir.0.join("data")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("gallery-dl-")).collect();
    assert!(leftover.is_empty(), "the cookies file is gone once gallery-dl is done");

    // Only the second file, into Download Later.
    let (_, out) = m.add_gallery(page, GalleryAdd { indices: Some(vec![1]), opts: AddOptions { later: true, ..Default::default() }, ..Default::default() }).await.unwrap();
    assert_eq!(out.len(), 1);
    let id = out[0].1.as_ref().unwrap().id;
    assert_eq!(m.get(id).unwrap().status, Status::Paused);
    m.remove(id, false);

    // All of it, now.
    let (_, out) = m.add_gallery(page, GalleryAdd::default()).await.unwrap();
    let ids: Vec<u64> = out.iter().map(|(_, r)| r.as_ref().unwrap().id).collect();
    for _ in 0..400 {
        if ids.iter().all(|id| m.get(*id).unwrap().status == Status::Done) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let folder = dir.0.join("dl").join("Images").join("examplesite").join("Trip_ Day 1");
    assert_eq!(std::fs::read(folder.join("one.jpg")).unwrap(), a);
    assert_eq!(std::fs::read(folder.join("two.png")).unwrap(), b);
    let (r1, r2) = {
        let seen = files.lock().unwrap();
        (seen["/img/one.jpg"].1.clone(), seen["/img/two.png"].1.clone())
    };
    assert_eq!(r1.as_deref(), Some(page), "the gallery's page as Referer");
    assert_eq!(r2.as_deref(), Some("https://site.example/r"), "the site's own Referer");

    // gallery-dl that can't read the page says why.
    std::fs::write(tools.join("mode"), "fail").unwrap();
    let e = m.gallery("https://example.com/nothing", None).await.unwrap_err().to_string();
    assert!(e.contains("No suitable extractor"), "{e}");
    assert!(m.gallery("ftp://example.com/x", None).await.is_err());
}
