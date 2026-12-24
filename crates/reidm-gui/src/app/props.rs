//! A download's Properties.

use super::*;

impl App {
    /// One download's details: addresses, sizes, its connections as a segment map, and its own
    /// speed limit. The window shows this as the download progress dialog.
    pub(super) fn props_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if let Some(st) = &mut self.props {
            // Under the algorithm it was asked for, not the one chosen since.
            if let Some((algo, Ok(r))) = st.verifying.as_ref().map(|(a, rx)| (*a, rx.try_recv())) {
                st.verifying = None;
                st.verified = Some((algo, r));
            }
        }
        let Some(st) = &self.props else { return };
        let id = st.id;
        // Shared, not cloned every frame: the row and the detail can both be long.
        let Some(it) = self.snap.item_arc(id) else {
            self.props = None;
            return;
        };
        // The list row is live; the full copy (segments, files) is at most a second old.
        let detail = st.detail.clone();
        let rate = self.snap.rates.get(&id).copied();
        let mut open = true;
        let mut apply_limit: Option<Option<u64>> = None;
        let mut cmd: Option<&'static str> = None;
        let mut refresh = false;
        let mut copy = false;
        let (mut limit_on, mut limit_kb) = (st.limit_on, st.limit_kb);
        let (mut algo, mut expected, verifying, verified) = (st.algo, st.expected.clone(), st.verifying.is_some(), st.verified.clone());
        let mut verify = false;
        let mut ticks = st.ticks.clone();
        let mut pick = st.pick.clone();
        let mut apply_files: Option<Vec<usize>> = None;
        let mut conn = st.conn.unwrap_or_else(|| it.max_connections.unwrap_or_else(|| self.known_settings().map_or(8, |s| s.connections)));
        let mut apply_conn: Option<Option<usize>> = None;
        let gone = self.files.known(id).filter(|_| it.status == Status::Done);
        let certificate = st.certificate.clone();
        let mut allow = None;
        let (mut password, mut remember) = (st.password.clone(), st.remember);
        let mut open_after = self.open_when_done.contains(&id);
        egui::Window::new(it.file_name())
            .id(egui::Id::unique("props"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - Vec2::new(280.0, 200.0))
            .show(ctx, |ui| {
                ui.set_min_width(560.0);
                egui::Grid::new("props-grid").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, k: &str, v: String| {
                        label(ui, p, k);
                        // Long values (an error, a path) are cut to fit; all of it on hover.
                        ui.add(egui::Label::new(RichText::new(&v).color(p.text)).truncate()).on_hover_text(v);
                        ui.end_row();
                    };
                    label(ui, p, "Address");
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(&it.request.url).color(p.text)).truncate());
                        if ui.small_button(tr("Copy")).clicked() {
                            copy = true;
                        }
                    });
                    ui.end_row();
                    if let Some(m) = detail.as_ref().map(|d| &d.request.mirrors).filter(|m| !m.is_empty()) {
                        row(ui, "Also at", m.join("   "));
                    }
                    if let Some(r) = &it.request.referer {
                        row(ui, "Referer", r.clone());
                    }
                    if let Some(ua) = detail.as_ref().and_then(|d| d.request.user_agent.clone()) {
                        row(ui, "Sent as", ua);
                    }
                    if it.torrent.is_none() && self.snap.service.settings.as_ref().is_some_and(|s| s.rest.contains_key("if_exists")) && !reidm_core::ftp::is_ftp(&it.request.url) {
                        label(ui, p, "Headers");
                        ui.horizontal(|ui| {
                            if ui.button("See and change…").on_hover_text("What the site is told: the page it came from, cookies, keys. They can be pasted from the browser's developer tools.").clicked() {
                                cmd = Some("headers");
                            }
                            if matches!(&it.status, Status::Failed(e) if e.contains("HTTP 401") || e.contains("HTTP 403")) {
                                label(ui, p, "The site refused it: those the browser sends may help.");
                            }
                        });
                        ui.end_row();
                    }
                    if let Some(m) = &it.request.media {
                        row(ui, "Fetched with", format!("yt-dlp, format {}", m.format));
                    }
                    match it.torrent.as_ref().and_then(|t| t.folder.as_ref()) {
                        Some(f) => row(ui, "Saved in", f.display().to_string()),
                        None => row(ui, "Saved to", it.path.display().to_string()),
                    }
                    let status = match &it.status {
                        Status::Failed(e) => format!("Error: {e}"),
                        Status::Done if gone.is_some() => tr("File missing").to_string(),
                        s => s.label().to_string(),
                    };
                    row(ui, "Status", status);
                    if let Some(g) = gone {
                        row(ui, "", g.why().to_string());
                    }
                    if let Some(said) = it.program_said.clone().filter(|_| it.status == Status::Done) {
                        row(ui, "Your program", said);
                    }
                    // The service says "the certificate of nas.lan …" where that is what stopped it.
                    if matches!(&it.status, Status::Failed(e) if e.contains("the certificate of ")) {
                        label(ui, p, "Certificate");
                        ui.vertical(|ui| match &certificate {
                            None => {
                                if ui.button("Look at it…").on_hover_text("For a server that you know: its certificate's fingerprint, and the choice to allow it").clicked() {
                                    cmd = Some("certificate");
                                }
                            }
                            Some(None) => {
                                ui.spinner();
                            }
                            Some(Some(Err(e))) => {
                                ui.label(RichText::new(e).color(p.err));
                            }
                            Some(Some(Ok(c))) => {
                                let (host, sum) = (c["host"].as_str().unwrap_or_default(), c["sha256"].as_str().unwrap_or_default());
                                if c["changed"] == true {
                                    ui.label(RichText::new(format!("You allowed another certificate for {host}. Unless it was renewed, somebody else may be answering in its place.")).color(p.err));
                                }
                                label(ui, p, &format!("The certificate of {host} {}. Its fingerprint (SHA-256):", c["why"].as_str().unwrap_or("is not right")));
                                let pairs: Vec<&str> = (0..sum.len() / 2).filter_map(|i| sum.get(i * 2..i * 2 + 2)).collect();
                                for line in pairs.chunks(16) {
                                    ui.monospace(line.join(":"));
                                }
                                label(ui, p, "Allow it only if it is your own server, or one whose fingerprint you can compare. It is allowed for this server and this certificate alone; Options › Network forgets it.");
                                if ui.button(format!("Allow this certificate for {host}")).clicked() {
                                    allow = Some(c.clone());
                                }
                            }
                        });
                        ui.end_row();
                    }
                    let size = match it.size {
                        Some(sz) => format!("{} ({} bytes)", size_human(sz), sz),
                        None => "Unknown — the server did not say".into(),
                    };
                    row(ui, "File size", size);
                    let got = match (it.size, it.fraction()) {
                        (Some(_), Some(f)) => format!("{} ({:.1}%)", size_human(it.downloaded), f * 100.0),
                        _ => size_human(it.downloaded),
                    };
                    row(ui, "Downloaded", got);
                    if it.status == Status::Running {
                        let r = rate.unwrap_or(0.0);
                        let left = it.size.filter(|s| *s > it.downloaded && r > 1.0).map(|s| eta_human((s - it.downloaded) as f64 / r)).unwrap_or_default();
                        row(ui, "Transfer rate", format!("{}   {}", rate_human(r), if left.is_empty() { String::new() } else { format!("time left {left}") }));
                    }
                    if let Some(t) = it.finished_at {
                        row(ui, "Completed", since_human(t, now_secs()));
                    }
                    if let Some(t) = it.server_date {
                        row(ui, "Server's date", date_full(t));
                    }
                    if let Some(t) = it.time_taken() {
                        row(ui, "Time taken", t);
                    }
                    // *Archive*: a finished archive's extraction, or the offer to extract it.
                    let archive = it.status == Status::Done && it.torrent.is_none() && it.request.media.is_none() && (reidm_core::extract::kind_of(&it.path).is_some() || reidm_core::extract::volume_of(&it.path).is_some());
                    if archive || it.extracted.is_some() {
                        label(ui, p, "Archive");
                        ui.vertical(|ui| match &it.extracted {
                            Some(reidm_core::extract::Extraction::Running) => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    label(ui, p, "extracting…");
                                });
                            }
                            Some(reidm_core::extract::Extraction::Done { folder, files, trashed }) => {
                                let then = if *trashed { ". The archive is in the Trash" } else { "" };
                                ui.label(RichText::new(format!("Extracted: {files} file(s) in {}{then}", folder.display())).color(p.ok));
                                ui.horizontal(|ui| {
                                    if ui.button("Open that folder").clicked() {
                                        open_external(&folder.to_string_lossy());
                                    }
                                    if !trashed && ui.button("Extract again").clicked() {
                                        cmd = Some("extract");
                                    }
                                });
                            }
                            Some(reidm_core::extract::Extraction::Failed { error }) => {
                                ui.label(RichText::new(format!("Not extracted: {error}")).color(p.err));
                                // Asked for only once it is known to be wanted.
                                if error.contains("password") {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::TextEdit::singleline(&mut password).password(true).hint_text("the archive's password").desired_width(180.0));
                                        ui.checkbox(&mut remember, "Save it for other archives");
                                    });
                                }
                                if ui.button("Try again").clicked() {
                                    cmd = Some("extract");
                                }
                            }
                            None => {
                                if ui.button(tr("Extract")).on_hover_text("Into a folder beside it, named after it. The archive is kept.").clicked() {
                                    cmd = Some("extract");
                                }
                            }
                        });
                        ui.end_row();
                    }
                    // *Integrity*: with a service that checks checksums, for a finished file.
                    if let (Some(ok), true) = (it.checksum_ok, it.status == Status::Done || it.checksum_ok == Some(Some(false))) {
                        label(ui, p, "Integrity");
                        ui.vertical(|ui| {
                            match ok {
                                Some(true) => {
                                    ui.label(RichText::new("Matches the checksum it was added with").color(p.ok));
                                }
                                Some(false) => {
                                    ui.label(RichText::new("Doesn't match the checksum it was added with. The file is kept: Resume checks it again without downloading (if the expected value was wrong), Restart downloads it again.").color(p.err));
                                }
                                None => label(ui, p, "No checksum was given when it was added."),
                            }
                            // The service computes it for a finished file, or one kept after a mismatch.
                            if it.status == Status::Done || ok == Some(false) {
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("props-algo").width(90.0).selected_text(algo.label()).show_ui(ui, |ui| {
                                        for a in crate::checksum::Algo::ALL {
                                            ui.selectable_value(&mut algo, a, a.label());
                                        }
                                    });
                                    if verifying {
                                        ui.spinner();
                                        label(ui, p, "reading the file…");
                                    } else if ui.button("Verify").on_hover_text("Compute the file's checksum now").clicked() {
                                        verify = true;
                                    }
                                    ui.add(egui::TextEdit::singleline(&mut expected).hint_text("expected value, to compare").desired_width(220.0));
                                });
                                if let Some((a, r)) = &verified {
                                    match r {
                                        Ok(v) => {
                                            ui.add(egui::Label::new(RichText::new(format!("{}: {v}", a.label())).monospace().size(12.0).color(p.text)).truncate()).on_hover_text(v);
                                            match crate::checksum::parse(&expected) {
                                                Ok(Some(want)) if want.algo == *a => {
                                                    if want.matches(v) {
                                                        ui.label(RichText::new("Matches the expected value").color(p.ok));
                                                    } else {
                                                        ui.label(RichText::new("Doesn't match the expected value").color(p.err));
                                                    }
                                                }
                                                Ok(Some(want)) => label(ui, p, &format!("The expected value is {}: choose it and Verify again", want.algo.label())),
                                                Ok(None) => {}
                                                Err(e) => {
                                                    ui.label(RichText::new(e).color(p.err).size(12.0));
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            ui.label(RichText::new(format!("Could not compute it: {e}")).color(p.err));
                                        }
                                    }
                                }
                            }
                        });
                        ui.end_row();
                    }
                    if let Some(t) = &it.torrent {
                        row(ui, "Torrent", format!("{} · info hash {}", t.name, t.info_hash));
                        row(ui, "Shared", format!("{} uploaded · ratio {:.2}{}", size_human(t.uploaded), it.ratio().unwrap_or(0.0), if it.seeding() { " · seeding" } else { "" }));
                        row(ui, "Peers", format!("{} connected", t.peers));
                        row(ui, "Resume capability", "Yes — a torrent carries on where it stopped".into());
                    } else if it.request.media.is_some() {
                        row(ui, "Resume capability", "Yes — yt-dlp carries on where it stopped".into());
                    } else {
                        row(ui, "Resume capability", if it.resumable { "Yes".into() } else if it.size.is_some() { "No — a stop means starting over".into() } else { "Unknown".into() });
                        row(ui, "Connections", format!("{} working on {} part(s)", it.connections, it.parts.max(1)));
                        // Its own number, changed at once while it runs. Only a download whose
                        // server serves ranges can use more than one.
                        if it.status != Status::Done && it.resumable {
                            label(ui, p, "");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut conn).range(crate::options::CONNECTIONS));
                                label(ui, p, if it.max_connections.is_some() { "connections for this download" } else { "connections (as in Options)" });
                                if ui.button(tr("Apply")).clicked() {
                                    apply_conn = Some(Some(conn));
                                }
                                if it.max_connections.is_some() && ui.small_button("As in Options").on_hover_text("From its next start").clicked() {
                                    apply_conn = Some(None);
                                }
                            });
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(8.0);
                segment_map(ui, p, &it, detail.as_ref().map(|d| d.segments()).unwrap_or_default());
                if it.torrent.is_none() || self.speed_hist.contains_key(&it.id) {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Speed").strong());
                    let empty = std::collections::VecDeque::new();
                    look::speed_graph(ui, p, self.speed_hist.get(&it.id).unwrap_or(&empty));
                }
                // A torrent's files, each with its own progress, ticked to download: the choice
                // made when it was added can be changed here.
                if let Some(t) = detail.as_ref().and_then(|d| d.torrent.as_ref()).filter(|t| t.files.len() > 1 || t.files.iter().any(|f| !f.selected)) {
                    let service: Vec<bool> = t.files.iter().map(|f| f.selected).collect();
                    // Once the service has the choice the window made, the service's is shown again.
                    if ticks.as_ref() == Some(&service) {
                        ticks = None;
                    }
                    let mut shown = ticks.clone().unwrap_or_else(|| service.clone());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Files").strong());
                        let chosen: u64 = t.files.iter().zip(&shown).filter(|(_, on)| **on).map(|(f, _)| f.size).sum();
                        label(ui, p, &format!("{} of {} chosen · {}", shown.iter().filter(|on| **on).count(), t.files.len(), size_human(chosen)));
                    });
                    let mut changed = false;
                    let rows = pick.shown(t.files.len(), |i| (&t.files[i].path, Some(t.files[i].size)));
                    if t.files.len() > 1 {
                        ui.horizontal(|ui| {
                            if let Some(change) = pick.bar(ui) {
                                rows.iter().for_each(|&i| shown[i] = change(shown[i]));
                                changed = true;
                            }
                        });
                    }
                    // Only the files in view are laid out: a torrent can hold tens of thousands.
                    egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.3).max(160.0)).show_rows(ui, 18.0, rows.len(), |ui, range| {
                        egui::Grid::new("torrent-files").num_columns(3).spacing(Vec2::new(10.0, 3.0)).min_row_height(15.0).show(ui, |ui| {
                            for &i in &rows[range] {
                                let (f, on) = (&t.files[i], shown[i]);
                                changed |= pick.tick(ui, &rows, (i, on), RichText::new(&f.path).size(12.0).color(if on { p.text } else { p.text_dim }), &f.path, |j, on| shown[j] = on).changed();
                                ui.label(RichText::new(size_human(f.size)).size(12.0).color(p.text_dim));
                                let txt = if !f.selected { "skipped".to_string() } else if f.size == 0 { "100%".into() } else { format!("{:.0}%", f.done as f64 * 100.0 / f.size as f64) };
                                ui.label(RichText::new(txt).size(12.0));
                                ui.end_row();
                            }
                        });
                    });
                    if changed {
                        ticks = Some(shown.clone());
                    }
                    if ticks.is_some() {
                        ui.horizontal(|ui| {
                            let any = shown.iter().any(|on| *on);
                            if ui.add_enabled(any, egui::Button::new(tr("Apply"))).clicked() {
                                apply_files = Some(shown.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect());
                            }
                            if ui.button("Undo").clicked() {
                                ticks = None;
                            }
                            label(ui, p, if any { "Ticked files are downloaded; unticked ones stop and keep what they have." } else { "Tick at least one file." });
                        });
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut limit_on, "Limit this download to");
                    ui.add_enabled(limit_on, egui::DragValue::new(&mut limit_kb).range(1..=1_000_000).suffix(" KB/s"));
                    if ui.button(tr("Apply")).clicked() {
                        apply_limit = Some(limit_on.then(|| limit_kb as u64 * 1024));
                    }
                });
                if it.status != Status::Done && crate::opens::can(&it) {
                    ui.checkbox(&mut open_after, "Open when it finishes").on_hover_text("While reIDM's window or icon is there");
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if it.recording && ui.button(tr("Stop and keep the recording")).clicked() {
                        cmd = Some("keep");
                    }
                    if it.can_pause() && ui.button(if it.pause_begins_again() { tr("Pause (it begins again)") } else { tr("Pause") }).clicked() {
                        cmd = Some("pause");
                    }
                    if it.address_expired() && ui.button(tr("Refresh download address…")).clicked() {
                        refresh = true;
                    }
                    if it.status.is_stopped() && ui.button(tr("Resume")).clicked() {
                        cmd = Some("resume");
                    }
                    if it.can_play() && ui.button(tr("Play while it downloads")).clicked() {
                        cmd = Some("play");
                    }
                    if gone.is_some() && ui.button(tr("Download again")).clicked() {
                        cmd = Some("again");
                    }
                    if it.status == Status::Done && gone.is_none() && ui.button(tr("Open")).clicked() {
                        cmd = Some("open");
                    }
                    if ui.button(tr("Open folder")).clicked() {
                        cmd = Some("folder");
                    }
                    if it.status != Status::Done && !it.address_expired() && ui.button("Refresh address…").clicked() {
                        refresh = true;
                    }
                    if ui.button("Restart…").clicked() {
                        cmd = Some("restart");
                    }
                });
            });
        if open_after {
            self.open_when_done.insert(id);
        } else {
            self.open_when_done.remove(&id);
        }
        if let Some(st) = &mut self.props {
            st.ticks = ticks;
            st.remember = remember;
            // Not kept once it was used.
            st.password = if cmd == Some("extract") { String::new() } else { password.clone() };
            st.pick = pick;
            st.conn = Some(conn);
            st.limit_on = limit_on;
            st.limit_kb = limit_kb;
            st.algo = algo;
            st.expected = expected;
            if verify {
                st.verified = None;
                st.verifying = Some((algo, self.client.verify_async(id, algo.wire())));
            }
        }
        if copy {
            self.copy_text(ctx, it.request.url.clone());
            self.toast("Address copied");
        }
        if let Some(l) = apply_limit {
            self.cmd.run(move |c| {
                let r = c.post(&format!("/api/downloads/{id}/limit"), serde_json::json!({ "limit": l }));
                reply(move |app: &mut App| match r {
                    Ok(_) => app.toast(match l {
                        Some(b) => format!("This download is limited to {}", rate_human(b as f64)),
                        None => "This download's own limit is off".into(),
                    }),
                    Err(e) => app.toast(format!("Could not set the limit: {e}")),
                })
            });
        }
        if let Some(n) = apply_conn {
            self.cmd.run(move |c| {
                let r = c.post(&format!("/api/downloads/{id}/connections"), serde_json::json!({ "connections": n }));
                reply(move |app: &mut App| match r {
                    Ok(_) => app.toast(match n {
                        Some(n) => format!("This download now uses {n} connection(s)"),
                        None => "This download follows Options again from its next start".into(),
                    }),
                    Err(e) => app.toast(format!("Could not change its connections: {e}")),
                })
            });
        }
        if let Some(files) = apply_files {
            self.cmd.run(move |c| {
                let r = c.post(&format!("/api/downloads/{id}/files"), serde_json::json!({ "files": files }));
                reply(move |app: &mut App| match r {
                    Ok(_) => app.toast("The torrent's files are chosen"),
                    Err(e) => {
                        app.toast(format!("Could not choose its files: {e}"));
                        if let Some(st) = app.props.as_mut().filter(|st| st.id == id) {
                            st.ticks = None;
                        }
                    }
                })
            });
        }
        if let Some(c) = allow {
            self.allow_certificate(id, c);
        }
        if cmd == Some("certificate") {
            cmd = None;
            if let Some(st) = &mut self.props {
                st.certificate = Some(None);
            }
            self.cmd.run(move |c| {
                let r = c.with_timeout(Duration::from_secs(60)).post_json::<serde_json::Value>("/api/certificate", serde_json::json!({ "id": id }));
                reply(move |app: &mut App| {
                    if let Some(st) = app.props.as_mut().filter(|st| st.id == id) {
                        st.certificate = Some(Some(r));
                    }
                })
            });
        }
        if let Some(c) = cmd {
            if c == "headers" {
                self.open_headers(id);
            } else if c == "again" {
                self.download_again(id);
            } else if c == "play" {
                self.play(id);
            } else if c == "restart" {
                self.confirm = Some(Confirm::Restart(vec![id]));
            } else if c == "extract" && !password.is_empty() {
                self.cmd.run(move |c| {
                    let r = c.post(&format!("/api/downloads/{id}/extract"), serde_json::json!({ "password": password, "remember": remember }));
                    r.err().and_then(|e| reply(move |app: &mut App| app.toast(format!("Could not extract it: {e}"))))
                });
            } else {
                self.action(id, c);
            }
        }
        if refresh {
            self.open_refresh(id);
        }
        if !open {
            self.props = None;
        }
    }

    /// Allow the certificate just looked at for its server, and go on with download `id`.
    fn allow_certificate(&mut self, id: u64, seen: serde_json::Value) {
        self.cmd.run(move |c| {
            // The list as the service has it now, not as this window last heard of it.
            let r = c.get("/api/settings").and_then(|t| {
                let s: serde_json::Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
                let mut list = s["allowed_certificates"].as_array().cloned().unwrap_or_default();
                list.retain(|a| a["host"] != seen["host"]);
                list.push(serde_json::json!({ "host": seen["host"], "sha256": seen["sha256"] }));
                c.post("/api/settings", serde_json::json!({ "allowed_certificates": list }))?;
                c.post(&format!("/api/downloads/{id}/resume"), serde_json::json!({}))
            });
            reply(move |app: &mut App| match r {
                Ok(_) => {
                    app.toast("The certificate is allowed; the download goes on");
                    if let Some(st) = app.props.as_mut().filter(|st| st.id == id) {
                        st.certificate = None;
                    }
                }
                Err(e) => app.toast(format!("Could not allow it: {e}")),
            })
        });
    }
}
