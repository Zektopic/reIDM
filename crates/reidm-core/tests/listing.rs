//! A whole folder, from an "Index of" page and from an FTP server: which files are found, that
//! nothing outside the folder is ever asked for, and where the files end up on disk.

#[path = "common/ftp_server.rs"]
mod ftp_server;
#[path = "common/http_server.rs"]
mod http_server;

use http_server::http;
use reidm_core::{AddOptions, Manager, Status};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn manager(name: &str) -> (Manager, PathBuf) {
    let d = std::env::temp_dir().join(format!("reidm-listing-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    (Manager::open(&d.join("state"), d.join("dl"), 4).unwrap(), d)
}

fn say(s: &mut std::net::TcpStream, head: &str, body: &str) {
    let _ = s.write_all(format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
}

fn list(links: &[&str]) -> String {
    format!("<title>Index of</title><a href=\"../\">../</a>\n{}", links.iter().map(|l| format!("<a href=\"{l}\">{l}</a>   01-Jan-2024 10:00   7\n")).collect::<String>())
}

/// A site with a folder, and things around it that must not be asked for.
fn site() -> http_server::Http {
    http(|a, _, s| {
        let page = |s: &mut std::net::TcpStream, links: &[&str]| say(s, "200 OK\r\nContent-Type: text/html", &list(links));
        match a.path.as_str() {
            "/pub/x" => say(s, "301 Moved\r\nLocation: /pub/x/", ""),
            "/pub/x/" => page(s, &["a.txt", "one/", "loop/", "away/", "own/", "gone/", "/secret/", "http://other.example/z.zip"]),
            "/pub/x/one/" => page(s, &["a.txt", "%C3%A9t%C3%A9.txt", "two%20deep/"]),
            "/pub/x/one/two%20deep/" => page(s, &["b.txt"]),
            // A folder that holds itself, as a link on the server does.
            p if p.starts_with("/pub/x/loop/") && p.ends_with('/') => page(s, &["loop/"]),
            "/pub/x/away/" => say(s, "302 Found\r\nLocation: /secret/", ""),
            "/secret/" => page(s, &["passwords.txt"]),
            "/pub/x/own/" => say(s, "200 OK\r\nContent-Type: text/html", "<title>Welcome</title><a href=\"shop.zip\">Shop</a>"),
            p if p.ends_with(".txt") => {
                let _ = s.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-6/7\r\nContent-Length: 7\r\nConnection: close\r\n\r\nthe end");
            }
            _ => say(s, "404 Not Found", ""),
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_page_is_followed_down_and_never_out() {
    let (m, d) = manager("web");
    let h = site();
    let f = m.list_folder(&h.url("/pub/x"), Some(4)).await.unwrap();
    let mut got: Vec<(String, String)> = f.files.iter().map(|f| (f.folder.clone(), f.filename.clone())).collect();
    got.sort();
    let want = [("x", "a.txt"), ("x/one", "a.txt"), ("x/one", "été.txt"), ("x/one/two deep", "b.txt")].map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(got, want);
    assert_eq!((f.name.as_str(), f.files[0].size), ("x", Some(7)));
    assert_eq!(f.skipped, 3, "one leads out, one has a page of its own, one is not there");
    assert!(f.stopped.unwrap().contains("deeper than 4"));
    let asked = h.asked.lock().unwrap().iter().map(|a| a.path.clone()).collect::<Vec<_>>();
    assert_eq!(asked.iter().filter(|p| p.starts_with("/pub/x/loop/")).count(), 4, "{asked:?}");
    assert!(!asked.iter().any(|p| p.contains("passwords") || p.contains("shop")), "{asked:?}");

    let own = m.list_folder(&h.url("/pub/x/"), Some(0)).await.unwrap();
    assert_eq!((own.files.len(), own.folders), (1, 1));
    let e = m.list_folder(&h.url("/pub/x/own/"), None).await.unwrap_err().to_string();
    assert!(e.contains("not a server's list"), "{e}");
    let e = m.list_folder(&h.url("/pub/x/away/"), None).await.unwrap_err().to_string();
    assert!(e.contains("outside the folder"), "{e}");

    // Saved, they are in the same folders, with the names they have there.
    let files = f.files.into_iter().map(|f| (f.url, f.folder, None)).collect();
    let added = m.add_folder(files, None, AddOptions::default()).unwrap();
    assert!(added.iter().all(|(_, r)| r.is_ok()));
    let end = Instant::now() + Duration::from_secs(20);
    while m.list().iter().any(|i| i.status != Status::Done) {
        assert!(Instant::now() < end, "{:?}", m.list().iter().map(|i| i.status.clone()).collect::<Vec<_>>());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for p in ["x/a.txt", "x/one/a.txt", "x/one/été.txt", "x/one/two deep/b.txt"] {
        assert_eq!(std::fs::read(d.join("dl").join(p)).unwrap(), b"the end", "{p}");
    }
    assert!(m.add_folder(vec![(h.url("/pub/x/a.txt"), "../../up".into(), None)], None, AddOptions::default()).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ftp_folder_is_read_either_way_a_server_lists_it() {
    let s = Arc::new(ftp_server::Server::default());
    s.files.lock().unwrap().insert("/pub/sub dir/b.bin".into(), (b"over ftp".to_vec(), "20261201120000".into()));
    s.mlsd.lock().unwrap().insert("/pub/".into(), "type=cdir; .\r\ntype=pdir; ..\r\ntype=file;size=12; a.bin\r\nType=dir;modify=20261201120000; sub dir\r\ntype=OS.unix=slink:/;size=1; link\r\ntype=dir; ../up\r\ntype=file;size=1; a/b\r\n".into());
    s.list.lock().unwrap().insert("/pub/sub dir/".into(), "total 3\r\n-rw-r--r--  1 u g  8 Nov  5 13:46 b.bin\r\nlrwxrwxrwx  1 u g  8 Nov  5 13:46 l -> /etc\r\ndrwxr-xr-x  1 u g  8 Nov  5  2024 locked\r\n".into());
    let port = ftp_server::serve(s.clone());
    let (m, d) = manager("ftp");
    let f = m.list_folder(&format!("ftp://me:secret@127.0.0.1:{port}/pub"), None).await.unwrap();
    let got: Vec<_> = f.files.iter().map(|f| (f.folder.as_str(), f.filename.as_str(), f.size)).collect();
    assert_eq!(got, [("pub", "a.bin", Some(12)), ("pub/sub dir", "b.bin", Some(8))]);
    assert_eq!((f.folders, f.skipped), (2, 1), "the locked one is left out, and the session goes on");
    assert_eq!(s.log.lock().unwrap().iter().filter(|c| c.starts_with("USER")).count(), 1, "one session for all of it");

    let b = &f.files[1];
    let out = m.add_folder(vec![(b.url.clone(), b.folder.clone(), None)], Some(d.join("here")), AddOptions::default()).unwrap();
    let id = out[0].1.as_ref().unwrap().id;
    let end = Instant::now() + Duration::from_secs(20);
    while m.get(id).unwrap().status != Status::Done {
        assert!(Instant::now() < end, "{:?}", m.get(id).unwrap().status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(std::fs::read(d.join("here/pub/sub dir/b.bin")).unwrap(), b"over ftp");
    let _ = std::fs::remove_dir_all(&d);
}
