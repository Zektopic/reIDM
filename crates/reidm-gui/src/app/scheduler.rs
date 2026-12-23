//! The queues with their schedules, and the speed limiter.

use super::*;

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

impl App {
    /// *Queues and schedules*: *Download Later* and every named queue, each with its own
    /// schedule; a named queue also has a speed limit its downloads share and a cap on how many
    /// run at once.
    pub(super) fn scheduler_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.sched.open {
            return;
        }
        let mut open = true;
        let mut save = false;
        let mut now: Option<(u32, String, bool)> = None;
        let counts = self.vm.counts.clone();
        let s = &mut self.sched;
        window("Queues and schedules").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(620.0);
            ui.horizontal_top(|ui| {
                // The queues, down the left.
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    for (i, f) in s.forms.iter().enumerate() {
                        let n = if f.id == 1 { counts.queued } else { counts.named.get(&f.id).copied().unwrap_or(0) };
                        if ui.selectable_label(s.sel == i, format!("{}  ({n})", f.name)).clicked() {
                            s.sel = i;
                        }
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("New queue").clicked() {
                            let id = s.next_id;
                            s.next_id += 1;
                            let mut name = format!("Queue {id}");
                            while s.forms.iter().any(|f| f.name.eq_ignore_ascii_case(&name)) {
                                name.push('+');
                            }
                            s.forms.push(QueueForm::new(id, &name, false, None, None, &[]));
                            s.sel = s.forms.len() - 1;
                        }
                        if ui.add_enabled(s.sel > 0, egui::Button::new(tr("Delete"))).on_hover_text("Its downloads move to Download Later").clicked() {
                            s.forms.remove(s.sel);
                            s.sel -= 1;
                        }
                    });
                });
                ui.add_space(14.0);
                // The queue picked, on the right.
                ui.vertical(|ui| {
                    let Some(f) = s.forms.get_mut(s.sel) else { return };
                    if f.id == 1 {
                        ui.label(RichText::new(tr("Download Later")).strong());
                        label(ui, p, "Everything added with Download Later, or right-click › Add to the scheduled queue.");
                    } else {
                        ui.horizontal(|ui| {
                            label(ui, p, "Name");
                            ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(220.0).char_limit(60));
                        });
                    }
                    ui.add_space(6.0);
                    ui.checkbox(&mut f.enabled, RichText::new("Start and stop it on a schedule").strong());
                    ui.add_enabled_ui(f.enabled, |ui| {
                        ui.horizontal(|ui| {
                            label(ui, p, "Start at");
                            ui.add_sized(Vec2::new(70.0, 24.0), egui::TextEdit::singleline(&mut f.start).hint_text("02:00"));
                            ui.add_space(12.0);
                            ui.checkbox(&mut f.use_stop, "Stop at");
                            ui.add_enabled(f.use_stop, egui::TextEdit::singleline(&mut f.stop).desired_width(70.0).hint_text("07:00"));
                        });
                        label(ui, p, "Local time, 24-hour clock. A stop time earlier than the start time means the next morning.");
                        ui.horizontal(|ui| {
                            label(ui, p, "On");
                            for (i, d) in DAYS.iter().enumerate() {
                                ui.toggle_value(&mut f.days[i], *d);
                            }
                        });
                    });
                    if f.id != 1 {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut f.limit_on, "Limit this queue's speed to");
                            ui.add_enabled(f.limit_on, egui::DragValue::new(&mut f.limit_kb).range(1..=10_000_000).suffix(" KB/s"));
                        });
                        ui.horizontal(|ui| {
                            label(ui, p, "Downloads at once");
                            ui.add(egui::DragValue::new(&mut f.at_once).range(0..=64));
                            label(ui, p, if f.at_once == 0 { "(up to the overall limit)" } else { "" });
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Start now").clicked() {
                            now = Some((f.id, f.name.clone(), true));
                        }
                        if ui.button("Stop now").clicked() {
                            now = Some((f.id, f.name.clone(), false));
                        }
                    });
                });
            });
            if let Some(e) = &s.error {
                ui.label(RichText::new(e).color(p.err).size(12.0));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Save"))).clicked() {
                    save = true;
                }
                if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Cancel"))).clicked() {
                    s.open = false;
                }
            });
        });
        if save {
            let s = &mut self.sched;
            let bad = s.forms.iter().position(|f| f.enabled && f.days.iter().all(|d| !*d)).map(|i| (i, format!("Pick at least one day for {}", s.forms[i].name)));
            let bad = bad.or_else(|| s.forms.iter().position(|f| f.name.trim().is_empty()).map(|i| (i, "Give the queue a name".to_string())));
            if let Some((i, e)) = bad {
                s.sel = i;
                s.error = Some(e);
            } else {
                let schedule = s.forms[0].schedule();
                let queues: Vec<serde_json::Value> = s.forms[1..]
                    .iter()
                    .map(|f| {
                        serde_json::json!({
                            "id": f.id,
                            "name": f.name.trim(),
                            "schedule": f.schedule(),
                            "speed_limit": if f.limit_on { u64::from(f.limit_kb) * 1024 } else { 0 },
                            "max_concurrent": f.at_once,
                        })
                    })
                    .collect();
                s.open = false;
                self.save_settings(serde_json::json!({ "schedule": schedule, "queues": queues }), move |app, r| match r {
                    Ok(()) => app.toast("Queues saved"),
                    Err(e) => {
                        // Back to the dialog, as edited, to put it right.
                        app.sched.open = true;
                        app.sched.error = Some(e);
                    }
                });
            }
        }
        if let Some((id, name, start)) = now {
            self.queue_id_now(id, name, start);
        }
        if !open {
            self.sched.open = false;
        }
    }

    pub(super) fn limiter_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.limiter.open {
            return;
        }
        let mut open = true;
        let mut save = false;
        let l = &mut self.limiter;
        window("Speed limiter").open(&mut open).show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut l.on, "Limit the total download speed to");
                ui.add_enabled(l.on, egui::DragValue::new(&mut l.kb).range(1..=10_000_000).suffix(" KB/s"));
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                label(ui, p, "Presets");
                for (txt, kb) in [("256 KB/s", 256), ("512 KB/s", 512), ("1 MB/s", 1024), ("5 MB/s", 5120), ("10 MB/s", 10240)] {
                    if ui.small_button(txt).clicked() {
                        l.kb = kb;
                        l.on = true;
                    }
                }
            });
            label(ui, p, "Shared by every download and connection, and applied immediately. A single download can have its own lower limit in its Properties.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Save"))).clicked() {
                    save = true;
                }
                if ui.add_sized(Vec2::new(90.0, 28.0), egui::Button::new(tr("Cancel"))).clicked() {
                    l.open = false;
                }
            });
        });
        if save {
            let (on, kb) = (self.limiter.on, self.limiter.kb);
            self.limiter.open = false;
            self.save_settings(serde_json::json!({ "limit_enabled": on, "speed_limit": kb as u64 * 1024 }), move |app, r| match r {
                Ok(()) => app.toast(if on { format!("Total speed limited to {kb} KB/s") } else { "Speed limiter off".into() }),
                Err(e) => {
                    app.limiter.open = true;
                    app.toast(format!("Could not save: {e}"));
                }
            });
        }
        if !open {
            self.limiter.open = false;
        }
    }
}
