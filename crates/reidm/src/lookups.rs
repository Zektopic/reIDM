//! Video look-ups for a quality menu that asks, then asks again, then picks.
//!
//! Mister Download Manager's extension shows a quality menu over a video: it asks for a look-up,
//! polls it, then picks one of its choices — three messages, each a separate start of the native
//! host. The look-up therefore lives here, in the service: yt-dlp lists the video's qualities in
//! the background, the choices are kept with the request they came with (its cookies, referrer,
//! user agent), and a pick adds the download from them. At most two run at once and each is kept
//! ten minutes, as that extension expects.

use reidm_core::{AddOptions, Manager, Media, Request};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEPT: Duration = Duration::from_secs(600);
const AT_ONCE: usize = 2;
const MAX_KEPT: usize = 64;

#[derive(Clone)]
enum State {
    Pending,
    Ready { title: String, choices: Vec<Choice> },
    Failed(String),
}

#[derive(Clone)]
struct Choice {
    label: String,
    height: Option<u32>,
    size: Option<u64>,
    audio: bool,
    ext: &'static str,
    media: Media,
}

struct Lookup {
    at: Instant,
    req: Request,
    state: State,
}

#[derive(Default, Clone)]
pub struct Lookups {
    map: Arc<Mutex<HashMap<String, Lookup>>>,
}

/// The audio choices offered after the heights: (format, label).
const AUDIO: [(&str, &str); 4] = [("mp3", "MP3"), ("m4a", "M4A"), ("opus", "Opus"), ("flac", "FLAC")];

fn choices(info: &reidm_core::media::VideoInfo) -> Vec<Choice> {
    let mut c: Vec<Choice> = info
        .heights
        .iter()
        .map(|h| Choice {
            label: format!("{}p", h.height),
            height: Some(h.height),
            size: h.size,
            audio: false,
            ext: "mp4",
            media: Media { format: reidm_core::media::selector(Some(h.height), reidm_core::media::VideoCodec::Any), ..Default::default() },
        })
        .collect();
    for (a, label) in AUDIO {
        c.push(Choice { label: format!("Audio · {label}"), height: None, size: None, audio: true, ext: a, media: Media { format: reidm_core::media::audio_selector(a), audio: Some(a.to_string()), ..Default::default() } });
    }
    c
}

impl Lookups {
    fn tidy(map: &mut HashMap<String, Lookup>) {
        map.retain(|_, l| l.at.elapsed() < KEPT);
        while map.len() > MAX_KEPT {
            let Some(oldest) = map.iter().min_by_key(|(_, l)| l.at).map(|(k, _)| k.clone()) else { break };
            map.remove(&oldest);
        }
    }

    /// Start looking up `req.url`. `None` when two look-ups are already running.
    pub fn start(&self, mgr: Manager, req: Request) -> Option<String> {
        let token = crate::web::random_hex(32);
        {
            let mut map = self.map.lock().unwrap_or_else(|p| p.into_inner());
            Self::tidy(&mut map);
            if map.values().filter(|l| matches!(l.state, State::Pending)).count() >= AT_ONCE {
                return None;
            }
            map.insert(token.clone(), Lookup { at: Instant::now(), req: req.clone(), state: State::Pending });
        }
        let (me, t) = (self.clone(), token.clone());
        tokio::spawn(async move {
            let state = match mgr.video_info(&req.url).await {
                Ok(info) if info.heights.is_empty() && info.title.is_empty() => State::Failed("there is no video at that address".into()),
                Ok(info) => State::Ready { title: info.title.clone(), choices: choices(&info) },
                Err(e) => State::Failed(format!("{e:#}")),
            };
            if let Some(l) = me.map.lock().unwrap_or_else(|p| p.into_inner()).get_mut(&t) {
                l.state = state;
            }
        });
        Some(token)
    }

    /// Where look-up `token` is: `pending`, `ready` with its title and choices, `failed`, or
    /// `None` when there is no such look-up (never made, or forgotten).
    pub fn get(&self, token: &str) -> Option<Value> {
        let mut map = self.map.lock().unwrap_or_else(|p| p.into_inner());
        Self::tidy(&mut map);
        let l = map.get(token)?;
        Some(match &l.state {
            State::Pending => json!({ "state": "pending", "token": token }),
            State::Failed(why) => json!({ "state": "failed", "message": why }),
            State::Ready { title, choices } => json!({
                "state": "ready",
                "token": token,
                "title": title,
                "choices": choices.iter().map(|c| json!({ "label": c.label, "height": c.height, "size": c.size, "audio": c.audio, "ext": c.ext })).collect::<Vec<_>>(),
            }),
        })
    }

    /// Download choice `index` of look-up `token`, with the request it was made from.
    pub fn pick(&self, mgr: &Manager, token: &str, index: usize, later: bool) -> Result<reidm_core::AddOutcome, String> {
        let (req, choice) = {
            let mut map = self.map.lock().unwrap_or_else(|p| p.into_inner());
            Self::tidy(&mut map);
            let l = map.get(token).ok_or("that look-up is no longer known; open the menu again")?;
            let State::Ready { choices, .. } = &l.state else { return Err("the look-up isn't finished".into()) };
            let c = choices.get(index).ok_or("that choice isn't one the look-up offered")?.clone();
            (l.req.clone(), c)
        };
        mgr.add_with(Request { media: Some(choice.media), ..req }, AddOptions { later, ..Default::default() }).map_err(|e| format!("{e:#}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_each_height_then_the_sound() {
        let info = reidm_core::media::VideoInfo {
            title: "T".into(),
            heights: vec![
                reidm_core::media::HeightInfo { height: 1080, codecs: vec![], size: Some(5), sizes: vec![] },
                reidm_core::media::HeightInfo { height: 720, codecs: vec![], size: None, sizes: vec![] },
            ],
        };
        let c = choices(&info);
        assert_eq!(c.len(), 6);
        assert_eq!((c[0].label.as_str(), c[0].height, c[0].audio), ("1080p", Some(1080), false));
        assert!(c[0].media.format.contains("height<=1080"));
        assert!(c[2..].iter().all(|x| x.audio && x.media.audio.is_some()));
        assert_eq!(c[5].ext, "flac");
    }

    #[tokio::test]
    async fn an_unknown_token_is_gone_and_a_pending_one_cant_be_picked() {
        let dir = std::env::temp_dir().join(format!("reidm-lookups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mgr = Manager::open(&dir, dir.join("dl"), 2).unwrap();
        let l = Lookups::default();
        assert!(l.get("nope").is_none());
        l.map.lock().unwrap().insert("t".into(), Lookup { at: Instant::now(), req: Request::default(), state: State::Pending });
        assert_eq!(l.get("t").unwrap()["state"], "pending");
        assert!(l.pick(&mgr, "t", 0, false).unwrap_err().contains("isn't finished"));
        l.map.lock().unwrap().insert("u".into(), Lookup { at: Instant::now(), req: Request::default(), state: State::Pending });
        assert!(l.start(mgr.clone(), Request { url: "https://x/v".into(), ..Default::default() }).is_none(), "two at once at most");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
