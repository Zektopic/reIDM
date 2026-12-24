//! What the window is drawn with, and what happens when that fails.
//!
//! OpenGL is the way that costs least and works nearly everywhere. On Windows it is also what goes
//! wrong most: old drivers freeze or end the program that uses them, and a server or a remote desktop
//! has none at all. A frozen program can't change its mind, so each start leaves a note saying what
//! it is about to draw with, and takes it away once the window has been drawn for ten seconds. A note
//! still there at the next start means that it ended badly, and the next way is tried, which is then
//! kept.
//!
//! The other ways, Direct3D and Metal, come with `wgpu`. On Linux Mesa has a software renderer behind
//! OpenGL itself (see `main`), and the packages carry OpenGL only.

use crate::prefs::Prefs;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Whether this build has a way beside OpenGL.
macro_rules! others {
    ($($i:item)*) => { $( #[cfg(any(windows, target_os = "macos", feature = "vulkan"))] $i )* };
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Way {
    #[default]
    OpenGl,
    /// The graphics card by the system's own interface.
    Native,
    /// The processor, as if it were a graphics card: slower, and needs no driver.
    Software,
}

/// Those there are here, in the order they are tried.
pub const WAYS: &[Way] = if cfg!(target_os = "macos") {
    &[Way::OpenGl, Way::Native]
} else if cfg!(any(windows, feature = "vulkan")) {
    &[Way::OpenGl, Way::Native, Way::Software]
} else {
    &[Way::OpenGl]
};

impl Way {
    /// As it is called on the command line and in `gui.json`.
    pub fn id(self) -> &'static str {
        match self {
            Way::OpenGl => "opengl",
            Way::Native if cfg!(windows) => "direct3d",
            Way::Native if cfg!(target_os = "macos") => "metal",
            Way::Native => "vulkan",
            Way::Software => "software",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Way::OpenGl => "OpenGL",
            Way::Native if cfg!(windows) => "Direct3D",
            Way::Native if cfg!(target_os = "macos") => "Metal",
            Way::Native => "Vulkan",
            Way::Software => "the processor alone",
        }
    }

    pub fn named(id: &str) -> Option<Way> {
        WAYS.iter().copied().find(|w| w.id().eq_ignore_ascii_case(id.trim()))
    }

    /// What to try once this one has failed; after the last, the first again.
    fn next(self) -> Way {
        let at = WAYS.iter().position(|w| *w == self).map_or(0, |i| i + 1);
        WAYS[at % WAYS.len()]
    }
}

impl Serialize for Way {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.id())
    }
}

/// One this build doesn't have, in a `gui.json` that has been elsewhere, is OpenGL: never a reason to
/// lose the whole file.
impl<'de> Deserialize<'de> for Way {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Way, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(v.as_str().and_then(Way::named).unwrap_or_default())
    }
}

/// What to draw with, given the way chosen and the note the last start left. When that way ended
/// badly, the next one.
fn after(chosen: Way, note: Option<Way>) -> Way {
    if note == Some(chosen) { chosen.next() } else { chosen }
}

/// How long the window is drawn before a way counts as one that works.
const PROVEN: Duration = Duration::from_secs(10);

fn note_path() -> PathBuf {
    crate::prefs::data_dir().join("gui-drawing")
}

/// A start whose outcome isn't known yet: the note is on the disk.
#[derive(Default)]
pub struct Trial {
    path: Option<PathBuf>,
    since: Option<Instant>,
}

impl Trial {
    fn begin(way: Way) -> Trial {
        let path = note_path();
        // On the disk before the driver is touched: a bad one can take the whole computer down.
        let write = || {
            std::fs::create_dir_all(crate::prefs::data_dir())?;
            let mut f = std::fs::File::create(&path)?;
            std::io::Write::write_all(&mut f, way.id().as_bytes())?;
            f.sync_all()
        };
        let written: std::io::Result<()> = write();
        Trial { path: written.is_ok().then_some(path), since: None }
    }

    /// A trial that goes on in the window.
    fn under_way() -> Trial {
        Trial { path: Some(note_path()), since: None }
    }

    /// Asked for with every frame: a driver that is stuck in the first gives no second.
    pub fn drawn(&mut self, ctx: &egui::Context) {
        if self.path.is_none() {
            return;
        }
        let left = PROVEN.saturating_sub(self.since.get_or_insert_with(Instant::now).elapsed());
        if left.is_zero() {
            self.end();
        } else {
            ctx.request_repaint_after(left);
        }
    }

    /// It works, or was closed in good order.
    pub fn end(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// What the window is told of how it came to be.
#[derive(Default)]
pub struct Drawn {
    pub trial: Trial,
    /// A word for the user, when it isn't drawn as it was the last time.
    pub word: Option<String>,
}

/// Open the window with `make`, which is given the way to draw it, and with the next one when that
/// can't even begin. `only`: this way and no other, from the command line, and nothing is remembered.
///
/// `make` says how it ended, and whether the window had come up.
pub fn run<E: std::fmt::Display>(only: Option<Way>, mut make: impl FnMut(Way, Drawn) -> (Result<(), E>, bool)) -> Result<(), E> {
    if let Some(way) = only {
        return make(way, Drawn::default()).0;
    }
    if WAYS.len() == 1 {
        return make(Way::OpenGl, Drawn::default()).0;
    }
    let chosen = Prefs::load().draw_with;
    let note = std::fs::read_to_string(note_path()).ok().and_then(|s| Way::named(&s));
    let mut way = after(chosen, note);
    let mut word = None;
    if way != chosen {
        word = Some(changed(chosen, way));
        remember(way);
    }
    for left in (0..WAYS.len()).rev() {
        let mut trial = Trial::begin(way);
        let began = Instant::now();
        let (r, came_up) = make(way, Drawn { trial: Trial::under_way(), word: word.clone() });
        match r {
            Ok(()) => {
                trial.end();
                return Ok(());
            }
            // It broke while in use. When that was soon, it is another way's turn at the next start.
            Err(e) if came_up => {
                if began.elapsed() < PROVEN {
                    Trial::begin(way);
                }
                return Err(e);
            }
            Err(e) if left == 0 => {
                // None works: begin again with the first another time.
                trial.end();
                remember(Way::OpenGl);
                return Err(e);
            }
            Err(e) => {
                eprintln!("reIDM: the window can't be drawn with {}: {e}", way.label());
                let failed = way;
                way = way.next();
                word = Some(changed(failed, way));
                remember(way);
            }
        }
    }
    unreachable!("the last way returns")
}

fn changed(from: Way, to: Way) -> String {
    format!("reIDM's window could not be drawn with {} on this computer, so it is now drawn with {}. Options › Advanced › This window has the choice.", from.label(), to.label())
}

fn remember(way: Way) {
    let mut p = Prefs::load();
    p.draw_with = way;
    p.save();
    // The window reads the file again as it opens.
    crate::prefs::flush();
}

/// The toolkit's options for drawing in this way.
pub fn set(options: &mut eframe::NativeOptions, way: Way) {
    options.renderer = if way == Way::OpenGl { eframe::Renderer::Glow } else { other() };
    #[cfg(any(windows, target_os = "macos", feature = "vulkan"))]
    if way != Way::OpenGl {
        options.wgpu_options.wgpu_setup = setup(way);
    }
}

#[cfg(not(any(windows, target_os = "macos", feature = "vulkan")))]
fn other() -> eframe::Renderer {
    eframe::Renderer::Glow
}

others! {
    fn other() -> eframe::Renderer {
        eframe::Renderer::Wgpu
    }

    fn setup(way: Way) -> eframe::egui_wgpu::WgpuSetup {
        let mut s = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        s.instance_descriptor.backends = if cfg!(windows) {
            wgpu::Backends::DX12
        } else if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::VULKAN
        };
        // A list and some buttons: not worth waking a laptop's second graphics card for.
        s.power_preference = wgpu::PowerPreference::LowPower;
        if way == Way::Software {
            s.native_adapter_selector = Some(std::sync::Arc::new(|adapters: &[wgpu::Adapter], surface: Option<&wgpu::Surface<'_>>| {
                let fits = |a: &&wgpu::Adapter| a.get_info().device_type == wgpu::DeviceType::Cpu && surface.is_none_or(|s| a.is_surface_supported(s));
                adapters.iter().find(fits).cloned().ok_or_else(|| "this computer has no software renderer".to_string())
            }));
        }
        eframe::egui_wgpu::WgpuSetup::CreateNew(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_that_ended_badly_gives_way_to_the_next() {
        for w in WAYS {
            assert_eq!(after(*w, None), *w, "nothing went wrong");
            assert_eq!(after(*w, Some(*w)), w.next());
            assert_eq!(Way::named(w.id()), Some(*w));
            assert_eq!(Way::named(&w.id().to_uppercase()), Some(*w));
        }
        assert_eq!(WAYS.last().unwrap().next(), Way::OpenGl, "round again, rather than no window");
        if let [first, second, ..] = WAYS {
            assert_eq!(after(*second, Some(*first)), *second, "another was chosen since");
            assert_eq!(first.next(), *second);
        }
    }

    #[test]
    fn a_choice_of_another_computer_costs_nothing_else() {
        for v in ["\"amiga\"", "7", "null", "{}"] {
            assert_eq!(serde_json::from_str::<Way>(v).unwrap(), Way::OpenGl, "{v}");
        }
        for w in WAYS {
            assert_eq!(serde_json::from_str::<Way>(&serde_json::to_string(w).unwrap()).unwrap(), *w);
        }
    }

    /// What `run` tried, and what is remembered after it. `end`: how each way ends, and whether the
    /// window had come up.
    fn tried(end: impl Fn(Way) -> (Result<(), String>, bool)) -> (Vec<Way>, Vec<bool>, Result<(), String>) {
        let (mut ways, mut told) = (Vec::new(), Vec::new());
        let r = run(None, |w, d| {
            assert_eq!(std::fs::read_to_string(note_path()).unwrap(), w.id(), "the note is there before the driver is touched");
            ways.push(w);
            told.push(d.word.is_some());
            end(w)
        });
        (ways, told, r)
    }

    #[test]
    fn what_fails_is_remembered_and_what_works_is_kept() {
        if WAYS.len() == 1 {
            return; // nothing to fall back on in this build
        }
        let _ = std::fs::remove_dir_all(crate::prefs::data_dir());
        let good = |_| (Ok(()), true);
        assert_eq!(tried(good), (vec![Way::OpenGl], vec![false], Ok(())));
        assert!(!note_path().exists(), "closed in good order, however soon");

        // Can't begin: the next at once, which is then the one.
        let no_opengl = |w| if w == Way::OpenGl { (Err("no OpenGL".into()), false) } else { (Ok(()), true) };
        assert_eq!(tried(no_opengl), (vec![Way::OpenGl, Way::Native], vec![false, true], Ok(())));
        assert_eq!(tried(good), (vec![Way::Native], vec![false], Ok(())), "said once");

        // The program ended in the first ten seconds, or was ended: its note is still there.
        std::fs::write(note_path(), Way::Native.id()).unwrap();
        let next = Way::Native.next();
        assert_eq!(tried(good), (vec![next], vec![true], Ok(())));
        assert_eq!(Prefs::load().draw_with, next);

        // It broke in use, soon after it came up: not again in this start, but another way in the next.
        remember(Way::OpenGl);
        assert_eq!(tried(|_| (Err("lost".into()), true)), (vec![Way::OpenGl], vec![false], Err("lost".into())));
        assert_eq!(tried(good).0, [Way::Native]);

        // None works: each once, and an error to show.
        remember(Way::OpenGl);
        assert_eq!(tried(|_| (Err("none".into()), false)).0, WAYS);
        assert_eq!((Prefs::load().draw_with, note_path().exists()), (Way::OpenGl, false));
    }

    #[test]
    fn it_counts_as_working_after_ten_seconds_of_drawing() {
        let ctx = egui::Context::default();
        let mut t = Trial::begin(Way::OpenGl);
        t.drawn(&ctx);
        assert!(note_path().exists());
        t.since = Instant::now().checked_sub(PROVEN);
        t.drawn(&ctx);
        assert!(!note_path().exists());
        let mut none = Trial::default();
        none.drawn(&ctx);
        assert!(none.since.is_none(), "chosen on the command line: nothing to find out");
    }
}
