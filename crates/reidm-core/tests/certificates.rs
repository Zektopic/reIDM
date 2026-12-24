//! Whose certificates reIDM trusts: the web's, and those this computer was told to trust, as
//! browsers do. A security program or a company that checks connections depends on the second.
//!
//! One program of its own: a test sets the variable that says where the system's are. The other
//! allows a certificate that no store has, so that it doesn't matter to it.

use reidm_core::{AddOptions, Manager, Request, SettingsPatch, SignIn, Status};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BODY: &[u8] = b"signed by an authority of the computer's own";

/// `localhost`, with a certificate of the test's own authority (`common/tls`, made with openssl,
/// valid for a hundred years).
fn config() -> Arc<rustls::ServerConfig> {
    with_cert(include_bytes!("common/tls/localhost.crt.der"), include_bytes!("common/tls/localhost.key.der"))
}

fn with_cert(cert: &'static [u8], key: &'static [u8]) -> Arc<rustls::ServerConfig> {
    let cert = CertificateDer::from(cert);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    #[allow(deprecated)] // as in reIDM itself
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
    Arc::new(cfg)
}

/// A server that speaks HTTPS and HTTP on one port: over the first it sends everybody on to the
/// second, where it keeps what it is told.
fn both(told: Arc<Mutex<Vec<String>>>) -> u16 {
    let cfg = config();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut first = [0; 1];
            let mut asked = [0; 2048];
            if s.peek(&mut first).is_ok() && first[0] == 0x16 {
                let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.clone()).unwrap(), s);
                let n = tls.read(&mut asked).unwrap_or(0);
                told.lock().unwrap().push(format!("https {}", String::from_utf8_lossy(&asked[..n])));
                let _ = tls.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/open\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
                tls.conn.send_close_notify();
                let _ = tls.flush();
            } else {
                let n = s.read(&mut asked).unwrap_or(0);
                told.lock().unwrap().push(format!("http {}", String::from_utf8_lossy(&asked[..n])));
                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    port
}

/// Serves [`BODY`] over HTTPS.
fn https() -> u16 {
    https_with(Arc::new(Mutex::new(config())))
}

fn https_with(cfg: Arc<Mutex<Arc<rustls::ServerConfig>>>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.lock().unwrap().clone()).unwrap(), s);
            let mut asked = [0; 2048];
            // Fails when the certificate is refused.
            if tls.read(&mut asked).is_ok() {
                let _ = tls.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", BODY.len()).as_bytes());
                let _ = tls.write_all(BODY);
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn an_authority_this_computer_trusts_is_trusted() {
    let d = std::env::temp_dir().join(format!("reidm-certs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let port = https();
    let ask = |host: &str| Request { url: format!("https://{host}:{port}/f.txt?key=SECRET"), ..Default::default() };

    let m = Manager::open(&d.join("before"), d.join("dl"), 2).unwrap();
    let e = m.add_checked(ask("localhost"), AddOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("the certificate of localhost was issued by somebody this computer doesn't know") && !e.contains("SECRET"), "{e}");

    // The system's store, as Linux has it; on the other systems it can't be set for a program.
    if cfg!(target_os = "linux") {
        std::env::set_var("SSL_CERT_FILE", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/tls/ca.pem"));
        let m = Manager::open(&d.join("after"), d.join("dl"), 2).unwrap();
        let id = m.add_checked(ask("localhost"), AddOptions::default()).await.unwrap().id;
        let end = Instant::now() + Duration::from_secs(20);
        while m.get(id).unwrap().status != Status::Done {
            assert!(Instant::now() < end, "{:?}", m.get(id).unwrap().status);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(std::fs::read(m.get(id).unwrap().path).unwrap(), BODY);
        // Trusted, but only for its own name.
        let e = m.add_checked(ask("127.0.0.1"), AddOptions::default()).await.unwrap_err().to_string();
        assert!(e.contains("the certificate of 127.0.0.1 is another site's"), "{e}");

        // A password given for https is not repeated in the open, whatever the site says.
        let told = Arc::default();
        let port = both(Arc::clone(&told));
        let sign_ins = vec![SignIn { site: format!("https://localhost:{port}"), user: "me".into(), password: "s3cret".into() }];
        m.update_settings(SettingsPatch { sign_ins: Some(sign_ins), ..Default::default() }).unwrap();
        assert!(m.add_checked(Request { url: format!("https://localhost:{port}/f"), ..Default::default() }, AddOptions::default()).await.is_err());
        let told = told.lock().unwrap().clone();
        let given = |t: &&String| t.to_ascii_lowercase().contains("authorization: basic");
        assert_eq!(told.iter().filter(given).count(), 1, "{told:?}");
        assert!(told.iter().filter(given).all(|t| t.starts_with("https ")), "{told:?}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_self_signed_certificate_is_allowed_for_one_server_until_it_changes() {
    let d = std::env::temp_dir().join(format!("reidm-selfsigned-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    // Two that sign for themselves, and for another name.
    let one = with_cert(include_bytes!("common/tls/self-one.crt.der"), include_bytes!("common/tls/self-one.key.der"));
    let two = with_cert(include_bytes!("common/tls/self-two.crt.der"), include_bytes!("common/tls/self-two.key.der"));
    let now = Arc::new(Mutex::new(one.clone()));
    let port = https_with(now.clone());
    let m = Manager::open(&d.join("data"), d.join("dl"), 1).unwrap();
    let url = |host: &str, n: u32| format!("https://{host}:{port}/{n}.txt");
    let ask = async |host: &str, n: u32| m.add_checked(Request { url: url(host, n), ..Default::default() }, AddOptions::default()).await.map(|o| o.id).map_err(|e| e.to_string());

    assert!(ask("127.0.0.1", 1).await.unwrap_err().contains("certificate of 127.0.0.1"));
    let seen = m.refused_certificate(&url("127.0.0.1", 1)).await.unwrap();
    assert_eq!((seen.host.as_str(), seen.sha256.len(), seen.changed), ("127.0.0.1", 64, false));
    let allow = |sha256: &str| m.update_settings(SettingsPatch { allowed_certificates: Some(vec![reidm_core::AllowedCertificate { host: "127.0.0.1".into(), sha256: sha256.into(), added: 0 }]), ..Default::default() });
    allow(&seen.sha256).unwrap();
    let id = ask("127.0.0.1", 1).await.unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while m.get(id).unwrap().status != Status::Done {
        assert!(Instant::now() < end, "{:?}", m.get(id).unwrap().status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(std::fs::read(m.get(id).unwrap().path).unwrap(), BODY);
    // The same certificate under another name isn't.
    assert!(ask("localhost", 2).await.unwrap_err().contains("certificate of localhost"));

    // The server has another one: refused, and said to be another.
    *now.lock().unwrap() = two;
    let e = ask("127.0.0.1", 3).await.unwrap_err();
    assert!(e.contains("not the one you allowed") && e.contains("somebody else"), "{e}");
    let new = m.refused_certificate(&url("127.0.0.1", 3)).await.unwrap();
    assert!(new.changed && new.sha256 != seen.sha256);
    allow(&new.sha256).unwrap();
    ask("127.0.0.1", 3).await.unwrap();
    assert!(m.refused_certificate(&url("127.0.0.1", 3)).await.unwrap_err().to_string().contains("nothing is wrong"));
    // The old one is no longer allowed; and forgotten, neither is the new.
    *now.lock().unwrap() = one;
    assert!(ask("127.0.0.1", 4).await.is_err());
    m.update_settings(SettingsPatch { allowed_certificates: Some(vec![]), ..Default::default() }).unwrap();
    assert!(!ask("127.0.0.1", 5).await.unwrap_err().contains("you allowed"));
    let _ = std::fs::remove_dir_all(&d);
}

/// An FTP server with one file, `/f.txt`, that speaks only after `AUTH TLS`, on both connections.
fn ftps(cfg: Arc<rustls::ServerConfig>, said: Arc<Mutex<Vec<String>>>) -> u16 {
    use std::io::{BufRead, BufReader};
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (cfg, said) = (cfg.clone(), said.clone());
            std::thread::spawn(move || -> std::io::Result<()> {
                let mut plain = s;
                plain.write_all(b"220 hello\r\n")?;
                let mut line = String::new();
                BufReader::with_capacity(1, plain.try_clone()?).read_line(&mut line)?;
                said.lock().unwrap().push(line.trim().to_string());
                plain.write_all(b"234 go on\r\n")?;
                let mut r = BufReader::new(rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.clone()).unwrap(), plain));
                let mut data: Option<TcpListener> = None;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line)? == 0 {
                        return Ok(());
                    }
                    said.lock().unwrap().push(line.trim().to_string());
                    let answer = match line.split_whitespace().next().unwrap_or_default() {
                        "USER" => "230 in".to_string(),
                        "SIZE" => format!("213 {}", BODY.len()),
                        "MDTM" => "213 20260101000000".into(),
                        "PASV" => {
                            let d = TcpListener::bind("127.0.0.1:0")?;
                            let p = d.local_addr()?.port();
                            data = Some(d);
                            format!("227 (127,0,0,1,{},{})", p >> 8, p & 255)
                        }
                        "RETR" => {
                            r.get_mut().write_all(b"150 sending\r\n")?;
                            let (c, _) = data.take().unwrap().accept()?;
                            let mut d = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.clone()).unwrap(), c);
                            d.write_all(BODY)?;
                            d.conn.send_close_notify();
                            d.flush()?;
                            "226 sent".into()
                        }
                        "REST" => "350 from there".into(),
                        _ => "200 fine".into(),
                    };
                    r.get_mut().write_all(format!("{answer}\r\n").as_bytes())?;
                }
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ftps_servers_own_certificate_can_be_allowed_too() {
    let d = std::env::temp_dir().join(format!("reidm-ftps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let said = Arc::new(Mutex::new(Vec::new()));
    let port = ftps(with_cert(include_bytes!("common/tls/self-one.crt.der"), include_bytes!("common/tls/self-one.key.der")), said.clone());
    let m = Manager::open(&d.join("data"), d.join("dl"), 1).unwrap();
    let url = format!("ftps://me:s3cret@127.0.0.1:{port}/f.txt");
    let ended = async |id: u64| {
        let end = Instant::now() + Duration::from_secs(20);
        while !matches!(m.get(id).unwrap().status, Status::Done | Status::Failed(_)) {
            assert!(Instant::now() < end, "{:?}", m.get(id).unwrap().status);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        m.get(id).unwrap()
    };
    let id = m.add(Request { url: url.clone(), ..Default::default() }).unwrap();
    let Status::Failed(why) = ended(id).await.status else { panic!("a certificate nobody vouches for was taken") };
    assert!(why.contains("the certificate of 127.0.0.1") && !why.contains("s3cret"), "{why}");
    assert!(!said.lock().unwrap().iter().any(|l| l.contains("USER") || l.contains("s3cret")), "it was signed in to: {said:?}");

    let seen = m.refused_certificate(&url).await.unwrap();
    let allow = |sha256: &str| m.update_settings(SettingsPatch { allowed_certificates: Some(vec![reidm_core::AllowedCertificate { host: "127.0.0.1".into(), sha256: sha256.into(), added: 0 }]), ..Default::default() });
    allow(&"0".repeat(64)).unwrap();
    assert!(m.refused_certificate(&url).await.unwrap().changed, "another one is allowed for it");
    allow(&seen.sha256).unwrap();
    m.resume(id).unwrap();
    let it = ended(id).await;
    assert_eq!(it.status, Status::Done);
    assert_eq!(std::fs::read(it.path).unwrap(), BODY);
    assert!(m.refused_certificate(&url).await.unwrap_err().to_string().contains("nothing is wrong"));
    assert!(m.refused_certificate(&url.replace("ftps", "ftp")).await.is_err());
    let _ = std::fs::remove_dir_all(&d);
}
