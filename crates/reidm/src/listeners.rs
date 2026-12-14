//! The listeners beside the main API that settings switch on and off: aria2's JSON-RPC
//! ([`crate::aria2`]) and Click'n'Load ([`crate::cnl`]). Both are off by default, listen on
//! `127.0.0.1` only, and follow the settings at once: turned off, a listener stops answering on
//! every connection it has, not only new ones.

use reidm_core::{Manager, SettingsPatch};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

/// What an aria2 listener was started with: a change to any of it starts it again.
#[derive(Clone, PartialEq, Eq)]
struct Aria2Key {
    port: u16,
    secret: String,
    web_pages: bool,
}

struct Running {
    task: JoinHandle<()>,
    /// Cleared when the listener stops, for the connections it already has.
    alive: Arc<AtomicBool>,
}

impl Running {
    async fn stop(self) {
        self.alive.store(false, Ordering::SeqCst);
        self.task.abort();
        // Until the task is gone, its socket holds the port a restart wants.
        let _ = self.task.await;
    }
}

#[derive(Default)]
struct State {
    aria2: Option<(Aria2Key, Running)>,
    cnl: Option<Running>,
    /// Remote control, by its port and password hash.
    remote: Option<((u16, String), Running)>,
    errors: BTreeMap<&'static str, String>,
}

pub struct Listeners {
    mgr: Manager,
    offers: Arc<Mutex<crate::offers::Offers>>,
    state: tokio::sync::Mutex<State>,
    /// What the status reports, readable without waiting for a restart in progress.
    shown: Mutex<serde_json::Value>,
}

async fn bind(port: u16) -> Result<tokio::net::TcpListener, String> {
    tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            format!("port {port} is taken by another program (aria2 itself, or JDownloader?): close it or choose another port")
        } else {
            format!("cannot listen on 127.0.0.1:{port}: {e}")
        }
    })
}

/// Bind every IPv4 address: remote control answers the local network, and checks each peer.
async fn bind_all(port: u16) -> Result<tokio::net::TcpListener, String> {
    tokio::net::TcpListener::bind(("0.0.0.0", port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            format!("port {port} is taken by another program: close it or choose another port")
        } else {
            format!("cannot listen on port {port}: {e}")
        }
    })
}

/// The addresses this computer has on the local network, for "open http://…" on a phone: found
/// by asking the system which address it would send from (nothing is sent).
pub fn lan_addresses() -> Vec<std::net::IpAddr> {
    let mut out = Vec::new();
    for probe in ["192.168.0.1:9", "10.0.0.1:9", "172.16.0.1:9"] {
        if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if s.connect(probe).is_ok() {
                if let Ok(a) = s.local_addr() {
                    let ip = a.ip();
                    if crate::remote::local(ip) && !ip.is_loopback() && !ip.is_unspecified() && !out.contains(&ip) {
                        out.push(ip);
                    }
                }
            }
        }
    }
    out
}

fn serve_with_peers(l: tokio::net::TcpListener, router: axum::Router) -> JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(e) = axum::serve(l, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await {
            tracing::warn!("listener stopped: {e}");
        }
    })
}

fn serve(l: tokio::net::TcpListener, router: axum::Router) -> JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(e) = axum::serve(l, router).await {
            tracing::warn!("listener stopped: {e}");
        }
    })
}

impl Listeners {
    pub fn new(mgr: Manager, offers: Arc<Mutex<crate::offers::Offers>>) -> Arc<Listeners> {
        Arc::new(Listeners { mgr, offers, state: Default::default(), shown: Mutex::new(serde_json::json!({})) })
    }

    /// Bring the listeners in line with the settings: start, stop or restart each. Turning
    /// aria2 RPC on without a secret makes one.
    pub async fn apply(&self) {
        let mut s = self.mgr.settings();
        if s.aria2_rpc && s.aria2_secret.trim().len() < 16 {
            let secret = crate::web::random_hex(32);
            if let Err(e) = self.mgr.update_settings(SettingsPatch { aria2_secret: Some(secret), ..Default::default() }) {
                tracing::warn!("could not keep the new aria2 secret: {e:#}");
            }
            s = self.mgr.settings();
        }
        let mut st = self.state.lock().await;

        let want = s.aria2_rpc.then(|| Aria2Key { port: s.aria2_port, secret: s.aria2_secret.clone(), web_pages: s.aria2_web_pages });
        if st.aria2.as_ref().map(|(k, _)| k) != want.as_ref() {
            if let Some((_, r)) = st.aria2.take() {
                r.stop().await;
                tracing::info!("aria2 RPC stopped");
            }
            st.errors.remove("aria2");
            if let Some(k) = want {
                match bind(k.port).await {
                    Ok(l) => {
                        let alive = Arc::new(AtomicBool::new(true));
                        let a = crate::aria2::Aria2::new(self.mgr.clone(), k.port, k.secret.clone(), k.web_pages).with_alive(alive.clone());
                        let task = serve(l, crate::aria2::router(a));
                        tracing::info!("aria2 RPC answers on http://127.0.0.1:{}/jsonrpc", k.port);
                        st.aria2 = Some((k, Running { task, alive }));
                    }
                    Err(e) => {
                        tracing::warn!("aria2 RPC: {e}");
                        st.errors.insert("aria2", e);
                    }
                }
            }
        }

        if st.cnl.is_some() != s.click_n_load {
            if let Some(r) = st.cnl.take() {
                r.stop().await;
                tracing::info!("Click'n'Load stopped");
            }
            st.errors.remove("click_n_load");
            if s.click_n_load {
                match bind(crate::cnl::port()).await {
                    Ok(l) => {
                        let alive = Arc::new(AtomicBool::new(true));
                        let c = crate::cnl::Cnl { offers: self.offers.clone(), port: crate::cnl::port(), alive: alive.clone() };
                        st.cnl = Some(Running { task: serve(l, crate::cnl::router(c)), alive });
                        tracing::info!("Click'n'Load answers on 127.0.0.1:{}", crate::cnl::port());
                    }
                    Err(e) => {
                        tracing::warn!("Click'n'Load: {e}");
                        st.errors.insert("click_n_load", e);
                    }
                }
            }
        }

        let want = s.remote_access.then(|| (s.remote_port, s.remote_password_hash.clone()));
        if st.remote.as_ref().map(|(k, _)| k) != want.as_ref() {
            if let Some((_, r)) = st.remote.take() {
                r.stop().await;
                tracing::info!("remote control stopped");
            }
            st.errors.remove("remote");
            if let Some((port, hash)) = want {
                if hash.is_empty() {
                    st.errors.insert("remote", "no password is set: set one first".into());
                } else {
                    match bind_all(port).await {
                        Ok(l) => {
                            let alive = Arc::new(AtomicBool::new(true));
                            let r = crate::remote::Remote::new(self.mgr.clone(), hash.clone(), alive.clone());
                            st.remote = Some(((port, hash), Running { task: serve_with_peers(l, crate::remote::router(r)), alive }));
                            tracing::info!("remote control answers the local network on port {port}");
                        }
                        Err(e) => {
                            tracing::warn!("remote control: {e}");
                            st.errors.insert("remote", e);
                        }
                    }
                }
            }
        }

        let shown = serde_json::json!({
            "aria2": {
                "on": st.aria2.is_some(),
                "address": st.aria2.as_ref().map(|(k, _)| format!("http://127.0.0.1:{}/jsonrpc", k.port)),
                "error": st.errors.get("aria2"),
            },
            "click_n_load": {
                "on": st.cnl.is_some(),
                "error": st.errors.get("click_n_load"),
            },
            "remote": {
                "on": st.remote.is_some(),
                "addresses": st.remote.as_ref().map(|((port, _), _)| lan_addresses().into_iter().map(|ip| format!("http://{ip}:{port}/")).collect::<Vec<_>>()),
                "error": st.errors.get("remote"),
            },
        });
        *self.shown.lock().unwrap_or_else(|p| p.into_inner()) = shown;
    }

    /// Whether each listener answers, and why not when it should.
    pub fn status(&self) -> serde_json::Value {
        self.shown.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}
