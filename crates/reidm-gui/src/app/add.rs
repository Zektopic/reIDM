//! *Add URL* and *Add batch download*.

use super::*;
use reidm_core::pages;

/// The qualities offered for a video, and what the service calls each ([`pages::media_for`]).
const QUALITIES: [(&str, Option<&str>); 9] = [
    ("Quality set in Options", None),
    ("Best", Some("best")),
    ("1080p", Some("1080")),
    ("720p", Some("720")),
    ("480p", Some("480")),
    ("360p", Some("360")),
    ("Sound only, MP3", Some("mp3")),
    ("Sound only, M4A", Some("m4a")),
    ("Its picture only", Some("picture")),
];

/// What to do about a file of the same name, and the service's word for it.
const EXISTS: [(&str, Option<&str>); 4] = [("As set in Options", None), ("Keep both", Some("number")), ("Replace it when this one is whole", Some("replace")), ("Skip this one", Some("skip"))];

/// What the dialog knows of the videos among its addresses.
#[derive(Clone, Default)]
struct Videos {
    /// The text the rest was worked out for, once for each change to it.
    text: String,
    found: usize,
    /// The address, when it is the only one and a playlist's.
    playlist: Option<String>,
    /// Unticked: what the addresses answer with is saved, a web page as a web page.
    as_pages: bool,
    /// Into [`QUALITIES`].
    quality: usize,
    /// Only the part between these times, for one video. As typed; empty for its beginning and its end.
    from: String,
    to: String,
    exact: bool,
    /// Its chapters too, as files of their own.
    chapters: bool,
}

impl Videos {
    fn of(text: &str) -> Videos {
        let urls = reidm_core::grabber::parse_url_list(text);
        let playlist = urls.first().filter(|_| urls.len() == 1).filter(|u| pages::playlist_id(u).is_some()).cloned();
        Videos { text: text.into(), found: urls.iter().filter(|u| pages::is_video_page(u) || pages::is_stream(u, None)).count(), playlist, ..Default::default() }
    }

    /// `media` for the service; null leaves a video to it, in the quality set in Options.
    fn media(&self) -> Result<serde_json::Value, String> {
        let part = self.part()?;
        Ok(match QUALITIES[self.quality].1 {
            _ if self.found == 0 => serde_json::Value::Null,
            _ if self.as_pages => false.into(),
            q if part.is_some() => serde_json::json!({ "quality": q, "part": part }),
            q if self.chapters && self.in_pieces() => serde_json::json!({ "quality": q, "chapters": true }),
            q => q.into(),
        })
    }

    /// Whether a part of it, or its chapters, can be asked for: of one video, not of its picture.
    fn in_pieces(&self) -> bool {
        self.found == 1 && !self.as_pages && QUALITIES[self.quality].1 != Some("picture")
    }

    fn part(&self) -> Result<Option<reidm_core::cut::Part>, String> {
        if !self.in_pieces() || self.chapters {
            return Ok(None);
        }
        reidm_core::cut::Part::typed(&self.from, &self.to, self.exact).map_err(|e| e.to_string())
    }

    /// Only a part of the one video there is, or its chapters with it.
    fn part_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::CollapsingHeader::new("Only a part of it, or its chapters").id_salt("add-part").show(ui, |ui| {
            ui.checkbox(&mut self.chapters, "Each chapter as a file too, in a folder beside the video").on_hover_text("Where the site gives chapters. Needs ffmpeg.");
            if self.chapters {
                return;
            }
            ui.horizontal(|ui| {
                ui.label("From");
                ui.add(egui::TextEdit::singleline(&mut self.from).hint_text("the beginning").desired_width(90.0));
                ui.label("to");
                ui.add(egui::TextEdit::singleline(&mut self.to).hint_text("the end").desired_width(90.0));
                ui.checkbox(&mut self.exact, "Exactly (slow)").on_hover_text("Makes the part anew, which keeps the processor busy. Otherwise it is taken as it is, and may begin some seconds early.");
            });
            match self.part() {
                Err(e) => {
                    ui.label(RichText::new(e).color(p.err).size(12.0));
                }
                Ok(_) => label(ui, p, "Such as 1:20 or 1:02:03. Without the subtitles beside it, and begun again if you stop it. Needs ffmpeg."),
            }
        });
    }
}

impl App {
    /// Under the addresses, when some are videos: whether to download those, and in what quality. True
    /// when the user would rather choose from the whole playlist.
    fn add_videos(ui: &mut egui::Ui, p: &Palette, v: &mut Videos, count: usize) -> bool {
        let mut playlist = false;
        if v.found > 0 {
            ui.horizontal(|ui| {
                let mut on = !v.as_pages;
                let what = if count == 1 { "This is a video: download it, not the web page".to_string() } else { format!("Download the videos ({} of the addresses), not their web pages", v.found) };
                ui.checkbox(&mut on, what);
                v.as_pages = !on;
                ui.add_enabled_ui(on, |ui| {
                    egui::ComboBox::from_id_salt("add-quality").selected_text(QUALITIES[v.quality].0).show_ui(ui, |ui| {
                        for (i, (name, _)) in QUALITIES.iter().enumerate() {
                            ui.selectable_value(&mut v.quality, i, *name);
                        }
                    });
                });
            });
            if count == 1 && v.in_pieces() {
                v.part_row(ui, p);
            }
        }
        if v.playlist.is_some() {
            ui.horizontal(|ui| {
                label(ui, p, if v.found > 0 { "It is part of a playlist." } else { "This is a playlist." });
                playlist = ui.button("Choose videos from the playlist…").clicked();
            });
        }
        playlist
    }

    pub(super) fn add_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.add.open {
            return;
        }
        let mut open = true;
        let mut submit: Option<bool> = None; // Some(later)
        // With named queues, Download later offers each of them.
        let named = self.named_queues();
        let last = self.prefs.later_queue;
        let mut into: Option<u32> = None;
        // Kept with the window's other state between frames, and forgotten with the addresses.
        let videos_id = egui::Id::unique("add-videos");
        let mut videos = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Videos>(videos_id)));
        if videos.text != self.add.urls {
            videos = Videos { quality: videos.quality, ..Videos::of(&self.add.urls) }; // the part was of another
        }
        let mut playlist = false;
        let dir = self.add.folder.dir.clone();
        let room = self.room_in(ctx, Some(&dir));
        window("Add a download").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(540.0);
            if self.add.outside.is_some() {
                ui.label(RichText::new("Sent by another program or a web page. Nothing is downloaded unless you start it here.").color(p.accent_fg));
                ui.add_space(4.0);
            }
            label(ui, p, "Addresses — one per line, so you can paste a whole batch");
            ui.add_sized(
                Vec2::new(520.0, 96.0),
                egui::TextEdit::multiline(&mut self.add.urls).hint_text("https://example.com/file.zip\nhttps://example.com/another.iso").desired_rows(4),
            );
            let count = self.add.count();
            if count > 1 {
                ui.label(RichText::new(format!("{count} URLs")).color(p.accent_fg).size(12.0));
            }
            playlist = Self::add_videos(ui, p, &mut videos, count);
            ui.add_space(6.0);
            label(ui, p, "Save as (single URL only)");
            ui.add_sized(Vec2::new(520.0, 26.0), egui::TextEdit::singleline(&mut self.add.name).hint_text("(leave blank to use the name from the server)"));
            ui.add_space(6.0);
            label(ui, p, tr("Save to"));
            if folder_row(ui, 380.0, &mut self.add.folder, &self.prefs.recent_dirs) {
                self.picker.open(ctx, PickFor::AddDir, Ask::Folder { start: self.add.folder.dir.clone() });
            }
            room_line(ui, p, room, 0);
            if self.vm.counts.checksums {
                ui.add_space(4.0);
                egui::CollapsingHeader::new("More options").id_salt("add-more").default_open(!self.add.checksum.is_empty()).show(ui, |ui| {
                    if count > 1 {
                        ui.checkbox(&mut self.add.same_file, "These are one file, on several servers").on_hover_text("It is downloaded from the first; the others are there for when that gives up. With a checksum it goes on where the first stopped, without one it starts again.");
                    }
                    let one = count <= 1 || self.add.same_file;
                    label(ui, p, "Expected checksum (one file only)");
                    ui.add_enabled(one, egui::TextEdit::singleline(&mut self.add.checksum).hint_text("sha256:9f86d0…  or just the hex").desired_width(500.0));
                    match crate::checksum::parse(&self.add.checksum) {
                        Err(e) => {
                            ui.label(RichText::new(e).color(p.err).size(12.0));
                        }
                        Ok(Some(c)) => label(ui, p, &format!("The finished file is checked against this {} checksum; a mismatch marks the download failed and keeps the file.", c.algo.label())),
                        Ok(None) => label(ui, p, "From the download page, if it gives one (MD5, SHA-1, SHA-256 or SHA-512)."),
                    }
                    if self.snap.service.settings.as_ref().is_some_and(|s| s.rest.contains_key("if_exists")) {
                        ui.horizontal(|ui| {
                            label(ui, p, "When a file of that name is there already");
                            egui::ComboBox::from_id_salt("add-exists").selected_text(EXISTS[self.add.if_exists].0).show_ui(ui, |ui| {
                                for (i, (name, _)) in EXISTS.iter().enumerate() {
                                    ui.selectable_value(&mut self.add.if_exists, i, *name);
                                }
                            });
                        });
                    }
                });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Import list…").clicked() {
                    self.import_from_file();
                }
                if ui.button("Batch with a pattern…").clicked() {
                    self.batch.folder = self.add.folder.clone();
                    self.open_batch();
                }
                label(ui, p, "or paste links — the clipboard is read when this opens");
            });
            ui.add_space(10.0);
            let works = crate::torrent::works(ui, self.add.outside);
            ui.horizontal(|ui| {
                if !works {
                    ui.disable();
                }
                if ui.add_sized(Vec2::new(150.0, 28.0), egui::Button::new(RichText::new(if count > 1 { tr("Start all") } else { tr("Start download") }).strong())).clicked() {
                    submit = Some(false);
                }
                if let Some(q) = later_buttons(ui, &named, last) {
                    (submit, into) = (Some(true), Some(q));
                }
                if ui.add_sized(Vec2::new(80.0, 28.0), egui::Button::new(tr("Cancel"))).clicked() {
                    self.add.open = false;
                }
            });
        });
        let media = videos.media();
        if playlist {
            let s = self.known_settings().unwrap_or_default();
            let dir = |n: &str| s.folders.dirs.get(n).filter(|_| s.folders.sort).cloned().unwrap_or_else(|| s.default_dir.clone());
            self.playlist.open_with(videos.playlist.clone(), dir("Video"), dir("Music"), s.video_name());
            self.add = AddState::default();
        }
        ctx.data_mut(|d| d.insert_temp(videos_id, videos));
        self.remember_queue(into);
        let media = match (media, submit) {
            (Ok(m), _) => m,
            (Err(e), Some(_)) => return self.toast(format!("The part of the video: {e}")),
            (Err(_), None) => serde_json::Value::Null,
        };
        if let Some(later) = submit {
            let urls = addresses(&self.add.urls);
            let dir = self.add.folder.chosen();
            if urls.is_empty() {
                self.toast("Enter an address first: http, https, ftp, a magnet link, or a torrent's info hash");
            } else if urls.len() == 1 || self.add.same_file {
                let name = Some(self.add.name.trim().to_string()).filter(|n| !n.is_empty());
                let checksum = match crate::checksum::parse(&self.add.checksum) {
                    Ok(c) => c.map(|c| c.json()),
                    Err(e) => return self.toast(format!("The expected checksum: {e}")),
                };
                let mut body = serde_json::json!({ "url": urls[0], "filename": name, "dir": dir, "later": later, "queue": into, "media": media, "mirrors": urls[1..], "if_exists": EXISTS[self.add.if_exists].1 });
                if let Some(c) = checksum {
                    body["checksum"] = c;
                }
                let typed = std::mem::take(&mut self.add);
                self.cmd.run(move |c| {
                    let r = c.post("/api/downloads", body);
                    reply(move |app: &mut App| match r {
                        Ok(_) => {
                            app.toast(if later { "Added to the scheduled queue" } else { "Download started" });
                            app.saved_into(dir);
                        }
                        Err(e) => {
                            app.toast(format!("Could not add it: {e}"));
                            app.add_again(typed);
                        }
                    })
                });
            } else {
                let typed = std::mem::take(&mut self.add);
                self.queue_batch(serde_json::json!({ "urls": urls, "dir": dir, "later": later, "queue": into, "media": media, "if_exists": EXISTS[typed.if_exists].1 }), later, Some(typed));
            }
        }
        if !open {
            self.add.open = false;
        }
    }

    /// Back to the dialog, as it was filled in, after the service refused it.
    pub(super) fn add_again(&mut self, typed: AddState) {
        if !self.add.open {
            self.add = AddState { open: true, ..typed };
        }
    }

    pub(super) fn batch_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.batch.open {
            return;
        }
        let preview = self.batch.expand();
        let dir = self.batch.folder.dir.clone();
        let room = self.room_in(ctx, Some(&dir));
        let mut open = true;
        let mut submit: Option<bool> = None;
        let (named, last) = (self.named_queues(), self.prefs.later_queue);
        let mut into = None;
        window("Add batch download").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(560.0);
            label(ui, p, "Address with an asterisk (*) where the number or letter goes");
            ui.add_sized(Vec2::new(540.0, 26.0), egui::TextEdit::singleline(&mut self.batch.pattern).hint_text("https://example.com/photos/img*.jpg"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                label(ui, p, "Replace * from");
                ui.add_sized(Vec2::new(70.0, 24.0), egui::TextEdit::singleline(&mut self.batch.from));
                label(ui, p, "to");
                ui.add_sized(Vec2::new(70.0, 24.0), egui::TextEdit::singleline(&mut self.batch.to));
                label(ui, p, "zero-pad to");
                ui.add(egui::DragValue::new(&mut self.batch.width).range(0..=8));
                label(ui, p, "digits");
            });
            label(ui, p, "Numbers (1 to 50) or letters (a to z). Zero-padding to 3 digits gives 001, 002 …");
            ui.add_space(8.0);
            match &preview {
                Ok(urls) if !urls.is_empty() => {
                    ui.label(RichText::new(format!("{} addresses", urls.len())).color(p.accent_fg));
                    ui.label(RichText::new(&urls[0]).size(12.0).color(p.text_dim));
                    if urls.len() > 2 {
                        ui.label(RichText::new("…").size(12.0).color(p.text_dim));
                    }
                    if urls.len() > 1 {
                        ui.label(RichText::new(urls.last().unwrap()).size(12.0).color(p.text_dim));
                    }
                }
                Ok(_) => {}
                Err(e) if !self.batch.pattern.is_empty() => {
                    ui.label(RichText::new(e).color(p.err).size(12.0));
                }
                Err(_) => {}
            }
            ui.add_space(6.0);
            label(ui, p, tr("Save to"));
            if folder_row(ui, 400.0, &mut self.batch.folder, &self.prefs.recent_dirs) {
                self.picker.open(ctx, PickFor::BatchDir, Ask::Folder { start: self.batch.folder.dir.clone() });
            }
            room_line(ui, p, room, 0);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = preview.as_ref().is_ok_and(|u| !u.is_empty());
                if ui.add_enabled(ok, egui::Button::new(RichText::new(tr("Start all")).strong())).clicked() {
                    submit = Some(false);
                }
                ui.add_enabled_ui(ok, |ui| {
                    if let Some(q) = later_buttons(ui, &named, last) {
                        (submit, into) = (Some(true), Some(q));
                    }
                });
                if ui.button(tr("Cancel")).clicked() {
                    self.batch.open = false;
                }
            });
        });
        if let (Some(later), Ok(urls)) = (submit, preview) {
            self.remember_queue(into);
            self.queue_urls(urls, later, into, self.batch.folder.chosen());
            self.batch = BatchState::default();
        }
        if !open {
            self.batch.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_tells_videos_from_files_and_says_what_to_do_with_them() {
        let one = Videos::of("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!((one.found, one.playlist.is_some(), one.media()), (1, false, Ok(serde_json::Value::Null)), "in the quality set in Options");
        assert_eq!(Videos { quality: 3, ..one.clone() }.media().unwrap(), "720");
        let part = Videos { from: "1:20".into(), ..one.clone() };
        assert_eq!(part.media().unwrap(), serde_json::json!({ "quality": null, "part": { "from": "1:20" } }));
        assert!(Videos { to: "1:10".into(), ..part.clone() }.media().is_err());
        assert_eq!(Videos { quality: 1, chapters: true, ..part.clone() }.media().unwrap(), serde_json::json!({ "quality": "best", "chapters": true }), "one or the other");
        assert_eq!(Videos { quality: QUALITIES.len() - 1, ..part.clone() }.media().unwrap(), "picture");
        assert_eq!(Videos { as_pages: true, quality: 3, ..part }.media().unwrap(), false);
        for (name, quality) in QUALITIES {
            let s: reidm_core::Settings = serde_json::from_value(serde_json::json!({ "default_dir": "/d", "connections": 8 })).unwrap();
            assert!(quality.is_none_or(|q| pages::media_for(q, &s).is_ok()), "{name}");
        }
        const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(addresses(&format!("# a list\nhttps://example.com/a.zip\n {HASH}\nMagnet:?xt=urn:btih:x\nsomething else {HASH}")), ["https://example.com/a.zip".to_string(), format!("magnet:?xt=urn:btih:{HASH}"), "Magnet:?xt=urn:btih:x".into()]);
        let some = Videos::of("https://example.com/a.zip\nhttps://cdn.example/master.m3u8\nhttps://vimeo.com/1234");
        assert_eq!(some.found, 2);
        assert_eq!(Videos { as_pages: true, ..Videos::of("https://example.com/a.zip") }.media().unwrap(), serde_json::Value::Null, "no video, nothing said");
        let from_list = Videos::of("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLabc");
        assert!(from_list.found == 1 && from_list.playlist.is_some());
    }
}
