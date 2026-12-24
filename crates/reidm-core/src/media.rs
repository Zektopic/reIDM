//! Downloads that only a site's own player can resolve, handed to yt-dlp.
//!
//! YouTube gives the browser scrambled addresses (`signatureCipher`), or none at all, and the
//! code that unscrambles them changes every few weeks. yt-dlp keeps up with that, so for these
//! downloads reIDM runs yt-dlp instead of its own engine. They still live in reIDM's list,
//! count against *Downloads at the same time*, show progress, and stop and resume (yt-dlp
//! continues its `.part` files).
//!
//! reIDM fetches yt-dlp itself the first time it needs it, from the project's GitHub releases,
//! checks it against the release's published SHA-256 sums, and looks for a newer release once a
//! day (for Deno and ffmpeg, once a month). A new copy takes the old one's place only once it runs. yt-dlp also needs a JavaScript runtime to read YouTube's player: an installed Deno,
//! Node or Bun, or else Deno, fetched and checked the same way. ffmpeg, which joins the
//! separate video and audio streams of higher qualities, is taken from the system (`apt install
//! ffmpeg`, `brew install ffmpeg`); on Windows, where there is rarely one, reIDM fetches
//! yt-dlp's own ffmpeg build.

use super::*;
use crate::cut::Part;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::ffi::OsString;
use tokio::io::AsyncBufReadExt;

/// What to ask yt-dlp for. The request's URL is the page (`https://www.youtube.com/watch?v=…`).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Media {
    /// A yt-dlp format selector, e.g. `137+bestaudio/bestvideo[height<=1080]+bestaudio`.
    #[serde(default)]
    pub format: String,
    /// Keep only the sound, converted to this format (`mp3`, `m4a`, `opus`, `flac`); needs ffmpeg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    /// The container to save the video in ([`CONTAINERS`]); yt-dlp's choice when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// Subtitle languages for this video (`en, de`), instead of the setting's; empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitles: Option<String>,
    /// Only the subtitles, not the video: in [`Media::subtitles`]'s languages, else the setting's,
    /// else English.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subtitles_only: bool,
    /// How to name the file: plain text with `{title}`, `{channel}`, `{date}` and others in it (see
    /// [`output_template`]). Without it, and without a name for the file, the one in the settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The language of the sound, for a video dubbed in several (`de`, `pt-BR`); the one it was made in
    /// when `None`, or when it has none in that language. See [`in_language`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_lang: Option<String>,
    /// Only this part of the video. ffmpeg fetches it, in one go: stopped, it begins again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<Part>,
    /// Only the picture that stands for the video, not the video.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub picture_only: bool,
    /// Beside the video, each of its chapters as a file, in a folder of their own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chapters: bool,
}

impl Media {
    /// Whether what is asked for goes together.
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(p) = &self.part {
            p.check()?;
        }
        if [self.part.is_some(), self.subtitles_only, self.picture_only, self.chapters].iter().filter(|b| **b).count() > 1 {
            bail!("ask for one of these at a time: a part of the video, its chapters as files, its subtitles only, its picture only");
        }
        Ok(())
    }

    /// Whether both ask for the same thing of a page, which is then one download.
    pub(crate) fn same_as(&self, other: &Media) -> bool {
        self.format == other.format && self.part == other.part && self.picture_only == other.picture_only && self.chapters == other.chapters
    }

    /// Not the video itself, but something that comes with it.
    fn aside(&self) -> bool {
        self.subtitles_only || self.picture_only
    }
}

/// The containers [`Media::container`] may name. MKV holds every codec; MP4 and WebM are
/// remuxed into, which some codecs can't go in.
pub const CONTAINERS: [&str; 3] = ["mp4", "mkv", "webm"];

/// What may stand in a name template: its name, yt-dlp's fields for it (the first the site gives, else what
/// is after `|`), the most bytes it may take, and an example.
const NAME_FIELDS: [(&str, &str, usize, &str); 9] = [
    ("title", "title", 150, "Big Buck Bunny"),
    ("artist", "artist,creator,uploader,channel|unknown artist", 80, "Blender Studio"),
    ("channel", "channel,uploader|unknown channel", 80, "Blender"),
    ("track", "track,title", 150, "Bunny's Theme"),
    ("album", "album,playlist_title|no album", 80, "Open Movies"),
    ("date", "upload_date>%Y-%m-%d|undated", 10, "2026-12-21"),
    ("quality", "height&{}p|audio", 10, "1080p"),
    ("site", "extractor_key", 40, "Youtube"),
    ("id", "id", 40, "aqz-KE-bpKQ"),
];

/// One piece of a name template: text, made safe for every system, or one of [`NAME_FIELDS`].
enum Piece {
    Text(String),
    Field(usize),
}

/// A name template, checked: text with fields in braces. A path separator or `..` is refused, so a name
/// can't leave its folder; the characters Windows refuses in names become `_`.
fn read_template(name: &str) -> Result<Vec<Piece>> {
    let name = name.trim();
    if name.is_empty() {
        bail!("the name is empty");
    }
    if name.contains(['/', '\\']) || name.contains("..") {
        bail!("a name can't have / or \\ or .. in it: it is a file's name, not a folder's");
    }
    let mut out = Vec::new();
    let text = |out: &mut Vec<Piece>, t: &str| {
        let mut t: String = t.chars().map(|c| if "<>:\"|?*".contains(c) || c.is_control() || crate::is_bidi_control(c) { '_' } else { c }).collect();
        // A file whose name begins with a dot is hidden.
        if out.is_empty() && t.starts_with('.') {
            t.replace_range(..1, "_");
        }
        if !t.is_empty() {
            out.push(Piece::Text(t));
        }
    };
    let mut rest = name;
    while let Some(i) = rest.find('{') {
        text(&mut out, &rest[..i]);
        let after = &rest[i + 1..];
        let (field, then) = after.split_once('}').context("a { without its }")?;
        let known = NAME_FIELDS.iter().position(|f| f.0 == field);
        out.push(Piece::Field(known.with_context(|| format!("there is no {{{field}}}; there are {}", NAME_FIELDS.map(|f| format!("{{{}}}", f.0)).join(", ")))?));
        rest = then;
    }
    text(&mut out, rest);
    if text_len(&out) + 10 * out.len() > MOST_NAME {
        bail!("that is too long for a file's name");
    }
    Ok(out)
}

/// The most bytes a name may come to. Drives take 255, with the extension and what a piece's name ends with.
const MOST_NAME: usize = 200;

fn text_len(pieces: &[Piece]) -> usize {
    pieces.iter().map(|p| if let Piece::Text(t) = p { t.len() } else { 0 }).sum()
}

/// `text` as it is, in a name for yt-dlp: neither one of its fields nor a variable of the environment, which
/// it puts in for `$HOME` and would so let a page's title name another folder. It does that before it
/// fills in its fields, so a `$` is made by one: a field that no video has, with `$` for that case.
fn literal(text: &str) -> String {
    text.replace('%', "%%").replace('$', "%(reidm|$)s")
}

/// A file name for yt-dlp from reIDM's template: plain text with [`NAME_FIELDS`] in braces, and the right
/// extension after it. `%` in the text is doubled so it can't become one of yt-dlp's fields, and what each
/// field may take is cut so that the whole fits. `None` for an empty or unusable template.
pub fn output_template(name: &str) -> Option<String> {
    let pieces = read_template(name).ok()?;
    let wanted: usize = pieces.iter().map(|p| if let Piece::Field(i) = p { NAME_FIELDS[*i].2 } else { 0 }).sum();
    let room = MOST_NAME - text_len(&pieces);
    let mut out = String::new();
    for p in &pieces {
        match p {
            Piece::Text(t) => out.push_str(&literal(t)),
            Piece::Field(i) => {
                let (_, field, most, _) = NAME_FIELDS[*i];
                let most = if wanted > room { (most * room / wanted).max(10) } else { most };
                out.push_str(&format!("%({field}).{most}B"));
            }
        }
    }
    Some(format!("{out}.%(ext)s"))
}

/// What a file would be called by this template, for a video made up; or what is wrong with it.
pub fn name_preview(name: &str) -> Result<String> {
    let stem: String = read_template(name)?.into_iter().map(|p| if let Piece::Field(i) = p { NAME_FIELDS[i].3.to_string() } else if let Piece::Text(t) = p { t } else { String::new() }).collect();
    Ok(crate::sanitize_filename(&format!("{stem}.mp4")))
}

/// The selector for the picture without sound ("Video only"): the best video at most `height`
/// tall in `codec`, else in any codec, else the best there is.
pub fn video_only_selector(height: Option<u32>, codec: VideoCodec) -> String {
    let cap = height.map(|h| format!("[height<={h}]")).unwrap_or_default();
    let c = codec.filter();
    let mut alts = Vec::new();
    if !c.is_empty() {
        alts.push(format!("bestvideo{cap}{c}"));
    }
    alts.push(format!("bestvideo{cap}"));
    alts.push("bestvideo".into());
    alts.dedup();
    alts.join("/")
}

/// The best picture and sound there is, joined: what yt-dlp chooses by itself.
pub const BEST: &str = "bestvideo*+bestaudio/best";

/// The audio formats [`Media::audio`] may name.
pub const AUDIO_FORMATS: [&str; 4] = ["mp3", "m4a", "opus", "flac"];

/// A video codec to prefer, for [`selector`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    /// Whatever is best at that resolution.
    #[default]
    Any,
    /// Plays anywhere: every phone, TV and editor.
    H264,
    Vp9,
    Av1,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 4] = [VideoCodec::Any, VideoCodec::H264, VideoCodec::Vp9, VideoCodec::Av1];

    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::Any => "Best available",
            VideoCodec::H264 => "H.264",
            VideoCodec::Vp9 => "VP9",
            VideoCodec::Av1 => "AV1",
        }
    }

    /// yt-dlp's filter for it.
    fn filter(self) -> &'static str {
        match self {
            VideoCodec::Any => "",
            VideoCodec::H264 => "[vcodec^=avc1]",
            VideoCodec::Vp9 => "[vcodec^=vp]",
            VideoCodec::Av1 => "[vcodec^=av01]",
        }
    }

    /// The codec a yt-dlp `vcodec` value names, if one of these.
    fn of(vcodec: &str) -> Option<VideoCodec> {
        let v = vcodec.to_ascii_lowercase();
        if v.starts_with("avc1") || v.starts_with("h264") {
            Some(VideoCodec::H264)
        } else if v.starts_with("vp09") || v.starts_with("vp9") {
            Some(VideoCodec::Vp9)
        } else if v.starts_with("av01") {
            Some(VideoCodec::Av1)
        } else {
            None
        }
    }
}

/// The format selector for "this resolution, this codec": the best video at most `height`
/// tall (any height for `None`) in `codec`, with the best sound — and, where the video has no
/// such format, the best at that height in any codec, then the best there is. A choice made for
/// a whole playlist must not fail on the one video that lacks it.
pub fn selector(height: Option<u32>, codec: VideoCodec) -> String {
    let cap = height.map(|h| format!("[height<={h}]")).unwrap_or_default();
    let c = codec.filter();
    let mut alts = Vec::new();
    if !c.is_empty() {
        alts.push(format!("bestvideo{cap}{c}+bestaudio[ext=m4a]"));
        alts.push(format!("bestvideo{cap}{c}+bestaudio"));
    }
    alts.push(format!("bestvideo{cap}+bestaudio"));
    alts.push(format!("best{cap}"));
    alts.push("best".into());
    alts.join("/")
}

/// The selector for sound only: `audio` names the format wanted (see [`AUDIO_FORMATS`]).
pub fn audio_selector(audio: &str) -> String {
    match audio {
        "m4a" => "bestaudio[ext=m4a]/bestaudio".into(),
        "opus" => "bestaudio[acodec=opus]/bestaudio".into(),
        // FLAC is made from the best there is; nothing on the web serves it.
        _ => "bestaudio/best".into(),
    }
}

/// The sound's language in `s`, checked: one code of letters and digits, with `-` between its parts.
pub fn sound_language(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 20 && s.split('-').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()))).then(|| s.to_string())
}

/// `format`, with the sound in language `lang` before anything else: each of its choices that has sound
/// is tried in that language first, then all of them as they were, so that a video without it still
/// comes. `lang` is one that [`sound_language`] let through.
pub fn in_language(format: &str, lang: &str) -> String {
    // `de` is also `de-DE`, but `fi` isn't `fil`: the whole code, or its first parts.
    let spoken = format!("[language~='(?i)^{lang}(-|$)']");
    let choices: Vec<&str> = format.split('/').collect();
    let mut alts: Vec<String> = Vec::new();
    for c in &choices {
        let (picture, sound) = match c.rsplit_once('+') {
            // `bestvideo*` may be one with sound of its own, in another language, which yt-dlp then keeps
            // instead of the sound beside it.
            Some((p, s)) => (format!("{}+", p.replace('*', "")), s),
            None => (String::new(), *c),
        };
        let what = sound.split('[').next().unwrap_or("");
        let in_it = if what.starts_with(|c: char| c.is_ascii_digit()) {
            // YouTube gives every dub the same number, and yt-dlp tells them apart as `251-0`, `251-1`…
            format!("{picture}ba*[format_id~='^{what}(-|$)']{spoken}")
        } else if ["bestaudio", "ba", "bestaudio*", "ba*", "best", "b", "best*", "b*"].contains(&what) {
            format!("{picture}{sound}{spoken}")
        } else {
            continue; // a picture alone
        };
        if !alts.contains(&in_it) {
            alts.push(in_it);
        }
    }
    alts.extend(choices.iter().map(|c| c.to_string()));
    alts.join("/")
}

/// One video of a playlist.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub url: String,
    pub id: String,
    pub title: String,
    /// Seconds.
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub title: String,
    pub entries: Vec<PlaylistEntry>,
    /// Why these aren't all of them: how many there are, and what the site or yt-dlp said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_short: Option<String>,
}

/// What one video offers: each height, with the codecs it comes in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoInfo {
    pub title: String,
    /// Tallest first.
    pub heights: Vec<HeightInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeightInfo {
    pub height: u32,
    pub codecs: Vec<VideoCodec>,
    /// Of what is downloaded when no codec is asked for, in bytes, with the sound.
    pub size: Option<u64>,
    /// The same for each codec, where it is known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<(VideoCodec, u64)>,
}

/// The most yt-dlp may say about one page or playlist. A channel of ten thousand videos is about
/// ten megabytes.
const MAX_ANSWER: usize = 64 << 20;

/// A command for `exe`, one of the tools in `data_dir`, as every tool is started.
///
/// It runs in reIDM's own folder: yt-dlp tries some formats out in the folder it is in, and a
/// reIDM started with Windows is in `System32`, where nothing may be written.
///
/// Vivaldi preloads its own `libffmpeg.so` into itself (`LD_PRELOAD`), and so into a reIDM that
/// it starts, and then into ffmpeg, which crashes as it joins video and sound. That library
/// goes; anything else preloaded (`torsocks`, `proxychains`) is the user's and stays.
pub(crate) fn tool_command(exe: &Path, data_dir: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(exe);
    let tools = tools_dir(data_dir);
    if exe.is_absolute() && tools.is_absolute() && tools.is_dir() {
        cmd.current_dir(tools);
    }
    if crate::sysproxy::settings_come_first() {
        for v in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            cmd.env_remove(v);
        }
    }
    #[cfg(unix)]
    if let Some(v) = std::env::var("LD_PRELOAD").ok().filter(|v| v.contains("libffmpeg")) {
        cmd.env("LD_PRELOAD", without_browser_ffmpeg(&v));
    }
    cmd
}

/// An `LD_PRELOAD` list without a browser's `libffmpeg`.
#[cfg(unix)]
fn without_browser_ffmpeg(list: &str) -> String {
    list.split([' ', ':']).filter(|l| !l.is_empty() && !l.rsplit('/').next().is_some_and(|n| n.starts_with("libffmpeg"))).collect::<Vec<_>>().join(":")
}

/// Told to every yt-dlp, before anything else: read no settings but those reIDM names
/// (`--config-locations`). Others would change every video, and what they may say isn't harmless.
const ONLY_OURS: &str = "--ignore-config";

/// Whether yt-dlp couldn't check a site's certificate. It brings a list of its own, which an
/// antivirus or a company that looks into HTTPS isn't on.
fn untrusted(said: &str) -> bool {
    said.contains("CERTIFICATE_VERIFY_FAILED")
}

/// Have yt-dlp trust what this computer trusts, as reIDM itself does: its certificates in a
/// file, which Python reads on every system. Never by not checking.
fn trust_the_computer(cmd: &mut tokio::process::Command, data_dir: &Path) {
    use base64::Engine;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut pem = String::new();
    for c in rustls_native_certs::load_native_certs().certs {
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        let text = base64::engine::general_purpose::STANDARD.encode(&c);
        for line in text.as_bytes().chunks(64) {
            pem.push_str(&String::from_utf8_lossy(line));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
    }
    let file = tools_dir(data_dir).join("roots.pem");
    // In one step: another yt-dlp may be reading it.
    let new = file.with_file_name(format!("roots-{}-{}.new", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    match std::fs::write(&new, pem).and_then(|()| std::fs::rename(&new, &file)) {
        Ok(()) => {
            cmd.env("SSL_CERT_FILE", &file);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            tracing::warn!("cannot write the computer's certificates for yt-dlp: {e}");
        }
    }
    cmd.args(["--compat-options", "no-certifi"]);
}

/// Run yt-dlp for information only (`-J`), and parse what it prints.
pub(crate) async fn ytdlp_json(m: &Manager, args: &[&str], url: &str) -> Result<serde_json::Value> {
    // A network may drop one of a site's servers silently, and yt-dlp waits 20 seconds for each before it
    // asks the next. Somebody is looking at a dialog: less patience first, and what it is used to only when
    // that gives nothing.
    let quick = [args, &["--socket-timeout", "5", "--extractor-retries", "0"]].concat();
    match ytdlp_trusting(m, &quick, url).await {
        Err(e) if gave_up_waiting(&e.to_string()) => {}
        r => return Ok(r?.0),
    }
    Ok(ytdlp_trusting(m, args, url).await?.0)
}

/// Have the C library return what a large answer took, a moment after the last one: taken apart, a few
/// megabytes of it are ten times as many, in small pieces on several threads, and glibc keeps the room.
/// The service runs for weeks.
fn give_memory_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        static WAITING: AtomicBool = AtomicBool::new(false);
        if WAITING.swap(true, Ordering::SeqCst) {
            return;
        }
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            WAITING.store(false, Ordering::SeqCst);
            // SAFETY: it may be called from any thread at any time.
            let _ = tokio::task::spawn_blocking(|| unsafe { libc::malloc_trim(0) }).await;
        });
    }
}

/// Whether yt-dlp ended because of a server that didn't answer it in time.
fn gave_up_waiting(said: &str) -> bool {
    ["timed out", "timeout", "Unable to connect", "Connection"].iter().any(|w| said.contains(w))
}

/// What yt-dlp says to `args` about `url`, and the warnings it gave on the way.
async fn ytdlp_trusting(m: &Manager, args: &[&str], url: &str) -> Result<(serde_json::Value, Vec<String>)> {
    if !m.0.tools_trust_computer.load(Ordering::Relaxed) {
        match ytdlp_answer(m, args, url).await {
            Err(e) if untrusted(&e.to_string()) => m.0.tools_trust_computer.store(true, Ordering::Relaxed),
            r => return r,
        }
    }
    ytdlp_answer(m, args, url).await
}

async fn ytdlp_answer(m: &Manager, args: &[&str], url: &str) -> Result<(serde_json::Value, Vec<String>)> {
    use tokio::io::AsyncReadExt;
    let data_dir = m.data_dir().to_path_buf();
    let exe = ytdlp(&m.http(), &data_dir, m.settings().ytdlp_nightly).await?;
    let js = js_runtime(&m.http(), &data_dir).await;
    let mut cmd = tool_command(&exe, &data_dir);
    if m.0.tools_trust_computer.load(Ordering::Relaxed) {
        trust_the_computer(&mut cmd, &data_dir);
    }
    cmd.arg(ONLY_OURS);
    cmd.args(["-J", "--no-colors", "--encoding", "utf-8"]).args(args);
    if let Some(js) = &js {
        cmd.args(["--js-runtimes", js]);
    }
    let proxy = m.ytdlp_proxy(&data_dir, url, None);
    if let Some(p) = &proxy {
        cmd.arg("--config-locations").arg(&p.0);
    }
    // A site that wants you signed in lists its formats only with the cookies.
    let jar = m.video_cookies(&data_dir);
    if let Some(j) = &jar {
        cmd.arg("--cookies").arg(&j.0);
    }
    cmd.arg("--").arg(url);
    cmd.env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1").stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    // A group of its own, so that giving up on it stops all of it: the standalone builds run as
    // two processes, and the second outlived a kill of the first.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().with_context(|| format!("cannot run {}", exe.display()))?;
    let (mut so, mut se) = (child.stdout.take().context("no stdout")?, child.stderr.take().context("no stderr")?);
    // At most so much of each: what a page makes yt-dlp say is that page's to choose. A reader
    // that stops closes the pipe, which ends yt-dlp rather than leaving it to wait.
    let out = tokio::spawn(async move {
        let mut v = Vec::new();
        let _ = (&mut so).take(MAX_ANSWER as u64 + 1).read_to_end(&mut v).await;
        v
    });
    let err = tokio::spawn(async move {
        let mut v = Vec::new();
        let _ = (&mut se).take(1 << 20).read_to_end(&mut v).await;
        v
    });
    let status = match tokio::time::timeout(Duration::from_secs(300), child.wait()).await {
        Ok(s) => s?,
        Err(_) => {
            kill_tree(&mut child).await;
            bail!("yt-dlp took too long to answer");
        }
    };
    let grace = Duration::from_secs(3);
    let stdout = tokio::time::timeout(grace, out).await.ok().and_then(Result::ok).unwrap_or_default();
    let stderr = tokio::time::timeout(grace, err).await.ok().and_then(Result::ok).unwrap_or_default();
    if stdout.len() > MAX_ANSWER {
        bail!("yt-dlp's answer about that page is larger than {} MiB", MAX_ANSWER >> 20);
    }
    if stdout.len() > 1 << 20 {
        give_memory_back();
    }
    let err: Vec<String> = String::from_utf8_lossy(&stderr).lines().map(String::from).collect();
    if !status.success() {
        bail!("{}", explain(&err, status.code()));
    }
    let warnings = err.iter().filter_map(|l| l.strip_prefix("WARNING: ")).map(str::to_string).collect();
    Ok((serde_json::from_slice(&stdout).context("yt-dlp's answer was not JSON")?, warnings))
}

impl Manager {
    /// The videos of a playlist (or a channel's tab), without looking into each: quick even for
    /// hundreds. A single video's address gives a list of one.
    pub async fn playlist(&self, url: &str) -> Result<Playlist> {
        let page = url::Url::parse(url.trim()).context("invalid URL")?;
        if !matches!(page.scheme(), "http" | "https") {
            bail!("unsupported scheme {:?}", page.scheme());
        }
        let (v, warnings) = ytdlp_trusting(self, &["--flat-playlist"], page.as_str()).await?;
        let s = |v: &serde_json::Value, k: &str| v[k].as_str().map(str::to_string);
        let entry = |e: &serde_json::Value| -> Option<PlaylistEntry> {
            let id = s(e, "id")?;
            let url = s(e, "webpage_url").or_else(|| s(e, "url").filter(|u| u.starts_with("http"))).unwrap_or_else(|| format!("https://www.youtube.com/watch?v={id}"));
            // Deleted and private videos are listed with placeholder titles and nothing to fetch.
            let title = s(e, "title").unwrap_or_else(|| id.clone());
            if title == "[Deleted video]" || title == "[Private video]" {
                return None;
            }
            Some(PlaylistEntry { url, id, title, duration: e["duration"].as_f64() })
        };
        let entries: Vec<PlaylistEntry> = match v["entries"].as_array() {
            Some(list) => list.iter().filter_map(entry).collect(),
            None => entry(&v).into_iter().collect(),
        };
        // yt-dlp ends well when the site refuses the next page of a list, and only warns.
        let (got, all) = (v["entries"].as_array().map_or(0, Vec::len) as u64, v["playlist_count"].as_u64().unwrap_or(0));
        let why = warnings.iter().rev().find(|w| !w.to_ascii_lowercase().contains("unavailable video"));
        let cut_short = why.filter(|_| got < all).map(|w| format!("Only {got} of the list's {all} videos came: {w}"));
        if entries.is_empty() {
            bail!("{}", cut_short.unwrap_or_else(|| "no videos found at that address".into()));
        }
        Ok(Playlist { title: s(&v, "title").unwrap_or_else(|| "Playlist".into()), entries, cut_short })
    }

    /// The heights and codecs one video comes in.
    pub async fn video_info(&self, url: &str) -> Result<VideoInfo> {
        let page = url::Url::parse(url.trim()).context("invalid URL")?;
        if !matches!(page.scheme(), "http" | "https") {
            bail!("unsupported scheme {:?}", page.scheme());
        }
        let v = ytdlp_json(self, &["--no-playlist"], page.as_str()).await?;
        Ok(VideoInfo { title: v["title"].as_str().unwrap_or("").to_string(), heights: heights_of(&v) })
    }
}

/// The heights in yt-dlp's answer about a video, tallest first, each with the size of what [`selector`]
/// would have it choose there: the last of those that fit, as yt-dlp lists its formats from the worst to
/// the best, a picture without sound before one with it, and the last sound.
fn heights_of(v: &serde_json::Value) -> Vec<HeightInfo> {
    let formats = v["formats"].as_array().map(Vec::as_slice).unwrap_or_default();
    let size = |f: &serde_json::Value| f["filesize"].as_u64().or(f["filesize_approx"].as_u64());
    let without = |f: &serde_json::Value, what: &str| f[what].as_str() == Some("none");
    let sound = |m4a: bool| formats.iter().rev().find(|f| without(f, "vcodec") && !without(f, "acodec") && (!m4a || f["ext"] == "m4a"));
    let mut by: BTreeMap<u32, Vec<&serde_json::Value>> = BTreeMap::new();
    for f in formats {
        let (Some(h), Some(vc)) = (f["height"].as_u64(), f["vcodec"].as_str()) else { continue };
        if vc != "none" && h != 0 {
            by.entry(h as u32).or_default().push(f);
        }
    }
    let codec = |f: &serde_json::Value| f["vcodec"].as_str().and_then(VideoCodec::of);
    let chosen = |fs: &[&serde_json::Value], c: Option<VideoCodec>| {
        let fit = || fs.iter().rev().filter(|f| c.is_none() || codec(f) == c);
        match fit().find(|f| without(f, "acodec")) {
            Some(f) => {
                let with = c.and_then(|_| sound(true)).or_else(|| sound(false));
                size(f).zip(with.map_or(Some(0), size)).map(|(a, b)| a + b)
            }
            None => fit().next().and_then(|f| size(f)),
        }
    };
    by.into_iter()
        .rev()
        .map(|(height, fs)| {
            let codecs: Vec<VideoCodec> = VideoCodec::ALL.into_iter().filter(|c| fs.iter().any(|f| codec(f) == Some(*c))).collect();
            let sizes = codecs.iter().filter_map(|c| Some((*c, chosen(&fs, Some(*c))?))).collect();
            HeightInfo { height, size: chosen(&fs, None), sizes, codecs }
        })
        .collect()
}

/// What every video download gets besides its format, from the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoExtras {
    /// Subtitle languages to save beside the video (`en`, `de`, `pt-BR`, `en.*`); none when empty.
    pub subtitles: Vec<String>,
    /// Also the site's automatic subtitles, when there are none in those languages.
    pub auto_subtitles: bool,
    /// Cut YouTube's sponsor segments out (SponsorBlock).
    pub sponsorblock: bool,
    /// Put the title, artist and chapters into the file, and the cover into music.
    pub metadata: bool,
    /// Put the subtitles into the video instead of beside it. Sound alone keeps them beside it.
    pub embed_subtitles: bool,
}

impl VideoExtras {
    pub fn from_settings(s: &Settings) -> VideoExtras {
        VideoExtras { subtitles: subtitle_languages(&s.video_subtitles), auto_subtitles: s.video_auto_subtitles, sponsorblock: s.video_sponsorblock, metadata: s.video_metadata, embed_subtitles: s.video_embed_subtitles }
    }

    /// yt-dlp's arguments for them. `cut`: SponsorBlock may cut (a YouTube video, with ffmpeg).
    /// `inside`: the container of a video that the subtitles go into (`None` when it is yt-dlp's choice);
    /// nothing goes in without it.
    pub fn args(&self, cut: bool, inside: Option<Option<&str>>) -> Vec<String> {
        let mut a = Vec::new();
        if !self.subtitles.is_empty() {
            // WebM holds only WebVTT, and it is what yt-dlp often chooses; elsewhere SRT is the one
            // everything reads.
            let kinds = if inside.is_some_and(|c| !matches!(c, Some("mkv" | "mp4"))) { "vtt/srt/best" } else { "srt/vtt/best" };
            a.extend(["--write-subs".to_string(), "--sub-langs".to_string(), self.subtitles.join(","), "--sub-format".to_string(), kinds.to_string()]);
            if inside.is_some() {
                // Once they are in the video the files beside it go, which yt-dlp keeps otherwise.
                a.extend(["--embed-subs", "--compat-options", "no-keep-subs"].map(String::from));
            }
            if self.auto_subtitles {
                a.push("--write-auto-subs".into());
            }
        }
        if self.sponsorblock && cut {
            a.extend(["--sponsorblock-remove".to_string(), "sponsor,selfpromo,interaction".to_string()]);
        }
        a
    }
}

/// Whether what is asked for is sound without a picture, which gets a cover: a video would only have it
/// shown for a moment by the players that do, and not every container for one can hold it.
fn sound_only(m: &Media) -> bool {
    m.audio.is_some() || m.format.split('/').next().is_some_and(|f| !f.contains('+') && (f.starts_with("bestaudio") || f.starts_with("ba")))
}

/// The languages in `s` ("en, de pt-BR"), each checked: letters, digits, `-`, `.`, `*`. Anything
/// else is dropped, so nothing a user types can become another of yt-dlp's options.
pub fn subtitle_languages(s: &str) -> Vec<String> {
    s.split([',', ' ', ';'])
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.len() <= 20 && !l.starts_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || "-.*_".contains(c)))
        .take(20)
        .map(str::to_string)
        .collect()
}

/// A selector reIDM will pass on: yt-dlp's selector syntax, nothing else. It is an argument of
/// its own (never parsed by a shell), but there is no reason to accept anything wider.
pub fn valid_format(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+/[]<>=!*_.,-:^$~?".contains(c))
}

const YTDLP_REPO: &str = "https://github.com/yt-dlp/yt-dlp/releases";
/// A build of every day something changed, with the same files and checksums as the releases.
const YTDLP_NIGHTLY_REPO: &str = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases";
/// What follows the tag in the note of which yt-dlp is there, for a nightly build.
const NIGHTLY: &str = " nightly";
pub(crate) const DENO_REPO: &str = "https://github.com/denoland/deno/releases";
pub(crate) const FFMPEG_REPO: &str = "https://github.com/yt-dlp/FFmpeg-Builds/releases";
/// How often to look for a newer yt-dlp. YouTube breaks old versions; a day is soon enough.
pub(crate) const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);
/// How often to look for a newer Deno and ffmpeg: sites don't break them, but both read what strangers
/// send, so a copy must not stay for years. ffmpeg is a large download.
pub(crate) const RENEW_EVERY: Duration = Duration::from_secs(30 * 24 * 3600);
/// After a failed look for a newer yt-dlp, how long to keep using the copy there is before
/// asking again. Offline or behind a captive portal, asking at every video made each one wait
/// for GitHub's timeouts first — minutes for a queue of them.
pub(crate) const RECHECK_AFTER_FAILURE: Duration = Duration::from_secs(3600);
/// After failing to fetch a tool reIDM does not have at all, how long before trying again.
/// Short, because a video may not be had without it and the network may be back in a minute;
/// long enough that a queue of videos doesn't each sit through the same failure.
pub(crate) const REFETCH_AFTER_FAILURE: Duration = Duration::from_secs(120);
/// How long a tool server may take to answer, and then to send the next piece: a stalled
/// connection must fail, not hold the video (and its Pause) behind it for ever.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
const STALL_AFTER: Duration = Duration::from_secs(30);
/// The largest tool reIDM will download (ffmpeg's Windows build is about 100 MB), and the largest
/// checksum list: a misbehaving server must not be able to fill the disk or the memory.
const MAX_TOOL: u64 = 512 << 20;
const MAX_SUMS: usize = 1 << 20;
pub(crate) const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

/// The release asset that runs here, if yt-dlp publishes one.
fn ytdlp_asset() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        // The x64 build also runs on Windows on Arm, emulated.
        ("windows", "x86_64" | "aarch64") => Some("yt-dlp.exe"),
        ("windows", "x86") => Some("yt-dlp_x86.exe"),
        ("macos", _) => Some("yt-dlp_macos"),
        ("linux", "x86_64") => Some("yt-dlp_linux"),
        ("linux", "aarch64") => Some("yt-dlp_linux_aarch64"),
        _ => None,
    }
}

pub(crate) fn tools_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools")
}

/// A program on `PATH`, or in the places a Mac's package managers use, which an app started
/// from Finder doesn't have on its `PATH`.
pub(crate) fn find_on_path(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{EXE}");
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from));
    }
    dirs.into_iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

/// One fetch or update of each tool at a time — but one lock per tool, and only once the quick
/// "is it already here?" check has failed: a video whose yt-dlp is installed must not wait
/// while another fetches ffmpeg over a slow link.
static YTDLP_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static DENO_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static FFMPEG_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The last failed fetch or update check of each tool (by where it is installed), and why. In
/// memory: a restart is a fair moment to try again.
static FAILED: std::sync::Mutex<BTreeMap<PathBuf, (Instant, String)>> = std::sync::Mutex::new(BTreeMap::new());

/// Why fetching `tool` failed, if it did within `within`.
pub(crate) fn failed_recently(tool: &Path, within: Duration) -> Option<String> {
    FAILED.lock().unwrap().get(tool).filter(|(at, _)| at.elapsed() < within).map(|(_, why)| why.clone())
}

pub(crate) fn note_failure(tool: &Path, e: &anyhow::Error) {
    FAILED.lock().unwrap().insert(tool.to_path_buf(), (Instant::now(), format!("{e:#}")));
}

pub(crate) fn clear_failure(tool: &Path) {
    FAILED.lock().unwrap().remove(tool);
}

/// Whether `path` was modified within `within`.
pub(crate) fn modified_within(path: &Path, within: Duration) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < within))
}

/// Have the next look for a newer release of what `stamp` belongs to happen now. The stamp stays, as it
/// says which release is there.
pub(crate) fn due_now(stamp: &Path) {
    if let Ok(f) = std::fs::File::options().write(true).open(stamp) {
        let _ = f.set_modified(std::time::UNIX_EPOCH);
    }
}

/// How long a new tool may take to say its version. The standalone builds unpack themselves first, which
/// takes a slow machine a while, and a Mac checks a new program before it runs.
const RUNS_WITHIN: Duration = Duration::from_secs(120);

/// Run `exe` with `arg`, which makes it say its version: the first line of what it says. An error when it
/// doesn't run here.
pub(crate) async fn first_words(exe: &Path, arg: &str) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(exe)?.permissions().mode();
        if mode & 0o100 == 0 {
            std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let mut tries = 0;
    let out = loop {
        let mut cmd = tokio::process::Command::new(exe);
        cmd.arg(arg).stdin(std::process::Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        match tokio::time::timeout(RUNS_WITHIN, cmd.output()).await.context("it did not answer")? {
            // Just written: another program that reIDM started at that moment can hold it open for a
            // little longer, and a file open for writing can't be run.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            r => break r?,
        }
    };
    if !out.status.success() {
        bail!("it stopped with {}", out.status);
    }
    let said = String::from_utf8_lossy(&out.stdout);
    Ok(said.lines().next().unwrap_or("").trim().chars().take(200).collect())
}

/// Where a new copy of the tool at `path` waits until it has shown that it runs. With `path`'s own
/// ending, which Windows goes by.
pub(crate) fn on_trial(path: &Path) -> PathBuf {
    path.with_file_name(format!("{}.new{EXE}", path.file_stem().and_then(|s| s.to_str()).unwrap_or("tool")))
}

/// Move the verified new copy `new` to `path`, if it runs; otherwise it goes, and what is at `path` stays.
pub(crate) async fn place_if_it_runs(new: &Path, path: &Path) -> Result<()> {
    if let Err(e) = first_words(new, "--version").await {
        let _ = std::fs::remove_file(new);
        return Err(e.context("the new version doesn't run here"));
    }
    place_executable(new, path)
}

/// The unit [`with_retries`] pauses in: seconds, and in unit tests hundredths of one, so the
/// tests of failing servers don't sit through the real pauses.
const RETRY_UNIT: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(1) };

/// Try `op` up to three times, pausing longer each time: a connection dropped halfway through
/// a 40 MB download is common enough not to fail a video over.
async fn with_retries<T, F: std::future::Future<Output = Result<T>>>(mut op: impl FnMut() -> F) -> Result<T> {
    let mut last = None;
    for wait in [0, 2, 6] {
        tokio::time::sleep(RETRY_UNIT * wait).await;
        match op().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                tracing::debug!("tool download attempt failed: {e:#}");
                last = Some(e);
            }
        }
    }
    Err(last.expect("at least one attempt"))
}

/// The newest release's tag, from where `releases/latest` redirects to, without the API (and
/// its rate limit).
pub(crate) async fn latest_tag(http: &reqwest::Client, repo: &str) -> Result<String> {
    with_retries(|| async {
        // The page it leads to isn't read: only its address is of interest.
        let r = tokio::time::timeout(ANSWER_WITHIN, http.get(format!("{repo}/latest")).send()).await.context("the server did not answer")??;
        Ok(tag_in(r.url().as_str()).with_context(|| format!("GitHub answered {} instead of naming the latest release", r.status()))?.to_string())
    })
    .await
}

/// The release's tag in the address of its page.
pub(crate) fn tag_in(page: &str) -> Option<&str> {
    page.rsplit_once("/tag/").map(|(_, t)| t).filter(|t| !t.is_empty() && !t.contains('/'))
}

/// A GET that must be answered within [`ANSWER_WITHIN`]. The engine's client has no overall
/// timeout (a download may rightly take hours), so a tool fetch sets its own.
async fn get(http: &reqwest::Client, url: &str) -> Result<reqwest::Response> {
    let r = tokio::time::timeout(ANSWER_WITHIN, http.get(url).send()).await.context("the server did not answer")??;
    Ok(r.error_for_status()?)
}

/// A small file (a checksum list), in memory.
async fn fetch_small(http: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    with_retries(|| async { crate::torrent::read_capped(get(http, url).await?, MAX_SUMS, STALL_AFTER, "the checksum list").await })
        .await
        .with_context(|| format!("downloading {url}"))
}

/// Download `url` into the file `dest`, a network read at a time, and return its SHA-256 — the
/// hash is worked out as the bytes arrive, so a 100 MB archive never sits in memory.
pub(crate) async fn fetch_to(http: &reqwest::Client, url: &str, dest: &Path) -> Result<String> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    with_retries(|| async {
        let r = get(http, url).await?;
        if r.content_length().is_some_and(|n| n > MAX_TOOL) {
            bail!("the file is larger than {} MiB; not downloading it", MAX_TOOL >> 20);
        }
        // Created afresh on every attempt: a retry starts from the first byte, so a half-written
        // file from a dropped connection can't be mistaken for the start of this one.
        let mut f = tokio::fs::File::create(dest).await.with_context(|| format!("cannot write {}", dest.display()))?;
        let mut hash = Sha256::new();
        let (mut body, mut got) = (r.bytes_stream(), 0u64);
        loop {
            let chunk = match tokio::time::timeout(STALL_AFTER, body.next()).await {
                Err(_) => bail!("the download stalled for {}s", STALL_AFTER.as_secs()),
                Ok(None) => break,
                Ok(Some(c)) => c?,
            };
            got += chunk.len() as u64;
            if got > MAX_TOOL {
                bail!("the file is larger than {} MiB; not downloading it", MAX_TOOL >> 20);
            }
            hash.update(&chunk);
            f.write_all(&chunk).await?;
        }
        // tokio reports a failed write only at the next operation: flush to see it now.
        f.flush().await?;
        f.sync_all().await?;
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>())
    })
    .await
    .with_context(|| format!("downloading {url}"))
}

/// Download `asset` into `dest` and check it against the SHA-256 listed for it in `sums_url`.
/// On any failure `dest` is gone: nothing unverified is left where it could be taken for a tool.
async fn fetch_verified(http: &reqwest::Client, url: &str, sums_url: &str, asset: &str, dest: &Path) -> Result<()> {
    let sums = String::from_utf8_lossy(&fetch_small(http, sums_url).await?).into_owned();
    let want = expected_hash(&sums, asset).with_context(|| format!("{asset} is not in the release's checksums"))?;
    let got = fetch_to(http, url, dest).await.inspect_err(|_| {
        let _ = std::fs::remove_file(dest);
    })?;
    if got != want {
        let _ = std::fs::remove_file(dest);
        bail!("{asset} did not match its published checksum; not using it");
    }
    Ok(())
}

/// The SHA-256 a checksums file gives for `asset`: from a `hash  name` line, or, in a file
/// for that one asset (Deno publishes PowerShell's `Hash : …` listing for Windows), its only hash.
fn expected_hash(sums: &str, asset: &str) -> Option<String> {
    let is_hash = |t: &str| t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit());
    let named = sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (hash, name) = (it.next()?, it.next()?);
        (is_hash(hash) && name.trim_start_matches('*') == asset).then(|| hash.to_ascii_lowercase())
    });
    named.or_else(|| {
        let hashes: Vec<&str> = sums.split(|c: char| !c.is_ascii_hexdigit()).filter(|t| is_hash(t)).collect();
        (hashes.len() == 1 && !sums.lines().any(|l| l.split_whitespace().nth(1).is_some_and(|n| n.ends_with(".zip") && n != asset)))
            .then(|| hashes[0].to_ascii_lowercase())
    })
}

fn le16(b: &[u8], o: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(b.get(o..o + 2).context("truncated zip")?.try_into()?))
}

fn le32(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(o..o + 4).context("truncated zip")?.try_into()?))
}

/// Unpack the entries of the zip archive at `zip` for which `dest` names a place. Enough of the
/// format for release archives: stored and deflated entries, no zip64. Read from the file an
/// entry at a time — only the directory is held in memory, never the archive or a whole entry.
fn unzip(zip: &Path, dest: impl Fn(&str) -> Option<PathBuf>) -> Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(zip)?;
    let len = f.metadata()?.len();
    // The end-of-directory record is in the last 22 bytes, after a comment of up to 64 KiB.
    let tail_len = len.min(22 + 65535);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    let eocd = (0..tail.len().saturating_sub(21)).rev().find(|&o| tail[o..o + 4] == [0x50, 0x4b, 0x05, 0x06]).context("not a zip archive")?;
    let entries = le16(&tail, eocd + 10)? as usize;
    let (dir_len, dir_at) = (le32(&tail, eocd + 12)? as u64, le32(&tail, eocd + 16)? as u64);
    if dir_at + dir_len > len {
        bail!("truncated zip");
    }
    f.seek(SeekFrom::Start(dir_at))?;
    let mut cd = vec![0u8; dir_len as usize];
    f.read_exact(&mut cd)?;
    let mut at = 0usize;
    let mut written = 0;
    for _ in 0..entries {
        if le32(&cd, at)? != 0x0201_4b50 {
            bail!("damaged zip directory");
        }
        let method = le16(&cd, at + 10)?;
        let (csize, size) = (le32(&cd, at + 20)?, le32(&cd, at + 24)?);
        let (n, e, c) = (le16(&cd, at + 28)? as usize, le16(&cd, at + 30)? as usize, le16(&cd, at + 32)? as usize);
        let local = le32(&cd, at + 42)? as u64;
        let name = String::from_utf8_lossy(cd.get(at + 46..at + 46 + n).context("truncated zip")?).into_owned();
        at += 46 + n + e + c;
        if name.ends_with('/') || name.starts_with('/') || name.starts_with('\\') || name.contains("..") || name.contains('\0') {
            continue;
        }
        let Some(out) = dest(&name) else { continue };
        if csize == u32::MAX || size == u32::MAX {
            bail!("zip64 archives are not supported");
        }
        let mut head = [0u8; 30];
        f.seek(SeekFrom::Start(local))?;
        f.read_exact(&mut head)?;
        if le32(&head, 0)? != 0x0403_4b50 {
            bail!("damaged zip entry {name}");
        }
        let data = local + 30 + le16(&head, 26)? as u64 + le16(&head, 28)? as u64;
        f.seek(SeekFrom::Start(data))?;
        let raw = (&mut f).take(csize as u64);
        match method {
            0 => install_from(&out, raw, size as u64)?,
            8 => install_from(&out, flate2::read::DeflateDecoder::new(raw), size as u64)?,
            m => bail!("unsupported zip compression method {m}"),
        }
        written += 1;
    }
    Ok(written)
}

/// Write what `from` gives — exactly `len` bytes, or it is a damaged entry — to `path` as an
/// executable, replacing what is there only once it is complete.
fn install_from(path: &Path, from: impl std::io::Read, len: u64) -> Result<()> {
    let tmp = path.with_extension("download");
    let written = (|| -> Result<()> {
        let mut out = std::fs::File::create(&tmp)?;
        // One byte more than promised is enough to know the entry lied about its size.
        let n = std::io::copy(&mut from.take(len + 1), &mut out)?;
        if n != len {
            bail!("damaged archive entry for {}", path.display());
        }
        out.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    place_executable(&tmp, path)
}

/// Make the verified file `tmp` executable and move it to `path`.
pub(crate) fn place_executable(tmp: &Path, path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    // On Windows a running yt-dlp can't be replaced; the update then waits for the next check.
    std::fs::rename(tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(tmp);
    })?;
    Ok(())
}

/// The yt-dlp to run: reIDM's own copy, fetched or updated as needed; a system one only when
/// reIDM's can't be had (offline on first use, or no build for this system). `nightly`: its newest build,
/// not its newest release; the other kind is replaced at once.
pub(crate) async fn ytdlp(http: &reqwest::Client, data_dir: &Path, nightly: bool) -> Result<PathBuf> {
    ytdlp_from(http, data_dir, if nightly { YTDLP_NIGHTLY_REPO } else { YTDLP_REPO }, nightly).await
}

/// The other kind of yt-dlp was chosen: a failure to get the last one says nothing of this one.
pub(crate) fn ytdlp_switched(data_dir: &Path) {
    clear_failure(&tools_dir(data_dir).join(format!("yt-dlp{EXE}")));
}

pub(crate) async fn ytdlp_from(http: &reqwest::Client, data_dir: &Path, repo: &str, nightly: bool) -> Result<PathBuf> {
    let dir = tools_dir(data_dir);
    let path = dir.join(format!("yt-dlp{EXE}"));
    let stamp = dir.join("yt-dlp.version");
    let there = || std::fs::read_to_string(&stamp).unwrap_or_default().trim().to_string();
    // Installed, of the kind asked for, and either checked within the day or the last check failed within the hour.
    let current = || path.is_file() && (modified_within(&stamp, CHECK_EVERY) && there().ends_with(NIGHTLY) == nightly || failed_recently(&path, RECHECK_AFTER_FAILURE).is_some());
    if current() {
        return Ok(path);
    }
    let Some(asset) = ytdlp_asset() else {
        return find_on_path("yt-dlp").context("yt-dlp publishes no build for this system; install yt-dlp and put it on the PATH");
    };
    let _one = YTDLP_LOCK.lock().await;
    // Another download may have done it while this one waited.
    if current() {
        return Ok(path);
    }
    if !path.is_file() {
        if let Some(why) = failed_recently(&path, REFETCH_AFTER_FAILURE) {
            return find_on_path("yt-dlp").ok_or_else(|| anyhow!("could not get yt-dlp, which reIDM needs for this download: {why} (reIDM tries again in a couple of minutes; check the connection to github.com)"));
        }
    }
    let fetched = async {
        let tag = latest_tag(http, repo).await?;
        let known_as = format!("{tag}{}", if nightly { NIGHTLY } else { "" });
        if path.is_file() && there() == known_as {
            return Ok(known_as); // still the newest
        }
        tracing::info!("fetching yt-dlp {known_as}");
        std::fs::create_dir_all(&dir)?;
        let tmp = on_trial(&path);
        fetch_verified(http, &format!("{repo}/download/{tag}/{asset}"), &format!("{repo}/download/{tag}/SHA2-256SUMS"), asset, &tmp).await?;
        place_if_it_runs(&tmp, &path).await?;
        anyhow::Ok(known_as)
    }
    .await;
    match fetched {
        Ok(known_as) => {
            clear_failure(&path);
            let _ = std::fs::write(&stamp, known_as);
            Ok(path)
        }
        Err(e) => {
            note_failure(&path, &e);
            if path.is_file() {
                // Keep working with what there is, and look again in an hour.
                tracing::warn!("could not check for a newer yt-dlp: {e:#}");
                Ok(path)
            } else {
                find_on_path("yt-dlp").ok_or_else(|| e.context("could not get yt-dlp, which reIDM needs for this download"))
            }
        }
    }
}

/// Look for a newer copy of the tool at `own` while the one there does its work, if a month has gone by
/// since the last look. Not over a metered connection.
fn renew_meanwhile(own: &Path, stamp: &Path, look: impl std::future::Future<Output = Result<()>> + Send + 'static) {
    if modified_within(stamp, RENEW_EVERY) || failed_recently(own, RECHECK_AFTER_FAILURE).is_some() {
        return;
    }
    tokio::spawn(async move {
        if tokio::task::spawn_blocking(crate::network::metered).await.ok().flatten() == Some(true) {
            return;
        }
        if let Err(e) = look.await {
            tracing::warn!("keeping the video tool there is: {e:#}");
        }
    });
}

/// The program itself, of what [`ffmpeg`] found: reIDM's own is a folder.
pub(crate) fn ffmpeg_program(found: &Path) -> PathBuf {
    if found.is_dir() { found.join(format!("ffmpeg{EXE}")) } else { found.to_path_buf() }
}

/// ffmpeg for joining video and audio: the system's, or on Windows one reIDM fetches.
pub(crate) async fn ffmpeg(http: &reqwest::Client, data_dir: &Path) -> Result<Option<PathBuf>> {
    let own = tools_dir(data_dir).join("ffmpeg");
    if own.join(format!("ffmpeg{EXE}")).is_file() {
        if cfg!(windows) {
            let (h, d) = (http.clone(), data_dir.to_path_buf());
            renew_meanwhile(&own, &tools_dir(data_dir).join("ffmpeg.version"), async move { update_ffmpeg(&h, &d, FFMPEG_REPO).await });
        }
        return Ok(Some(own));
    }
    if let Some(p) = find_on_path("ffmpeg") {
        return Ok(Some(p));
    }
    if !cfg!(windows) {
        return Ok(None);
    }
    update_ffmpeg(http, data_dir, FFMPEG_REPO).await?;
    Ok(Some(own))
}

/// Fetch ffmpeg, or the newest build of it when the one there was last looked at a month ago.
pub(crate) async fn update_ffmpeg(http: &reqwest::Client, data_dir: &Path, repo: &str) -> Result<()> {
    let tools = tools_dir(data_dir);
    let (own, stamp) = (tools.join("ffmpeg"), tools.join("ffmpeg.version"));
    let _one = FFMPEG_LOCK.lock().await;
    let there = || own.join("ffmpeg.exe").is_file();
    // Another download may have done it, or failed to, while this one waited.
    if there() && modified_within(&stamp, RENEW_EVERY) {
        return Ok(());
    }
    if let Some(why) = failed_recently(&own, REFETCH_AFTER_FAILURE) {
        bail!("{why}");
    }
    let r = fetch_ffmpeg(http, &tools, repo, there().then(|| std::fs::read_to_string(&stamp).unwrap_or_default())).await;
    match &r {
        Ok(sum) => {
            clear_failure(&own);
            let _ = std::fs::write(&stamp, sum);
        }
        Err(e) => note_failure(&own, e),
    }
    r.map(drop)
}

/// Put the newest ffmpeg into `tools`, unless it is the one with the checksum `have`. Its builds have no
/// numbers, only the latest: the checksum, returned, tells them apart.
async fn fetch_ffmpeg(http: &reqwest::Client, tools: &Path, repo: &str, have: Option<String>) -> Result<String> {
    // The "shared" build: half the size of the static one, its DLLs beside ffmpeg.exe.
    let asset = if std::env::consts::ARCH == "aarch64" { "ffmpeg-master-latest-winarm64-gpl-shared.zip" } else { "ffmpeg-master-latest-win64-gpl-shared.zip" };
    let sums_url = format!("{repo}/download/latest/checksums.sha256");
    let sums = String::from_utf8_lossy(&fetch_small(http, &sums_url).await?).into_owned();
    let sum = expected_hash(&sums, asset).with_context(|| format!("{asset} is not in the release's checksums"))?;
    if have.is_some_and(|h| h.trim() == sum) {
        return Ok(sum);
    }
    tracing::info!("fetching ffmpeg ({asset})");
    std::fs::create_dir_all(tools)?;
    let zip = tools.join("ffmpeg.zip.download");
    fetch_verified(http, &format!("{repo}/download/latest/{asset}"), &sums_url, asset, &zip).await?;
    // Unpacked into a folder of its own and renamed into place only when complete: a disk that
    // filled halfway used to leave an ffmpeg.exe without its DLLs, taken for installed, and
    // every merge failed from then on.
    let staging = tools.join("ffmpeg.partial");
    let (z, s) = (zip.clone(), staging.clone());
    let unpacked = tokio::task::spawn_blocking(move || -> Result<()> {
        let _ = std::fs::remove_dir_all(&s);
        std::fs::create_dir_all(&s)?;
        // From its `bin` folder: ffmpeg.exe, ffprobe.exe and the libraries they load (not ffplay).
        unzip(&z, |name| {
            let (dir, file) = name.rsplit_once('/')?;
            if file.contains('\\') {
                return None;
            }
            let wanted = file.eq_ignore_ascii_case("ffmpeg.exe") || file.eq_ignore_ascii_case("ffprobe.exe") || file.to_ascii_lowercase().ends_with(".dll");
            ((dir.ends_with("/bin") || dir == "bin") && wanted).then(|| s.join(file))
        })?;
        anyhow::ensure!(s.join("ffmpeg.exe").is_file(), "the archive did not contain ffmpeg.exe");
        Ok(())
    })
    .await?;
    let _ = std::fs::remove_file(&zip);
    let placed = async {
        unpacked.with_context(|| format!("unpacking {asset}"))?;
        first_words(&staging.join("ffmpeg.exe"), "-version").await.context("the new ffmpeg doesn't run here")?;
        // The old one steps aside first, whole: Windows doesn't let a folder go whose program runs, and
        // then it stays as it is until the next look.
        let (own, old) = (tools.join("ffmpeg"), tools.join("ffmpeg.old"));
        let _ = std::fs::remove_dir_all(&old);
        if own.exists() {
            std::fs::rename(&own, &old).context("ffmpeg is in use")?;
        }
        // A virus scanner looks at new programs for a moment, and Windows holds the folder until it is done.
        let mut tries = 0;
        let moved = loop {
            match std::fs::rename(&staging, &own) {
                Err(_) if cfg!(windows) && tries < 10 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                r => break r,
            }
        };
        if let Err(e) = moved {
            let _ = std::fs::rename(&old, &own);
            return Err(e.into());
        }
        let _ = std::fs::remove_dir_all(&old);
        anyhow::Ok(())
    }
    .await;
    if placed.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    placed?;
    Ok(sum)
}

/// The Deno build that runs here, if there is one.
pub(crate) fn deno_target() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => "x86_64-pc-windows-msvc",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", _) => "x86_64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        _ => return None,
    })
}

/// The JavaScript runtime yt-dlp needs to read YouTube's player, as yt-dlp's `--js-runtimes`
/// value (`deno:/path/to/deno`): reIDM's own Deno, an installed Deno, Node or Bun, or else a
/// Deno fetched now. `None` when there is none to be had: yt-dlp then finds few formats or none.
pub(crate) async fn js_runtime(http: &reqwest::Client, data_dir: &Path) -> Option<String> {
    let own = tools_dir(data_dir).join(format!("deno{EXE}"));
    if own.is_file() {
        let (h, d) = (http.clone(), data_dir.to_path_buf());
        renew_meanwhile(&own, &tools_dir(data_dir).join("deno.version"), async move { update_deno(&h, &d, DENO_REPO).await });
        return Some(format!("deno:{}", own.display()));
    }
    if let Some((name, path)) = js_on_path() {
        return Some(format!("{name}:{}", path.display()));
    }
    // Without a runtime yt-dlp still runs (with fewer formats), so a failed fetch is not
    // retried at every video.
    if deno_target().is_none() || failed_recently(&own, REFETCH_AFTER_FAILURE).is_some() {
        return None;
    }
    match update_deno(http, data_dir, DENO_REPO).await {
        Ok(()) => Some(format!("deno:{}", own.display())),
        Err(e) => {
            tracing::warn!("no JavaScript runtime for yt-dlp: {e:#}");
            None
        }
    }
}

/// The JavaScript runtime installed on this computer, if there is one: its name and where it is.
pub(crate) fn js_on_path() -> Option<(&'static str, PathBuf)> {
    ["deno", "node", "bun"].into_iter().find_map(|n| find_on_path(n).map(|p| (n, p)))
}

/// Fetch Deno, or a newer one when the one there was last looked at a month ago.
pub(crate) async fn update_deno(http: &reqwest::Client, data_dir: &Path, repo: &str) -> Result<()> {
    let target = deno_target().context("Deno publishes no build for this system")?;
    let tools = tools_dir(data_dir);
    let (own, stamp) = (tools.join(format!("deno{EXE}")), tools.join("deno.version"));
    let _one = DENO_LOCK.lock().await;
    // Another download may have done it, or failed to, while this one waited.
    if own.is_file() && modified_within(&stamp, RENEW_EVERY) {
        return Ok(());
    }
    if let Some(why) = failed_recently(&own, REFETCH_AFTER_FAILURE) {
        bail!("{why}");
    }
    let fetched = async {
        let tag = latest_tag(http, repo).await?;
        if own.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|t| t.trim() == tag) {
            return Ok(tag); // still the newest
        }
        let asset = format!("deno-{target}.zip");
        tracing::info!("fetching Deno {tag}, which yt-dlp needs for YouTube");
        std::fs::create_dir_all(&tools)?;
        let zip = tools.join("deno.zip.download");
        fetch_verified(http, &format!("{repo}/download/{tag}/{asset}"), &format!("{repo}/download/{tag}/{asset}.sha256sum"), &asset, &zip).await?;
        let new = on_trial(&own);
        let (z, o) = (zip.clone(), new.clone());
        let exe = format!("deno{EXE}");
        let unpacked = tokio::task::spawn_blocking(move || unzip(&z, |name| (name == exe).then(|| o.clone()))).await?;
        let _ = std::fs::remove_file(&zip);
        anyhow::ensure!(unpacked? == 1, "{asset} did not contain deno{EXE}");
        place_if_it_runs(&new, &own).await?;
        anyhow::Ok(tag)
    }
    .await;
    match fetched {
        Ok(tag) => {
            clear_failure(&own);
            let _ = std::fs::write(&stamp, tag);
            Ok(())
        }
        Err(e) => {
            note_failure(&own, &e);
            Err(e)
        }
    }
}

/// `fut`, unless `cancel` is set first: then `None`, and `fut` is dropped — a tool fetch it was
/// running stops with it.
async fn unless_stopped<T>(cancel: &AtomicBool, fut: impl std::future::Future<Output = T>) -> Option<T> {
    tokio::select! {
        v = fut => Some(v),
        _ = async { while !cancel.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(100)).await } } => None,
    }
}

/// yt-dlp's leftovers for a download saved as `path`: its `.part` files, the unmerged video
/// and audio (`name.f137.mp4`), and its resume notes.
pub(crate) fn leftovers(path: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(|s| s.to_str())) else { return vec![] };
    let prefix = format!("{stem}.");
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { return false };
            let Some(rest) = name.strip_prefix(&prefix) else { return false };
            // `f137.mp4`, `f251-drc.webm`: a format id, which starts with a digit, then an extension.
            let unmerged = rest
                .strip_prefix('f')
                .and_then(|r| r.split_once('.'))
                .is_some_and(|(id, _)| id.starts_with(|c: char| c.is_ascii_digit()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
            name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".part-Frag") || unmerged
        })
        .collect()
}

/// One line of yt-dlp's progress, from the template [`Manager::run_media`] gives it.
#[derive(Debug, PartialEq)]
struct Progress {
    done: u64,
    total: Option<u64>,
    format: String,
}

/// `REIDM-SIZE <size> <bitrate> <duration>`: the size yt-dlp knows, or else one worked out from
/// the stream's average bitrate (kbit/s) and its length — a live recording or an HLS stream often
/// says only those — so the list shows a size and the time left from the start.
fn size_or_estimate(line: &str) -> Option<u64> {
    let num = |s: Option<&str>| s.and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0);
    let mut it = line.split_whitespace();
    let (size, tbr, secs) = (num(it.next()), num(it.next()), num(it.next()));
    size.or_else(|| Some(tbr? * 125.0 * secs?)).map(|v| v as u64)
}

/// `REIDM-PROGRESS <done> <total> <format's size> <estimate> <format id>`; yt-dlp writes `NA`
/// for what it doesn't know. The total, when there is one, else the size YouTube gives for the
/// format, else yt-dlp's running estimate — which, for a format fetched in pieces, swings
/// wildly until the end.
fn parse_progress(line: &str) -> Option<Progress> {
    let mut it = line.strip_prefix("REIDM-PROGRESS ")?.split_whitespace();
    let num = |s: Option<&str>| s.and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).map(|v| v as u64);
    let done = num(it.next())?;
    let exact = num(it.next());
    let declared = num(it.next()).filter(|n| *n > 0);
    let estimate = num(it.next());
    let format = it.next().unwrap_or("").to_string();
    Some(Progress { done, total: exact.or(declared).or(estimate), format })
}

/// The cookie header the browser sent, as the cookies file yt-dlp reads.
pub(crate) fn cookie_file(cookie: &str, page: &url::Url) -> String {
    let host = page.host_str().unwrap_or("");
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return out;
    }
    // `.youtube.com` covers `www.` and `m.` as the browser's own cookies do.
    let domain = format!(".{}", host.trim_start_matches("www.").trim_start_matches("m."));
    for pair in cookie.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if !k.is_empty() && !k.contains(['\t', '\n', '\r', '\0']) && !v.contains(['\t', '\n', '\r', '\0']) {
                out.push_str(&format!("{domain}\tTRUE\t/\tTRUE\t0\t{k}\t{v}\n"));
            }
        }
    }
    out
}

/// Whether YouTube's refusal is one that the same video, asked for by nobody in particular, may
/// not meet. A video for grown-ups, for members or a private one is out of reach without.
fn refused_to_the_signed_in(why: &str) -> bool {
    ["The page needs to be reloaded", "Requested format is not available", "HTTP Error 403"].iter().any(|s| why.contains(s))
}

/// What to tell the user when yt-dlp fails: its own `ERROR:` line, made a little plainer.
fn explain(stderr: &[String], code: Option<i32>) -> String {
    let err = stderr.iter().rev().find_map(|l| l.strip_prefix("ERROR: ")).map(|s| s.trim().to_string());
    let msg = err.or_else(|| stderr.last().cloned()).unwrap_or_else(|| format!("yt-dlp stopped (exit code {})", code.map_or("?".into(), |c| c.to_string())));
    if msg.contains("ffmpeg is not installed") || msg.contains("ffmpeg not found") {
        return "this quality comes as separate video and audio, which need ffmpeg to be joined: install ffmpeg (Linux: sudo apt install ffmpeg; macOS: brew install ffmpeg), or pick a format with sound".into();
    }
    if msg.contains("Sign in to confirm") {
        return format!("{msg} (YouTube wants a signed-in browser: open the video while signed in to YouTube and try again)");
    }
    if untrusted(&msg) {
        return format!("{msg} (neither yt-dlp nor this computer trusts the site's certificate. An antivirus or a company network that looks into HTTPS has a certificate of its own, which must be installed in the system)");
    }
    if msg.to_ascii_lowercase().contains("unable to extract") || msg.contains("Requested format is not available") {
        return format!("{msg} (sites change, and a newer yt-dlp often knows how: Options › Downloads › Videos › Update now, or “reidm tools --update”. When that doesn't help, yt-dlp's nightly builds, in Options › Advanced, may know it already)");
    }
    if msg.contains("Unsupported URL") {
        return "yt-dlp finds no video on this page; if one plays there, open the list of the reIDM button over it (or the extension's popup) and pick a stream".into();
    }
    msg
}

/// Stop yt-dlp and whatever it started (the standalone builds run as two processes, and
/// ffmpeg may be running too), and wait for it to go. At once and by force: yt-dlp ignores a
/// polite signal in the middle of a transfer, and it resumes from its `.part` files either way.
pub(crate) async fn kill_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(windows)]
        {
            // Through tokio: run synchronously, taskkill held up a runtime thread for as long
            // as it took.
            let mut c = tokio::process::Command::new("taskkill");
            c.args(["/F", "/T", "/PID", &pid.to_string()]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            let _ = tokio::time::timeout(Duration::from_secs(5), c.status()).await;
        }
        #[cfg(unix)]
        if let Ok(group) = libc::pid_t::try_from(pid) {
            // Its own process group, set at spawn: all of it. A system call rather than
            // `kill(1)`, which an app started from Finder may not find on its PATH.
            // SAFETY: killpg only sends a signal; the group is the one this child leads.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
    let _ = child.start_kill();
    // Waiting reaps it; a child that is never waited for stays a zombie as long as reIDM runs.
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

/// Put the chapters in `from` into a folder beside the finished `video` and named after it. `None` when
/// there are none.
fn place_chapters(from: &Path, video: &Path) -> Result<Option<PathBuf>> {
    let files: Vec<PathBuf> = std::fs::read_dir(from).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect()).unwrap_or_default();
    let (Some(dir), Some(stem), false) = (video.parent(), video.file_stem(), files.is_empty()) else { return Ok(None) };
    let to = crate::unique_path(dir, &format!("{} - chapters", stem.to_string_lossy()), |_| false);
    std::fs::create_dir(&to).with_context(|| format!("cannot make {}", to.display()))?;
    for f in files {
        let dest = to.join(f.file_name().context("a chapter without a name")?);
        // On another drive, a rename can't move it.
        if std::fs::rename(&f, &dest).is_err() {
            std::fs::copy(&f, &dest).with_context(|| format!("cannot save {}", dest.display()))?;
        }
    }
    Ok(Some(to))
}

/// The next line from yt-dlp, decoded leniently: a title in another encoding must not end the
/// reading (yt-dlp would then block on a full pipe, and the download hang). `buf` keeps a line
/// read halfway when the caller's `select!` moves on, so this is safe to cancel.
async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R, buf: &mut Vec<u8>) -> std::io::Result<Option<String>> {
    loop {
        if let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            return Ok(Some(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string()));
        }
        let had = buf.len();
        if r.read_until(b'\n', buf).await? == 0 {
            if had == 0 && buf.is_empty() {
                return Ok(None);
            }
            let line = String::from_utf8_lossy(buf).trim_end_matches('\r').to_string();
            buf.clear();
            return Ok(Some(line));
        }
    }
}

/// The steps of yt-dlp after which ffmpeg has written the file anew.
const FFMPEG_STEPS: [&str; 7] = ["Merger", "VideoRemuxer", "ExtractAudio", "EmbedSubtitle", "ModifyChapters", "Metadata", "SplitChapters"];

/// Have ffmpeg count an MP4's length in thousandths of a second, as it always did. Since 9.1 it counts finer,
/// and Apple's players go silent some minutes into a long one. It passes this over for any other type of file.
fn count_in_thousandths(cmd: &mut tokio::process::Command) {
    for step in FFMPEG_STEPS {
        cmd.args(["--postprocessor-args", &format!("{step}+ffmpeg_o:-movie_timescale 1000")]);
    }
}

/// A file of this name in a download's folder says that what it records is live.
const LIVE: &str = "live";

/// A file with something recorded.
pub(crate) struct Recorded {
    pub path: PathBuf,
    stem: String,
    /// What its content is, whatever its name says: a stream of parts is `ts`.
    pub ext: String,
    pub len: u64,
}

/// What a recording has left in `work`.
pub(crate) fn recorded_in(work: &Path) -> Result<Vec<Recorded>> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(work)?.flatten() {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        let Some((stem, ext)) = name.strip_suffix(".part").unwrap_or(&name).rsplit_once('.') else { continue };
        if stem == crate::recording::MAKING {
            continue; // half a copy of what is there as well
        }
        let recorded = name.ends_with(".part") || ["mp4", "mkv", "webm", "ts", "m4a", "mp3", "flv", "mov"].contains(&ext);
        let Some(len) = e.metadata().ok().filter(|m| recorded && m.is_file() && m.len() > 0).map(|m| m.len()) else { continue };
        let mut head = [0u8; 189];
        let ts = std::fs::File::open(&path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && head[0] == 0x47 && head[188] == 0x47;
        found.push(Recorded { stem: stem.to_string(), ext: if ts { "ts" } else { ext }.to_string(), path, len });
    }
    Ok(found)
}

/// Move a file, also to another drive: there it is copied, and only then is the first one gone.
pub(crate) fn move_file(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_err() {
        if let Err(e) = std::fs::copy(from, to) {
            let _ = std::fs::remove_file(to);
            return Err(e).with_context(|| format!("cannot save {}", to.display()));
        }
        std::fs::remove_file(from)?;
    }
    Ok(())
}

/// What was recorded of something live, put into `dir` under a name of its own, and the note of it taken
/// away. yt-dlp has ffmpeg record what is live, and ffmpeg begins its file anew each time: the minutes
/// that have gone can't be had again. A recording is a stream of parts (MPEG-TS), which plays wherever it
/// was cut off.
fn keep_recorded(work: &Path, dir: &Path) -> Result<Vec<PathBuf>> {
    if !work.join(LIVE).is_file() {
        return Ok(vec![]);
    }
    let mut kept = Vec::new();
    for r in recorded_in(work)? {
        std::fs::create_dir_all(dir)?;
        let to = (1..).map(|n| dir.join(format!("{} (part {n}).{}", r.stem, r.ext))).find(|p| !p.exists()).context("no free name")?;
        move_file(&r.path, &to)?;
        kept.push(to);
    }
    std::fs::remove_file(work.join(LIVE))?;
    Ok(kept)
}

/// How one run of yt-dlp ended.
enum Ended {
    Stopped,
    /// Finished, with the file it saved.
    Done(PathBuf),
    /// Finished, it said, and there is no file.
    NoFile { stderr: Vec<String> },
    /// Failed. `progressed`: it moved the download on before failing.
    Failed { stderr: Vec<String>, code: Option<i32>, progressed: bool },
    /// Stopped by reIDM to start it again with new settings (a new speed limit).
    Restart,
    /// Stopped by reIDM: another file already has the name it chose.
    NameTaken,
    /// Stopped by reIDM: the name it chose is one of Windows' devices (`CON.mp4`), which no file there can have.
    NameReserved,
    /// Stopped by reIDM: the video, this long, ends before the part asked for begins.
    TooShort(crate::cut::Moment),
}

/// How many times one download runs yt-dlp again after a failure partway through. Each run
/// reads the video's page again, so it gets fresh addresses — YouTube's expire after about six
/// hours, and a long download outlives them. Every retry needs the run before to have made
/// progress, so a video that fails at once still fails at once.
const CARRY_ON: u32 = 20;

/// The fewest seconds between two restarts of yt-dlp for a changed speed limit: dragging a
/// slider must not restart it at every step.
const RESTART_AT_MOST_EVERY: Duration = Duration::from_secs(5);

/// An options file telling yt-dlp which proxy to use (`--proxy`), so the proxy's password is
/// never on a command line, where every user of the computer could read it. Readable by this
/// user only, and removed when dropped.
struct ProxyFile(PathBuf);

impl Drop for ProxyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// yt-dlp's options-file line for `proxy` (an empty one means "connect directly"). The address
/// is quoted; it holds no quote of its own (its user name and password are percent-encoded, and
/// a host name with one is refused).
fn proxy_option(proxy: &str) -> String {
    format!("--proxy \"{proxy}\"\n")
}

impl Manager {
    /// The `--config-locations` file with the proxy yt-dlp should use for `page`, written into `dir`; none
    /// when yt-dlp should follow the system, as reIDM does.
    fn ytdlp_proxy(&self, dir: &Path, page: &str, meter: Option<&crate::meter::Meter>) -> Option<ProxyFile> {
        static N: AtomicU64 = AtomicU64::new(0);
        let proxy = match meter {
            Some(m) => m.url.clone(),
            None => self.0.settings.lock().unwrap().proxy.for_videos(page)?,
        };
        let path = dir.join(format!("yt-dlp-proxy-{}-{}.conf", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        match write_private(&path, &proxy_option(&proxy)) {
            Ok(()) => Some(ProxyFile(path)),
            Err(e) => {
                tracing::warn!("cannot give yt-dlp the proxy: {e}");
                None
            }
        }
    }
}

/// Whether ffmpeg would leave a SOCKS proxy out and connect directly, which somebody who set one must not
/// find out afterwards: it knows only HTTP proxies. `told`: what yt-dlp is given; it follows the environment
/// when that is nothing.
fn ffmpeg_would_go_around(told: Option<&str>) -> bool {
    let socks = |p: &str| p.trim().to_ascii_lowercase().starts_with("socks");
    match told {
        Some(p) => socks(p),
        None => ["all_proxy", "http_proxy", "https_proxy"].iter().any(|n| [n.to_string(), n.to_uppercase()].iter().any(|n| std::env::var(n).is_ok_and(|v| socks(&v)))),
    }
}

/// A private copy of the user's cookies file, deleted when dropped. yt-dlp writes cookies back
/// into the file it is given; the user's own is never handed over.
pub(crate) struct CookieCopy(pub(crate) PathBuf);

impl Drop for CookieCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The largest cookies file read: a real one is kilobytes.
const MAX_COOKIE_FILE: u64 = 16 << 20;

impl Manager {
    /// The settings' cookies file for video sites, copied privately into `dir`; `None` when there
    /// is none, or it isn't one (yt-dlp wants the Netscape format, which says so on its first line).
    pub(crate) fn video_cookies(&self, dir: &Path) -> Option<CookieCopy> {
        static N: AtomicU64 = AtomicU64::new(0);
        let file = self.settings().video_cookie_file?;
        let text = match std::fs::metadata(&file) {
            Ok(m) if m.len() <= MAX_COOKIE_FILE => std::fs::read_to_string(&file),
            Ok(_) => Err(std::io::Error::other("larger than 16 MiB")),
            Err(e) => Err(e),
        };
        let text = match text {
            Ok(t) if t.trim_start().starts_with("# Netscape HTTP Cookie File") || t.trim_start().starts_with("# HTTP Cookie File") => t,
            Ok(_) => {
                tracing::warn!("{} is not a cookies.txt (Netscape format); videos are fetched without it", file.display());
                return None;
            }
            Err(e) => {
                tracing::warn!("cannot read the cookies file {}: {e}", file.display());
                return None;
            }
        };
        let path = dir.join(format!("cookies-jar-{}-{}.txt", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        match write_private(&path, &text) {
            Ok(()) => Some(CookieCopy(path)),
            Err(e) => {
                tracing::warn!("cannot copy the cookies file for yt-dlp: {e}");
                None
            }
        }
    }
}

/// The cookies file for yt-dlp, readable by this user only from the moment it exists.
pub(crate) fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(text.as_bytes())
}

impl Manager {
    /// The speed yt-dlp may use, in bytes per second (0: no limit): the download's own limit,
    /// and its share of the global one — split evenly between the downloads running now, since
    /// yt-dlp can't draw from reIDM's shared allowance the way reIDM's own connections do.
    fn media_rate(&self, own: u64) -> u64 {
        let global = self.0.settings.lock().unwrap().effective_limit();
        let share = if global == 0 {
            0
        } else {
            let running = self.0.live.lock().unwrap().len().max(1) as u64;
            (global / running).max(1)
        };
        match (own, share) {
            (0, s) => s,
            (o, 0) => o,
            (o, s) => o.min(s),
        }
    }

    /// Run a [`Media`] download through yt-dlp. Ok(true) when finished, Ok(false) when stopped.
    pub(crate) async fn run_media(&self, id: u64, live: Live, mut item: Item) -> Result<bool> {
        let media = item.request.media.clone().context("not a media download")?;
        let data_dir = self.data_dir().to_path_buf();
        let tools = tools_dir(&data_dir);
        // Say so while fetching a tool: the first video can wait minutes on it, with nothing
        // else to show. Each step gives way to Pause.
        if !tools.join(format!("yt-dlp{EXE}")).is_file() {
            self.set_note(id, Some("getting yt-dlp (first time only)"));
        }
        let Some(ytdlp) = unless_stopped(&live.cancel, ytdlp(&self.http(), &data_dir, self.settings().ytdlp_nightly)).await else { return Ok(false) };
        let ytdlp = ytdlp?;
        if !tools.join(format!("deno{EXE}")).is_file() && ["deno", "node", "bun"].iter().all(|n| find_on_path(n).is_none()) {
            self.set_note(id, Some("getting Deno for yt-dlp (first time only)"));
        }
        let Some(js) = unless_stopped(&live.cancel, js_runtime(&self.http(), &data_dir)).await else { return Ok(false) };
        // What applies to every video: subtitles beside it, and YouTube sponsor segments cut out
        // (which ffmpeg does).
        let (mut extras, server_date) = {
            let s = self.0.settings.lock().unwrap();
            (VideoExtras::from_settings(&s), s.keep_server_date)
        };
        // Languages chosen for this video win over the setting's.
        if let Some(l) = &media.subtitles {
            extras.subtitles = subtitle_languages(l);
        }
        // Only subtitles: in the languages asked for, else English.
        if media.subtitles_only && extras.subtitles.is_empty() {
            extras.subtitles = vec!["en.*".into(), "en".into()];
        }
        let format = match media.audio_lang.as_deref().and_then(sound_language) {
            Some(l) => in_language(&media.format, &l),
            None => media.format.clone(),
        };
        let container = media.container.as_deref().filter(|c| CONTAINERS.contains(c) && media.audio.is_none() && !media.aside());
        let youtube = url::Url::parse(&item.request.url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).is_some_and(|h| h == "youtu.be" || h == "youtube.com" || h.ends_with(".youtube.com"));
        // What is known of the video goes into the file, until that has failed for it once.
        let mut embed = extras.metadata && !media.aside();
        if media.part.is_some() || media.picture_only {
            // Both go by the times of the whole video.
            extras.subtitles.clear();
            extras.sponsorblock = false;
        }
        extras.embed_subtitles &= !extras.subtitles.is_empty() && !media.subtitles_only && !sound_only(&media);
        // ffmpeg joins, converts and remuxes; subtitles are turned into SRT with it too.
        let merging = embed || media.part.is_some() || media.chapters || media.picture_only || extras.embed_subtitles || media.format.contains('+') || media.audio.is_some() || container.is_some() || media.subtitles_only || (extras.sponsorblock && youtube);
        let mut ffmpeg = if merging {
            if cfg!(windows) && !tools.join("ffmpeg").join("ffmpeg.exe").is_file() && find_on_path("ffmpeg").is_none() {
                self.set_note(id, Some("getting ffmpeg (first time only)"));
            }
            let Some(f) = unless_stopped(&live.cancel, self::ffmpeg(&self.http(), &data_dir)).await else { return Ok(false) };
            f.unwrap_or_else(|e| {
                tracing::warn!("ffmpeg unavailable: {e:#}");
                None
            })
        } else {
            None
        };
        if (media.part.is_some() || media.chapters) && ffmpeg.is_none() {
            bail!("a video's parts and chapters are cut out by ffmpeg: install it (Linux: sudo apt install ffmpeg; macOS: brew install ffmpeg), or download the whole video");
        }
        if media.part.is_some() && ffmpeg_would_go_around(self.settings().proxy.for_videos(&item.request.url).as_deref()) {
            bail!("a part of a video is fetched by ffmpeg, which can't use a SOCKS proxy and would connect without it: download the whole video, or use an HTTP proxy");
        }
        self.set_note(id, Some("looking up the video"));

        let page = url::Url::parse(&item.request.url)?;
        if !matches!(page.scheme(), "http" | "https") {
            bail!("unsupported scheme {:?}", page.scheme());
        }
        let dir = item.path.parent().context("download has no folder")?.to_path_buf();
        std::fs::create_dir_all(&dir)?;
        // A template chosen for it; else the name the browser suggested ("Title 1080p"); else
        // the video's own title.
        let name = match (media.name.as_deref().and_then(output_template), item.request.filename.as_deref().and_then(|_| item.path.file_stem()).and_then(|s| s.to_str())) {
            (Some(t), _) => t,
            (None, Some(stem)) => format!("{}.%(ext)s", literal(stem)),
            // The height keeps two qualities of one video apart: with the same name, yt-dlp
            // would take the first file for the second and download nothing.
            (None, None) if media.picture_only => "%(title).150B [%(id)s].%(ext)s".to_string(),
            (None, None) => "%(title).150B [%(id)s] %(height&{}p|audio)s.%(ext)s".to_string(),
        };
        let name = match (&media.part, name.strip_suffix(".%(ext)s")) {
            // A name somebody typed stays as it is.
            (Some(p), Some(stem)) if item.request.filename.is_none() => format!("{stem} {}.%(ext)s", p.label()),
            _ => name,
        };
        // Pieces in a folder of their own among the unfinished downloads, the finished file in
        // `dir`. A download begun before there was a temporary folder carries on beside its file.
        let beside = !leftovers(&item.path).is_empty() && !media.aside();
        let work = self.begin_part(&mut item).await?;
        // Cookies and the proxy's password stay among the user's own files: another drive may be
        // one everybody reads.
        let private = if beside || disk::is_beside(&work) { data_dir.clone() } else { work.clone() };
        // Subtitles alone, or the picture, go into a folder of their own first: whatever appears there is them.
        // So do the chapters.
        let subs_dir = work.join("subtitles");
        let chapters_dir = work.join("chapters");
        if !beside {
            std::fs::create_dir_all(&work)?;
        }

        // The type its file is turned into at the end, which yt-dlp's first word on its name
        // doesn't have yet.
        let becomes = media.audio.as_deref().or(container);
        // In pieces over several connections first; over one if the partial file was begun
        // that way and yt-dlp can't continue it in pieces.
        // A part is ffmpeg's to fetch, from the format's plain address.
        let mut pieces = media.part.is_none();
        let mut carried_on = 0;
        // What yt-dlp said when YouTube refused the video to the signed-in viewer; from then on
        // it is asked for without the sign-in.
        let mut refused: Option<String> = None;
        // How many names were taken by other files already; see `Ended::NameTaken`.
        let mut taken = 0;
        // Whether the name has to begin otherwise; see `Ended::NameReserved`.
        let mut reserved = false;
        // Whether reIDM's own ffmpeg has been fetched again for this video.
        let mut renewed = false;
        loop {
            self.keep_recorded(id, &work, &dir).await?;
            // The video's id and format tell two videos of one title apart, and two formats of one.
            let name = match (taken, name.strip_suffix(".%(ext)s")) {
                (0, _) | (_, None) => name.clone(),
                (1, Some(stem)) => format!("{stem} [%(id)s %(format_id)s].%(ext)s"),
                (n, Some(stem)) => format!("{stem} [%(id)s %(format_id)s] ({n}).%(ext)s"),
            };
            let name = if reserved { format!("_{name}") } else { name };
            if live.cancel.load(Ordering::SeqCst) {
                return Ok(false);
            }
            let mut cmd = tool_command(&ytdlp, &data_dir);
            cmd.arg(ONLY_OURS);
            let trusting = self.0.tools_trust_computer.load(Ordering::Relaxed);
            if trusting {
                trust_the_computer(&mut cmd, &data_dir);
            }
            // As many connections as a normal download: yt-dlp fetches a format's pieces in
            // parallel. For YouTube that needs its formats treated as pieces ("dashy"); one
            // connection is throttled, and a long one is often cut off with a 403.
            let connections = self.0.settings.lock().unwrap().connections.clamp(1, 16);
            if pieces {
                cmd.args(["--concurrent-fragments", &connections.to_string()]);
                if page.host_str().is_some_and(|h| h == "youtu.be" || h == "youtube.com" || h.ends_with(".youtube.com")) {
                    cmd.args(["--extractor-args", "youtube:formats=dashy"]);
                }
            }
            // The whole download's size, video and audio together, known before either starts. Of a part, what
            // its length and the bitrate make.
            let size = match &media.part {
                None => "before_dl:REIDM-SIZE %(filesize,filesize_approx)s %(tbr)s %(duration)s".to_string(),
                Some(p) => format!("before_dl:REIDM-SIZE NA %(tbr)s {}", p.to.filter(|_| !p.exact).map_or("NA".into(), |to| ((to.0 - p.from.unwrap_or_default().0) as f64 / 1000.0).to_string())),
            };
            cmd.args(["--newline", "--no-colors", "--no-playlist", "--continue", if server_date { "--mtime" } else { "--no-mtime" }, "--progress", "--encoding", "utf-8"])
                // yt-dlp's default skips a piece it can't get and joins the rest, which makes a
                // video with a hole in it that reIDM would call finished. Stopping instead lets
                // the next run fetch that piece from fresh addresses.
                .arg("--abort-on-unavailable-fragments")
                .args(["--progress-template", "download:REIDM-PROGRESS %(progress.downloaded_bytes)s %(progress.total_bytes)s %(info.filesize,info.filesize_approx)s %(progress.total_bytes_estimate)s %(info.format_id)s"])
                .args(["--print", "before_dl:REIDM-LIVE %(is_live)s"])
                .args(["--print", "before_dl:REIDM-NAME %(filename)s"])
                .args(["--print", &size])
                .args(["--print", "after_move:REIDM-FILE %(filepath)s"]);
            if media.aside() {
                let _ = std::fs::remove_dir_all(&subs_dir);
                std::fs::create_dir_all(&subs_dir)?;
                cmd.arg("--skip-download").arg("-o").arg(subs_dir.join(&name));
                // A premiere has its picture before it has any format.
                cmd.args(if media.picture_only { &["--write-thumbnail", "--ignore-no-formats-error"][..] } else { &["--write-auto-subs"] });
                if ffmpeg.is_some() {
                    cmd.args(if media.picture_only { ["--convert-thumbnails", "jpg"] } else { ["--convert-subs", "srt"] });
                }
            } else {
                cmd.args(["-f", &format]).args(["--merge-output-format", container.unwrap_or("mp4/webm/mkv")]);
                // One format alone (no joining) is put into that container too.
                if let (Some(c), Some(_)) = (container, &ffmpeg) {
                    cmd.args(["--remux-video", c]);
                }
            }
            if let Some(p) = &media.part {
                cmd.args(["--download-sections", &p.section(), "--print", "before_dl:REIDM-LENGTH %(duration)s"]);
                if p.exact {
                    cmd.arg("--force-keyframes-at-cuts");
                }
            }
            if media.chapters {
                let _ = std::fs::remove_dir_all(&chapters_dir);
                cmd.arg("--split-chapters").arg("-P").arg(format!("chapter:{}", chapters_dir.display())).args(["-o", "chapter:%(section_number)02d %(section_title).100B.%(ext)s"]);
            }
            if beside {
                cmd.arg("-o").arg(dir.join(&name));
            } else if !media.aside() {
                cmd.arg("-P").arg(format!("home:{}", dir.display())).arg("-P").arg(format!("temp:{}", work.display())).arg("-o").arg(&name);
            }
            if let Some(f) = &ffmpeg {
                cmd.arg("--ffmpeg-location").arg(f);
            }
            let thousandths = ffmpeg.is_some() && !media.aside() && !matches!(container, Some("mkv" | "webm")) && media.audio.as_deref().is_none_or(|a| a == "m4a") && !self.0.ffmpeg_knows_no_timescale.load(Ordering::Relaxed);
            if thousandths {
                count_in_thousandths(&mut cmd);
            }
            if let Some(js) = &js {
                cmd.args(["--js-runtimes", js]);
            }
            if let Some(a) = media.audio.as_deref().filter(|a| AUDIO_FORMATS.contains(a)) {
                cmd.args(["-x", "--audio-format", a]);
            }
            // What the limit is made of, to notice when it changes.
            let limits = (self.0.settings.lock().unwrap().effective_limit(), live.limiter.rate());
            let rate = self.media_rate(limits.1);
            if rate > 0 {
                cmd.args(["--limit-rate", &rate.to_string()]);
            }
            if let Some(ua) = &item.request.user_agent {
                cmd.args(["--user-agent", ua]);
            }
            // Left out without ffmpeg: the file matters more than its cover.
            if embed && ffmpeg.is_some() {
                cmd.arg("--embed-metadata");
                if media.part.is_some() {
                    cmd.arg("--no-embed-chapters"); // the whole video's
                }
                if sound_only(&media) {
                    cmd.args(["--embed-thumbnail", "--convert-thumbnails", "jpg"]);
                }
            }
            // Nothing to cut when there is no video.
            cmd.args(extras.args(youtube && ffmpeg.is_some() && !media.aside(), (extras.embed_subtitles && ffmpeg.is_some()).then_some(container)));
            // The page a stream was found on: many sites refuse a stream's pieces without it.
            if let Some(r) = item.request.referer.as_deref().filter(|r| r.starts_with("http://") || r.starts_with("https://")) {
                cmd.args(["--referer", r]);
            }
            // In the download's own folder when there is one, so it goes with it; written
            // private from the start, never readable by other users even for a moment.
            let cookies = item.request.cookie.as_deref().filter(|c| !c.is_empty() && refused.is_none()).map(|c| {
                let p = if private == data_dir { data_dir.join(format!("cookies-{id}.txt")) } else { work.join("cookies.txt") };
                if let Err(e) = write_private(&p, &cookie_file(c, &page)) {
                    tracing::warn!("cannot write the cookies for yt-dlp: {e}");
                }
                p
            });
            // Without the browser's: the settings' cookies file, if there is one.
            let jar = if cookies.is_none() && refused.is_none() { self.video_cookies(&private) } else { None };
            if let Some(p) = cookies.as_ref().or(jar.as_ref().map(|j| &j.0)) {
                cmd.arg("--cookies").arg(p);
            }
            // What ffmpeg fetches knows no limit but the one on its way.
            let meter = if media.part.is_some() { self.meter(&live, page.as_str()).await } else { None };
            let proxy = self.ytdlp_proxy(&private, page.as_str(), meter.as_ref());
            if let Some(p) = &proxy {
                cmd.arg("--config-locations").arg(&p.0);
            }
            // `--` so an address can never be read as an option. Always the page, never the
            // addresses of its video: those expire, and every run reads the page again for new ones.
            cmd.arg("--").arg(page.as_str());
            cmd.env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1");
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000);
            #[cfg(unix)]
            cmd.process_group(0);

            // What the folder holds before yt-dlp writes to it: by the time its first word on the
            // name is read, a short clip may be there already, and that one is its own.
            let folder = dir.clone();
            let before = tokio::task::spawn_blocking(move || std::fs::read_dir(folder).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default()).await.unwrap_or_default();
            let child = cmd.spawn().with_context(|| format!("cannot run {}", ytdlp.display()));
            let ended = match child {
                Ok(child) => self.watch_ytdlp(id, &live, child, limits, !media.aside(), becomes, &before, media.part.as_ref(), &work).await,
                Err(e) => Err(e),
            };
            if let Some(p) = &cookies {
                let _ = std::fs::remove_file(p);
            }
            drop(proxy);
            let signed_in = cookies.is_some() || jar.is_some();
            let ended = ended?;
            // *Stop and keep*: what there is becomes the file. Not of one that is being deleted.
            let ended = match ended {
                Ended::Stopped if live.keep.load(Ordering::SeqCst) && live.removed.lock().unwrap().is_none() => {
                    let named = self.get(id).map_or_else(|| item.path.clone(), |it| it.path);
                    let done = self.finish_recording(id, &media, &work, &named, &live).await?;
                    self.keep_recorded(id, &work, &dir).await?;
                    Ended::Done(done)
                }
                e => e,
            };
            // An ffmpeg that is half there, or that an antivirus blocks, is none to yt-dlp.
            if let (Ended::NoFile { stderr } | Ended::Failed { stderr, .. }, Some(at)) = (&ended, &ffmpeg) {
                let exe = ffmpeg_program(at);
                if stderr.iter().any(|l| l.contains("ffmpeg is not installed") || l.contains("ffmpeg not found")) {
                    if let Err(e) = first_words(&exe, "-version").await {
                        if renewed || !at.starts_with(&tools) {
                            bail!("{} is there but doesn't run ({e:#}), and without ffmpeg the picture and the sound can't be joined: install it again, or see whether an antivirus stops it", exe.display());
                        }
                        tracing::warn!("reIDM's ffmpeg doesn't run ({e:#}); getting another");
                        renewed = true;
                        let _ = std::fs::remove_dir_all(at);
                        let _ = std::fs::remove_file(tools.join("ffmpeg.version"));
                        self.set_note(id, Some("getting ffmpeg again"));
                        let Some(f) = unless_stopped(&live.cancel, self::ffmpeg(&self.http(), &data_dir)).await else { return Ok(false) };
                        ffmpeg = f.context("reIDM's ffmpeg doesn't run, and another could not be had")?;
                        continue;
                    }
                }
            }
            match ended {
                Ended::Stopped => {
                    // Not when it is being deleted.
                    if live.removed.lock().unwrap().is_none() {
                        self.keep_recorded(id, &work, &dir).await?;
                    }
                    return Ok(false);
                }
                Ended::NoFile { .. } => bail!("yt-dlp finished but did not say where it saved the file"),
                Ended::TooShort(length) => {
                    // ffmpeg makes a file without a picture of what isn't there, and may have by now. It had no
                    // other's name.
                    Self::delete_part(&work);
                    if let Some(it) = self.get(id).filter(|it| it.path.is_file() && it.path.file_name().is_some_and(|n| !before.contains(n))) {
                        let _ = std::fs::remove_file(&it.path);
                    }
                    bail!("the video ends at {length}, before the part begins; add it again with another time");
                }
                Ended::Restart => {
                    tracing::info!("download {id}: the speed limit changed; restarting yt-dlp with the new one");
                    continue;
                }
                Ended::NameReserved => {
                    reserved = true;
                    continue;
                }
                Ended::NameTaken => {
                    taken += 1;
                    tracing::info!("download {id}: another file has that name; the video's id and format go into this one's");
                    continue;
                }
                Ended::Done(_) if media.aside() => {
                    let me = self.clone();
                    let (from, to, picture) = (subs_dir.clone(), dir.clone(), media.picture_only);
                    let placed = tokio::task::spawn_blocking(move || me.place_subtitles(id, &from, &to, picture)).await.map_err(|e| anyhow!("{e}"))?;
                    Self::delete_part(&work);
                    placed?;
                    live.progress.store(self.get(id).and_then(|it| it.size).unwrap_or(0), Ordering::Relaxed);
                    return Ok(true);
                }
                Ended::Done(path) => {
                    let chapters = if media.chapters {
                        let (from, beside) = (chapters_dir.clone(), path.clone());
                        match tokio::task::spawn_blocking(move || place_chapters(&from, &beside)).await.map_err(|e| anyhow!("{e}"))? {
                            Ok(d) => {
                                if d.is_none() {
                                    tracing::info!("download {id}: the video has no chapters");
                                }
                                d
                            }
                            Err(e) => {
                                tracing::warn!("download {id}: its chapters could not be saved: {e:#}");
                                None
                            }
                        }
                    } else {
                        None
                    };
                    Self::delete_part(&work);
                    let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    live.progress.store(len, Ordering::Relaxed);
                    if !self.placed(id, &path, &live) {
                        if let Some(d) = chapters {
                            let _ = std::fs::remove_dir_all(d);
                        }
                        return Ok(true);
                    }
                    if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                        it.size = Some(len);
                        it.downloaded = len;
                    }
                    // Marked as from the internet, as the browser would have marked it.
                    let (url, referer) = (item.request.url.clone(), item.request.referer.clone());
                    if self.settings().mark_downloads {
                        let _ = tokio::task::spawn_blocking(move || {
                            for f in chapters.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
                                disk::mark_from_internet(&f.path(), &url, referer.as_deref());
                            }
                            disk::mark_from_internet(&path, &url, referer.as_deref())
                        })
                        .await;
                    }
                    return Ok(true);
                }
                Ended::Failed { stderr, code, progressed } => {
                    // Said before it does anything; the pieces are there, and are put together again.
                    if thousandths && stderr.iter().any(|l| l.contains("Option not found") || l.contains("movie_timescale")) {
                        tracing::info!("this ffmpeg doesn't know -movie_timescale; going on without");
                        self.0.ffmpeg_knows_no_timescale.store(true, Ordering::Relaxed);
                        continue;
                    }
                    // The video is there; what to put into it, or its container, was the trouble.
                    if (embed || extras.embed_subtitles) && stderr.iter().any(|l| l.starts_with("ERROR: Postprocessing")) {
                        tracing::info!("download {id}: {}; carrying on without its cover and title, and with subtitles beside it", explain(&stderr, code));
                        embed = false;
                        extras.embed_subtitles = false;
                        continue;
                    }
                    // Partway through: most often the video's addresses expired, or a
                    // connection dropped. Run it again; it reads the page afresh and continues
                    // from its pieces.
                    if progressed && carried_on < CARRY_ON {
                        carried_on += 1;
                        tracing::info!("download {id}: yt-dlp stopped partway ({}); carrying on with fresh addresses", explain(&stderr, code));
                        self.set_note(id, Some("looking up the video again"));
                        continue;
                    }
                    // Begun by reIDM 0.5.0 over one connection, its partial file can't be
                    // continued in pieces ("fragment 1 not found, unable to continue"): carry on
                    // the way it began.
                    if pieces && stderr.iter().any(|l| l.contains("fragment") && l.contains("not found")) {
                        tracing::info!("download {id} began over one connection; continuing it that way");
                        pieces = false;
                        continue;
                    }
                    let why = explain(&stderr, code);
                    if untrusted(&why) && !trusting {
                        tracing::info!("download {id}: yt-dlp doesn't know the certificate; trying again with the computer's own");
                        self.0.tools_trust_computer.store(true, Ordering::Relaxed);
                        continue;
                    }
                    // YouTube wants proofs of a signed-in viewer that yt-dlp can't always give,
                    // and refuses it a video that it shows to anybody.
                    if youtube && signed_in && !progressed && refused_to_the_signed_in(&why) {
                        tracing::info!("download {id}: YouTube refused it with the browser's sign-in ({why}); trying without");
                        self.set_note(id, Some("trying without your sign-in"));
                        refused = Some(why);
                        continue;
                    }
                    if why.contains("ffmpeg exited with code") && media.part.is_some() {
                        bail!("ffmpeg could not get that part ({why}): the site may not allow it. Try again, or download the whole video");
                    }
                    // The first answer is the one that says what is wrong for this viewer.
                    bail!("{}", refused.unwrap_or(why));
                }
            }
        }
    }

    /// Move subtitles fetched alone, or the picture, into the download's folder, each under a name of its
    /// own, and make the first the download's file.
    fn place_subtitles(&self, id: u64, from: &Path, to: &Path, picture: bool) -> Result<()> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(from)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        found.sort();
        if found.is_empty() && picture {
            bail!("the site gives no picture for this video");
        }
        if found.is_empty() {
            bail!("the video has no subtitles in the languages asked for (Options › Advanced, or the playlist's Subtitles)");
        }
        std::fs::create_dir_all(to)?;
        let (mut first, mut total) = (None, 0);
        for f in found {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "subtitles.srt".into());
            let dest = crate::unique_path(to, &name, |_| false);
            // On another drive, a rename can't move it: copied, then the copy is the one kept.
            if std::fs::rename(&f, &dest).is_err() {
                std::fs::copy(&f, &dest).with_context(|| format!("cannot save {}", dest.display()))?;
            }
            total += std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
            first.get_or_insert(dest);
        }
        if let (Some(path), Some(it)) = (first, self.0.db.lock().unwrap().items.get_mut(&id)) {
            it.path = path;
            it.size = Some(total);
            it.downloaded = total;
        }
        Ok(())
    }

    /// [`keep_recorded`], said in the log and marked as from the internet.
    async fn keep_recorded(&self, id: u64, work: &Path, dir: &Path) -> Result<()> {
        let (w, d) = (work.to_path_buf(), dir.to_path_buf());
        let kept = tokio::task::spawn_blocking(move || keep_recorded(&w, &d)).await.map_err(|e| anyhow!("{e}"))?;
        for f in kept.context("what was recorded so far could not be put into the download folder, and it is not recorded over")? {
            tracing::info!("download {id}: what was recorded so far is kept as {}", f.display());
            if let Some(it) = self.get(id).filter(|_| self.settings().mark_downloads) {
                disk::mark_from_internet(&f, &it.request.url, it.request.referer.as_deref());
            }
        }
        Ok(())
    }

    /// Follow one run of yt-dlp to its end: its progress into the download's row, Pause, and
    /// changes to the speed limit. `cut`: the part of the video that ffmpeg fetches. It works in `work`.
    #[allow(clippy::too_many_arguments)]
    async fn watch_ytdlp(&self, id: u64, live: &Live, mut child: tokio::process::Child, limits: (u64, u64), saves_a_file: bool, becomes: Option<&str>, before: &HashSet<OsString>, cut: Option<&Part>, work: &Path) -> Result<Ended> {
        let mut out = tokio::io::BufReader::new(child.stdout.take().context("no stdout")?);
        let said = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let err_lines = {
            let mut err = tokio::io::BufReader::new(child.stderr.take().context("no stderr")?);
            let said = said.clone();
            tokio::spawn(async move {
                let mut buf: Vec<u8> = Vec::new();
                // Read to the end, whatever it says: a pipe nobody reads fills up, and yt-dlp
                // then blocks writing to it.
                while let Ok(Some(l)) = next_line(&mut err, &mut buf).await {
                    tracing::debug!("yt-dlp: {l}");
                    let mut keep = said.lock().unwrap();
                    keep.push(l);
                    if keep.len() > 40 {
                        keep.remove(0);
                    }
                }
            })
        };

        let started = Instant::now();
        // Per format: (first reported, last reported, total). The first is where this run
        // began — a resumed format starts at what it already had.
        let mut parts: HashMap<String, (u64, u64, Option<u64>)> = HashMap::new();
        let mut whole: Option<u64> = None;
        let mut final_path: Option<PathBuf> = None;
        let mut last_save = Instant::now();
        let mut last_space = Instant::now();
        let mut buf = Vec::new();
        let mut why_stopped = None;
        let (mut cutting, mut last_look) = (false, Instant::now());
        // It is live: a second run records something else.
        let mut recording = false;
        let mut gone: Option<Instant> = None;
        loop {
            // Something it started may hold its output open after it has ended, for as long as it likes.
            if gone.is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                break;
            }
            // reIDM doesn't see yt-dlp's writes, so it looks at the space now and then.
            if last_space.elapsed() >= crate::SPACE_CHECK_EVERY {
                last_space = Instant::now();
                if let Some(it) = self.get(id) {
                    if let Some(why) = self.short_of_space(&it).await {
                        live.stop_for_space(why);
                    }
                }
            }
            // Checked on every pass: yt-dlp reports progress several times a second, which
            // would keep resetting a timer that only looked when the output went quiet.
            if live.cancel.load(Ordering::SeqCst) {
                why_stopped = Some(Ended::Stopped);
                break;
            }
            let now_limits = (self.0.settings.lock().unwrap().effective_limit(), live.limiter.rate());
            // Not a part, which would begin again, and whose limit is on its way: see `meter`.
            if now_limits != limits && started.elapsed() >= RESTART_AT_MOST_EVERY && cut.is_none() && !recording {
                why_stopped = Some(Ended::Restart);
                break;
            }
            // ffmpeg says nothing of how far it is, so its file is looked at.
            if cutting && last_look.elapsed() >= Duration::from_millis(500) {
                last_look = Instant::now();
                let done = recorded_in(work).map(|f| f.iter().map(|f| f.len).sum::<u64>()).unwrap_or(0);
                live.progress.store(done, Ordering::Relaxed);
                if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                    it.downloaded = done;
                    // The estimate was too low.
                    it.size = it.size.filter(|s| *s > done);
                }
            }
            tokio::select! {
                line = next_line(&mut out, &mut buf) => match line {
                    Ok(Some(l)) => match l.strip_prefix("REIDM-NAME ") {
                        Some(n) if saves_a_file && Path::new(n.trim()).file_name().and_then(|f| f.to_str()?.split('.').next()).is_some_and(crate::is_reserved_device) => {
                            why_stopped = Some(Ended::NameReserved);
                            break;
                        }
                        // Subtitles alone are named when they are put into the folder.
                        Some(n) if saves_a_file && !self.ytdlp_may_use(id, Path::new(n.trim()), becomes, before) => {
                            why_stopped = Some(Ended::NameTaken);
                            break;
                        }
                        Some(_) => {
                            if cut.is_some() || recording {
                                cutting = true;
                                self.set_note(id, Some(if recording { "recording: it is live" } else { "getting that part of the video; after a pause it begins again" }));
                            }
                        }
                        None if l.trim() == "REIDM-LIVE True" && saves_a_file => {
                            // Written down first: this run may not live to say so.
                            std::fs::create_dir_all(work).and_then(|()| std::fs::write(work.join(LIVE), "")).context("cannot write to the folder of unfinished downloads")?;
                            recording = true;
                            if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                                it.recording = true;
                            }
                        }
                        None if l.starts_with("REIDM-LENGTH ") => {
                            let length = l[13..].trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).map(|v| crate::cut::Moment((v * 1000.0) as u64));
                            if let Some(length) = length.filter(|l| cut.is_some_and(|p| p.from.unwrap_or_default() >= *l)) {
                                why_stopped = Some(Ended::TooShort(length));
                                break;
                            }
                        }
                        None => {
                            cutting &= !l.starts_with("REIDM-PROGRESS ");
                            self.ytdlp_said(id, live, &l, &mut parts, &mut whole, &mut final_path, &mut last_save).await
                        }
                    },
                    _ => break,
                },
                _ = child.wait(), if gone.is_none() => gone = Some(Instant::now()),
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
        if let Some(why) = why_stopped {
            if live.keep.load(Ordering::SeqCst) {
                crate::recording::end_gently(&mut child).await;
            } else {
                kill_tree(&mut child).await;
            }
            return Ok(why);
        }
        // Its output has ended, but the process may linger (ffmpeg still writing, say): wait
        // for it — but not past a Pause.
        let status = loop {
            tokio::select! {
                s = child.wait() => break s?,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    if live.cancel.load(Ordering::SeqCst) {
                        if live.keep.load(Ordering::SeqCst) {
                            crate::recording::end_gently(&mut child).await;
                        } else {
                            kill_tree(&mut child).await;
                        }
                        return Ok(Ended::Stopped);
                    }
                }
            }
        };
        // A process yt-dlp started could still hold its stderr open; don't wait on it forever.
        let _ = tokio::time::timeout(Duration::from_secs(3), err_lines).await;
        let stderr = std::mem::take(&mut *said.lock().unwrap());
        if !status.success() {
            let progressed = parts.values().any(|(first, last, _)| last > first);
            return Ok(Ended::Failed { stderr, code: status.code(), progressed });
        }
        // Subtitles alone are found by looking: yt-dlp says nothing of where they went.
        if !saves_a_file {
            return Ok(Ended::Done(PathBuf::new()));
        }
        Ok(final_path.filter(|p| p.is_file()).map_or(Ended::NoFile { stderr }, Ended::Done))
    }

    /// One line of yt-dlp's output.
    #[allow(clippy::too_many_arguments)]
    async fn ytdlp_said(
        &self,
        id: u64,
        live: &Live,
        l: &str,
        parts: &mut HashMap<String, (u64, u64, Option<u64>)>,
        whole: &mut Option<u64>,
        final_path: &mut Option<PathBuf>,
        last_save: &mut Instant,
    ) {
        if let Some(p) = parse_progress(l) {
            if parts.is_empty() {
                self.set_note(id, None);
            }
            let complete = p.total.is_some_and(|t| p.done >= t);
            let e = parts.entry(p.format).or_insert((p.done, p.done, None));
            let fresh = p.done.saturating_sub(e.1);
            e.1 = p.done;
            e.2 = p.total;
            // What yt-dlp fetched counts against the global limit, so reIDM's own connections
            // leave it room: they wait as if they had fetched it themselves.
            if fresh > 0 {
                self.0.limiter.charge(fresh);
            }
            // The last piece in: what follows is ffmpeg joining the two.
            if complete && parts.len() >= 2 && parts.values().all(|(_, d, t)| t.is_some_and(|t| *d >= t)) {
                self.set_note(id, Some("joining video and audio"));
            }
            let done: u64 = parts.values().map(|v| v.1).sum();
            // The size announced up front, unless the parts turn out bigger.
            let size = match (*whole, parts.values().map(|v| v.2).sum::<Option<u64>>()) {
                (Some(w), Some(p)) => Some(w.max(p)),
                (w, p) => w.or(p),
            };
            live.progress.store(done, Ordering::Relaxed);
            if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                it.downloaded = done;
                if size.is_some() {
                    it.size = size;
                }
            }
            if last_save.elapsed() > Duration::from_secs(3) {
                self.save();
                *last_save = Instant::now();
            }
        } else if let Some(f) = l.strip_prefix("REIDM-FILE ") {
            *final_path = Some(PathBuf::from(f.trim()));
        } else if let Some(n) = l.strip_prefix("REIDM-SIZE ") {
            *whole = size_or_estimate(n);
            if let (Some(w), Some(it)) = (*whole, self.0.db.lock().unwrap().items.get_mut(&id)) {
                it.size = Some(w);
            }
        }
    }

    /// Where yt-dlp is about to put download `id`'s file, known before the first byte: recorded, so
    /// the list shows the real name at once and removing the download finds its pieces. False, with
    /// nothing recorded, when another download or another file has that name: yt-dlp would take the
    /// file there for its own ("already downloaded") and fetch nothing. `becomes` is the type the
    /// file is turned into at the end, if any; `before`, what the folder held when yt-dlp started.
    fn ytdlp_may_use(&self, id: u64, path: &Path, becomes: Option<&str>, before: &HashSet<OsString>) -> bool {
        if !path.is_absolute() {
            return true;
        }
        let names: Vec<PathBuf> = std::iter::once(path.to_path_buf()).chain(becomes.map(|b| path.with_extension(b))).collect();
        let on_disk = names.iter().any(|n| n.file_name().is_some_and(|f| before.contains(f)));
        let mut db = self.0.db.lock().unwrap();
        // Its own finished file, which this run is to find: moved there as reIDM was closed.
        let own = db.items.get(&id).is_some_and(|it| it.owns_its_file() && names.contains(&it.path));
        if on_disk && !own || db.items.iter().any(|(k, it)| *k != id && names.contains(&it.path)) {
            return false;
        }
        if let Some(it) = db.items.get_mut(&id) {
            it.path = path.to_path_buf();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_template_becomes_ytdlps_and_cant_leave_its_folder() {
        assert_eq!(output_template("{n} - {title}"), None, "{{n}} is filled in by the window");
        assert_eq!(output_template("03 - {title} [{id}]").as_deref(), Some("03 - %(title).150B [%(id).40B].%(ext)s"));
        assert_eq!(output_template("{channel} {date}").as_deref(), Some("%(channel,uploader|unknown channel).80B %(upload_date>%Y-%m-%d|undated).10B.%(ext)s"));
        assert_eq!(output_template("$HOME ${X}").as_deref(), None, "a field nobody knows");
        assert_eq!(output_template("$HOME {id}").as_deref(), Some("%(reidm|$)sHOME %(id).40B.%(ext)s"), "nor a variable");
        assert_eq!(output_template("100% {title}: part?").as_deref(), Some("100%% %(title).150B_ part_.%(ext)s"), "text can't be a field, nor a name Windows refuses");
        for bad in ["", "  ", "../{title}", "a/{title}", "a\\b", "{title", "{exec}", "{title:%s}", &"x".repeat(200)] {
            assert_eq!(output_template(bad), None, "{bad:?}");
            assert!(name_preview(bad).is_err(), "{bad:?}");
        }
        assert_eq!(output_template(".{id}").as_deref(), Some("_%(id).40B.%(ext)s"), "not hidden");
        assert_eq!(name_preview("{artist} - {track}: {quality} 100%").unwrap(), "Blender Studio - Bunny's Theme_ 1080p 100%.mp4");
        assert!(name_preview("{artiste}").unwrap_err().to_string().contains("{artist}"), "the ones there are");
        // However many: each gets less.
        let long = output_template(&"{title}{artist}".repeat(5)).unwrap();
        let most: usize = long.split(").").skip(1).filter_map(|p| p.split_once('B')?.0.parse::<usize>().ok()).sum();
        assert!((100..=200).contains(&most), "{long}");
    }

    #[test]
    fn a_stream_known_by_its_bitrate_gets_a_size() {
        assert_eq!(size_or_estimate("650000.0 NA NA"), Some(650_000));
        assert_eq!(size_or_estimate("NA 2500.5 600"), Some(187_537_500), "2500.5 kbit/s for ten minutes");
        assert_eq!(size_or_estimate("NA NA 600"), None);
        assert_eq!(size_or_estimate("650000.0"), Some(650_000), "an older line");
    }

    #[test]
    fn video_alone_asks_for_no_sound() {
        assert_eq!(video_only_selector(None, VideoCodec::Any), "bestvideo");
        assert!(!video_only_selector(Some(1080), VideoCodec::H264).contains("audio"));
    }

    #[test]
    fn formats_are_selectors_and_nothing_else() {
        assert!(valid_format("137+bestaudio[ext=m4a]/bestvideo[height<=1080]+bestaudio/best[height<=1080]"));
        assert!(valid_format("140"));
        assert!(!valid_format(""));
        assert!(!valid_format("137 --exec rm"));
        assert!(!valid_format("137;ls"));
        assert!(!valid_format(&"1".repeat(201)));
    }

    #[test]
    fn progress_lines_parse() {
        assert_eq!(
            parse_progress("REIDM-PROGRESS 1024 4096 NA NA 137"),
            Some(Progress { done: 1024, total: Some(4096), format: "137".into() })
        );
        assert_eq!(
            parse_progress("REIDM-PROGRESS 10 NA NA 5000.5 251"),
            Some(Progress { done: 10, total: Some(5000), format: "251".into() })
        );
        // In pieces: the format's declared size beats the swinging estimate.
        assert_eq!(
            parse_progress("REIDM-PROGRESS 68828573 NA 401308743 2370693360.0 400"),
            Some(Progress { done: 68828573, total: Some(401308743), format: "400".into() })
        );
        assert_eq!(parse_progress("REIDM-PROGRESS NA NA NA NA 18"), None);
        assert_eq!(parse_progress("[download] 50%"), None);
    }

    #[test]
    fn the_proxy_reaches_yt_dlp_in_a_private_file_not_on_its_command_line() {
        assert_eq!(proxy_option("socks5h://me:p%40ss@proxy.lan:1080"), "--proxy \"socks5h://me:p%40ss@proxy.lan:1080\"\n");
        assert_eq!(proxy_option(""), "--proxy \"\"\n", "yt-dlp's way of saying: no proxy");
        let dir = std::env::temp_dir().join(format!("reidm-ytproxy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Manager::open(&dir, dir.join("dl"), 2).unwrap();
        let page = "https://videos.example/1";
        assert!(m.ytdlp_proxy(&dir, page, None).is_none(), "the system's proxy: yt-dlp finds it itself");
        let proxy = crate::Proxy { mode: crate::ProxyMode::Manual, host: "proxy.lan".into(), port: 3128, username: Some("me".into()), password: Some("secret".into()), ..Default::default() };
        m.update_settings(crate::SettingsPatch { proxy: Some(proxy), ..Default::default() }).unwrap();
        let f = m.ytdlp_proxy(&dir, page, None).unwrap();
        assert_eq!(std::fs::read_to_string(&f.0).unwrap(), "--proxy \"http://me:secret@proxy.lan:3128\"\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f.0).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let path = f.0.clone();
        drop(f);
        assert!(!path.exists(), "removed once yt-dlp is done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cookies_become_a_cookie_file_for_the_site() {
        let page = url::Url::parse("https://www.youtube.com/watch?v=x").unwrap();
        let f = cookie_file("SID=abc; PREF=f6=40000000; bad", &page);
        assert!(f.starts_with("# Netscape HTTP Cookie File\n"));
        assert!(f.contains(".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tabc\n"));
        assert!(f.contains("\tPREF\tf6=40000000\n"));
        assert!(!f.contains("bad"));
    }

    #[test]
    fn leftovers_are_only_this_downloads() {
        let d = std::env::temp_dir().join(format!("reidm-media-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Talk 1080p.f137.mp4.part", "Talk 1080p.f140.m4a", "Talk 1080p.f137.mp4.ytdl", "Talk 1080p.mp4", "Talk 1080p (1).mp4", "Other.f137.mp4.part", "Talk 1080p.final.mp4", "Talk 1080p.flac"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let mut got: Vec<String> = leftovers(&d.join("Talk 1080p.mp4")).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        got.sort();
        assert_eq!(got, ["Talk 1080p.f137.mp4.part", "Talk 1080p.f137.mp4.ytdl", "Talk 1080p.f140.m4a"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_choice_makes_a_valid_selector_with_fallbacks() {
        for h in [None, Some(2160), Some(1080), Some(360)] {
            for c in VideoCodec::ALL {
                let sel = selector(h, c);
                assert!(valid_format(&sel), "{sel}");
                assert!(sel.ends_with("/best"), "always something to fall back on: {sel}");
            }
        }
        assert_eq!(selector(Some(1080), VideoCodec::H264), "bestvideo[height<=1080][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo[height<=1080][vcodec^=avc1]+bestaudio/bestvideo[height<=1080]+bestaudio/best[height<=1080]/best");
        for a in AUDIO_FORMATS {
            assert!(valid_format(&audio_selector(a)));
        }
    }

    #[test]
    fn a_sound_language_comes_before_every_other_choice_and_leaves_them_all() {
        let de = "[language~='(?i)^de(-|$)']";
        assert_eq!(in_language("bestvideo*+bestaudio/best", "de"), format!("bestvideo+bestaudio{de}/best{de}/bestvideo*+bestaudio/best"));
        // A quality picked by its number: a dub has the same one, with another number after it.
        assert_eq!(in_language("137+bestaudio[ext=m4a]/137+251", "de"), format!("137+bestaudio[ext=m4a]{de}/137+ba*[format_id~='^251(-|$)']{de}/137+bestaudio[ext=m4a]/137+251"));
        assert_eq!(in_language("bestvideo[height<=720]/bestvideo", "de"), "bestvideo[height<=720]/bestvideo", "a picture without sound has no language");
        assert_eq!(sound_language(" pt-BR ").as_deref(), Some("pt-BR"));
        for bad in ["", "de']/x", "-de", "de-", "a b", "en.*"] {
            assert_eq!(sound_language(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn checksums_in_both_formats() {
        let h = "c6527f24f4b16031d3ae4fa9f658d5f11534c8d84ce7dc8502420280919c3490";
        let lines = format!("{h}  deno-x86_64-unknown-linux-gnu.zip\n{}  other.zip\n", "0".repeat(64));
        assert_eq!(expected_hash(&lines, "deno-x86_64-unknown-linux-gnu.zip").as_deref(), Some(h));
        assert_eq!(expected_hash(&lines, "missing.zip"), None);
        let ps = "\nAlgorithm : SHA256\nHash      : A0C3101B4158D1DFB7D6A78A7BF0F3DE80C96BB423C152BEEC8BEB22786F2238\nPath      : C:\\a\\deno.zip\n";
        assert_eq!(expected_hash(ps, "deno-x86_64-pc-windows-msvc.zip").as_deref(), Some("a0c3101b4158d1dfb7d6a78a7bf0f3de80c96bb423c152beec8beb22786f2238"));
    }

    /// A zip with one stored and one deflated entry, put together by hand.
    fn tiny_zip() -> Vec<u8> {
        use std::io::Write;
        let mut deflated = Vec::new();
        let mut enc = flate2::write::DeflateEncoder::new(&mut deflated, flate2::Compression::default());
        enc.write_all(b"deflated bytes, deflated bytes, deflated bytes").unwrap();
        enc.finish().unwrap();
        let entries: [(&str, u16, Vec<u8>, usize); 2] = [("pkg/bin/a.exe", 0, b"stored".to_vec(), 6), ("pkg/b.txt", 8, deflated.clone(), 46)];
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (name, method, data, size) in &entries {
            let off = out.len() as u32;
            out.extend([0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0]);
            out.extend(method.to_le_bytes());
            out.extend([0u8; 8]); // time, date, crc
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((*size as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(data);
            central.extend([0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0]);
            central.extend(method.to_le_bytes());
            central.extend([0u8; 8]);
            central.extend((data.len() as u32).to_le_bytes());
            central.extend((*size as u32).to_le_bytes());
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0u8; 12]); // extra, comment, disk, attributes
            central.extend(off.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        out.extend(&central);
        out.extend([0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 2, 0, 2, 0]);
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(cd_off.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn unzip_takes_only_what_is_asked_for() {
        let d = std::env::temp_dir().join(format!("reidm-unzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zip = d.join("t.zip");
        std::fs::write(&zip, tiny_zip()).unwrap();
        let n = unzip(&zip, |name| name.strip_prefix("pkg/bin/").map(|f| d.join(f))).unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read(d.join("a.exe")).unwrap(), b"stored");
        let n = unzip(&zip, |name| (name == "pkg/b.txt").then(|| d.join("b.txt"))).unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read(d.join("b.txt")).unwrap(), b"deflated bytes, deflated bytes, deflated bytes");
        std::fs::write(d.join("bad.zip"), b"not a zip at all, not at all").unwrap();
        assert!(unzip(&d.join("bad.zip"), |_| None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_entry_that_is_not_the_size_it_claims_is_refused_and_leaves_nothing() {
        // A deflated entry that says it unpacks to 10 bytes but gives 46: damaged, or a bomb.
        let d = std::env::temp_dir().join(format!("reidm-unzip-lie-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut z = tiny_zip();
        // The second entry's uncompressed size, in its central directory record.
        let cd = z.windows(4).rposition(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        z[cd + 24..cd + 28].copy_from_slice(&10u32.to_le_bytes());
        std::fs::write(d.join("t.zip"), z).unwrap();
        assert!(unzip(&d.join("t.zip"), |name| (name == "pkg/b.txt").then(|| d.join("b.txt"))).is_err());
        assert!(!d.join("b.txt").exists() && !d.join("b.download").exists(), "nothing half-written is left");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A stand-in for GitHub: counts the connections it gets and closes each at once, as an
    /// unreachable or captive-portal network does.
    fn refusing_server() -> (String, Arc<AtomicU64>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/releases", l.local_addr().unwrap());
        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                h.fetch_add(1, Ordering::SeqCst);
                drop(s);
            }
        });
        (base, hits)
    }

    fn tools_with_ytdlp(tag: &str, stamp: bool) -> PathBuf {
        let d = std::env::temp_dir().join(format!("reidm-tools-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(tools_dir(&d)).unwrap();
        std::fs::write(tools_dir(&d).join(format!("yt-dlp{EXE}")), b"#!/bin/sh\n").unwrap();
        if stamp {
            std::fs::write(tools_dir(&d).join("yt-dlp.version"), "test").unwrap();
        }
        d
    }

    #[tokio::test]
    async fn a_failed_update_check_is_not_repeated_at_every_video() {
        let (repo, hits) = refusing_server();
        let d = tools_with_ytdlp("backoff", false);
        let http = reqwest::Client::new();
        // No stamp: due for a check, which fails — the copy there is used all the same.
        let p = ytdlp_from(&http, &d, &repo, false).await.unwrap();
        assert!(p.is_file());
        let asked = hits.load(Ordering::SeqCst);
        assert!(asked >= 1, "the check went to the server");
        // The next video doesn't ask again (for an hour), and doesn't wait.
        let t = Instant::now();
        ytdlp_from(&http, &d, &repo, false).await.unwrap();
        // Two seconds, not 500 ms: a loaded CI machine can take that long just to schedule the
        // check. What matters is that it does not wait for the hour's back-off, and that the
        // server hears nothing more.
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        assert_eq!(hits.load(Ordering::SeqCst), asked, "no second check");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_missing_tool_that_cannot_be_fetched_fails_fast_the_second_time_and_says_why() {
        // A system yt-dlp would be used instead; this test is about reIDM's own copy.
        if find_on_path("yt-dlp").is_some() {
            return;
        }
        let (repo, hits) = refusing_server();
        let d = std::env::temp_dir().join(format!("reidm-tools-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let http = reqwest::Client::new();
        assert!(ytdlp_from(&http, &d, &repo, false).await.is_err());
        let asked = hits.load(Ordering::SeqCst);
        let t = Instant::now();
        let e = ytdlp_from(&http, &d, &repo, false).await.unwrap_err();
        // See the test above: scheduling on a busy CI machine, not the remembered failure,
        // sets the pace here.
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        assert_eq!(hits.load(Ordering::SeqCst), asked, "no second attempt so soon");
        assert!(format!("{e:#}").contains("tries again"), "{e:#}");
    }

    #[tokio::test]
    async fn an_installed_tool_never_waits_for_another_fetch() {
        // Another download holds every tool lock, as it does while fetching over a slow link.
        let _y = YTDLP_LOCK.lock().await;
        let _d = DENO_LOCK.lock().await;
        let _f = FFMPEG_LOCK.lock().await;
        let d = tools_with_ytdlp("fast", true);
        std::fs::write(tools_dir(&d).join(format!("deno{EXE}")), b"").unwrap();
        std::fs::write(tools_dir(&d).join("deno.version"), "test").unwrap();
        let http = reqwest::Client::new();
        let quick = Duration::from_secs(1);
        assert!(tokio::time::timeout(quick, ytdlp_from(&http, &d, "http://127.0.0.1:9/never", false)).await.is_ok(), "yt-dlp waited on the lock");
        assert!(tokio::time::timeout(quick, js_runtime(&http, &d)).await.unwrap().is_some(), "Deno waited on the lock");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_stalled_tool_fetch_gives_way_to_pause() {
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            c.store(true, Ordering::SeqCst);
        });
        let t = Instant::now();
        let r = unless_stopped(&cancel, std::future::pending::<()>()).await;
        assert!(r.is_none());
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_tool_is_streamed_to_disk_and_checked_as_it_arrives() {
        use std::io::{Read, Write};
        let body: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let want: String = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (b, sums, bad) = (body.clone(), format!("{want}  tool.bin\n"), format!("{}  tool.bin\n", "0".repeat(64)));
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut req = [0u8; 2048];
                let n = s.read(&mut req).unwrap_or(0);
                let path = String::from_utf8_lossy(&req[..n]).split_whitespace().nth(1).unwrap_or("").to_string();
                let data: &[u8] = if path.ends_with("BADSUMS") {
                    bad.as_bytes()
                } else if path.ends_with("SUMS") {
                    sums.as_bytes()
                } else {
                    &b
                };
                // Chunked, so nothing says the size up front.
                let _ = write!(s, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
                for c in data.chunks(65536) {
                    let _ = write!(s, "{:x}\r\n", c.len());
                    let _ = s.write_all(c);
                    let _ = s.write_all(b"\r\n");
                }
                let _ = s.write_all(b"0\r\n\r\n");
            }
        });
        let d = std::env::temp_dir().join(format!("reidm-stream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let http = reqwest::Client::new();
        fetch_verified(&http, &format!("{base}/tool.bin"), &format!("{base}/SUMS"), "tool.bin", &d.join("t")).await.unwrap();
        assert_eq!(std::fs::read(d.join("t")).unwrap(), body);
        // A file that doesn't match its checksum leaves nothing behind.
        let e = fetch_verified(&http, &format!("{base}/tool.bin"), &format!("{base}/BADSUMS"), "tool.bin", &d.join("u")).await;
        assert!(format!("{:#}", e.unwrap_err()).contains("checksum"));
        assert!(!d.join("u").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn only_a_browsers_ffmpeg_is_not_preloaded_into_the_tools() {
        assert_eq!(without_browser_ffmpeg("/var/opt/vivaldi/media-codecs-1/libffmpeg.so"), "");
        assert_eq!(without_browser_ffmpeg("/opt/v/libffmpeg.so.7:/usr/lib/torsocks/libtorsocks.so"), "/usr/lib/torsocks/libtorsocks.so");
    }

    #[test]
    fn failures_are_explained() {
        let e = explain(&["WARNING: x".into(), "ERROR: [youtube] abc: Video unavailable".into()], Some(1));
        assert_eq!(e, "[youtube] abc: Video unavailable");
        let e = explain(&["ERROR: You have requested merging of multiple formats but ffmpeg is not installed. Aborting due to errors".into()], Some(1));
        assert!(e.contains("install ffmpeg"));
        assert_eq!(explain(&[], Some(2)), "yt-dlp stopped (exit code 2)");
        assert!(explain(&["ERROR: Unsupported URL: https://example.com/a".into()], Some(1)).contains("pick a stream"));
    }

    #[test]
    fn cookie_file_rejects_control_characters() {
        let page = url::Url::parse("https://www.youtube.com/watch?v=x").unwrap();
        let f = cookie_file("SID=abc; BAD=val\r\n.evil.com\tTRUE; NUL=a\0b; OK=1", &page);
        assert!(f.contains("\tSID\tabc\n"));
        assert!(f.contains("\tOK\t1\n"));
        assert!(!f.contains("evil.com"));
        assert!(!f.contains("NUL"));
    }

    #[tokio::test]
    async fn video_info_rejects_non_http_schemes() {
        let d = std::env::temp_dir().join(format!("reidm-vinfo-scheme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let m = Manager::open(&d, d.join("dl"), 2).unwrap();
        assert!(m.video_info("file:///etc/passwd").await.is_err());
        assert!(m.video_info("not a url").await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
