//! The download list and its right-click menu.

use super::*;
use crate::i18n::trf;
use crate::prefs::Col;
use crate::queue::To;

impl App {
    pub(super) fn table(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(p.panel_alt).inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| sideways(ui, |ui| {
                // Shared, not copied: the snapshot's rows and the view's order.
                let snap = self.snap.clone();
                let rows = std::mem::take(&mut self.vm.rows);
                let mut click: Option<(u64, bool, bool)> = None; // id, ctrl, shift
                let mut check_click: Option<u64> = None;
                let mut drag_from: Option<u64> = None;
                let mut open_req: Option<u64> = None;
                let mut ctx_menu: Option<u64> = None;
                // Where, when the keyboard asked for it.
                let mut menu_at: Option<egui::Pos2> = None;
                let mut ctx_cmd: Option<CtxCmd> = None;
                let mut sort_click: Option<SortKey> = None;
                let mut toggle_all = false;
                let mut toggle_column: Option<Col> = None;
                let mut choose_columns = false;
                let now = now_secs();
                let queues = self.named_queues();
                // Rows are in the queue's order only when they are sorted by it.
                let by_place = self.sort == SortKey::Queue;
                // Where what is dragged would go: a line across the list, and the row it is at.
                let mut drop_line: Option<(f32, egui::Rangef)> = None;
                let mut dropped: Option<(Vec<u64>, u64, bool)> = None;

                if rows.is_empty() {
                    let waiting = (!self.snap.connected).then(|| self.snap.problem.clone()).flatten();
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        if let Some(why) = &waiting {
                            ui.label(RichText::new(why).color(p.warn));
                            ui.add_space(8.0);
                            ui.label(RichText::new("The list appears here as soon as reIDM's background service answers.").color(p.text_dim));
                            return;
                        }
                        ui.label(
                            RichText::new(if self.snap.items.is_empty() {
                                "No downloads yet — use Add URL, or start a download in your browser."
                            } else if self.view == View::Queue {
                                "The scheduled queue is empty. Add downloads to it with Download Later, or right-click › Add to the scheduled queue."
                            } else if matches!(self.view, View::Named(_)) {
                                "This queue is empty. Add downloads with Download later…, or right-click a download › Move to this queue."
                            } else {
                                "Nothing in this category."
                            })
                            .color(p.text_dim),
                        );
                    });
                    self.vm.rows = rows;
                    return;
                }

                // Header checkbox state: all / none / some of the visible rows.
                let selected_visible = if self.selected.is_empty() { 0 } else { rows.iter().filter(|&&i| self.selected.contains(&snap.items[i].id)).count() };
                let header_check = if selected_visible == 0 {
                    Some(false)
                } else if selected_visible == rows.len() {
                    Some(true)
                } else {
                    None
                };

                // The place in the queue, when asked for and the service keeps one.
                let show_place = self.prefs.queue_column && self.vm.counts.ordered;
                let cols = self.prefs.columns();
                // A column is never narrower than its title: in Russian or Indonesian some are
                // half as long again as in English, and ran into the next one.
                let title = egui::FontId::proportional(12.0);
                let titles: Vec<f32> = cols.iter().map(|c| ui.painter().layout_no_wrap(c.title().to_string(), title.clone(), p.text).size().x + TITLE_ROOM).collect();
                let fixed = if show_place { 70.0 } else { 30.0 };
                let gaps = (ui.visuals().table.cell_margin.sum().x + 1.0) * (cols.len() + 2) as f32;
                let specs = col_specs(&cols, &titles, ui.available_width() - fixed - gaps);
                // A click on a text is a click on its row, not the start of marking its letters.
                ui.style_mut().interaction.selectable_labels = false;
                let mut table = TableBuilder::new(ui)
                    // The whole row answers, not the file name alone.
                    .sense(egui::Sense::click())
                    // Widths are kept per layout: another order or set of columns starts afresh.
                    .id_salt(("downloads", show_place, cols.clone()))
                    .striped(false)
                    .resizable(true)
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .column(Column::exact(30.0)); // select
                if show_place {
                    table = table.column(Column::exact(40.0));
                }
                if let Some(id) = self.scroll_to.take() {
                    if let Some(i) = rows.iter().position(|&r| snap.items[r].id == id) {
                        table = table.scroll_to_row(i, None);
                    }
                }
                let places = &self.vm.places;
                for spec in specs {
                    table = table.column(spec);
                }
                table
                    .header(26.0, |mut header| {
                        header.col(|ui| {
                            let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::click());
                            icons::checkbox(ui.painter(), r, header_check, p.accent, p.border);
                            accessible(ui, &resp, p, egui::Role::CheckBox, "Select all shown", Some(header_check == Some(true)));
                            if resp.clicked() {
                                toggle_all = true;
                            }
                        });
                        // Sortable column labels, in the classic column order and titles.
                        let cur = self.sort;
                        let desc = self.desc;
                        let mut h = |header: &mut egui_extras::TableRow, label: &str, k: SortKey| {
                            header.col(|ui| {
                                let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click());
                                let sorted = cur == k;
                                let name = if label == "#" { "Place in the queue" } else { label };
                                let spoken = match (sorted, desc) {
                                    (true, false) => format!("{name}, sorted ascending"),
                                    (true, true) => format!("{name}, sorted descending"),
                                    _ => format!("Sort by {name}"),
                                };
                                accessible(ui, &resp, p, egui::Role::Button, &spoken, None);
                                ui.painter().text(
                                    rect.left_center() + Vec2::new(2.0, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    label,
                                    title.clone(),
                                    if sorted { p.accent_fg } else { p.text },
                                );
                                if sorted {
                                    // Painted rather than a glyph: the default font has no
                                    // reliable triangle character, and a missing one shows as a box.
                                    let c = egui::Pos2::new(
                                        rect.left() + 2.0 + ui.painter().layout_no_wrap(label.to_string(), title.clone(), p.text).size().x + 8.0,
                                        rect.center().y,
                                    );
                                    let d = 3.5;
                                    let pts = if desc {
                                        vec![egui::Pos2::new(c.x - d, c.y - d * 0.7), egui::Pos2::new(c.x + d, c.y - d * 0.7), egui::Pos2::new(c.x, c.y + d * 0.7)]
                                    } else {
                                        vec![egui::Pos2::new(c.x - d, c.y + d * 0.7), egui::Pos2::new(c.x + d, c.y + d * 0.7), egui::Pos2::new(c.x, c.y - d * 0.7)]
                                    };
                                    ui.painter().add(egui::Shape::convex_polygon(pts, p.accent, egui::Stroke::NONE));
                                }
                                if resp.clicked() {
                                    sort_click = Some(k);
                                }
                                resp.context_menu(|ui| {
                                    for c in Col::ALL {
                                        let mut on = cols.contains(&c);
                                        if ui.add_enabled(c != Col::Name, egui::Checkbox::new(&mut on, c.title())).changed() {
                                            toggle_column = Some(c);
                                        }
                                    }
                                    ui.separator();
                                    if ui.button(tr("Columns…")).clicked() {
                                        choose_columns = true;
                                    }
                                });
                            });
                        };
                        if show_place {
                            h(&mut header, "#", SortKey::Queue);
                        }
                        for c in &cols {
                            h(&mut header, c.title(), sort_key(*c));
                        }
                    })
                    .body(|body| {
                        body.rows(42.0, rows.len(), |mut row| {
                            let idx = row.index();
                            let it: &Item = &snap.items[rows[idx]];
                            let id = it.id;
                            let is_sel = self.selected.contains(&id);
                            let rate = self.snap.rates.get(&id).copied();

                            if is_sel {
                                row.set_selected(true);
                            }

                            // select checkbox
                            row.col(|ui| {
                                let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::click());
                                icons::checkbox(ui.painter(), r, Some(is_sel), p.accent, p.border);
                                accessible(ui, &resp, p, egui::Role::CheckBox, &format!("Select {}", it.file_name()), Some(is_sel));
                                if resp.clicked() {
                                    // A click selects; the arrow keys then move through the
                                    // list, not between the widgets in it.
                                    resp.surrender_focus();
                                    check_click = Some(id);
                                }
                            });
                            if show_place {
                                row.col(|ui| {
                                    let txt = places.get(&id).map(|n| n.to_string()).unwrap_or_default();
                                    ui.label(RichText::new(txt).size(12.0).color(p.text_dim));
                                });
                            }

                            // The file name's own response: it is dragged and takes the focus,
                            // so it lies over the row's and gets the clicks on it.
                            let mut on_name: Option<egui::Response> = None;
                            // The columns as the user has them: their order, without the hidden ones.
                            for c in &cols {
                                match c {
                                    Col::Name => {
                                        // File name, with the type icon and a progress bar underneath
                                        row.col(|ui| {
                                            let resp = ui.allocate_response(ui.available_size(), egui::Sense::click_and_drag());
                                            // Dragged onto a queue in the sidebar: the selection,
                                            // or this one when it isn't selected.
                                            if resp.drag_started() && !is_sel {
                                                drag_from = Some(id);
                                            }
                                            if resp.dragged() {
                                                let ids = if is_sel { self.selected.iter().copied().collect() } else { vec![id] };
                                                resp.dnd_set_drag_payload(DraggedDownloads(ids));
                                            }
                                            let rect = resp.rect;
                                            let queue = it.queue.and_then(|q| queues.iter().find(|(id, _)| *id == q)).map(|(id, name)| (*id, name.as_str()));
                                            let mut in_queue: Option<&str> = None;
                                            let spoken = match it.fraction() {
                                                Some(f) if it.status != Status::Done => format!("{}, {}, {:.0}%", it.file_name(), it.status.label(), f * 100.0),
                                                _ => format!("{}, {}", it.file_name(), it.status.label()),
                                            };
                                            let spoken = match queue {
                                                Some((_, q)) if it.scheduled && it.status != Status::Done => format!("{spoken}, {}", trf("Waits in the queue {name}", &[("name", q)])),
                                                _ => spoken,
                                            };
                                            accessible(ui, &resp, p, egui::Role::Button, &spoken, Some(is_sel));
                                            if is_sel {
                                                ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(0.20));
                                            }
                                            let icon_rect = egui::Rect::from_min_size(rect.min + Vec2::new(4.0, 9.0), Vec2::splat(18.0));
                                            icons::file_card(ui.painter(), icon_rect, self.vm.types().category(it), self.prefs.dark);
                                            let mut text_x = rect.left() + 28.0;
                                            if it.scheduled && it.status != Status::Done {
                                                // A small clock, in its queue's colour: this one waits for it.
                                                let at = egui::Rect::from_min_size(egui::Pos2::new(text_x, rect.top() + 6.0), Vec2::splat(14.0));
                                                let col = queue.map_or(p.text_dim, |(id, _)| icons::queue_color(id));
                                                icons::clock(ui.painter(), at, col);
                                                if ui.rect_contains_pointer(at) {
                                                    in_queue = Some(queue.map_or(tr("Download Later"), |(_, name)| name));
                                                }
                                                text_x += 17.0;
                                            }
                                            // Cut to the column with "…", and whole on hover: it ran into the next one.
                                            let mut name = egui::text::LayoutJob::simple_singleline(it.file_name().to_string(), egui::FontId::proportional(13.0), p.text);
                                            name.wrap = egui::text::TextWrapping::truncate_at_width((rect.right() - text_x - 4.0).max(0.0));
                                            let name = ui.painter().layout_job(name);
                                            let resp = match in_queue {
                                                Some(q) => resp.on_hover_text(trf("Waits in the queue {name}", &[("name", q)])),
                                                None if name.elided => resp.on_hover_text(it.file_name()),
                                                None => resp,
                                            };
                                            ui.painter().galley(egui::Pos2::new(text_x, rect.top() + 6.0), name, p.text);
                                            let bar_x = rect.left() + 28.0;
                                            let bar = egui::Rect::from_min_size(egui::Pos2::new(bar_x, rect.bottom() - 8.0), Vec2::new((rect.right() - bar_x - 4.0).max(0.0), 4.0));
                                            if let Some(f) = it.fraction() {
                                                let col = p.status_color(&it.status);
                                                icons::progress_bar(ui.painter(), bar, f, col, p.border);
                                                ui.painter().text(
                                                    egui::Pos2::new(bar.right(), bar.top() - 1.0),
                                                    egui::Align2::RIGHT_BOTTOM,
                                                    format!("{:.0}%", f * 100.0),
                                                    egui::FontId::proportional(12.0),
                                                    p.text_dim,
                                                );
                                            }
                                            on_name = Some(resp);
                                        });
                                    }
                                    Col::Size => {
                                        row.col(|ui| {
                                            let t = match it.size {
                                                Some(sz) if it.status != Status::Done && it.downloaded > 0 => trf("{done} of {size}", &[("done", &size_human(it.downloaded)), ("size", &size_human(sz))]),
                                                Some(sz) => size_human(sz),
                                                None => tr("Unknown").to_string(),
                                            };
                                            ui.label(RichText::new(t).size(12.0).color(p.text_dim));
                                        });
                                    }
                                    Col::Status => {
                                        row.col(|ui| {
                                            let gone = if it.status == Status::Done { self.files.gone(ctx, id, it.on_disk(), it.finished_at, now) } else { None };
                                            let c = if gone.is_some() || it.status == Status::Done && it.program_said.is_some() { p.warn } else { p.status_color(&it.status) };
                                            let (dr, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                                            icons::dot(ui.painter(), dr, c);
                                            let n = it.connections;
                                            let (state, why) = it.state_text();
                                            let label = match &it.note {
                                                _ if gone.is_some() => tr("File missing").to_string(),
                                                Some(_) if it.status == Status::Running => state,
                                                _ if it.waiting_for_space => state,
                                                _ if it.seeding() => {
                                                    let t = it.torrent.as_ref().unwrap();
                                                    format!("{} · {} · {}", tr("Seeding"), trf("ratio {ratio}", &[("ratio", &format!("{:.2}", it.ratio().unwrap_or(0.0)))]), peers(t.peers))
                                                }
                                                _ if it.status == Status::Running && it.torrent.is_some() => {
                                                    let p = it.torrent.as_ref().map_or(0, |t| t.peers);
                                                    format!("{} · {}", it.status.label(), peers(p))
                                                }
                                                _ if it.status == Status::Running && n > 1 => format!("{} ({n})", it.status.label()),
                                                _ => state,
                                            };
                                            let tip = if let Some(g) = gone { g.why().to_string() } else if !why.is_empty() { why } else if n > 1 { format!("{n} connections") } else { String::new() };
                                            ui.label(RichText::new(label).size(12.0).color(c)).on_hover_text(tip);
                                        });
                                    }
                                    Col::TimeLeft => {
                                        row.col(|ui| {
                                            let txt = match (&it.status, it.size, rate) {
                                                (Status::Running, Some(sz), Some(r)) if r > 1.0 && sz > it.downloaded => eta_human((sz - it.downloaded) as f64 / r),
                                                _ => String::new(),
                                            };
                                            ui.label(RichText::new(txt).size(12.0).color(p.text_dim));
                                        });
                                    }
                                    Col::Rate => {
                                        row.col(|ui| {
                                            let up = self.snap.up_rates.get(&it.id).copied().filter(|r| *r > 1.0);
                                            let mut txt = if it.status == Status::Running { rate.map(rate_human).unwrap_or_default() } else { String::new() };
                                            if let Some(u) = up {
                                                // A torrent's upload, beside its download (or alone, when seeding).
                                                // "up", not an arrow: the window's font has no arrow glyphs.
                                                txt = if txt.is_empty() { format!("up {}", rate_human(u)) } else { format!("{txt} · up {}", rate_human(u)) };
                                            }
                                            let active = it.status == Status::Running || up.is_some();
                                            ui.label(RichText::new(txt).size(12.0).color(if active { p.accent_fg } else { p.text_dim }));
                                        });
                                    }
                                    Col::LastTry => {
                                        // Last Try.
                                        row.col(|ui| {
                                            let txt = it.last_try.map(|t| since_human(t, now)).unwrap_or_default();
                                            ui.label(RichText::new(txt).size(12.0).color(p.text_dim));
                                        });
                                    }
                                    Col::Address => {
                                        row.col(|ui| {
                                            let (txt, col) = match &it.status {
                                                Status::Failed(e) => (e.clone(), p.err),
                                                _ => (it.request.url.clone(), p.text_dim),
                                            };
                                            let mut tip = it.request.url.clone();
                                            if let Some(r) = &it.request.referer {
                                                tip.push_str("\nReferer: ");
                                                tip.push_str(r);
                                            }
                                            if it.added > 0 {
                                                tip.push_str(&format!("\nAdded {}", since_human(it.added, now)));
                                            }
                                            tip.push_str(&format!("\nSaved to {}", it.path.display()));
                                            ui.label(RichText::new(txt).size(12.0).color(col)).on_hover_text(tip);
                                        });
                                    }
                                    Col::Folder => {
                                        row.col(|ui| {
                                            ui.label(RichText::new(it.folder()).size(12.0).color(p.text_dim)).on_hover_text(it.folder());
                                        });
                                    }
                                    Col::Added | Col::Finished => {
                                        let at = if *c == Col::Added { it.added } else { it.finished_at.unwrap_or(0) };
                                        row.col(|ui| {
                                            ui.label(RichText::new(date_short(at, now)).size(12.0).color(p.text_dim)).on_hover_text(date_full(at));
                                        });
                                    }
                                    Col::Taken => {
                                        row.col(|ui| {
                                            ui.label(RichText::new(it.taken_secs().map(duration_human).unwrap_or_default()).size(12.0).color(p.text_dim));
                                        });
                                    }
                                    Col::Average => {
                                        row.col(|ui| {
                                            ui.label(RichText::new(it.average_rate().map(rate_human).unwrap_or_default()).size(12.0).color(p.text_dim));
                                        });
                                    }
                                }
                            }
                            if self.menu_for == Some(id) {
                                if let Some(r) = &on_name {
                                    self.menu_for = None;
                                    (ctx_menu, menu_at) = (Some(id), Some(r.rect.left_bottom() + Vec2::new(28.0, 0.0)));
                                }
                            }
                            // Between two rows of the queue: before this one or after it.
                            let whole = row.response();
                            if by_place && places.contains_key(&id) && whole.dnd_hover_payload::<DraggedDownloads>().is_some() {
                                let below = ctx.pointer_interact_pos().is_some_and(|at| at.y > whole.rect.center().y);
                                drop_line = Some((if below { whole.rect.bottom() } else { whole.rect.top() }, whole.rect.x_range()));
                                if let Some(d) = whole.dnd_release_payload::<DraggedDownloads>() {
                                    // Upside down, what is below starts earlier.
                                    dropped = Some((d.0.clone(), id, below != self.desc));
                                }
                            }
                            for resp in on_name.into_iter().chain(Some(row.response())) {
                                if resp.clicked() {
                                    resp.surrender_focus();
                                    let m = ctx.input(|i| i.modifiers);
                                    click = Some((id, m.ctrl || m.command, m.shift));
                                }
                                if resp.double_clicked() {
                                    open_req = Some(id);
                                }
                                if resp.secondary_clicked() {
                                    ctx_menu = Some(id);
                                }
                            }
                        });
                    });

                if let Some(c) = toggle_column {
                    self.prefs.toggle_column(c);
                    self.prefs.save();
                }
                self.show_columns |= choose_columns;
                if let Some(k) = sort_click {
                    if self.sort == k {
                        self.desc = !self.desc;
                    } else {
                        self.sort = k;
                        self.desc = false;
                    }
                }
                if toggle_all {
                    let visible: HashSet<u64> = rows.iter().map(|&i| snap.items[i].id).collect();
                    if header_check == Some(true) {
                        self.selected.retain(|id| !visible.contains(id));
                    } else {
                        self.selected.extend(visible);
                    }
                }
                self.vm.rows = rows;
                if let Some(id) = check_click {
                    self.toggle_select(id);
                }
                // Dragging a row that wasn't selected drags it alone, and selects it.
                if let Some(id) = drag_from {
                    self.select_only(id);
                }
                if let Some((y, x)) = drop_line {
                    ui.painter().hline(x, y, egui::Stroke::new(2.0, p.accent));
                }
                if let Some((ids, target, after)) = dropped {
                    self.move_beside(ids, target, after);
                }
                // What is being dragged, beside the pointer, until it is let go.
                if let (Some(d), Some(pos)) = (egui::DragAndDrop::payload::<DraggedDownloads>(ctx), ctx.pointer_interact_pos()) {
                    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dragged-downloads")));
                    let what = if d.0.len() == 1 { "1 download: drop it on a queue".to_string() } else { format!("{} downloads: drop them on a queue", d.0.len()) };
                    let text = if by_place { format!("{what}, or between two others") } else { format!("{what}. Sort by # to change the order") };
                    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), p.text);
                    let at = pos + Vec2::new(14.0, 10.0);
                    painter.rect_filled(egui::Rect::from_min_size(at, galley.size()).expand(4.0), 4.0, p.panel);
                    painter.galley(at, galley, p.text);
                }
                if let Some((id, ctrl, shift)) = click {
                    if shift {
                        self.select_range(id);
                    } else if ctrl {
                        self.toggle_select(id);
                    } else {
                        self.select_only(id);
                    }
                }
                if let Some(id) = open_req {
                    // A finished download opens; an unfinished one shows its progress.
                    if self.item(id).is_some_and(|i| i.status == Status::Done) {
                        self.open_id(id, false);
                    } else {
                        self.open_props(id);
                    }
                }
                if let Some(id) = ctx_menu {
                    if !self.selected.contains(&id) {
                        self.select_only(id);
                    }
                    // Open, Properties and the like mean the row the menu was opened on.
                    self.focus = Some(id);
                    // Asked before, never inside `memory_mut`: both take egui's one lock, and until
                    // 0.31 this froze the window for good at every right-click.
                    let at = menu_at.or(ctx.input(|i| i.pointer.hover_pos())).unwrap_or_default();
                    ctx.memory_mut(|m| m.data.insert_temp(row_menu(), (id, at)));
                }
                if let Some((id, pos)) = ctx.memory(|m| m.data.get_temp::<(u64, egui::Pos2)>(row_menu())) {
                    // Which moves would change anything, for the queue entries below.
                    let picked: HashSet<u64> = self.selected.iter().copied().filter(|i| self.vm.places.contains_key(i)).collect();
                    let moves: Vec<(To, bool)> = if self.vm.counts.ordered && !picked.is_empty() {
                        [To::Top, To::Up, To::Down, To::Bottom].into_iter().map(|to| (to, crate::queue::can_move(&self.vm.queue, &picked, to))).collect()
                    } else {
                        Vec::new()
                    };
                    let named = self.named_queues();
                    let several = self.selected.iter().filter(|id| self.item(**id).is_some_and(|i| i.status == Status::Done)).nth(1).is_some();
                    match self.item(id).cloned() {
                        Some(it) => {
                            let area = egui::Area::new(egui::Id::unique("ctxmenu")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                                    egui::containers::menu::menu_style(ui.style_mut());
                                    ui.set_width(230.0);
                                    // From the keyboard, the arrows go on from its first entry.
                                    let mut first = menu_at.is_some();
                                    let mut pick = |ui: &mut egui::Ui, label: &str, cmd: CtxCmd| {
                                        let r = ui.button(label);
                                        if std::mem::take(&mut first) {
                                            r.request_focus();
                                        }
                                        if r.clicked() {
                                            ctx_cmd = Some(cmd);
                                        }
                                    };
                                    if it.status == Status::Done && self.files.known(id).is_some() {
                                        pick(ui, tr("Download again"), CtxCmd::Again);
                                    } else if it.status == Status::Done {
                                        pick(ui, tr("Open file"), CtxCmd::Open);
                                    }
                                    if it.can_play() {
                                        pick(ui, tr("Play while it downloads"), CtxCmd::Play);
                                    }
                                    pick(ui, tr("Open containing folder"), CtxCmd::Folder);
                                    ui.separator();
                                    if it.recording {
                                        pick(ui, tr("Stop and keep the recording"), CtxCmd::Keep);
                                    }
                                    if it.can_pause() {
                                        pick(ui, if it.pause_begins_again() { tr("Pause (it begins again)") } else { tr("Pause") }, CtxCmd::Stop);
                                    }
                                    // What this one needs comes first: Resume would only be refused again.
                                    if it.address_expired() {
                                        pick(ui, tr("Refresh download address…"), CtxCmd::Refresh);
                                    }
                                    if it.may_be_the_same_file() {
                                        pick(ui, tr("Same file: check and carry on"), CtxCmd::SameFile);
                                    }
                                    if it.status.is_stopped() {
                                        pick(ui, tr("Resume"), CtxCmd::Start);
                                    }
                                    if it.status == Status::Done && it.torrent.is_some() {
                                        if it.seeding() {
                                            pick(ui, tr("Stop seeding"), CtxCmd::Seed(false));
                                        } else {
                                            pick(ui, tr("Seed again"), CtxCmd::Seed(true));
                                        }
                                    }
                                    if it.torrent.as_ref().is_some_and(|t| t.files > 1) {
                                        pick(ui, tr("Choose files…"), CtxCmd::Props);
                                    }
                                    pick(ui, tr("Restart from the beginning…"), CtxCmd::Restart);
                                    if it.status != Status::Done && it.torrent.is_none() && it.request.media.is_none() && !it.address_expired() {
                                        pick(ui, tr("Refresh download address…"), CtxCmd::Refresh);
                                    }
                                    if it.is_moving() {
                                        pick(ui, tr("Stop moving"), CtxCmd::StopMoving);
                                    } else if it.torrent.is_none() {
                                        pick(ui, tr("Move to folder…"), CtxCmd::ToFolder);
                                    }
                                    ui.separator();
                                    if it.scheduled {
                                        pick(ui, tr("Remove from the scheduled queue"), CtxCmd::Unqueue);
                                    } else if it.status != Status::Done {
                                        pick(ui, tr("Add to the scheduled queue"), CtxCmd::Queue);
                                    }
                                    // With named queues: move into any of them.
                                    if it.status != Status::Done && !named.is_empty() {
                                        if it.queue.is_some() {
                                            pick(ui, tr("Move to Download Later"), CtxCmd::ToQueue(1, "Download Later".into()));
                                        }
                                        for (q, name) in &named {
                                            if it.queue != Some(*q) {
                                                pick(ui, &trf("Move to {name}", &[("name", name)]), CtxCmd::ToQueue(*q, name.clone()));
                                            }
                                        }
                                    }
                                    for (to, can) in &moves {
                                        if ui.add_enabled(*can, egui::Button::new(to.label())).clicked() {
                                            ctx_cmd = Some(CtxCmd::Move(*to));
                                        }
                                    }
                                    if !moves.is_empty() {
                                        ui.separator();
                                    }
                                    let mut pick = |ui: &mut egui::Ui, label: &str, cmd: CtxCmd| {
                                        if ui.button(label).clicked() {
                                            ctx_cmd = Some(cmd);
                                        }
                                    };
                                    if it.status == Status::Done {
                                        pick(ui, if several { tr("Copy files") } else { tr("Copy file") }, CtxCmd::CopyFiles);
                                    }
                                    pick(ui, tr("Copy address"), CtxCmd::CopyUrl(it.request.url.clone()));
                                    pick(ui, tr("Properties…"), CtxCmd::Props);
                                    ui.separator();
                                    pick(ui, tr("Remove from list"), CtxCmd::Remove);
                                    pick(ui, tr("Remove and delete the file…"), CtxCmd::RemoveFile);
                                }));
                            });
                            // Close on any click elsewhere, or once a command was picked.
                            let clicked_away = ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && ctx_menu.is_none();
                            if ctx_cmd.is_some() || clicked_away || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                                ctx.memory_mut(|m| m.data.remove::<(u64, egui::Pos2)>(row_menu()));
                            }
                        }
                        None => ctx.memory_mut(|m| m.data.remove::<(u64, egui::Pos2)>(row_menu())),
                    }
                }
                match ctx_cmd {
                    Some(CtxCmd::Open) => self.open_selected(false),
                    Some(CtxCmd::Folder) => self.open_selected(true),
                    Some(CtxCmd::Stop) => self.stop_selected(),
                    Some(CtxCmd::Keep) => self.keep_selected(),
                    Some(CtxCmd::Start) => self.start_selected(),
                    Some(CtxCmd::Restart) => self.restart_selected(),
                    Some(CtxCmd::SameFile) => {
                        if let Some(id) = self.focus {
                            self.same_file(id);
                        }
                    }
                    Some(CtxCmd::Play) => {
                        if let Some(id) = self.focus {
                            self.play(id);
                        }
                    }
                    Some(CtxCmd::Again) => {
                        if let Some(id) = self.focus {
                            self.download_again(id);
                        }
                    }
                    Some(CtxCmd::Refresh) => {
                        if let Some(id) = self.focus {
                            self.open_refresh(id);
                        }
                    }
                    Some(CtxCmd::Seed(on)) => {
                        let ids: Vec<u64> = self.selected_items().iter().filter(|i| i.status == Status::Done && i.torrent.is_some()).map(|i| i.id).collect();
                        self.bulk(ids, if on { "seed" } else { "stop-seeding" }, move |n| if on { format!("Sharing {n} torrent(s) again") } else { format!("Stopped sharing {n} torrent(s)") });
                    }
                    Some(CtxCmd::ToFolder) => self.pick_new_folder(),
                    Some(CtxCmd::StopMoving) => {
                        let ids = self.selected_items().iter().filter(|i| i.is_moving()).map(|i| i.id).collect();
                        self.bulk(ids, "stop-moving", |_| "They stay where they are".into());
                    }
                    Some(CtxCmd::Queue) => self.set_queued(true),
                    Some(CtxCmd::Unqueue) => self.set_queued(false),
                    Some(CtxCmd::ToQueue(q, name)) => self.move_to_queue(q, name),
                    Some(CtxCmd::Move(to)) => self.move_selected(to),
                    Some(CtxCmd::Props) => {
                        if let Some(id) = self.focus {
                            self.open_props(id);
                        }
                    }
                    Some(CtxCmd::CopyFiles) => self.copy_selected(ctx),
                    Some(CtxCmd::CopyUrl(u)) => {
                        self.copy_text(ctx, u);
                        self.toast("Address copied");
                    }
                    Some(CtxCmd::Remove) => self.remove_or_ask(),
                    // Deleting files is asked about first, in the same dialog as Remove.
                    Some(CtxCmd::RemoveFile) => self.ask_remove(),
                    None => {}
                }
            }));
    }
}

/// Where the open row menu is remembered: its row and its corner.
fn row_menu() -> egui::Id {
    egui::Id::unique("ctxmenu-for")
}

pub(super) fn menu_is_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.data.get_temp::<(u64, egui::Pos2)>(row_menu())).is_some()
}

fn peers(n: u32) -> String {
    if n == 1 { tr("1 peer").into() } else { trf("{n} peers", &[("n", &n.to_string())]) }
}

/// More columns than fit the window are reached by scrolling sideways.
fn sideways(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let visible = ui.available_width();
    egui::ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(visible);
        add(ui);
    });
}

/// Downloads being dragged from the list, by id.
pub(super) struct DraggedDownloads(pub(super) Vec<u64>);

pub(super) enum CtxCmd {
    Open,
    Folder,
    Stop,
    /// End a live recording, and keep it as the finished file.
    Keep,
    Start,
    Restart,
    /// The user's word that the file on the server is still the one it began with.
    SameFile,
    Play,
    /// The finished file has gone: fetch it once more. Nothing is lost by it, so nothing is asked.
    Again,
    Refresh,
    Queue,
    Unqueue,
    /// Into a queue, by number and name.
    ToQueue(u32, String),
    Props,
    /// The selection's finished files, onto the clipboard.
    CopyFiles,
    CopyUrl(String),
    Remove,
    RemoveFile,
    /// Start (`true`) or stop sharing finished torrents.
    Seed(bool),
    Move(To),
    /// The selection, to another folder.
    ToFolder,
    StopMoving,
}

/// Beside a column's title: the space before it, and the triangle that shows the sorting.
const TITLE_ROOM: f32 = 18.0;

/// The columns' width rules, for titles this wide in a list with `room` for them; the last one
/// takes what is left.
fn col_specs(cols: &[Col], titles: &[f32], room: f32) -> Vec<Column> {
    // The width to begin with, the narrowest, and whether what doesn't fit is cut off rather
    // than making the column wider.
    let mut widths: Vec<(f32, f32, bool)> = cols
        .iter()
        .zip(titles)
        .map(|(c, title)| {
            let (initial, least, clip) = match c {
                Col::Name => (300.0, 160.0, true),
                Col::Size => (124.0, 72.0, false),
                Col::Status => (118.0, 84.0, false),
                Col::TimeLeft => (72.0, 64.0, false),
                Col::Rate => (92.0, 80.0, false),
                Col::LastTry => (74.0, 70.0, false),
                Col::Address => (260.0, 110.0, true),
                Col::Folder => (200.0, 110.0, true),
                Col::Added | Col::Finished => (112.0, 80.0, false),
                Col::Taken | Col::Average => (96.0, 72.0, false),
            };
            (title.max(initial), title.max(least), clip)
        })
        .collect();
    if let Some(last) = widths.last_mut() {
        last.1 = last.1.max(110.0);
        (last.0, last.2) = (last.1, true);
    }
    // The long ones start narrower where the window is too small, so that a column just chosen
    // isn't out of sight.
    let mut over = widths.iter().map(|w| w.0).sum::<f32>() - room;
    for w in widths.iter_mut().rev().filter(|w| w.2) {
        let cut = over.clamp(0.0, w.0 - w.1);
        w.0 -= cut;
        over -= cut;
    }
    let last = widths.len().saturating_sub(1);
    let column = |(i, (initial, least, clip)): (usize, (f32, f32, bool))| if i == last { Column::remainder() } else { Column::initial(initial) }.at_least(least).clip(clip);
    widths.into_iter().enumerate().map(column).collect()
}

fn sort_key(c: Col) -> SortKey {
    match c {
        Col::Name => SortKey::Name,
        Col::Size => SortKey::Size,
        Col::Status => SortKey::Status,
        Col::TimeLeft => SortKey::TimeLeft,
        Col::Rate => SortKey::Rate,
        Col::LastTry => SortKey::LastTry,
        Col::Address => SortKey::Address,
        Col::Folder => SortKey::Folder,
        Col::Added => SortKey::Added,
        Col::Finished => SortKey::Finished,
        Col::Taken => SortKey::Taken,
        Col::Average => SortKey::Average,
    }
}
