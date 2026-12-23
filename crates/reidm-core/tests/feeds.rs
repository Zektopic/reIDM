//! RSS feeds end to end: a local web server serves a feed that changes, and the manager takes only
//! what is new and matches, into the right queue, once — across a restart too.

use reidm_core::feeds::FeedDef;
use reidm_core::{Manager, QueueDef, SettingsPatch, Status};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Pages = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// A web server answering each path from `pages`, 404 otherwise.
fn serve() -> (String, Pages) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let pages: Pages = Arc::default();
    let p = pages.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let p = p.clone();
            std::thread::spawn(move || {
                let mut s = s;
                let mut r = BufReader::new(s.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                    }
                    if path.starts_with("/slow") {
                        std::thread::sleep(std::time::Duration::from_millis(400));
                    }
                    let body = p.lock().unwrap().get(&path).cloned();
                    let head = match &body {
                        Some(b) => format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", b.len()),
                        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string(),
                    };
                    if s.write_all(head.as_bytes()).is_err() || s.write_all(body.as_deref().unwrap_or_default()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, pages)
}

fn rss(items: &[(&str, &str)]) -> Vec<u8> {
    let items: String = items.iter().map(|(title, url)| format!("<item><title>{title}</title><guid>{url}</guid><enclosure url=\"{url}\" type=\"audio/mpeg\"/></item>")).collect();
    format!("<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Test feed</title>{items}</channel></rss>").into_bytes()
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(dir: &std::path::Path) -> Manager {
    Manager::open(&dir.join("data"), dir.join("dl"), 2).unwrap()
}

fn feed(id: u32, url: &str) -> FeedDef {
    FeedDef { id, name: format!("Feed {id}"), url: url.into(), enabled: true, every_mins: 30, include: "episode".into(), exclude: "trailer".into(), queue: Some(2), dir: None, take_existing: false }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_takes_only_new_matching_entries_once() {
    let dir = Dir(std::env::temp_dir().join(format!("reidm-feeds-{}", std::process::id())));
    let (base, pages) = serve();
    let u = |p: &str| format!("{base}{p}");
    pages.lock().unwrap().insert("/feed.xml".into(), rss(&[("Episode 1", &u("/ep1.mp3")), ("Episode 0", &u("/ep0.mp3"))]));
    let night = QueueDef { id: 2, name: "Night".into(), schedule: Default::default(), speed_limit: 0, max_concurrent: 0 };
    {
        let m = open(&dir.0);
        m.update_settings(SettingsPatch { queues: Some(vec![night.clone()]), feeds: Some(vec![feed(1, &u("/feed.xml"))]), ..Default::default() }).unwrap();

        // The first check remembers what is there and takes nothing.
        let c = m.check_feed(1).await.unwrap();
        assert_eq!((c.entries, c.new, c.added, c.first), (2, 2, 0, true));
        assert!(m.list().is_empty());

        // Two new entries: one matches, one is a trailer.
        pages.lock().unwrap().insert("/feed.xml".into(), rss(&[("Episode 2 Trailer", &u("/tr2.mp3")), ("Episode 2", &u("/ep2.mp3")), ("Episode 1", &u("/ep1.mp3"))]));
        let c = m.check_feed(1).await.unwrap();
        assert_eq!((c.new, c.added, c.first), (2, 1, false));
        let list = m.list();
        assert_eq!(list.len(), 1);
        let it = &list[0];
        assert_eq!(it.request.url, u("/ep2.mp3"));
        assert_eq!((it.status.clone(), it.scheduled, it.queue), (Status::Paused, true, Some(2)), "into Night, waiting for it");
        let st = m.feed_states();
        assert_eq!(st[&1].title, "Test feed");
        assert_eq!(st[&1].taken.front().map(|t| t.title.as_str()), Some("Episode 2"));
        assert!(st[&1].error.is_none());

        // Nothing new: nothing added.
        assert_eq!(m.check_feed(1).await.unwrap().added, 0);

        // A feed that fails says why, and keeps what it knew.
        pages.lock().unwrap().insert("/feed.xml".into(), b"<html>maintenance</html>".to_vec());
        assert!(m.check_feed(1).await.is_err());
        assert!(m.feed_states()[&1].error.as_deref().unwrap_or("").contains("not an RSS or Atom feed"));
        assert!(m.feeds_due().is_empty(), "checked a moment ago, even though it failed");
    }
    pages.lock().unwrap().insert("/feed.xml".into(), rss(&[("Episode 3", &u("/ep3.mp3")), ("Episode 2", &u("/ep2.mp3")), ("Episode 1", &u("/ep1.mp3"))]));
    {
        // After a restart: only Episode 3 is new.
        let m = open(&dir.0);
        let c = m.check_feed(1).await.unwrap();
        assert_eq!((c.new, c.added), (1, 1));
        assert_eq!(m.list().len(), 2);

        // A feed that takes what is there from the start; starting at once.
        let mut f2 = feed(2, &u("/feed.xml"));
        f2.take_existing = true;
        f2.queue = None;
        f2.include = "episode 1".into();
        pages.lock().unwrap().insert("/ep1.mp3".into(), vec![7u8; 4096]);
        m.update_settings(SettingsPatch { feeds: Some(vec![feed(1, &u("/feed.xml")), f2.clone()]), ..Default::default() }).unwrap();
        let c = m.check_feed(2).await.unwrap();
        assert_eq!((c.first, c.added), (true, 1));
        let ep1 = m.list().into_iter().find(|i| i.request.url == u("/ep1.mp3")).unwrap();
        for _ in 0..200 {
            if m.get(ep1.id).unwrap().status == Status::Done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert_eq!(m.get(ep1.id).unwrap().status, Status::Done, "started at once and finished");

        // Deleting the queue a feed fills sends it to Download Later; deleting a feed forgets it.
        m.update_settings(SettingsPatch { queues: Some(vec![]), ..Default::default() }).unwrap();
        assert_eq!(m.settings().feeds[0].queue, Some(1));
        m.update_settings(SettingsPatch { feeds: Some(vec![f2]), ..Default::default() }).unwrap();
        assert!(!m.feed_states().contains_key(&1));
        assert!(m.check_feed(1).await.is_err(), "there is no feed 1 now");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn feeds_that_name_a_missing_queue_or_check_too_often_are_refused() {
    let dir = Dir(std::env::temp_dir().join(format!("reidm-feeds-bad-{}", std::process::id())));
    let m = open(&dir.0);
    assert!(m.update_settings(SettingsPatch { feeds: Some(vec![feed(1, "https://example.com/rss")]), ..Default::default() }).is_err(), "queue 2 isn't there");
    let mut f = feed(1, "https://example.com/rss");
    f.queue = None;
    f.every_mins = 2;
    assert!(m.update_settings(SettingsPatch { feeds: Some(vec![f.clone()]), ..Default::default() }).is_err());
    f.every_mins = 5;
    m.update_settings(SettingsPatch { feeds: Some(vec![f]), ..Default::default() }).unwrap();
    assert_eq!(m.feeds_due(), vec![1], "a feed never checked is due");
}

/// A manager watching one feed at `path` that takes everything, for later.
fn watching(name: &str, url: String, dir: Option<PathBuf>) -> (Manager, Dir) {
    let d = Dir(std::env::temp_dir().join(format!("reidm-feeds-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&d.0);
    let m = open(&d.0);
    let f = FeedDef { include: String::new(), exclude: String::new(), queue: Some(1), dir, ..feed(1, &url) };
    m.update_settings(SettingsPatch { feeds: Some(vec![f]), ..Default::default() }).unwrap();
    (m, d)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_entry_of_a_feed_that_was_empty_is_taken() {
    let (base, pages) = serve();
    pages.lock().unwrap().insert("/search.xml".into(), rss(&[]));
    let (m, d) = watching("empty", format!("{base}/search.xml"), None);
    let c = m.check_feed(1).await.unwrap();
    assert_eq!((c.entries, c.first), (0, true));
    pages.lock().unwrap().insert("/search.xml".into(), rss(&[("X", &format!("{base}/x.zip"))]));
    let c = m.check_feed(1).await.unwrap();
    assert_eq!((c.first, c.new, c.added), (false, 1, 1), "what the feed was watched for");
    // A feed that couldn't be read at first has not been checked yet: what it lists is remembered.
    drop((m, d));
    let (m, _d) = watching("late", format!("{base}/late.xml"), None);
    assert!(m.check_feed(1).await.is_err());
    pages.lock().unwrap().insert("/late.xml".into(), rss(&[("Old", &format!("{base}/old.zip"))]));
    let c = m.check_feed(1).await.unwrap();
    assert_eq!((c.first, c.added), (true, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_whose_window_was_closed_still_ends_and_takes_everything() {
    let (base, pages) = serve();
    let u = |p: &str| format!("{base}{p}");
    pages.lock().unwrap().insert("/slow.xml".into(), rss(&[("A", &u("/a.zip"))]));
    let (m, _d) = watching("left", u("/slow.xml"), None);
    m.check_feed(1).await.unwrap();
    pages.lock().unwrap().insert("/slow.xml".into(), rss(&[("B", &u("/b.zip")), ("A", &u("/a.zip"))]));
    let me = m.clone();
    let asked = tokio::spawn(async move { me.check_feed(1).await });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    asked.abort();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    // Until it can be checked again.
    while let Err(e) = m.check_feed(1).await {
        assert!(std::time::Instant::now() < end, "{e:#}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(m.list().len(), 1, "B was taken");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_that_could_not_be_added_for_now_is_tried_again() {
    let (base, pages) = serve();
    let u = |p: &str| format!("{base}{p}");
    pages.lock().unwrap().insert("/f.xml".into(), rss(&[]));
    let away = std::env::temp_dir().join(format!("reidm-feeds-drive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&away);
    let (m, _d) = watching("again", u("/f.xml"), Some(away.join("podcasts")));
    m.check_feed(1).await.unwrap();
    pages.lock().unwrap().insert("/f.xml".into(), rss(&[("Bad", "gopher://x/y"), ("A", &u("/a.zip"))]));
    // Its folder can't be made: the drive isn't there.
    let _ = std::fs::remove_dir_all(&away);
    std::fs::write(&away, b"").unwrap();
    for _ in 0..2 {
        assert_eq!(m.check_feed(1).await.unwrap().added, 0);
        let taken = m.feed_states()[&1].taken.clone();
        assert_eq!(taken.iter().filter(|t| t.url == u("/a.zip")).count(), 1, "said once, however often it is tried: {taken:?}");
    }
    std::fs::remove_file(&away).unwrap();
    let c = m.check_feed(1).await.unwrap();
    assert_eq!((c.new, c.added), (1, 1), "the one refused for good is not tried again");
    assert_eq!(m.check_feed(1).await.unwrap().new, 0);
    let _ = std::fs::remove_dir_all(&away);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_of_thousands_is_new_only_once() {
    let (base, pages) = serve();
    let items: Vec<(String, String)> = (0..2500).map(|i| (format!("E{i}"), format!("{base}/{i}.zip"))).collect();
    let page = |items: &[(String, String)]| rss(&items.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>());
    pages.lock().unwrap().insert("/big.xml".into(), page(&items[1..]));
    let (m, _d) = watching("big", format!("{base}/big.xml"), None);
    assert_eq!(m.check_feed(1).await.unwrap().added, 0);
    assert_eq!(m.check_feed(1).await.unwrap().added, 0, "none of them is new the second time");
    pages.lock().unwrap().insert("/big.xml".into(), page(&items));
    for added in [1, 0] {
        assert_eq!(m.check_feed(1).await.unwrap().added, added);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_sites_feed_brings_videos_not_web_pages() {
    let dir = Dir(std::env::temp_dir().join(format!("reidm-feeds-videos-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let m = open(&dir.0);
    let (base, pages) = serve();
    // As YouTube writes them.
    let entry = |id: &str| format!(r#"<entry><id>yt:video:{id}</id><yt:videoId>{id}</yt:videoId><title>Video {id}</title><link rel="alternate" href="https://www.youtube.com/watch?v={id}"/>
<published>2026-12-20T10:00:00+00:00</published><media:group><media:title>Video {id}</media:title>
<media:content url="https://www.youtube.com/v/{id}?version=3" type="application/x-shockwave-flash" width="640" height="390"/></media:group></entry>"#);
    let feed_of = |entries: &[&str]| format!(r#"<?xml version="1.0"?><feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/" xmlns="http://www.w3.org/2005/Atom"><title>A channel</title>{}</feed>"#, entries.iter().map(|e| entry(e)).collect::<String>()).into_bytes();
    let url = format!("{base}/videos.xml");
    pages.lock().unwrap().insert("/videos.xml".into(), feed_of(&["aaaaaaaaaaa"]));
    m.update_settings(SettingsPatch { feeds: Some(vec![FeedDef { include: String::new(), exclude: String::new(), queue: Some(1), ..feed(1, &url) }]), ..Default::default() }).unwrap();
    assert!(m.check_feed(1).await.unwrap().first);
    pages.lock().unwrap().insert("/videos.xml".into(), feed_of(&["bbbbbbbbbbb", "aaaaaaaaaaa"]));
    assert_eq!(m.check_feed(1).await.unwrap().added, 1);
    let list = m.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].request.url, "https://www.youtube.com/watch?v=bbbbbbbbbbb", "the video's page, not the Flash player's address");
    assert!(list[0].request.media.is_some(), "fetched as the video");
}
