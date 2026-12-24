//! A file of the wanted name is there already: numbered, asked about, replaced or skipped, and the
//! old file whole for as long as the new one isn't.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, reply, Http};
use reidm_core::existing::Answer;
use reidm_core::{AddOptions, Checksum, IfExists, Item, Manager, Request, SettingsPatch, Status};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir, PathBuf) {
    let d = std::env::temp_dir().join(format!("reidm-existing-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let dl = d.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    (Manager::open(&d.join("state"), dl.clone(), 4).unwrap(), Dir(d), dl)
}

/// `/a.txt` is "new", `/named` calls itself `a.txt`, `/broken.txt` ends half way.
fn site() -> Http {
    http(|a, _, s| match a.path.as_str() {
        "/named" => reply(s, "200 OK", "Content-Disposition: attachment; filename=\"a.txt\"\r\n", b"new"),
        p if p.starts_with("/broken") => {
            let _ = std::io::Write::write_all(s, b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhalf");
        }
        _ => reply(s, "200 OK", "", b"new"),
    })
}

async fn ended(m: &Manager, id: u64) -> Item {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let it = m.get(id).unwrap();
        // Until it has taken the other one's place too, or is known not to.
        if matches!(it.status, Status::Failed(_)) || it.status == Status::Done && it.there.as_ref().is_none_or(|t| !t.replace) {
            return it;
        }
        assert!(Instant::now() < end, "still {:?} {:?}", it.status, it.there);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn add(m: &Manager, url: String, how: Option<IfExists>) -> anyhow::Result<u64> {
    m.add_with(Request { url, ..Default::default() }, AddOptions { if_exists: how, ..Default::default() }).map(|o| o.id)
}

#[tokio::test(flavor = "multi_thread")]
async fn both_are_kept_unless_somebody_says_otherwise() {
    let (srv, (m, _d, dl)) = (site(), manager("default"));
    std::fs::write(dl.join("a.txt"), b"old").unwrap();
    m.update_settings(SettingsPatch { sort_by_category: Some(false), ..Default::default() }).unwrap();
    let it = ended(&m, add(&m, srv.url("/a.txt"), None).unwrap()).await;
    assert_eq!((it.path, it.there), (dl.join("a (1).txt"), None));
    assert_eq!(std::fs::read(dl.join("a.txt")).unwrap(), b"old");
    assert!(m.update_settings(SettingsPatch { if_exists: Some(IfExists::Skip), ..Default::default() }).is_err(), "never by itself");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_file_goes_when_the_new_one_is_whole_and_not_before() {
    let (srv, (m, _d, dl)) = (site(), manager("replace"));
    m.update_settings(SettingsPatch { sort_by_category: Some(false), if_exists: Some(IfExists::Replace), retries: Some(1), retry_wait_secs: Some(1), retry_failed: Some(false), ..Default::default() }).unwrap();
    let old = |n: &str| std::fs::write(dl.join(n), b"old").unwrap();
    let is = |n: &str| std::fs::read_to_string(dl.join(n)).unwrap_or_default();
    // The address's own name, and the one the server gives.
    for path in ["/a.txt", "/named"] {
        old("a.txt");
        let it = ended(&m, add(&m, srv.url(path), None).unwrap()).await;
        assert_eq!((it.path.clone(), is("a.txt").as_str()), (dl.join("a.txt"), "new"), "{path}");
        assert!(!dl.join("a (1).txt").exists());
        m.remove(it.id, false);
    }
    // One that never gets here, removed with its files.
    old("broken.txt");
    let id = add(&m, srv.url("/broken.txt"), None).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(it.status, Status::Failed(_)), "{:?}", it.status);
    m.remove(id, true);
    assert_eq!(is("broken.txt"), "old");
    // One whose checksum is wrong.
    old("b.txt");
    let sum = Checksum::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
    let id = m.add(Request { url: srv.url("/b.txt"), checksum: Some(sum), ..Default::default() }).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !matches!(m.get(id).unwrap().status, Status::Failed(_)) {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!((is("b.txt").as_str(), is("b (1).txt").as_str()), ("old", "new"));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_changed_meanwhile_is_somebody_elses_and_stays() {
    let (srv, (m, _d, dl)) = (site(), manager("changed"));
    m.update_settings(SettingsPatch { sort_by_category: Some(false), ..Default::default() }).unwrap();
    std::fs::write(dl.join("a.txt"), b"old").unwrap();
    let id = add(&m, srv.url("/a.txt"), Some(IfExists::Ask)).unwrap();
    ended(&m, id).await;
    std::fs::write(dl.join("a.txt"), b"worked on since").unwrap();
    let e = m.answer_existing(id, Answer::Replace).unwrap_err().to_string();
    assert!(e.contains("changed since"), "{e}");
    assert_eq!(std::fs::read(dl.join("a.txt")).unwrap(), b"worked on since");
    assert_eq!(m.get(id).unwrap().path, dl.join("a (1).txt"));
}

/// Finished, and then moved to the place it was to take, which comes a moment later.
async fn in_place(m: &Manager, id: u64, at: &std::path::Path) -> u64 {
    ended(m, id).await;
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while m.get(id).unwrap().path != at {
        assert!(std::time::Instant::now() < end, "still at {}", m.get(id).unwrap().path.display());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn asked_the_download_goes_on_and_any_answer_can_be_given_at_any_time() {
    let (srv, (m, _d, dl)) = (site(), manager("ask"));
    m.update_settings(SettingsPatch { sort_by_category: Some(false), if_exists: Some(IfExists::Ask), ..Default::default() }).unwrap();
    std::fs::write(dl.join("a.txt"), b"old").unwrap();
    // An earlier download's file: once replaced, that one stands for nothing any more.
    let first = in_place(&m, add(&m, srv.url("/a.txt?1"), Some(IfExists::Replace)).unwrap(), &dl.join("a.txt")).await;
    let ask = |n: u32| add(&m, srv.url(&format!("/a.txt?q={n}")), None).unwrap();

    let id = ask(1);
    let it = ended(&m, id).await;
    let there = it.there.expect("a question");
    assert_eq!((there.path, there.size, it.path), (dl.join("a.txt"), 3, dl.join("a (1).txt")));
    m.answer_existing(id, Answer::Replace).unwrap();
    let it = m.get(id).unwrap();
    assert_eq!((it.path, it.there), (dl.join("a.txt"), None));
    assert!(m.get(first).is_none(), "removing it with its file would take the new one");
    assert!(m.answer_existing(id, Answer::Replace).is_err(), "it was decided");

    let id = ask(2);
    ended(&m, id).await;
    m.answer_existing(id, Answer::Keep).unwrap();
    assert!(m.get(id).unwrap().there.is_none() && dl.join("a (1).txt").exists() && dl.join("a.txt").exists());

    // Before it has begun.
    let id = m.add_with(Request { url: srv.url("/a.txt?q=3"), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
    m.answer_existing(id, Answer::Skip).unwrap();
    assert!(m.get(id).is_none() && dl.join("a.txt").exists());
    let id = m.add_with(Request { url: srv.url("/a.txt?q=4"), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap().id;
    m.answer_existing(id, Answer::Replace).unwrap();
    m.resume(id).unwrap();
    in_place(&m, id, &dl.join("a.txt")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skipped_file_is_not_fetched() {
    let (srv, (m, _d, dl)) = (site(), manager("skip"));
    m.update_settings(SettingsPatch { sort_by_category: Some(false), ..Default::default() }).unwrap();
    std::fs::write(dl.join("a.txt"), b"old").unwrap();
    let e = add(&m, srv.url("/a.txt"), Some(IfExists::Skip)).unwrap_err().to_string();
    assert!(e.contains("skipped") && srv.count() == 0 && m.list().is_empty(), "{e}");
    // Known only once the server has named it.
    let id = add(&m, srv.url("/named"), Some(IfExists::Skip)).unwrap();
    let Status::Failed(why) = ended(&m, id).await.status else { panic!("it was fetched") };
    assert!(why.contains("skipped"), "{why}");
    m.resume(id).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while m.get(id).unwrap().status != Status::Done {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(m.get(id).unwrap().path, dl.join("a (1).txt"));
    assert_eq!(std::fs::read(dl.join("a.txt")).unwrap(), b"old");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_started_again_takes_its_own_files_place_and_asks_nothing() {
    let (srv, (m, _d, dl)) = (site(), manager("again"));
    m.update_settings(SettingsPatch { sort_by_category: Some(false), if_exists: Some(IfExists::Ask), ..Default::default() }).unwrap();
    // Its name comes from the address, and from the server.
    for path in ["/b.txt", "/named"] {
        let id = add(&m, srv.url(path), None).unwrap();
        let first = ended(&m, id).await.path;
        std::fs::write(&first, b"damaged").unwrap();
        m.restart(id).await.unwrap();
        let it = ended(&m, id).await;
        assert_eq!((it.path.clone(), it.there), (first.clone(), None), "{path}");
        assert_eq!(std::fs::read(&first).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dl).unwrap().count(), 1, "{path}");
        m.remove(id, true);
    }
}
