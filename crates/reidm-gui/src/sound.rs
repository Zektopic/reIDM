//! Sounds when a download finishes or fails: reIDM's own chime, or a file of the user's. Played by
//! the system's own player — `afplay` on macOS, PipeWire's, PulseAudio's or ALSA's on Linux,
//! Windows' sound player through PowerShell — so no audio library is built in.

use crate::prefs::Sound;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A short chime as a 16-bit mono WAV: two rising notes for a finished download, two falling
/// ones for a failure. Each note fades in and out, so it doesn't click.
pub fn chime(failed: bool) -> Vec<u8> {
    const RATE: u32 = 44_100;
    let notes: [(f32, f32); 2] = if failed { [(659.25, 0.14), (440.0, 0.22)] } else { [(880.0, 0.12), (1318.5, 0.22)] };
    let mut samples: Vec<i16> = Vec::new();
    for (freq, secs) in notes {
        let n = (RATE as f32 * secs) as usize;
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let fade = (i.min(n - i) as f32 / (RATE as f32 * 0.012)).min(1.0);
            let v = (t * freq * std::f32::consts::TAU).sin() * 0.35 * fade;
            samples.push((v * i16::MAX as f32) as i16);
        }
    }
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

fn on_path(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(&exe)).find(|p| p.is_file()))
}

/// The command that plays `file` here, if there is one.
pub fn player(file: &Path) -> Option<std::process::Command> {
    if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("/usr/bin/afplay");
        c.arg(file);
        return Some(c);
    }
    if cfg!(windows) {
        // The path goes in the environment, not the script, so no name can break the quoting.
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", "(New-Object Media.SoundPlayer $env:REIDM_SOUND).PlaySync()"]);
        c.env("REIDM_SOUND", file);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        return Some(c);
    }
    let (exe, args): (PathBuf, &[&str]) = if let Some(p) = on_path("pw-play") {
        (p, &[])
    } else if let Some(p) = on_path("paplay") {
        (p, &[])
    } else {
        (on_path("aplay")?, &["-q"])
    };
    let mut c = std::process::Command::new(exe);
    c.args(args).arg(file);
    Some(c)
}

static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// Play `sound` for a finished (or failed) download, in the background; at most one sound every
/// two seconds, so a batch finishing together chimes once.
pub fn play(sound: &Sound, failed: bool) {
    let file = match sound {
        Sound::Off => return,
        Sound::File(f) => f.clone(),
        Sound::Chime => {
            let f = reidm_core::default_data_dir().join(if failed { "chime-failed.wav" } else { "chime-done.wav" });
            let want = chime(failed);
            if std::fs::read(&f).ok().as_deref() != Some(want.as_slice()) {
                let _ = std::fs::create_dir_all(f.parent().unwrap_or(Path::new(".")));
                if std::fs::write(&f, want).is_err() {
                    return;
                }
            }
            f
        }
    };
    {
        let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        *last = Some(Instant::now());
    }
    std::thread::spawn(move || {
        if let Some(mut c) = player(&file) {
            c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            if let Ok(mut child) = c.spawn() {
                let _ = child.wait();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chime_is_a_well_formed_wav() {
        for failed in [false, true] {
            let w = chime(failed);
            assert_eq!(&w[0..4], b"RIFF");
            assert_eq!(&w[8..16], b"WAVEfmt ");
            assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
            assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
            let secs = (w.len() - 44) as f32 / (44_100.0 * 2.0);
            assert!((0.3..0.5).contains(&secs), "{secs}s");
        }
        assert_ne!(chime(false), chime(true), "a failure sounds different");
    }
}
