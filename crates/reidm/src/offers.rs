//! Links waiting for the user to choose: a page's links that another download manager's
//! extension sent ("Download all links", a selection's links), shown in the window's *Links from
//! the browser* to pick from.
//!
//! They are not downloads yet. A page's links are mostly other pages, and nothing a web page
//! can trigger should start a download the user didn't choose; so they wait here, in memory,
//! until the window takes some of them or the user dismisses them. The cookies and referrer each
//! link came with stay here as well and never go to the window, which only shows the links.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many lists may wait at once; a new one past that pushes out the oldest.
pub const MAX_OFFERS: usize = 20;
/// The most links one list may hold.
pub const MAX_ITEMS: usize = 5000;
/// A list nobody looked at for this long is dropped: the cookies in it are not kept for ever.
pub const KEPT_FOR: Duration = Duration::from_secs(3600);

/// One link of a list, as the extension sent it.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct Item {
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub referer: Option<String>,
    #[serde(default)]
    pub cookie: Option<String>,
    /// `link`, `image`, `video` or `audio`, as the page had it.
    #[serde(default)]
    pub kind: Option<String>,
    /// The link's text or a picture's description.
    #[serde(default)]
    pub text: Option<String>,
}

/// A list as it arrives.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct New {
    /// Whose extension sent it ("Prism").
    pub source: String,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct Offer {
    pub id: u64,
    pub at: Instant,
    pub new: New,
}

impl Offer {
    /// The list as the window sees it: no cookies.
    pub fn public(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "source": self.new.source,
            "page": self.new.page,
            "title": self.new.title,
            "items": self.new.items.iter().map(|i| serde_json::json!({
                "url": i.url, "filename": i.filename, "kind": i.kind, "text": i.text,
            })).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Default)]
pub struct Offers {
    next: u64,
    lists: VecDeque<Offer>,
}

impl Offers {
    fn expire(&mut self) {
        self.lists.retain(|o| o.at.elapsed() < KEPT_FOR);
    }

    /// Keep a list. Refused when it is empty or too long; a list past [`MAX_OFFERS`] pushes the
    /// oldest out.
    pub fn add(&mut self, mut n: New) -> Result<u64, String> {
        n.items.retain(|i| !i.url.trim().is_empty());
        if n.items.is_empty() {
            return Err("no links to offer".into());
        }
        if n.items.len() > MAX_ITEMS {
            return Err(format!("{} links is more than one list may hold ({MAX_ITEMS})", n.items.len()));
        }
        self.expire();
        while self.lists.len() >= MAX_OFFERS {
            self.lists.pop_front();
        }
        self.next += 1;
        self.lists.push_back(Offer { id: self.next, at: Instant::now(), new: n });
        Ok(self.next)
    }

    /// The lists waiting, oldest first.
    pub fn list(&mut self) -> Vec<serde_json::Value> {
        self.expire();
        self.lists.iter().map(Offer::public).collect()
    }

    pub fn count(&mut self) -> usize {
        self.expire();
        self.lists.len()
    }

    /// Take list `id` away, with the links at `indices` (all of them for `None`), each with the
    /// user agent the list came with.
    pub fn take(&mut self, id: u64, indices: Option<&[usize]>) -> Option<(Vec<Item>, Option<String>)> {
        self.expire();
        let pos = self.lists.iter().position(|o| o.id == id)?;
        let o = self.lists.remove(pos)?;
        let items = match indices {
            None => o.new.items,
            Some(ix) => {
                let mut seen = std::collections::HashSet::new();
                ix.iter().filter(|i| seen.insert(**i)).filter_map(|i| o.new.items.get(*i).cloned()).collect()
            }
        };
        Some((items, o.new.user_agent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> New {
        New {
            source: "Prism".into(),
            items: (0..n).map(|i| Item { url: format!("https://h/{i}.zip"), cookie: Some("s=1".into()), ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_window_sees_the_links_but_not_their_cookies() {
        let mut o = Offers::default();
        let id = o.add(list(2)).unwrap();
        let shown = o.list();
        assert_eq!(shown[0]["id"], id);
        assert_eq!(shown[0]["items"][1]["url"], "https://h/1.zip");
        assert!(!shown[0].to_string().contains("s=1"));
        let (items, _) = o.take(id, Some(&[1, 1, 9])).unwrap();
        assert_eq!(items.len(), 1, "a repeated or unknown index adds nothing");
        assert_eq!(items[0].cookie.as_deref(), Some("s=1"));
        assert!(o.take(id, None).is_none(), "a list is taken once");
    }

    #[test]
    fn lists_are_bounded() {
        let mut o = Offers::default();
        assert!(o.add(list(0)).is_err());
        assert!(o.add(list(MAX_ITEMS + 1)).is_err());
        let first = o.add(list(1)).unwrap();
        for _ in 0..MAX_OFFERS {
            o.add(list(1)).unwrap();
        }
        assert_eq!(o.count(), MAX_OFFERS);
        assert!(o.take(first, None).is_none(), "the oldest made room");
    }
}
