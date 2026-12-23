//! A user name and password saved for a site reach that site and no other.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, ranged, reply, Http};
use reidm_core::{AddOptions, Item, Manager, Request, SettingsPatch, SignIn, Status};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager(name: &str) -> (Manager, Dir) {
    let d = std::env::temp_dir().join(format!("reidm-signin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = Manager::open(&d.join("state"), d.join("dl"), 4).unwrap();
    m.update_settings(SettingsPatch { retry_wait_secs: Some(1), retries: Some(1), ..Default::default() }).unwrap();
    (m, Dir(d))
}

async fn ended(m: &Manager, id: u64) -> Item {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let it = m.get(id).unwrap();
        if matches!(it.status, Status::Done | Status::Failed(_)) {
            return it;
        }
        assert!(Instant::now() < end, "{:?}", it.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn save(m: &Manager, srv: &Http, password: &str) {
    m.update_settings(SettingsPatch { sign_ins: Some(vec![SignIn { site: srv.url("/"), user: "me".into(), password: password.into() }]), ..Default::default() }).unwrap();
}

/// `me:s3cret`, as HTTP sends it.
const RIGHT: &str = "Basic bWU6czNjcmV0";

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_password_opens_its_site() {
    let data = vec![7; 3 << 20];
    let sent = data.clone();
    let srv = http(move |a, _, s| if a.header("authorization") == Some(RIGHT) { ranged(a, s, &sent) } else { reply(s, "401 Unauthorized", "WWW-Authenticate: Basic realm=\"nas\"\r\n", b"") });
    let (m, _d) = manager("right");
    let e = m.add_checked(Request { url: srv.url("/f.bin"), ..Default::default() }, AddOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("wants a user name and password") && e.contains("reidm sign-in"), "{e}");
    save(&m, &srv, "wrong");
    let id = m.add(Request { url: srv.url("/f.bin"), ..Default::default() }).unwrap();
    let it = ended(&m, id).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("wants a user name and password")), "{:?}", it.status);
    save(&m, &srv, "s3cret");
    m.resume(id).unwrap();
    let it = ended(&m, id).await;
    assert_eq!(it.status, Status::Done);
    assert!(std::fs::read(&it.path).unwrap() == data);
    assert_eq!(it.request.authorization, None, "it isn't copied into the list");
    assert!(!format!("{:?}", m.export_list(true)).contains("s3cret"));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_site_never_gets_it() {
    let other = http(|a, _, s| ranged(a, s, b"elsewhere"));
    let to = other.url("/f.bin");
    let srv = http(move |_, _, s| reply(s, "302 Found", &format!("Location: {to}\r\n"), b""));
    let (m, _d) = manager("redirect");
    save(&m, &srv, "s3cret");
    // Sent on by the site, and asked for directly.
    for url in [srv.url("/f.bin"), other.url("/g.bin")] {
        let id = m.add(Request { url, ..Default::default() }).unwrap();
        assert_eq!(ended(&m, id).await.status, Status::Done);
    }
    assert!(srv.asked.lock().unwrap().iter().all(|a| a.header("authorization") == Some(RIGHT)));
    let asked = other.asked.lock().unwrap();
    assert!(asked.len() >= 4 && asked.iter().all(|a| a.header("authorization").is_none()), "the other port is another site");
}
