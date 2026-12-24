//! Torrents, end to end and offline: a second torrent client on this machine creates and seeds
//! a torrent, and reIDM downloads it from that one peer — no trackers, no DHT — then seeds it,
//! stops seeding, and removes it with its files.

use librqbit::{AddTorrent, AddTorrentOptions, CreateTorrentOptions, ListenerOptions, Session, SessionOptions};
use reidm_core::{Manager, Request, SettingsPatch, Status, TorrentRequest};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[allow(dead_code)]
struct AutoCleanDir {
    path: PathBuf,
}

#[allow(dead_code)]
impl AutoCleanDir {
    fn create(path: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn new(path: PathBuf) -> Self {
        Self::create(path)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Deref for AutoCleanDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for AutoCleanDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for AutoCleanDir {
    fn drop(&mut self) {
        if matches!(std::env::var("REIDM_KEEP_TEST_DIR").as_deref(), Ok("1" | "true")) {
            return;
        }
        let _ = std::fs::remove_dir_all(&self.path);
        if self.path.exists() {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(50));
                let _ = std::fs::remove_dir_all(&self.path);
                if !self.path.exists() {
                    break;
                }
            }
        }
    }
}

fn tmp(tag: &str) -> AutoCleanDir {
    let p = std::env::temp_dir().join(format!("reidm-torrent-{tag}-{}", std::process::id()));
    AutoCleanDir::create(p)
}

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_downloads_from_a_peer_seeds_and_is_removed_with_its_files() {
    let dir = tmp("e2e");
    // The other client: a file, a torrent of it, and that torrent seeded on localhost.
    let seed_dir = dir.join("seeder");
    std::fs::create_dir_all(&seed_dir).unwrap();
    let data: Vec<u8> = (0..2_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(seed_dir.join("payload.bin"), &data).unwrap();
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(4);
    let created = librqbit::create_torrent(&seed_dir.join("payload.bin"), CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(65536) }, &spawner).await.unwrap();
    let bytes = created.as_bytes().unwrap();
    let hash = created.info_hash().as_string();
    let (seeder, port) = seeder_session(&seed_dir).await;
    let h = seeder
        .add_torrent(AddTorrent::from_bytes(bytes.clone()), Some(AddTorrentOptions { output_folder: Some(seed_dir.to_string_lossy().into()), overwrite: true, ..Default::default() }))
        .await
        .unwrap()
        .into_handle()
        .unwrap();
    wait_for("the seeder to check its file", || h.stats().finished).await;

    // reIDM, kept off the network: no DHT, any port.
    let m = Manager::open(&dir.join("state"), dir.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { torrent_dht: Some(false), torrent_port: Some(0), ..Default::default() }).unwrap();
    let file = dir.join("t.torrent");
    std::fs::write(&file, &bytes).unwrap();
    let id = m
        .add(Request {
            url: format!("magnet:?xt=urn:btih:{hash}"),
            torrent: Some(TorrentRequest { file: Some(file), peers: vec![format!("127.0.0.1:{port}")], ..Default::default() }),
            ..Default::default()
        })
        .unwrap();
    wait_for("the torrent to finish", || matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_))).await;
    let it = m.get(id).unwrap();
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data, "the bytes are the seeder's");
    assert_eq!(it.path.parent().unwrap(), dir.join("dl"), "a .bin is filed with everything else");
    let t = it.torrent.clone().unwrap();
    assert_eq!(t.info_hash, hash);
    assert_eq!((t.files.len(), t.files[0].size, t.files[0].done), (1, 2_000_000, 2_000_000));
    assert!(t.seeding, "a finished torrent goes on sharing (share ratio 1.0 by default)");

    #[cfg(target_os = "linux")]
    assert!(open(&it.path), "shared from it");
    m.set_seeding(id, false).await.unwrap();
    assert!(!m.get(id).unwrap().torrent.unwrap().seeding);
    #[cfg(target_os = "linux")]
    wait_for("its file to be closed", || !open(&it.path)).await;

    m.remove(id, true);
    wait_for("its file to go", || !it.path.exists()).await;
}

/// Whether this process has `path` open.
#[cfg(target_os = "linux")]
fn open(path: &std::path::Path) -> bool {
    std::fs::read_dir("/proc/self/fd").unwrap().flatten().any(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == path))
}

/// A finished torrent that isn't shared is let go of: a program from it can be started, and it can still
/// be shared after all.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_torrents_files_are_not_kept_open() {
    let dir = tmp("closed");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    std::fs::write(dir.join("seeder").join("tool.run"), [b"#!/bin/sh\nexit 7\n#".to_vec(), vec![b'x'; 300_000]].concat()).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("tool.run")).await;
    let m = quiet_manager(&dir);
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done);
    wait_for("its file to be closed", || !open(&it.path)).await;
    m.update_settings(SettingsPatch { seed_ratio: Some(-1.0), ..Default::default() }).unwrap();
    m.set_seeding(id, true).await.unwrap();
    wait_for("it to be shared again", || m.get(id).unwrap().torrent.unwrap().seeding && open(&it.path)).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(m.get(id).unwrap().torrent.unwrap().seeding, "and it stays so");
}

#[test]
fn magnet_links_and_torrent_addresses_become_torrents() {
    let dir = tmp("add");
    let m = Manager::open(&dir.join("state"), dir.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { sort_by_category: Some(true), ..Default::default() }).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let a = m
        .add_with(Request { url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Movie.mkv".into(), ..Default::default() }, reidm_core::AddOptions { later: true, ..Default::default() })
        .unwrap();
    let it = m.get(a.id).unwrap();
    assert!(it.request.torrent.is_some());
    assert_eq!(it.path, dir.join("dl").join("Video").join("Movie.mkv"), "named and filed by the magnet's dn");
    // The same torrent with other trackers is the same download.
    let again = m
        .add_with(Request { url: "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567&tr=udp://t.example:1".into(), ..Default::default() }, reidm_core::AddOptions { later: true, ..Default::default() })
        .unwrap();
    assert_eq!(again.id, a.id);
    // Not every scheme: only magnet links besides web and FTP addresses.
    assert!(m.add(Request { url: "gopher://example.org/x.zip".into(), ..Default::default() }).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_file_on_the_web_is_added_as_a_torrent_with_the_browsers_cookies() {
    use std::io::{Read, Write};
    let dir = tmp("web");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src").join("movie.mkv"), vec![7u8; 100_000]).unwrap();
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
    let created = librqbit::create_torrent(&dir.join("src").join("movie.mkv"), CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16384) }, &spawner).await.unwrap();
    let bytes = created.as_bytes().unwrap().to_vec();
    let hash = created.info_hash().as_string();

    // A site that hands the .torrent only to a signed-in browser, from an address that doesn't
    // say it is one; the name comes from the browser.
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = srv.local_addr().unwrap().port();
    let served = bytes.clone();
    std::thread::spawn(move || {
        for s in srv.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            if req.contains("cookie: session=ok") {
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/x-bittorrent\r\nContent-Length: {}\r\n\r\n", served.len());
                let _ = s.write_all(&served);
            } else {
                let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
            }
        }
    });

    let m = Manager::open(&dir.join("state"), dir.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { torrent_dht: Some(false), torrent_port: Some(0), ..Default::default() }).unwrap();
    let r = m
        .add_checked(
            Request { url: format!("http://127.0.0.1:{port}/download.php?id=9"), filename: Some("movie.mkv.torrent".into()), cookie: Some("session=ok".into()), ..Default::default() },
            reidm_core::AddOptions { later: true, ..Default::default() },
        )
        .await
        .unwrap();
    let it = m.get(r.id).unwrap();
    assert_eq!(it.request.url, format!("magnet:?xt=urn:btih:{hash}&dn=movie%2Emkv"), "known by its info hash");
    let kept = it.request.torrent.unwrap().file.unwrap();
    assert_eq!(std::fs::read(kept).unwrap(), bytes, "the .torrent is kept in the data folder");
    assert_eq!(it.path.parent().unwrap(), dir.join("dl").join("Video"), "and filed by what it holds");
}

/// A torrent session listening on a free port on localhost (librqbit announces no port for a
/// loopback address), and that port. A port found free can be taken by another test's session
/// before this one listens on it, so a refused port is followed by another.
async fn seeder_session(dir: &std::path::Path) -> (std::sync::Arc<Session>, u16) {
    // As reIDM does before it starts its own.
    #[allow(deprecated)] // see `certs::provider`
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut last = None;
    for _ in 0..10 {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let opts = SessionOptions { dht: None, disable_trackers: true, listen: Some(ListenerOptions { listen_addr: (std::net::Ipv4Addr::LOCALHOST, port).into(), ..Default::default() }), ..Default::default() };
        match Session::new_with_opts(dir.to_path_buf(), opts).await {
            Ok(s) => return (s, port),
            Err(e) => last = Some(e),
        }
    }
    panic!("no free port for the seeder: {last:?}");
}

/// Another client on this machine seeding `what` (a file, or a folder of files): the torrent's
/// bytes, its info hash, and the `ip:port` to reach it at. The session is returned so it lives
/// as long as the test.
async fn seed(what: &std::path::Path) -> (Vec<u8>, String, String, std::sync::Arc<Session>) {
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
    let created = librqbit::create_torrent(what, CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16384) }, &spawner).await.unwrap();
    let bytes = created.as_bytes().unwrap().to_vec();
    let hash = created.info_hash().as_string();
    let (seeder, port) = seeder_session(what.parent().unwrap()).await;
    // A folder's files are inside it; a single file is beside the others.
    let out = if what.is_dir() { what.to_path_buf() } else { what.parent().unwrap().to_path_buf() };
    let h = seeder
        .add_torrent(AddTorrent::from_bytes(bytes.clone()), Some(AddTorrentOptions { output_folder: Some(out.to_string_lossy().into()), overwrite: true, ..Default::default() }))
        .await
        .unwrap()
        .into_handle()
        .unwrap();
    wait_for("the seeder to check its files", || h.stats().finished).await;
    (bytes, hash, format!("127.0.0.1:{port}"), seeder)
}

fn quiet_manager(dir: &std::path::Path) -> Manager {
    let m = Manager::open(&dir.join("state"), dir.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { torrent_dht: Some(false), torrent_port: Some(0), seed_ratio: Some(0.0), ..Default::default() }).unwrap();
    m
}

fn from_peer(dir: &std::path::Path, tag: &str, bytes: &[u8], hash: &str, peer: &str) -> Request {
    let file = dir.join(format!("{tag}.torrent"));
    std::fs::write(&file, bytes).unwrap();
    Request { url: format!("magnet:?xt=urn:btih:{hash}"), torrent: Some(TorrentRequest { file: Some(file), peers: vec![peer.to_string()], ..Default::default() }), ..Default::default() }
}

async fn finished(m: &Manager, id: u64) -> reidm_core::Item {
    wait_for("the torrent to end", || matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_))).await;
    m.get(id).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_torrent_never_writes_over_a_file_that_is_already_there() {
    let dir = tmp("collide");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    let data = vec![42u8; 300_000];
    std::fs::write(dir.join("seeder").join("payload.bin"), &data).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("payload.bin")).await;

    // The user's own, different, file of the same name, where the torrent would go.
    std::fs::create_dir_all(dir.join("dl")).unwrap();
    std::fs::write(dir.join("dl").join("payload.bin"), b"mine, not the torrent's").unwrap();
    let m = quiet_manager(&dir);
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(dir.join("dl").join("payload.bin")).unwrap(), b"mine, not the torrent's", "the user's file is untouched");
    assert_eq!(it.path, dir.join("dl").join("payload").join("payload.bin"), "the torrent went into a folder of its own");
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
    assert_eq!(it.torrent.unwrap().folder, Some(dir.join("dl").join("payload")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_of_several_files_gets_a_folder_of_its_own() {
    let dir = tmp("multi");
    let album = dir.join("seeder").join("Album");
    std::fs::create_dir_all(&album).unwrap();
    std::fs::write(album.join("one.flac"), vec![1u8; 70_000]).unwrap();
    std::fs::write(album.join("two.flac"), vec![2u8; 50_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&album).await;

    // A folder of that name is already there, with a file the torrent also has.
    std::fs::create_dir_all(dir.join("dl").join("Album")).unwrap();
    std::fs::write(dir.join("dl").join("Album").join("one.flac"), b"another album").unwrap();
    let m = quiet_manager(&dir);
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let folder = dir.join("dl").join("Album (1)");
    assert_eq!(it.path, folder, "the list shows the torrent's folder");
    assert_eq!(std::fs::read(folder.join("one.flac")).unwrap(), vec![1u8; 70_000]);
    assert_eq!(std::fs::read(folder.join("two.flac")).unwrap(), vec![2u8; 50_000]);
    assert_eq!(std::fs::read(dir.join("dl").join("Album").join("one.flac")).unwrap(), b"another album");
    assert!(!dir.join("dl").join("two.flac").exists(), "nothing is scattered into the download folder");

    // Removed with its files: the folder goes, the other album stays.
    m.remove(id, true);
    wait_for("its files to go", || !folder.join("one.flac").exists()).await;
    assert!(dir.join("dl").join("Album").join("one.flac").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_magnet_link_gets_its_description_from_a_peer() {
    let dir = tmp("magnet");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    let data: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("seeder").join("payload.bin"), &data).unwrap();
    let (_bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("payload.bin")).await;

    // No .torrent is given: the name, the files and their sizes have to come from a peer, as
    // they must for every magnet link. This is the path whose two-minute bound failed a real
    // magnet in a quiet swarm.
    let m = quiet_manager(&dir);
    let id = m
        .add(Request {
            url: format!("magnet:?xt=urn:btih:{hash}&dn=payload.bin"),
            torrent: Some(TorrentRequest { peers: vec![peer], ..Default::default() }),
            ..Default::default()
        })
        .unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data, "the bytes are the seeder's");
    let t = it.torrent.clone().unwrap();
    assert_eq!(t.info_hash, hash);
    assert_eq!(t.name, "payload.bin");
    assert_eq!(t.files.len(), 1);
    // The description the peer gave is kept, so starting it again need not ask the swarm.
    let kept = it.request.torrent.as_ref().and_then(|r| r.file.clone()).expect("the .torrent is kept");
    let kept_bytes = std::fs::read(kept).unwrap();
    assert_eq!(librqbit::torrent_from_bytes(&kept_bytes).unwrap().info_hash.as_string(), hash);
}

#[tokio::test(flavor = "multi_thread")]
async fn starting_a_finished_torrent_again_downloads_it_again() {
    let dir = tmp("restart");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(dir.join("seeder").join("disc.iso"), &data).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("disc.iso")).await;
    let m = quiet_manager(&dir);
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let first = finished(&m, id).await;
    assert_eq!(first.status, Status::Done);
    // "Start again": its files are looked at afresh, and what is wrong or missing is fetched.
    // The engine forgets the old copy in the background; the new run must wait for that rather
    // than pick up the torrent being removed, or find its old file and step aside.
    let mut hurt = data.clone();
    hurt[50_000..70_000].fill(0);
    std::fs::write(&first.path, &hurt).unwrap();
    m.restart(id).await.unwrap();
    let again = finished(&m, id).await;
    assert_eq!(again.status, Status::Done, "{:?}", again.status);
    assert_eq!(again.path, first.path, "the same place, not a folder beside it");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(std::fs::read(&again.path).unwrap(), data, "and its file stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_torrents_files_are_deleted_after_a_restart() {
    let dir = tmp("restart-delete");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    let data = vec![3u8; 120_000];
    std::fs::write(dir.join("seeder").join("payload.bin"), &data).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("payload.bin")).await;
    let id;
    {
        let m = quiet_manager(&dir);
        id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
        assert_eq!(finished(&m, id).await.status, Status::Done);
        // Ensure the final path and completion state reach downloads.json before the simulated restart.
        assert!(m.flush());
    }
    let it = {
        let m = quiet_manager(&dir);
        m.get(id).unwrap()
    };
    let file = it.path.clone();
    assert!(file.exists());
    // A new manager has no torrent session: there is no engine handle to ask, so the files
    // recorded in the list have to go directly.
    let m = quiet_manager(&dir);
    m.remove(id, true);
    wait_for("its file to go", || !file.exists()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_torrent_is_one_download_whatever_form_its_link_takes() {
    let dir = tmp("twins");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    std::fs::write(dir.join("seeder").join("song.mp3"), vec![9u8; 40_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("song.mp3")).await;
    let m = quiet_manager(&dir);
    let later = || reidm_core::AddOptions { later: true, ..Default::default() };
    let a = m.add_with(from_peer(&dir, "first", &bytes, &hash, &peer), later()).unwrap();
    // The same info hash in base32, as some sites write it, and the .torrent itself.
    let b32 = base32(&hex(&hash));
    let b = m.add_with(Request { url: format!("magnet:?xt=urn:btih:{b32}&dn=song.mp3"), ..Default::default() }, later()).unwrap();
    // Its info hash alone, either way.
    for alone in [&b32, &hash] {
        let c = m.add_with(Request { url: format!(" {alone}"), ..Default::default() }, later()).unwrap();
        assert_eq!(c.id, b.id, "{alone}");
    }
    assert_eq!(b.id, a.id, "hex and base32 name the same torrent");
    assert_eq!(m.add_torrent_file(&bytes, None, Vec::new(), None, reidm_core::AddOptions { later: true, ..Default::default() }).unwrap().id, a.id);

    // Under an address the list can't tell is the same: refused when it starts, not run twice.
    m.resume(a.id).unwrap();
    let first = finished(&m, a.id).await;
    assert_eq!(first.status, Status::Done, "{:?}", first.status);
    let mut other = from_peer(&dir, "other", &bytes, &hash, &peer);
    other.url = "https://example.invalid/song.torrent".into();
    let c = m.add(other).unwrap();
    assert_ne!(c, a.id);
    match finished(&m, c).await.status {
        Status::Failed(e) => assert!(e.contains(&format!("already in the list (download {})", a.id)), "{e}"),
        s => panic!("ran a second time: {s:?}"),
    }
    assert!(first.path.exists(), "the first one's file is untouched");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_address_that_sends_without_end_is_refused() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = tmp("endless");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let count = sent.clone();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut req = [0u8; 4096];
        let _ = s.read(&mut req).await;
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-bittorrent\r\nTransfer-Encoding: chunked\r\n\r\n").await;
        let chunk = format!("{:x}\r\n{}\r\n", 1 << 20, "d".repeat(1 << 20));
        // Up to 1 GiB, unless the reader hangs up first.
        for _ in 0..1024 {
            if s.write_all(chunk.as_bytes()).await.is_err() {
                return;
            }
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let m = quiet_manager(&dir);
    let e = m.add_checked(Request { url: format!("http://{addr}/big.torrent"), ..Default::default() }, Default::default()).await.unwrap_err();
    assert!(format!("{e:#}").contains("larger than 10 MiB"), "{e:#}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(sent.load(std::sync::atomic::Ordering::SeqCst) < 64, "stopped reading at the limit, not at the end");
}

fn hex(h: &str) -> Vec<u8> {
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
}

fn base32(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut out, mut bits, mut n) = (String::new(), 0u32, 0);
    for &x in b {
        bits = (bits << 8) | x as u32;
        n += 8;
        while n >= 5 {
            n -= 5;
            out.push(A[((bits >> n) & 31) as usize] as char);
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_torrents_files_can_be_chosen_again_after_it_is_added() {
    let dir = tmp("rechoose");
    let album = dir.join("seeder").join("Album");
    std::fs::create_dir_all(&album).unwrap();
    std::fs::write(album.join("one.flac"), vec![1u8; 70_000]).unwrap();
    std::fs::write(album.join("two.flac"), vec![2u8; 50_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&album).await;
    let m = quiet_manager(&dir);
    let info = m.inspect_torrent(None, Some(bytes.clone())).await.unwrap();
    let one = info.files.iter().position(|f| f.path.ends_with("one.flac")).unwrap();
    let two = 1 - one;

    // Added with one file of two.
    let mut req = from_peer(&dir, "t", &bytes, &hash, &peer);
    req.torrent.as_mut().unwrap().files = Some(vec![one]);
    let id = m.add(req).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let folder = it.path.clone();
    assert_eq!(std::fs::read(folder.join("one.flac")).unwrap(), vec![1u8; 70_000]);
    assert!(std::fs::read(folder.join("two.flac")).map_or(true, |b| b != vec![2u8; 50_000]), "the other file wasn't downloaded");

    // Both, now: the finished torrent becomes a download again and fetches the other file.
    m.set_torrent_files(id, vec![two, one]).await.unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(folder.join("two.flac")).unwrap(), vec![2u8; 50_000], "the file chosen later is the seeder's");
    assert_eq!(std::fs::read(folder.join("one.flac")).unwrap(), vec![1u8; 70_000], "the first is untouched");
    assert!(it.torrent.as_ref().unwrap().files.iter().all(|f| f.selected));
    assert_eq!(it.request.torrent.as_ref().unwrap().files, None, "every file: no list kept");
    assert_eq!(it.size, Some(120_000));

    // Fewer files of a finished torrent: still finished, and what it has stays.
    m.set_torrent_files(id, vec![one]).await.unwrap();
    let it = m.get(id).unwrap();
    assert_eq!(it.status, Status::Done);
    assert_eq!(it.request.torrent.unwrap().files, Some(vec![one]));
    assert!(folder.join("two.flac").exists());
    // Nothing at all, or a file it doesn't have, is refused.
    assert!(m.set_torrent_files(id, vec![]).await.is_err());
    assert!(format!("{:#}", m.set_torrent_files(id, vec![one, 7]).await.unwrap_err()).contains("no file 7"));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_the_settings_leave_out_are_not_downloaded() {
    let dir = tmp("leaveout");
    let rel = dir.join("seeder").join("Release");
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join("film.mkv"), vec![3u8; 60_000]).unwrap();
    std::fs::write(rel.join("film.NFO"), b"release notes").unwrap();
    std::fs::write(rel.join("Sample.mkv"), vec![4u8; 20_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&rel).await;
    let m = quiet_manager(&dir);
    m.update_settings(SettingsPatch { torrent_leave_out: Some(vec!["*.nfo".into(), " sample* ".into(), "".into()]), ..Default::default() }).unwrap();
    assert_eq!(m.settings().torrent_leave_out, ["*.nfo", "sample*"], "trimmed, blanks dropped");

    // Add torrent shows them unticked.
    let info = m.inspect_torrent(None, Some(bytes.clone())).await.unwrap();
    let ticked: Vec<&str> = info.files.iter().filter(|f| f.selected).map(|f| f.path.as_str()).collect();
    assert!(ticked.len() == 1 && ticked[0].ends_with("film.mkv"), "{:?}", info.files);

    // Added without choosing (a feed's rule, the watched folder, Download all): left out.
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let t = it.torrent.clone().unwrap();
    let wanted: Vec<&str> = t.files.iter().filter(|f| f.selected).map(|f| f.path.as_str()).collect();
    assert_eq!(wanted.len(), 1, "{:?}", t.files);
    assert!(wanted[0].ends_with("film.mkv"));
    assert_eq!(std::fs::read(it.path.join("film.mkv")).unwrap(), vec![3u8; 60_000]);
    // Pieces it shares with a wanted file arrive; the rest of it doesn't.
    assert!(std::fs::read(it.path.join("Sample.mkv")).map_or(true, |b| b != vec![4u8; 20_000]));
    let kept = it.request.torrent.unwrap().files.unwrap();
    assert_eq!(kept.len(), 1, "the choice is kept for when the engine adds it again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_magnet_link_finds_the_peers_it_names() {
    let dir = tmp("xpe");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    let data: Vec<u8> = (0..90_000u32).map(|i| (i % 241) as u8).collect();
    std::fs::write(dir.join("seeder").join("named.bin"), &data).unwrap();
    let (_bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("named.bin")).await;
    // No DHT, no trackers, no peers of reIDM's own: only the link's `x.pe` leads to the seeder.
    let m = quiet_manager(&dir);
    let id = m.add(Request { url: format!("magnet:?xt=urn:btih:{hash}&dn=named.bin&x.pe={}", peer.replace(':', "%3A")), ..Default::default() }).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read(&it.path).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn torrents_put_in_the_watched_folder_are_added_once() {
    let dir = tmp("watch");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src").join("movie.mkv"), vec![7u8; 40_000]).unwrap();
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
    let created = librqbit::create_torrent(&dir.join("src").join("movie.mkv"), CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16384) }, &spawner).await.unwrap();
    let bytes = created.as_bytes().unwrap().to_vec();
    let hash = created.info_hash().as_string();
    let watch = dir.join("watch");
    std::fs::create_dir_all(&watch).unwrap();
    let m = quiet_manager(&dir);
    m.update_settings(SettingsPatch { torrent_watch_dir: Some(watch.clone()), ..Default::default() }).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(10);
    let put = |name: &str, b: &[u8], aged: bool| {
        let p = watch.join(name);
        std::fs::write(&p, b).unwrap();
        if aged {
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
        }
    };
    put("movie.torrent", &bytes, true);
    put("broken.TORRENT", b"not a torrent at all", true);
    put("fresh.torrent", &bytes, false);
    put("notes.txt", b"hi", true);
    // A gigabyte with a torrent's name. Reading it would take as much memory; its size says
    // enough.
    put("huge.torrent", b"d", true);
    let f = std::fs::File::options().write(true).open(watch.join("huge.torrent")).unwrap();
    f.set_len(1 << 30).unwrap();
    f.set_modified(old).unwrap();
    drop(f);
    assert_eq!(m.check_watched_folder().await, 1);
    assert!(watch.join("huge.torrent.invalid").exists(), "set aside unread");
    let listed = || m.list().into_iter().filter(|i| i.request.url.contains(&hash)).count();
    assert_eq!(listed(), 1);
    assert!(watch.join("movie.torrent.added").exists() && !watch.join("movie.torrent").exists());
    assert!(watch.join("broken.TORRENT.invalid").exists(), "looked at once, and set aside");
    assert!(watch.join("fresh.torrent").exists(), "a file just written may still be being written: the next look takes it");
    assert!(watch.join("notes.txt").exists(), "only .torrent files");

    // The same torrent again, a while later: set aside, not listed twice.
    std::fs::File::options().write(true).open(watch.join("fresh.torrent")).unwrap().set_modified(old).unwrap();
    assert_eq!(m.check_watched_folder().await, 0, "already in the list");
    assert_eq!(listed(), 1);
    assert!(watch.join("fresh.torrent.added").exists());
    // And once more by the first one's name: the earlier copy beside it is kept.
    put("movie.torrent", &bytes, true);
    m.check_watched_folder().await;
    assert!(watch.join("movie.torrent.added").exists() && watch.join("movie.torrent.2.added").exists());
    m.update_settings(SettingsPatch { torrent_watch_dir: Some(PathBuf::new()), ..Default::default() }).unwrap();
    assert_eq!(m.settings().torrent_watch_dir, None, "an empty folder turns the watch off");
}

/// A torrent's files deleted after it finished: a restart used to have the engine create them
/// again, empty, and download the whole of it, while the row said finished.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_torrent_whose_files_were_deleted_does_not_download_itself_again() {
    let dir = tmp("deleted");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    std::fs::write(dir.join("seeder").join("payload.bin"), vec![7u8; 400_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("payload.bin")).await;
    let share = |m: &Manager| m.update_settings(SettingsPatch { seed_ratio: Some(-1.0), ..Default::default() }).unwrap();
    let m = quiet_manager(&dir);
    share(&m);
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let it = finished(&m, id).await;
    assert!(it.torrent.as_ref().unwrap().seeding);
    let saved = dir.join("state").join("torrents").join("session.json");
    wait_for("the engine to save its session", || std::fs::read_to_string(&saved).is_ok_and(|t| t.contains(&hash))).await;
    assert!(m.flush());
    // As the program's end would leave it; the engine of this process lives on beside.
    let after = AutoCleanDir::create(dir.join("after"));
    std::fs::create_dir_all(after.join("torrents")).unwrap();
    for f in ["downloads.json", "settings.json"] {
        let _ = std::fs::copy(dir.join("state").join(f), after.join(f));
    }
    for f in std::fs::read_dir(dir.join("state").join("torrents")).unwrap().flatten().filter(|f| f.path().is_file()) {
        std::fs::copy(f.path(), after.join("torrents").join(f.file_name())).unwrap();
    }
    m.set_seeding(id, false).await.unwrap();
    std::fs::remove_file(&it.path).unwrap();

    let m2 = Manager::open(&after, dir.join("dl"), 4).unwrap();
    share(&m2);
    assert!(m2.get(id).unwrap().torrent.unwrap().seeding, "the list says it was shared");
    m2.resume_seeding().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!it.path.exists(), "the file came back");
    assert!(!m2.get(id).unwrap().torrent.unwrap().seeding, "nothing is shared any more");

    // Asked to share it again, it says why it can't, and creates nothing either.
    let e = m2.set_seeding(id, true).await.unwrap_err().to_string();
    assert!(e.contains("download it again"), "{e}");
    assert!(!it.path.exists());
    // With the file put back it can.
    std::fs::write(&it.path, vec![7u8; 400_000]).unwrap();
    m2.set_seeding(id, true).await.unwrap();
    assert!(m2.get(id).unwrap().torrent.unwrap().seeding);
}

/// A power cut can leave the engine's own file empty, since it is written without a flush. Every
/// torrent then failed at each start until somebody deleted it.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_session_file_is_put_aside() {
    let dir = tmp("damaged");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    std::fs::write(dir.join("seeder").join("payload.bin"), vec![9u8; 100_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&dir.join("seeder").join("payload.bin")).await;
    let m = quiet_manager(&dir);
    let torrents = dir.join("state").join("torrents");
    std::fs::create_dir_all(&torrents).unwrap();
    std::fs::write(torrents.join("session.json"), b"").unwrap();
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    assert_eq!(finished(&m, id).await.status, Status::Done);
    let names: Vec<String> = std::fs::read_dir(&torrents).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().any(|n| n.starts_with("session.json.damaged-")), "{names:?}");
}

/// Nobody may share a torrent any more by the time it is started again: its files used to be
/// deleted first.
#[tokio::test(flavor = "multi_thread")]
async fn starting_a_torrent_again_without_peers_loses_nothing() {
    let dir = tmp("restart-alone");
    std::fs::create_dir_all(dir.join("seeder")).unwrap();
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(dir.join("seeder").join("disc.iso"), &data).unwrap();
    let (bytes, hash, peer, seeder) = seed(&dir.join("seeder").join("disc.iso")).await;
    let m = quiet_manager(&dir);
    let id = m.add(from_peer(&dir, "t", &bytes, &hash, &peer)).unwrap();
    let first = finished(&m, id).await;
    assert_eq!(first.status, Status::Done);
    seeder.stop().await;
    m.restart(id).await.unwrap();
    let again = finished(&m, id).await;
    assert_eq!((again.status, &again.path), (Status::Done, &first.path));
    assert!(std::fs::read(&again.path).unwrap() == data);
}

/// The engine makes a file for each of a torrent's, chosen or not, and those stayed behind.
#[tokio::test(flavor = "multi_thread")]
async fn files_not_chosen_go_with_the_rest() {
    let dir = tmp("unticked");
    let pack = dir.join("seeder").join("pack");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::write(pack.join("a.bin"), vec![1u8; 100_000]).unwrap();
    std::fs::write(pack.join("b.bin"), vec![2u8; 100_000]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&pack).await;
    let id;
    let folder;
    {
        let m = quiet_manager(&dir);
        let mut req = from_peer(&dir, "t", &bytes, &hash, &peer);
        req.torrent.as_mut().unwrap().files = Some(vec![0]);
        id = m.add(req).unwrap();
        let it = finished(&m, id).await;
        assert_eq!(it.status, Status::Done);
        folder = it.path.clone();
        assert!(folder.join("b.bin").exists(), "the engine's own doing");
        assert!(m.flush());
    }
    let m = quiet_manager(&dir);
    m.remove(id, true);
    wait_for("the folder to go", || !folder.exists()).await;
}

/// Files that weren't chosen are there only while the engine holds the torrent, and choosing one later, or
/// sharing it again, works as if they had never gone.
#[tokio::test(flavor = "multi_thread")]
async fn empty_files_go_once_the_torrent_is_finished_and_not_shared() {
    let dir = tmp("empties");
    let pack = dir.join("seeder").join("pack");
    std::fs::create_dir_all(pack.join("extra/deep")).unwrap();
    // Whole pieces each, so that no file has a part of another's piece.
    let size = 4 * 16384;
    for (i, n) in ["a.bin", "b.bin", "extra/deep/c.bin"].iter().enumerate() {
        std::fs::write(pack.join(n), vec![i as u8 + 1; size]).unwrap();
    }
    let (bytes, hash, peer, _seeder) = seed(&pack).await;
    let m = quiet_manager(&dir);
    let index = |files: &[reidm_core::TorrentFile], n: &str| files.iter().position(|f| f.path.ends_with(n)).unwrap();
    let info = m.inspect_torrent(None, Some(bytes.clone())).await.unwrap();
    let (a, b) = (index(&info.files, "a.bin"), index(&info.files, "b.bin"));
    let mut req = from_peer(&dir, "t", &bytes, &hash, &peer);
    req.torrent.as_mut().unwrap().files = Some(vec![a]);
    let id = m.add(req).unwrap();
    let it = finished(&m, id).await;
    assert_eq!(it.status, Status::Done);
    let folder = it.path.clone();
    let gone = |n: &str| !folder.join(n).exists();
    wait_for("the empty files to go", || gone("b.bin") && gone("extra")).await;
    assert_eq!(std::fs::read(folder.join("a.bin")).unwrap(), vec![1u8; size]);

    // One of them after all.
    m.set_torrent_files(id, vec![a, b]).await.unwrap();
    assert_eq!(finished(&m, id).await.status, Status::Done);
    assert_eq!(std::fs::read(folder.join("b.bin")).unwrap(), vec![2u8; size], "it went into the file, not into one that is gone");
    assert_eq!(std::fs::read(folder.join("a.bin")).unwrap(), vec![1u8; size]);
    wait_for("the other empty one to go", || gone("extra")).await;

    // Shared, the engine needs its files; and then no more.
    m.set_seeding(id, true).await.unwrap();
    assert!(m.get(id).unwrap().torrent.unwrap().seeding);
    m.set_seeding(id, false).await.unwrap();
    assert!(gone("extra") && !gone("a.bin") && !gone("b.bin"));
    // A file of the user's that turned up under such a name isn't touched.
    std::fs::create_dir_all(folder.join("extra/deep")).unwrap();
    std::fs::write(folder.join("extra/deep/c.bin"), b"mine").unwrap();
    m.set_seeding(id, true).await.unwrap();
    m.set_seeding(id, false).await.unwrap();
    assert_eq!(std::fs::read(folder.join("extra/deep/c.bin")).unwrap(), b"mine");
    m.remove(id, true);
    wait_for("the folder to go", || !folder.exists()).await;
}

/// The same torrent, marked as private.
fn made_private(bytes: &[u8]) -> (Vec<u8>, String) {
    // `private` sorts last in the description, which is itself last in the file.
    let mut b = bytes.to_vec();
    assert!(b.ends_with(b"ee"));
    b.splice(b.len() - 2..b.len() - 2, *b"7:privatei1e");
    let hash = librqbit::torrent_from_bytes(&b).unwrap().info_hash.as_string();
    (b, hash)
}

#[tokio::test(flavor = "multi_thread")]
async fn extra_trackers_hear_of_new_torrents_but_never_of_a_private_one() {
    let dir = tmp("trackers");
    let what = dir.join("seed").join("file.bin");
    std::fs::create_dir_all(what.parent().unwrap()).unwrap();
    std::fs::write(&what, vec![3u8; 50_000]).unwrap();
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
    let make = |name: &str, tracker: Vec<String>| CreateTorrentOptions { name: Some(Box::leak(name.to_string().into_boxed_str())), trackers: tracker, piece_length: Some(16384) };

    // Two trackers: the settings', and the torrents' own. Each keeps who asked.
    let tracker = || {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                log.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n]));
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 27\r\nConnection: close\r\n\r\nd8:intervali60e5:peers0:e  ");
            }
        });
        (format!("http://127.0.0.1:{port}/announce"), asked)
    };
    let ((extra, extra_asked), (own, own_asked)) = (tracker(), tracker());
    let m = quiet_manager(&dir);
    assert!(m.update_settings(SettingsPatch { torrent_trackers: Some(vec!["tracker.example".into()]), ..Default::default() }).is_err());
    m.update_settings(SettingsPatch { torrent_trackers: Some(vec![extra.clone(), "  ".into()]), torrent_dir: Some(dir.join("shared")), ..Default::default() }).unwrap();

    let created = librqbit::create_torrent(&what, make("Open.mkv", vec![own.clone()]), &spawner).await.unwrap();
    let open = created.as_bytes().unwrap().to_vec();
    let created = librqbit::create_torrent(&what, make("Secret.mkv", vec![own.clone()]), &spawner).await.unwrap();
    let (secret, _) = made_private(created.as_bytes().unwrap().as_ref());
    let id = m.add_torrent_file(&secret, None, vec![], None, Default::default()).unwrap().id;
    m.add_torrent_file(&open, None, vec![], None, Default::default()).unwrap();
    // The private one first, so that it has had its time when the other has been heard of.
    let count = |a: &std::sync::Mutex<String>| a.lock().unwrap().matches("info_hash=").count();
    wait_for("both at their own tracker", || count(&own_asked) >= 2).await;
    wait_for("the open one at the extra tracker", || count(&extra_asked) >= 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let hashes = |a: &std::sync::Mutex<String>| {
        let text = a.lock().unwrap().clone();
        text.split("info_hash=").skip(1).map(|t| t.split(['&', ' ']).next().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!((hashes(&own_asked).len(), hashes(&extra_asked).len()), (2, 1));
    // And where they go: the torrents' folder, by type inside.
    assert_eq!(m.get(id).unwrap().path.parent().unwrap(), dir.join("shared").join("Video"));
    m.update_settings(SettingsPatch { sort_by_category: Some(false), ..Default::default() }).unwrap();
    assert_eq!(m.settings().torrent_folder_for("x.mkv"), dir.join("shared"));
    m.update_settings(SettingsPatch { torrent_dir: Some(PathBuf::new()), ..Default::default() }).unwrap();
    assert_eq!(m.settings().torrent_folder_for("x.mkv"), m.settings().default_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn switched_off_nothing_listens_and_torrents_are_refused_until_it_is_on_again() {
    let dir = tmp("switch");
    let what = dir.join("seed").join("file.bin");
    std::fs::create_dir_all(what.parent().unwrap()).unwrap();
    std::fs::write(&what, vec![9u8; 3 << 20]).unwrap();
    let (bytes, hash, peer, _seeder) = seed(&what).await;
    let m = quiet_manager(&dir);
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    m.update_settings(SettingsPatch { torrent_port: Some(port), seed_ratio: Some(-1.0), ..Default::default() }).unwrap();
    let id = m.add(from_peer(&dir, "a", &bytes, &hash, &peer)).unwrap();
    assert_eq!(finished(&m, id).await.status, Status::Done);
    let listens = || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
    assert!(listens() && m.get(id).unwrap().torrent.unwrap().seeding);
    // One that is still looking for somebody.
    let waiting = m.add(Request { url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&x.pe=127.0.0.1:9".into(), ..Default::default() }).unwrap();
    wait_for("the other to start", || m.get(waiting).unwrap().status == Status::Running).await;

    m.update_settings(SettingsPatch { torrents: Some(false), ..Default::default() }).unwrap();
    wait_for("the port to close", || !listens()).await;
    wait_for("the other to stop", || m.get(waiting).unwrap().status == Status::Paused).await;
    assert!(!m.get(id).unwrap().torrent.unwrap().seeding);
    for e in [
        m.add(Request { url: "magnet:?xt=urn:btih:1123456789abcdef0123456789abcdef01234567".into(), ..Default::default() }).unwrap_err(),
        m.add_torrent_file(&bytes, None, vec![], None, Default::default()).unwrap_err(),
        m.inspect_torrent(None, Some(bytes.clone())).await.unwrap_err(),
        m.set_seeding(id, true).await.unwrap_err(),
    ] {
        assert!(e.to_string().contains("switched off"), "{e:#}");
    }
    m.resume(waiting).unwrap();
    wait_for("resuming it to say why not", || matches!(&m.get(waiting).unwrap().status, Status::Failed(e) if e.contains("switched off"))).await;
    assert!(!listens());

    m.update_settings(SettingsPatch { torrents: Some(true), ..Default::default() }).unwrap();
    m.set_seeding(id, true).await.unwrap();
    // Shared already, by the start of the engine or the call before: asking again is no error, also
    // once the engine has looked at the files and runs it.
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        m.set_seeding(id, true).await.unwrap();
    }
    assert!(listens() && m.get(id).unwrap().torrent.unwrap().seeding);
}
