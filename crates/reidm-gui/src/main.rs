//! reIDM desktop application.
//!
//! The window is a front-end for the reIDM daemon: it starts one if none is running, then reads
//! the download list over the daemon's local JSON API. Downloads therefore continue when the
//! window is closed, and the browser extension talks to the same daemon.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The settings test fixtures are large `json!` literals.
#![recursion_limit = "256"]

mod api;
mod app;
mod autostart;
mod checksum;
mod clip;
mod drawing;
mod dropped;
mod front;
mod i18n;
mod icons;
mod links;
mod model;
mod notify;
mod opened;
mod opens;
mod options;
mod picker;
mod playlist;
mod torrent;
mod prefs;
mod presence;
mod queue;
mod room;
mod sound;
mod taskbar;
mod theme;
mod ticks;
mod tray;
mod view;
mod when_done;
mod worker;

/// A PNG as straight RGBA8, with its width and height.
pub(crate) fn decode_png(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => {
            let n = info.buffer_size() / 3;
            let mut out = Vec::with_capacity(n * 4);
            for i in 0..n {
                out.extend_from_slice(&[buf[i * 3], buf[i * 3 + 1], buf[i * 3 + 2], 255]);
            }
            out
        }
        _ => return None,
    };
    Some((rgba, info.width, info.height))
}

/// The window/taskbar icon, decoded from the PNG shipped in the repository.
fn window_icon() -> Option<egui::IconData> {
    const PNG: &[u8] = include_bytes!("../../../packaging/icon/reidm-256.png");
    let (rgba, width, height) = decode_png(PNG)?;
    Some(egui::IconData { rgba, width, height })
}

fn main() -> eframe::Result<()> {
    // Not `args()`, which stops the program at a file name that isn't Unicode.
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let background = args.iter().any(|a| a == "--background");

    // `--background` is what the login autostart runs: make sure the service is up, then exit
    // without showing a window. With a window, the poller starts the service instead, so the
    // window shows at once and says what it is waiting for.
    if background {
        if let Err(e) = api::ensure_daemon() {
            eprintln!("reIDM: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // What the installer runs for its box about links, and the uninstaller to take it back.
    for (switch, on) in [("--register-links", true), ("--unregister-links", false)] {
        if args.iter().any(|a| a == switch) {
            if let Err(e) = links::set(on) {
                eprintln!("reIDM: {e}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }

    // `--renderer direct3d`: drawn with that for once, to find out what a computer's drivers can do.
    let renderer = match args.iter().position(|a| a == "--renderer").map(|i| args.get(i + 1)) {
        None => args.iter().find_map(|a| a.strip_prefix("--renderer=")).map(str::to_string),
        Some(given) => Some(given.cloned().unwrap_or_default()),
    };
    let renderer = match renderer.as_deref().map(|r| (r, drawing::Way::named(r))) {
        None => None,
        Some((_, Some(way))) => Some(way),
        Some((r, None)) => {
            let there: Vec<&str> = drawing::WAYS.iter().map(|w| w.id()).collect();
            eprintln!("reIDM: {r:?} is nothing to draw the window with; here there is {}", there.join(", "));
            std::process::exit(2);
        }
    };

    // Links and files to add, when a desktop or another program starts reIDM with them.
    let opened = opened::from_args(&args);

    // Held until this window closes: opening reIDM again, as people do to get a window back from
    // the notification area, shows the one there is.
    let _only = match one_window(&reidm_core::default_data_dir()) {
        Ok(lock) => lock,
        Err(AlreadyOpen) => {
            if let Err(e) = opened::hand_over(&reidm_core::default_data_dir(), &opened) {
                eprintln!("reIDM: its window is open already, and could not be given what to add: {e}");
            }
            taskbar::let_others_come_forward();
            if let Err(e) = api::show_open_window() {
                eprintln!("reIDM: its window is open already, and could not be brought forward: {e}");
            }
            return Ok(());
        }
    };

    if reidm_core::portable_dir().is_none() {
        std::thread::spawn(|| {
            autostart::mend();
            links::mend();
        });
    }

    let dark = args.iter().any(|a| a == "--dark");
    // Drawn without the graphics card: chosen in Options, or once with `--software` for a window
    // that doesn't draw. Mesa's software renderer is used for OpenGL when this is set before the
    // first context is made, which is now; nothing else runs yet to read the environment.
    #[cfg(all(unix, not(target_os = "macos")))]
    let software = args.iter().any(|a| a == "--software") || prefs::Prefs::load().software_drawing;
    #[cfg(all(unix, not(target_os = "macos")))]
    if software {
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 640.0])
        .with_min_inner_size([720.0, 420.0])
        .with_title("reIDM");
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    // Not `HardwareAcceleration::Off` as well: that asks EGL for a "slow" configuration, which
    // Mesa's software renderer needn't offer, and the window would then not open at all.
    let shown = drawing::run(renderer, |way, drawn| {
        let mut options = eframe::NativeOptions { viewport: viewport.clone(), persistence_path: Some(prefs::window_state_path()), ..Default::default() };
        drawing::set(&mut options, way);
        let came_up = std::rc::Rc::new(std::cell::Cell::new(false));
        let (up, opened) = (came_up.clone(), opened.clone());
        let shown = eframe::run_native(
            "reIDM",
            options,
            Box::new(move |cc| {
                up.set(true);
                Ok(Box::new(app::App::new(cc, dark, opened, drawn)))
            }),
        );
        (shown, came_up.get())
    });
    prefs::flush();
    // A Windows program has nowhere to print to: without this, reIDM on a computer with no
    // OpenGL 2 (a virtual machine, a remote desktop, a missing graphics driver) did nothing at all.
    #[cfg(windows)]
    if let Err(e) = &shown {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("reIDM")
            .set_description(format!(
                "reIDM's window could not be opened: {e}\n\nIt needs OpenGL 2 or Direct3D 12, which come with Windows and the graphics card's driver: installing or updating that usually helps.\n\nDownloads work without the window. To see them in your browser, run this in a terminal:\n\n    reidm ui"
            ))
            .show();
    }
    shown
}

/// Another window already has this data folder's list open.
struct AlreadyOpen;

/// Take the window's place for the list in `data`. `Ok(None)` when that can't be found out (a
/// folder that can't be written): better a second window than none.
fn one_window(data: &std::path::Path) -> Result<Option<std::fs::File>, AlreadyOpen> {
    let _ = std::fs::create_dir_all(data);
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join("window.lock")) else { return Ok(None) };
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Err(AlreadyOpen),
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_has_one_window_at_a_time() {
        let d = std::env::temp_dir().join(format!("reidm-gui-one-{}", std::process::id()));
        let first = one_window(&d);
        assert!(matches!(first, Ok(Some(_))));
        assert!(matches!(one_window(&d), Err(AlreadyOpen)), "while the first is open");
        drop(first);
        assert!(matches!(one_window(&d), Ok(Some(_))), "and again once it has closed");
        let _ = std::fs::remove_dir_all(&d);
    }
}
