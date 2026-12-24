//! Which addresses are videos: the page of one on a site yt-dlp knows, or a stream's manifest.
//!
//! Asked for as they are, both give a file nobody wants — a web page, a list of pieces. So a link
//! that somebody pasted, typed, imported or picked is looked at here first, and fetched as the video
//! it shows. A download the browser started never is: the browser has seen what the address answers
//! with, and it is that which the user is saving.

use crate::media::{self, VideoCodec};
use crate::{filename_from_url, shared, Manager, Media, Request, Settings};
use anyhow::{bail, Result};

/// What a video's address looks like on the sites people paste links from. Only that: a site's front
/// page, a profile or a playlist is not one video. After the site (which covers its subdomains), `*`
/// is any one part of the path, `#` a number, `@*` a user's name, and `?v=` a parameter that has to be
/// there. A line with `!` is an exception to the others.
///
/// The extension has the same list (`extension/defaults.js`), for its dialog and for the video button.
pub const VIDEO_PAGES: &[&str] = &[
    "youtube.com/watch?v=",
    "youtube.com/shorts/*",
    "youtube.com/live/*",
    "youtube.com/embed/*",
    "youtube-nocookie.com/embed/*",
    "youtu.be/*",
    "vimeo.com/#",
    "vimeo.com/#/*",
    "vimeo.com/video/#",
    "vimeo.com/channels/*/#",
    "vimeo.com/groups/*/videos/#",
    "dailymotion.com/video/*",
    "dai.ly/*",
    "twitch.tv/videos/#",
    "twitch.tv/*/clip/*",
    "clips.twitch.tv/*",
    "tiktok.com/@*/video/#",
    "tiktok.com/t/*",
    "vm.tiktok.com/*",
    "vt.tiktok.com/*",
    "x.com/*/status/#",
    "x.com/*/status/#/video/#",
    "twitter.com/*/status/#",
    "twitter.com/*/status/#/video/#",
    "instagram.com/reel/*",
    "instagram.com/reels/*",
    "instagram.com/p/*",
    "instagram.com/tv/*",
    "instagram.com/*/reel/*",
    "instagram.com/*/p/*",
    "facebook.com/watch?v=",
    "facebook.com/video.php?v=",
    "facebook.com/reel/*",
    "facebook.com/*/videos/*",
    "facebook.com/*/videos/*/*",
    "facebook.com/share/v/*",
    "facebook.com/share/r/*",
    "fb.watch/*",
    "reddit.com/r/*/comments/*",
    "reddit.com/r/*/comments/*/*",
    "v.redd.it/*",
    "bsky.app/profile/*/post/*",
    "bilibili.com/video/*",
    "streamable.com/*",
    "ted.com/talks/*",
    "soundcloud.com/*/*",
    "on.soundcloud.com/*",
    "!soundcloud.com/you/*",
    "!soundcloud.com/search/*",
    "!soundcloud.com/charts/*",
    "!soundcloud.com/discover/*",
    "!soundcloud.com/*/tracks",
    "!soundcloud.com/*/popular-tracks",
    "!soundcloud.com/*/albums",
    "!soundcloud.com/*/sets",
    "!soundcloud.com/*/reposts",
    "!soundcloud.com/*/likes",
];

fn fits(pattern: &str, u: &url::Url) -> bool {
    let (path, param) = pattern.split_once('?').map_or((pattern, None), |(p, q)| (p, Some(q.trim_end_matches('='))));
    let mut parts = path.split('/');
    let (site, host) = (parts.next().unwrap_or_default(), u.host_str().unwrap_or_default().to_ascii_lowercase());
    let want: Vec<&str> = parts.collect();
    let got: Vec<&str> = u.path().split('/').filter(|p| !p.is_empty()).collect();
    (host == site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.')))
        && want.len() == got.len()
        && want.iter().zip(&got).all(|(w, g)| match *w {
            "*" => true,
            "#" => g.bytes().all(|b| b.is_ascii_digit()),
            "@*" => g.starts_with('@') || g.starts_with("%40"),
            w => w.eq_ignore_ascii_case(g),
        })
        && param.is_none_or(|p| u.query_pairs().any(|(k, v)| k == p && !v.is_empty()))
}

/// Whether `link` is the page of one video on a site in [`VIDEO_PAGES`].
pub fn is_video_page(link: &str) -> bool {
    let Ok(u) = url::Url::parse(link.trim()) else { return false };
    let listed = |exceptions: bool| VIDEO_PAGES.iter().filter(|p| p.starts_with('!') == exceptions).any(|p| fits(p.trim_start_matches('!'), &u));
    matches!(u.scheme(), "http" | "https") && listed(false) && !listed(true)
}

/// Whether `link` is the manifest of an HLS or DASH stream: by its name, or by what its server calls it.
pub fn is_stream(link: &str, content_type: Option<&str>) -> bool {
    let path = link.split(['?', '#']).next().unwrap_or("").trim().to_ascii_lowercase();
    let called = content_type.unwrap_or_default().to_ascii_lowercase();
    path.starts_with("http") && (path.ends_with(".m3u8") || path.ends_with(".mpd")) || called.contains("mpegurl") || called.contains("dash+xml")
}

/// The id of the YouTube playlist `link` is, or was opened from. Not that of a mix (`RD…`), which YouTube
/// makes up around a video and which has no end.
pub fn playlist_id(link: &str) -> Option<String> {
    let u = url::Url::parse(link.trim()).ok()?;
    let youtube = u.host_str().is_some_and(|h| h == "youtu.be" || h == "youtube.com" || h.ends_with(".youtube.com"));
    let id = u.query_pairs().find(|(k, _)| k == "list")?.1.into_owned();
    (youtube && !id.is_empty() && !id.starts_with("RD") && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then_some(id)
}

/// What a video gets when nobody chose a quality for it.
pub fn default_media(s: &Settings) -> Media {
    let v = &s.video_default;
    let format = match (v.height, v.codec) {
        (0, VideoCodec::Any) => media::BEST.into(),
        (h, codec) => media::selector((h > 0).then_some(h), codec),
    };
    Media { format, container: Some(v.container.clone()).filter(|c| !c.is_empty()), ..Default::default() }
}

/// What to ask yt-dlp for, for a quality by its name: `best`, a height (`720` or `720p`), the sound
/// alone as `mp3` (also `audio`), `m4a`, `opus` or `flac`, or `picture`, the one that stands for the video.
pub fn media_for(quality: &str, s: &Settings) -> Result<Media> {
    let q = quality.trim().to_ascii_lowercase();
    // The codec and container that are set count for a height too: they are what plays.
    let video = |format: String| Media { format, ..default_media(s) };
    let sound = |format: String| Media { format, ..Default::default() };
    Ok(match q.as_str() {
        "best" => video(media::BEST.into()),
        // The web's own sound is M4A nearly everywhere: taken as it is, not made again.
        "m4a" => sound(media::audio_selector("m4a")),
        "audio" => media_for("mp3", s)?,
        "picture" => Media { picture_only: true, ..sound(media::BEST.into()) },
        a if media::AUDIO_FORMATS.contains(&a) => Media { audio: Some(q.clone()), ..sound(media::audio_selector(a)) },
        h => match h.trim_end_matches('p').parse::<u32>() {
            Ok(h) if (100..=8640).contains(&h) => video(media::selector(Some(h), s.video_default.codec)),
            _ => bail!("a video's quality is \"best\", a height such as \"720\", or \"mp3\", \"m4a\", \"opus\" or \"flac\" for its sound alone, or \"picture\", not {quality:?}"),
        },
    })
}

impl Manager {
    /// `req` as somebody meant it who pasted or picked its link: a video's page, or a stream, is
    /// fetched as the video. Not when what is asked for says that it is a file: a checksum, or the
    /// name of a web page or a playlist to save it as. A link to a shared file becomes the file's own.
    pub fn pasted(&self, mut req: Request) -> Request {
        let as_file = req.filename.as_deref().is_some_and(|n| {
            let n = n.to_ascii_lowercase();
            [".html", ".htm", ".m3u8", ".mpd"].iter().any(|e| n.ends_with(e))
        });
        // The last part of its address is no name: a video is named after its title.
        let from_address = url::Url::parse(req.url.trim()).ok().is_some_and(|u| req.filename.as_deref() == Some(filename_from_url(&u).as_str()));
        if let Some(file) = shared::direct(&req.url).filter(|_| req.media.is_none() && req.torrent.is_none()) {
            if from_address {
                req.filename = None;
            }
            // The cookies are the page's; where the file is on another host they are not for it.
            let host = |a: &str| url::Url::parse(a.trim()).ok().and_then(|u| u.host_str().map(str::to_string));
            if host(&file) != host(&req.url) {
                req.hide_secrets();
            }
            req.url = file;
            return req;
        }
        if req.media.is_some() || req.torrent.is_some() || req.checksum.is_some() || as_file && !from_address || !(is_video_page(&req.url) || is_stream(&req.url, None)) {
            return req;
        }
        if from_address {
            req.filename = None;
        }
        req.media = Some(default_media(&self.settings()));
        req
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_videos_page_is_told_from_the_rest_of_its_site() {
        // Each of these is a video to yt-dlp 2026.12.12 (or leads to one, for the short links).
        for yes in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?list=RD&v=dQw4w9WgXcQ",
            "https://m.youtube.com/shorts/abcdefghijk?feature=share",
            "https://youtu.be/dQw4w9WgXcQ?si=x",
            "https://vimeo.com/123456789/",
            "https://player.vimeo.com/video/123456789",
            "https://www.twitch.tv/somebody/clip/FunnyName-abc",
            "https://www.tiktok.com/@some.body/video/7123456789012345678",
            "https://vm.tiktok.com/ZTabcdef/",
            "https://x.com/i/status/1234567890123456789",
            "https://mobile.twitter.com/somebody/status/1234567890123456789/video/1",
            "https://www.instagram.com/somebody/reel/Cabcdefghij/",
            "https://www.facebook.com/watch/?v=1234567890",
            "https://www.reddit.com/r/videos/comments/abc123/a_title/",
            "https://soundcloud.com/somebody/a-track",
        ] {
            assert!(is_video_page(yes), "{yes}");
        }
        for no in [
            "https://www.youtube.com/",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/playlist?list=PLabcdef",
            "https://www.youtube.com/@somebody",
            "https://vimeo.com/about",
            "https://www.tiktok.com/@somebody",
            "https://x.com/somebody",
            "https://x.com/somebody/status/123/photo/1",
            "https://netflix.com/a/status/1",
            "https://notyoutu.be/abc",
            "https://pbs.twimg.com/media/abc.jpg",
            "https://www.instagram.com/somebody/",
            "https://soundcloud.com/somebody/tracks",
            "https://soundcloud.com/somebody/sets/a-set",
            "https://example.com/watch?v=abc",
            "https://example.com/video.mp4",
            "magnet:?xt=urn:btih:abc",
            "watch?v=abc",
        ] {
            assert!(!is_video_page(no), "{no}");
        }
        let list = |l| playlist_id(l).is_some();
        assert!(list("https://www.youtube.com/playlist?list=PLabc-_1") && list("https://youtu.be/dQw4w9WgXcQ?list=PLabc"));
        assert!(!list("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDabc") && !list("https://example.com/?list=PLabc") && !list("https://www.youtube.com/watch?v=x"));
        assert!(is_stream("https://cdn.example/a/master.M3U8?token=1", None) && is_stream("http://h/x.mpd#t", None) && is_stream("https://h/play", Some("application/dash+xml")));
        assert!(!is_stream("https://h/x?file=a.m3u8", None) && !is_stream("file:///x.m3u8", None) && !is_stream("https://h/list.m3u", Some("text/plain")));
    }

    #[test]
    fn a_quality_has_a_name() {
        let s = Settings::new("/d".into(), 8, 4);
        let q = |q: &str| media_for(q, &s).unwrap();
        assert_eq!((q("best").format.as_str(), q("Best").audio), (media::BEST, None));
        assert_eq!(q("720p"), q("720"));
        assert_eq!(q("720").format, media::selector(Some(720), VideoCodec::Any));
        assert_eq!((q("audio").audio.as_deref(), q("flac").audio.as_deref(), q("m4a").audio), (Some("mp3"), Some("flac"), None));
        assert!(q("m4a").format.starts_with("bestaudio"));

        // As set in Options: for a video nobody chose a quality for, and what a height leaves open.
        assert_eq!(default_media(&s).format, media::BEST);
        let mut tv = s.clone();
        tv.video_default = crate::VideoDefault { height: 1080, codec: VideoCodec::H264, container: "mp4".into() };
        let d = default_media(&tv);
        assert_eq!((d.format, d.container.as_deref()), (media::selector(Some(1080), VideoCodec::H264), Some("mp4")));
        let h = media_for("720", &tv).unwrap();
        assert_eq!((h.format, h.container.as_deref()), (media::selector(Some(720), VideoCodec::H264), Some("mp4")));
        let best = media_for("best", &tv).unwrap();
        assert_eq!((best.format.as_str(), best.container.as_deref()), (media::BEST, Some("mp4")));
        assert_eq!(media_for("mp3", &tv).unwrap().container, None);
        for bad in ["", "huge", "p", "12", "99999", "720x"] {
            assert!(media_for(bad, &s).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_extension_knows_the_same_pages() {
        let js = include_str!("../../../extension/defaults.js");
        let list = js.split_once("REIDM_VIDEO_PAGES = Object.freeze([").expect("the extension's list").1.split_once("]);").unwrap().0;
        let theirs: Vec<&str> = list.lines().filter_map(|l| l.trim().strip_prefix('\'')?.strip_suffix("',")).collect();
        assert_eq!(theirs, VIDEO_PAGES);
    }
}
