//! Playing a file while it is still being downloaded: its bytes from any place on, as they come. What
//! isn't there yet is waited for, and a connection goes to fetch it from there.
//!
//! The part file has its full size from the start and zeros where nothing was written. A player
//! must never see those: what is read counts only if the list says, before and after, that all of it
//! was written.

use super::*;
use futures_util::stream::{self, Stream};

/// A range that begins this close before what is asked for gets there by itself soon enough.
const NEAR: u64 = 1 << 20;
const PIECE: u64 = 256 << 10;
const LOOK_AGAIN: Duration = Duration::from_millis(150);

/// How many bytes from `pos` on are written, one range after another.
fn there(segs: &[Segment], pos: u64) -> u64 {
    let mut at = pos;
    while let Some(s) = segs.iter().find(|s| s.start <= at && at < s.start + s.done) {
        at = s.start + s.done;
    }
    at - pos
}

impl Plan {
    /// The range to break off for a player that waits at [`Plan::wanted`], when nobody is about to
    /// get there.
    pub(crate) fn out_of_turn(&self) -> Option<usize> {
        let w = self.wanted?;
        let i = self.segs.iter().position(|s| !s.complete() && s.end != u64::MAX && s.start <= w && w <= s.end)?;
        let s = &self.segs[i];
        let at = s.start + s.done + s.claimed;
        (w >= at && (!s.active || w - at > NEAR)).then_some(i)
    }

    /// Take the range the player waits for: from there on, leaving what is before it to be fetched later.
    pub(crate) fn claim_wanted(&mut self) -> Option<usize> {
        let i = self.out_of_turn()?;
        let w = self.wanted?;
        let s = &mut self.segs[i];
        if !s.active && w - (s.start + s.done) <= NEAR {
            s.active = true;
            return Some(i);
        }
        let piece = Segment { active: true, ..Segment::new(w, s.end) };
        s.end = w - 1;
        self.segs.push(piece);
        Some(self.segs.len() - 1)
    }
}

/// A download that can be played now.
#[derive(Debug, Clone)]
pub struct Playable {
    pub id: u64,
    pub name: String,
    pub size: u64,
}

impl Manager {
    /// Whether download `id` can be played, finished or not. One that has stopped is resumed, as there
    /// is nothing to wait for otherwise.
    pub async fn playable(&self, id: u64) -> Result<Playable> {
        let end = Instant::now() + Duration::from_secs(20);
        let mut asked = false;
        loop {
            let it = self.get(id).ok_or_else(|| anyhow!("there is no download #{id}"))?;
            let done = it.status == Status::Done;
            if !matches!(Category::of(&it.path.to_string_lossy()), Category::Video | Category::Music) {
                bail!("this is no video or music");
            }
            if !done && (it.request.media.is_some() || it.request.torrent.is_some() || ftp::is_ftp(&it.request.url)) {
                bail!("this can be played once it is finished: only files from a web server can be sooner");
            }
            if let Some(size) = it.size.filter(|s| *s > 0) {
                if !done && matches!(it.status, Status::Paused | Status::Failed(_)) && !asked {
                    self.resume(id)?;
                }
                return Ok(Playable { id, size, name: it.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() });
            }
            if !asked {
                asked = true;
                if matches!(it.status, Status::Paused | Status::Failed(_)) {
                    self.resume(id)?;
                }
            } else if let Status::Failed(why) = &it.status {
                bail!("{why}");
            }
            if Instant::now() > end {
                bail!("the server hasn't said yet how large the file is; try again when the download has begun");
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// The bytes `from` to `to` of what `p` is. Dropped, it stops waiting; so it does when `stop`
    /// says that the service stops, which would otherwise wait for the player.
    pub fn play(&self, p: &Playable, from: u64, to: u64, stop: tokio::sync::watch::Receiver<bool>) -> impl Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static {
        let (me, id, size) = (self.clone(), p.id, p.size);
        stream::unfold(Some(from), move |at| {
            let (me, mut stop) = (me.clone(), stop.clone());
            async move {
                let at = at.filter(|a| *a <= to)?;
                let r = tokio::select! {
                    r = me.play_piece(id, size, at, (to - at + 1).min(PIECE)) => r,
                    Ok(_) = stop.wait_for(|s| *s) => Err(std::io::Error::other("reIDM is closing")),
                };
                // After an error there is nothing more.
                let next = r.as_ref().ok().map(|b| at + b.len() as u64);
                Some((r, next))
            }
        })
    }

    /// Where the download's bytes are, and how many are there from `pos` on. With none, it is asked
    /// to fetch them next.
    fn written(&self, id: u64, size: u64, pos: u64) -> std::io::Result<(PathBuf, u64)> {
        let over = |why: String| std::io::Error::other(why);
        let db = self.0.db.lock().unwrap();
        let it = db.items.get(&id).ok_or_else(|| over("the download was removed".into()))?;
        if it.size.is_some_and(|s| s != size) {
            return Err(over("the file on the server is another one now".into()));
        }
        if it.status == Status::Done || it.placed {
            return Ok((it.path.clone(), size - pos));
        }
        if let Status::Failed(why) = &it.status {
            return Err(over(why.clone()));
        }
        let part = it.part.clone().unwrap_or_default();
        Ok(match self.0.live.lock().unwrap().get(&id) {
            Some(l) => {
                let mut p = l.plan.lock().unwrap();
                let n = there(&p.segs, pos);
                if n == 0 && it.resumable && size >= MIN_SPLIT {
                    p.wanted = Some(pos);
                }
                (part, n)
            }
            None => (part, there(&it.segments, pos)),
        })
    }

    async fn play_piece(&self, id: u64, size: u64, pos: u64, most: u64) -> std::io::Result<Vec<u8>> {
        let mut unread = 0;
        loop {
            let (path, n) = self.written(id, size, pos)?;
            let n = n.min(most);
            if n > 0 {
                let got = tokio::task::spawn_blocking(move || {
                    use std::io::{Read, Seek};
                    let mut f = std::fs::File::open(path)?;
                    f.seek(std::io::SeekFrom::Start(pos))?;
                    let mut b = vec![0; n as usize];
                    f.read_exact(&mut b).map(|_| b)
                })
                .await
                .map_err(std::io::Error::other)?;
                match got {
                    // Started again from the beginning meanwhile, these were the new file's zeros.
                    Ok(b) if self.written(id, size, pos)?.1 >= n => return Ok(b),
                    Ok(_) => {}
                    // Moved into place just now, perhaps: looked up again.
                    Err(e) if unread >= 20 => return Err(e),
                    Err(_) => unread += 1,
                }
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_s_range_is_broken_off_where_it_waits() {
        const MB: u64 = 1 << 20;
        let seg = |a: u64, b: u64, done: u64, active: bool| Segment { done, active, ..Segment::new(a, b) };
        let mut p = Plan { segs: vec![seg(0, 50 * MB - 1, 2 * MB, true), seg(50 * MB, 100 * MB - 1, 0, false)], ..Default::default() };
        assert_eq!(there(&p.segs, MB), MB);
        assert_eq!(there(&p.segs, 3 * MB), 0);
        assert_eq!(p.out_of_turn(), None, "nobody asks");
        p.wanted = Some(MB);
        assert_eq!(p.out_of_turn(), None, "it is there");
        p.wanted = Some(2 * MB + 5);
        assert_eq!(p.out_of_turn(), None, "it comes next");
        p.wanted = Some(100 * MB - 10);
        assert_eq!(p.claim_wanted(), Some(2), "the end, where an MP4 may have its index");
        assert_eq!((p.segs[1].end, p.segs[2].start, p.segs[2].end), (100 * MB - 11, 100 * MB - 10, 100 * MB - 1));
        assert_eq!(p.out_of_turn(), None, "somebody is there now");
        p.wanted = Some(30 * MB);
        assert_eq!(p.claim_wanted(), Some(3));
        p.wanted = Some(50 * MB);
        assert_eq!(p.claim_wanted(), Some(1), "one that nobody has is taken as it is");
        let mut all: Vec<(u64, u64)> = p.segs.iter().map(|s| (s.start, s.end)).collect();
        all.sort_unstable();
        assert!(all.windows(2).all(|w| w[0].1 + 1 == w[1].0) && all[0].0 == 0 && all[3].1 == 100 * MB - 1, "{all:?}");
    }
}
