//! The host's way to the reIDM service: whether it runs, starting it, and the few requests the
//! other download managers' extensions need translated into.
//!
//! Everything goes over the service's local HTTP API, as it does for reIDM's own extension. The
//! `/ext/*` endpoints take a local process without a token, exactly as they take an extension;
//! `/api/*` needs the token the service publishes in its data folder, which only this user can
//! read — the same file the desktop window reads.

use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// What a translator may ask of the service. A trait so the translators can be tested against a
/// stand-in that records what they asked.
pub trait Service: Send + Sync {
    /// Does the service answer?
    fn running(&self) -> bool;
    /// Start the service if it isn't running. `Ok(true)` when this call started it.
    fn ensure(&self) -> Result<bool, String>;
    /// `GET /ext/ping`: the service's version and folders. `version` and `user_agent` name the
    /// extension and browser that asked, for the window's *Browser:* line.
    fn ping(&self, version: &str, user_agent: &str) -> Result<Value, String>;
    /// `POST /ext/add`. `Ok` with the service's answer when it took the download, `Err` with its
    /// explanation when it refused or did not answer in time.
    fn add(&self, body: &Value, timeout: Duration) -> Result<Value, String>;
    /// A `POST` to an `/api/*` path, with the token.
    fn api(&self, path: &str, body: &Value, timeout: Duration) -> Result<Value, String>;
    /// Bring reIDM's window up: the open one to the front, or a new one.
    fn show(&self) -> Result<(), String>;
}

/// The service on this computer.
pub struct Local {
    port: u16,
    data_dir: PathBuf,
}

impl Local {
    pub fn new() -> Local {
        Local { port: ui_port(), data_dir: data_dir() }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn token(&self) -> Option<String> {
        let s = std::fs::read_to_string(self.data_dir.join("api-token")).ok()?;
        Some(s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        // The service explains a refusal in the body: read it rather than an error code.
        .http_status_as_error(false)
        // The service is on this computer. The client would otherwise follow HTTP_PROXY and
        // ALL_PROXY, even for 127.0.0.1, and tell the proxy the token and every cookie.
        .proxy(None)
        .build()
        .new_agent()
}

/// The body of an answer: its JSON when it is any, else its text, so a refusal's explanation
/// reaches the user whichever form the service gave it in.
fn answer(status: u16, text: String) -> Result<Value, String> {
    let json: Option<Value> = serde_json::from_str(&text).ok();
    if (200..300).contains(&status) {
        return Ok(json.unwrap_or(Value::Null));
    }
    let why = json.as_ref().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| text.trim().to_string());
    Err(if why.is_empty() { format!("reIDM answered {status}") } else { why })
}

fn send(req: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, String> {
    match req {
        Ok(mut r) => {
            let status = r.status().as_u16();
            let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
            answer(status, text)
        }
        Err(ureq::Error::Timeout(_)) => Err("reIDM did not answer in time".into()),
        Err(e) => Err(format!("cannot reach reIDM: {e}")),
    }
}

impl Service for Local {
    fn running(&self) -> bool {
        port_open(self.port)
    }

    fn ensure(&self) -> Result<bool, String> {
        if crate::quit_until_opened(self.port) {
            return Err(crate::QUIT.into());
        }
        crate::ensure_daemon(self.port).map_err(|e| format!("{e:#}"))
    }

    fn ping(&self, version: &str, user_agent: &str) -> Result<Value, String> {
        let v: String = version.chars().take(32).collect();
        let r = agent(Duration::from_secs(3))
            .get(format!("{}/ext/ping", self.base()))
            .query("v", &v)
            .header("User-Agent", user_agent)
            .call();
        send(r)
    }

    fn add(&self, body: &Value, timeout: Duration) -> Result<Value, String> {
        send(agent(timeout).post(format!("{}/ext/add", self.base())).header("Content-Type", "application/json").send(body.to_string()))
    }

    fn api(&self, path: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
        // A service that has just started may not have written its token yet.
        let mut token = self.token();
        for _ in 0..20 {
            if token.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            token = self.token();
        }
        let token = token.ok_or("reIDM is running but its token file is missing; restart reIDM")?;
        send(agent(timeout).post(format!("{}{path}", self.base())).header("X-Reidm-Token", &token).header("Content-Type", "application/json").send(body.to_string()))
    }

    fn show(&self) -> Result<(), String> {
        // The service says whether a window is open; it brings that one to the front.
        let v = self.api("/api/window/show", &serde_json::json!({}), Duration::from_secs(3))?;
        if v["window"].as_bool() == Some(true) {
            return Ok(());
        }
        crate::spawn_window().map_err(|e| format!("{e:#}"))
    }
}

/// The service's API port; `REIDM_UI_PORT` moves it, as for the service itself.
pub fn ui_port() -> u16 {
    std::env::var("REIDM_UI_PORT").ok().and_then(|v| v.trim().parse().ok()).filter(|p| *p != 0).unwrap_or(61002)
}

/// The service's data folder, where it publishes its token. The same rule as the service's
/// (`reidm_core::default_data_dir`; a test keeps the two equal): `REIDM_DATA_DIR`, else the
/// system's application data folder.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("REIDM_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    // A portable copy's: `data` beside the programs, when a `portable` file is there.
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        if ["portable", "portable.txt"].iter().any(|n| dir.join(n).is_file()) {
            return dir.join("data");
        }
    }
    directories::ProjectDirs::from("com", "Zektopic", "reIDM").map(|d| d.data_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from(".reidm"))
}

pub fn port_open(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_folder_is_the_services() {
        // Only meaningful without an override; with one, both read the same variable.
        if std::env::var_os("REIDM_DATA_DIR").is_none() {
            assert_eq!(data_dir(), reidm_core::default_data_dir());
        }
    }

    #[test]
    fn the_token_never_goes_through_a_proxy() {
        // The environment is read when the client is made. The test runs itself again with a proxy
        // set there, rather than change the environment under the other tests.
        if std::env::var_os("REIDM_TEST_PROXY").is_none() {
            let ok = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "service::tests::the_token_never_goes_through_a_proxy"])
                .envs([("REIDM_TEST_PROXY", "1"), ("HTTP_PROXY", "http://127.0.0.1:9"), ("ALL_PROXY", "http://127.0.0.1:9")])
                .env_remove("NO_PROXY")
                .status()
                .unwrap()
                .success();
            assert!(ok, "requests to the service would go to the proxy");
            return;
        }
        assert!(agent(Duration::from_secs(1)).config().proxy().is_none());
    }

    #[test]
    fn a_refusal_carries_the_services_explanation() {
        assert_eq!(answer(200, r#"{"ok":true,"id":3}"#.into()).unwrap()["id"], 3);
        assert_eq!(answer(400, r#"{"ok":false,"error":"the address is a web page"}"#.into()).unwrap_err(), "the address is a web page");
        assert_eq!(answer(400, "invalid URL".into()).unwrap_err(), "invalid URL");
        assert_eq!(answer(500, String::new()).unwrap_err(), "reIDM answered 500");
    }
}
