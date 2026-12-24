//! After a restart, what was running or waiting goes on by itself; what the user paused doesn't.

#[path = "common/http_server.rs"]
mod http_server;

use http_server::{http, reply, Http};
use reidm_core::{schedule::Schedule, AddOptions, Manager, QueueDef, Request, SettingsPatch, Status};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("reidm-carry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("dl")).unwrap();
    Dir(d)
}

fn body(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// Serves `data` slowly until told to hurry.
fn slow(data: &[u8], hurry: &Arc<AtomicBool>) -> Http {
    let (data, hurry) = (data.to_vec(), hurry.clone());
    http(move |a, _, s| {
        let (from, to) = a.range().map_or((0, data.len() - 1), |(f, t)| (f, t.unwrap_or(usize::MAX).min(data.len() - 1)));
        if to == from {
            return reply(s, "206 Partial Content", &format!("Content-Range: bytes {from}-{to}/{}\r\n", data.len()), &data[from..=to]);
        }
        let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len(), to + 1 - from).as_bytes());
        for c in data[from..=to].chunks(16 << 10) {
            if s.write_all(c).is_err() {
                return;
            }
            if !hurry.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    })
}

/// One run of the service: everything it does ends with it, as when its process does.
fn run<T>(d: &Path, f: impl FnOnce(&Manager) -> T) -> T {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let out = {
        let _in = rt.enter();
        f(&Manager::open(&d.join("state"), d.join("dl"), 2).unwrap())
    };
    rt.shutdown_timeout(Duration::from_secs(5));
    out
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// The address of a server that takes connections and never says anything.
fn silent() -> String {
    let l = Box::leak(Box::new(std::net::TcpListener::bind("127.0.0.1:0").unwrap()));
    format!("http://{}", l.local_addr().unwrap())
}

fn state(m: &Manager, id: u64) -> Status {
    m.get(id).unwrap().status
}

const LATER: AddOptions = AddOptions { later: true, refuse_html: false, queue: None, expect_size: None, within_ms: None, if_exists: None };

#[test]
fn what_was_running_or_waiting_carries_on_and_what_was_paused_does_not() {
    let (data, hurry) = (body(12 << 20), Arc::new(AtomicBool::new(false)));
    let srv = slow(&data, &hurry);
    let d = dir("on");
    let add = |m: &Manager, n: &str| m.add(Request { url: srv.url(n), ..Default::default() }).unwrap();
    let (running, waiting, paused) = run(&d.0, |m| {
        m.update_settings(SettingsPatch { max_concurrent: Some(1), sort_by_category: Some(false), ..Default::default() }).unwrap();
        let running = add(m, "/a.bin");
        until("it runs", || m.get(running).unwrap().downloaded > 300_000);
        let (waiting, paused) = (add(m, "/b.bin"), add(m, "/c.bin"));
        m.pause(paused);
        // Long enough for a checkpoint, so that there is something to carry on with.
        std::thread::sleep(Duration::from_secs(4));
        assert!(m.flush());
        (running, waiting, paused)
    });
    // Opened by something that isn't the service: nothing starts.
    run(&d.0, |m| {
        assert_eq!((state(m, running), state(m, waiting)), (Status::Paused, Status::Paused));
        assert!(m.get(running).unwrap().downloaded > 0);
    });
    let asked = srv.count();
    hurry.store(true, Ordering::SeqCst);
    run(&d.0, |m| {
        assert_eq!(m.carry_on(), 2);
        // Started, and stopped again before anything could run: they are still to be carried on.
        assert!(m.flush());
    });
    run(&d.0, |m| {
        assert_eq!(m.carry_on(), 2);
        m.spawn_scheduler();
        until("both finish", || state(m, running) == Status::Done && state(m, waiting) == Status::Done);
        assert_eq!(state(m, paused), Status::Paused);
        for id in [running, waiting] {
            assert!(std::fs::read(m.get(id).unwrap().path).unwrap() == data);
        }
    });
    assert!(srv.asked.lock().unwrap()[asked..].iter().any(|a| a.path == "/a.bin" && a.range().is_some_and(|(from, _)| from > 0)), "it went on from where it was");
}

#[test]
fn nothing_carries_on_when_the_setting_is_off() {
    let d = dir("off");
    let id = run(&d.0, |m| {
        m.update_settings(SettingsPatch { continue_at_start: Some(false), ..Default::default() }).unwrap();
        let id = m.add(Request { url: silent() + "/f.bin", ..Default::default() }).unwrap();
        until("it runs", || state(m, id) == Status::Running);
        assert!(m.flush());
        id
    });
    run(&d.0, |m| {
        assert_eq!(m.carry_on(), 0);
        assert_eq!(state(m, id), Status::Paused);
    });
}

#[test]
fn a_queue_keeps_to_its_hours() {
    let d = dir("queues");
    let at = |mins: i64| Some((chrono::Local::now() + chrono::Duration::minutes(mins)).format("%H:%M").to_string());
    let hours = |start, stop| Schedule { enabled: true, start, stop, days: vec![] };
    let q = |id, schedule| QueueDef { id, name: format!("Q{id}"), schedule, speed_limit: 0, max_concurrent: 0 };
    let ids = run(&d.0, |m| {
        let queues = vec![q(2, hours(at(-60), at(60))), q(3, hours(at(60), at(120))), q(4, Schedule::default())];
        m.update_settings(SettingsPatch { queues: Some(queues), max_concurrent: Some(1), ..Default::default() }).unwrap();
        let ids: Vec<u64> = [2, 3, 4]
            .iter()
            .map(|q| m.add_with(Request { url: format!("{}/{q}.bin", silent()), ..Default::default() }, AddOptions { queue: Some(*q), ..LATER }).unwrap().id)
            .collect();
        // Started by hand, all three.
        ids.iter().for_each(|id| m.resume(*id).unwrap());
        assert!(m.flush());
        ids
    });
    run(&d.0, |m| {
        assert_eq!(m.carry_on(), 2);
        let now: Vec<Status> = ids.iter().map(|id| state(m, *id)).collect();
        assert_eq!(now, [Status::Queued, Status::Paused, Status::Queued], "in its hours, outside them, and without any");
    });
}

#[test]
fn a_service_that_keeps_crashing_leaves_the_downloads_to_the_user() {
    let d = dir("crash");
    let id = run(&d.0, |m| {
        let id = m.add(Request { url: silent() + "/f.bin", ..Default::default() }).unwrap();
        assert!(m.flush());
        id
    });
    // Each run ends in a crash, with the download in line again. (The list is saved first: here,
    // unlike in a crash, the thread that saves it would outlive the run.)
    let starts = d.0.join("state").join("starts");
    for n in 0..3 {
        run(&d.0, |m| {
            assert_eq!(m.carry_on(), 1, "start {n}");
            let noted = std::fs::read(&starts).unwrap();
            assert!(m.flush());
            assert!(!starts.exists(), "a proper end");
            std::fs::write(&starts, noted).unwrap();
        });
    }
    run(&d.0, |m| {
        assert_eq!(m.carry_on(), 0);
        assert_eq!(state(m, id), Status::Paused);
        assert!(m.warnings().iter().any(|w| w.contains("Resume them one at a time")), "{:?}", m.warnings());
        // Resumed by the user, and reIDM stopped as it should be: all is well again.
        m.resume(id).unwrap();
        assert!(m.flush());
    });
    run(&d.0, |m| assert_eq!(m.carry_on(), 1));
}
