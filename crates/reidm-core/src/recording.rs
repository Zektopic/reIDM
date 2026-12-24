//! *Stop and keep*: the end of a live recording, by hand. yt-dlp is asked to end rather than killed, so
//! that ffmpeg writes the last of its file, and what was recorded becomes the download's finished file.

use crate::media::{self, Media};
use crate::{Item, Live, Manager, Status};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// What the finished file is called while ffmpeg writes it.
pub(crate) const MAKING: &str = "reidm-finished";

/// How long yt-dlp and its ffmpeg have to end by themselves.
const GOODBYE: Duration = Duration::from_secs(15);

impl Item {
    /// It records something live at this moment, so [`Manager::stop_and_keep`] can end it.
    pub fn is_recording(&self) -> bool {
        self.recording && self.status == Status::Running
    }
}

impl Manager {
    /// End a live recording and make what there is of it the finished download.
    pub fn stop_and_keep(&self, id: u64) -> Result<()> {
        let db = self.0.db.lock().unwrap();
        let live = self.0.live.lock().unwrap();
        let (Some(l), true) = (live.get(&id), db.items.get(&id).is_some_and(|i| i.is_recording())) else {
            bail!("download {id} isn't recording anything live, so there is nothing to stop and keep");
        };
        if l.keep.load(Ordering::SeqCst) {
            return Ok(());
        }
        if l.cancel.load(Ordering::SeqCst) {
            bail!("download {id} is being stopped already");
        }
        // Before the stop: whoever sees that sees this.
        l.keep.store(true, Ordering::SeqCst);
        l.requeue.store(false, Ordering::SeqCst);
        l.cancel.set();
        Ok(())
    }

    /// Turn what is in `work` into the finished file, still in `work` or already under `named`, and say
    /// where it is. Nothing of the recording goes before that file is whole.
    pub(crate) async fn finish_recording(&self, id: u64, media: &Media, work: &Path, named: &Path, live: &Live) -> Result<PathBuf> {
        self.set_note(id, Some("finishing the recording"));
        // Several, and one can't say which of them belong together: the largest is the recording, and the
        // others are kept beside it, as Pause does.
        let mut pieces = media::recorded_in(work)?;
        pieces.sort_by_key(|p| std::cmp::Reverse(p.len));
        let Some(piece) = (!pieces.is_empty()).then(|| pieces.remove(0)) else {
            // It ended by itself in the same moment, and the file has its place.
            if named.is_file() {
                return Ok(named.to_path_buf());
            }
            bail!("nothing had been recorded yet");
        };
        let want = named.extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_string();
        let whole = work.join(format!("{MAKING}.{want}"));
        let made = match media::ffmpeg(&self.http(), self.data_dir()).await {
            Ok(Some(f)) => remux(&media::ffmpeg_program(&f), &piece.path, &whole, media.audio.as_deref(), piece.len, live).await,
            Ok(None) => Err(anyhow::anyhow!("there is no ffmpeg")),
            Err(e) => Err(e),
        };
        let (from, to) = match made {
            Ok(()) => (whole, named.to_path_buf()),
            Err(e) => {
                // It plays as it is.
                tracing::info!("download {id}: the recording stays as it was written: {e:#}");
                let _ = std::fs::remove_file(&whole);
                (piece.path.clone(), named.with_extension(&piece.ext))
            }
        };
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let to = if to.exists() { me.rename_target(id, &to) } else { to };
            media::move_file(&from, &to)?;
            let _ = std::fs::remove_file(&piece.path);
            Ok(to)
        })
        .await
        .context("the recording could not be put into its place")?
    }
}

/// Put the recording `from` into the container that `to` is named for, without changing picture or sound;
/// for `audio`, only the sound, in that format.
async fn remux(ffmpeg: &Path, from: &Path, to: &Path, audio: Option<&str>, len: u64, live: &Live) -> Result<()> {
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(from);
    match audio {
        Some("m4a") => cmd.args(["-map", "0:a:0", "-c", "copy"]),
        Some(_) => cmd.args(["-map", "0:a:0"]),
        // Not the data streams that a broadcast has beside them, which MP4 can't hold.
        None => cmd.args(["-map", "0:v?", "-map", "0:a?", "-c", "copy"]),
    };
    cmd.arg(to).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().with_context(|| format!("cannot run {}", ffmpeg.display()))?;
    let status = loop {
        tokio::select! {
            s = child.wait() => break s?,
            _ = tokio::time::sleep(Duration::from_millis(250)) => if live.removed.lock().unwrap().is_some() {
                let _ = child.kill().await;
                bail!("the download was removed");
            }
        }
    };
    if !status.success() {
        bail!("ffmpeg ended with {status}");
    }
    let got = std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
    // The way it is wrapped takes some room, never most of it: ffmpeg gave up somewhere on the way.
    if got == 0 || audio.is_none() && got < len / 2 {
        bail!("ffmpeg made only {got} bytes of {len}");
    }
    Ok(())
}

/// Ask yt-dlp and its ffmpeg to end, as Ctrl+C in a terminal would, and end them if they don't. On Windows
/// a program without a console can't be asked.
pub(crate) async fn end_gently(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(group) = child.id().and_then(|p| libc::pid_t::try_from(p).ok()) {
        // SAFETY: killpg only sends a signal; the group is the one this child leads, and it was not waited for.
        unsafe {
            libc::killpg(group, libc::SIGINT);
        }
        let until = Instant::now() + GOODBYE;
        while Instant::now() < until && !matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The leader has gone and was reaped; ffmpeg may still be at it.
        // SAFETY: as above. A group's number isn't given out again while one of it is left; signal 0 only asks.
        while Instant::now() < until && unsafe { libc::killpg(group, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if unsafe { libc::killpg(group, 0) } == 0 {
            // SAFETY: as above.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (GOODBYE, Instant::now());
    media::kill_tree(child).await;
}
