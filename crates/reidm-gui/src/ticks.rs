//! Long lists of tick boxes — a torrent's files, a page's links, a playlist: Shift+click takes
//! everything in between along, a filter narrows the list, and All, None and Invert mean what
//! the filter shows. What it hides keeps its tick.

use crate::i18n::tr;
use std::sync::Arc;

/// What a list's ticks need between frames, besides the ticks. A new list starts a new one.
#[derive(Default, Clone)]
pub struct Ticks {
    /// The row clicked last: where a range begins.
    anchor: Option<usize>,
    filter: String,
    /// The rows shown for this filter and this many, worked out once: a torrent can hold tens
    /// of thousands of files.
    shown: Option<(String, usize, Arc<[usize]>)>,
}

/// What All, None and Invert make of a tick.
pub type Change = fn(bool) -> bool;

impl Ticks {
    /// The rows to show, of `n`; `row` gives each one's name and size.
    pub fn shown<S: AsRef<str>>(&mut self, n: usize, row: impl Fn(usize) -> (S, Option<u64>)) -> Arc<[usize]> {
        if let Some((f, len, rows)) = &self.shown {
            if *f == self.filter && *len == n {
                return rows.clone();
            }
        }
        let filter = Filter::parse(&self.filter);
        let rows: Arc<[usize]> = (0..n)
            .filter(|i| {
                let (name, size) = row(*i);
                filter.takes(name.as_ref(), size)
            })
            .collect();
        self.shown = Some((self.filter.clone(), n, rows.clone()));
        rows
    }

    /// The filter's field, and the buttons for everything shown.
    pub fn bar(&mut self, ui: &mut egui::Ui) -> Option<Change> {
        let mut change: Option<Change> = None;
        for (name, c) in [(tr("All"), (|_| true) as Change), (tr("None"), |_| false), (tr("Invert"), |on| !on)] {
            if ui.button(name).clicked() {
                change = Some(c);
            }
        }
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tr("Filter")).desired_width(160.0))
            .on_hover_text("Words of the name, *.flac for a type, >100MB or <5MB for a size. The buttons are for what is shown; with Shift, a click ticks everything from the last one clicked.");
        change
    }

    /// The box of a row, which is ticked or not. `name` is what a screen reader says, for
    /// a box whose `text` doesn't; `set` is given every row a click changes.
    pub fn tick(&mut self, ui: &mut egui::Ui, shown: &[usize], (i, on): (usize, bool), text: impl Into<egui::WidgetText>, name: &str, mut set: impl FnMut(usize, bool)) -> egui::Response {
        let mut now = on;
        let r = ui.checkbox(&mut now, text.into());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), now, name));
        if r.changed() {
            let shift = ui.input(|i| i.modifiers.shift);
            self.clicked(shown, i, shift).iter().for_each(|j| set(*j, now));
        }
        r
    }

    /// The rows that take the new state of row `i`: with Shift, all those shown from the one
    /// clicked before.
    fn clicked<'a>(&mut self, shown: &'a [usize], i: usize, shift: bool) -> &'a [usize] {
        let at = |row: usize| shown.binary_search(&row).ok();
        let from = self.anchor.replace(i).filter(|_| shift).and_then(at);
        match (at(i), from) {
            (Some(b), Some(a)) => &shown[a.min(b)..=a.max(b)],
            (Some(b), None) => &shown[b..=b],
            _ => &[],
        }
    }
}

/// A filter as typed: every part of it has to fit.
struct Filter {
    words: Vec<String>,
    /// `*.flac`: the name's end; any one of several.
    ends: Vec<String>,
    over: Option<u64>,
    under: Option<u64>,
}

impl Filter {
    fn parse(text: &str) -> Filter {
        let mut f = Filter { words: Vec::new(), ends: Vec::new(), over: None, under: None };
        let text = text.to_lowercase();
        let mut parts = text.split_whitespace().peekable();
        while let Some(p) = parts.next() {
            if let Some(sign) = p.chars().next().filter(|c| matches!(c, '<' | '>')) {
                // `> 100 MB` is written with blanks as often as without.
                let mut size = p[1..].to_string();
                while let Some(next) = parts.next_if(|n| bytes(&size).is_none() || matches!(*n, "b" | "kb" | "mb" | "gb" | "tb")) {
                    size.push_str(next);
                }
                match sign {
                    '>' => f.over = bytes(&size).or(f.over),
                    _ => f.under = bytes(&size).or(f.under),
                }
            } else if let Some(end) = p.strip_prefix('*').filter(|e| !e.is_empty()) {
                f.ends.push(end.to_string());
            } else if p != "*" {
                f.words.push(p.to_string());
            }
        }
        f
    }

    fn takes(&self, name: &str, size: Option<u64>) -> bool {
        let name = name.to_lowercase();
        self.words.iter().all(|w| name.contains(w))
            && (self.ends.is_empty() || self.ends.iter().any(|e| name.ends_with(e)))
            // A size nobody knows is neither.
            && self.over.is_none_or(|n| size.is_some_and(|s| s > n))
            && self.under.is_none_or(|n| size.is_some_and(|s| s < n))
    }
}

/// `1.5gb` → bytes, in the decimal units the window shows.
fn bytes(s: &str) -> Option<u64> {
    let unit = s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',');
    let n: f64 = s[..s.len() - unit.len()].replace(',', ".").parse().ok()?;
    let by = match unit {
        "" | "b" => 1.0,
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "g" | "gb" => 1e9,
        "t" | "tb" => 1e12,
        _ => return None,
    };
    Some((n * by) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: [(&str, Option<u64>); 5] = [("CD1/01 Intro.flac", Some(5_000_000)), ("CD1/02 Song.FLAC", Some(40_000_000)), ("CD1/cover.jpg", Some(200_000)), ("CD2/01 Song.mp3", Some(8_000_000)), ("CD2/info.txt", None)];

    fn shown(filter: &str) -> Vec<usize> {
        let mut t = Ticks { filter: filter.into(), ..Default::default() };
        t.shown(FILES.len(), |i| FILES[i]).to_vec()
    }

    #[test]
    fn the_filter_takes_words_types_and_sizes() {
        assert_eq!(shown(""), [0, 1, 2, 3, 4]);
        assert_eq!(shown(" song "), [1, 3]);
        assert_eq!(shown("cd1 song"), [1], "both words");
        assert_eq!(shown("*.flac"), [0, 1]);
        assert_eq!(shown("*.flac *.mp3 song"), [1, 3], "either type");
        for f in [">6MB", "> 6 mb", ">6000 KB", ">6000000"] {
            assert_eq!(shown(f), [1, 3], "{f}");
        }
        assert_eq!(shown("<1mb"), [2], "not one whose size nobody knows");
        assert_eq!(shown(">1mb <10mb cd2"), [3]);
        assert_eq!(shown(">"), [0, 1, 2, 3, 4], "still being typed");
        assert_eq!(shown("*"), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn shift_takes_what_is_shown_in_between() {
        let mut t = Ticks::default();
        let all: Vec<usize> = (0..10).collect();
        assert_eq!(t.clicked(&all, 3, true), [3], "nothing was clicked before");
        assert_eq!(t.clicked(&all, 6, true), [3, 4, 5, 6]);
        assert_eq!(t.clicked(&all, 4, true), [4, 5, 6], "upwards, from the last one clicked");
        assert_eq!(t.clicked(&all, 8, false), [8]);
        // Under a filter, the rows it hides are left as they are.
        assert_eq!(t.clicked(&[1, 5, 8, 9], 1, true), [1, 5, 8]);
        assert_eq!(t.clicked(&[2, 5], 5, true), [5], "the one before is hidden now");
    }

    #[test]
    fn fifty_thousand_files_are_filtered_once() {
        let names: Vec<String> = (0..50_000).map(|i| format!("cd{}/file {i}.bin", i / 100)).collect();
        let mut t = Ticks { filter: "cd7/".into(), ..Default::default() };
        let asked = std::cell::Cell::new(0);
        for _ in 0..100 {
            let rows = t.shown(names.len(), |i| {
                asked.set(asked.get() + 1);
                (&names[i], None)
            });
            assert_eq!(rows.len(), 100);
        }
        assert_eq!(asked.get(), 50_000);
    }
}
