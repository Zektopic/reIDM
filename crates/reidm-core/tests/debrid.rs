//! Debrid accounts against local stand-ins for the services' APIs: each service's way of turning
//! a file host's link into a direct one, its account answer, its errors — and a download through
//! an account end to end.

use reidm_core::debrid::{account_info, unrestrict, Account, Service};
use reidm_core::{Manager, Request, SettingsPatch, Status};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// What a request looked like.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    auth: Option<String>,
    body: String,
}

type Route = Box<dyn Fn(&Seen) -> Option<(u16, Vec<u8>)> + Send + Sync>;

/// A web server answering from `route`; every request noted in the returned log.
fn serve(route: Route) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let (route, lg) = (Arc::new(route), log.clone());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (route, lg) = (route.clone(), lg.clone());
            std::thread::spawn(move || {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut it = line.split_whitespace();
                    let (method, path) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("/").to_string());
                    let (mut len, mut auth) = (0usize, None);
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = h.split_once(':') {
                            match k.trim().to_ascii_lowercase().as_str() {
                                "content-length" => len = v.trim().parse().unwrap_or(0),
                                "authorization" => auth = Some(v.trim().to_string()),
                                _ => {}
                            }
                        }
                    }
                    let mut body = vec![0u8; len];
                    if r.read_exact(&mut body).is_err() {
                        return;
                    }
                    let seen = Seen { method, path, auth, body: String::from_utf8_lossy(&body).into_owned() };
                    lg.lock().unwrap().push(seen.clone());
                    let (code, out) = route(&seen).unwrap_or((404, b"{}".to_vec()));
                    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\n\r\n", out.len());
                    if s.write_all(head.as_bytes()).and_then(|_| s.write_all(&out)).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, log)
}

fn json(v: serde_json::Value) -> Option<(u16, Vec<u8>)> {
    Some((200, v.to_string().into_bytes()))
}

fn account(service: Service, base: &str) -> Account {
    Account { service, token: "tok123".into(), enabled: true, endpoint: Some(base.into()) }
}

#[tokio::test]
async fn each_service_turns_a_host_link_into_a_direct_one() {
    let http = reqwest::Client::new();
    let (base, log) = serve(Box::new(|r: &Seen| match (r.method.as_str(), r.path.split('?').next().unwrap()) {
        // Real-Debrid
        ("POST", "/unrestrict/link") => json(serde_json::json!({ "download": "https://dl.example/rd/file.zip", "filename": "File.zip", "filesize": 1234 })),
        ("GET", "/user") => json(serde_json::json!({ "username": "me", "type": "premium", "expiration": "2027-01-01T00:00:00.000Z" })),
        // AllDebrid, with a delayed link
        ("GET", "/link/unlock") => json(serde_json::json!({ "status": "success", "data": { "filename": "Big.iso", "filesize": 99, "link": "", "delayed": 77 } })),
        ("GET", "/link/delayed") => json(serde_json::json!({ "status": "success", "data": { "status": 2, "link": "https://dl.example/ad/big.iso" } })),
        // Premiumize: a folder of files, the largest taken
        ("POST", "/transfer/directdl") => json(serde_json::json!({ "status": "success", "content": [
            { "path": "Folder/readme.txt", "size": 10, "link": "https://dl.example/pm/readme.txt" },
            { "path": "Folder/Movie.mkv", "size": 5000, "link": "https://dl.example/pm/movie.mkv" }
        ] })),
        // TorBox
        ("POST", "/webdl/createwebdownload") => json(serde_json::json!({ "success": true, "data": { "webdownload_id": 42 } })),
        ("GET", "/webdl/requestdl") => json(serde_json::json!({ "success": true, "data": "https://dl.example/tb/file.bin" })),
        _ => None,
    }));
    let host_link = "https://1fichier.com/?abc123";

    let d = unrestrict(&http, &account(Service::RealDebrid, &base), host_link).await.unwrap();
    assert_eq!((d.link.as_str(), d.filename.as_deref(), d.size), ("https://dl.example/rd/file.zip", Some("File.zip"), Some(1234)));
    {
        let l = log.lock().unwrap();
        let rd = l.iter().find(|s| s.path == "/unrestrict/link").unwrap();
        assert_eq!(rd.auth.as_deref(), Some("Bearer tok123"));
        assert!(rd.body.contains("link=https%3A%2F%2F1fichier.com%2F%3Fabc123"), "{}", rd.body);
    }
    let i = account_info(&http, &account(Service::RealDebrid, &base)).await.unwrap();
    assert_eq!((i.user.as_deref(), i.premium), (Some("me"), true));

    let d = unrestrict(&http, &account(Service::AllDebrid, &base), host_link).await.unwrap();
    assert_eq!((d.link.as_str(), d.filename.as_deref()), ("https://dl.example/ad/big.iso", Some("Big.iso")), "the delayed link, once ready");
    assert!(log.lock().unwrap().iter().any(|s| s.path.starts_with("/link/delayed?agent=reIDM&id=77")));

    let d = unrestrict(&http, &account(Service::Premiumize, &base), host_link).await.unwrap();
    assert_eq!((d.link.as_str(), d.filename.as_deref(), d.size), ("https://dl.example/pm/movie.mkv", Some("Movie.mkv"), Some(5000)));

    let d = unrestrict(&http, &account(Service::TorBox, &base), host_link).await.unwrap();
    assert_eq!(d.link, "https://dl.example/tb/file.bin");
    assert!(log.lock().unwrap().iter().any(|s| s.path.starts_with("/webdl/requestdl?token=tok123&web_id=42")));
}

#[tokio::test]
async fn a_service_s_refusal_says_why() {
    let http = reqwest::Client::new();
    let (base, _) = serve(Box::new(|r: &Seen| match r.path.split('?').next().unwrap() {
        "/unrestrict/link" => Some((503, serde_json::json!({ "error": "hoster_unavailable", "error_code": 19 }).to_string().into_bytes())),
        "/user" => Some((401, serde_json::json!({ "error": "bad_token", "error_code": 8 }).to_string().into_bytes())),
        "/link/unlock" => json(serde_json::json!({ "status": "error", "error": { "code": "LINK_HOST_NOT_SUPPORTED", "message": "This host is not supported" } })),
        "/transfer/directdl" => json(serde_json::json!({ "status": "success", "content": [{ "path": "x", "size": 1, "link": "javascript:alert(1)" }] })),
        _ => None,
    }));
    let e = unrestrict(&http, &account(Service::RealDebrid, &base), "https://x.example/f").await.unwrap_err().to_string();
    assert!(e.contains("Real-Debrid") && e.contains("hoster_unavailable"), "{e}");
    let e = account_info(&http, &account(Service::RealDebrid, &base)).await.unwrap_err().to_string();
    assert!(e.contains("refused the token") && e.contains("real-debrid.com/apitoken"), "{e}");
    let e = unrestrict(&http, &account(Service::AllDebrid, &base), "https://x.example/f").await.unwrap_err().to_string();
    assert!(e.contains("This host is not supported"), "{e}");
    let e = unrestrict(&http, &account(Service::Premiumize, &base), "https://x.example/f").await.unwrap_err().to_string();
    assert!(e.contains("isn't http(s)"), "{e}");
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_host_link_downloads_through_the_account() {
    let dir = Dir(std::env::temp_dir().join(format!("reidm-debrid-{}", std::process::id())));
    let data: Vec<u8> = (0..400_000u32).map(|i| (i % 253) as u8).collect();
    let file = Arc::new(data.clone());
    let base_cell: Arc<Mutex<String>> = Arc::default();
    let bc = base_cell.clone();
    let token_ok: Arc<Mutex<bool>> = Arc::new(Mutex::new(true));
    let tk = token_ok.clone();
    let (base, log) = serve(Box::new(move |r: &Seen| {
        let path = r.path.split('?').next().unwrap();
        match path {
            "/hosts/domains" => json(serde_json::json!(["filehost.example", "other.example"])),
            "/unrestrict/link" if !*tk.lock().unwrap() => Some((401, b"{\"error\":\"bad_token\",\"error_code\":8}".to_vec())),
            "/unrestrict/link" => json(serde_json::json!({ "download": format!("{}/cdn/abc.bin", bc.lock().unwrap()), "filename": "Holiday Movie.mkv", "filesize": 400000 })),
            "/cdn/abc.bin" if r.method == "GET" => Some((200, (*file).clone())),
            _ => None,
        }
    }));
    *base_cell.lock().unwrap() = base.clone();
    let m = Manager::open(&dir.0.join("data"), dir.0.join("dl"), 2).unwrap();
    m.update_settings(SettingsPatch { debrid: Some(vec![account(Service::RealDebrid, &base)]), ..Default::default() }).unwrap();

    let id = m.add(Request { url: "https://www.filehost.example/abc123".into(), cookie: Some("host=secret".into()), ..Default::default() }).unwrap();
    for _ in 0..400 {
        if matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let it = m.get(id).unwrap();
    assert_eq!(it.status, Status::Done, "{:?} {:?}", it.status, log.lock().unwrap().iter().map(|s| format!("{} {}", s.method, s.path)).collect::<Vec<_>>());
    assert_eq!(it.request.url, "https://www.filehost.example/abc123", "the list keeps the host's link");
    assert_eq!(it.path.file_name().unwrap(), "Holiday Movie.mkv", "named as the service says");
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    assert!(log.lock().unwrap().iter().any(|s| s.path.starts_with("/cdn/abc.bin")), "fetched from the service, not the host");

    // A refused token fails the download, saying so.
    *token_ok.lock().unwrap() = false;
    let id = m.add(Request { url: "https://filehost.example/def456".into(), ..Default::default() }).unwrap();
    for _ in 0..400 {
        if matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    match m.get(id).unwrap().status {
        Status::Failed(why) => assert!(why.contains("refused the token"), "{why}"),
        s => panic!("{s:?}"),
    }

    // Accounts that could never work are refused.
    let bad = Account { token: "has space".into(), ..account(Service::AllDebrid, &base) };
    assert!(m.update_settings(SettingsPatch { debrid: Some(vec![bad]), ..Default::default() }).is_err());
    let two = vec![account(Service::TorBox, &base), account(Service::TorBox, &base)];
    assert!(m.update_settings(SettingsPatch { debrid: Some(two), ..Default::default() }).is_err());
}

/// As its API's documentation shows the answers.
#[tokio::test(flavor = "multi_thread")]
async fn debrid_link_makes_links_waits_for_slow_ones_and_explains_its_codes() {
    let polls = Arc::new(Mutex::new(0));
    let seen = polls.clone();
    let (base, log) = serve(Box::new(move |s| {
        let refused = |e: &str| Some((400, serde_json::json!({ "success": false, "error": e }).to_string().into_bytes()));
        let file = |working: bool| serde_json::json!({ "id": "ab03", "name": "film.mkv", "downloadUrl": "https://dl6.debrid.link/dl/film.mkv", "expired": false, "chunk": 8, "size": 125_002, "isProcessing": working });
        match (s.method.as_str(), s.path.as_str()) {
            ("GET", "/downloader/hosts?keys=domains") => json(serde_json::json!({ "success": true, "value": [{ "domains": ["uploaded.net", "ul.to"] }] })),
            ("GET", "/account/infos") => json(serde_json::json!({ "success": true, "value": { "username": "Amy", "accountType": 1, "premiumLeft": 3_628_800 } })),
            ("POST", "/downloader/add") if s.body.contains("slow") => json(serde_json::json!({ "success": true, "value": file(true) })),
            ("POST", "/downloader/add") if s.body.contains("folder") => json(serde_json::json!({ "success": true, "value": [{ "name": "a.nfo", "size": 9, "downloadUrl": "https://dl6.debrid.link/a" }, file(false)] })),
            ("POST", "/downloader/add") if s.body.contains("gone") => refused("fileNotFound"),
            ("POST", "/downloader/add") if s.body.contains("odd") => refused("somethingNew"),
            ("POST", "/downloader/add") if s.body.contains("token") => refused("badToken"),
            ("POST", "/downloader/add") => json(serde_json::json!({ "success": true, "value": file(false) })),
            ("GET", "/downloader/list?ids=ab03") => {
                *seen.lock().unwrap() += 1;
                json(serde_json::json!({ "success": true, "value": [file(false)], "pagination": { "page": 0, "pages": 1 } }))
            }
            _ => None,
        }
    }));
    let http = reqwest::Client::new();
    let a = account(Service::DebridLink, &base);
    let d = unrestrict(&http, &a, "https://ul.to/abc").await.unwrap();
    assert_eq!((d.link.as_str(), d.filename.as_deref()), ("https://dl6.debrid.link/dl/film.mkv", Some("film.mkv")));
    {
        let log = log.lock().unwrap();
        assert_eq!((log[0].auth.as_deref(), log[0].body.as_str()), (Some("Bearer tok123"), "url=https%3A%2F%2Ful.to%2Fabc"));
    }
    assert_eq!(unrestrict(&http, &a, "https://ul.to/folder").await.unwrap().filename.as_deref(), Some("film.mkv"), "a folder's largest");
    unrestrict(&http, &a, "https://ul.to/slow").await.unwrap();
    assert_eq!(*polls.lock().unwrap(), 1);
    for (link, says) in [("gone", "no longer at its host"), ("odd", "somethingNew"), ("token", "paste a new one from https://debrid-link.com/webapp/apikey")] {
        let e = format!("{:#}", unrestrict(&http, &a, link).await.unwrap_err());
        assert!(e.contains(says), "{e}");
    }
    let i = account_info(&http, &a).await.unwrap();
    assert!(i.premium && i.user.as_deref() == Some("Amy") && i.expires.unwrap().starts_with("20"));
    assert_eq!(Service::from_name("DebridLink"), Some(Service::DebridLink));
}
