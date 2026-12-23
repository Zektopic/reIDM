//! One file on several servers: when one gives up, the next takes over.
//!
//! What two servers sent is put together only where a checksum of the whole file will show that it
//! is one file ([`Request::checksum`](crate::Request::checksum)); the size alone proves nothing, and
//! never does. Without a checksum another server means starting again from the first byte. That is
//! done at once when nothing has arrived yet. With part of the file here, it comes last: a reason that
//! may pass is waited out with the server it came from, and what is here is given up only when that
//! server won't give the rest.

use crate::{trouble, url_key, ChangedOnServer, Live, Manager, Plan, Request};
use std::collections::HashSet;
use std::sync::atomic::Ordering;

/// What a run has tried so far.
#[derive(Default)]
pub(crate) struct Tried {
    urls: HashSet<String>,
    /// Parts of two servers were put together.
    joined: bool,
    /// They didn't make the file: from now on, one server's only.
    apart: bool,
}

/// How many addresses a download has besides its own.
pub(crate) const MOST_MIRRORS: usize = 16;

impl Request {
    /// The same request for the file at `u`. What signs in at the old site is nobody else's
    /// business. (The page the link was on is still where it was, and many servers want to hear of
    /// it.)
    pub(crate) fn moved_to(&self, u: &url::Url) -> Request {
        let mut req = self.clone();
        let old = url::Url::parse(&req.url).ok();
        if !old.is_some_and(|o| o.host_str() == u.host_str() && (o.scheme() == u.scheme() || u.scheme() == "https")) {
            req.hide_secrets();
        }
        req.url = u.to_string();
        req
    }

    /// Keep the mirrors that can be one, each once and not the address itself.
    pub(crate) fn tidy_mirrors(&mut self) {
        let mut seen: HashSet<String> = url::Url::parse(&self.url).iter().map(url_key).collect();
        let web = |u: &url::Url| matches!(u.scheme(), "http" | "https");
        let single = self.media.is_none() && self.torrent.is_none() && self.url.starts_with("http");
        self.mirrors.retain(|m| single && url::Url::parse(m.trim()).is_ok_and(|u| web(&u) && seen.insert(url_key(&u))));
        self.mirrors.truncate(MOST_MIRRORS);
    }
}

impl Manager {
    /// Download `id`'s run has failed with `e`: point it at the next of its mirrors that has the
    /// file, for the run to go on. False when there is none, or another server is no answer to `e`.
    pub(crate) async fn on_to_mirror(&self, id: u64, live: &Live, e: &anyhow::Error, tried: &mut Tried) -> bool {
        // A drive that is full or gone is so whatever the server.
        if e.downcast_ref::<std::io::Error>().is_some() {
            return false;
        }
        let Some(it) = self.get(id).filter(|i| !i.request.mirrors.is_empty()) else { return false };
        // All of the file is here, and it isn't the right one.
        let wrong = it.checksum_ok == Some(false);
        let some = it.segments.iter().any(|s| s.done > 0 || s.finished);
        // Each server's part may be good and the two not be of one file: then every server is worth
        // asking for the whole of it, the last one first.
        let again = wrong && std::mem::take(&mut tried.joined);
        if again {
            tried.urls.clear();
            tried.apart = true;
        }
        let proof = it.request.checksum.is_some() && !tried.apart && !wrong && !e.is::<ChangedOnServer>() && it.resumable;
        if some && !proof && !wrong && (trouble::may_pass(e) && self.next_try(id, e).is_some()) {
            return false;
        }
        // The failure stopped the run's other connections; from here on only the user stops it.
        if !live.cancel.go_on() {
            return false;
        }
        if !again {
            tried.urls.insert(it.request.url.clone());
        }
        for m in std::iter::once(&it.request.url).chain(&it.request.mirrors).filter(|m| !tried.urls.contains(*m)).cloned().collect::<Vec<_>>() {
            tried.urls.insert(m.clone());
            let Ok(u) = url::Url::parse(m.trim()) else { continue };
            let req = it.request.moved_to(&u);
            let host = u.host_str().unwrap_or_default();
            self.set_note(id, Some(&format!("trying another server, {host}")));
            let ask = self.asker(&req);
            let p = tokio::select! {
                p = self.probe(&ask) => p,
                _ = live.cancel.cancelled() => return false,
            };
            let p = match p {
                Ok(p) => p,
                Err(e) => {
                    tracing::info!("download {id}: the mirror {host} doesn't have it: {e:#}");
                    continue;
                }
            };
            // A page that says "not found" with a 200, or another file.
            let page = p.content_type.as_deref() == Some("text/html") && !it.path.extension().is_some_and(|x| x.to_string_lossy().to_ascii_lowercase().starts_with("htm"));
            let other = it.size.zip(p.size).is_some_and(|(a, b)| a != b);
            if page || (other && !e.is::<ChangedOnServer>()) {
                tracing::info!("download {id}: the mirror {host} has something else at that address");
                continue;
            }
            let join = some && proof && p.resumable && p.size.is_some() && p.size == it.size && p.encoding == it.encoding;
            // Without the proof, what is here can't go on from another server; it stays for its own
            // as long as nothing better is known, which now it is.
            let mut db = self.0.db.lock().unwrap();
            let Some(slot) = db.items.get_mut(&id) else { return false };
            if live.cancel.load(Ordering::SeqCst) {
                return false;
            }
            tracing::info!("download {id}: {e:#}; {} from {host}", if join { "going on" } else { "starting again" });
            let mut req = req;
            if p.agent.is_some() {
                req.user_agent = p.agent;
            }
            let old = std::mem::replace(&mut slot.request, req);
            let new = std::mem::replace(&mut slot.request.url, old.url.clone());
            slot.request.mirrors.retain(|x| *x != m);
            if old.url != new {
                slot.request.mirrors.push(old.url);
            }
            slot.note = None;
            tried.joined |= join;
            if join {
                // This server's names for the version, not the other's.
                slot.etag = p.etag;
                slot.last_modified = p.last_modified;
            } else {
                // The file in place, if there is one, is this download's own wrong one.
                slot.replace = slot.owns_its_file();
                slot.placed = false;
                slot.checksum_ok = None;
                slot.segments.clear();
                slot.downloaded = 0;
                slot.size = None;
                slot.etag = None;
                slot.last_modified = None;
                live.progress.store(0, Ordering::Relaxed);
            }
            *live.plan.lock().unwrap() = Plan::default();
            db.set_url(id, new);
            drop(db);
            self.save_now();
            return true;
        }
        self.set_note(id, None);
        false
    }
}
