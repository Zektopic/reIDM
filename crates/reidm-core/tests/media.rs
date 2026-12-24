//! Video downloads through yt-dlp, against a stand-in for yt-dlp: a shell script that prints
//! what reIDM asks the real one to print (its progress and file lines), so these run offline.
//! Unix only, since the stand-in is a shell script.
#![cfg(unix)]

use reidm_core::{Manager, Media, Outcome, Request, SettingsPatch, Status};
use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[allow(dead_code)]
struct AutoCleanDir {
    path: PathBuf,
}

#[allow(dead_code)]
impl AutoCleanDir {
    fn create(path: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn new(path: PathBuf) -> Self {
        Self::create(path)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Deref for AutoCleanDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for AutoCleanDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for AutoCleanDir {
    fn drop(&mut self) {
        if matches!(std::env::var("REIDM_KEEP_TEST_DIR").as_deref(), Ok("1" | "true")) {
            return;
        }
        let _ = std::fs::remove_dir_all(&self.path);
        if self.path.exists() {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(50));
                let _ = std::fs::remove_dir_all(&self.path);
                if !self.path.exists() {
                    break;
                }
            }
        }
    }
}

const FAKE_YTDLP: &str = r#"#!/bin/sh
# Stand-in for yt-dlp. Records its arguments; `mode` beside it says how to behave.
here=$(dirname "$0")
pwd > "$here/ran-in.txt"
printf '%s\n' "$@" > "$here/args.txt"
# Every run's arguments, one run per line.
echo "$*" >> "$here/runs.txt"
# Without this first, the real one reads settings that aren't reIDM's.
case "$1" in --version|--ignore-config) ;; *) echo "ERROR: started without --ignore-config" >&2; exit 1 ;; esac
out=""; home=""; temp=""; prev=""; cookies=""; chapters=""
for a in "$@"; do
  [ "$prev" = "-o" ] && case "$a" in chapter:*) ;; *) out="$a" ;; esac
  [ "$prev" = "--cookies" ] && cookies="$a"
  [ "$prev" = "--config-locations" ] && cat "$a" > "$here/config.txt"
  [ "$prev" = "-P" ] && case "$a" in home:*) home="${a#home:}" ;; temp:*) temp="${a#temp:}" ;; chapter:*) chapters="${a#chapter:}" ;; esac
  prev="$a"
done
[ -n "$home" ] && out="$home/$out"
printf '%s' "$temp" > "$here/temp.txt"
[ -n "$cookies" ] && { printf '%s' "$cookies" > "$here/cookies-at.txt"; ls -l "$cookies" | cut -c1-10 > "$here/cookies-mode.txt"; }
file=$(printf '%s' "$out" | sed 's/%(ext)s/mp4/; s/%(title)\.150B/Clip/; s/%(id)\.40B/abc/; s/%(id)s/abc/; s/%(format_id)s/18/; s/%(height&{}p|audio)s/360p/')
case "$(cat "$here/mode" 2>/dev/null)" in
  oldpart) case " $* " in *" --concurrent-fragments "*) echo "ERROR: fragment 1 not found, unable to continue" >&2; exit 1 ;; esac ;;
  fail) echo "WARNING: [youtube] something minor" >&2; echo "ERROR: [youtube] abc: Video unavailable" >&2; exit 1 ;;
  slow) echo "REIDM-NAME $file"; echo "REIDM-SIZE 650000.0"
        i=0; while [ $i -lt 600 ]; do echo "REIDM-PROGRESS $((i * 1000)) 600000 NA NA 18"; i=$((i + 1)); sleep 0.05; done ;;
  # The video's addresses expire partway through the first run: the server answers 403.
  expire) if [ ! -e "$here/expired" ]; then
            touch "$here/expired"; echo "REIDM-NAME $file"
            echo "REIDM-PROGRESS 0 1000 NA NA 137"; echo "REIDM-PROGRESS 400 1000 NA NA 137"
            echo "ERROR: unable to download video data: HTTP Error 403: Forbidden" >&2; exit 1
          fi ;;
  # A file already there is taken for the finished download, as the real one does.
  exists) if [ -e "$file" ]; then echo "REIDM-NAME $file"; echo "REIDM-FILE $file"; exit 0; fi ;;
  # YouTube refuses the signed-in viewer what it gives to anybody; `said` holds its words.
  signedout) [ -n "$cookies" ] && { echo "ERROR: [youtube] abc: $(cat "$here/said")" >&2; exit 1; } ;;
  # Something between looks into HTTPS with a certificate only the computer knows.
  inspected) if [ "$SSL_CERT_FILE" != "$here/roots.pem" ] || ! grep -q "BEGIN CERTIFICATE" "$SSL_CERT_FILE"; then
               echo "ERROR: [generic] Unable to download webpage: [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed" >&2; exit 1
             fi ;;
  forbidden) echo "ERROR: unable to download video data: HTTP Error 403: Forbidden" >&2; exit 1 ;;
  # A part, which ffmpeg writes without a word of how far it is. The video is 40 seconds long.
  part) echo "REIDM-LENGTH 40.0"; echo "REIDM-NAME $file"; echo "REIDM-SIZE NA 800 10"
        case " $* " in *"*50.000-"*) sleep 5; printf 'empty' > "$file"; echo "REIDM-FILE $file"; exit 0 ;; esac
        head -c 30000 /dev/zero > "$temp/cut.mp4.part"
        i=0; while [ ! -e "$here/go" ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i + 1)); done ;;
  picture) [ -e "$here/bare" ] && exit 0
           case " $* " in *" --write-thumbnail "*) ;; *) exit 1 ;; esac
           printf 'a picture' > "$(printf '%s' "$file" | sed 's/mp4$/jpg/')"; exit 0 ;;
  # Subtitles alone: two languages beside where the video would have gone, and no file line.
  subs) case " $* " in *" --skip-download "*) ;; *) echo "ERROR: wanted subtitles only" >&2; exit 1 ;; esac
        sub=$(printf '%s' "$out" | sed 's/%(ext)s/en.srt/; s/%(title)\.150B/Clip/; s/%(id)s/abc/; s/%(height&{}p|audio)s/360p/')
        printf '1\n00:00:00,000 --> 00:00:01,000\nHello\n' > "$sub"; printf 'Hallo' > "${sub%.en.srt}.de.srt"; exit 0 ;;
  # A cover that can't be put into the file: the file is there, and yt-dlp ends with an error.
  badcover) case " $* " in *" --embed-metadata "*) echo "REIDM-NAME $file"; echo "REIDM-PROGRESS 10 10 NA NA 140"
              echo "ERROR: Postprocessing: Supported filetypes for thumbnail embedding are: mp3, mkv/mka" >&2; exit 1 ;; esac ;;
  oldffmpeg) case " $* " in *"-movie_timescale "*) echo "REIDM-NAME $file"; echo "REIDM-PROGRESS 10 10 NA NA 18"
              echo "ERROR: Postprocessing: Error splitting the argument list: Option not found" >&2; exit 1 ;; esac ;;
  badsubs) case " $* " in *" --embed-subs "*) echo "REIDM-NAME $file"; echo "REIDM-PROGRESS 10 10 NA NA 18"
              echo "ERROR: Postprocessing: Conversion failed!" >&2; exit 1 ;; esac ;;
  # What is live: ffmpeg writes it, from the beginning at each start, and says nothing.
  live) echo "REIDM-LIVE True"; echo "REIDM-NAME $file"
        # Asked to end, it writes what it still has.
        trap 'printf "the last of it" >> "$temp/$(basename "$file").part"; exit 130' INT
        n=$(($(wc -l < "$here/runs.txt"))); { printf 'minutes of run %s ' "$n"; head -c 5000 /dev/zero; } > "$temp/$(basename "$file").part"
        i=0; while [ ! -e "$here/go" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done ;;
  # It has ended, and something it started still holds its output.
  held) echo "REIDM-NAME $file"; printf 'video' > "$file"; echo "REIDM-FILE $file"; sleep 30 & exit 0 ;;
  # An ffmpeg that doesn't run is none: the two parts stay apart, and that is only a warning.
  apart) case " $* " in *" --ffmpeg-location "*) ;; *) echo "ERROR: You have requested merging of multiple formats but ffmpeg is not installed. Aborting due to --abort-on-error" >&2; exit 1 ;; esac
         ff=$(printf '%s\n' "$@" | grep -A1 -x -e --ffmpeg-location | tail -1); [ -d "$ff" ] && ff="$ff/ffmpeg"
         if ! "$ff" -version > /dev/null 2>&1; then
           echo "WARNING: You have requested merging of multiple formats but ffmpeg is not installed. The formats won't be merged" >&2; exit 0
         fi ;;
  # A server that a network drops: whoever waits long enough for it is answered.
  dropped) case " $* " in *" --socket-timeout 5 "*) echo "ERROR: [youtube] abc: Unable to download webpage: The read operation timed out" >&2; exit 1 ;; esac
           echo '{"title": "A clip", "formats": []}'; exit 0 ;;
  sizes) cat "$here/answer.json"; exit 0 ;;
  list) echo "WARNING: [youtube:tab] Unable to download API page: HTTP Error 429" >&2
        echo '{"title": "A list", "playlist_count": 250, "entries": [{"id": "a", "title": "One"}, {"id": "b", "title": "[Private video]"}, {"id": "c", "title": "Three"}]}'; exit 0 ;;
  hidden) echo "WARNING: [youtube:tab] YouTube said: INFO - 1 unavailable video is hidden" >&2
          echo '{"title": "A list", "playlist_count": 3, "entries": [{"id": "a", "title": "One"}, {"id": "c", "title": "Three"}]}'; exit 0 ;;
  # A title in another encoding, on both outputs.
  latin1) printf 'REIDM-NAME %s\n' "$file"; printf 'caf\351 \377\376\n'; printf 'caf\351 on stderr\n' >&2 ;;
esac
# Asked to skip the download (subtitles alone) and with none to give: nothing at all, as yt-dlp.
case " $* " in *" --skip-download "*) exit 0 ;; esac
[ -n "$chapters" ] && [ ! -e "$here/bare" ] && { mkdir -p "$chapters"; printf 'one' > "$chapters/01 Intro.mp4"; printf 'two' > "$chapters/02 End.mp4"; }
echo "REIDM-NAME $file"
echo "REIDM-PROGRESS 500 1000 NA NA 137"
echo "REIDM-PROGRESS 1000 1000 NA NA 137"
echo "REIDM-PROGRESS 200 200 NA NA 140"
printf 'video' > "$file"
echo "REIDM-FILE $file"
"#;

fn tmp(tag: &str) -> AutoCleanDir {
    let p = std::env::temp_dir().join(format!("reidm-media-{tag}-{}", std::process::id()));
    AutoCleanDir::create(p)
}

fn exe(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A manager whose tools folder holds the stand-ins, marked as just checked so nothing is
/// fetched from the network.
fn setup(tag: &str, mode: &str) -> (Manager, PathBuf, PathBuf, AutoCleanDir) {
    let dir = tmp(tag);
    let state = dir.join("state");
    let tools = state.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    exe(&tools.join("yt-dlp"), FAKE_YTDLP);
    std::fs::write(tools.join("yt-dlp.version"), "test").unwrap();
    exe(&tools.join("deno"), "#!/bin/sh\n");
    std::fs::write(tools.join("deno.version"), "test").unwrap();
    std::fs::write(tools.join("mode"), mode).unwrap();
    let dl = dir.join("dl");
    let m = Manager::open(&state, dl.clone(), 4).unwrap();
    (m, dl, tools, dir)
}

fn video(dl: &Path, format: &str) -> Request {
    Request {
        url: "https://www.youtube.com/watch?v=abc".into(),
        dir: Some(dl.to_path_buf()),
        media: Some(Media { format: format.into(), ..Default::default() }),
        ..Default::default()
    }
}

async fn wait_for(m: &Manager, id: u64, what: impl Fn(&Status) -> bool) -> reidm_core::Item {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let it = m.get(id).unwrap();
        if what(&it.status) {
            return it;
        }
        assert!(Instant::now() < end, "still {:?}", it.status);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_is_fetched_by_ytdlp_and_named_after_its_title() {
    let (m, dl, tools, _dir) = setup("ok", "");
    let id = m.add(video(&dl, "137+bestaudio/best[height<=1080]")).unwrap();
    let it = wait_for(&m, id, |s| *s == Status::Done).await;
    assert_eq!(it.path, dl.join("Clip [abc] 360p.mp4"), "the name yt-dlp reported");
    assert_eq!(std::fs::read(&it.path).unwrap(), b"video");
    assert_eq!((it.size, it.downloaded), (Some(5), 5), "the finished file's size, not the progress estimate");

    let args: Vec<String> = std::fs::read_to_string(tools.join("args.txt")).unwrap().lines().map(String::from).collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].clone());
    assert_eq!(after("-f").as_deref(), Some("137+bestaudio/best[height<=1080]"));
    assert_eq!(after("--js-runtimes"), Some(format!("deno:{}", tools.join("deno").display())));
    assert_eq!(args[args.len() - 2..], ["--".to_string(), "https://www.youtube.com/watch?v=abc".to_string()], "the page last, after `--`");
    assert!(args.iter().any(|a| a == "--no-playlist"));
    let temp = std::fs::read_to_string(tools.join("temp.txt")).unwrap();
    assert!(temp.ends_with(&format!("parts/video-{id}")), "yt-dlp's pieces go to the temporary folder, not {temp:?}");
    assert!(!Path::new(&temp).exists(), "and that folder goes once the file is done");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_videos_of_one_name_are_two_files() {
    let (m, dl, tools, _dir) = setup("intro", "exists");
    let named = |page: &str, audio: Option<&str>| Request {
        url: format!("https://videos.example/{page}"),
        dir: Some(dl.clone()),
        media: Some(Media { format: "18".into(), name: Some("{title}".into()), audio: audio.map(str::to_string), ..Default::default() }),
        ..Default::default()
    };
    let a = m.add(named("one", None)).unwrap();
    let a = wait_for(&m, a, |s| *s == Status::Done).await;
    let b = m.add(named("two", None)).unwrap();
    let b = wait_for(&m, b, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(b.status, Status::Done);
    assert_eq!(a.path, dl.join("Clip.mp4"));
    assert_ne!(a.path, b.path, "the second shows the first one's file");
    assert!(b.path.is_file() && b.path.file_name().unwrap().to_string_lossy().starts_with("Clip ["), "{}", b.path.display());
    // So removing the second takes only its own.
    m.remove(b.id, true);
    assert!(a.path.is_file() && !b.path.exists());
    // A file that isn't in the list keeps its name too, and one that is fetched again takes its own.
    m.redownload(a.id).unwrap();
    let again = wait_for(&m, a.id, |s| *s == Status::Done).await;
    assert_eq!(again.path, a.path);
    // What it is turned into at the end counts: the sound of another video must not end up there.
    std::fs::write(dl.join("Clip.mp3"), b"someone's song").unwrap();
    std::fs::remove_file(tools.join("runs.txt")).unwrap();
    let c = m.add(named("three", Some("mp3"))).unwrap();
    let c = wait_for(&m, c, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_ne!(c.path.file_stem(), a.path.file_stem(), "{}", c.path.display());
    assert_eq!(std::fs::read_to_string(tools.join("runs.txt")).unwrap().lines().count(), 2, "asked again once, with another name");
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_are_named_as_options_says_unless_somebody_named_them() {
    let (m, dl, _tools, _dir) = setup("names", "");
    for bad in ["../{title}", "{titel}"] {
        assert!(m.update_settings(SettingsPatch { video_name: Some(bad.into()), ..Default::default() }).is_err(), "{bad}");
    }
    m.update_settings(SettingsPatch { video_name: Some(" {id}: {title}".into()), ..Default::default() }).unwrap();
    let finished = |r: Request| async {
        let id = m.add(r).unwrap();
        wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await.path.file_name().unwrap().to_string_lossy().into_owned()
    };
    assert_eq!(finished(video(&dl, "18")).await, "abc_ Clip.mp4");
    assert_eq!(finished(Request { filename: Some("mine.mp4".into()), ..video(&dl, "22") }).await, "mine.mp4");
    let mut own = video(&dl, "37");
    own.media.as_mut().unwrap().name = Some("{title}".into());
    assert_eq!(finished(own).await, "Clip.mp4");
    // One that waits keeps the name it was added with; no file on Windows can be called CON.
    let later = reidm_core::AddOptions { later: true, ..Default::default() };
    m.update_settings(SettingsPatch { video_name: Some("CON".into()), ..Default::default() }).unwrap();
    let id = m.add_with(video(&dl, "38"), later).unwrap().id;
    m.update_settings(SettingsPatch { video_name: Some(String::new()), ..Default::default() }).unwrap();
    m.resume(id).unwrap();
    assert_eq!(wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await.path, dl.join("_CON.mp4"));
    assert_eq!(finished(video(&dl, "43")).await, "Clip [abc] 360p.mp4");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_took_a_videos_name_while_it_was_paused_is_left_alone() {
    let (m, dl, tools, _dir) = setup("tookname", "slow");
    let id = m.add(video(&dl, "18")).unwrap();
    wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.downloaded > 0)).await;
    m.pause(id);
    let it = wait_for(&m, id, |s| *s == Status::Paused).await;
    std::fs::write(&it.path, b"the user's own").unwrap();
    std::fs::write(tools.join("mode"), "exists").unwrap();
    // Carried on, and begun again from nothing.
    for again in [false, true] {
        if again {
            std::fs::write(&it.path, b"the user's own").unwrap();
            std::fs::write(tools.join("mode"), "slow").unwrap();
            m.redownload(id).unwrap();
            wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.status == Status::Running && i.downloaded > 0)).await;
            m.pause(id);
            let now = wait_for(&m, id, |s| *s == Status::Paused).await;
            std::fs::write(&now.path, b"the user's own").unwrap();
            std::fs::write(tools.join("mode"), "exists").unwrap();
            m.restart(id).await.unwrap();
        } else {
            m.resume(id).unwrap();
        }
        let done = wait_for(&m, id, |s| *s == Status::Done).await;
        assert_ne!(done.path, it.path, "the user's file is not the video");
        assert_eq!(std::fs::read(&done.path).unwrap(), b"video");
        assert_eq!(std::fs::read(&it.path).unwrap(), b"the user's own");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_says_what_ytdlp_said() {
    let (m, dl, _, _dir) = setup("fail", "fail");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Failed(_))).await;
    assert_eq!(it.status, Status::Failed("[youtube] abc: Video unavailable".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_video_stops_ytdlp_at_once() {
    let (m, dl, _, _dir) = setup("stop", "slow");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.downloaded > 0)).await;
    assert_eq!(it.path, dl.join("Clip [abc] 360p.mp4"), "named as soon as yt-dlp said where it was going");
    assert_eq!(it.size, Some(650_000), "the size yt-dlp announced before starting");
    let asked = Instant::now();
    m.pause(id);
    wait_for(&m, id, |s| *s == Status::Paused).await;
    assert!(asked.elapsed() < Duration::from_secs(2), "took {:?}", asked.elapsed());
    let frozen = m.get(id).unwrap().downloaded;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(m.get(id).unwrap().downloaded, frozen, "nothing is still writing progress");
}

/// For another drive (Linux's `/dev/shm`), yt-dlp works on that drive too, so that the finished
/// video isn't copied; the browser's cookies stay among reIDM's own files.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_video_for_another_drive_is_put_together_there() {
    let (m, home, tools, _dir) = setup("drive", "slow");
    let there = AutoCleanDir::create(Path::new("/dev/shm").join(format!("reidm-media-drive-{}", std::process::id())));
    let dev = |p: &Path| std::os::unix::fs::MetadataExt::dev(&p.metadata().unwrap());
    if dev(&tools) == dev(&there) {
        return;
    }
    let dl = there.join("dl");
    m.update_settings(reidm_core::SettingsPatch { min_free_space_mib: Some(0), ..Default::default() }).unwrap();
    let id = m.add(Request { cookie: Some("SID=secret".into()), ..video(&dl, "18") }).unwrap();
    wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.downloaded > 0)).await;
    let work = dl.join(".reidm-parts").join(format!("video-{id}"));
    assert!(work.is_dir());
    let args = std::fs::read_to_string(tools.join("args.txt")).unwrap();
    assert!(args.lines().any(|a| a == format!("temp:{}", work.display())), "{args}");
    assert!(args.contains(&format!("cookies-{id}.txt")) && !work.join("cookies.txt").exists(), "{args}");
    m.remove(id, true);
    let end = Instant::now() + Duration::from_secs(5);
    while dl.join(".reidm-parts").exists() || tools.parent().unwrap().join(format!("cookies-{id}.txt")).exists() {
        assert!(Instant::now() < end, "something of it was left");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!home.exists() && !m.temp_dir().join(format!("video-{id}")).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_running_video_stops_ytdlp_and_removes_its_pieces() {
    // A playlist item deleted while it downloads: the run must stop yt-dlp (the whole process
    // group), leave no pieces behind, and answer at once — the delete that used to hang.
    let (m, dl, tools, _dir) = setup("remove", "slow");
    let state = tools.parent().unwrap().to_path_buf();
    let id = m.add(video(&dl, "18")).unwrap();
    wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.downloaded > 0)).await;
    let work = state.join("parts").join(format!("video-{id}"));
    assert!(work.exists(), "the work folder is there while it downloads");
    let asked = Instant::now();
    m.remove(id, true);
    let end = Instant::now() + Duration::from_secs(5);
    while work.exists() {
        assert!(Instant::now() < end, "the work folder outlived the delete by 5 s");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(asked.elapsed() < Duration::from_secs(5), "took {:?}", asked.elapsed());
    assert!(m.get(id).is_none(), "off the list");
    assert!(std::fs::read_dir(&dl).unwrap().next().is_none(), "nothing left in the download folder");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_page_in_two_formats_is_two_downloads() {
    let (m, dl, _, _dir) = setup("dupes", "slow");
    let a = m.add_detailed(video(&dl, "18")).unwrap();
    let b = m.add_detailed(video(&dl, "140")).unwrap();
    let again = m.add_detailed(video(&dl, "18")).unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!((again.id, again.outcome), (a.id, Outcome::Existing));
    assert!(m.add(video(&dl, "18 --exec rm")).is_err(), "only a format selector is accepted");
    m.remove(a.id, true);
    m.remove(b.id, true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_begun_over_one_connection_carries_on_that_way() {
    // reIDM 0.5.0 fetched videos over one connection; yt-dlp can't continue such a partial file
    // in pieces, and says "fragment 1 not found". The download must carry on, not fail.
    let (m, dl, tools, _dir) = setup("oldpart", "oldpart");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let args = std::fs::read_to_string(tools.join("args.txt")).unwrap();
    assert!(!args.lines().any(|a| a == "--concurrent-fragments"), "the second attempt is over one connection");
}

/// A part from and to these times, of a video in format 18.
fn part(dl: &Path, from: &str, to: &str, exact: bool) -> Request {
    let mut r = video(dl, "18");
    r.media.as_mut().unwrap().part = reidm_core::cut::Part::typed(from, to, exact).unwrap();
    r
}

/// Its own ffmpeg, whatever this computer has.
fn with_ffmpeg(tools: &Path) {
    std::fs::create_dir_all(tools.join("ffmpeg")).unwrap();
    exe(&tools.join("ffmpeg/ffmpeg"), "#!/bin/sh\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_of_a_video_is_a_download_of_its_own() {
    let (m, dl, tools, _dir) = setup("part", "part");
    with_ffmpeg(&tools);
    let direct = reidm_core::Proxy { mode: reidm_core::ProxyMode::None, ..Default::default() };
    m.update_settings(SettingsPatch { video_subtitles: Some("en".into()), video_sponsorblock: Some(true), proxy: Some(direct), ..Default::default() }).unwrap();
    let id = m.add(part(&dl, "5", "0:15", false)).unwrap();
    // How far ffmpeg is, by its file.
    let it = wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.downloaded == 30_000)).await;
    assert_eq!((it.size, it.note.as_deref()), (Some(1_000_000), Some("getting that part of the video; after a pause it begins again")), "800 kbit/s for ten seconds");
    std::fs::write(tools.join("go"), "").unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!((&it.status, it.path.as_path()), (&Status::Done, dl.join("Clip [abc] 360p 0.05-0.15.mp4").as_path()));
    // ffmpeg has no limit of its own: it goes through reIDM, with a password that is on no command line.
    let config = std::fs::read_to_string(tools.join("config.txt")).unwrap();
    assert!(config.starts_with("--proxy \"http://reidm:") && config.contains("@127.0.0.1:"), "{config}");
    let run = &runs(&tools)[0];
    assert!(!run.contains("http://reidm:"), "{run}");
    assert_eq!(arg_of(run, "--download-sections").as_deref(), Some("*5.000-15.000"));
    for not in ["--force-keyframes-at-cuts", "--concurrent-fragments", "youtube:formats=dashy", "--sub-langs", "--sponsorblock-remove"] {
        assert!(!run.contains(not), "{not}: {run}");
    }
    assert!(run.contains("--embed-metadata --no-embed-chapters"), "{run}");
    // The whole video, another part, and the same part once more.
    let later = reidm_core::AddOptions { later: true, ..Default::default() };
    assert_eq!(m.add_with(video(&dl, "18"), later).unwrap().outcome, Outcome::New);
    assert_eq!(m.add_with(part(&dl, "5", "", false), later).unwrap().outcome, Outcome::New);
    assert_eq!(m.add_with(part(&dl, "0:05", "15", false), later).unwrap().outcome, Outcome::AlreadyComplete);
    let exact = m.add(part(&dl, "5", "15", true)).unwrap();
    let it = wait_for(&m, exact, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_ne!(it.path, dl.join("Clip [abc] 360p 0.05-0.15.mp4"));
    assert!(runs(&tools).last().unwrap().contains("--force-keyframes-at-cuts"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_that_cannot_be_had_leaves_nothing_and_says_why() {
    let (m, dl, tools, _dir) = setup("nopart", "part");
    with_ffmpeg(&tools);
    let failed = |s: &Status| matches!(s, Status::Done | Status::Failed(_));
    let id = m.add(part(&dl, "50", "60", false)).unwrap();
    let it = wait_for(&m, id, failed).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("ends at 0:40")), "{:?}", it.status);
    assert_eq!(std::fs::read_dir(&dl).unwrap().count(), 0);
    // ffmpeg knows no SOCKS proxies, and would connect without.
    let socks = reidm_core::Proxy { mode: reidm_core::ProxyMode::Manual, kind: reidm_core::ProxyKind::Socks5, host: "127.0.0.1".into(), port: 9, ..Default::default() };
    m.update_settings(SettingsPatch { proxy: Some(socks), ..Default::default() }).unwrap();
    std::fs::remove_file(tools.join("runs.txt")).unwrap();
    let id = m.add(part(&dl, "5", "15", false)).unwrap();
    let it = wait_for(&m, id, failed).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("SOCKS")), "{:?}", it.status);
    assert!(runs(&tools).is_empty(), "nothing was asked of the site");
    let mut both = part(&dl, "5", "15", false);
    both.media.as_mut().unwrap().subtitles_only = true;
    assert!(m.add(both).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_videos_chapters_come_as_files_beside_it() {
    let (m, dl, tools, _dir) = setup("chapters", "");
    with_ffmpeg(&tools);
    let mut with = video(&dl, "18");
    with.media.as_mut().unwrap().chapters = true;
    let id = m.add(with.clone()).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!((&it.status, it.path.as_path()), (&Status::Done, dl.join("Clip [abc] 360p.mp4").as_path()), "the whole video too");
    let folder = dl.join("Clip [abc] 360p - chapters");
    assert_eq!((std::fs::read(folder.join("01 Intro.mp4")).unwrap(), std::fs::read(folder.join("02 End.mp4")).unwrap()), (b"one".to_vec(), b"two".to_vec()));
    let chapters = folder.metadata().unwrap().modified().unwrap();
    // Once more: another folder, and none for a video without chapters.
    for (bare, folders) in [(false, 2), (true, 2)] {
        if bare {
            std::fs::write(tools.join("bare"), "").unwrap();
        }
        m.redownload(id).unwrap();
        let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
        assert_eq!(it.status, Status::Done);
        assert_eq!(std::fs::read_dir(&dl).unwrap().flatten().filter(|e| e.path().is_dir()).count(), folders);
    }
    assert_eq!(folder.metadata().unwrap().modified().unwrap(), chapters, "what was there is left alone");
    with.media.as_mut().unwrap().part = reidm_core::cut::Part::typed("5", "", false).unwrap();
    assert!(m.add(with).is_err(), "one or the other");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_videos_picture_alone_is_a_picture() {
    let (m, dl, tools, _dir) = setup("picture", "picture");
    m.update_settings(SettingsPatch { default_dir: Some(dl.clone()), video_subtitles: Some("en".into()), ..Default::default() }).unwrap();
    let picture = Request { dir: None, media: Some(reidm_core::pages::media_for("picture", &m.settings()).unwrap()), ..video(&dl, "18") };
    let id = m.add(picture.clone()).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!((&it.status, it.path.as_path()), (&Status::Done, dl.join("Images/Clip [abc].jpg").as_path()));
    assert_eq!((std::fs::read(&it.path).unwrap().as_slice(), it.downloaded), (&b"a picture"[..], 9));
    let run = &runs(&tools)[0];
    assert!(run.contains("--skip-download") && !run.contains("--write-subs") && !run.contains("--write-auto-subs") && !run.contains(" -f "), "{run}");
    std::fs::write(tools.join("bare"), "").unwrap();
    m.redownload(id).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Failed(_))).await;
    assert!(matches!(&it.status, Status::Failed(e) if e.contains("no picture")), "{:?}", it.status);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_mp4_counts_as_apples_players_do_where_ffmpeg_can() {
    let (m, dl, tools, _dir) = setup("timescale", "oldffmpeg");
    with_ffmpeg(&tools);
    let get = |format: &str, container: Option<&str>| {
        let mut r = video(&dl, format);
        let media = r.media.as_mut().unwrap();
        (media.container, media.name) = (container.map(str::to_string), Some(format!("video {format}")));
        let id = m.add(r).unwrap();
        let m = m.clone();
        async move { assert_eq!(wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await.status, Status::Done) }
    };
    get("18", Some("mkv")).await;
    assert!(!runs(&tools)[0].contains("movie_timescale"), "nothing to do with MKV");
    // Refused: without it, the title and chapters still in, and the next one not tried with it.
    get("22", None).await;
    get("37", Some("mp4")).await;
    let runs = runs(&tools);
    assert_eq!(runs.len(), 4);
    assert!(runs[1].contains("--postprocessor-args Merger+ffmpeg_o:-movie_timescale 1000"), "{}", runs[1]);
    assert!(runs[2..].iter().all(|r| !r.contains("movie_timescale") && r.contains("--embed-metadata")));
}

fn runs(tools: &Path) -> Vec<String> {
    std::fs::read_to_string(tools.join("runs.txt")).unwrap_or_default().lines().map(String::from).collect()
}

/// The value after `flag` in one run's arguments.
fn arg_of(run: &str, flag: &str) -> Option<String> {
    let mut it = run.split(' ');
    it.position(|a| a == flag)?;
    it.next().map(String::from)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_whose_addresses_expire_partway_carries_on_from_the_page() {
    // YouTube's addresses for a video's data expire after hours; a long download outlives them
    // and the server starts answering 403. The download must carry on with fresh ones — which
    // means reading the page again, never reusing what the last run was given.
    let (m, dl, tools, _dir) = setup("expire", "expire");
    let id = m.add(video(&dl, "137+bestaudio")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let runs = runs(&tools);
    assert_eq!(runs.len(), 2, "one more run after the 403: {runs:?}");
    for r in &runs {
        assert!(r.ends_with("-- https://www.youtube.com/watch?v=abc"), "each run starts from the page: {r}");
        assert!(r.contains("--continue"), "and continues the pieces it has: {r}");
    }
    assert!(runs[0].contains("--abort-on-unavailable-fragments"), "a missing piece stops yt-dlp rather than leaving a hole");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_refused_from_the_start_fails_at_once() {
    // Carrying on is for a download that was getting somewhere; one that never started fails
    // with yt-dlp's reason, without running it again and again.
    let (m, dl, tools, _dir) = setup("forbidden", "forbidden");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Failed(_))).await;
    assert_eq!(it.status, Status::Failed("unable to download video data: HTTP Error 403: Forbidden".into()));
    assert_eq!(runs(&tools).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn output_in_another_encoding_does_not_stop_the_reading() {
    // A title in Latin-1 used to end the reading of yt-dlp's output; yt-dlp then blocked on a
    // full pipe and the download hung.
    let (m, dl, _, _dir) = setup("latin1", "latin1");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_and_sponsorblock_reach_ytdlp_and_nothing_typed_becomes_an_option() {
    let (m, dl, tools, _dir) = setup("extras", "");
    m.update_settings(SettingsPatch { video_subtitles: Some("en, pt-BR; --exec x".into()), video_auto_subtitles: Some(true), video_sponsorblock: Some(true), ..Default::default() }).unwrap();
    assert_eq!(m.settings().video_subtitles, "en, pt-BR, x", "kept as checked");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let args: Vec<String> = std::fs::read_to_string(tools.join("args.txt")).unwrap().lines().map(String::from).collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].clone());
    assert_eq!(after("--sub-langs").as_deref(), Some("en,pt-BR,x"));
    assert!(args.iter().any(|a| a == "--write-subs") && args.iter().any(|a| a == "--write-auto-subs"));
    assert!(!args.iter().any(|a| a == "--exec"), "what was typed never becomes an option");
    // SponsorBlock cuts need ffmpeg: asked for exactly when there is one.
    let ffmpeg = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ffmpeg").is_file()));
    assert_eq!(after("--sponsorblock-remove").is_some(), ffmpeg, "{args:?}");

    // Off again: none of it.
    m.update_settings(SettingsPatch { video_subtitles: Some(String::new()), video_sponsorblock: Some(false), ..Default::default() }).unwrap();
    let id = m.add(video(&dl, "22")).unwrap();
    wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    let args = std::fs::read_to_string(tools.join("args.txt")).unwrap();
    assert!(!args.contains("--write-subs") && !args.contains("--sponsorblock"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cookies_file_is_private_and_goes_with_the_download() {
    let (m, dl, tools, _dir) = setup("cookies", "");
    let mut req = video(&dl, "18");
    req.cookie = Some("SID=secret".into());
    let id = m.add(req).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(std::fs::read_to_string(tools.join("cookies-mode.txt")).unwrap().trim(), "-rw-------", "readable by this user only, from the start");
    let at = std::fs::read_to_string(tools.join("cookies-at.txt")).unwrap();
    assert!(at.contains(&format!("video-{id}")), "kept in the download's own folder: {at}");
    assert!(!Path::new(&at).exists(), "and gone when it is done");
}

#[tokio::test(flavor = "multi_thread")]
async fn ytdlp_gets_its_share_of_the_global_limit_and_a_new_limit_reaches_it() {
    let (m, dl, tools, _dir) = setup("limit", "slow");
    m.update_settings(reidm_core::SettingsPatch { speed_limit: Some(1_000_000), limit_enabled: Some(true), ..Default::default() }).unwrap();
    let a = m.add(video(&dl, "18")).unwrap();
    wait_for(&m, a, |_| m.get(a).is_some_and(|i| i.downloaded > 0)).await;
    assert_eq!(arg_of(&runs(&tools)[0], "--limit-rate").as_deref(), Some("1000000"), "alone: all of it");
    // Of another name: with the same one, yt-dlp would be run again to give it its own.
    let b = m.add(Request { filename: Some("Sound.mp4".into()), ..video(&dl, "140") }).unwrap();
    wait_for(&m, b, |_| runs(&tools).len() >= 2).await;
    assert_eq!(arg_of(&runs(&tools)[1], "--limit-rate").as_deref(), Some("500000"), "two running: half each");

    // A new global limit restarts yt-dlp with it (it continues its pieces), within seconds.
    m.update_settings(reidm_core::SettingsPatch { speed_limit: Some(200_000), ..Default::default() }).unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    while runs(&tools).len() < 4 {
        assert!(Instant::now() < end, "not restarted: {:?}", runs(&tools));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for r in &runs(&tools)[2..] {
        assert_eq!(arg_of(r, "--limit-rate").as_deref(), Some("100000"), "{r}");
    }
    m.remove(a, true);
    m.remove(b, true);
}

/// What was recorded of something live is never recorded over: not by a new limit, nor by Pause and
/// Resume, nor when reIDM starts again.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_recorded_of_something_live_is_kept() {
    let (m, dl, tools, dir) = setup("live", "live");
    let id = m.add(video(&dl, "best")).unwrap();
    wait_for(&m, id, |_| m.get(id).is_some_and(|i| i.downloaded > 5000)).await;
    let kept = |n: u32| std::fs::read(dl.join(format!("Clip [abc] 360p (part {n}).mp4"))).ok().map(|b| String::from_utf8_lossy(&b[..16]).into_owned());
    m.update_settings(SettingsPatch { speed_limit: Some(200_000), limit_enabled: Some(true), ..Default::default() }).unwrap();
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!((runs(&tools).len(), kept(1)), (1, None), "a new limit doesn't start it anew");
    m.pause(id);
    wait_for(&m, id, |s| *s == Status::Paused).await;
    assert_eq!(kept(1).as_deref(), Some("minutes of run 1"));
    m.resume(id).unwrap();
    wait_for(&m, id, |_| runs(&tools).len() == 2 && m.get(id).is_some_and(|i| i.downloaded > 5000)).await;
    // The program is killed.
    let part = std::fs::read_to_string(tools.join("temp.txt")).unwrap();
    let copy = dir.join("copy");
    std::process::Command::new("cp").arg("-r").arg(dir.join("state")).arg(&copy).status().unwrap();
    let left = dir.join("left");
    std::process::Command::new("cp").arg("-r").arg(&part).arg(&left).status().unwrap();
    m.pause(id);
    wait_for(&m, id, |s| *s == Status::Paused).await;
    assert_eq!(kept(2).as_deref(), Some("minutes of run 2"));
    std::fs::remove_file(dl.join("Clip [abc] 360p (part 2).mp4")).unwrap();
    std::fs::remove_dir_all(&part).ok();
    std::fs::create_dir_all(Path::new(&part).parent().unwrap()).unwrap();
    std::fs::rename(&left, &part).unwrap();
    std::fs::write(tools.join("go"), "").unwrap();
    m.resume(id).unwrap();
    let it = wait_for(&m, id, |s| *s == Status::Done).await;
    assert_eq!(kept(2).as_deref(), Some("minutes of run 2"), "found when it was started again");
    assert_eq!((kept(1).as_deref(), std::fs::read(&it.path).unwrap()), (Some("minutes of run 1"), b"video".to_vec()));
}

/// *Stop and keep*: yt-dlp is asked to end, what ffmpeg writes on its way out is waited for, and the
/// recording is the finished download.
#[tokio::test(flavor = "multi_thread")]
async fn a_recording_is_ended_and_kept_in_one_go() {
    let (m, dl, tools, _dir) = setup("keep", "live");
    std::fs::create_dir_all(tools.join("ffmpeg")).unwrap();
    // It notes that it was run, and copies `-i FILE` to its last argument.
    exe(&tools.join("ffmpeg/ffmpeg"), "#!/bin/sh\n[ \"$1\" = -version ] && { echo ffmpeg version 8; exit 0; }\nfor a in \"$@\"; do [ \"$p\" = -i ] && from=\"$a\"; p=\"$a\"; done\n[ -e \"$(dirname \"$0\")/broken\" ] && { echo half > \"$p\"; exit 1; }\nprintf remuxed- | cat - \"$from\" > \"$p\"\n");
    assert!(m.stop_and_keep(1).is_err(), "nothing there");
    let id = m.add(video(&dl, "best")).unwrap();
    let recording = |id: u64| m.get(id).is_some_and(|i| i.is_recording() && i.downloaded > 5000);
    wait_for(&m, id, |_| recording(id)).await;
    m.stop_and_keep(id).unwrap();
    m.stop_and_keep(id).unwrap(); // a second press changes nothing
    let it = wait_for(&m, id, |s| !matches!(s, Status::Running)).await;
    assert_eq!((&it.status, &it.path), (&Status::Done, &dl.join("Clip [abc] 360p.mp4")));
    let got = std::fs::read(&it.path).unwrap();
    assert!(got.starts_with(b"remuxed-minutes of run 1"), "{:?}", String::from_utf8_lossy(&got[..30]));
    assert!(got.ends_with(b"the last of it"), "what is written after the request to end is in it");
    assert_eq!((it.size, it.is_recording(), it.finished_at.is_some()), (Some(got.len() as u64), false, true));
    let left: Vec<_> = std::fs::read_dir(&dl).unwrap().flatten().map(|e| e.file_name()).filter(|n| n != ".reidm-parts").collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(m.stop_and_keep(id).is_err(), "it is done");

    // An ffmpeg that can't do it: the recording as it was written, whole.
    std::fs::write(tools.join("ffmpeg/broken"), "").unwrap();
    let mut other = video(&dl, "best");
    other.url = "https://www.youtube.com/watch?v=abd".into();
    let id = m.add(other).unwrap();
    wait_for(&m, id, |_| recording(id)).await;
    m.stop_and_keep(id).unwrap();
    let it = wait_for(&m, id, |s| !matches!(s, Status::Running)).await;
    assert_eq!(it.status, Status::Done);
    let got = std::fs::read(&it.path).unwrap();
    assert!(got.starts_with(b"minutes of run") && got.ends_with(b"the last of it"), "{}", it.path.display());

    // One that isn't live has nothing to be ended.
    std::fs::write(tools.join("mode"), "slow").unwrap();
    let mut other = video(&dl, "18");
    other.url = "https://www.youtube.com/watch?v=abe".into();
    let id = m.add(other).unwrap();
    wait_for(&m, id, |s| *s == Status::Running).await;
    assert!(m.stop_and_keep(id).unwrap_err().to_string().contains("isn't recording"));
    m.pause(id);
    wait_for(&m, id, |s| *s == Status::Paused).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_ends_with_ytdlp_whoever_still_holds_its_output() {
    let (m, dl, _, _dir) = setup("held", "held");
    let at = Instant::now();
    let id = m.add(video(&dl, "18")).unwrap();
    wait_for(&m, id, |s| *s == Status::Done).await;
    assert!(at.elapsed() < Duration::from_secs(12), "{:?}", at.elapsed());
}

/// reIDM's own ffmpeg, damaged: it is put away and another one used. One that isn't reIDM's is named.
#[tokio::test(flavor = "multi_thread")]
async fn an_ffmpeg_that_does_not_run_is_replaced_or_named() {
    let (m, dl, tools, _dir) = setup("ffmpeg-broken", "apart");
    let own = tools.join("ffmpeg");
    std::fs::create_dir_all(&own).unwrap();
    exe(&own.join("ffmpeg"), "#!/bin/sh\nexit 1\n");
    let id = m.add(video(&dl, "137+bestaudio")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert!(!own.exists(), "the damaged one is gone");
    // Another is fetched on Windows only: here it is the computer's, if there is one.
    let Status::Failed(why) = it.status else { return };
    assert!(why.contains("ffmpeg doesn't run") || why.contains("install ffmpeg"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_up_has_little_patience_first_and_then_what_it_takes() {
    let (m, _, tools, _dir) = setup("dropped", "dropped");
    assert_eq!(m.video_info("https://www.youtube.com/watch?v=abc").await.unwrap().title, "A clip");
    assert_eq!(runs(&tools).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_size_is_that_of_what_is_downloaded_with_its_sound() {
    use reidm_core::media::VideoCodec::*;
    let (m, _, tools, _dir) = setup("sizes", "sizes");
    let f = |id: &str, h: u32, v: &str, a: &str, size: u64| serde_json::json!({ "format_id": id, "height": h, "vcodec": v, "acodec": a, "filesize": size, "ext": if v == "none" && a.starts_with("mp4a") { "m4a" } else { "webm" } });
    let formats = [f("140", 0, "none", "mp4a.40.2", 10), f("251", 0, "none", "opus", 20), f("18", 360, "avc1.42001E", "mp4a.40.2", 300), f("136", 720, "avc1.4d401f", "none", 9000), f("22", 720, "avc1.64001F", "mp4a.40.2", 5000), f("398", 720, "av01.0.05M.08", "none", 4000)];
    std::fs::write(tools.join("answer.json"), serde_json::json!({ "title": "x", "formats": formats }).to_string()).unwrap();
    let h = m.video_info("https://www.youtube.com/watch?v=abc").await.unwrap().heights;
    assert_eq!((h[0].height, h[0].size, h[0].sizes.clone()), (720, Some(4020), vec![(H264, 9010), (Av1, 4010)]));
    assert_eq!((h[1].height, h[1].size), (360, Some(300)));
}

/// yt-dlp ends well when the site refuses the rest of a list.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_was_cut_short_says_so() {
    let (m, _, tools, _dir) = setup("cut-short", "list");
    let l = m.playlist("https://www.youtube.com/playlist?list=PL1").await.unwrap();
    assert_eq!(l.entries.len(), 2);
    assert_eq!(l.cut_short.as_deref(), Some("Only 3 of the list's 250 videos came: [youtube:tab] Unable to download API page: HTTP Error 429"));
    std::fs::write(tools.join("mode"), "hidden").unwrap();
    assert_eq!(m.playlist("https://www.youtube.com/playlist?list=PL1").await.unwrap().cut_short, None, "nobody could have that one");
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_alone_are_saved_without_the_video() {
    let (m, dl, tools, _dir) = setup("subs", "subs");
    let mut req = video(&dl, "best");
    req.media = Some(Media { format: "best".into(), subtitles_only: true, subtitles: Some("en, de".into()), ..Default::default() });
    let id = m.add(req).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    assert_eq!(it.path, dl.join("Clip [abc] 360p.de.srt"), "the first of them is the download's file");
    assert_eq!(std::fs::read_to_string(dl.join("Clip [abc] 360p.en.srt")).unwrap(), "1\n00:00:00,000 --> 00:00:01,000\nHello\n");
    assert_eq!(it.size, Some(38 + 5), "both files together");
    let args: Vec<String> = std::fs::read_to_string(tools.join("args.txt")).unwrap().lines().map(String::from).collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].clone());
    assert_eq!(after("--sub-langs").as_deref(), Some("en,de"), "this video's languages, not the setting's");
    assert!(args.iter().any(|a| a == "--write-auto-subs") && after("-f").is_none(), "no video format is asked for: {args:?}");
    assert!(!args.iter().any(|a| a == "--sponsorblock-remove"));

    // A video with none in those languages says so.
    std::fs::write(tools.join("mode"), "").unwrap();
    let mut req = video(&dl, "best");
    req.url = "https://www.youtube.com/watch?v=none".into();
    req.media = Some(Media { format: "best".into(), subtitles_only: true, ..Default::default() });
    let id = m.add(req).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    match it.status {
        Status::Failed(e) => assert!(e.contains("no subtitles in the languages asked for"), "{e}"),
        s => panic!("{s:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_is_saved_as_mkv_without_sound_and_named_by_its_template() {
    let (m, dl, tools, _dir) = setup("mkv", "");
    let mut req = video(&dl, &reidm_core::media::video_only_selector(Some(720), reidm_core::media::VideoCodec::Vp9));
    req.media.as_mut().unwrap().container = Some("mkv".into());
    req.media.as_mut().unwrap().name = Some("07 - {title} ({date})".into());
    let id = m.add(req).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let args: Vec<String> = std::fs::read_to_string(tools.join("args.txt")).unwrap().lines().map(String::from).collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].clone());
    assert_eq!(after("-f").as_deref(), Some("bestvideo[height<=720][vcodec^=vp]/bestvideo[height<=720]/bestvideo"), "the picture alone");
    assert_eq!(after("--merge-output-format").as_deref(), Some("mkv"));
    assert_eq!(after("-o").as_deref(), Some("07 - %(title).150B (%(upload_date>%Y-%m-%d|undated).10B).%(ext)s"));
    let ffmpeg = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ffmpeg").is_file()));
    assert_eq!(after("--remux-video").as_deref(), ffmpeg.then_some("mkv"), "remuxed when there is ffmpeg to do it");
}

/// yt-dlp puts the environment's variables into a name before anything else, folder and all: a page's title
/// must not reach that.
#[tokio::test(flavor = "multi_thread")]
async fn a_videos_title_is_no_variable_of_the_environment() {
    let (m, dl, tools, _dir) = setup("dollar", "");
    let mut req = video(&dl, "18");
    req.filename = Some("$HOME ${PATH} 5% 1080p.mp4".into());
    let id = m.add(req).unwrap();
    wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(arg_of(&runs(&tools)[0].replace(' ', "_").replace("_-o_", " -o "), "-o").map(|o| o.contains("%(reidm|$)sHOME_%(reidm|$)s{PATH}_5%%_1080p.%(ext)s")), Some(true), "{}", runs(&tools)[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cookies_file_reaches_ytdlp_as_a_private_copy() {
    let (m, dl, tools, dir) = setup("jar", "");
    let jar = dir.join("cookies.txt");
    let text = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t2000000000\tSID\tsecret\n";
    std::fs::write(&jar, text).unwrap();
    m.update_settings(SettingsPatch { video_cookie_file: Some(jar.clone()), ..Default::default() }).unwrap();
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done, "{:?}", it.status);
    let used = std::fs::read_to_string(tools.join("cookies-at.txt")).unwrap();
    assert_ne!(Path::new(&used), jar.as_path(), "yt-dlp writes into the file it is given: never the user's own");
    assert_eq!(std::fs::read_to_string(tools.join("cookies-mode.txt")).unwrap().trim(), "-rw-------");
    assert!(!Path::new(&used).exists(), "the copy goes when yt-dlp is done");
    assert_eq!(std::fs::read_to_string(&jar).unwrap(), text, "the user's file is untouched");

    // Something that isn't a cookies.txt isn't handed over.
    std::fs::write(&jar, "{\"not\": \"cookies\"}").unwrap();
    let _ = std::fs::remove_file(tools.join("cookies-at.txt"));
    let mut req = video(&dl, "18");
    req.url = "https://www.youtube.com/watch?v=two".into();
    let id = m.add(req).unwrap();
    wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert!(!tools.join("cookies-at.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_and_music_carry_their_title_and_cover() {
    let (m, dl, tools, _dir) = setup("cover", "");
    // An ffmpeg of its own, whether or not this computer has one.
    std::fs::create_dir_all(tools.join("ffmpeg")).unwrap();
    exe(&tools.join("ffmpeg/ffmpeg"), "#!/bin/sh\n");
    let get = |page: &str, format: &str, audio: Option<&str>| Request {
        url: format!("https://videos.example/{page}"),
        dir: Some(dl.join(page)), // the stand-in gives them all one name
        media: Some(Media { format: format.into(), audio: audio.map(Into::into), ..Default::default() }),
        ..Default::default()
    };
    for (page, format, audio, cover) in [("a", "18", None, false), ("b", "bestaudio/best", Some("mp3"), true), ("c", "bestaudio[ext=m4a]/bestaudio", None, true), ("d", "137+bestaudio", None, false)] {
        let id = m.add(get(page, format, audio)).unwrap();
        wait_for(&m, id, |s| *s == Status::Done).await;
        let run = runs(&tools).pop().unwrap();
        assert!(run.contains("--embed-metadata"), "{page}: {run}");
        assert_eq!(run.contains("--embed-thumbnail --convert-thumbnails jpg"), cover, "{page}: {run}");
    }
    // One whose file can't take it is still downloaded.
    std::fs::write(tools.join("mode"), "badcover").unwrap();
    std::fs::remove_file(tools.join("runs.txt")).unwrap();
    let id = m.add(get("e", "bestaudio", None)).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    let r = runs(&tools);
    assert_eq!((r.len(), r[1].contains("--embed-")), (2, false), "once more, without");
    // Not when it is off.
    m.update_settings(SettingsPatch { video_metadata: Some(false), ..Default::default() }).unwrap();
    let id = m.add(get("f", "bestaudio", None)).unwrap();
    wait_for(&m, id, |s| *s == Status::Done).await;
    assert!(!runs(&tools).pop().unwrap().contains("--embed-"));
}

/// YouTube wants proofs of a signed-in viewer that yt-dlp can't give, and refused videos that it
/// gives to anybody; resuming sent the same cookies again.
#[tokio::test]
async fn a_youtube_video_refused_to_the_signed_in_viewer_is_tried_without_the_sign_in() {
    for said in ["The page needs to be reloaded.", "Requested format is not available. Use --list-formats", "unable to download video data: HTTP Error 403: Forbidden"] {
        let (m, dl, tools, _dir) = setup("signedout", "signedout");
        std::fs::write(tools.join("said"), said).unwrap();
        let id = m.add(Request { cookie: Some("SID=secret".into()), ..video(&dl, "18") }).unwrap();
        let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
        assert_eq!(it.status, Status::Done, "{said}");
        let runs = runs(&tools);
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(runs[0].contains("--cookies") && !runs[1].contains("--cookies"), "{runs:?}");
    }
    // Out of reach without the sign-in: said at once, and not asked for twice.
    let (m, dl, tools, _dir) = setup("members", "signedout");
    std::fs::write(tools.join("said"), "Join this channel to get access to members-only content like this video").unwrap();
    let id = m.add(Request { cookie: Some("SID=secret".into()), ..video(&dl, "18") }).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert!(matches!(&it.status, Status::Failed(w) if w.contains("members-only")), "{:?}", it.status);
    assert_eq!(runs(&tools).len(), 1);
}

/// Behind an antivirus that looks into HTTPS, yt-dlp's own list of certificates isn't enough.
#[tokio::test]
async fn ytdlp_trusts_the_computers_certificates_when_its_own_are_not_enough() {
    let (m, dl, tools, _dir) = setup("inspected", "inspected");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    let first = runs(&tools);
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first[1].contains("no-certifi") && !first[1].contains("no-check"), "{first:?}");
    assert_eq!(std::path::PathBuf::from(std::fs::read_to_string(tools.join("ran-in.txt")).unwrap().trim()), tools.canonicalize().unwrap(), "not wherever reIDM was started");
}

/// The site may not have the video any more: the finished file used to be deleted before the new
/// one was there, and both were gone.
#[tokio::test]
async fn fetching_a_video_again_keeps_the_old_file_until_the_new_one_is_there() {
    let (m, dl, tools, _dir) = setup("again", "");
    let id = m.add(video(&dl, "18")).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done)).await;
    std::fs::write(&it.path, "the old one").unwrap();
    std::fs::write(tools.join("mode"), "fail").unwrap();
    m.restart(id).await.unwrap();
    let failed = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert!(matches!(failed.status, Status::Failed(_)));
    assert_eq!(std::fs::read_to_string(&it.path).unwrap(), "the old one", "still there, under its name");
    assert_eq!(failed.path, it.path);
    // Stopped half way: the same.
    std::fs::write(tools.join("mode"), "slow").unwrap();
    m.resume(id).unwrap();
    wait_for(&m, id, |s| matches!(s, Status::Running)).await;
    let end = Instant::now() + Duration::from_secs(10);
    while m.get(id).unwrap().downloaded == 0 {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    m.pause(id);
    wait_for(&m, id, |s| matches!(s, Status::Paused)).await;
    assert_eq!(std::fs::read_to_string(&it.path).unwrap(), "the old one");
    // And with the new one there the old one goes.
    std::fs::write(tools.join("mode"), "exists").unwrap();
    m.resume(id).unwrap();
    let new = wait_for(&m, id, |s| matches!(s, Status::Done)).await;
    assert_eq!(new.path, it.path, "the same name again");
    assert_eq!(std::fs::read_to_string(&it.path).unwrap(), "video");
    let left: Vec<_> = std::fs::read_dir(&dl).unwrap().flatten().map(|e| e.file_name()).filter(|n| n != ".reidm-parts").collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_go_into_a_video_and_stay_beside_sound() {
    let (m, dl, tools, _dir) = setup("embedsubs", "");
    std::fs::create_dir_all(tools.join("ffmpeg")).unwrap();
    exe(&tools.join("ffmpeg/ffmpeg"), "#!/bin/sh\n");
    m.update_settings(SettingsPatch { video_subtitles: Some("en, de".into()), video_embed_subtitles: Some(true), video_metadata: Some(false), ..Default::default() }).unwrap();
    let get = |page: &str, format: &str, container: Option<&str>| Request {
        url: format!("https://videos.example/{page}"),
        dir: Some(dl.join(page)),
        media: Some(Media { format: format.into(), container: container.map(Into::into), ..Default::default() }),
        ..Default::default()
    };
    for (page, format, container, inside, kinds) in [("a", "18", None, true, "vtt/srt/best"), ("b", "137+bestaudio", Some("mkv"), true, "srt/vtt/best"), ("c", "bestaudio", None, false, "srt/vtt/best")] {
        let id = m.add(get(page, format, container)).unwrap();
        wait_for(&m, id, |s| *s == Status::Done).await;
        let run = runs(&tools).pop().unwrap();
        assert!(run.contains(&format!("--write-subs --sub-langs en,de --sub-format {kinds}")), "{page}: {run}");
        assert_eq!(run.contains("--embed-subs --compat-options no-keep-subs"), inside, "{page}: {run}");
    }
    // Where they can't go in, the video comes all the same, with them beside it.
    std::fs::write(tools.join("mode"), "badsubs").unwrap();
    std::fs::remove_file(tools.join("runs.txt")).unwrap();
    let id = m.add(get("d", "18", None)).unwrap();
    let it = wait_for(&m, id, |s| matches!(s, Status::Done | Status::Failed(_))).await;
    assert_eq!(it.status, Status::Done);
    let r = runs(&tools);
    assert_eq!((r.len(), r[1].contains("--embed-subs"), r[1].contains("--write-subs")), (2, false, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_is_asked_for_in_the_language_chosen_for_its_sound() {
    let (m, dl, tools, _dir) = setup("dub", "");
    let mut req = video(&dl, "137+bestaudio/best");
    req.media.as_mut().unwrap().audio_lang = Some("de".into());
    let id = m.add(req.clone()).unwrap();
    wait_for(&m, id, |s| *s == Status::Done).await;
    let run = runs(&tools).pop().unwrap();
    assert_eq!(arg_of(&run, "-f").as_deref(), Some("137+bestaudio[language~='(?i)^de(-|$)']/best[language~='(?i)^de(-|$)']/137+bestaudio/best"));
    req.media.as_mut().unwrap().audio_lang = Some("de'] --exec x".into());
    assert!(m.add(req).is_err(), "only a language code");
}
