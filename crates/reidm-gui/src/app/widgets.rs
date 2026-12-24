//! Small pieces the dialogs share.

use super::*;

pub(super) fn window(title: &str) -> egui::Window<'_> {
    egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
}

/// The height for a list that fills its window, down to the `footer` under it.
pub(super) fn list_height(ui: &egui::Ui, footer: f32) -> f32 {
    (ui.available_height() - footer).max(120.0)
}

pub(super) fn label(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.text_dim).size(12.0));
}

/// A folder to save into: typed, browsed for, or one of the `recent` ones. True when *Browse…*
/// was pressed.
pub(super) fn folder_row(ui: &mut egui::Ui, width: f32, to: &mut SaveTo, recent: &[String]) -> bool {
    let mut browse = false;
    ui.horizontal(|ui| {
        ui.add_sized(Vec2::new(width, 26.0), egui::TextEdit::singleline(&mut to.dir));
        browse = ui.button(tr("Browse…")).clicked();
        if !recent.is_empty() {
            ui.menu_button(tr("Recent"), |ui| {
                for d in recent {
                    if ui.button(d).clicked() {
                        to.dir = d.clone();
                    }
                }
            });
        }
    });
    browse
}

/// *Download later*: into *Download Later* when there are no other queues; else into the one chosen last,
/// or any other from the menu. The number of the queue, once a button was pressed.
pub(super) fn later_buttons(ui: &mut egui::Ui, named: &[(u32, String)], last: Option<u32>) -> Option<u32> {
    let mut into = None;
    if named.is_empty() {
        if ui.add_sized(Vec2::new(130.0, 28.0), egui::Button::new(tr("Download later"))).on_hover_text("Add to the scheduled queue without starting").clicked() {
            into = Some(1);
        }
        return into;
    }
    // One deleted since is not offered.
    let (id, name) = named.iter().find(|(id, _)| Some(*id) == last).map_or((1, tr("Download Later")), |(id, name)| (*id, name.as_str()));
    if ui.button(crate::i18n::trf("Download later: {name}", &[("name", name)])).on_hover_text("Add to this queue without starting").clicked() {
        into = Some(id);
    }
    ui.menu_button(tr("Download later…"), |ui| {
        for (id, name) in std::iter::once((1, tr("Download Later"))).chain(named.iter().map(|(id, name)| (*id, name.as_str()))) {
            if ui.button(name).clicked() {
                into = Some(id);
                ui.close();
            }
        }
    });
    into
}

/// Under a folder: how much room is there (`(free, kept free)`, once known), and in its place
/// that `needs` bytes don't fit.
pub(super) fn room_line(ui: &mut egui::Ui, p: &Palette, room: Option<(u64, u64)>, needs: u64) {
    match room.map(|(free, keep)| (free, crate::room::too_big(needs, free, keep).filter(|_| needs > 0))) {
        Some((_, Some(why))) => {
            ui.label(RichText::new(why).color(p.warn).size(12.0));
        }
        Some((free, None)) => label(ui, p, &crate::i18n::trf("{size} free", &[("size", &size_human(free))])),
        // The line is there from the start, so nothing jumps when the answer comes.
        None => label(ui, p, " "),
    }
}

/// A segment map: the whole file as a bar, each range's downloaded part filled, the ranges a
/// connection is working on marked at their write position.
pub(super) fn segment_map(ui: &mut egui::Ui, p: &Palette, it: &Item, segments: &[reidm_core::Segment]) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, p.border.gamma_multiply(0.5));
    let total = it.size.unwrap_or(0);
    if it.status == Status::Done {
        painter.rect_filled(rect, 3.0, p.ok);
        return;
    }
    if total == 0 || segments.is_empty() {
        if let Some(f) = it.fraction() {
            painter.rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(rect.width() * f, rect.height())), 3.0, p.accent);
        }
        return;
    }
    let x = |b: u64| rect.left() + rect.width() * (b.min(total) as f32 / total as f32);
    for s in segments {
        let end = if s.end == u64::MAX { total } else { s.end + 1 };
        let filled = if s.finished { end } else { (s.start + s.done).min(end) };
        if filled > s.start {
            painter.rect_filled(egui::Rect::from_x_y_ranges(x(s.start)..=x(filled), rect.y_range()), 0.0, if s.active { p.accent } else { p.accent.gamma_multiply(0.75) });
        }
        // Range boundaries, so the split is visible.
        painter.line_segment([egui::Pos2::new(x(s.start), rect.top()), egui::Pos2::new(x(s.start), rect.bottom())], egui::Stroke::new(1.0, p.panel_alt));
        if s.active {
            painter.line_segment([egui::Pos2::new(x(filled), rect.top() - 2.0), egui::Pos2::new(x(filled), rect.bottom() + 2.0)], egui::Stroke::new(2.0, p.warn));
        }
    }
    painter.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
}

/// A visible keyboard focus for widgets the window paints itself (egui draws one only for its
/// own), and a name for screen readers, which can't read painted text.
pub(super) fn accessible(ui: &egui::Ui, resp: &egui::Response, p: &Palette, typ: egui::Role, name: &str, selected: Option<bool>) {
    let name = name.replace('\n', " ");
    resp.widget_info(|| match selected {
        Some(s) => egui::WidgetInfo::selected(typ, true, s, &name),
        None => egui::WidgetInfo::labeled(typ, true, &name),
    });
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect.shrink(1.0), 4.0, egui::Stroke::new(2.0, p.accent_fg), egui::StrokeKind::Inside);
    }
}
