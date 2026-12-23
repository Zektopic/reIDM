//! *Take finished downloads off the list after … days*: a list that stays short by itself. Files stay.

use crate::{extract::Extraction, now_secs, Delete, Item, Manager, Status};

/// Whether `it` finished longer than `days` ago and there is nothing left to do with it: a torrent still
/// sharing stays, as does an archive being extracted, or whose extraction failed, which the user should see.
fn is_over(it: &Item, days: u32, now: u64) -> bool {
    it.status == Status::Done
        && it.finished_at.is_some_and(|t| now.saturating_sub(t) >= u64::from(days) * 86_400)
        && !it.torrent.as_ref().is_some_and(|t| t.seeding)
        && matches!(it.extracted, None | Some(Extraction::Done { .. }))
}

impl Manager {
    /// Take what is over off the list, if the user asked for that. Returns how many went.
    pub(crate) fn forget_finished(&self) -> usize {
        self.forget_finished_at(now_secs())
    }

    fn forget_finished_at(&self, now: u64) -> usize {
        let days = self.settings().forget_finished_after_days;
        if days == 0 {
            return 0;
        }
        // Picked and taken off under one lock: one started again in between must not go.
        let gone: Vec<Item> = {
            let mut db = self.0.db.lock().unwrap();
            let live = self.0.live.lock().unwrap();
            let over: Vec<u64> = db.items.values().filter(|it| is_over(it, days, now) && !live.contains_key(&it.id)).map(|it| it.id).collect();
            let gone: Vec<Item> = over.into_iter().filter_map(|id| db.remove(id)).collect();
            for t in gone.iter().filter_map(|it| it.torrent.as_ref()) {
                self.mark_forgetting(&t.info_hash);
            }
            gone
        };
        for it in &gone {
            self.purge_files(it, Delete::Keep);
        }
        if !gone.is_empty() {
            tracing::info!("{} download(s) finished over {days} day(s) ago went off the list", gone.len());
            self.save_now();
        }
        gone.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{torrent::TorrentStatus, AddOptions, Request, SettingsPatch};

    #[tokio::test]
    async fn only_what_is_over_goes_and_its_file_stays() {
        let dir = std::env::temp_dir().join(format!("reidm-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let m = Manager::open(&dir, dir.join("dl"), 2).unwrap();
        let now = 2_000_000_000;
        let day = 86_400;
        let add = |name: &str, status: Status, finished: Option<u64>| {
            let o = m.add_with(Request { url: format!("http://127.0.0.1:9/{name}"), ..Default::default() }, AddOptions { later: true, ..Default::default() }).unwrap();
            let mut db = m.0.db.lock().unwrap();
            let it = db.items.get_mut(&o.id).unwrap();
            (it.status, it.finished_at, it.scheduled) = (status, finished, false);
            o.id
        };
        let old = add("old.zip", Status::Done, Some(now - 7 * day));
        let recent = add("recent.zip", Status::Done, Some(now - 7 * day + 60));
        let undated = add("undated.zip", Status::Done, None);
        let failed = add("failed.zip", Status::Failed("no".into()), Some(now - 90 * day));
        let paused = add("paused.zip", Status::Paused, Some(now - 90 * day));
        let sharing = add("sharing.torrent", Status::Done, Some(now - 90 * day));
        let unpacked = add("unpacked.zip", Status::Done, Some(now - 90 * day));
        {
            let mut db = m.0.db.lock().unwrap();
            let mut t = TorrentStatus::default();
            (t.info_hash, t.seeding) = ("abc".into(), true);
            db.items.get_mut(&sharing).unwrap().torrent = Some(t);
            db.items.get_mut(&unpacked).unwrap().extracted = Some(Extraction::Failed { error: "a password".into() });
        }
        let file = m.get(old).unwrap().path;
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"kept").unwrap();

        assert_eq!(m.forget_finished_at(now), 0, "off unless asked for");
        m.update_settings(SettingsPatch { forget_finished_after_days: Some(7), ..Default::default() }).unwrap();
        assert_eq!(m.forget_finished_at(now), 1);
        assert!(m.get(old).is_none() && file.is_file(), "its file stays");
        for id in [recent, undated, failed, paused, sharing, unpacked] {
            assert!(m.get(id).is_some(), "{id}");
        }
        // Sharing has ended.
        m.0.db.lock().unwrap().items.get_mut(&sharing).unwrap().torrent.as_mut().unwrap().seeding = false;
        assert_eq!(m.forget_finished_at(now), 1);
        assert!(m.get(sharing).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
