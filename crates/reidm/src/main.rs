mod aria2;
mod cnl;
mod install;
mod listeners;
mod mcp;
mod launch;
mod logfile;
mod lookups;
mod offers;
mod play;
#[cfg(windows)]
mod registry;
mod remote;
mod rows;
mod web;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use reidm_core::{default_data_dir, default_download_dir, Manager, Request, Status};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(name = "reidm", version, about = "reIDM - a cross-platform download manager")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

/// What `reidm add` can want of a video besides its format. Any of these says that it is one.
#[derive(clap::Args)]
#[group(multiple = true, conflicts_with_all = ["no_video", "checksum", "mirror"])]
struct VideoArgs {
    /// Only the part of the video from here (`1:20`, `1:02:03`, or seconds). Needs ffmpeg.
    #[arg(long, value_name = "TIME")]
    from: Option<String>,
    /// Only the part of the video up to here.
    #[arg(long, value_name = "TIME")]
    to: Option<String>,
    /// Cut the part exactly there, which makes it anew: slow. Without it, the part can begin some
    /// seconds early.
    #[arg(long)]
    exact: bool,
    /// The video, and each of its chapters as a file, in a folder beside it. Needs ffmpeg.
    #[arg(long, conflicts_with_all = ["from", "to", "exact"])]
    chapters: bool,
    /// Not the video: only the picture that stands for it.
    #[arg(long, conflicts_with_all = ["from", "to", "exact", "chapters", "video"])]
    picture: bool,
    /// How to name the file: text with {title}, {artist}, {channel}, {track}, {album}, {date},
    /// {quality}, {site} and {id} in it. Without it, as set in Options (`reidm options video_name`).
    #[arg(long, value_name = "TEMPLATE", conflicts_with = "output")]
    name: Option<String>,
}

impl VideoArgs {
    /// The fields of `media` that say so; none when nothing was asked for.
    fn media(&self) -> Result<serde_json::Map<String, serde_json::Value>> {
        let mut m = serde_json::Map::new();
        match reidm_core::cut::Part::typed(self.from.as_deref().unwrap_or(""), self.to.as_deref().unwrap_or(""), self.exact)? {
            Some(p) => {
                m.insert("part".into(), serde_json::to_value(p)?);
            }
            None if self.exact => bail!("--exact is about a part of the video: say which with --from and --to"),
            None => {}
        }
        if self.chapters {
            m.insert("chapters".into(), true.into());
        }
        if self.picture {
            m.insert("quality".into(), "picture".into());
        }
        if let Some(n) = &self.name {
            reidm_core::media::name_preview(n)?;
            m.insert("name".into(), n.as_str().into());
        }
        Ok(m)
    }

    fn any(&self) -> bool {
        self.from.is_some() || self.to.is_some() || self.exact || self.name.is_some() || self.chapters || self.picture
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the background service the browser extension talks to.
    Daemon {
        /// Parallel connections per download.
        #[arg(short, long, default_value_t = 8)]
        connections: usize,
        /// Download directory (default: your Downloads folder).
        #[arg(short, long)]
        dir: Option<PathBuf>,
    },
    /// Download a URL right now in this terminal (no daemon needed).
    Get {
        /// The address to download.
        url: String,
        /// Parallel connections.
        #[arg(short, long, default_value_t = 8)]
        connections: usize,
        /// Folder to save into (default: your Downloads folder).
        #[arg(short, long)]
        dir: Option<PathBuf>,
        /// File name to save as (default: the server's name).
        #[arg(short, long)]
        output: Option<String>,
        /// Referer header to send.
        #[arg(long)]
        referer: Option<String>,
        /// Cookie header to send, e.g. "session=abc; theme=dark".
        #[arg(long)]
        cookie: Option<String>,
    },
    /// Queue one or more URLs in the running daemon. Re-adding a URL resumes it.
    Add {
        /// One or more addresses: web links, magnet links, or `.torrent` files on disk.
        #[arg(required_unless_present = "video")]
        urls: Vec<String>,
        /// Referer header to send with every address.
        #[arg(long)]
        referer: Option<String>,
        /// File name to save as (a single address only).
        #[arg(short, long)]
        output: Option<String>,
        /// Add to the scheduled queue without starting.
        #[arg(long)]
        later: bool,
        /// Add to this queue (its name or number, as `reidm queue list` shows) without starting.
        #[arg(long, value_name = "QUEUE")]
        queue: Option<String>,
        /// The addresses are pages with a video: fetch the video through yt-dlp, which reIDM
        /// downloads on first use. Not needed for a video's page on YouTube, Vimeo, TikTok and the
        /// like, or for a stream (.m3u8, .mpd), which reIDM knows by their addresses; any other of
        /// the many sites yt-dlp supports needs it.
        /// FORMAT is a yt-dlp format selector; without one, the quality set in Options.
        #[arg(long, value_name = "FORMAT", num_args = 0..=1, default_missing_value = "")]
        video: Option<String>,
        /// Save what the addresses themselves answer with, though they are a video's page or a stream.
        #[arg(long, conflicts_with = "video")]
        no_video: bool,
        /// The checksum the finished file should have, like `sha256:9f86d0…` (md5, sha1, sha256
        /// or sha512). Checked once it is downloaded; a file that differs is kept, and the
        /// download fails saying so. A single address only.
        #[arg(long, value_name = "ALGO:HEX")]
        checksum: Option<String>,
        /// Another address of the same file (repeatable), for when the first gives up. With
        /// `--checksum` it goes on where the first stopped, without it from the beginning.
        #[arg(long, value_name = "URL", conflicts_with = "video")]
        mirror: Vec<String>,
        /// When a file of that name is there already: `number` the new one, `ask` in the window,
        /// `replace` the old one once the new one is whole, or `skip` the download. Without it, as set
        /// in Options.
        #[arg(long, value_name = "HOW", conflicts_with = "video", value_parser = |s: &str| reidm_core::IfExists::from_name(s).ok_or("use number, ask, replace or skip"))]
        if_exists: Option<reidm_core::IfExists>,
        #[command(flatten)]
        of_video: VideoArgs,
    },
    /// What to do once every download is done: `none`, `exit`, `sleep`, `hibernate` or
    /// `shutdown`. Without one, says what is set. Lasts until reIDM stops; there is a minute's
    /// countdown to cancel it (`reidm when-done none`).
    WhenDone {
        action: Option<String>,
    },
    /// Queue a numbered or lettered series: `reidm batch 'https://x/img*.jpg' --from 1 --to 50 --width 3`.
    Batch {
        /// An address with one `*`, replaced by each value of the range.
        pattern: String,
        /// First value: a number, or a single letter for a letter range.
        #[arg(long, default_value = "1")]
        from: String,
        /// Last value.
        #[arg(long)]
        to: String,
        /// Zero-pad numbers to this many digits.
        #[arg(long, default_value_t = 0)]
        width: usize,
        /// Only print the addresses.
        #[arg(long)]
        dry_run: bool,
        /// Add to the scheduled queue without starting.
        #[arg(long)]
        later: bool,
    },
    /// Queue every URL in a text file (one per line, `#` comments); `-` reads stdin.
    Import {
        /// The list file; `-` reads stdin.
        file: String,
        /// Folder to save into (default: reIDM's download folder).
        #[arg(short, long)]
        dir: Option<PathBuf>,
        /// Add to the scheduled queue without starting.
        #[arg(long)]
        later: bool,
    },
    /// Write the current list to a file (`-` for stdout): one URL per line.
    Export {
        /// Where to write; `-` writes to stdout.
        #[arg(default_value = "-")]
        file: String,
        /// The whole list as JSON — where each download is and whether it finished — for
        /// `reidm import` on this computer or another; without it, the addresses alone.
        #[arg(long)]
        full: bool,
        /// Keep the passwords that are part of addresses (`ftp://me:secret@…`), which are left out
        /// otherwise. Don't share such a file.
        #[arg(long)]
        with_passwords: bool,
    },
    /// The list, options, queues, rules and feeds in one ZIP file, for `reidm restore` here or on
    /// another computer. Passwords, tokens and cookies are left out.
    Backup {
        /// The file to write; it must not exist.
        file: PathBuf,
        /// What unfinished downloads have so far, too.
        #[arg(long)]
        unfinished: bool,
    },
    /// Put back what `reidm backup` wrote: its downloads are added to the list, the unfinished ones
    /// paused, and nothing in it is replaced.
    Restore {
        file: PathBuf,
        /// The list only: the options stay as they are here.
        #[arg(long)]
        list_only: bool,
    },
    /// Show or set the global speed limit: `reidm limit 500K`, `reidm limit off`.
    Limit {
        /// A rate like `800K`, `2M` or `1.5MB` (per second), `on`, or `off`.
        rate: Option<String>,
    },
    /// Show aria2 RPC's address and secret, or turn it `on`, `off`, or give it a `new-secret`.
    Aria2 {
        /// `on`, `off` or `new-secret`; nothing to show the address and secret.
        action: Option<String>,
        /// With `on`: the port (aria2's own, 6800, by default).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Download an AI model from Hugging Face by name or link: one GGUF quantization, or the
    /// weights in one format, each file checked against its SHA-256.
    Model {
        /// `org/name`, or the model's (or one file's) address.
        model: String,
        /// Take the files matching these patterns instead (`*Q5_K_M*`, `*.onnx`); repeatable.
        #[arg(long)]
        include: Vec<String>,
        /// The folder to put `org/name/` in (reIDM's download folder's `Models` by default).
        #[arg(long)]
        folder: Option<std::path::PathBuf>,
        /// Into LM Studio's model folder.
        #[arg(long, conflicts_with = "folder")]
        lm_studio: bool,
        /// A mirror such as https://hf-mirror.com (or HF_ENDPOINT).
        #[arg(long)]
        endpoint: Option<String>,
        /// Only list the files, marking those reIDM would take.
        #[arg(long)]
        list: bool,
        /// Add to Download Later instead of starting.
        #[arg(long)]
        later: bool,
    },
    /// Extract a finished archive into a folder beside it (ZIP, tar.gz; 7z and RAR with 7-Zip).
    Extract {
        /// The download's number, as `reidm list` shows it.
        id: u64,
        /// Ask for the archive's password (or take it from REIDM_ARCHIVE_PASSWORD).
        #[arg(long)]
        password: bool,
        /// With `--password`: save it for other archives, if it fits.
        #[arg(long, requires = "password")]
        remember: bool,
    },
    /// A server's certificate that nobody vouches for (self-signed, expired): `show` its fingerprint,
    /// `allow` it for that server alone, `list` those allowed, `forget` one.
    Certificate {
        /// `show ADDRESS`, `allow HOST FINGERPRINT`, `list`, `forget HOST`.
        #[arg(default_value = "list")]
        action: String,
        /// For `show`, an https address; else the server's name, like nas.lan.
        target: Option<String>,
        /// The certificate's SHA-256, as `show` gives it.
        fingerprint: Option<String>,
    },
    /// The passwords reIDM tries on archives: how many are saved, `add` one, or `forget` them all.
    ArchivePasswords {
        #[arg(default_value = "list")]
        action: String,
    },
    /// Show or change any option by its name in the API (docs/API.md): `reidm options` lists them,
    /// `reidm options NAME` shows one, `reidm options NAME VALUE` sets it.
    Options {
        name: Option<String>,
        /// `on` or `off`, a number, or text; several for a list ("" for an empty one).
        value: Vec<String>,
    },
    /// Move downloads to another folder: finished files too, never over a file that is there. One
    /// that isn't finished goes there when it is.
    Move {
        /// The downloads' numbers, as `reidm list` shows them.
        #[arg(required = true)]
        ids: Vec<u64>,
        /// The folder to move them to. It is made if it isn't there.
        #[arg(long, short)]
        to: std::path::PathBuf,
    },
    /// What reIDM has learnt about servers' connection limits: list, `forget <host>`, `forget-all`.
    Hosts {
        /// `forget` or `forget-all`; nothing to list.
        action: Option<String>,
        /// With `forget`: the host name.
        host: Option<String>,
    },
    /// Serve reIDM to an AI agent over the Model Context Protocol (stdin/stdout). Add it to the
    /// agent: `claude mcp add reidm -- reidm mcp`.
    Mcp,
    /// Remote control from a phone or another computer on the local network: show it, turn it
    /// `on` or `off`, or set its `password` (read from standard input, or REIDM_REMOTE_PASSWORD).
    Remote {
        /// `on`, `off` or `password`; nothing to show it.
        action: Option<String>,
        /// With `on`: the port (61080 by default).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Show Click'n'Load's state, or turn it `on` or `off` (port 9666).
    ClickNLoad {
        /// `on` or `off`.
        action: Option<String>,
    },
    /// The queues: list them, start or stop one now, make, change or delete one, move a download
    /// into one, or change the order downloads start in. Without a queue, `start` and `stop` mean *Download Later*.
    Queue {
        /// `list` (the default), `start`, `stop`, `new`, `set`, `delete`, `move` or `order`.
        action: Option<String>,
        /// The queue's name or number (`new`: its name); `move`: the download's number, then
        /// the queue (`none` for no queue); `order`: the download's number, then `top`, `up`, `down`,
        /// `bottom`, `before OTHER` or `after OTHER`.
        args: Vec<String>,
        /// `new`/`set`: start the queue at this time of day (HH:MM); `off` for no start time.
        #[arg(long)]
        start: Option<String>,
        /// `new`/`set`: stop the queue at this time of day (HH:MM); `off` for no stop time.
        #[arg(long)]
        stop: Option<String>,
        /// `new`/`set`: the days the schedule runs, e.g. `mon,tue,fri`, `weekdays`, `weekend`; `all` for every day.
        #[arg(long)]
        days: Option<String>,
        /// `new`/`set`: a speed limit its running downloads share, in KiB/s (0 for none).
        #[arg(long)]
        limit: Option<u64>,
        /// `new`/`set`: how many of its downloads run at once (0 for no limit of its own).
        #[arg(long)]
        at_once: Option<usize>,
    },
    /// What was downloaded: today, this month, in all, the last two weeks and the top sites.
    Stats {
        /// Forget the statistics.
        #[arg(long)]
        clear: bool,
    },
    /// Which sites the browser's sign-in cookies may be used for: `all` (the default), `none`,
    /// `only SITE…` or `except SITE…`. Without arguments, shows the setting.
    Cookies {
        mode: Option<String>,
        sites: Vec<String>,
    },
    /// A data quota: downloads wait once this much was downloaded today (or this month).
    /// `reidm quota 5G`, `reidm quota 50G --per month`, `reidm quota off`; nothing shows it.
    Quota {
        amount: Option<String>,
        /// `day` (the default) or `month`.
        #[arg(long)]
        per: Option<String>,
    },
    /// Hold downloads while the connection is metered (Linux with NetworkManager, Windows):
    /// `on`, `off`, or nothing to show it.
    Metered {
        action: Option<String>,
    },
    /// Debrid accounts (Real-Debrid, AllDebrid, Premiumize, TorBox, Debrid-Link) for file hosts' links: list
    /// them, `set` one's token (read from standard input, or REIDM_DEBRID_TOKEN), turn one `on` or
    /// `off`, `remove` it, `check` it, or `test` a link.
    Debrid {
        /// `list` (the default), `set`, `on`, `off`, `remove`, `check` or `test`.
        action: Option<String>,
        /// The service (`real-debrid`, `alldebrid`, `premiumize`, `torbox`, `debrid-link`); for `test`, a link.
        target: Option<String>,
    },
    /// User names and passwords for sites that ask for them (HTTP Basic, FTP): list them, `set` a
    /// site's (the password is read from standard input, or REIDM_SIGN_IN_PASSWORD), or `remove` it.
    SignIn {
        /// `list` (the default), `set` or `remove`.
        action: Option<String>,
        /// The site, scheme and port included: `https://nas.example.com`, `ftp://files.lan:2121`. A
        /// name alone means `https://`.
        site: Option<String>,
        /// For `set`: the user name.
        user: Option<String>,
    },
    /// Rules by site and name: list them, `add` one, or `remove` one by its number. The first that
    /// fits a new download decides its folder and queue.
    Rule {
        /// `list` (the default), `add` or `remove`.
        action: Option<String>,
        /// For `remove`: the rule's number in the list.
        number: Option<usize>,
        /// For `add`: `example.com`, its subdomains included: where the file is, or the page it came from.
        #[arg(long)]
        site: Option<String>,
        /// For `add`: `*S??E??*`, or a word that is anywhere in the file's name.
        #[arg(long)]
        name: Option<String>,
        /// For `add`: the folder. With neither this nor `--queue`, what fits is left out of the rules
        /// below.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// For `add`: instead of a folder, the category whose folder it goes into, whatever its type.
        #[arg(long, conflicts_with = "dir")]
        category: Option<String>,
        /// For `add`: the queue to wait in, by name or number.
        #[arg(long)]
        queue: Option<String>,
        /// For `add`: its place in the list; the last when left out.
        #[arg(long)]
        at: Option<usize>,
    },
    /// Categories: the types of files and their folders. List them, `set` one of your own or further types
    /// for one of reIDM's, or `remove` one of yours.
    Category {
        /// `list` (the default), `set` or `remove`.
        action: Option<String>,
        /// The category's name, which is its folder's under the download folder too.
        name: Option<String>,
        /// For `set`: the extensions filed in it, `step,iges,stl`. For one of reIDM's: besides its own.
        #[arg(long)]
        types: Option<String>,
        /// For `set`: another folder than the one of its name.
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// An image gallery, album or profile, through gallery-dl: list its files, or download them
    /// into `Images/<site>/<gallery>/`.
    Gallery {
        /// The gallery's address.
        url: String,
        /// List its files without downloading anything.
        #[arg(long)]
        list: bool,
        /// Only these files, by their numbers in `--list`: `1,3,5-9`.
        #[arg(long)]
        only: Option<String>,
        /// Add to the scheduled queue without starting.
        #[arg(long)]
        later: bool,
        /// Add to this queue (name or number) without starting.
        #[arg(long, value_name = "QUEUE")]
        queue: Option<String>,
        /// Save into this folder instead.
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// RSS and Atom feeds: list them, add, change or remove one, check them now, or try a filter.
    Feed {
        /// `list` (the default), `add`, `set`, `remove`, `check` or `preview`.
        action: Option<String>,
        /// `add`/`preview`: the feed's address; `set`/`remove`/`check`: its name or number
        /// (`check` with none checks every feed).
        args: Vec<String>,
        /// `add`/`set`: the feed's name (its own title when left out).
        #[arg(long)]
        name: Option<String>,
        /// Words the title must all contain, separated by commas (`a|b` for either).
        #[arg(long)]
        include: Option<String>,
        /// Words none of which the title may contain, separated by commas.
        #[arg(long)]
        exclude: Option<String>,
        /// Minutes between checks (5 or more; 30 by default).
        #[arg(long, value_name = "MINUTES")]
        every: Option<u32>,
        /// The queue to add into (name or number), or `now` to start each at once.
        #[arg(long)]
        queue: Option<String>,
        /// Save into this folder rather than by category.
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
        /// `add`: also take what already matches, not only what comes after.
        #[arg(long)]
        take_existing: bool,
        /// `set`: stop checking it.
        #[arg(long)]
        off: bool,
        /// `set`: check it again.
        #[arg(long)]
        on: bool,
    },
    /// The headers a download is asked with: show them, `set` some from standard input (`Name: value`
    /// lines, or a request copied as cURL from the browser's developer tools), or `remove` one. What
    /// the secret ones say is not shown.
    Headers {
        /// The download's number, as `reidm list` shows it.
        id: u64,
        /// `list`, `set` or `remove`.
        #[arg(default_value = "list")]
        action: String,
        /// For `remove`: the header's name.
        name: Option<String>,
    },
    /// Give an unfinished download a new address for the same file (an expired link, a mirror).
    Refresh {
        /// The download's number, as `reidm list` shows it.
        id: u64,
        /// The file's new address.
        url: String,
    },
    /// Start a download again from the first byte.
    Restart {
        /// The download's number, as `reidm list` shows it.
        id: u64,
    },
    /// Print where reIDM's browser extension is, for the browser's "Load unpacked".
    Extension,
    /// Scan a page for downloadable files without downloading anything.
    Grab {
        url: String,
        /// 0 = only this page; 1 = also follow its links once.
        #[arg(short, long, default_value_t = 0)]
        depth: u32,
        /// Extensions to keep, comma separated (default: the built-in list).
        #[arg(short = 't', long)]
        types: Option<String>,
        /// Keep only links on the same host as the page.
        #[arg(long)]
        same_host: bool,
        /// Keep only URLs containing this text (repeatable).
        #[arg(long)]
        include: Vec<String>,
        /// Drop URLs containing this text (repeatable).
        #[arg(long)]
        exclude: Vec<String>,
        /// Ask each server for the file size as well.
        #[arg(long)]
        sizes: bool,
        /// Write the found URLs to a file (`-` for stdout). Default: print a table.
        #[arg(long)]
        export: Option<String>,
        /// Queue everything that was found.
        #[arg(long)]
        add: bool,
    },
    /// A whole folder, from a server's "Index of" page, an ftp:// address or a public folder of Google Drive's: list the files in it and
    /// in its folders, or download them into the same folders.
    Folder {
        /// The folder's address.
        url: String,
        /// How many folders further down to go; 0 for this folder's own files only.
        #[arg(long, default_value_t = reidm_core::listing::DEPTH)]
        depth: u32,
        /// Download everything that was found.
        #[arg(long)]
        add: bool,
        /// With `--add`: where to make the folder (default: reIDM's download folder).
        #[arg(short, long)]
        dir: Option<PathBuf>,
        /// With `--add`: put them in the scheduled queue without starting.
        #[arg(long)]
        later: bool,
        /// With `--add`: put them in this queue (its name or number) without starting.
        #[arg(long, value_name = "QUEUE")]
        queue: Option<String>,
    },
    /// List downloads known to the daemon.
    List,
    /// Pause a download.
    Pause {
        /// The download's number, as `reidm list` shows it.
        id: u64,
    },
    /// End the recording of something live, and keep what there is as the finished download.
    Keep {
        /// The download's number, as `reidm list` shows it.
        id: u64,
    },
    /// Resume a paused or failed download.
    Resume {
        /// The download's number, as `reidm list` shows it.
        id: u64,
    },
    /// Remove a download from the list. A finished file stays (add --purge to delete it); what an
    /// unfinished download has so far is deleted.
    Rm {
        /// The download's number, as `reidm list` shows it.
        id: u64,
        /// Also delete a finished file: it goes to the Trash (the Recycle Bin).
        #[arg(long)]
        purge: bool,
        /// With `--purge`: delete the file outright, not to the Trash.
        #[arg(long, requires = "purge")]
        for_good: bool,
    },
    /// Open the web UI in your browser (starts the daemon if needed).
    Ui,
    /// The programs videos and galleries are fetched with (yt-dlp, Deno, ffmpeg, gallery-dl), and their
    /// versions.
    Tools {
        /// Get the newest of those that are reIDM's own copies now.
        #[arg(long)]
        update: bool,
    },
    /// Check GitHub for a newer release.
    UpdateCheck,
    /// Register the native-messaging host (com.zektopic.reidm) with the installed browsers, and
    /// the other download managers' hosts reIDM serves where those apps aren't installed.
    InstallHost {
        /// Write the manifests into this folder instead: a browser profile reIDM doesn't know
        /// (its `NativeMessagingHosts` folder).
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
        /// With `--dir`: the folder is Firefox's.
        #[arg(long, requires = "dir")]
        firefox: bool,
    },
    /// Remove the native-messaging host registrations.
    UninstallHost,
}

/// The time now, as unix seconds.
fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn human(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", U[i])
}

/// The daemon could not be reached at all (not running, or its token file is missing), as
/// opposed to answering with an error. Only this case may fall back to reading files directly.
#[derive(Debug)]
struct Unreachable(String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreachable {}

fn unreachable(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Unreachable>().is_some()
}

/// The daemon's API token, as published in its data directory. A local, same-user client can
/// already read that file, which is why the token is stored there.
fn api_token() -> Result<String> {
    let path = default_data_dir().join("api-token");
    let t = std::fs::read_to_string(&path)
        .map_err(|_| Unreachable(format!("reIDM's service is not running (no {}); start it with `reidm daemon`", path.display())))?
        .trim()
        .to_string();
    if t.is_empty() {
        bail!("the daemon's API token is empty; restart `reidm daemon`");
    }
    Ok(t)
}

/// One call to the daemon's API. Answers the body of a successful reply; an error status
/// becomes an error carrying the daemon's own explanation.
async fn api_call(method: reqwest::Method, path: &str, body: Option<serde_json::Value>, timeout: Duration) -> Result<String> {
    let url = format!("http://127.0.0.1:{}{path}", web::ui_port());
    // Straight to this computer: a proxy set for the whole system would be handed the token.
    let mut req = reqwest::Client::builder().no_proxy().build()?.request(method, &url).header("X-Reidm-Token", api_token()?).timeout(timeout);
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.map_err(|e| {
        if e.is_connect() {
            anyhow::Error::new(Unreachable(format!("cannot reach the daemon at {url} (start it with `reidm daemon`)")))
        } else {
            anyhow::Error::new(e).context(format!("talking to the daemon at {url}"))
        }
    })?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{}", if text.trim().is_empty() { format!("the daemon said {status}") } else { text });
    }
    Ok(text)
}

/// POST JSON to the daemon and decode the reply.
async fn api_post(path: &str, body: serde_json::Value) -> Result<serde_json::Value> {
    let text = api_call(reqwest::Method::POST, path, Some(body), Duration::from_secs(120)).await?;
    serde_json::from_str(&text).context("decoding the daemon's reply")
}

/// A password from the environment, or typed in. Never an argument: other users can read a
/// command line.
fn ask_secret(var: &str, what: &str) -> Result<String> {
    if let Some(p) = std::env::var(var).ok().filter(|t| !t.is_empty()) {
        return Ok(p);
    }
    eprint!("{what}: ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

async fn certificate_command(action: &str, target: Option<&str>, fingerprint: Option<&str>) -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
    let mut list = v["allowed_certificates"].as_array().cloned().context("this service allows no certificates; restart it to use the one you have installed")?;
    let target = || target.context("which server? For example nas.lan");
    let host = || anyhow::Ok(target()?.trim().to_ascii_lowercase());
    match action {
        "list" | "ls" => {
            if list.is_empty() {
                println!("no certificates allowed: `reidm certificate show https://nas.lan/file`");
            }
            for c in &list {
                println!("{:<30} {}", c["host"].as_str().unwrap_or(""), c["sha256"].as_str().unwrap_or(""));
            }
            return Ok(());
        }
        "show" => {
            let c = api_post("/api/certificate", serde_json::json!({ "url": target()? })).await?;
            let (host, sum) = (c["host"].as_str().unwrap_or(""), c["sha256"].as_str().unwrap_or(""));
            println!("the certificate of {host} {}", c["why"].as_str().unwrap_or("is not right"));
            if c["changed"] == true {
                println!("ANOTHER one is allowed for {host}: unless you know that it was renewed, somebody else may be answering in its place");
            }
            println!("SHA-256 {sum}");
            println!("If the server's own settings page shows the same fingerprint, allow it: reidm certificate allow {host} {sum}");
            return Ok(());
        }
        "allow" => {
            let sum = fingerprint.context("the fingerprint? `reidm certificate show` gives it")?;
            let host = host()?;
            list.retain(|c| c["host"] != host.as_str());
            list.push(serde_json::json!({ "host": host, "sha256": sum }));
        }
        "forget" | "remove" | "rm" => {
            let (host, had) = (host()?, list.len());
            list.retain(|c| c["host"] != host.as_str());
            if list.len() == had {
                bail!("no certificate is allowed for {host}; `reidm certificate` lists them");
            }
        }
        other => bail!("{other:?}: use show, allow, list or forget"),
    }
    api_post_empty("/api/settings", serde_json::json!({ "allowed_certificates": list })).await?;
    println!("{}: {}", host()?, if action == "allow" { "this certificate is allowed" } else { "forgotten" });
    Ok(())
}

async fn archive_passwords_command(action: &str) -> Result<()> {
    let saved = || async { anyhow::Ok(serde_json::from_str::<serde_json::Value>(&api_get("/api/settings").await?)?["archive_passwords"].as_u64().context("this service saves no archive passwords; restart it to use the one you have installed")?) };
    saved().await?;
    match action {
        "list" | "ls" => {}
        "add" => api_post_empty("/api/settings", serde_json::json!({ "archive_passwords_add": [ask_secret("REIDM_ARCHIVE_PASSWORD", "archive password")?] })).await?,
        "forget" => api_post_empty("/api/settings", serde_json::json!({ "archive_passwords_forget": true })).await?,
        other => bail!("{other:?}: use list, add or forget"),
    }
    println!("{} archive password(s) saved", saved().await?);
    Ok(())
}

/// `words`, typed for an option that is `now`, as the settings take it.
fn option_value(now: &serde_json::Value, words: &[String]) -> Result<serde_json::Value> {
    use serde_json::Value;
    let one = || match words {
        [w] => Ok(w.trim()),
        _ => bail!("one value, please (in quotes if it has spaces)"),
    };
    Ok(match now {
        Value::Bool(_) => match one()?.to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" => true.into(),
            "off" | "false" | "no" => false.into(),
            w => bail!("{w:?}: use on or off"),
        },
        Value::Number(_) => serde_json::from_str::<serde_json::Number>(one()?).with_context(|| format!("{:?} is not a number", words[0]))?.into(),
        Value::Array(l) if l.iter().all(Value::is_string) && !words[0].trim_start().starts_with('[') => words.iter().filter(|w| !w.trim().is_empty()).cloned().collect::<Vec<_>>().into(),
        Value::Array(_) | Value::Object(_) => serde_json::from_str(one()?).context("this option takes JSON, as in docs/API.md")?,
        _ => one()?.into(),
    })
}

async fn options_command(name: Option<&str>, words: &[String]) -> Result<()> {
    let read = || async { anyhow::Ok(serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&api_get("/api/settings").await?)?) };
    let all = read().await?;
    let shown = |v: &serde_json::Value| v.as_str().map_or_else(|| v.to_string(), |s| format!("{s:?}"));
    let Some(name) = name else {
        for (k, v) in all.iter().filter(|(k, _)| !matches!(k.as_str(), "profiles" | "folders")) {
            println!("{k} = {}", shown(v));
        }
        return Ok(());
    };
    let now = all.get(name).with_context(|| format!("there is no option {name:?}; `reidm options` lists them"))?;
    // A name template says more by an example.
    let example = |v: &serde_json::Value| v.as_str().filter(|_| name == "video_name").and_then(|n| reidm_core::media::name_preview(n).ok()).map(|p| format!("   (such as: {p})")).unwrap_or_default();
    if words.is_empty() {
        println!("{name} = {}{}", shown(now), example(now));
        return Ok(());
    }
    let value = option_value(now, words)?;
    api_post_empty("/api/settings", serde_json::json!({ name: value })).await?;
    let after = read().await?;
    // What the settings only show (how many passwords, where 7-Zip is) is passed over by the service.
    if after.get(name) == Some(now) && value != *now {
        bail!("{name} can't be set like this; it is still {}", shown(now));
    }
    println!("{name} = {}{}", shown(&after[name]), example(&after[name]));
    Ok(())
}

async fn sign_in_command(action: &str, site: Option<&str>, user: Option<&str>) -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
    // As the settings take them back: the passwords left out are kept.
    let mut list = v["sign_ins"].as_array().cloned().context("this service saves no sign-ins; restart it to use the one you have installed")?;
    let site = || reidm_core::signin::site(site.context("which site? For example https://nas.example.com")?);
    match action {
        "list" | "ls" => {
            if list.is_empty() {
                println!("no sign-ins saved: `reidm sign-in set https://nas.example.com USER`");
            }
            for s in &list {
                println!("{:<40} {}", s["site"].as_str().unwrap_or(""), s["user"].as_str().unwrap_or(""));
            }
        }
        "set" => {
            let (site, user) = (site()?, user.context("the user name? reidm sign-in set SITE USER")?);
            if site.starts_with("http://") || site.starts_with("ftp://") {
                eprintln!("{site} is not encrypted: everybody on the way can read the password. On a network of your own that may be fine.");
            }
            let password = ask_secret("REIDM_SIGN_IN_PASSWORD", &format!("password of {user} at {site}"))?;
            list.retain(|s| s["site"] != site.as_str());
            list.push(serde_json::json!({ "site": site, "user": user, "password": password }));
            api_post_empty("/api/settings", serde_json::json!({ "sign_ins": list })).await?;
            println!("{site}: saved for {user}");
        }
        "remove" | "delete" | "rm" => {
            let site = site()?;
            let had = list.len();
            list.retain(|s| s["site"] != site.as_str());
            if list.len() == had {
                bail!("there is no sign-in for {site}; `reidm sign-in` lists them");
            }
            api_post_empty("/api/settings", serde_json::json!({ "sign_ins": list })).await?;
            println!("{site}: removed");
        }
        other => bail!("{other:?}: use list, set or remove"),
    }
    Ok(())
}

async fn rule_command(action: &str, number: Option<usize>, new: reidm_core::rules::Rule, queue: Option<&str>, at: Option<usize>) -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
    let mut list = v["rules"].as_array().cloned().context("this service knows no rules; restart it to use the one you have installed")?;
    match action {
        "list" | "ls" => {
            if list.is_empty() {
                println!("no rules: `reidm rule add --site example.com --dir FOLDER`");
            }
            for (i, r) in list.iter().enumerate() {
                let or = |k: &str, none: &str| r[k].as_str().unwrap_or(none).to_string();
                let queue = match r["queue"].as_u64() {
                    None => String::new(),
                    Some(1) => "  queue Download Later".into(),
                    Some(q) => format!("  queue {}", v["queues"].as_array().into_iter().flatten().find(|d| d["id"] == q).and_then(|d| d["name"].as_str()).unwrap_or("?")),
                };
                println!("{:>3}  {:<28} {:<24} {}{queue}", i + 1, or("site", "any site"), or("name", "any name"), r["folder"].as_str().map(str::to_string).or_else(|| r["category"].as_str().map(|c| format!("the {c} folder"))).unwrap_or_else(|| "(by type)".into()));
            }
        }
        "add" => {
            let mut new = new;
            new.queue = queue_number(queue).await?;
            // Where this command was given, not where the service runs.
            new.folder = new.folder.map(std::path::absolute).transpose()?;
            let at = at.map_or(list.len(), |n| n.saturating_sub(1).min(list.len()));
            list.insert(at, serde_json::to_value(new)?);
            api_post_empty("/api/settings", serde_json::json!({ "rules": list })).await?;
            println!("rule {} added", at + 1);
        }
        "remove" | "delete" | "rm" => {
            let n = number.context("which one? `reidm rule` numbers them")?;
            if n == 0 || n > list.len() {
                bail!("there is no rule {n}; `reidm rule` lists them");
            }
            list.remove(n - 1);
            api_post_empty("/api/settings", serde_json::json!({ "rules": list })).await?;
            println!("rule {n} removed");
        }
        other => bail!("{other:?}: use list, add or remove"),
    }
    Ok(())
}

async fn category_command(action: &str, name: Option<&str>, types: Option<&str>, dir: Option<PathBuf>) -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
    let mut own = v["categories"].as_array().cloned().context("this service knows no categories of your own; restart it to use the one you have installed")?;
    let of_reidm = |n: &str| reidm_core::category::ALL.iter().map(|c| c.name()).find(|c| c.eq_ignore_ascii_case(n));
    let called = || name.map(str::trim).filter(|n| !n.is_empty()).context("which one? Give its name");
    // Where this command was given, not where the service runs.
    let dir = dir.map(std::path::absolute).transpose()?;
    match action {
        "list" | "ls" => {
            let names = reidm_core::category::ALL.iter().map(|c| c.name()).chain(own.iter().filter_map(|c| c["name"].as_str()));
            for n in names {
                let types: Vec<&str> = v["folders"]["types"][n].as_array().into_iter().flatten().filter_map(|t| t.as_str()).collect();
                println!("{n}  {}", v["folders"]["dirs"][n].as_str().unwrap_or("?"));
                println!("    {}", if types.is_empty() { "(everything else)".to_string() } else { types.join(" ") });
            }
        }
        "set" | "add" => {
            let name = called()?;
            let types = types.map(reidm_core::category::extensions_typed);
            let change = if let Some(n) = of_reidm(name) {
                let mut change = serde_json::json!({});
                if let Some(t) = types {
                    let mut all = v["category_types"].clone();
                    all[n] = t.into();
                    change["category_types"] = all;
                }
                if let Some(d) = dir {
                    let custom: Vec<&str> = v["folders"]["custom"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
                    let mut dirs: serde_json::Map<String, serde_json::Value> = custom.iter().map(|c| (c.to_string(), v["folders"]["dirs"][c].clone())).collect();
                    dirs.insert(n.into(), d.to_string_lossy().into_owned().into());
                    change["category_dirs"] = dirs.into();
                }
                change
            } else {
                let at = own.iter().position(|c| c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
                let mut c = at.map_or_else(|| serde_json::json!({ "name": name, "extensions": [] }), |i| own[i].clone());
                if let Some(t) = types {
                    c["extensions"] = t.into();
                }
                if let Some(d) = dir {
                    c["folder"] = d.to_string_lossy().into_owned().into();
                }
                match at {
                    Some(i) => own[i] = c,
                    None => own.push(c),
                }
                serde_json::json!({ "categories": own })
            };
            if change.as_object().is_some_and(|c| c.is_empty()) {
                bail!("say what to set: --types, --dir, or both");
            }
            api_post_empty("/api/settings", change).await?;
            println!("{name}: saved");
        }
        "remove" | "delete" | "rm" => {
            let name = called()?;
            if let Some(n) = of_reidm(name) {
                bail!("{n} is one of reIDM's and stays; `reidm category set {n} --types ''` takes the types you added away");
            }
            let had = own.len();
            own.retain(|c| !c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
            if own.len() == had {
                bail!("there is no category {name}; `reidm category` lists them");
            }
            api_post_empty("/api/settings", serde_json::json!({ "categories": own })).await?;
            println!("{name}: removed. Its files stay where they are");
        }
        other => bail!("{other:?}: use list, set or remove"),
    }
    Ok(())
}

async fn debrid_command(action: &str, target: Option<&str>) -> Result<()> {
    use reidm_core::debrid::Service;
    let service = || -> Result<Service> {
        let t = target.ok_or_else(|| anyhow::anyhow!("which service? real-debrid, alldebrid, premiumize, torbox or debrid-link"))?;
        Service::from_name(t).ok_or_else(|| anyhow::anyhow!("{t:?} is not a service reIDM knows: real-debrid, alldebrid, premiumize, torbox or debrid-link"))
    };
    let saved = || async {
        let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
        Ok::<Vec<serde_json::Value>, anyhow::Error>(v["debrid"].as_array().cloned().unwrap_or_default())
    };
    // The accounts as the settings take them back: tokens left out are kept.
    let resend = |list: Vec<serde_json::Value>| list.into_iter().map(|a| serde_json::json!({ "service": a["service"], "enabled": a["enabled"], "endpoint": a["endpoint"] })).collect::<Vec<_>>();
    match action {
        "list" | "ls" => {
            let v: serde_json::Value = serde_json::from_str(&api_get("/api/debrid").await?)?;
            for a in v.as_array().into_iter().flatten() {
                let state = match (a["configured"].as_bool(), a["enabled"].as_bool()) {
                    (Some(true), Some(true)) => "on".to_string(),
                    (Some(true), _) => "off".to_string(),
                    _ => format!("not set (token: {})", a["token_page"].as_str().unwrap_or("")),
                };
                println!("{:<12} {state}", a["name"].as_str().unwrap_or(""));
            }
        }
        "set" => {
            let svc = service()?;
            let token = ask_secret("REIDM_DEBRID_TOKEN", &format!("{} token (from {})", svc.name(), svc.token_page()))?.trim().to_string();
            let mut list: Vec<serde_json::Value> = resend(saved().await?).into_iter().filter(|a| a["service"] != serde_json::json!(svc)).collect();
            list.push(serde_json::json!({ "service": svc, "token": token, "enabled": true }));
            api_post_empty("/api/settings", serde_json::json!({ "debrid": list })).await?;
            match api_post("/api/debrid/check", serde_json::json!({ "service": svc })).await {
                Ok(i) => println!("{}: signed in as {}{}", svc.name(), i["user"].as_str().unwrap_or("?"), if i["premium"].as_bool() == Some(true) { ", premium" } else { ", not premium: file hosts' links need a premium account" }),
                Err(e) => println!("{}: saved, but the check failed: {e:#}", svc.name()),
            }
        }
        "on" | "off" | "remove" | "delete" => {
            let svc = service()?;
            let mut list = resend(saved().await?);
            let Some(i) = list.iter().position(|a| a["service"] == serde_json::json!(svc)) else { bail!("there is no {} account: `reidm debrid set {}`", svc.name(), target.unwrap_or("")) };
            if action == "on" || action == "off" {
                list[i]["enabled"] = serde_json::json!(action == "on");
            } else {
                list.remove(i);
            }
            api_post_empty("/api/settings", serde_json::json!({ "debrid": list })).await?;
            println!("{}: {}", svc.name(), if action == "on" { "on" } else if action == "off" { "off" } else { "removed" });
        }
        "check" => {
            let services: Vec<Service> = match target {
                Some(_) => vec![service()?],
                None => saved().await?.iter().filter_map(|a| serde_json::from_value(a["service"].clone()).ok()).collect(),
            };
            if services.is_empty() {
                println!("no debrid accounts: `reidm debrid set real-debrid` (or alldebrid, premiumize, torbox, debrid-link)");
            }
            for svc in services {
                match api_post("/api/debrid/check", serde_json::json!({ "service": svc })).await {
                    Ok(i) => println!("{}: {}{}{}", svc.name(), i["user"].as_str().unwrap_or("?"), if i["premium"].as_bool() == Some(true) { ", premium" } else { ", not premium" }, i["expires"].as_str().map(|e| format!(" until {e}")).unwrap_or_default()),
                    Err(e) => println!("{}: {e:#}", svc.name()),
                }
            }
        }
        "test" => {
            let Some(url) = target else { bail!("`reidm debrid test LINK`") };
            let d = api_post("/api/debrid/unrestrict", serde_json::json!({ "url": url })).await?;
            println!("{} → {}{}", d["service"].as_str().unwrap_or(""), d["link"].as_str().unwrap_or(""), d["filename"].as_str().map(|f| format!("  ({f})")).unwrap_or_default());
        }
        other => bail!("unknown `reidm debrid {other}`: use list, set, on, off, remove, check or test"),
    }
    Ok(())
}

/// `5G`, `500M`, `1.5T`, `2048` (MiB) → MiB.
fn parse_mib(s: &str) -> Result<u64> {
    let t = s.trim().to_ascii_uppercase();
    let t = t.trim_end_matches('B').trim_end_matches('I');
    let (num, mult) = match t.chars().last() {
        Some('K') => (&t[..t.len() - 1], 1.0 / 1024.0),
        Some('M') => (&t[..t.len() - 1], 1.0),
        Some('G') => (&t[..t.len() - 1], 1024.0),
        Some('T') => (&t[..t.len() - 1], 1024.0 * 1024.0),
        _ => (t, 1.0),
    };
    let n: f64 = num.trim().parse().map_err(|_| anyhow::anyhow!("{s:?} is not an amount like 5G or 500M"))?;
    if n.is_nan() || n <= 0.0 {
        bail!("{s:?} is not an amount like 5G or 500M");
    }
    Ok((n * mult).ceil() as u64)
}

fn human_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

/// `1,3,5-9` (counted from 1) → the places `[0, 2, 4, 5, 6, 7, 8]`.
fn parse_numbers(s: &str) -> Result<Vec<usize>> {
    let mut out = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let (a, b): (usize, usize) = (a.trim().parse().map_err(|_| anyhow::anyhow!("{part:?} is not a number or a range"))?, b.trim().parse().map_err(|_| anyhow::anyhow!("{part:?} is not a number or a range"))?);
        if a == 0 || b < a || b - a > 100_000 {
            bail!("{part:?} is not a range of file numbers (they start at 1)");
        }
        out.extend((a..=b).map(|n| n - 1));
    }
    Ok(out)
}

/// `reidm feed add|set` options.
struct FeedEdit {
    name: Option<String>,
    include: Option<String>,
    exclude: Option<String>,
    every: Option<u32>,
    queue: Option<String>,
    dir: Option<std::path::PathBuf>,
    take_existing: bool,
    off: bool,
    on: bool,
}

/// The feeds as the settings keep them.
async fn feed_defs() -> Result<Vec<reidm_core::feeds::FeedDef>> {
    let settings: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
    Ok(serde_json::from_value(settings["feeds"].clone()).unwrap_or_default())
}

/// A feed named by its number or its name (any case): its place in `feeds`.
fn feed_index(feeds: &[reidm_core::feeds::FeedDef], f: &str) -> Result<usize> {
    feeds.iter().position(|d| d.id.to_string() == f || d.name.eq_ignore_ascii_case(f.trim())).ok_or_else(|| anyhow::anyhow!("there is no feed {f:?} (see `reidm feed list`)"))
}

fn ago(t: u64) -> String {
    let s = unix_now().saturating_sub(t);
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

async fn feed_command(action: &str, args: &[String], edit: FeedEdit) -> Result<()> {
    let first = args.first().map(String::as_str);
    match action {
        "list" | "ls" => {
            let v: serde_json::Value = serde_json::from_str(&api_get("/api/feeds").await?)?;
            let list = v.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("no feeds: add one with `reidm feed add URL`");
            }
            for f in list {
                let when = f["checked"].as_u64().map_or("never checked".to_string(), |t| format!("checked {}", ago(t)));
                let state = if f["enabled"].as_bool() == Some(false) { " (off)" } else { "" };
                println!("{:>3}  {}{state}  {}  every {} min, {when}", f["id"], f["name"].as_str().unwrap_or(""), f["url"].as_str().unwrap_or(""), f["every_mins"]);
                if let Some(e) = f["error"].as_str() {
                    println!("       last check failed: {e}");
                }
                for t in f["taken"].as_array().into_iter().flatten().take(3) {
                    println!("       took {}{}", t["title"].as_str().unwrap_or(""), t["error"].as_str().map(|e| format!(" — {e}")).unwrap_or_default());
                }
            }
        }
        "check" => {
            let target = match first {
                None => "all".to_string(),
                Some(f) => {
                    let feeds = feed_defs().await?;
                    feeds[feed_index(&feeds, f)?].id.to_string()
                }
            };
            let v = api_post(&format!("/api/feeds/{target}/check"), serde_json::json!({})).await?;
            let rows = if v.is_array() { v.as_array().cloned().unwrap_or_default() } else { vec![v] };
            for r in rows {
                match r["error"].as_str() {
                    Some(e) => println!("feed {}: {e}", r["id"]),
                    None if r["first"].as_bool() == Some(true) && r["added"].as_u64() == Some(0) => println!("feed {}: first check, {} entries remembered; new ones from now on", r["id"], r["entries"]),
                    None => println!("feed {}: {} new, {} added", r["id"], r["new"], r["added"]),
                }
            }
        }
        "preview" => {
            let Some(url) = first else { bail!("`reidm feed preview URL [--include WORDS] [--exclude WORDS]`") };
            let v = api_post("/api/feeds/preview", serde_json::json!({ "url": url, "include": edit.include.unwrap_or_default(), "exclude": edit.exclude.unwrap_or_default() })).await?;
            println!("{}", v["title"].as_str().unwrap_or(url));
            for e in v["entries"].as_array().into_iter().flatten() {
                println!("  {} {}", if e["matches"].as_bool() == Some(true) { "✔" } else { "·" }, e["title"].as_str().unwrap_or(""));
            }
        }
        "add" | "set" | "remove" | "delete" => {
            let mut feeds = feed_defs().await?;
            let Some(target) = first else { bail!("`reidm feed {action} {}`", if action == "add" { "URL" } else { "FEED" }) };
            let idx = if action == "add" {
                let url = target.trim().to_string();
                // Its own title, when no name is given.
                let title = match &edit.name {
                    Some(_) => None,
                    None => api_post("/api/feeds/preview", serde_json::json!({ "url": url })).await.ok().and_then(|v| v["title"].as_str().map(str::to_string)).filter(|t| !t.trim().is_empty()),
                };
                let id = feeds.iter().map(|f| f.id).max().unwrap_or(0) + 1;
                let name = edit.name.clone().or(title).unwrap_or_else(|| format!("Feed {id}"));
                feeds.push(reidm_core::feeds::FeedDef { id, name: name.chars().take(80).collect(), url, enabled: true, every_mins: 30, include: String::new(), exclude: String::new(), queue: Some(reidm_core::DEFAULT_QUEUE), dir: None, take_existing: edit.take_existing });
                feeds.len() - 1
            } else {
                feed_index(&feeds, target)?
            };
            if action == "remove" || action == "delete" {
                let gone = feeds.remove(idx);
                api_post_empty("/api/settings", serde_json::json!({ "feeds": feeds })).await?;
                println!("removed {}; what it added stays in the list", gone.name);
                return Ok(());
            }
            let queue = match edit.queue.as_deref() {
                None => None,
                Some(q) if q.eq_ignore_ascii_case("now") => Some(None),
                Some(q) => Some(queue_number(Some(q)).await?),
            };
            let f = &mut feeds[idx];
            if let (Some(n), true) = (&edit.name, action == "set") {
                f.name = n.clone();
            }
            if let Some(v) = edit.include {
                f.include = v;
            }
            if let Some(v) = edit.exclude {
                f.exclude = v;
            }
            if let Some(v) = edit.every {
                f.every_mins = v;
            }
            if let Some(q) = queue {
                f.queue = q;
            }
            if let Some(d) = edit.dir {
                f.dir = Some(if d.is_absolute() { d } else { std::env::current_dir()?.join(d) });
            }
            if edit.off {
                f.enabled = false;
            }
            if edit.on {
                f.enabled = true;
            }
            let (id, shown) = (f.id, f.name.clone());
            let into = match f.queue {
                None => "start at once".to_string(),
                Some(1) => "go into Download Later".to_string(),
                Some(q) => format!("go into queue {q}"),
            };
            api_post_empty("/api/settings", serde_json::json!({ "feeds": feeds })).await?;
            println!("{} {shown} (feed {id}); new entries {into}", if action == "add" { "added" } else { "changed" });
            if action == "add" {
                let r = api_post(&format!("/api/feeds/{id}/check"), serde_json::json!({})).await;
                match r {
                    Ok(v) if v["added"].as_u64().unwrap_or(0) > 0 => println!("{} taken now", v["added"]),
                    Ok(v) => println!("{} entries there now; new ones are taken from the next check on", v["entries"]),
                    Err(e) => println!("the first check failed: {e:#}"),
                }
            }
        }
        other => bail!("unknown `reidm feed {other}`: use list, add, set, remove, check or preview"),
    }
    Ok(())
}

/// `reidm queue new|set` options.
struct QueueEdit {
    start: Option<String>,
    stop: Option<String>,
    days: Option<String>,
    limit: Option<u64>,
    at_once: Option<usize>,
}

/// `mon,tue` / `weekdays` / `weekend` / `all` → Monday = 0 … Sunday = 6.
fn parse_days(s: &str) -> Result<Vec<u8>> {
    const NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    match s.trim().to_ascii_lowercase().as_str() {
        "" | "all" | "every" | "daily" => return Ok(Vec::new()),
        "weekdays" => return Ok(vec![0, 1, 2, 3, 4]),
        "weekend" | "weekends" => return Ok(vec![5, 6]),
        _ => {}
    }
    let mut out = Vec::new();
    for d in s.split(',') {
        let d = d.trim().to_ascii_lowercase();
        // `mon`, `Monday`, `tues`: the first three letters name the day.
        let Some(i) = NAMES.iter().position(|n| d.starts_with(n)) else { bail!("{d:?} is not a day (use mon,tue,… or weekdays, weekend, all)") };
        if !out.contains(&(i as u8)) {
            out.push(i as u8);
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// The queues as the service lists them.
async fn queue_rows() -> Result<Vec<serde_json::Value>> {
    let v: serde_json::Value = serde_json::from_str(&api_get("/api/queues").await?)?;
    Ok(v.as_array().cloned().unwrap_or_default())
}

/// A queue named by its number or its name (any case), as its number.
async fn queue_number(q: Option<&str>) -> Result<Option<u32>> {
    let Some(q) = q.map(str::trim).filter(|q| !q.is_empty()) else { return Ok(None) };
    let rows = queue_rows().await?;
    let found = rows.iter().find(|r| r["id"].as_u64().map(|n| n.to_string()).as_deref() == Some(q) || r["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(q)));
    match found.and_then(|r| r["id"].as_u64()) {
        Some(n) => Ok(Some(n as u32)),
        None => bail!("there is no queue {q:?} (see `reidm queue list`)"),
    }
}

fn describe_schedule(s: &serde_json::Value) -> String {
    if !s["enabled"].as_bool().unwrap_or(false) {
        return "no schedule".into();
    }
    let mut parts = Vec::new();
    if let Some(t) = s["start"].as_str() {
        parts.push(format!("starts {t}"));
    }
    if let Some(t) = s["stop"].as_str() {
        parts.push(format!("stops {t}"));
    }
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let days: Vec<&str> = s["days"].as_array().into_iter().flatten().filter_map(|d| d.as_u64()).filter_map(|d| NAMES.get(d as usize).copied()).collect();
    if !days.is_empty() {
        parts.push(days.join(","));
    }
    parts.join(", ")
}

async fn queue_command(action: &str, args: &[String], edit: QueueEdit) -> Result<()> {
    let first = args.first().map(String::as_str);
    match action {
        "list" | "ls" => {
            for r in queue_rows().await? {
                let limit = r["speed_limit"].as_u64().unwrap_or(0);
                let at_once = r["max_concurrent"].as_u64().unwrap_or(0);
                let mut extra = Vec::new();
                if limit > 0 {
                    extra.push(format!("{} KiB/s", limit / 1024));
                }
                if at_once > 0 {
                    extra.push(format!("{at_once} at once"));
                }
                let extra = if extra.is_empty() { String::new() } else { format!("; {}", extra.join(", ")) };
                println!("{:>3}  {}  ({} download(s), {} running) — {}{extra}", r["id"], r["name"].as_str().unwrap_or(""), r["downloads"], r["running"], describe_schedule(&r["schedule"]));
            }
        }
        "start" | "stop" => {
            let n = match queue_number(first).await? {
                // Download Later through its own endpoint, as before named queues.
                None | Some(1) => api_post(&format!("/api/queue/{action}"), serde_json::json!({})).await?,
                Some(q) => api_post(&format!("/api/queues/{q}/{action}"), serde_json::json!({})).await?,
            };
            println!("{} download(s) {}", n["count"].as_u64().unwrap_or(0), if action == "start" { "started" } else { "stopped" });
        }
        "new" | "set" | "delete" | "remove" => {
            let settings: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
            let mut queues: Vec<reidm_core::QueueDef> = serde_json::from_value(settings["queues"].clone()).unwrap_or_default();
            let Some(name) = first else { bail!("which queue? `reidm queue {action} NAME`") };
            if args.len() > 1 {
                bail!("put a name with spaces in quotes: `reidm queue {action} \"Night downloads\"`");
            }
            let idx = if action == "new" {
                let id = queues.iter().map(|q| q.id).max().unwrap_or(reidm_core::DEFAULT_QUEUE) + 1;
                queues.push(reidm_core::QueueDef { id, name: name.trim().to_string(), schedule: Default::default(), speed_limit: 0, max_concurrent: 0 });
                queues.len() - 1
            } else {
                match queue_number(Some(name)).await? {
                    Some(1) => bail!("Download Later is always there: its schedule is in the window's Queues and schedules…"),
                    Some(q) => queues.iter().position(|d| d.id == q).ok_or_else(|| anyhow::anyhow!("there is no queue {name:?}"))?,
                    None => bail!("there is no queue {name:?}"),
                }
            };
            if action == "delete" || action == "remove" {
                let gone = queues.remove(idx);
                api_post_empty("/api/settings", serde_json::json!({ "queues": queues })).await?;
                println!("deleted {}; its downloads are in Download Later now", gone.name);
                return Ok(());
            }
            let q = &mut queues[idx];
            let time = |t: Option<String>, was: Option<String>| -> Result<Option<String>> {
                match t.as_deref().map(str::trim) {
                    None => Ok(was),
                    Some("off" | "none" | "") => Ok(None),
                    Some(t) => reidm_core::schedule::parse_hhmm(t).map(|_| Some(t.to_string())).ok_or_else(|| anyhow::anyhow!("{t:?} is not a time of day (use HH:MM)")),
                }
            };
            let timed = edit.start.is_some() || edit.stop.is_some() || edit.days.is_some();
            q.schedule.start = time(edit.start, q.schedule.start.take())?;
            q.schedule.stop = time(edit.stop, q.schedule.stop.take())?;
            if let Some(d) = edit.days {
                q.schedule.days = parse_days(&d)?;
            }
            if timed {
                q.schedule.enabled = q.schedule.start.is_some() || q.schedule.stop.is_some();
            }
            if let Some(l) = edit.limit {
                q.speed_limit = l * 1024;
            }
            if let Some(n) = edit.at_once {
                q.max_concurrent = n;
            }
            let shown = format!("{} (queue {})", q.name, q.id);
            api_post_empty("/api/settings", serde_json::json!({ "queues": queues })).await?;
            println!("{} {shown}", if action == "new" { "made" } else { "changed" });
        }
        "move" => {
            let (Some(id), Some(q)) = (first, args.get(1)) else { bail!("`reidm queue move DOWNLOAD QUEUE` (QUEUE `none` for no queue)") };
            let id: u64 = id.parse().map_err(|_| anyhow::anyhow!("{id:?} is not a download number"))?;
            let queue = if q.eq_ignore_ascii_case("none") { None } else { queue_number(Some(q)).await? };
            api_post_empty(&format!("/api/downloads/{id}/queue"), serde_json::json!({ "queue": queue })).await?;
            match queue {
                Some(_) => println!("download #{id} is in {q} now"),
                None => println!("download #{id} is in no queue now"),
            }
        }
        "order" => {
            let (Some(id), Some(to)) = (first, args.get(1)) else { bail!("`reidm queue order DOWNLOAD top|up|down|bottom`, or `before OTHER` or `after OTHER`") };
            let number = |s: &str| s.parse::<u64>().map_err(|_| anyhow::anyhow!("{s:?} is not a download number"));
            let target = args.get(2).map(|t| number(t)).transpose()?;
            api_post_empty(&format!("/api/downloads/{}/move", number(id)?), serde_json::json!({ "to": to, "target": target })).await?;
            println!("download #{id} moved {to}{}", target.map(|t| format!(" #{t}")).unwrap_or_default());
        }
        other => bail!("unknown `reidm queue {other}`: use list, start, stop, new, set, delete, move or order"),
    }
    Ok(())
}

/// GET from the daemon and return the body.
async fn api_get(path: &str) -> Result<String> {
    api_call(reqwest::Method::GET, path, None, Duration::from_secs(30)).await
}

/// POST JSON to an endpoint that answers with no body.
async fn api_post_empty(path: &str, body: serde_json::Value) -> Result<()> {
    api_call(reqwest::Method::POST, path, Some(body), Duration::from_secs(120)).await.map(|_| ())
}

/// `500K`, `2M`, `1.5MB`, `1.5MiB`, `800kb/s`, `1048576` -> bytes per second. Units are binary
/// (K = 1024). A lowercase `b` before `ps` (`8Mbps`, `500kbps`) means bits, the way
/// connection speeds are quoted, and is divided by eight.
fn parse_rate(s: &str) -> Result<u64> {
    let raw = s.trim();
    let bits = raw.ends_with("bps") && !raw.ends_with("Bps");
    let t = raw.to_ascii_lowercase();
    let t = t.trim_end_matches("/s").trim_end_matches("ps").trim_end_matches('b').trim_end_matches('i');
    let (num, mul) = match t.chars().last() {
        Some('k') => (&t[..t.len() - 1], 1024.0),
        Some('m') => (&t[..t.len() - 1], 1024.0 * 1024.0),
        Some('g') => (&t[..t.len() - 1], 1024.0 * 1024.0 * 1024.0),
        _ => (t, 1.0),
    };
    let v: f64 = num.trim().parse().with_context(|| format!("{s:?} is not a rate (try 500K or 2M)"))?;
    if v.is_nan() || v <= 0.0 {
        bail!("a speed limit must be above zero; use `reidm limit off` to remove it");
    }
    let bytes = v * mul / if bits { 8.0 } else { 1.0 };
    if bytes < 1.0 {
        bail!("{s:?} is less than one byte per second");
    }
    Ok(bytes as u64)
}

/// Read a file, or stdin when the path is `-`.
fn read_input(path: &str) -> Result<String> {
    if path == "-" {
        use std::io::Read;
        let mut b = Vec::new();
        std::io::stdin().read_to_end(&mut b)?;
        Ok(reidm_core::text::decode(&b))
    } else {
        Ok(reidm_core::text::decode(&std::fs::read(path).with_context(|| format!("cannot read {path}"))?))
    }
}

/// Print a per-URL summary of a batch add.
fn report_batch(v: &serde_json::Value) {
    let mut added = 0;
    let mut existing = 0;
    let mut complete = 0;
    let mut failed = 0;
    for r in v["results"].as_array().into_iter().flatten() {
        if let Some(err) = r["error"].as_str() {
            failed += 1;
            eprintln!("  failed:  {}  ({err})", r["url"].as_str().or(r["name"].as_str()).unwrap_or(""));
            continue;
        }
        match r["outcome"].as_str().unwrap_or("") {
            "new" => added += 1,
            "already_complete" => {
                complete += 1;
                println!("  already have: {}", r["url"].as_str().or(r["name"].as_str()).unwrap_or(""));
            }
            _ => {
                existing += 1;
                println!("  resuming:     {}", r["url"].as_str().or(r["name"].as_str()).unwrap_or(""));
            }
        }
    }
    println!("{added} queued, {existing} resumed, {complete} already complete, {failed} failed");
}

/// One line per download, for `reidm list`, from the API's items or from `downloads.json`.
fn print_list(mut items: Vec<serde_json::Value>) {
    if items.is_empty() {
        println!("no downloads");
        return;
    }
    // Numerically: ids are keys of a JSON object on disk, which would otherwise sort 1, 10, 2.
    items.sort_by_key(|it| it["id"].as_u64().unwrap_or(0));
    for it in &items {
        let state = match it["status"]["state"].as_str().unwrap_or("?") {
            // Download Later: stopped, but waiting for the queue rather than for the user.
            "Paused" if it["scheduled"].as_bool() == Some(true) => "Scheduled",
            s => s,
        };
        println!(
            "{:>4}  {:<10} {:>10}/{:<10}  {}",
            it["id"].as_u64().unwrap_or(0),
            state,
            human(it["downloaded"].as_u64().unwrap_or(0)),
            it["size"].as_u64().map(human).unwrap_or("?".into()),
            it["path"].as_str().unwrap_or("")
        );
        if let Some(e) = it["status"]["error"].as_str() {
            println!("      {e}");
        }
        if let Some(n) = it["note"].as_str() {
            println!("      {n}{}", if state == "Running" { "…" } else { "" });
        }
    }
}

/// Where `reidm get` keeps its list for one address: the same folder for the same address and
/// destination, so running the same command again after an interruption resumes it.
fn get_data_dir(url: &str, dir: Option<&std::path::Path>, output: Option<&str>) -> PathBuf {
    // FNV-1a: stable across builds, unlike the standard library's hasher. The requested name is
    // part of the key: resuming an interrupted `-o first.bin` as `-o second.bin` must not carry
    // on into the first one's file.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let name = output.unwrap_or_default().as_bytes().to_vec();
    for b in url.bytes().chain([0]).chain(dir.map(|d| d.to_string_lossy().into_owned()).unwrap_or_default().into_bytes()).chain([0]).chain(name) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    // In the user's own data folder. The list names the file to write and may hold a cookie, and
    // the name can be worked out from the address: in a shared /tmp another user could make the
    // folder first, with a list of their own in it.
    default_data_dir().join("get").join(format!("{h:016x}"))
}

/// Hold this for as long as the service runs: a second `reidm daemon` for the same data folder
/// would otherwise load the same `downloads.json`, and the two would overwrite each other's
/// changes.
fn single_instance(data: &std::path::Path) -> Result<std::fs::File> {
    let path = data.join("daemon.lock");
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).with_context(|| format!("cannot create {}", path.display()))?;
    // A service that was just asked to stop may still be flushing its list; a window opened
    // right after (Quit, then reopen) starts one, and that one must wait instead of exiting at
    // once and leaving the window without a service.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(std::fs::TryLockError::WouldBlock) => bail!(
                "reIDM's service is already running for {} (it holds {}). Use that one, or stop it first.",
                data.display(),
                path.display()
            ),
            Err(std::fs::TryLockError::Error(e)) => return Err(e).with_context(|| format!("cannot lock {}", path.display())),
        }
    }
}

/// Resolves when the system asks the service to stop (logout, `systemctl stop`, `kill`).
async fn terminated() {
    #[cfg(unix)]
    {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
            return;
        }
    }
    #[cfg(windows)]
    if let Ok(()) = session_end::told().await {
        return;
    }
    std::future::pending::<()>().await
}

/// Hearing that the user signs out, or the computer shuts down. Windows says so to windows only,
/// and just ends a program that has none: three such ends soon after a start looked like three
/// crashes, and the downloads were then left paused.
#[cfg(windows)]
mod session_end {
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG, WM_ENDSESSION, WNDCLASSW};

    static TELL: Mutex<Option<oneshot::Sender<()>>> = Mutex::new(None);

    /// Resolves when the session ends; an error when no window could be made to hear it.
    pub fn told() -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        *TELL.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        std::thread::spawn(|| {
            listen();
            TELL.lock().unwrap_or_else(|p| p.into_inner()).take();
        });
        rx
    }

    fn listen() {
        let class: Vec<u16> = "reIDM service\0".encode_utf16().collect();
        // SAFETY: plain window calls on this thread, which then runs the window's messages; the
        // class name outlives them, and everything not set is zero, which each call allows.
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(hear), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            if RegisterClassW(&wc) == 0 {
                return;
            }
            // Never shown. Not a message-only window: those aren't told.
            let w = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
            if w.is_null() {
                return;
            }
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&m);
            }
        }
    }

    unsafe extern "system" fn hear(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_ENDSESSION && wp != 0 {
            if let Some(tx) = TELL.lock().unwrap_or_else(|p| p.into_inner()).take() {
                let _ = tx.send(());
                // The program is ended once this returns: the list has to be saved by then, and
                // the program ends by itself when it is. Windows waits five seconds.
                std::thread::sleep(std::time::Duration::from_millis(4500));
            }
            return 0;
        }
        // SAFETY: the arguments are those Windows gave.
        unsafe { DefWindowProcW(w, msg, wp, lp) }
    }
}

async fn run_daemon(connections: usize, dir: Option<PathBuf>) -> Result<()> {
    reidm_core::raise_open_files();
    let data = default_data_dir();
    std::fs::create_dir_all(&data).with_context(|| format!("cannot create reIDM's data folder {}", data.display()))?;
    let _lock = single_instance(&data)?;

    // The API port before anything else: a service without it is invisible to the window and
    // the extension, which would wait for it forever, so losing it is fatal.
    let ui_port = web::ui_port();
    let ui = tokio::net::TcpListener::bind(("127.0.0.1", ui_port)).await.with_context(|| {
        format!("cannot serve reIDM's API on 127.0.0.1:{ui_port}: another program is using that port. Close it, then start reIDM again")
    })?;

    let mgr = Manager::open(&data, dir.unwrap_or_else(default_download_dir), connections)?;
    let _ = std::fs::remove_file(data.join(web::NOT_UNTIL_OPENED));
    // Playlists with addresses of the last run.
    let _ = std::fs::remove_dir_all(data.join("play"));
    mgr.carry_on();
    mgr.spawn_scheduler();
    // Finished torrents go on sharing where they left off.
    {
        let m = mgr.clone();
        tokio::spawn(async move { m.resume_seeding().await });
    }
    // Keep browser integration current: a fresh copy of the extension for "Load unpacked",
    // and the native host the extension uses to start reIDM. Both are idempotent and only
    // write what changed, so doing it at every start is what keeps them right after an
    // update or a move.
    let other_extensions = mgr.settings().other_extensions;
    // A portable copy leaves nothing behind on the computer it runs on: no browser helpers
    // registered (`reidm install-host` still does it when asked).
    let portable = reidm_core::portable_dir().is_some();
    std::thread::spawn(move || {
        match install::stage_extension() {
            Ok((dir, true)) => tracing::info!("browser extension updated in {}", dir.display()),
            Ok(_) => {}
            Err(e) => tracing::debug!("browser extension not staged: {e:#}"),
        }
        if portable {
            tracing::info!("portable copy: browser helpers are not registered");
            return;
        }
        match install::ensure_reidm_host() {
            Ok(changes) => {
                for c in changes {
                    tracing::info!("native host: {c}");
                }
            }
            Err(e) => tracing::debug!("native host not registered: {e:#}"),
        }
        install::log_changes(install::ensure_other_hosts(other_extensions));
    });

    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let stop = std::sync::Arc::new(stop);
    let app = web::App::new(mgr.clone(), ui_port, stop.clone());
    // A server or container is set up from its environment: remote control on, its port and
    // password (kept only as a hash), as Options would.
    apply_remote_env(&mgr);
    // aria2 RPC, Click'n'Load and remote control, when the settings have them on.
    {
        let listeners = app.listeners();
        tokio::spawn(async move { listeners.apply().await });
    }
    // Keep the computer awake while downloads run, and do the when-done action; *exit* stops
    // the service the way the window's Quit does, after telling the window.
    let exit_app = app.clone();
    mgr.spawn_power(
        std::sync::Arc::new(reidm_core::power::SystemInhibitor),
        std::sync::Arc::new(reidm_core::power::SystemPower),
        std::sync::Arc::new(move || exit_app.begin_exit()),
    );
    let mut web = tokio::spawn(web::serve(ui, app));
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminated() => {}
        _ = stopped.wait_for(|s| *s) => {}
        // Asked to stop, the API may be done before the branch above has its turn: no failure, and
        // the list still has to be saved.
        r = &mut web => if !*stop.borrow() { bail!("reIDM's API stopped: {}", r.map_err(anyhow::Error::from).and_then(|r| r).err().map(|e| format!("{e:#}")).unwrap_or_default()) },
    }
    tracing::info!("shutting down");
    // Stop serving and take the token file away; downloads carry on from their last checkpoint
    // at the next start (see `Manager::carry_on`).
    let _ = stop.send(true);
    if !web.is_finished() {
        let _ = tokio::time::timeout(Duration::from_secs(3), web).await;
    }
    // The list is written a moment after each change; make sure the last ones are on disk.
    if !tokio::task::spawn_blocking(move || mgr.flush()).await.unwrap_or(false) {
        tracing::error!("could not save the download list before stopping; the most recent changes may be lost");
    }
    Ok(())
}

/// `REIDM_REMOTE=on|off`, `REIDM_REMOTE_PORT`, `REIDM_REMOTE_PASSWORD`: remote control for a
/// machine without a window (a server, a container), set at each start.
fn apply_remote_env(mgr: &reidm_core::Manager) {
    let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut patch = reidm_core::SettingsPatch::default();
    match var("REIDM_REMOTE").as_deref() {
        Some("on" | "1" | "true" | "yes") => patch.remote_access = Some(true),
        Some("off" | "0" | "false" | "no") => patch.remote_access = Some(false),
        Some(other) => tracing::warn!("REIDM_REMOTE={other:?}: use on or off"),
        None => {}
    }
    if let Some(p) = var("REIDM_REMOTE_PORT") {
        match p.parse::<u16>() {
            Ok(p) => patch.remote_port = Some(p),
            Err(_) => tracing::warn!("REIDM_REMOTE_PORT={p:?} is not a port"),
        }
    }
    if let Some(pw) = var("REIDM_REMOTE_PASSWORD") {
        // Only when it changed: hashing it afresh at every start would sign every device out.
        let current = mgr.settings().remote_password_hash;
        if current.is_empty() || !remote::check_password(&current, &pw) {
            if pw.chars().count() < 8 {
                tracing::warn!("REIDM_REMOTE_PASSWORD is shorter than 8 characters; not used");
            } else {
                patch.remote_password_hash = Some(remote::hash_password(&pw));
            }
        }
    }
    if let Err(e) = mgr.update_settings(patch) {
        tracing::warn!("remote control from the environment: {e:#}");
    }
}

/// Stderr always. The daemon also keeps a small log beside its data, where a hang or a failed
/// download can be looked at afterwards — started from the window or a login item, it has no
/// terminal to print to.
fn init_logging(daemon: bool) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "reidm=info,reidm_core=info,librqbit=warn,librqbit_dht=warn,librqbit_tracker_comms=warn".into());
    if !daemon {
        // Never stdout: it is the command's own output, and for `reidm mcp` the protocol itself.
        tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
        return;
    }
    let path = default_data_dir().join("reidm.log");
    let log = logfile::LogFile::new(path);
    let stderr = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    let file = tracing_subscriber::fmt::layer().with_writer(log).with_ansi(false);
    tracing_subscriber::registry().with(filter).with(stderr).with(file).init();
}

/// On a thread of its own, for its stack: Windows gives a program's first thread 1 MiB, where Linux and
/// macOS give 8, and a build that isn't optimised needs more than that before it has done anything.
fn main() -> Result<()> {
    let all = std::thread::Builder::new().name("main".into()).stack_size(8 << 20).spawn(run).context("cannot start a thread")?;
    all.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[tokio::main]
async fn run() -> Result<()> {
    let cli = Cli::parse();
    init_logging(matches!(&cli.cmd, Cmd::Daemon { .. }));
    match cli.cmd {
        Cmd::Daemon { connections, dir } => run_daemon(connections, dir).await?,
        Cmd::Get { url, connections, dir, output, referer, cookie } => {
            let data = get_data_dir(&url, dir.as_deref(), output.as_deref());
            std::fs::create_dir_all(&data).with_context(|| format!("cannot create {}", data.display()))?;
            // A second `get` for the same address and name would share this folder's list and
            // part file; the first to finish deletes the folder from under the other.
            let lock_path = data.join("get.lock");
            let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).with_context(|| format!("cannot create {}", lock_path.display()))?;
            match lock.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => bail!("another `reidm get` is already downloading this address (it holds {}); wait for it to finish", lock_path.display()),
                Err(std::fs::TryLockError::Error(e)) => return Err(e).with_context(|| format!("cannot lock {}", lock_path.display())),
            }
            let mgr = Manager::open(&data, dir.clone().unwrap_or_else(default_download_dir), connections)?;
            let id = mgr.add(Request { url, filename: output, referer, cookie, dir, ..Default::default() })?;
            loop {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let it = mgr.get(id).context("download vanished")?;
                match &it.status {
                    Status::Done => {
                        eprintln!("\rdone: {}                                   ", it.path.display());
                        // Its list is only there to resume an interrupted run. The lock goes
                        // after the manager has saved, before the folder is removed.
                        drop(mgr);
                        drop(lock);
                        let _ = std::fs::remove_dir_all(&data);
                        break;
                    }
                    Status::Failed(e) => bail!("failed: {e}"),
                    Status::Paused => bail!("paused"),
                    _ if it.note.is_some() => eprint!("\r{}   ", it.note.unwrap_or_default()),
                    _ => {
                        let pct = it.size.filter(|s| *s > 0).map(|s| it.downloaded * 100 / s);
                        eprint!("\r{} / {} {}", human(it.downloaded), it.size.map(human).unwrap_or("?".into()), pct.map(|p| format!("({p}%)")).unwrap_or_default());
                    }
                }
            }
        }
        Cmd::Add { checksum: Some(_), video: Some(_), .. } => bail!("--checksum is for files; a video's file is made by yt-dlp, and has no published checksum to check"),
        Cmd::Add { urls, referer, output, later, queue, video: None, checksum, mirror, if_exists, .. } if checksum.is_some() || !mirror.is_empty() => {
            let queue = queue_number(queue.as_deref()).await?;
            let [url] = urls.as_slice() else { bail!("--checksum and --mirror make sense for a single address only") };
            let sum = checksum.map(|s| reidm_core::Checksum::parse(&s)).transpose()?;
            let body = serde_json::json!({ "url": url, "referer": referer, "filename": output, "later": later, "queue": queue, "checksum": sum, "mirrors": mirror, "if_exists": if_exists });
            let v = api_post("/api/downloads", body).await?;
            report_batch(&serde_json::json!({ "results": [{ "url": url, "outcome": v["outcome"] }] }));
        }
        Cmd::WhenDone { action } => {
            let v: serde_json::Value = match action {
                None => serde_json::from_str(&api_get("/api/when-done").await?)?,
                Some(a) => {
                    let Some(a) = reidm_core::WhenDone::from_name(&a) else { bail!("use none, exit, sleep, hibernate or shutdown") };
                    api_post("/api/when-done", serde_json::json!({ "action": a })).await?
                }
            };
            let action = v["action"].as_str().unwrap_or("none");
            match v["fires_at"].as_u64() {
                _ if action == "none" => println!("when everything is done: nothing"),
                Some(t) => println!("when everything is done: {action}, in {}s (cancel with `reidm when-done none`)", t.saturating_sub(unix_now())),
                None => println!("when everything is done: {action}"),
            }
        }
        Cmd::Add { urls, referer, output, later, queue, video, of_video, .. } if video.is_some() || of_video.any() => {
            let (format, urls) = format_and_pages(video.unwrap_or_default(), urls)?;
            let mut more = of_video.media()?;
            let queue = queue_number(queue.as_deref()).await?;
            if output.is_some() && urls.len() > 1 {
                bail!("--output only makes sense for a single URL");
            }
            let media = match format.as_str() {
                "" if more.is_empty() => serde_json::json!(true),
                "" => more.into(),
                f if reidm_core::valid_format(f) => {
                    more.insert("format".into(), f.into());
                    more.into()
                }
                f => bail!("not a yt-dlp format selector: {f:?}"),
            };
            let mut results = Vec::new();
            for url in urls {
                // Without --output, yt-dlp names the file after the video's title.
                let body = serde_json::json!({ "url": url, "referer": referer, "filename": output, "later": later, "queue": queue, "media": media });
                results.push(match api_post("/api/downloads", body).await {
                    Ok(v) => serde_json::json!({ "url": url, "outcome": v["outcome"] }),
                    Err(e) => serde_json::json!({ "url": url, "error": format!("{e:#}") }),
                });
            }
            report_batch(&serde_json::json!({ "results": results }));
        }
        Cmd::Add { urls, referer, output, later, queue, no_video, if_exists, .. } => {
            let queue = queue_number(queue.as_deref()).await?;
            if output.is_some() && urls.len() > 1 {
                bail!("--output only makes sense for a single URL");
            }
            // `.torrent` files on this disk go to the service whole; the rest are addresses.
            let (files, urls): (Vec<String>, Vec<String>) = urls.into_iter().partition(|u| u.to_ascii_lowercase().ends_with(".torrent") && std::path::Path::new(u).is_file());
            let mut results = Vec::new();
            for f in files {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&f).with_context(|| format!("cannot read {f}"))?);
                let body = serde_json::json!({ "url": "", "later": later || queue.is_some(), "queue": queue, "torrent": { "data": data } });
                results.push(match api_post("/api/downloads", body).await {
                    Ok(v) => serde_json::json!({ "url": f, "outcome": v["outcome"] }),
                    Err(e) => serde_json::json!({ "url": f, "error": format!("{e:#}") }),
                });
            }
            if urls.is_empty() {
                report_batch(&serde_json::json!({ "results": results }));
                return Ok(());
            }
            // `referer` applies to the whole batch; `output` (a file name) is only meaningful
            // for one URL.
            let mut body = serde_json::json!({ "urls": urls, "later": later, "queue": queue, "if_exists": if_exists });
            if let Some(r) = referer {
                body["referer"] = serde_json::Value::String(r);
            }
            if let Some(o) = output {
                body["filename"] = serde_json::Value::String(o);
            }
            if no_video {
                body["media"] = false.into();
            }
            let mut v = api_post("/api/downloads/batch", body).await?;
            if let Some(r) = v["results"].as_array_mut() {
                r.extend(results);
            }
            report_batch(&v);
        }
        Cmd::Batch { pattern, from, to, width, dry_run, later } => {
            use reidm_core::lists::{expand_pattern, Sequence};
            let seq = match (from.parse::<u64>(), to.parse::<u64>()) {
                (Ok(from), Ok(to)) => Sequence::Numbers { from, to, width },
                _ => {
                    let one = |s: &str| {
                        let mut c = s.chars();
                        match (c.next(), c.next()) {
                            (Some(ch), None) => Ok(ch),
                            _ => Err(anyhow::anyhow!("{s:?} is neither a number nor a single letter")),
                        }
                    };
                    Sequence::Letters { from: one(&from)?, to: one(&to)? }
                }
            };
            let urls = expand_pattern(&pattern, &seq)?;
            if dry_run {
                for u in &urls {
                    println!("{u}");
                }
                return Ok(());
            }
            println!("queueing {} URL(s)", urls.len());
            let v = api_post("/api/downloads/batch", serde_json::json!({ "urls": urls, "later": later })).await?;
            report_batch(&v);
        }
        Cmd::Import { file, dir, later } => {
            let text = read_input(&file)?;
            // A whole list from `reidm export --full`.
            if let Ok(list) = serde_json::from_str::<reidm_core::listfile::ListFile>(&text) {
                let v = api_post("/api/import", serde_json::to_value(&list)?).await?;
                let r: reidm_core::listfile::ImportReport = serde_json::from_value(v)?;
                println!("{} finished, {} paused to download, {} already in the list", r.finished, r.paused, r.already);
                for f in &r.failed {
                    eprintln!("not imported: {f}");
                }
                return Ok(());
            }
            if reidm_core::metalink::is_metalink(&text) {
                let v = api_post("/api/metalink", serde_json::json!({ "data": text, "dir": dir, "later": later })).await?;
                report_batch(&v);
                return Ok(());
            }
            let urls = reidm_core::grabber::parse_url_list(&text);
            if urls.is_empty() {
                bail!("no http(s) URLs found in {file}");
            }
            println!("importing {} URL(s)", urls.len());
            let mut body = serde_json::json!({ "urls": urls, "later": later });
            if let Some(d) = dir {
                body["dir"] = serde_json::Value::String(d.to_string_lossy().into_owned());
            }
            let v = api_post("/api/downloads/batch", body).await?;
            report_batch(&v);
        }
        Cmd::Export { file, full, with_passwords } => {
            let text = match api_get(&format!("/api/export?format={}&passwords={with_passwords}", if full { "reidm" } else { "urls" })).await {
                Ok(t) if full => serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(&t)?)? + "\n",
                Ok(t) => t,
                // No daemon: read the list straight from disk. Any other failure (a refused
                // token, a full disk) is reported rather than papered over.
                Err(e) if !unreachable(&e) => return Err(e),
                Err(_) if full => bail!("reIDM isn't running: start it (reidm daemon) to export the whole list"),
                Err(_) => {
                    let path = default_data_dir().join("downloads.json");
                    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).with_context(|| format!("no downloads yet ({})", path.display()))?)?;
                    let urls: Vec<String> = v["items"].as_object().into_iter().flatten().filter_map(|(_, it)| it["request"]["url"].as_str().map(str::to_string)).collect();
                    web::plain_list(urls, with_passwords)
                }
            };
            if text.starts_with("# without the password") || text.contains("\n  \"passwords_left_out\"") {
                eprintln!("the passwords in addresses are left out; --with-passwords keeps them");
            }
            match file.as_str() {
                "-" => print!("{text}"),
                f => {
                    std::fs::write(f, &text)?;
                    println!("wrote {f}");
                }
            }
        }
        Cmd::Backup { file, unfinished } => {
            let path = std::path::absolute(&file)?;
            // However long the unfinished data takes to copy.
            let text = api_call(reqwest::Method::POST, "/api/backup", Some(serde_json::json!({ "path": path, "unfinished": unfinished })), Duration::from_secs(6 * 3600)).await?;
            let r: reidm_core::backup::BackupReport = serde_json::from_str(&text)?;
            println!("wrote {}: {} download(s), the data of {} unfinished", path.display(), r.downloads, r.parts);
            if r.passwords_left_out > 0 {
                eprintln!("the password in {} address(es) is left out", r.passwords_left_out);
            }
        }
        Cmd::Restore { file, list_only } => {
            let path = std::path::absolute(&file)?;
            let text = api_call(reqwest::Method::POST, "/api/restore", Some(serde_json::json!({ "path": path, "options": !list_only })), Duration::from_secs(6 * 3600)).await?;
            let r: reidm_core::backup::RestoreReport = serde_json::from_str(&text)?;
            println!("{} finished, {} paused to download ({} with what they had), {} already in the list", r.list.finished, r.list.paused, r.carried_on, r.list.already);
            for f in &r.list.failed {
                eprintln!("not restored: {f}");
            }
        }
        Cmd::Limit { rate } => {
            let body = match rate.as_deref().map(str::trim) {
                None => {
                    let s: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
                    let on = s["limit_enabled"].as_bool().unwrap_or(false);
                    let r = s["speed_limit"].as_u64().unwrap_or(0);
                    if on && r > 0 {
                        println!("speed limit: {}/s", human(r));
                    } else {
                        println!("speed limit: off{}", if r > 0 { format!(" (set to {}/s when on)", human(r)) } else { String::new() });
                    }
                    return Ok(());
                }
                Some("off") => serde_json::json!({ "limit_enabled": false }),
                Some("on") => serde_json::json!({ "limit_enabled": true }),
                Some(r) => serde_json::json!({ "limit_enabled": true, "speed_limit": parse_rate(r)? }),
            };
            api_post_empty("/api/settings", body).await?;
            println!("ok");
        }
        Cmd::Mcp => mcp::run().await?,
        Cmd::Remote { action, port } => {
            match action.as_deref() {
                None => {}
                Some("on") => api_post_empty("/api/settings", serde_json::json!({ "remote_access": true, "remote_port": port })).await?,
                Some("off") => api_post_empty("/api/settings", serde_json::json!({ "remote_access": false })).await?,
                Some("password") => {
                    let pw = ask_secret("REIDM_REMOTE_PASSWORD", "New password (at least 8 characters)")?;
                    api_post_empty("/api/settings", serde_json::json!({ "remote_password": pw })).await?;
                    println!("password set; devices signed in before must sign in again");
                }
                Some(other) => bail!("use `reidm remote`, `reidm remote on [--port N]`, `reidm remote off` or `reidm remote password`, not {other:?}"),
            }
            let s: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
            let st: serde_json::Value = serde_json::from_str(&api_get("/api/status").await?)?;
            let r = &st["listeners"]["remote"];
            if s["remote_access"] != true {
                println!("remote control: off (`reidm remote password`, then `reidm remote on`)");
            } else if let Some(e) = r["error"].as_str() {
                println!("remote control: on, but not answering: {e}");
            } else {
                println!("remote control: on; open on a phone or computer on this network:");
                for a in r["addresses"].as_array().into_iter().flatten() {
                    println!("  {}", a.as_str().unwrap_or(""));
                }
            }
        }
        Cmd::Model { model, include, folder, lm_studio, endpoint, list, later } => {
            // A gated model's token comes from the environment, never the command line, where
            // other users can read it.
            let token = std::env::var("HF_TOKEN").ok().or_else(|| std::env::var("HUGGING_FACE_HUB_TOKEN").ok());
            let endpoint = endpoint.or_else(|| std::env::var("HF_ENDPOINT").ok());
            let body = serde_json::json!({ "model": model, "include": include, "folder": folder, "lm_studio": lm_studio, "endpoint": endpoint, "token": token, "later": later, "list": list });
            let v = api_post("/api/models/huggingface", body).await?;
            if list {
                println!("{} ({})", v["model"].as_str().unwrap_or(""), v["revision"].as_str().unwrap_or(""));
                for f in v["files"].as_array().into_iter().flatten() {
                    println!("  {} {:>10}  {}", if f["picked"] == true { "*" } else { " " }, human(f["size"].as_u64().unwrap_or(0)), f["path"].as_str().unwrap_or(""));
                }
                println!("(* = what `reidm model {model}` downloads; --include picks others)");
            } else {
                report_batch(&v);
            }
        }
        Cmd::Certificate { action, target, fingerprint } => certificate_command(&action, target.as_deref(), fingerprint.as_deref()).await?,
        Cmd::ArchivePasswords { action } => archive_passwords_command(&action).await?,
        Cmd::Options { name, value } => options_command(name.as_deref(), &value).await?,
        Cmd::Extract { id, password, remember } => {
            let body = if password { serde_json::json!({ "password": ask_secret("REIDM_ARCHIVE_PASSWORD", "archive password")?, "remember": remember }) } else { serde_json::json!({}) };
            api_post_empty(&format!("/api/downloads/{id}/extract"), body).await?;
            // It runs in the service; wait for it here, as a command is expected to.
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let d: serde_json::Value = serde_json::from_str(&api_get(&format!("/api/downloads/{id}")).await?)?;
                match d["extracted"]["state"].as_str() {
                    Some("done") => {
                        println!("extracted {} file(s) into {}", d["extracted"]["files"], d["extracted"]["folder"].as_str().unwrap_or_default());
                        break;
                    }
                    Some("failed") => bail!("{}", d["extracted"]["error"].as_str().unwrap_or("extraction failed")),
                    _ => {}
                }
            }
        }
        Cmd::Hosts { action, host } => match (action.as_deref(), host) {
            (None, _) => {
                let v: serde_json::Value = serde_json::from_str(&api_get("/api/hosts").await?)?;
                let hosts = v["hosts"].as_array().cloned().unwrap_or_default();
                if hosts.is_empty() {
                    println!("no server has refused extra connections lately");
                }
                for h in hosts {
                    let days = unix_now().saturating_sub(h["learnt"].as_u64().unwrap_or(0)) / 86_400;
                    println!("{:40} {} connection(s), learnt {} day(s) ago", h["host"].as_str().unwrap_or(""), h["connections"], days);
                }
            }
            (Some("forget"), Some(h)) => {
                let v: serde_json::Value = serde_json::from_str(&api_call(reqwest::Method::DELETE, &format!("/api/hosts?host={}", url::form_urlencoded::byte_serialize(h.as_bytes()).collect::<String>()), None, Duration::from_secs(30)).await?)?;
                println!("forgot {} limit(s)", v["forgotten"]);
            }
            (Some("forget-all"), _) => {
                let v: serde_json::Value = serde_json::from_str(&api_call(reqwest::Method::DELETE, "/api/hosts", None, Duration::from_secs(30)).await?)?;
                println!("forgot {} limit(s)", v["forgotten"]);
            }
            _ => bail!("use `reidm hosts`, `reidm hosts forget <host>` or `reidm hosts forget-all`"),
        },
        Cmd::Aria2 { action, port } => {
            let body = match action.as_deref() {
                None => serde_json::Value::Null,
                Some("on") => serde_json::json!({ "aria2_rpc": true, "aria2_port": port }),
                Some("off") => serde_json::json!({ "aria2_rpc": false }),
                Some("new-secret") => serde_json::json!({ "aria2_secret": web::random_hex(32) }),
                Some(other) => bail!("use `reidm aria2`, `reidm aria2 on [--port N]`, `reidm aria2 off` or `reidm aria2 new-secret`, not {other:?}"),
            };
            if !body.is_null() {
                let body = serde_json::Value::Object(body.as_object().unwrap().iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect());
                api_post_empty("/api/settings", body).await?;
            }
            let s: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
            let st: serde_json::Value = serde_json::from_str(&api_get("/api/status").await?)?;
            let a = &st["listeners"]["aria2"];
            if s["aria2_rpc"] != true {
                println!("aria2 RPC: off (`reidm aria2 on` to turn it on)");
            } else if let Some(e) = a["error"].as_str() {
                println!("aria2 RPC: on, but not answering: {e}");
            } else {
                println!("aria2 RPC: {}", a["address"].as_str().unwrap_or_default());
                println!("secret:    {}", s["aria2_secret"].as_str().unwrap_or_default());
                println!("web pages: {}", if s["aria2_web_pages"] == true { "allowed" } else { "refused (programs and browser add-ons only)" });
            }
        }
        Cmd::ClickNLoad { action } => {
            match action.as_deref() {
                None => {}
                Some("on") => api_post_empty("/api/settings", serde_json::json!({ "click_n_load": true })).await?,
                Some("off") => api_post_empty("/api/settings", serde_json::json!({ "click_n_load": false })).await?,
                Some(other) => bail!("use `reidm click-n-load on` or `reidm click-n-load off`, not {other:?}"),
            }
            let st: serde_json::Value = serde_json::from_str(&api_get("/api/status").await?)?;
            let c = &st["listeners"]["click_n_load"];
            match (c["on"].as_bool(), c["error"].as_str()) {
                (_, Some(e)) => println!("Click'n'Load: on, but not answering: {e}"),
                (Some(true), _) => println!("Click'n'Load: on, port {}; links wait in the window's Links from the browser", cnl::port()),
                _ => println!("Click'n'Load: off"),
            }
        }
        Cmd::Stats { clear } => {
            if clear {
                api_call(reqwest::Method::DELETE, "/api/stats", None, Duration::from_secs(30)).await?;
                println!("statistics cleared");
                return Ok(());
            }
            let v: serde_json::Value = serde_json::from_str(&api_get("/api/stats").await?)?;
            let day = |d: &serde_json::Value| format!("{:>10}  {:>5} file(s){}", human_bytes(d["bytes"].as_u64().unwrap_or(0)), d["files"], if d["failed"].as_u64().unwrap_or(0) > 0 { format!(", {} failed", d["failed"]) } else { String::new() });
            println!("today       {}", day(&v["today"]));
            println!("this month  {}", day(&v["month"]));
            println!("in all      {}", day(&v["total"]));
            println!();
            for d in v["days"].as_array().into_iter().flatten().rev().take(14).collect::<Vec<_>>().into_iter().rev() {
                println!("{}  {}", d["date"].as_str().unwrap_or(""), day(d));
            }
            let hosts = v["hosts"].as_array().cloned().unwrap_or_default();
            if !hosts.is_empty() {
                println!();
                for h in hosts {
                    println!("{:>10}  {}", human_bytes(h["bytes"].as_u64().unwrap_or(0)), h["host"].as_str().unwrap_or(""));
                }
            }
        }
        Cmd::Cookies { mode, sites } => {
            if let Some(m) = mode.as_deref() {
                let m = m.to_ascii_lowercase();
                if !matches!(m.as_str(), "all" | "none" | "only" | "except") {
                    bail!("use all, none, only SITE… or except SITE…");
                }
                if matches!(m.as_str(), "only" | "except") && sites.is_empty() {
                    bail!("which sites? `reidm cookies {m} example.com`");
                }
                api_post_empty("/api/settings", serde_json::json!({ "browser_cookies": { "mode": m, "sites": sites } })).await?;
            }
            let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
            let c = &v["browser_cookies"];
            let sites: Vec<&str> = c["sites"].as_array().into_iter().flatten().filter_map(|s| s.as_str()).collect();
            match c["mode"].as_str().unwrap_or("all") {
                "none" => println!("the browser's cookies: never used"),
                "only" => println!("the browser's cookies: only for {}", sites.join(", ")),
                "except" => println!("the browser's cookies: for every site but {}", sites.join(", ")),
                _ => println!("the browser's cookies: for every site"),
            }
        }
        Cmd::Quota { amount, per } => {
            if let Some(a) = amount.as_deref() {
                let mib = if a.eq_ignore_ascii_case("off") || a == "0" { 0 } else { parse_mib(a)? };
                let per = match per.as_deref().map(str::to_ascii_lowercase).as_deref() {
                    None | Some("day") => "day",
                    Some("month") => "month",
                    Some(p) => bail!("--per day or --per month, not {p:?}"),
                };
                api_post_empty("/api/settings", serde_json::json!({ "data_quota_mib": mib, "data_quota_per": per })).await?;
            }
            let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
            match v["data_quota_mib"].as_u64().unwrap_or(0) {
                0 => println!("no data quota"),
                q => println!("data quota: {} per {}; downloads wait once it is used up", human_bytes(q << 20), v["data_quota_per"].as_str().unwrap_or("day")),
            }
            let st: serde_json::Value = serde_json::from_str(&api_get("/api/status").await?)?;
            if let Some(h) = st["hold"].as_str() {
                println!("downloads are waiting: {h}");
            }
        }
        Cmd::Metered { action } => {
            match action.as_deref() {
                None => {}
                Some("on") => api_post_empty("/api/settings", serde_json::json!({ "pause_when_metered": true })).await?,
                Some("off") => api_post_empty("/api/settings", serde_json::json!({ "pause_when_metered": false })).await?,
                Some(o) => bail!("use on or off, not {o:?}"),
            }
            let v: serde_json::Value = serde_json::from_str(&api_get("/api/settings").await?)?;
            println!("hold downloads on a metered connection: {}", if v["pause_when_metered"].as_bool() == Some(true) { "on" } else { "off" });
            let st: serde_json::Value = serde_json::from_str(&api_get("/api/status").await?)?;
            if let Some(h) = st["hold"].as_str() {
                println!("downloads are waiting: {h}");
            }
        }
        Cmd::Rule { action, number, site, name, dir, category, queue, at } => {
            let new = reidm_core::rules::Rule { site: site.unwrap_or_default(), name: name.unwrap_or_default(), folder: dir, category, queue: None };
            rule_command(action.as_deref().unwrap_or("list"), number, new, queue.as_deref(), at).await?
        }
        Cmd::Category { action, name, types, dir } => category_command(action.as_deref().unwrap_or("list"), name.as_deref(), types.as_deref(), dir).await?,
        Cmd::SignIn { action, site, user } => sign_in_command(action.as_deref().unwrap_or("list"), site.as_deref(), user.as_deref()).await?,
        Cmd::Debrid { action, target } => debrid_command(action.as_deref().unwrap_or("list"), target.as_deref()).await?,
        Cmd::Gallery { url, list, only, later, queue, dir } => {
            let queue = queue_number(queue.as_deref()).await?;
            let indices = only.as_deref().map(parse_numbers).transpose()?;
            let dir = dir.map(|d| if d.is_absolute() { Ok(d) } else { std::env::current_dir().map(|c| c.join(d)) }).transpose()?;
            if list {
                eprintln!("asking gallery-dl (the first time, reIDM fetches it)…");
                let text = api_call(reqwest::Method::POST, "/api/galleries", Some(serde_json::json!({ "url": url, "list": true })), Duration::from_secs(900)).await?;
                let g: serde_json::Value = serde_json::from_str(&text)?;
                println!("{} — {} file(s), into Images/{}", g["title"].as_str().unwrap_or(""), g["files"].as_array().map_or(0, Vec::len), g["folder"].as_str().unwrap_or(""));
                for (i, f) in g["files"].as_array().into_iter().flatten().enumerate() {
                    println!("{:>5}  {}{}", i + 1, f["name"].as_str().unwrap_or(""), if f["video"].as_bool() == Some(true) { "  (video)" } else { "" });
                }
            } else {
                eprintln!("asking gallery-dl for the gallery's files…");
                let body = serde_json::json!({ "url": url, "indices": indices, "later": later, "queue": queue, "dir": dir.map(|d| d.to_string_lossy().into_owned()) });
                let text = api_call(reqwest::Method::POST, "/api/galleries", Some(body), Duration::from_secs(900)).await?;
                let v: serde_json::Value = serde_json::from_str(&text)?;
                println!("{} → Images/{}", v["title"].as_str().unwrap_or(""), v["folder"].as_str().unwrap_or(""));
                report_batch(&v);
            }
        }
        Cmd::Feed { action, args, name, include, exclude, every, queue, dir, take_existing, off, on } => {
            feed_command(action.as_deref().unwrap_or("list"), &args, FeedEdit { name, include, exclude, every, queue, dir, take_existing, off, on }).await?
        }
        Cmd::Queue { action, args, start, stop, days, limit, at_once } => queue_command(action.as_deref().unwrap_or("list"), &args, QueueEdit { start, stop, days, limit, at_once }).await?,
        Cmd::Headers { id, action, name } => {
            let path = format!("/api/downloads/{id}/headers");
            let list = || async { anyhow::Ok(serde_json::from_str::<Vec<reidm_core::headers::Shown>>(&api_get(&path).await?)?) };
            match action.as_str() {
                "list" | "ls" => {
                    for h in list().await? {
                        println!("{}: {}", h.name, h.value.as_deref().unwrap_or("(secret)"));
                    }
                }
                // Never as arguments: other users can read a command line.
                "set" => {
                    let text = read_input("-")?;
                    api_post_empty(&path, serde_json::json!({ "paste": text })).await?;
                    println!("#{id}: set");
                }
                "remove" | "rm" => {
                    let name = name.context("which one? reidm headers ID remove NAME")?;
                    let (mut all, had) = (list().await?, name.to_ascii_lowercase());
                    let n = all.len();
                    all.retain(|h| h.name.to_ascii_lowercase() != had);
                    if all.len() == n {
                        bail!("#{id} is not asked with {name}; `reidm headers {id}` lists what it is");
                    }
                    api_post_empty(&path, serde_json::json!({ "headers": all })).await?;
                    println!("#{id}: {name} removed");
                }
                other => bail!("{other:?}: use list, set or remove"),
            }
        }
        Cmd::Refresh { id, url } => {
            api_post_empty(&format!("/api/downloads/{id}/refresh"), serde_json::json!({ "url": url })).await?;
            println!("download #{id} continues from {url}");
        }
        Cmd::Move { ids, to } => {
            let dir = std::path::absolute(&to)?;
            let v = api_post("/api/downloads/bulk", serde_json::json!({ "ids": ids, "action": "relocate", "dir": dir })).await?;
            let mut failed = 0;
            for r in v["results"].as_array().into_iter().flatten() {
                let (id, mut error) = (r["id"].as_u64().unwrap_or(0), r["error"].as_str().map(String::from));
                // To another drive it is copied in the background: wait for it here.
                while error.is_none() {
                    let d: serde_json::Value = serde_json::from_str(&api_get(&format!("/api/downloads/{id}")).await?)?;
                    match d["moving"]["state"].as_str() {
                        Some("running") => tokio::time::sleep(Duration::from_millis(300)).await,
                        Some(_) => error = Some(d["moving"]["error"].as_str().unwrap_or("not moved").to_string()),
                        None => {
                            println!("download #{id}: {}", d["path"].as_str().unwrap_or_default());
                            break;
                        }
                    }
                }
                if let Some(e) = error {
                    eprintln!("download #{id}: {e}");
                    failed += 1;
                }
            }
            if failed > 0 {
                bail!("{failed} of {} not moved", ids.len());
            }
        }
        Cmd::Restart { id } => {
            api_post_empty(&format!("/api/downloads/{id}/restart"), serde_json::json!({})).await?;
            println!("download #{id} restarted");
        }
        Cmd::Extension => {
            let (dir, _) = install::stage_extension()?;
            println!("{}", dir.display());
            eprintln!(
                "Load it once: open chrome://extensions (or edge://, brave://), turn on Developer mode, \
                 choose \"Load unpacked\" and pick the folder above. reIDM keeps that folder up to date."
            );
        }
        Cmd::Grab { url, depth, types, same_host, include, exclude, sizes, export, add } => {
            let mut opts = reidm_core::grabber::Options {
                depth,
                same_host_only: same_host,
                include,
                exclude,
                sizes,
                ..Default::default()
            };
            if let Some(t) = types {
                opts.types = t.split(',').map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
            }
            if opts.types.is_empty() {
                opts.types = reidm_core::grabber::COMMON_TYPES.iter().map(|s| s.to_string()).collect();
            }
            eprintln!("scanning {url} …");
            let files = reidm_core::grabber::grab_through(&url, &opts, &reidm_core::saved_settings(&default_data_dir()).proxy).await?;
            if files.is_empty() {
                println!("no downloadable files found");
                return Ok(());
            }
            match export.as_deref() {
                Some("-") | None => {
                    for f in &files {
                        match f.size {
                            Some(sz) => println!("{:>12}  {}", human(sz), f.url),
                            None => println!("{:>12}  {}", "-", f.url),
                        }
                    }
                }
                Some(path) => {
                    let urls: Vec<String> = files.iter().map(|f| f.url.clone()).collect();
                    std::fs::write(path, reidm_core::grabber::url_list_text(&urls))?;
                    println!("wrote {} URL(s) to {path}", urls.len());
                }
            }
            if add {
                let urls: Vec<String> = files.iter().map(|f| f.url.clone()).collect();
                println!("queueing {} file(s)…", urls.len());
                let v = api_post("/api/downloads/batch", serde_json::json!({ "urls": urls })).await?;
                report_batch(&v);
            }
        }
        Cmd::Folder { url, depth, add, dir, later, queue } => {
            let queue = queue_number(queue.as_deref()).await?;
            eprintln!("looking into {url} …");
            let v = api_call(reqwest::Method::POST, "/api/folder", Some(serde_json::json!({ "url": url, "depth": depth })), Duration::from_secs(300)).await?;
            let f: reidm_core::listing::FolderFiles = serde_json::from_str(&v).context("decoding the daemon's reply")?;
            for x in &f.files {
                println!("{:>12}  {}/{}", x.size.map_or("-".into(), human), x.folder, x.filename);
            }
            eprintln!("{} file(s) in {} folder(s)", f.files.len(), f.folders);
            if f.skipped > 0 {
                eprintln!("{} folder(s) could not be read, or show a page of their own", f.skipped);
            }
            if let Some(why) = &f.stopped {
                eprintln!("these are not all of them: {why}");
            }
            if add && !f.files.is_empty() {
                let items: Vec<serde_json::Value> = f.files.iter().map(|x| serde_json::json!({ "url": x.url, "folder": x.folder, "filename": x.filename })).collect();
                // Where this command was given, not where the service runs.
                let dir = dir.map(std::path::absolute).transpose()?;
                report_batch(&api_post("/api/downloads/batch", serde_json::json!({ "items": items, "dir": dir, "later": later, "queue": queue })).await?);
            }
        }
        Cmd::List => {
            let items: Vec<serde_json::Value> = match api_get("/api/downloads").await {
                Ok(text) => serde_json::from_str(&text).context("decoding the daemon's list")?,
                // No daemon: the list as it was last saved.
                Err(e) if unreachable(&e) => {
                    let path = default_data_dir().join("downloads.json");
                    let Ok(bytes) = std::fs::read(&path) else {
                        println!("no downloads");
                        return Ok(());
                    };
                    let v: serde_json::Value = serde_json::from_slice(&bytes).with_context(|| format!("{} is not a download list", path.display()))?;
                    v["items"].as_object().into_iter().flatten().map(|(_, it)| it.clone()).collect()
                }
                Err(e) => return Err(e),
            };
            print_list(items);
        }
        Cmd::Pause { id } => {
            api_post_empty(&format!("/api/downloads/{id}/pause"), serde_json::json!({})).await?;
            println!("download #{id} paused");
        }
        Cmd::Keep { id } => {
            api_post_empty(&format!("/api/downloads/{id}/keep"), serde_json::json!({})).await?;
            println!("download #{id}: the recording ends here and is being finished");
        }
        Cmd::Resume { id } => {
            api_post_empty(&format!("/api/downloads/{id}/resume"), serde_json::json!({})).await?;
            println!("download #{id} resumed");
        }
        Cmd::Rm { id, purge, for_good } => {
            api_call(reqwest::Method::DELETE, &format!("/api/downloads/{id}?purge={purge}&for_good={for_good}"), None, Duration::from_secs(60)).await?;
            println!("download #{id} removed{}", match (purge, for_good) {
                (true, true) => ", and its file deleted",
                (true, false) => ", and its file moved to the Trash",
                _ => "",
            });
        }
        Cmd::Ui => {
            let up = || std::net::TcpStream::connect_timeout(&format!("127.0.0.1:{}", web::ui_port()).parse().unwrap(), Duration::from_millis(300)).is_ok();
            if !up() {
                launch::spawn_daemon()?;
                for _ in 0..40 {
                    if up() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            let v = api_post("/api/page-ticket", serde_json::json!({})).await?;
            let url = format!("http://127.0.0.1:{}/#{}", web::ui_port(), v["ticket"].as_str().unwrap_or_default());
            println!("opening {url}\nThe address works once, for two minutes.");
            launch::open_url(&url);
        }
        Cmd::Tools { update } => {
            if update {
                api_post("/api/tools/update", serde_json::json!({})).await?;
                println!("getting the newest versions…");
            }
            let tools = loop {
                let v: serde_json::Value = serde_json::from_str(&api_call(reqwest::Method::GET, "/api/tools", None, Duration::from_secs(150)).await?)?;
                if !(update && v["updating"] == true) {
                    break v["tools"].as_array().cloned().unwrap_or_default();
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            };
            let mut failed = false;
            for t in &tools {
                let whose = match (t["path"].as_str(), t["own"] == true) {
                    (None, _) => "none yet".to_string(),
                    (Some(p), true) => format!("reIDM's own, {p}"),
                    (Some(p), false) => format!("this computer's, {p}"),
                };
                println!("{:12} {:28} {whose}", t["name"].as_str().unwrap_or(""), t["version"].as_str().unwrap_or("-"));
                if let Some(e) = t["error"].as_str() {
                    failed = true;
                    println!("{:12} {e}", "");
                }
            }
            if update && failed {
                std::process::exit(1);
            }
        }
        Cmd::UpdateCheck => {
            let current = env!("CARGO_PKG_VERSION");
            let token = reidm_core::update::token_from_env();
            match reidm_core::update::check(reidm_core::update::REPO, current, token.as_deref(), &reidm_core::saved_settings(&default_data_dir())) {
                Ok(Some(rel)) => {
                    println!("reIDM {} is available (you have {current}).", rel.version());
                    println!("{}", rel.html_url);
                    if let Some(a) = rel.asset_for(std::env::consts::OS) {
                        println!("your build: {} ({})", a.name, a.browser_download_url);
                    }
                    if !rel.body.trim().is_empty() {
                        println!("\n{}", rel.body.trim());
                    }
                }
                Ok(None) => println!("reIDM {current} is up to date."),
                Err(e) => {
                    eprintln!("could not check for updates: {e:#}");
                    std::process::exit(1);
                }
            }
        }
        Cmd::InstallHost { dir: Some(d), firefox } => install::install_into(&d, firefox)?,
        Cmd::InstallHost { dir: None, .. } => install::install()?,
        Cmd::UninstallHost => install::uninstall()?,
    }
    Ok(())
}

/// `--video`'s format, and the pages. `reidm add --video ADDRESS` reads as if the address were the format.
fn format_and_pages(format: String, mut urls: Vec<String>) -> Result<(String, Vec<String>)> {
    let format = if format.contains("://") {
        urls.insert(0, format);
        String::new()
    } else {
        format
    };
    if urls.is_empty() {
        bail!("give the address of a page with a video");
    }
    Ok((format, urls))
}

#[cfg(test)]
mod tests {
    use super::{format_and_pages, get_data_dir, parse_rate, single_instance, Cli, Cmd};
    use clap::Parser;

    #[test]
    fn checksums_and_when_done_are_read_from_the_command_line() {
        let sum = format!("sha256:{}", "a".repeat(64));
        match Cli::try_parse_from(["reidm", "add", "--checksum", &sum, "https://example.com/f.iso"]).unwrap().cmd {
            Cmd::Add { checksum: Some(c), urls, .. } => {
                assert_eq!(urls, ["https://example.com/f.iso"]);
                assert_eq!(reidm_core::Checksum::parse(&c).unwrap().value, "a".repeat(64));
            }
            _ => panic!("not an add with a checksum"),
        }
        assert!(matches!(Cli::try_parse_from(["reidm", "when-done", "shutdown"]).unwrap().cmd, Cmd::WhenDone { action: Some(a) } if a == "shutdown"));
        assert!(matches!(Cli::try_parse_from(["reidm", "when-done"]).unwrap().cmd, Cmd::WhenDone { action: None }));
    }

    #[test]
    fn a_part_of_a_video_is_asked_for_by_its_times() {
        let read = |args: &[&str]| match Cli::try_parse_from(["reidm", "add", "https://youtu.be/x"].iter().chain(args)) {
            Ok(Cli { cmd: Cmd::Add { of_video, .. }, .. }) => of_video.any().then(|| of_video.media().map(serde_json::Value::from)),
            Ok(_) => panic!("not an add"),
            Err(_) => None,
        };
        assert_eq!(read(&["--from", "80", "--to", "3:05"]).unwrap().unwrap(), serde_json::json!({ "part": { "from": "1:20", "to": "3:05" } }));
        assert_eq!(read(&["--to", "5", "--exact"]).unwrap().unwrap(), serde_json::json!({ "part": { "to": "0:05", "exact": true } }));
        assert_eq!(read(&["--chapters"]).unwrap().unwrap(), serde_json::json!({ "chapters": true }));
        assert_eq!(read(&["--picture"]).unwrap().unwrap(), serde_json::json!({ "quality": "picture" }));
        assert!(read(&["--chapters", "--picture"]).is_none() && read(&["--chapters", "--from", "1"]).is_none());
        assert_eq!(read(&["--name", "{artist} - {title}"]).unwrap().unwrap(), serde_json::json!({ "name": "{artist} - {title}" }));
        assert!(read(&["--name", "../{title}"]).unwrap().is_err() && read(&["--name", "{title}", "-o", "a.mp4"]).is_none());
        assert!(read(&["--from", "3:05", "--to", "80"]).unwrap().is_err() && read(&["--exact"]).unwrap().is_err());
        assert!(read(&[]).is_none() && read(&["--from", "1", "--no-video"]).is_none());
    }

    #[test]
    fn a_videos_address_right_after_the_option_is_not_its_format() {
        let page = "https://example.com/lecture";
        for (args, format, urls) in [
            (vec!["--video", page], "", vec![page]),
            (vec!["--video", page, "https://example.com/2"], "", vec![page, "https://example.com/2"]),
            (vec!["--video", "best/18", page], "best/18", vec![page]),
            (vec![page, "--video"], "", vec![page]),
        ] {
            let Cmd::Add { urls: u, video: Some(v), .. } = Cli::try_parse_from(["reidm", "add"].into_iter().chain(args.iter().copied())).unwrap().cmd else { panic!("{args:?}") };
            assert_eq!(format_and_pages(v, u).unwrap(), (format.to_string(), urls.iter().map(|u| u.to_string()).collect()), "{args:?}");
        }
        assert!(format_and_pages(String::new(), vec![]).is_err());
        assert!(Cli::try_parse_from(["reidm", "add"]).is_err());
    }

    #[test]
    fn a_second_service_for_the_same_folder_is_refused() {
        let d = std::env::temp_dir().join(format!("reidm-lock-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let first = single_instance(&d).unwrap();
        let err = single_instance(&d).unwrap_err().to_string();
        assert!(err.contains("already running"), "{err}");
        drop(first);
        single_instance(&d).expect("free again once the first has stopped");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn get_resumes_in_the_same_folder() {
        let a = get_data_dir("https://x/a.iso", None, None);
        assert_eq!(a, get_data_dir("https://x/a.iso", None, None));
        assert!(a.starts_with(reidm_core::default_data_dir()), "in the user's own folder, not a shared one");
        assert_ne!(a, get_data_dir("https://x/b.iso", None, None));
        assert_ne!(a, get_data_dir("https://x/a.iso", Some(std::path::Path::new("/tmp")), None));
        assert_ne!(a, get_data_dir("https://x/a.iso", None, Some("first.bin")));
        assert_ne!(get_data_dir("https://x/a.iso", None, Some("first.bin")), get_data_dir("https://x/a.iso", None, Some("second.bin")));
    }

    #[test]
    fn rates() {
        assert_eq!(parse_rate("500K").unwrap(), 500 * 1024);
        assert_eq!(parse_rate("2M").unwrap(), 2 * 1024 * 1024);
        assert_eq!(parse_rate("1.5MB").unwrap(), 1_572_864);
        assert_eq!(parse_rate("800kb/s").unwrap(), 800 * 1024);
        assert_eq!(parse_rate("4096").unwrap(), 4096);
        assert_eq!(parse_rate("1.5MiB").unwrap(), 1_572_864);
        assert_eq!(parse_rate("8Mbps").unwrap(), 1024 * 1024, "megabits");
        assert_eq!(parse_rate("8MBps").unwrap(), 8 * 1024 * 1024, "megabytes");
        assert_eq!(parse_rate("500kbps").unwrap(), 500 * 1024 / 8);
        assert!(parse_rate("0").is_err());
        assert!(parse_rate("fast").is_err());
    }
}
