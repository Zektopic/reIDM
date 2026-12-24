//! The category tree down the left.

use super::*;

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Panel::left("cats")
            .default_size(204.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::symmetric(6, 8)))
            .show(ui, |ui| {
                // Many queues, or a short window: the tree scrolls rather than being cut off.
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if self.prefs.side_categories {
                    ui.label(RichText::new(tr("CATEGORIES")).size(12.0).color(p.text_dim).strong());
                    ui.add_space(2.0);

                    // The categories nest under "Categories > All Downloads"; mirror that with
                    // real expanders rather than a flat list.
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), egui::Sense::click());
                    icons::chevron(ui.painter(), egui::Rect::from_min_size(r.min + Vec2::new(2.0, 4.0), Vec2::splat(12.0)), p.text_dim, self.cats_open);
                    ui.painter().text(r.min + Vec2::new(18.0, 10.0), egui::Align2::LEFT_CENTER, tr("Categories"), egui::FontId::proportional(12.0), p.text_dim);
                    accessible(ui, &resp, p, egui::Role::DisclosureTriangle, "Categories", Some(self.cats_open));
                    if resp.clicked() {
                        self.cats_open = !self.cats_open;
                    }

                    if self.cats_open {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::click());
                        icons::chevron(ui.painter(), egui::Rect::from_min_size(r.min + Vec2::new(16.0, 5.0), Vec2::splat(12.0)), p.text, self.downloads_open);
                        icons::folder(ui.painter(), egui::Rect::from_min_size(r.min + Vec2::new(30.0, 4.0), Vec2::splat(14.0)), p.text_dim);
                        let all = View::Category(Category::All);
                        let on_all = self.view == all;
                        ui.painter().text(r.min + Vec2::new(50.0, 11.0), egui::Align2::LEFT_CENTER, tr("All Downloads"), egui::FontId::proportional(12.5), if on_all { p.accent_fg } else { p.text });
                        ui.painter().text(r.right_center() - Vec2::new(8.0, 0.0), egui::Align2::RIGHT_CENTER, self.vm.counts.total.to_string(), egui::FontId::proportional(12.0), p.text_dim);
                        accessible(ui, &resp, p, egui::Role::Button, &format!("All Downloads, {}", self.vm.counts.total), Some(on_all));
                        if resp.clicked() {
                            // The chevron toggles; the label selects.
                            if ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| pos.x < r.min.x + 30.0) {
                                self.downloads_open = !self.downloads_open;
                            } else {
                                self.view = all;
                            }
                        }

                        if self.downloads_open {
                            // The user's own before *Other*, which is what no category has.
                            let own: Vec<(Category, String)> = self.vm.types().own().enumerate().map(|(i, n)| (Category::Own(i), n.to_string())).collect();
                            let reidms = |c: Category| (c, c.label().to_string());
                            let named = CATEGORIES.into_iter().filter(|c| !matches!(c, Category::All | Category::Other)).map(reidms);
                            for (c, label) in named.chain(own).chain([reidms(Category::Other)]) {
                                let v = View::Category(c);
                                let dark = self.prefs.dark;
                                if tree_row(ui, p, 34.0, &label, Some(self.vm.counts.of(v)), self.view == v, |pt, r| icons::file_card(pt, r, c, dark)) {
                                    self.view = v;
                                }
                            }
                        }
                        for (v, done) in [(View::Unfinished, false), (View::Finished, true)] {
                            let col = if done { p.ok } else { p.accent };
                            if tree_row(ui, p, 16.0, v.label(), Some(self.vm.counts.of(v)), self.view == v, |pt, r| {
                                if done {
                                    icons::dot(pt, r, col)
                                } else {
                                    icons::play(pt, r, col)
                                }
                            }) {
                                self.view = v;
                            }
                        }
                    }

                }
                if self.prefs.side_queues {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("QUEUES")).size(12.0).color(p.text_dim).strong());
                    let q = View::Queue;
                    let qcol = p.text_dim;
                    // Downloads dragged from the list onto a queue move into it.
                    let mut dropped: Option<(Vec<u64>, u32, String)> = None;
                    let resp = tree_row_resp(ui, p, 4.0, q.label(), Some(self.vm.counts.of(q)), self.view == q, |pt, r| icons::clock(pt, r, qcol));
                    if resp.clicked() {
                        self.view = q;
                    }
                    if let Some(ids) = drop_target(ui, p, &resp) {
                        dropped = Some((ids, 1, "Download Later".into()));
                    }
                    for (id, name) in self.named_queues() {
                        let qcol = icons::queue_color(id);
                        let v = View::Named(id);
                        let resp = tree_row_resp(ui, p, 4.0, &name, Some(self.vm.counts.of(v)), self.view == v, |pt, r| icons::clock(pt, r, qcol));
                        if resp.clicked() {
                            self.view = v;
                        }
                        if let Some(ids) = drop_target(ui, p, &resp) {
                            dropped = Some((ids, id, name.clone()));
                        }
                    }
                    if let Some((ids, q, name)) = dropped {
                        self.move_ids_to_queue(ids, q, name);
                    }
                    if tree_row(ui, p, 4.0, tr("Queues and schedules…"), None, false, |pt, r| icons::clock(pt, r, qcol)) {
                        self.open_scheduler();
                    }
                }
                if self.prefs.side_grabber {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("GRABBER")).size(12.0).color(p.text_dim).strong());
                    let gcol = p.text_dim;
                    if tree_row(ui, p, 4.0, tr("Site grabber…"), None, false, |pt, r| icons::grabber(pt, r, gcol)) {
                        self.open_grabber();
                    }
                }
                });
            });
    }
}

/// A queue's row with downloads dragged over it: outlined, and the ids once they are let go.
fn drop_target(ui: &egui::Ui, p: &Palette, resp: &egui::Response) -> Option<Vec<u64>> {
    if resp.dnd_hover_payload::<super::table::DraggedDownloads>().is_some() {
        ui.painter().rect_stroke(resp.rect, 3.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
    }
    resp.dnd_release_payload::<super::table::DraggedDownloads>().map(|d| d.0.clone())
}

/// One row of the category tree. Returns whether it was clicked.
pub(super) fn tree_row(ui: &mut egui::Ui, p: &Palette, indent: f32, label: &str, n: Option<usize>, on: bool, icon: impl FnOnce(&egui::Painter, egui::Rect)) -> bool {
    tree_row_resp(ui, p, indent, label, n, on, icon).clicked()
}

/// [`tree_row`], with its response: for a row that takes what is dropped on it too.
pub(super) fn tree_row_resp(ui: &mut egui::Ui, p: &Palette, indent: f32, label: &str, n: Option<usize>, on: bool, icon: impl FnOnce(&egui::Painter, egui::Rect)) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 23.0), egui::Sense::click());
    if on {
        ui.painter().rect_filled(rect, 3.0, p.accent.gamma_multiply(0.22));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 3.0, p.accent.gamma_multiply(0.09));
    }
    icon(ui.painter(), egui::Rect::from_min_size(rect.min + Vec2::new(indent, 4.0), Vec2::splat(15.0)));
    ui.painter().text(rect.min + Vec2::new(indent + 22.0, 11.5), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(12.5), if on { p.accent_fg } else { p.text });
    if let Some(n) = n {
        ui.painter().text(rect.right_center() - Vec2::new(8.0, 0.0), egui::Align2::RIGHT_CENTER, n.to_string(), egui::FontId::proportional(12.0), p.text_dim);
    }
    let name = match n {
        Some(n) => format!("{label}, {n}"),
        None => label.to_string(),
    };
    accessible(ui, &resp, p, egui::Role::Button, &name, Some(on));
    resp
}
