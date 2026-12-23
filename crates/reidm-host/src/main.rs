//! Native-messaging host: for reIDM's own extension, and for other download managers'.
//!
//! Registered as `com.zektopic.reidm`, it starts reIDM when it is not running, so capturing a
//! browser download never depends on the user having opened reIDM first; reIDM's extension
//! talks to the service over its HTTP API and asks this host only `{"cmd":"launch"}` and
//! `{"cmd":"ping"}`.
//!
//! Registered under the names of Prism's, Mister Download Manager's and Awesome Downloader's
//! hosts (where those apps are not installed), it translates their extensions' messages into
//! requests to the reIDM service ([`compat`]).
//!
//! Chrome passes the calling extension's origin as the first argument and Firefox passes the
//! manifest's path and then the extension's ID; the caller decides which protocol is spoken, and
//! anyone else is refused.

mod compat;
mod service;

use anyhow::{bail, Context, Result};
use compat::Caller;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{stdin, stdout, AsyncReadExt, AsyncWriteExt};

/// Chrome caps browser->host messages at 4 GiB; refuse absurd sizes.
const MAX_IN: usize = 64 * 1024 * 1024;
/// Chrome caps host->browser messages at 1 MiB and stops a host that sends a bigger one.
const MAX_OUT: usize = 1024 * 1024;
/// Messages answered at once; more wait for one of them to finish. Prism's extension keeps one
/// connection open and may send a download while a slow video look-up is still running.
const AT_ONCE: usize = 8;

/// Start `reidm daemon` so that it outlives this host.
///
/// Both halves matter. On Windows, Chrome runs a native host inside a job object that kills
/// every process in it when the host exits, so the daemon must break away from that job. On
/// Unix, the browser may signal the host's process group, so the daemon gets its own.
fn spawn_daemon() -> Result<()> {
    spawn_beside(if cfg!(windows) { "reidm.exe" } else { "reidm" }, &["daemon"])
}

/// Open reIDM's window, which outlives this host the same way the service does.
pub(crate) fn spawn_window() -> Result<()> {
    spawn_beside(if cfg!(windows) { "reidm-gui.exe" } else { "reidm-gui" }, &[])
}

/// Start the program `name`, installed next to this one, detached from the browser.
fn spawn_beside(name: &str, args: &[&str]) -> Result<()> {
    let exe = std::env::current_exe()?.with_file_name(name);
    let mut c = std::process::Command::new(&exe);
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB | CREATE_NO_WINDOW
        const FLAGS: u32 = 0x0000_0008 | 0x0000_0200 | 0x0100_0000 | 0x0800_0000;
        if c.creation_flags(FLAGS).spawn().is_ok() {
            return Ok(());
        }
        // A job that forbids breakaway refuses the flag outright; better a program that lives as
        // long as the browser session than none at all.
        let mut c = std::process::Command::new(&exe);
        c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        c.creation_flags(0x0000_0008 | 0x0800_0000).spawn().with_context(|| format!("cannot start {}", exe.display()))?;
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    #[cfg(not(windows))]
    c.spawn().with_context(|| format!("cannot start {}", exe.display()))?;
    #[allow(unreachable_code)]
    Ok(())
}

/// Read one `u32 LE length + payload` frame; `None` when the browser closed the pipe.
async fn read_frame(inp: &mut tokio::io::Stdin) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    if inp.read_exact(&mut len).await.is_err() {
        return Ok(None);
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_IN {
        bail!("oversized native message ({n} bytes)");
    }
    let mut buf = vec![0u8; n];
    inp.read_exact(&mut buf).await?;
    Ok(Some(buf))
}

/// The frame for one answer. An answer over the browser's 1 MiB limit would end the connection
/// and every later message with it, so it is replaced by one saying so.
fn frame(reply: &serde_json::Value) -> Vec<u8> {
    let mut payload = reply.to_string().into_bytes();
    if payload.len() > MAX_OUT {
        eprintln!("reidm-host: an answer of {} bytes is over the browser's 1 MiB limit", payload.len());
        let mut short = serde_json::json!({ "ok": false, "error": "reIDM's answer was too large for the browser" });
        if let Some(id) = reply.get("id") {
            short["id"] = id.clone();
        }
        payload = short.to_string().into_bytes();
    }
    let mut out = (payload.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&payload);
    out
}

async fn write_frame(out: &mut tokio::io::Stdout, reply: &serde_json::Value) -> Result<()> {
    out.write_all(&frame(reply)).await?;
    out.flush().await?;
    Ok(())
}

/// `{"cmd":"launch"}` makes sure the daemon is up, then answers `{"ok":true}` (or
/// `{"ok":false,"error":…}`) and exits.
async fn launcher() -> Result<()> {
    let mut inp = stdin();
    let mut out = stdout();
    let port = service::ui_port();
    while let Some(buf) = read_frame(&mut inp).await? {
        let msg: serde_json::Value = serde_json::from_slice(&buf).unwrap_or_default();
        let reply = match msg["cmd"].as_str() {
            // Quit until its user opens it: a button they press to start it does that, a download
            // in the browser doesn't.
            Some("launch") if msg["by_hand"] != true && quit_until_opened(port) => serde_json::json!({ "ok": false, "quit": true, "error": QUIT }),
            Some("launch") => match tokio::task::spawn_blocking(move || ensure_daemon(port)).await? {
                Ok(started) => serde_json::json!({ "ok": true, "started": started, "version": env!("CARGO_PKG_VERSION") }),
                Err(e) => serde_json::json!({ "ok": false, "error": format!("{e:#}") }),
            },
            Some("ping") => serde_json::json!({ "ok": true, "running": service::port_open(port), "version": env!("CARGO_PKG_VERSION") }),
            _ => serde_json::json!({ "ok": false, "error": "unknown command" }),
        };
        write_frame(&mut out, &reply).await?;
    }
    Ok(())
}

/// Whether the user quit reIDM *until I open it*: the service leaves this file then, and removes it
/// when it starts (`NOT_UNTIL_OPENED` in the `reidm` crate).
pub(crate) fn quit_until_opened(port: u16) -> bool {
    service::data_dir().join("not-until-opened").exists() && !service::port_open(port)
}

pub(crate) const QUIT: &str = "reIDM was quit until you open it";

/// Start the daemon unless it answers on `port`. Returns whether it had to be started.
pub(crate) fn ensure_daemon(port: u16) -> Result<bool> {
    if service::port_open(port) {
        return Ok(false);
    }
    spawn_daemon()?;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(200));
        if service::port_open(port) {
            return Ok(true);
        }
    }
    bail!("reIDM was started but did not answer on port {port}")
}

/// Answer another download manager's extension, message by message, until the browser closes
/// the connection. Each message is answered on a thread of its own, so a slow one (a video's
/// qualities) never holds up a download; every answer is written whole, in turn.
async fn translator(caller: Caller) -> Result<()> {
    let svc: Arc<dyn service::Service> = Arc::new(service::Local::new());
    let (tx, mut rx) = tokio::sync::mpsc::channel::<serde_json::Value>(AT_ONCE);
    let writer = tokio::spawn(async move {
        let mut out = stdout();
        while let Some(reply) = rx.recv().await {
            if write_frame(&mut out, &reply).await.is_err() {
                break;
            }
        }
    });
    let slots = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    let mut inp = stdin();
    let mut running = Vec::new();
    while let Some(buf) = read_frame(&mut inp).await? {
        let permit = slots.clone().acquire_owned().await?;
        let (svc, tx) = (svc.clone(), tx.clone());
        running.push(tokio::task::spawn_blocking(move || {
            let reply = match serde_json::from_slice::<serde_json::Value>(&buf) {
                Ok(m) if m.is_object() => {
                    let mut reply = caller.answer(svc.as_ref(), &m);
                    // Prism's extension matches each answer to its question by `id`.
                    if let Some(id) = m.get("id").filter(|_| caller == Caller::Prism) {
                        reply["id"] = id.clone();
                    }
                    reply
                }
                _ => serde_json::json!({ "ok": false, "error": "a native message must be a JSON object" }),
            };
            let _ = tx.blocking_send(reply);
            drop(permit);
        }));
        running.retain(|t| !t.is_finished());
    }
    // The browser closed its side: the answers still being worked out are written all the same
    // (a one-off message's sender waits for exactly that), then the host ends.
    for t in running {
        let _ = t.await;
    }
    drop(tx);
    let _ = writer.await;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match compat::caller(&args) {
        Some(Caller::Reidm) => launcher().await,
        Some(other) => translator(other).await,
        // The browsers' manifests admit only these extensions, so this is someone running the
        // host by hand; starting the service is not something to hand out to anyone who asks.
        None => bail!("reidm-host is started by the browser for a download manager's extension, not by {:?}", args.first()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_too_large_for_the_browser_is_replaced_not_dropped() {
        let big = serde_json::json!({ "ok": true, "id": "x-1", "formats": "a".repeat(MAX_OUT + 10) });
        let f = frame(&big);
        let n = u32::from_le_bytes(f[..4].try_into().unwrap()) as usize;
        assert_eq!(n, f.len() - 4);
        let v: serde_json::Value = serde_json::from_slice(&f[4..]).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["id"], "x-1", "the extension can still match it to its question");
    }

    #[test]
    fn only_known_extensions_may_start_the_daemon() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(compat::caller(&args(&["chrome-extension://pgeonmdaagbiccimgojpafdjcipcfnlc/"])), Some(Caller::Reidm));
        assert_eq!(compat::caller(&args(&["/usr/lib/mozilla/native-messaging-hosts/com.zektopic.reidm.json", "reidm@zektopic.in"])), Some(Caller::Reidm));
        assert_eq!(compat::caller(&args(&["chrome-extension://xyz/"])), None);
        assert_eq!(compat::caller(&args(&[])), None);
    }
}
