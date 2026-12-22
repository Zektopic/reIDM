//! AI models from Hugging Face, against a stand-in for the Hub on 127.0.0.1: its file list
//! (`/api/models/<org>/<name>/tree/<rev>`, in two pages), the files themselves, a gated model,
//! and the SHA-256 each large file is checked against.

use reidm_core::{Manager, Status};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Hub {
    files: Vec<(String, Vec<u8>)>,
    /// Requests seen, with their Authorization header.
    seen: Mutex<Vec<(String, Option<String>)>>,
    /// A file whose published SHA-256 is wrong.
    lie_about: Option<String>,
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn serve(h: Arc<Hub>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let h = h.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut s = s;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (mut auth, mut range) = (None, None);
                    loop {
                        let mut hl = String::new();
                        if r.read_line(&mut hl).unwrap_or(0) == 0 || hl == "\r\n" {
                            break;
                        }
                        let low = hl.to_ascii_lowercase();
                        if low.starts_with("authorization:") {
                            auth = Some(hl[14..].trim().to_string());
                        }
                        if low.starts_with("range:") {
                            range = Some(hl[6..].trim().to_string());
                        }
                    }
                    h.seen.lock().unwrap().push((path.clone(), auth.clone()));
                    let (status, ctype, body, extra): (&str, &str, Vec<u8>, String) = if path.starts_with("/api/models/org/gated/") {
                        ("401 Unauthorized", "application/json", b"{\"error\":\"gated\"}".to_vec(), String::new())
                    } else if path.starts_with("/api/models/org/model/tree/main") {
                        // Two pages: the Hub sends a `Link` to the next one.
                        let page2 = path.contains("cursor=2");
                        let chosen: Vec<&(String, Vec<u8>)> = h.files.iter().enumerate().filter(|(i, _)| (*i % 2 == 1) == page2).map(|(_, f)| f).collect();
                        let list: Vec<serde_json::Value> = chosen.iter().map(|(p, b)| {
                            let oid = if h.lie_about.as_deref() == Some(p.as_str()) { "0".repeat(64) } else { sha(b) };
                            serde_json::json!({ "type": "file", "path": p, "size": b.len(), "lfs": { "oid": oid, "size": b.len() } })
                        }).collect();
                        let mut l = serde_json::to_vec(&list).unwrap();
                        if !page2 {
                            l.push(b'\n');
                        }
                        let link = if page2 { String::new() } else { format!("Link: <http://127.0.0.1:{port}/api/models/org/model/tree/main?recursive=true&cursor=2>; rel=\"next\"\r\n") };
                        ("200 OK", "application/json", l, link)
                    } else if let Some(file) = path.strip_prefix("/org/model/resolve/main/") {
                        let name = percent_encoding::percent_decode_str(file).decode_utf8_lossy().into_owned();
                        match h.files.iter().find(|(p, _)| *p == name) {
                            Some((_, b)) => match range.as_deref().and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split_once('-')) {
                                Some((a, z)) => {
                                    let a: usize = a.parse().unwrap_or(0);
                                    let z: usize = z.parse().unwrap_or(b.len() - 1).min(b.len() - 1);
                                    let extra = format!("Content-Range: bytes {a}-{z}/{}\r\nAccept-Ranges: bytes\r\nETag: \"v\"\r\n", b.len());
                                    let _ = write!(s, "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n{extra}\r\n", z - a + 1);
                                    let _ = s.write_all(&b[a..=z]);
                                    continue;
                                }
                                None => ("200 OK", "application/octet-stream", b.clone(), "Accept-Ranges: bytes\r\nETag: \"v\"\r\n".into()),
                            },
                            None => ("404 Not Found", "text/plain", b"no".to_vec(), String::new()),
                        }
                    } else {
                        ("404 Not Found", "text/plain", b"no".to_vec(), String::new())
                    };
                    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}\r\n", body.len());
                    let _ = s.write_all(&body);
                }
            });
        }
    });
    port
}

fn bytes(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(17).wrapping_add(seed)).collect()
}

fn manager(name: &str) -> (Manager, PathBuf) {
    let d = std::env::temp_dir().join(format!("reidm-hf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    (Manager::open(&d.join("state"), d.join("dl"), 4).unwrap(), d)
}

async fn all_done(m: &Manager, ids: &[u64]) -> Vec<reidm_core::Item> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let items: Vec<_> = ids.iter().map(|i| m.get(*i).unwrap()).collect();
        if items.iter().all(|i| matches!(i.status, Status::Done | Status::Failed(_))) {
            return items;
        }
        assert!(Instant::now() < end, "{:?}", items.iter().map(|i| &i.status).collect::<Vec<_>>());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_quantization_of_a_gguf_model_is_downloaded_and_checked() {
    let hub = Arc::new(Hub {
        files: vec![
            ("README.md".into(), b"card".to_vec()),
            ("model.Q8_0.gguf".into(), bytes(400_000, 8)),
            ("model.Q4_K_M.gguf".into(), bytes(300_000, 4)),
            ("model.Q2_K.gguf".into(), bytes(200_000, 2)),
        ],
        seen: Mutex::default(),
        lie_about: None,
    });
    let port = serve(hub.clone());
    let (m, d) = manager("gguf");
    let folder = d.join("models");
    let results = m.add_hf_model("https://huggingface.co/org/model", &[], Some(folder.clone()), Some(&format!("http://127.0.0.1:{port}")), Some("hf_secret"), false).await.unwrap();
    assert_eq!(results.len(), 1, "one quantization, found across both pages of the list: {results:?}");
    let id = results[0].1.as_ref().unwrap().id;
    let it = all_done(&m, &[id]).await.remove(0);
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(it.path, folder.join("org/model/model.Q4_K_M.gguf"));
    assert_eq!(std::fs::read(&it.path).unwrap(), bytes(300_000, 4));
    assert_eq!(it.checksum_ok, Some(true), "checked against the Hub's SHA-256");
    let seen = hub.seen.lock().unwrap();
    assert!(seen.iter().all(|(_, a)| a.as_deref() == Some("Bearer hf_secret")), "the token goes with every request to the Hub");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_doesnt_match_its_sha256_fails_and_a_gated_model_says_why() {
    let hub = Arc::new(Hub { files: vec![("config.json".into(), b"{}".to_vec()), ("w.safetensors".into(), bytes(250_000, 1)), ("w.bin".into(), bytes(250_000, 2))], seen: Mutex::default(), lie_about: Some("w.safetensors".into()) });
    let port = serve(hub.clone());
    let (m, d) = manager("sha");
    let endpoint = format!("http://127.0.0.1:{port}");
    let results = m.add_hf_model("org/model", &[], Some(d.join("models")), Some(&endpoint), None, false).await.unwrap();
    let names: Vec<String> = results.iter().map(|(u, _)| u.rsplit('/').next().unwrap().to_string()).collect();
    assert_eq!(names, ["config.json", "w.safetensors"], "safetensors before .bin, with the configuration");
    let ids: Vec<u64> = results.iter().map(|(_, r)| r.as_ref().unwrap().id).collect();
    let items = all_done(&m, &ids).await;
    let st = items.iter().find(|i| i.path.ends_with("w.safetensors")).unwrap();
    assert!(matches!(st.status, Status::Failed(_)) && st.checksum_ok == Some(false), "a file that isn't what the Hub says fails: {:?}", st.status);
    let err = m.add_hf_model("org/gated", &[], None, Some(&endpoint), None, false).await.unwrap_err().to_string();
    assert!(err.contains("gated or private") && err.contains("HF_TOKEN"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_cannot_put_files_outside_the_models_folder() {
    let hub = Arc::new(Hub {
        files: vec![("../../evil/x.txt".into(), b"x".to_vec()), ("/abs/x.txt".into(), b"x".to_vec()), ("sub/ok.txt".into(), b"ok".to_vec())],
        seen: Mutex::default(),
        lie_about: None,
    });
    let port = serve(hub.clone());
    let (m, d) = manager("escape");
    let results = m.add_hf_model("org/model", &[], Some(d.join("models")), Some(&format!("http://127.0.0.1:{port}")), None, true).await.unwrap();
    let items = m.list();
    assert_eq!(items.len(), 1, "{:?}", items.iter().map(|i| &i.path).collect::<Vec<_>>());
    assert_eq!(items[0].path, d.join("models/org/model/sub/ok.txt"));
    let refused: Vec<String> = results.iter().filter_map(|(_, r)| r.as_ref().err().map(|e| e.to_string())).collect();
    assert_eq!(refused.len(), 2, "each is said: {results:?}");
    assert!(refused.iter().all(|e| e.contains("outside")), "{refused:?}");
}
