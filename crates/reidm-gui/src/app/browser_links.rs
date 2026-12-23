//! *Links from the browser*: the links of a page that another download manager's extension sent
//! ("Download all links", a selection's links), to pick from before anything is downloaded.
//!
//! The service keeps each list with the cookies and referrer of every link; the window only
//! sees the links, and says which of them to download (`/api/offers`). Also here: coming forward
//! when something asks for the window (an extension's *Open*), which the status counts.

use super::*;
use serde::Deserialize;

/// One list, as `GET /api/offers` shows it.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct LinkList {
    id: u64,
    source: String,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    title: Option<String>,
    items: Vec<LinkItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinkItem {
    url: String,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

impl LinkItem {
    /// The name to show: the browser's, or the address's last part.
    fn name(&self) -> String {
        if let Some(f) = self.filename.as_deref().filter(|f| !f.is_empty()) {
            return f.to_string();
        }
        if self.url.starts_with("magnet:") {
            return self.text.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "magnet link".into());
        }
        let path = self.url.split(['?', '#']).next().unwrap_or("");
        let after_host = path.split_once("://").map(|(_, r)| r).unwrap_or(path).split_once('/').map(|(_, r)| r).unwrap_or("");
        match after_host.trim_end_matches('/').rsplit('/').next() {
            Some(last) if !last.is_empty() => percent_decode(last),
            // A site's front page: the address says more than an empty name.
            _ => self.url.clone(),
        }
    }

    /// The file type the address names, upper-case, if any.
    fn ext(&self) -> Option<String> {
        let path = self.url.split(['?', '#']).next().unwrap_or("");
        let last = path.rsplit('/').next()?;
        let (_, e) = last.rsplit_once('.')?;
        (!e.is_empty() && e.len() <= 16 && e.chars().all(|c| c.is_ascii_alphanumeric())).then(|| e.to_ascii_uppercase())
    }

    /// What it is, as the filter groups them.
    fn group(&self) -> Group {
        match self.kind.as_deref() {
            Some("image") => return Group::Pictures,
            Some("video" | "audio") => return Group::Media,
            _ => {}
        }
        if self.url.starts_with("magnet:") {
            return Group::Files;
        }
        match self.ext() {
            None => Group::Pages,
            Some(e) if PAGES.contains(&e.as_str()) => Group::Pages,
            Some(e) => match Category::of(&e) {
                Category::Video | Category::Music => Group::Media,
                Category::Images => Group::Pictures,
                _ => Group::Files,
            },
        }
    }
}

/// Addresses that end like these are web pages, not files.
const PAGES: [&str; 10] = ["HTML", "HTM", "PHP", "ASP", "ASPX", "JSP", "CGI", "SHTML", "XHTML", "PL"];

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Group {
    #[default]
    All,
    Files,
    Pictures,
    Media,
    Pages,
}

impl Group {
    const SHOWN: [(Group, &'static str); 5] = [(Group::All, "All"), (Group::Files, "Files"), (Group::Pictures, "Pictures"), (Group::Media, "Video and audio"), (Group::Pages, "Web pages")];
}

#[derive(Default)]
pub(super) struct BrowserLinks {
    lists: Vec<LinkList>,
    /// The ticks of the list on screen (the first).
    ticks: Vec<bool>,
    pick: crate::ticks::Ticks,
    filter: Group,
    /// The lists being fetched.
    loading: Option<Receiver<Result<Vec<LinkList>, String>>>,
    /// How many lists the service had when they were last fetched.
    known: usize,
    /// How many it had when the fetch on its way was started: `known` once that has worked.
    asked: usize,
    /// When a fetch last failed: it is tried again, but not on every frame.
    failed: Option<Instant>,
    /// A choice on its way to the service.
    sending: Option<Receiver<Result<String, String>>>,
    /// The service's `show` counter last seen; `None` until the first answer.
    shown: Option<u64>,
}

impl BrowserLinks {
    fn ticks_for(list: &LinkList) -> Vec<bool> {
        // Files ticked; pages, pictures and the rest are there to tick by hand.
        list.items.iter().map(|i| matches!(i.group(), Group::Files | Group::Media)).collect()
    }
}

impl App {
    /// Each frame: come forward when asked, and fetch the lists when there are new ones.
    pub(super) fn browser_links_logic(&mut self, ctx: &egui::Context) {
        if !self.snap.connected {
            return;
        }
        let s = &self.snap.service;
        let (show, offers) = (s.show, s.offers);
        if self.links.shown.is_some_and(|was| show > was) {
            self.show_window(ctx);
        }
        self.links.shown = Some(show);

        if let Some(rx) = &self.links.loading {
            match rx.try_recv() {
                Ok(Ok(lists)) => {
                    self.links.loading = None;
                    self.links.known = self.links.asked;
                    self.links.failed = None;
                    let first_changed = self.links.lists.first().map(|l| l.id) != lists.first().map(|l| l.id);
                    self.links.lists = lists;
                    if first_changed {
                        self.links.ticks = self.links.lists.first().map(BrowserLinks::ticks_for).unwrap_or_default();
                        self.links.filter = Group::All;
                        self.links.pick = Default::default();
                        if !self.links.lists.is_empty() {
                            self.show_window(ctx);
                        }
                    }
                }
                Ok(Err(e)) => {
                    self.links.loading = None;
                    self.links.failed = Some(Instant::now());
                    self.toast(format!("Could not read the links from the browser: {e}"));
                }
                Err(_) => {}
            }
        } else if offers != self.links.known && self.links.failed.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            self.links.asked = offers;
            let c = self.client.with_timeout(Duration::from_secs(20));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let r = c.get("/api/offers").and_then(|t| {
                    let v: serde_json::Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
                    serde_json::from_value::<Vec<LinkList>>(v["offers"].clone()).map_err(|e| e.to_string())
                });
                let _ = tx.send(r);
            });
            self.links.loading = Some(rx);
        }

        if let Some(rx) = &self.links.sending {
            if let Ok(r) = rx.try_recv() {
                self.links.sending = None;
                match r {
                    Ok(msg) => self.toast(msg),
                    Err(e) => self.toast(e),
                }
                // Read the lists again: the one acted on is gone.
                self.links.known = usize::MAX;
            }
        }
        if self.links.loading.is_some() || self.links.sending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// Send the choice for the list on screen: the ticked links now or later, or none of them.
    fn send_links(&mut self, choice: Option<bool>) {
        let Some(list) = self.links.lists.first().cloned() else { return };
        let picked: Vec<usize> = self.links.ticks.iter().enumerate().filter(|(_, t)| **t).map(|(i, _)| i).collect();
        let c = self.client.with_timeout(Duration::from_secs(300));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = match choice {
                None => c.request("DELETE", &format!("/api/offers/{}", list.id), None, &[]).and_then(|r| r.into_result()).map(|_| "Those links were dismissed.".to_string()),
                Some(later) => c
                    .post_json::<serde_json::Value>(&format!("/api/offers/{}/take", list.id), serde_json::json!({ "indices": picked, "later": later }))
                    .map(|v| {
                        let results = v["results"].as_array().cloned().unwrap_or_default();
                        let failed = results.iter().filter(|r| r["error"].is_string()).count();
                        let added = results.len() - failed;
                        let mut msg = if later { format!("{added} added to Download Later.") } else { format!("{added} downloads added.") };
                        if failed > 0 {
                            msg.push_str(&format!(" {failed} could not be added: {}", results.iter().find_map(|r| r["error"].as_str()).unwrap_or("")));
                        }
                        msg
                    }),
            };
            let _ = tx.send(r);
        });
        self.links.sending = Some(rx);
        // Off the screen at once; the next list, if any, follows.
        self.links.lists.remove(0);
        self.links.ticks = self.links.lists.first().map(BrowserLinks::ticks_for).unwrap_or_default();
        self.links.filter = Group::All;
        self.links.pick = Default::default();
    }

    pub(super) fn browser_links_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(list) = self.links.lists.first() else { return };
        let mut act: Option<Option<bool>> = None;
        let waiting = self.links.lists.len() - 1;
        let from = format!("Links from {}", list.source);
        let mut ticks = std::mem::take(&mut self.links.ticks);
        let mut filter = self.links.filter;
        let mut pick = std::mem::take(&mut self.links.pick);
        egui::Window::new("Links from the browser")
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(720.0, 480.0))
            .default_pos(ctx.content_rect().center() - Vec2::new(360.0, 250.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(&from).strong().color(p.text));
                if let Some(t) = list.title.as_deref().filter(|t| !t.is_empty()) {
                    label(ui, p, t);
                }
                if let Some(page) = &list.page {
                    label(ui, p, page);
                }
                label(ui, p, "Nothing is downloaded until you choose. Files are ticked; tick anything else you want.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (g, name) in Group::SHOWN {
                        let n = if g == Group::All { list.items.len() } else { list.items.iter().filter(|i| i.group() == g).count() };
                        if n > 0 || g == Group::All {
                            ui.selectable_value(&mut filter, g, format!("{name} ({n})"));
                        }
                    }
                });
                let shown: Vec<usize> = pick.shown(list.items.len(), |i| (list.items[i].name(), None)).iter().copied().filter(|i| filter == Group::All || list.items[*i].group() == filter).collect();
                ui.horizontal(|ui| {
                    if let Some(change) = pick.bar(ui) {
                        shown.iter().for_each(|&i| ticks[i] = change(ticks[i]));
                    }
                    let n = ticks.iter().filter(|t| **t).count();
                    label(ui, p, &format!("{n} of {} ticked", list.items.len()));
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(list_height(ui, 44.0)).auto_shrink([false, false]).show_rows(ui, 22.0, shown.len(), |ui, range| {
                    for &i in &shown[range] {
                        let it = &list.items[i];
                        ui.horizontal(|ui| {
                            let icon_rect = egui::Rect::from_min_size(ui.cursor().min, Vec2::splat(16.0));
                            icons::file_card(ui.painter(), icon_rect, Category::of(&it.ext().unwrap_or_default()), self.prefs.dark);
                            ui.add_space(20.0);
                            let hover = match it.text.as_deref().filter(|t| !t.is_empty()) {
                                Some(t) => format!("{}\n{t}", it.url),
                                None => it.url.clone(),
                            };
                            let name = it.name();
                            pick.tick(ui, &shown, (i, ticks[i]), RichText::new(&name).size(12.0).color(p.text), &name, |j, on| ticks[j] = on).on_hover_text(hover);
                        });
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    let any = ticks.iter().any(|t| *t);
                    if ui.add_enabled(any, egui::Button::new(tr("Download"))).clicked() {
                        act = Some(Some(false));
                    }
                    if ui.add_enabled(any, egui::Button::new(tr("Download later"))).clicked() {
                        act = Some(Some(true));
                    }
                    if ui.button(tr("Dismiss")).clicked() {
                        act = Some(None);
                    }
                    if waiting > 0 {
                        label(ui, p, &format!("{waiting} more lists waiting"));
                    }
                });
            });
        self.links.ticks = ticks;
        self.links.filter = filter;
        self.links.pick = pick;
        if let Some(choice) = act {
            self.send_links(choice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(url: &str, kind: Option<&str>) -> LinkItem {
        LinkItem { url: url.into(), filename: None, kind: kind.map(str::to_string), text: None }
    }

    #[test]
    fn links_are_grouped_and_only_files_ticked() {
        assert_eq!(item("https://h/a.zip", Some("link")).group(), Group::Files);
        assert_eq!(item("https://h/a.mp4?x=1", Some("link")).group(), Group::Media);
        assert_eq!(item("https://h/a.png", Some("image")).group(), Group::Pictures);
        assert_eq!(item("https://h/a.png", Some("link")).group(), Group::Pictures);
        assert_eq!(item("https://h/about.html", Some("link")).group(), Group::Pages);
        assert_eq!(item("https://h/news/", Some("link")).group(), Group::Pages);
        assert_eq!(item("magnet:?xt=urn:btih:abc", None).group(), Group::Files);
        let list = LinkList {
            id: 1,
            source: "Prism".into(),
            page: None,
            title: None,
            items: vec![item("https://h/a.zip", None), item("https://h/p.html", None), item("https://h/b.jpg", Some("image"))],
        };
        assert_eq!(BrowserLinks::ticks_for(&list), vec![true, false, false]);
    }

    #[test]
    fn names_come_from_the_address() {
        assert_eq!(item("https://h/dir/My%20File.zip?sig=1", None).name(), "My File.zip");
        assert_eq!(item("https://h/", None).name(), "https://h/");
        assert_eq!(item("https://h/100%", None).name(), "100%");
    }
}
