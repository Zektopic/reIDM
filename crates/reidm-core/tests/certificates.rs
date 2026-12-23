//! Whose certificates reIDM trusts: the web's, and those this computer was told to trust, as
//! browsers do. A security program or a company that checks connections depends on the second.
//!
//! One test, alone in its program: it sets the variable that says where the system's are.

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
    let cert = CertificateDer::from(&include_bytes!("common/tls/localhost.crt.der")[..]);
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(&include_bytes!("common/tls/localhost.key.der")[..]));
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
    let cfg = config();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.clone()).unwrap(), s);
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
