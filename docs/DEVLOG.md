# Development log

Why reIDM is the way it is: each significant change, the reasoning behind it, and what was
considered and rejected. Newest first. Add an entry for every change that involves a decision;
link the PR. Keep entries short — the code and the commit say *what*, this says *why*.

Format: `## YYYY-MM-DD — title (version, PR)`, then **Context**, **Decision**, **Alternatives**,
**Evidence/tests**, and **Follow-ups** where useful.

---

## 2026-12-24 — Proxy scripts on macOS, and who has the keyboard (0.34)

**macOS** runs a proxy script itself (`CFNetworkCopyProxiesForAutoConfigurationScript`), given its text and an address; no JavaScript in
reIDM, as on Windows. The text is fetched with the system's `curl`, directly: the script is what names the proxy. As the HTTP library does on
macOS, the environment comes first. yt-dlp can't run a script on any system, so the answer for the video's page is handed to it
(`sysproxy::by_script`). Linux has nothing that every desktop has to run one with; a JavaScript engine for that alone isn't worth it.

**The keyboard.** `tools/desktop-test.mjs` sends the window into the notification area, brings another program to the front, copies a link, and looks
whose window is in front once reIDM's has come up. Where the system doesn't let the test do that, it says so instead of passing.

## 2026-12-24 — Run for real on Windows and macOS, and another way to draw (0.33)

**What the first run on Windows found:** `reidm.exe` ended at once, in a build that isn't optimised. Windows gives a program's first thread
1 MiB of stack, and `main`, one large `async` function, needs more. Release builds need under 192 KiB (measured on Linux with `ulimit -s`), so no
published version had it. `reidm` now does its work on a thread of its own with 8 MiB. That machine has no OpenGL 2 either, and the window came
up with Direct3D by itself. macOS passed all of its 146 checks the first time.

**Context.** 25 freezes and crashes inside OpenGL drivers in another project's tracker; servers and virtual machines have no OpenGL at all. reIDM could only draw with OpenGL.

**Measured** (Linux x86-64, release profile, one wgpu backend, Xvfb):

| | program | private memory | PSS |
|---|---|---|---|
| OpenGL only (before) | 16.33 MB | 42 MB | 102 MB |
| with wgpu, drawing with OpenGL | 19.53 MB | 37 MB | 97 MB |
| drawing with Vulkan | same | 56 MB | 130 MB |
| Vulkan on the processor (lavapipe) | same | 45 MB | 117 MB |

So 3.2 MB (3.05 MiB) more program, no more memory while OpenGL is used. For Windows (cross-built with MinGW, with Direct3D 12): 11.46 to 14.20 MB, 2.7 MB more. Metal's size is not measured. The Linux packages stay without it.

**Decision.**
- OpenGL stays first. A note (`gui-drawing` in the data folder) is written and flushed before the driver is touched, and deleted after ten seconds of drawing or on a proper close. Found at the next start: next way, which is then `draw_with` in `gui.json`. A freeze can't be noticed from inside, so only a start can judge the one before it.
- A window its user closes within ten seconds in good order is no failure. One that is killed, or cut off by a shutdown, in that time is; the cost is another way to draw.
- Where OpenGL can't begin (no driver), the next way is tried in the same start.
- `--renderer` is that way and no other, and nothing is remembered.
- Third way on Windows: only the adapter that is a processor (WARP). Direct3D alone would also take it when there is no other.
- After the last way comes the first again: never a computer on which reIDM no longer tries.
- `on_exit` ends the trial, since Cmd+Q on a Mac doesn't come back to `main`.
- Linux: cargo feature `vulkan`, to work on this; Mesa's software OpenGL stays the way there.

**Coming up quietly.** winit shows a window with `SW_SHOW` (from the second time on) and `makeKeyAndOrderFront`. Calling the system beside winit was not enough: its `VISIBLE` flag would be wrong, any later change of a flag would hide the window, and telling it runs `ShowWindow(SW_MAXIMIZE)` for a maximised one, which activates. So on Windows and macOS hiding *and* showing are done by `front.rs`, and winit is never told: its flag says "visible" throughout, which is right whenever it matters, and eframe asks the window itself. `SW_SHOWNA` (or `SW_SHOWNOACTIVATE` for a minimised one, which would shrink a maximised one), then topmost and back without activating; `orderFrontRegardless` on a Mac.
The countdown comes this way too: its Cancel has the window's keyboard, so a space typed elsewhere pressed it.

**The desktop test.** `tools/desktop-test.mjs`; CI job `desktop` on windows-2022 and macos-15. On Windows it refuses to run outside CI without `--this-computer`, as there is one registry and one Recycle Bin.

**Seen working on Linux** (feature `vulkan`): a computer without OpenGL (no GLX, no EGL) falls back in the same start and remembers it; a note left behind makes the next start take the next way and say so; Vulkan and software draw the same window as OpenGL.

**Not tested:** anything on a real Windows or Mac. Direct3D, WARP, Metal and `front.rs` are only compiled and linted. The `desktop` job will try the ways to draw; nothing tries the keyboard: by hand, hide reIDM in the tray, type in another program, copy a link with *Watch the clipboard* on, twice, also with the window maximised.

## 2026-12-24 — Recordings, categories, Drive folders, links that work once (0.33)

### Stop and keep
yt-dlp gets SIGINT (its whole group), so ffmpeg writes the end of its file; 15 s, then it is killed. Windows can't ask a program without a console: there it is killed, which costs a live HLS recording (MPEG-TS) its last second at most. The recording is remuxed without re-encoding into the container the name promised; when that fails, or ffmpeg's file is less than half as large, the recording itself is the finished file (`.ts`). The original goes only afterwards. With more than one recorded file the largest is taken and the others are kept as parts: nothing says which belong together. Something paused isn't a recording and is refused.

### A part of a video
Resuming can't be done safely: ffmpeg writes the cut from its beginning each time, cuts fall on key frames, and two halves would have to be joined on a guess. So it is said beforehand instead. The limit: ffmpeg has none (`-readrate` counts play time, not bytes). While a part is fetched, yt-dlp and ffmpeg get a proxy of reIDM's own (`meter.rs`): on 127.0.0.1, for that run only, with a random password that is in a private file and in no command line. HTTPS goes through it as a tunnel. Every byte draws from the same limiters as reIDM's connections. It isn't used when any proxy is set, by reIDM, the environment, Windows or macOS (`scutil --proxy`), since it would go around that one. A live recording still has no limit: it comes at its own pace.

### Categories
Two settings: `categories` (own) and `category_types` (further types for the built-in ones). An extension can be in one of these lists only; they come before the built-in lists, and the service hands out lists without overlap, so the extension needed no change. `Rule.category` names a category rather than its folder, so it follows when the folder moves. Deleting a category that a rule still names is refused; in the window a renamed category takes its rules along. A restored backup adds what isn't there by name; a type that has its place here keeps it. Going back to 0.33 loses nothing but the categories; rules with one then sort by type.

### Google Drive
`https://drive.google.com/embeddedfolderview?id=…` is the page Google gives for embedding a folder: plain HTML, no key, no script, every entry (100 of 100 in a test folder; the ordinary page stops at 50). Google doesn't document it as an interface, so a page that reads differently is refused with a sentence rather than half understood. Tried on a public folder on 2026-12-24: 329 files in 10 folders listed; two documents exported; the plain files answered "Quota exceeded" with 200 and HTML, which is where the fix above comes from. **Not tried: an ordinary file of a Drive folder actually arriving**, because that folder's quota was used up.

### IPv4 and IPv6
hyper-util already races the two (it begins the other kind after 300 ms), so nothing was changed for the web; a test with an IPv6 address that never answers now watches it. FTP and the meter use `dial.rs`: the next address after 250 ms.

### Firefox and links that work once
`POST /ext/look` checks as `/ext/add` with `verify` does and adds nothing. The extension asks it before it pauses Firefox's download. Costs: one more request per download; a server that allows one connection at a time refuses reIDM while Firefox is downloading, so such files now stay with Firefox; and so does a file that arrives within the second the look takes. An older service answers 404, and everything is as before. A link that works exactly twice can still be lost.

## 2026-12-24 — What a full reading of the other trackers found (0.33)

- **Alt+click**: `preventDefault` and the existing `handBack`, for what is known to be a file; in Firefox for any link. A link of an unknown type
  stays Chrome's own *save link*, or Alt+click on a picture would open it. The tab is remembered 15 s, by the tab of the main/sub frame request.
- **Names**: Chrome counts an answer without a name as a name. `suggest({filename: '..'})` is refused and dropped, which leaves the others'
  word. Seen with a second extension in the capture test, both for *another's* name and for an extension's own `download({filename})`;
  returning nothing from the listener is not enough, since Chrome's bindings then answer for it.
- **Crawling**: paces are measured over the time spent in `stream.next()` alone, so neither the limiter nor the disk counts (Mister's trap).
  Never: at 100 KB/s or more, under any speed limit, when it would exceed a learnt connection limit, more than three times. The new answer is
  had before the old one is dropped; any doubt about it (status, range, size, version) keeps the old one and ends the trying.
- **Taking turns**: only after evidence: a refusal while another download of the host is being served. In memory, 30 minutes.
- **AWS-LC**: confirmed with `OPENSSL_ia32cap=0x20000000 reidm --version`, which ended with SIGABRT. librqbit's `rust-tls` means reqwest's
  AWS-LC and a hash crate on it; both are chosen by features, so `crates/torrent-hash` stands in for the hash crate through `[patch.crates-io]`
  (sha1/sha2 of RustCrypto, which were in the tree) and reqwest 0.13 gets `rustls-no-provider` with ring as the program's provider. No fork of
  librqbit. When librqbit is updated: the crate's version must follow, and `cargo tree -i aws-lc-rs` must stay empty.
- **Live**: marked by an empty file `live` in the work folder, so that a kill between two runs is covered. Not done: *Stop and keep* as one press.

## 2026-12-24 — Whole folders, files of one name, headers, a program after each download (0.33)

### A whole folder
- A page is asked for its *direct children* only: same scheme, host and port, one more name after the folder's path, no query. That one rule shuts out Parent Directory, sorting links, icons, `%2e%2e/` and other hosts, and makes a link outside the folder impossible rather than filtered.
- Folders on the server that hold themselves (symlinks) end at the depth limit (10); FTP links are left out altogether.
- FTP: `CWD`, then `MLSD` or else `LIST` without a name, since servers read names with spaces differently.
- Where a file goes is worked out again by the service from `folder` (each part through `sanitize_filename`, `..` refused): the API's caller is not trusted with it.

### A file of that name is there already
- The question never holds up a download: the name is often known only once the server answers, long after a dialog has closed, and downloads come from the browser with nobody at the window. So it always runs under a numbered name, and *Replace* is a rename at the very end, after the checksum. A crash, a failure or a removal in between costs the old file nothing.
- The old file's size and date are kept with the question. If they differ at the end, somebody has worked on it: both stay.
- A finished download whose file was replaced leaves the list: removing it with its file would have deleted the new one.
- *Skip* is not a setting. The browser gives up its copy once reIDM takes a download, so a standing *skip* would lose downloads.
- Left out of backups: a restored file must not be able to turn *replace* on.

### Headers
- Every header reIDM has no field for counts as secret: which of them signs somebody in can't be known (`X-Api-Key`, `X-Auth`). Hidden by `hide_secrets`, dropped with the host (redirects, a new address, mirrors, debrid), never exported.
- A pasted cURL command for another host is refused: its cookies are for that server.
- `Range`, `Host`, `Accept-Encoding`, `If-*` stay reIDM's: the browser's copy of them would splice or pack the file.
- yt-dlp takes only the three it always took; others are refused for videos rather than silently left out.

### A program after each download
- **Who can set it:** the window and whoever has the API's token (`reidm options`). Remote control has its own few routes and no settings; `/ext/*` has none either; aria2's `changeGlobalOption` knows only folder and limits; a backup's options go through an allow-list it isn't on (test in `backup.rs`), and it isn't exported.
- **What an attacker could do with it:**
  - *With the token* (`api-token`, 0600) somebody can now run any program as the user, at the next finished download, again and again. Before, the token gave: writing files anywhere the user may (`dir`), opening finished files (`open`), backups to any path. So it was near enough to code already, and who can read the file runs as the user anyway; but it is a step up, and `reidm mcp` holds the token too (its tools don't offer settings).
  - *A web site* chooses the file's content and most of its name. The name is one argument, begins with an absolute folder (never read as an option) and meets no shell; `.bat`/`.cmd` are refused because Windows runs them through one. The content is the program's to survive: a scanner or player with a hole is reached by every download, without a click. That is said beside the option.
  - *Another user of the computer, or any extension,* can add downloads through `/ext/add` without the token, as before; with a program set, each of those starts it on a file of their choosing.
  - *Another user of the computer* who may write to the program or its folder runs as this user. Not checked, only said in the guide.
  - A download can't replace the program itself, even with *Replace* on.
  - A `settings.json` changed on disk (a portable copy on a USB stick) can name a program, as an autostart entry could.
- `REIDM_*` variables are taken out of its environment (passwords for remote control come in that way in Docker).
- It is not started in the download folder: Windows looks for libraries there.
- Counted as work under way from before the download stops counting, so *shut down when done* can't fall in between.

### The queue
- Dropping a row between two others only counts while the list is sorted by the queue: in any other order "between" says nothing about it, and the text at the pointer says so.
- The extension's dialogs still list every queue each time; only the window remembers one.

### Split archives
- Nothing says how many volumes an archive has before 7-Zip reads them. So: all of the set's volumes *in the list* must be done. Added one after the other, it is tried after each, and what a try without all volumes left is taken away again (only for a split archive, and only for the automatic try; otherwise `(incomplete)` stays as before).
- Every volume in the list says how the extraction stands, and *Extract* works from any of them.

### IPv4 after IPv6, and certificates over FTPS
- One place asks for everything (`Manager::ask_for`): the first check, each connection, the comparison, a folder's page. One extra request per download at most, only after a 403 whose answer came from an IPv6 address, not with a proxy set by hand. Not remembered per host: the next download costs one request more, and nothing can go stale.
- FTP took the first address the system named and asked for `PASV`, which has no word for an IPv6 address: over IPv6 it can't have worked. Now IPv4 first, then the others, with `EPSV` over IPv6.
- FTPS uses the web's TLS setup (`certs::tls`) without its protocol name. The refusal is read from the verifier, since the FTP library passes TLS errors on as text; nobody is signed in to before that.

### Empty files of torrents
- librqbit 9.1 opens (and makes) every file of a torrent when it starts it, and keeps them open. Deleting one under it is not safe: on Linux what is fetched for it later goes into a file without a name, and a restored session makes it anew. So the torrent leaves the engine first (its files stay), then the empty ones go; *Seed again* and *Choose files* add it back, as they already did after a restart.
- So they stay while a torrent is being downloaded or shared (by default until its ratio is reached). A file that shares a piece with a chosen one holds that piece and stays; removing the torrent with its files takes it. Better needs lazy files in librqbit.

## 2026-12-24 — Parts of videos, names, and files only the browser gets (0.33)

**A part of a video.** yt-dlp's `--download-sections` hands the work to ffmpeg, which decides the rest. It can't
continue, so Pause begins again; it says nothing of how far it is (yt-dlp is quiet, so ffmpeg is too), so the row
shows the size of its file; it knows no speed limit, so a changed one doesn't restart it. With a SOCKS proxy ffmpeg
passes the proxy over and connects directly, which somebody behind Tor must not learn afterwards: refused before anything is
asked. A part that begins after the end gives a file without a picture and exit code 0 (tried with yt-dlp 2026.12.12),
so reIDM has yt-dlp say the length first and stops it. Subtitles, chapters and SponsorBlock go by the whole
video's times and are left out. YouTube's `formats=dashy` isn't used for it. The name ends with the times.

**Names.** `output_template` has one table of fields; each is cut (`.80B`) so that the whole stays within 200 bytes.
yt-dlp replaces what a system refuses in fields itself; reIDM does it for the text, and puts `_` before Windows' device
names. The template is taken when the download is added, not when it runs: another name halfway would leave the
pieces behind. The extension's proposed name (the page's title) would always have won, so `/ext/ping` says `video_name`
and it then sends only a name the user typed. That needs the new extension.

**Nightly.** Same assets and `SHA2-256SUMS`, in yt-dlp's own `yt-dlp-nightly-builds`. The note of which copy is there
says ` nightly` after the tag, so the other kind counts as out of date at once, both ways, also to an older one.

**Chapters.** Made in the download's work folder and moved beside the finished video. The download's file is the video, so
*Remove with file* leaves the folder, as with subtitles.

**Refused, but not the browser.** `chrome.downloads.download`, nothing in memory: the design's other way, piping bytes
through the extension, was not taken. Streams in pieces stay out: only the extension could join them, in memory. It
is the browser's ordinary request with the user's own sign-in; where that is refused too, or a web page comes instead,
its download is removed and the link goes to reIDM's list with the reason. `/ext/add` got `check`: `verify` would have
taken a video's page or a shared file's link for a file. Many links at once are not looked at first, since that would
ask one site for all of them in the same moment.

**Brotli** has no first bytes to know it by, so a file counts only if the stream ends exactly where the file does.
`brotli-decompressor` was in the lock file through reqwest already; `brotli` is a dev-dependency, for the test.

**`-movie_timescale 1000`** (B24) goes to every step of yt-dlp that writes the file anew. Tried with ffmpeg 6.1.1: it
arrives in MP4 and M4A, and MKV, WebM, MP3 and JPG pass it over without a word. An ffmpeg that doesn't know it
says *Option not found* before it does anything; reIDM goes on without, and remembers until it restarts. Not for a part's own fetch, whose
errors can't be read; writing the title into it afterwards sets it all the same.

## 2026-12-24 — Bugs that other download managers had too (0.32)

**Other managers' bugs that reIDM shared** (all-trackers.md, section 1). Each was made to fail first where that is possible on Linux.

*Redirects* are followed by reIDM itself now (`follow.rs`), for the probe, every connection and .torrent files; the client's own policy
stands aside for those through a task-local, so there is still one client and one connection pool. The request's own cookies go to
their very host and port (and from http to https on the usual ports); domain cookies (`site_cookies`, from the extension) and those
set on the way go through reqwest's jar. A `Set-Cookie` counts on a redirect only.

*Renewing* (`Request::origin`) asks once per piece of progress, needs `Probe::same_as` to say yes, and keeps the CDN's cookies only if
the host is the same. *Same file* is the one place where reIDM goes on under another ETag. It needs the user's word: alike pieces
alone are still not proof. There is no automatic way by a `Digest` header yet.

*Restart*: a video waits as `name.old-<id>` while yt-dlp runs, and is put back after every run that didn't finish, a pause included; only a crash
leaves it, and the next run finds it (`Item::old_copy`). A torrent is forgotten with its files kept and added again over them.

*Space*: a download counts what the running ones before it in the queue still need; one waiting to start by itself counts all.

*yt-dlp* is told of the computer's certificates only after it failed for the lack of them (`tools/roots.pem`, `--compat-options
no-certifi`, `SSL_CERT_FILE`), and the service remembers that until it ends. It holds the system's list alone: Mozilla's is in the program only
as trust anchors, which can't be written as certificates.

*A browser's preloaded library*: only `libffmpeg*` is taken out of `LD_PRELOAD`, where a tool is started. Taking all of it out would
send yt-dlp around a user's `torsocks` or `proxychains`.

*The page scan* runs in steps. On a page of 100,000 elements with 600 changes a second Chromium's longest task was no shorter for
it (about 50 ms before, 60 ms after, one run each): it was never a freeze there. Firefox wasn't measured.

## 2026-12-24 — Files, torrents and the network (0.32)

**Moving files.** `relocate.rs`: a rename, or to another drive a copy under a temporary name, read back and
compared by SHA-256, given its name without replacing anything, recorded in the saved list, and only then is the
original deleted. Copies run one at a time. Torrents and videos being fetched are refused: other engines hold
their files. An unfinished download only changes `path`; its part file stays where it is.

**Archive passwords.** 7-Zip reads a password from its standard input when `-p` is left out. Tried with 7-Zip
23.01, 25.01 and p7zip 16.02 (right and wrong passwords; 7z with and without hidden names, and ZIP; the test
runs a real one with `REIDM_TEST_7Z=/path/to/7zz`). So no password is ever on a command line. p7zip asks at the
terminal when there is one, hence `setsid` before it starts. Not tried on Windows: a password with letters
outside ASCII may be read there in the console's code page. A wrong password stops 7-Zip at its first complaint.

**Mirrors.** Parts of two servers are joined only when the download has a checksum of the whole file, which is
checked at the end as always. Should it not match, the file is fetched again from one server, without joining.
Without a checksum a mirror starts from the first byte, and only after the first server has had its retries,
because what is here is given up. Hashes of pieces (Metalink has them) are not used. Only http(s) mirrors.

**Two torrents at once.** librqbit numbers a torrent before it stores it (`next_id` reads the stored list), so
two added in the same moment got one number and the second replaced the first in the engine. Adding is behind
one lock now. Found by the test for extra trackers; the test failed each time before.

**Extra trackers** go in per torrent (`AddTorrentOptions::trackers`), never through the session, which would
announce a private torrent with one tracker to them. librqbit ignores that option for magnet links, so they are
added to the link itself, only when it names no tracker: one that names a tracker may be private, which is
known only from its description.

**Web seeds.** librqbit 9.1 has none. `webseed.rs` (about 340 lines without its tests) fetches the missing pieces
by HTTP, writes a piece only when its SHA-1 matches, then takes the torrent out of the engine and gives it back,
which makes it check everything. Tried with a real Internet Archive torrent. Addresses come from strangers:
public addresses only, checked at each redirect and after each look-up (a proxy looks names up itself, and is not
asked about).

**The system's proxy** was never read on Windows and macOS: reqwest needs its `system-proxy` feature for that,
and it was off. macOS has it now (`system-configuration` in Cargo.lock). On Windows `sysproxy.rs` asks WinHTTP,
since reqwest doesn't know `<local>` nor scripts; the script runs in WinHTTP, so no JavaScript engine is added.
WPAD is not followed. **Not tried on a real Windows or Mac**: built and linted for both, the reading of the
settings' text is tested on Linux.

**Only for (proxy).** reqwest ignores the list of exceptions for a custom proxy, so `Proxy::passes_by` does both
lists, networks included.

**Certificates.** The usual check always runs first. An exception is a server's name and one SHA-256; the
signature that proves the key is still checked. The port isn't part of it: TLS is not told it, and the same
certificate on another port of the same computer is the same key's holder. Only when there are exceptions does
reIDM set TLS up itself. A revoked certificate can't be allowed.

## 2026-12-24 — Videos, updates and more systems (0.32)

**A dub's language is a filter of its own.** YouTube gives every dub the same itag, and yt-dlp tells them apart as `251-0`, `251-1`.
`media::in_language` puts each choice of a selector first with `[language~='(?i)^de(-|$)']`, then all choices as they were, so a
video without the language still comes. A regular expression because `^=fi` is also Filipino. In those choices `bestvideo*` loses
its star: it may pick a video that has sound of its own, and yt-dlp then ignores the sound beside it. Checked with yt-dlp 2026.12.12 and a made-up video.

**Subtitles inside.** `--write-subs --embed-subs --compat-options no-keep-subs`: `--embed-subs` alone doesn't fetch a site's own
subtitles once `--write-auto-subs` is there. WebM holds only WebVTT, and yt-dlp often picks WebM, so VTT is asked for first unless the
container is MKV or MP4. With real yt-dlp and ffmpeg, ffprobe shows the tracks as `eng` and `deu` in MP4, WebM and MKV.

**Tools are tried before they are trusted.** The checksum says a file is what was published, not that it runs here; a new copy is run
with `--version` first. Deno and ffmpeg are renewed beside the video, not before it: 90 MB must not hold a download up. ffmpeg's builds
have no numbers, so its published checksum is what tells a new one.

**Updating from the window.** The window fetches, not the service: it is the one that can open an installer in the user's session.
Only `https://github.com/Zektopic/reIDM/releases/download/…`, redirects to GitHub's hosts only, a folder of mode 0700, the digest checked after
the download and again before opening. The `.deb` goes to the system's installer; reIDM never asks for root. What this can't
do: tell a bad release published with stolen rights, as file and digest come from one place. Signing would.

**Forgetting finished downloads** picks and removes under one lock, so that one started again in between can't go. A torrent counts as
sharing by its saved flag, as after a restart it isn't running for a moment.

**The RPM asks for libraries by soname**, since Fedora and openSUSE name the packages differently.

**Not tried:** a dubbed video on YouTube itself, opening an installer on Windows and macOS, renewing ffmpeg on Windows, openSUSE,
and Waterfox's folder on macOS, which is a guess. No native speaker has read the Traditional Chinese.

## 2026-12-23 — What IDM's users miss: the right drive, playing early, rules, backup (0.31.0, #62)

**Context.** The owner collected 50 complaints about IDM from Reddit; each was checked against the code, and these are the gaps that were left.

**The drive a download is for (A).** `Manager::unfinished_dir` decides, when a download first runs, and
`begin_part` makes the file there and then: whether a folder can be written to is known only by doing it, and
then `parts/` is still possible. One `.reidm-parts` in the download folder serves the whole drive; a download to a
drive the download folder isn't on has it in its own folder. Two reIDMs (two users, a portable copy) can meet in
one download folder with the same numbers and names, so a part that is there already is never taken nor
deleted: the next one is `1.1-name.reidm`. Removing looks only at what the download recorded (`begun`), for the
same reason. The place is recorded for videos too, so changing the temporary folder no longer loses a video's
pieces; their cookies stay in the data folder, since another drive may be readable by all.
FAT and exFAT have no sparse files: the last of eight connections would wait for gigabytes of zeros while the
server gives up on it, so those drives get the finished file from `parts/` as before (`disk::fills_with_zeros`).
Another download can take the empty folder away between making it and opening a file in it: that is tried again.
Not tried on a real exFAT stick, a NAS or Windows (compiled for it only).

**Which rule kept it (C).** `keepReason` returns the reason in the user's words, the setting's id and whether to
stay silent: a page's own files, other extensions' downloads and incognito windows are not listed.

**Quitting (46).** `POST /api/shutdown {"until_opened": true}` leaves `not-until-opened` in the data folder. The
native host starts nothing while it is there, except for `by_hand`; any start of the service removes it. The
popup's button must not share an automatic start that was just refused (the browser suite found that).

**Names that are ids (29).** Decided by how often the kind of letter changes: random letters do at every other
step, words written together at each word. The title is that of the tab in front, only if it is of the site the
download names as its referrer.

**Shared links (E).** `shared::direct`, called in `Manager::pasted` only, so never for a download the browser
started. Drive's address is the one its own *Download anyway* leads to; `uc?export=download` answers large files
with a web page. Cookies are dropped when the host changes. Tried live: Google Drive (a 500 MB public file, with
ranges) and GitHub. **Not tried: Dropbox and SharePoint** (no public link at hand; the forms are their makers' own).
Personal OneDrive (1drv.ms, onedrive.live.com), Google Docs and shared folders are left as they were.

**The server's date (F).** 1970 and dates to come are taken for a server without a clock. yt-dlp gets `--mtime`.
Writing Windows' mark of the web changes a file's date, so the mark puts it back.

**File missing (H).** `presence.rs` in the window: rows on screen, every 30 s (10 s in the first minute), on one
thread that a dead network drive can hold up without anybody noticing. With the folder gone too nothing is said:
the drive may be unplugged.

**Rules (D).** Matched in `prepare` and again when the server names the file, there for the folder only: a download
that runs isn't put back into a queue. A rule with neither folder nor queue is an exception. The same matching is in
the extension, for the folder its dialog shows. `hf::glob` tried every `*` again and took for ever on names made
for it; it goes back to the last one only now.

**Backup (G).** Built on the list export. Options go by a list of those that may (`backup::OPTIONS`): a file from
outside must not open remote control, set a proxy or turn the mark of the web off. Part data is the finished
ranges only, one after the other; ranges must cover the file without gaps or overlaps, and the data has to be
exactly as long as they say. Restored feeds don't take what is in the feed already.

**Playing while downloading (B).** `play.rs` in core and in the service. The part file is as long as the finished
one and zero where nothing was written, so a read counts only if the plan says before *and after* that those bytes
were written; a download that started over in between is caught by the second look. The place a player waits at is
`Plan::wanted`: one connection leaves its range as one too many would (`Shed`) and claims from there, so no more
connections are opened than set. Within 1 MiB before that place, its owner gets there by itself. The address has
a random code per download, kept in memory; Host is checked, any Origin refused, and the type is never one a
browser would show as a page, since reIDM's own web view has the same address. Opened through an `.m3u` in the data
folder, private and removed at the next start. A waiting player no longer than the service: stopping ends the
stream. Tried with ffmpeg on an MP4 with its index at the end, jumping to 90 of 120 seconds with a sixth of the
file there: the same picture. **Not tried: the players people have** (VLC, mpv, Windows' own), nor which of them
opens `.m3u` on each system.

## 2026-12-23 — Downloads that look after themselves (0.31.0, #61)

**Context.** The most-asked things in Prism's and Mister's trackers about downloads that stop.

**Carrying on after a restart.** Downloads that were running or queued came back as Paused, so a big download
cut short by a Windows update at night waited for somebody to press Resume. The service now puts them back in
line when it starts (`carry_on.rs`). Opening a list still pauses them: `reidm get` and the tests open lists too,
and start only what they are asked for. They start after the first look at the connection and the quota, so a
metered line isn't used for the seconds before it is noticed. Nothing is saved in between, so a service stopped
again at once still knows them.

A download that makes the service crash must not do so for ever. A file `starts` counts the starts that ended
within five minutes without a shutdown; after three in a row the downloads stay paused and a warning says why.
Counting needs no clock and no reading of the last run's log. A crash after more than five minutes isn't
counted: each run then adds to the file, so it gets there in the end.

**What went wrong, in one place.** `trouble.rs` has the errors between reIDM and a server as a type: a refusal
with its status, no answer, an answer that broke off. The type says whether trying again may help and how to
put it to the user; the library's text is only searched where it has no type (a name that isn't found, a proxy's
refusal). It holds the server's name, never the address: a signed link in a screenshot gives the file away.

**Failed downloads are tried again after all.** The entry on magnet links (November) decided against it, because
of traffic nobody asked for, and since web downloads weren't retried either. What changed: with downloads that
carry on after a restart, they now start at sign-in, often before the Wi-Fi is up, and *When done* and the
scheduler make the night the time they run, when nobody is there to press Resume. The objection is met by
limits: five tries in two hours and never again; only for causes that pass by themselves (408, 425, 429, 5xx, no
answer), never where the server said no; a server's own `Retry-After` is followed, up to six hours; a switch.
Torrents and videos are left out: their engines have their own retries, and a magnet nobody shares is what the
old entry was about.

The state is `Paused` with a time (`Item::retry`), like *waiting for space*, not a new status: other managers'
extensions, aria2's clients and older windows know what *Paused* is. Only the service, which looks for due ones,
hands out such times; `reidm get` fails as before. Getting further starts the count again only where the server
can resume; elsewhere every try starts at the beginning and a flaky server would be asked for ever. The computer
isn't kept awake for a wait, but *When done* waits for it.

Not done: holding back a host's other queued downloads when it answers 429 (each has its own few tries), and
retrying videos that fail for want of a network (yt-dlp says so only in words).

**The computer's certificates.** reqwest's `rustls-tls-native-roots` beside the built-in ones; the crate behind it
was in the lock file already. The built-in ones stay, for systems whose store is missing or old. It costs about
13 ms for each client built in a debug build, and one is built at the start and when the proxy changes. A
certificate installed while the service runs is seen after a restart. Tested with an authority of the test's own
through `SSL_CERT_FILE`; not tried behind a real product.

**A name for links that come without one.** The HTTP client's default, so whatever has a name of its own (a link
the browser sent, a debrid service, GitHub) keeps it. The browser's is taken from the extension's own check-in,
which carries it anyway, and is kept in `settings.json` but isn't an option. yt-dlp isn't given it: it knows
which name each site wants. The Site Grabber still says it is reIDM.

**Two versions in one file.** A test with two machines, one of which ignores `If-Range` and serves another file of
the same size, produced a file put together from both on the old code: only `200` and the total size were looked
at. RFC 9110 (15.3.7.3) forbids combining parts with different strong validators, so every `206` is checked now.

**Several machines, one file.** The design in the report compared samples of 64 KiB and then accepted the other
machine's name. That is evidence, not proof, so it isn't done: reIDM asks up to 8 times, 200 ms apart, until an
answer has the name it began with. The server's own word is the proof. Seeing that name again after another one
shows that both exist, and then a miss only costs a try instead of ending the download. With the machine gone
for good it fails, as before. Also refused: the same date and size under another ETag.

**Starting over by itself** happens only in a run that began with nothing, when no part from further on has come
and at most half the file is here, all from its start: then there is nothing a later Resume could use. One plain
request follows, whose one answer is one version. Everywhere else what is here is kept and the download says that
the server sends the file only whole. The stop between a run's own connections (`Cancel::halt`) is kept apart
from the user's (`set`), so that a Pause arriving at that moment isn't lost.

**Names in archives.** An entry's full path is dropped to a relative one, as 7-Zip does; `..` is still refused, and
on Windows a name is only a name (`a:b` would write a hidden stream of `a`, `CON` a device). A model hub's list goes
through the same function but may not name full paths: no hub does, and its test says so.

**Types.** Only media types that say what a file is, never `text/plain` or `octet-stream`, which servers say of
anything, and never a program's. A name somebody chose is left alone, so the extension's downloads change only once
it stops sending the address's last part as a chosen name (its half of the entry).

**Passwords in exported lists.** An hour before, the guides were changed to say that they are kept; now they aren't.
The user name stays, so that the import says whose password to put back. The import knows such a download as the
same one, because an address's key never had the sign-in in it. *Copy address* still copies the whole address.
The open-files limit was not seen to be hit; the number is what macOS accepts at most.

**librqbit 9.1.0, and no uTP on Windows.** On Windows a datagram sent to a closed port makes the next receive fail
(10054). librqbit-dht ended at that; 9.1.0 goes on (read in its source: `is_datagram_error`, with a test). Its
uTP crate, 0.7.0 and still the newest, ends in the same way (`socket.rs:370`), so `LISTENER` is TCP only on
Windows. Look again at each librqbit-utp release. No API change; only librqbit's own crates moved in the lock
file. Not tried on Windows: the torrent tests ran on Linux, and the Windows target was only linted.

**Site logins.** Kept as the proxy's password is: in `settings.json`, readable by the user only, never sent back, so
the window and the command line send the list without passwords and the service puts back the ones it has, for the
same site *and* user only. (Matching by position or by site alone would hand a password to whatever was typed over
it.) A site is scheme, host and port; `https://nas` and `http://nas` are two. The header is made when a run
starts and not copied into the list, exports or *Refresh address*.

The HTTP library drops a sign-in on a redirect to another host or port, which covers https to http except where
both are on one port. A test server that speaks both on one port got the password in the open, so such a redirect is
refused. Only HTTP Basic: with Digest the message says to sign in with the browser. A redirect *to* a site with a
saved login doesn't use it, and neither do yt-dlp, RSS feeds and the Site Grabber.

**The last two connections.** Refused at the same moment, each saw the other still at work and left its part to it;
the second one out then ended the download. The existing test for a busy server failed from it about once in a
hundred runs. Leaving is now an error type of its own (`Yielded`), and whoever turns out to be the last stays. The
note "this many connections worked" is cleared then, or a moment of "busy for everybody" would have been learnt
as a limit of one connection for two weeks. Provoked with forty downloads whose two connections are answered 503
together.

**Two browsers.** The first browser that checks in after a start gives its name, and another only takes its place
after an hour of silence; otherwise they would take turns, each time with a new client and a write of the settings.

## 2026-12-23 — Videos by their page, and extension 1.12.0 (0.31.0, #60)

**Context.** Three trackers asked for the same: paste or click a video anywhere and get it whole, and be able to get rid of the
button. Streams came silent or as XML.

**Decision.**
- *A stream's quality is asked for by its manifest*, never by its own address: `bv*[height<=H][vcodec^=C][tbr<=R]+ba/b[...]`, then the
  height alone, then the best. The bitrate is `AVERAGE-BANDWIDTH` where there is one, as in yt-dlp.
- *What counts as a video's page* is one list of whole address shapes (`reidm-core/src/pages.rs`), not of sites: a profile or a
  playlist isn't one video. The extension has a copy, and a test compares the two. Each shape was checked against the patterns of
  yt-dlp 2026.12.12's extractors, offline. Short links (fb.watch, v.redd.it, on.soundcloud.com, Facebook's /share/) match none
  and rely on yt-dlp following the redirect. Threads is not in yt-dlp.
- *Only links given by hand* go through it (`Manager::pasted`): never `/ext/add` with `verify` or `refresh_id`, which is a file the
  browser is getting.
- *A page can't name another site's video.* The worker takes an address from a content script only if it is a video's page on that
  page's own site, and otherwise uses the one the browser has for the tab or frame.
- *In a feed* the link comes from the post (`article`), else from the nearest ancestor holding only this one video. With several
  videos and no own link, the page itself is used, not a neighbour's post.
- *Covers must not cost the file.* yt-dlp ends with an error when a file can't hold one, after the download; reIDM then runs it
  once more without them.
- *A folder is a number or a category, never a path*, since any local program can call `/ext/add`. "Remember for this type" was
  left out for the same reason: it would change a setting without the token.
- *Partitioned cookies* are asked for under the page's site and the file's own, never with an empty key, which returns those the host
  has under other sites.

**Checks.** `capture-test.mjs` has groups 17 (`REIDM_ONLY_VIDEO=1`) and 18 (`REIDM_ONLY_LINKS=1`), and a stand-in yt-dlp, so
nothing in it reaches the internet. The last full run: 201 of 201; with `REIDM_PROMPT=1`, 48 of 48. Also run: all four crates'
tests, clippy for Linux and Windows, `mcp-test.mjs` (14), `api-test.mjs`. Not run: `other-extensions-test.mjs` (no copies of those
extensions here, though Prism's and Mister's hand-offs now leave an unchosen quality to Options), CI's newest Rust. By hand: the real yt-dlp 2026.12.12 against an HLS and a DASH film made with ffmpeg and served
locally. The new selectors gave picture and sound at the height asked for; the old one gave a silent file; the embed options worked,
without a cover, since those files have none.

## 2026-12-23 — The window: what users ask for most (0.31.0, #58)

**Context.** Requests in the trackers of Prism and Mister, and wishes of IDM's users.

**Columns.** Titles are painted, not laid out, so the table couldn't widen a column for them; `col_specs` now measures them. Dates are `Today 14:05`, `Yesterday 09:12`, then `2026-12-20`, which means the same in every country and needs no month names in thirteen languages. What an unfinished download doesn't have (completed, time, average) sorts last both ways. A column's name that a version doesn't know no longer costs the whole `gui.json`. In the tests every thread has its own language, so `app/headless.rs` looks at the header in all thirteen.

**Copying files.** `arboard`'s file list, set on the window's thread and kept alive while the window is open (X11 serves every paste from the program that copied); whether the files exist is looked up on the command thread, since a network drive can stall. A window on Wayland copies through XWayland, which the desktops pass on; where there is no XWayland the message says so.

**Opening by itself.** `opens.rs` holds a list of what may open rather than of what may not: a web page can start a download unasked, and no list of every kind of script on three systems is complete. So the types are those of the Documents, Images, Music and Video categories, less `chm` and `svg`, which run scripts. `setup.pdf.exe` is an `exe`, and `report.pdf ` (with a space) no PDF.

**Links from outside.** Any web page can point at a `reidm://` or `magnet:` link, so `opened.rs` treats an argument as hostile: http, https, ftp and magnet only, no blanks, control letters or letters that turn text around, 16 KiB at most, one bad address refuses the whole link, and nothing but `url` is read from it (no folder, no file name). `outside_logic` puts it in a dialog of its own, never into one the user is filling in, and that dialog's buttons do nothing for its first 0.8 s, since it can come up under a click meant for something else. A second `reidm-gui` leaves its arguments in `open/` in the data folder (0600, renamed into place) and asks for the window as before; no new service call. A window in the background asks the service every 3 to 5 s, so it takes that long to come forward, as opening reIDM twice already did.

**Registering.** `links.rs`, for the current user only. Linux: an entry of its own (`reidm-links.desktop`) put first in `mimeapps.list`, with the program from before kept second, so taking ours out restores it; checked with `gio mime`, `xdg-mime` and `desktop-file-validate` in a throw-away home. The packaged `reidm.desktop` takes `%U` but claims no type: that would be for every user, and could change who opens magnet links without being asked. Windows: `RegisteredApplications` and its classes under HKCU, written by the program itself for both Options and the installer; not tried on a real Windows (it compiles and lints). macOS sends links as Apple events, which eframe doesn't pass on.

**The taskbar.** One number for the title and the button: bytes done of bytes wanted, over the running downloads with a known size. Linux: `com.canonical.Unity.LauncherEntry.Update` from a thread that keeps its connection, so a dock drops the progress when the window goes; seen on a private bus with `dbus-monitor`. Windows: `ITaskbarList3`, said again with every new list rather than on changes only, because a window back from the notification area has a new button; not tried on a real Windows. No red for a failed download: the notification says that.

**Room before it starts.** `room.rs` asks the drive itself (on a thread, five seconds good), since the service only reports the download and temporary folders. It counts what the settings keep free. It does not count what other running downloads still have to write, nor the temporary folder's drive when that is another one.

**Long lists.** Seven windows had their own loop of tick boxes; the range, the filter and the buttons are `ticks.rs` for all of them. The rows a filter shows are worked out once per filter (50,000 files in a test), and a tick is always kept by the file's number, so the order sent to the service stays the torrent's. Folders in torrents are left out, as asked. The box carries the file's name for screen readers (audit L16), where four windows had boxes read out as "checkbox".

**Languages and keyboard (audit L15, L16).** About fifty strings more in twelve catalogs. "Move to {name}" and the like are filled in through `trf`; "1 peer" and "{n} peers" are two strings, and languages with more plurals than two write "peers: {n}". The icon's menu is made anew when the language changes, since its entries are made once. The row menu takes the arrows and Enter for itself while it is open: `shortcuts` gave them to the list under it. Still English, on purpose: messages, tooltips, captions and the longer dialogs.

## 2026-12-23 — The extension audited (extension 1.11.0, #57)

**Context.** The extension and the native host were read as a whole for the ways a download can end
up with nobody, and for what other sites' pages can make them do.

**Decision.**
- *One way back.* Every download the extension lets go of goes through `giveBack()`, which reads the
  outcome off the download rather than trust `resume`: Firefox settles that promise only when the
  whole file has arrived. A pause in Firefox is a cancel; with nothing on disk it can't be resumed,
  so the file is started again. When nobody has it the user is told that, not "the browser kept it".
- *Firefox still pauses.* In Firefox 162 the pause nearly always lands before the first bytes, so what
  reIDM refuses is fetched again from the start. A link that works only once doesn't survive that.
  Not pausing until reIDM has said yes would save it, but then most files would be finished in
  Firefox while the user reads the dialog. Left as it is, and documented: Alt+click.
- *A reload isn't Cancel.* When the extension is reloaded its dialog closes before its worker stops,
  and that looked like the user closing it. Cancel by closing now takes effect a second later.
- *What the browser knows is sent along*: `refuse_html` unless the browser itself says HTML, and
  `expect_size`. Chrome reports no size for a compressed answer, so the two sizes are comparable.
- *Manifests* are read when the page's own answer has come (`onResponseStarted`, which also sees
  answers from the cache), not when it asks. Cookies go only to the page's own site. "Same site" is
  guessed without a public-suffix list, so people who share `github.io` count as one site.
- *Forms* are remembered for 30 minutes by address, in session storage. Following each request to its
  end would be exact, but wakes the worker twice more for every page and frame loaded.
- *Referer* is what `strict-origin-when-cross-origin` gives, the browsers' default.

**Checks.** `capture-test.mjs` has a sixteenth group (`REIDM_ONLY_SAFETY=1` runs it alone); each check
in it failed on 1.10.0. What only Firefox does is tested by running the real background script
against a fake Firefox (`build-firefox-extension.mjs --self-test`). Once, by hand, the built
extension also ran in a headless Firefox 162 over WebDriver BiDi: of three downloads reIDM refused
or was given a web page for, 1.10.0 left nobody with any, 1.11.0 left Firefox with all three. The suite now refuses busy ports
before it starts anything: before, its clean-up stopped the very reIDM it had refused to test
against. A test profile needs `extensions.ui.developer_mode`, or Chrome keeps an unpacked extension
off after `runtime.reload()`.

## 2026-12-23 — The engine audited (0.31.0, #56)

**Context.** The engine was read from end to end for ways to lose a file, wait for ever or be led astray.

**FTP.** The library waits for ever for an answer, so every exchange goes through one helper that ends
with the download's Pause or after the time a server has to answer. The several-connection path kept its
own ranges and recorded them its own way; it now uses the web path's plan and checkpoint. Two gains: the
order (read the ranges, flush, record what was read) can't differ again, and the flush runs beside the
connections, which used to stand still during it. The window's segment map shows FTP ranges as they move.
A failed session is retried by the last connection standing only; the others leave their ranges to it.

**Whose file is it.** An item now records `placed`: its finished file is at its path. Removing deletes only
a file known to be the download's own (Done, placed, failed its checksum, or an earlier copy being replaced),
and a run that finds it set only checks the checksum. It is set under the list's lock, so a Remove arriving
at that moment either finds it or is handled where the file was put. Lists from before don't have it, which
is safe: at worst a file is kept.

**Names yt-dlp chooses.** yt-dlp takes any file already at its target for its own finished download. Its
first line says the name; if another download claims it, or the folder held it before yt-dlp started, it is
stopped and run again with `[%(id)s %(format_id)s]` in the name. The folder is listed before the start, since
a short clip can be finished before that first line is read. The type it will be converted to counts too.

**Debrid.** What was learnt of the address on adding is about the host's own page, so with an account for it
(or a service that can't be asked) the address is looked at again before the first byte. Before, a link added
with a check on a host's page began with that page's size.

`feeds.json` has a new `primed` per feed: it was read once, so what isn't known is new. Files without it are
read as primed when anything was seen or the last check went well. An entry counts as seen when it was added
or refused for good, not when it was read. The check runs in a task of its own; a guard frees the feed.

**Server limits.** A refusal alone says little: when a server is too busy for anyone, the connections leave in
turn and "taught" 7, 6, … 1. The number left is now only noted, and learnt when the next bytes arrive; the last
connection being refused too clears it. A limit is raised when, at a top-up (every 30 s), every connection
is being served. Not at each accepted request: a server is done with a small range before reIDM has read
it, so for a moment more seem to be served than it allows.

**The silence timer** starts when reIDM is ready for the next bytes, not when it got the last ones: waiting
for the speed limit or the disk is not the server's silence.

**Torrents** that bring nothing for 3 minutes (or are not described yet) stay running but aren't counted in
`pump`. When one comes alive again there may be one more running than the setting says; stopping another
download for it would be worse.

**Refreshed addresses.** "Another site" is another host, or https changed to http. The referer stays: it names
the page the link was on, which is where it was, and many servers refuse without it.

**Same address, same file?** For a finished download reIDM needs a sign that the file is the same: ETag, else
date, else size. With none of them it downloads again beside the old file; a second copy is better than last
week's. For an unfinished one it only must not be known to differ. A download being fetched at that moment
isn't checked: it shows that the address works. Only `add_checked` does this; pasting a link again still
resumes it by its address alone.

**Time limit.** `within_ms` moved from the web handler into `add_checked`, which times the check only. Around
the whole call it could run out while the download was being put into the list, and then both had it.

Note for the version: docs/API.md says `expect_size` is "from 0.31"; change it if the next version is another.
The extension's half (sending `expect_size` and `refuse_html`) is not in this branch.

## 2026-12-23 — The guides checked against the code (0.31.0, #55)

**The guides, checked against the code (2026-12-23).** An audit compared every guide with the source. The worst
were promises, not typos: the privacy page described a design the extension never had, and three texts said
that removing a download keeps its file, when an unfinished one's data goes (`purge_files`). Links, headings,
commands and API addresses are now checked in CI, because those go stale without anybody noticing. Option names and
defaults are still checked by hand. The README's comparison with others states only what the review of 21 December
recorded. A name and password in an `https://` address was tried against a local server that demands them: the file
arrived byte for byte. The pictures come from the real window under Xvfb with a made-up list.

## 2026-12-23 — The window froze, and nothing noticed (0.31.0, #54)

**Context.** An audit of the window, and the move to egui 0.38.

**The freeze.** `ctx.memory_mut(|m| … ctx.input(…) …)`: egui has one lock, and a closure given to one accessor must never call another. It had been in the right-click handler since the window's first version; nobody reported it, and 413 tests passed, because none ran the window. Confirmed in the released 0.24.0 (`futex_do_wait`). `app/headless.rs` now runs the whole window without a screen: every dialog opens and closes in both themes, rows are clicked and right-clicked. egui's debug builds panic when the lock isn't free in ten seconds, so the next one fails a test. Two of its seven tests fail with the old line put back.
**Fonts.** eframe 0.38's `system_fonts` finds a font for a missing letter on demand, which replaced our list of CJK font files. It also shapes text (harfrust), so Arabic and Indic names read properly; the layout is still left to right.
**One window.** `window.lock` in the data folder, held while a window is open; a second start asks the service to bring the first forward. Not the service's "is a window open", which stays true for 15 s after one closed.

## 2026-12-23 — The web view, dead for a month (0.31.0, #53, #59)

**Context.** An apostrophe in the page's script had stopped all of it since 0.24, and its token was handed to anybody on the computer.

**The web view.** Its token went into the page because a browser can't read the token file. A redirect file, as Jupyter uses, is unreadable to browsers packaged as snaps. So a one-time code: made with the token, traded for it once. It travels in the address, which other users can see in a process list for a moment; that is why it isn't the token.
**JavaScript has no compiler.** tools/check-scripts.mjs parses every script and page, in CI.

## 2026-12-22 — What an audit of 0.25–0.30 found (0.30.1)

**Context.** Six versions went in within a day, each with its tests green. They were then read
again as a whole, with the parts most exposed to other people's input: archives, FTP, remote
control, imported lists, and what reIDM hands to Windows.

**Decision.**
- *Connections lowered.* The one leaving was counted out where it decided to leave, before its last
  write. If the others finished during that write they left as well, and its range had nobody. It
  is now `leaving` but still counted until it has written, and stays if it turns out to be the
  last. A failed write no longer counts it out twice.
- *Extraction.* The mark is put on every file that came out. 7-Zip's technical listing gives the
  size first; since that is the archive's own word, the drive is also watched while it extracts.
- *Remote control.* The slow password check made room for a burst, so a try is counted first and
  taken back when right. Two checks at a time, whatever the number of addresses.
- *Windows registry.* Through its API rather than `reg.exe`, whose output is in the console's code
  page: `José` came back altered, the manifest there could not be found, and a registration whose
  manifest can't be found counts as free. That broke the rule never to replace a working one.
- *Lists.* Only a torrent's download may be a folder, both when importing and when deleting.

**Alternatives.** Throttling remote sign-ins by IPv6 /64: on a link-local network everybody shares
one, so a single device could lock out all the others.

**Evidence.** Failing before, passing after: the lowered connections (by holding up one write: 80
rounds of random timing had not shown it), the extraction cut off, and a burst of 24 guesses, all
24 of which were checked before. Also tested: a stand-in 7-Zip that says 10 bytes and writes 60 MB is
stopped. The Windows and macOS tests (the mark on extracted files, the registry with accented
paths) run only in CI.

## 2026-12-22 — CI: one run per change, superseded runs cancelled

**Context.** `ci.yml` ran on every `push` and every `pull_request`, so each push to a PR branch
started two identical runs. The Linux job runs on one self-hosted runner, one job at a time, for
45–55 minutes, so a stack of six PRs queued for hours behind duplicates. Cancelling the
duplicates by hand left a red ✗ on every PR, which read as failing CI.

**Decision.** `push` runs only for `main`; a pull request is tested by its `pull_request` run. A
`concurrency` group per pull request (or per ref, for `main`) cancels the run still going when
a newer push arrives. A release tag no longer starts it as well: `release.yml` builds and tests
tags itself. `workflow_dispatch` stays, for a run on any branch by hand.

## 2026-12-21 — The other managers checked again; Awesome Downloader 0.2's preferences (0.30.0)

**Context.** A week after the 14 December comparison, all three projects had released again:
Prism 1.3.5–1.4.2, Mister 0.6.1, and Awesome Downloader 0.2.0–0.2.2. Since reIDM stands in for
their apps, the first question was whether their extensions still work with it.

**Decision.**
- Their extension code and native hosts were diffed against the versions reIDM was written for.
- Prism's new fields are optional, and Mister's subtitle picks are offered only to an app that
  says it supports them, so both work as they are.
- Awesome Downloader's native host gained `getPreferences` and `setPreferences`: where a
  website's own downloads go, kept by the app. reIDM refused them ("Unsupported native action").
  The extension survives that, falling back to its own copy, but every browser download started
  with a failed native call, and the choice never reached the app.
- reIDM now keeps the choice in `other-extensions.json`, beside Mister's sites (written whole,
  so neither loses the other's), and answers as Awesome's app does. Neither message starts
  reIDM, as neither starts Awesome's app.
- The new features are listed in the comparison, with what reIDM has.

**Evidence.** The host test keeps the choice beside Mister's sites, reads anything unknown as
"ask", refuses an invalid mode before writing, and starts nothing. The advisories in Prism 1.4.1
were read for reIDM:
- one is about Prism Send, which reIDM doesn't have;
- the other is the zip and cookie updates, which reIDM made in #32.

**Follow-ups.** Windows registration without `reg.exe`, which managed PCs block; `subs_only` for
Mister's extension; open-when-finished; sizes in a list of links (see the comparison).

## 2026-12-21 — Statistics kept or not, software drawing, ⌘W, AppStream metadata (0.29.0)

**Context.** The "Window and platform" rows of the 2026-12-14 comparison:
- Mister can keep no statistics;
- Mister draws in software;
- Mister closes dialogs with ⌘W on macOS;
- Mister ships Flatpak metadata.

**Decision.**
- **Statistics.** *Keep no record* can't simply stop counting, because the data quota counts
  against the same numbers. So with the switch off:
  - nothing is written;
  - no site is named;
  - what was kept is deleted;
  - each day's total stays in memory for the quota.
- **Software drawing** sets `LIBGL_ALWAYS_SOFTWARE` before the first OpenGL context, which makes
  Mesa use llvmpipe. Not `HardwareAcceleration::Off` as well: that asks EGL for a "slow"
  configuration, which llvmpipe needn't offer, and the window would then not open. reIDM draws
  only with OpenGL (glow), which has no software fallback on Windows or macOS, so it is Linux
  only. That row stays ◐.
- **⌘W** closes the dialog Esc would close, and the torrent and playlist windows (now in Esc's
  list too); with none open, it is the close button.
- **AppStream** metadata is validated with `appstreamcli` and installed by the `.deb`. A Flatpak
  manifest waits for decisions about the runtime and the native host's reach outside the
  sandbox.

**Evidence.**
- Statistics test: a kept record is deleted when turned off, nothing is written after, no site
  is named, today's total still counts, and turning it back on writes again.
- `appstreamcli validate` and `desktop-file-validate` pass.
- The window starts with `--software` under Xvfb (see the PR).

## 2026-12-21 — Extension 1.10: pause on a site, a magnet switch, Windows 7's browsers (0.28.0)

**Context.** The extension rows of the 2026-12-14 comparison:
- Mister pauses capturing on a site until the browser closes;
- Mister has a switch to leave magnet links alone;
- Mister's extension runs in Chrome/Edge 109 and Firefox ESR 115.

**Decision.**
- **The site pause** lives in `storage.session`, which the browser empties when it closes. That
  is exactly the "until the browser closes" asked for, with nothing to clear by hand. The worker
  checks it in the download hook and in `capture-link`, so a paused site's clicked link goes back
  to the browser through the existing hand-back path. The content script needs no access to
  session storage, which would expose the recent captures to content scripts.
- **The magnet switch** is a synced setting the content script reads, as it reads the others.
- **Older browsers.** The manifest's `minimum_chrome_version` of 120 dated from the extension's
  first commit; nothing it uses needs more than Chrome 102 (`storage.session`, `world: "MAIN"`).
  Firefox's minimum was 128 for the MAIN-world page hook only. Its registration is already in a
  `try`, and without it the worker sees manifests through `webRequest`. So 115 runs everything
  but that hook.

**Alternatives.** A local-storage list cleared at `runtime.onStartup`: a crash or an extension
reload outside a browser start could leave a site paused.

**Evidence.**
- The browser suite in the newest Chromium covers capture, the popup and the options (see the
  PR).
- Chrome 109 and Firefox 115 were not run: they aren't installable here.
- A search of the extension for APIs and JavaScript newer than those found none
  (`withResolvers`, `fromAsync`, `URL.canParse`, regex `v` flags…).

## 2026-12-21 — Videos: video only, subtitles only, MKV, file-name templates, a cookies file (0.27.0)

**Context.** Mister 0.6.0's video choices from the 2026-12-14 comparison:
- MKV, *Video only*, *Subtitles only*;
- a subtitles row and file-name templates for playlists;
- a cookie file for sites that want you signed in;
- a size for a stream known only by its bitrate.

**Decision.**
- **`Media` fields.** It gains optional `container`, `subtitles`, `subtitles_only` and `name`.
  Each is skipped when unset, so older lists and the browser extension's requests read as they
  did.
- **Video only** is just a selector (`video_only_selector`).
- **MKV** is `--merge-output-format mkv`, plus `--remux-video mkv` (with ffmpeg) for a format
  that comes in one piece.
- **Subtitles only:**
  - yt-dlp runs with `--skip-download` into a folder of its own. With nothing downloaded, yt-dlp
    prints no file line, so whatever appears in that folder is the subtitles.
  - They are moved beside where the video would have gone, each under a free name.
  - The first one is the download's file.
  - None at all fails with the reason, not as "finished".
- **File-name templates** are reIDM's own tokens, turned into yt-dlp's (`%(title).150B`,
  `%(upload_date>%Y-%m-%d|undated)s`…):
  - literal text has `%` doubled and Windows-forbidden characters replaced;
  - a template with a separator, `..` or an unknown token is ignored, so typed text can neither
    become a yt-dlp field nor leave the folder;
  - `{n}` is filled in by the window, which knows the order.
- **The cookies file** is copied privately for each run (as the browser's cookies already were),
  because yt-dlp writes cookies back into the file it is given. Only a Netscape file (its first
  line) is used. Lookups use it too: a members-only page lists its formats only when signed in.
- **Bitrate**: `REIDM-SIZE` now prints `tbr` and `duration` too, and the size is
  `tbr × 125 × duration` when yt-dlp knows no size.

**Alternatives.**
- yt-dlp's own output templates typed directly: they can name any field, including ones that
  expand to paths.
- `--cookies-from-browser`: it needs the browser closed (Chromium locks its database) and
  keyring access.

**Evidence.**
- Stand-in yt-dlp tests:
  - subtitles alone in two languages, saved beside where the video would go, with no format
    asked for, and the playlist's languages winning over the setting;
  - none in the languages asked for fails, saying so;
  - a video-only VP9 selector with MKV and a template;
  - remux only with ffmpeg present;
  - the cookies file given as a mode-600 copy, deleted afterwards, the user's file untouched, and
    a non-cookies file not given at all.
- Unit tests:
  - templates (fields, `%`, Windows characters, `../`, unknown tokens);
  - the bitrate estimate;
  - the selector.

## 2026-12-21 — Downloads: connections changed at once, time taken, the Trash, the whole list (0.26.0)

**Context.** The rest of the "Downloads" rows of the 2026-12-14 comparison: Mister lets a running
download's connections be changed, shows time taken and average speed, deletes to the Recycle
Bin, exports the whole list, shows speeds in bits, and takes downloads dragged onto a queue; Prism
has a switch for its Mark of the Web.

**Decision.**
- *Connections.* `Plan` gains a `target` beside `workers`. Raising it wakes the run loop
  (`retarget`, a `Notify`), which tops up to the new number at once instead of one connection
  per 30 s top-up. Lowering it makes the connections over the number leave: at the next chunk,
  under the plan's lock, a connection over the target counts itself out and returns `Shed`. The
  range it held is already unclaimed and inactive, so another claims it, as when a refused
  connection bows out. Counting out under the lock means two connections can't both leave for
  one too many. The number is kept on the item (`max_connections`) for its next start, where a
  number chosen by hand wins over what the host was seen to allow.
- *Time taken.* `active_secs`, added up over runs in `launch`. Paused and queued time isn't
  speed, so it isn't counted.
- *Trash.* Without the `trash` crate, which now calls itself unmaintained:
  - on Windows, `SHFileOperationW` with `FOF_ALLOWUNDO` (`windows-sys`, already in the lock);
  - on macOS, `NSFileManager trashItemAtURL` (`objc2-foundation`, already in the lock);
  - elsewhere, the freedesktop.org spec: the home Trash on the home folder's drive, otherwise the
    drive's `.Trash-<uid>`. The `.trashinfo` is created first with `create_new` to claim the
    name, and the move uses `rename_noreplace`, so two of one name never mix.
  - A file that can't go to the Trash is kept, not deleted. `remove(id, bool)` keeps its meaning
    (deleted for good) for the engine and tests; the API's `purge` now means the Trash, and
    `purge-for-good` deletes. A torrent's files go after the engine has let go of them: its own
    folder whole, or a single file alone.
- *Whole list.* `listfile.rs`: a versioned JSON (`reidm-list`) without cookies, passwords or user
  agent. On import, downloads already listed are found by `url_key` first and left alone, because
  asking `add` would set a finished download whose file had moved to download again. A finished
  one whose file is at its path is listed as finished there. The rest come back paused, in the
  old folder only if it exists on this computer.
- *Bits per second* is the window's preference: a static the formatter reads, set each frame
  from the preferences.
- *Mark of the Web* is a service setting (`mark_downloads`), since the service marks the files.

**Alternatives.**
- Lowering connections at segment boundaries only: a 1 GB range would keep its connection for
  minutes.
- The `trash` crate: unmaintained, and it pulls a second Windows bindings crate.
- Carrying partial files in the export: a part file can be gigabytes, and resuming it needs the
  same validators from the same server. Left ◐ in the comparison.

**Evidence.**
- A 40 MB download from a local range server starts with 2 connections, has 6 within the wait
  after `set_connections(6)` (not the 30 s top-up), drops to 1, and finishes byte for byte.
- The freedesktop Trash test: two files of one name (`a b.iso`, `a b.iso.2`), a folder moved
  whole, the `.trashinfo` with its percent-encoded path and date, and a missing file reported as
  an error.
- An import from "another computer":
  - a finished file is listed finished at its path, with its dates;
  - an unfinished one comes back paused, with its queue, limit and connections;
  - a finished one without its file comes back paused;
  - a Windows path gives its name and the download folder here;
  - importing again finds all four already listed;
  - an export imported into a second manager gives the same.
- Removing with Trash moves the file into the test's own Trash.
- API: connections 4 accepted and shown, 40 refused; the full export without cookies; import of
  itself is all "already"; a wrong format refused; bulk `purge-for-good`.

## 2026-12-21 — Torrents: files chosen again, a watched folder, files left out, named peers (0.25.0)

**Context.** Since the first comparison, Prism 1.3.4 and Mister 0.6.0 added torrent features
reIDM lacked: changing a torrent's files after adding it, a watched folder, file names to leave
out, and peers named in a magnet link or by address (`docs/reviews/2026-12/other-download-managers.md`,
"Checked again on 2026-12-14"). Mister is GPL-3.0, so these were written from what they do, not
from its code.

**Decision.** *Files chosen again* uses librqbit's `update_only_files`, which works on a live or
a paused torrent; the session is started first if need be, because librqbit keeps its own record of
the choice and would otherwise restore the old one at its next start. A file ticked on a finished
torrent puts it back in the queue (the engine creates every file of a torrent when adding it, so a
file chosen later has somewhere to go), and `choose_target` already resumes into the torrent's own
folder. *Files to leave out* apply only where nobody chose the files: the service unticks them in
`inspect`'s answer, so the window shows the choice without knowing the patterns, and
`add_to_session` applies them to torrents added without a choice, keeping the result in the request
so a re-add gets the same files. Patterns that would leave out every file leave out none (more
likely a pattern too wide than a wish for nothing). The *watched folder* is looked at every 5 s;
a file changed in the last two seconds waits (it may still be being written); an added one is
renamed `.added`, one that isn't a torrent `.invalid`, and one that can't be added or renamed is
remembered with its modification time so a read-only folder doesn't add it and log it every look.
*Named peers*: librqbit's magnet parser ignores `x.pe`, so reIDM reads it, resolves names briefly,
and passes at most 20 as `initial_peers` (also kept for unpausing).

**Alternatives.** Leaving out files by editing librqbit's selection after adding (the files would
be created and fetched first); renaming watched files to a hidden folder instead of a suffix
(Transmission's `.added` is the familiar convention); deleting them (loses the user's copy).

**Evidence.** New tests against a local seeder: a torrent added with one file of two finishes, has
its other file chosen, downloads it and is complete again, with both files the seeder's; fewer files
keep it finished; an empty choice or a file it lacks is refused. Leave-out: *Add torrent*'s list
comes unticked, a torrent added without choosing downloads only the wanted file and keeps the
choice. A magnet whose only route to the seeder is its `x.pe` completes. The watched folder adds
one torrent, sets aside a broken one, leaves a just-written one for the next look, ignores other
files, renames a second copy beside the first, and doesn't list a torrent twice. Unit tests for
`x.pe` parsing (capped at 20), peer look-ups and the patterns; the window's Options send the two
settings only when changed and only to a service that has them.

The remote-control test failed once on the self-hosted runner (69/70; 221 s for the suite): its
100,000-round PBKDF2 checks, unoptimised in a test build, took long enough that the five guesses
the throttle counts outlived its one-minute window. `sha2` is now built with `opt-level = 3` in
the dev profile; the test runs in under 3 s.

## 2026-12-12 — Phone home screen, store material, Windows 7 build (0.24.0)

**Context.** Three items from the "all the features" list can't be finished inside this
repository: Mister's Android app (a separate product), listings in the browser stores (they need
the project's developer accounts), and Mister's Windows 7 build (Rust's standard target requires
Windows 10).

**Decision.** Do the part that is reIDM's. **Android:** reIDM's phone experience is its
remote-control page (0.15), so it gained a web-app manifest, icon and theme colour — *Add to Home
screen* gives an app-like launcher — rather than a second, native app to keep in step. The manifest
and icon are served before sign-in (they say nothing private) but still only to the local network.
**Stores:** the packages already come from every release; `docs/STORES.md` has the listing text,
the justification of each permission, the privacy answers and each store's steps, and names the two
places a store-assigned extension ID must be added (the store ID differs from the unpacked `key`);
`docs/PRIVACY.md` is the policy the stores ask for, checked against what reIDM actually contacts
(the update check is once when the window opens, with no switch — said so). **Windows 7:** an
experimental workflow builds the tier-3 `x86_64-win7-windows-msvc` target with nightly and
`-Zbuild-std`, the window separately so the service's result stands either way; not in releases.

**Alternatives.** A Kotlin Android client (another codebase for what the page already does); a
signed `.xpi` hosted on GitHub instead of AMO (possible later, needs AMO's API keys either way);
keeping Windows 7 on an old Rust (would pin every dependency to 2023).

**Evidence.** Service test: the sign-in page links the manifest; the manifest (standalone, start
`/`, icon) and the PNG icon are served signed out. The Windows 7 workflow on GitHub's runner:
`reidm.exe` (service and CLI, 15 MB) builds, after two fixes — PowerShell split
`-Zbuild-std=std,panic_abort` at its comma (the steps run in bash), and the `windows` crates' import
library is only found for the standard target names (`--cfg windows_raw_dylib`). The window
doesn't: `glutin` fails to compile for the target, so on Windows 7 reIDM is its service with the web
view or the phone page. Nothing was run on Windows 7 itself.

---

## 2026-12-12 — The window in 13 languages (0.23.0)

**Context.** Prism's window comes in 13 languages, Mister's in 87; reIDM's only in English.

**Decision.** **Mechanism:** a `tr("English")` lookup returning `&'static str` (so every egui call
site stays as it was), `trf` for strings with `{placeholders}`, and JSON catalogs per language
(English → translation) built into the program. English is the key, so an untranslated string shows
in English, never as an id. A test scans the source for every `tr`/`trf` literal and fails when a
catalog lacks one, keeps a stale one, empties one, breaks lines differently, drops a `…` (which
promises a dialog) or loses a placeholder — the catalogs can't drift. **Scope:** what everyone sees
— menus, toolbar, sidebar, columns, statuses, the right-click menu, the status bar, common buttons
(115 strings); dialogs' long explanations stay English for now, said so in the guide. **Languages:**
Prism's set less Arabic, plus Russian. Arabic and Persian are left out because egui neither shapes
Arabic script nor lays out right-to-left text: offering them would show disconnected letters in
the wrong order. **Fonts:** egui's own font covers Latin, Cyrillic and Vietnamese; for Japanese and
Chinese the system's CJK font is added as a fallback (Noto Sans CJK, Yu Gothic, Microsoft YaHei,
Hiragino, PingFang), and the window says so when none is found. **System language:** `LC_ALL`,
`LC_MESSAGES`, `LANG`, `LANGUAGE`; Windows' `GetUserDefaultLocaleName`; macOS' `AppleLocale` for an
app started from Finder. The translations were written for reIDM, not taken from Prism's (MIT, but
its strings say other things).

**Alternatives.** Fluent (`.ftl`) with plural rules: right for sentences with numbers, heavy for a
menu bar; the few counts here read as "Всего: {n}" in each language. Machine ids as keys: an
untranslated string would show an id. Bundling a CJK font: 15–20 MB for two languages.

**Evidence.** The catalog test (12 catalogs × 115 strings); language names matched from system
tags (`de_DE.UTF-8`, `zh-Hans-CN`, `pt_PT`, not `zh_TW` or `ar`). Under Xvfb (screenshots checked):
German and Japanese windows, menus to status bar. German's longer labels ran the last tool under
the search box: the box now takes only what the tools leave.

**Follow-ups.** Dialog texts and Options' hints; Traditional Chinese; right-to-left languages once
the toolkit can.

---

## 2026-12-12 — FTP over several connections (0.22.0)

**Context.** Mister Download Manager splits FTP downloads; reIDM's FTP (0.13) used one connection.

**Decision.** For a file of 1 MiB or more on a server that answers `REST 0` with 350, the unfinished
part is cut into as many ranges as web downloads get (or the server's learnt limit), and each range
is fetched by a session of its own: `REST` at the range's start, `RETR`, and reading only to the
range's end — the server sends on to the end of the file, so the session is closed after its range
and a new one opened for the next. Writes are positional into one part file (the same `write_at` the
web path uses); ranges are recorded at checkpoints only after `fsync`, as everywhere. Sessions the
server refuses leave their ranges to the others, and the number it let in is learnt like a web
server's limit. A range whose connection breaks goes back on the list and the next free session
takes it from where it stopped, in the same run. **Asking about REST:** the library only *stores*
a restart offset and sends `REST` with the next `RETR` (and never `REST 0`), so `resume_transfer`
never fails — the single-connection path's "can the server resume?" check had never asked anything.
Both paths now ask with a raw `REST 0`.

**Alternatives.** `ABOR` to reuse a session after its range (servers answer it inconsistently, and a
lost reply leaves the control connection out of step). Several ranges per session by reading on
past the range's end (wastes bandwidth on bytes another session fetches).

**Evidence.** Against the test's own FTP server: a 3 MiB file over four sessions, `REST` at each
quarter, byte-for-byte; a server letting in two sessions — every range fetched through those two,
the limit learnt (2), and the next download refused nothing; a range cut off at 200 kB taken up
again in the same run from where it stopped; a server without `REST` given one plain transfer. 10
runs, and 8 on one CPU, all passed. The two-session test first found each worker holding its old
session while opening the next, so both waited on the server's limit (fixed: closed first).

---

## 2026-12-12 — Statistics, data quota, metered connections, per-site cookies (0.21.0)

**Context.** Mister counts what was downloaded, can pause on metered connections and stop at a data
quota; Prism lets the user choose which sites' sign-in cookies the browser may pass.

**Decision.** **Counting:** progress deltas every three seconds from each running download (plus
each run's last bytes as it ends), so files, videos and torrents all count, partly done ones too;
by local day and by site (www. folded), in `stats.json`, 400 days and 200 sites kept. **Holding:**
one mechanism for both the metered connection and the quota — a reason in the manager; running
downloads are stopped with `requeue`, so they return to waiting rather than becoming *paused*
(which would mean "the user stopped this"), and `pump()` starts nothing while a reason stands;
when it goes, one `pump()` carries on in queue order. Nothing about a hold is saved: on restart the
watch decides again within seconds. **Metered:** what the system says — NetworkManager's `Metered`
over `busctl`, Windows' connection cost through PowerShell — asked once a minute and only when the
option is on; macOS has no such answer, said so in the guide. **Cookies:** applied in the engine's
add paths, before any request is made with them, so every door (reIDM's extension, the other
managers', aria2, the picker, galleries' cookies) obeys one rule; a site covers its subdomains.

**Alternatives.** Counting in the write path (videos and torrents don't pass through it). Pausing
held downloads (the user would then have to resume each). Filtering cookies in each endpoint (one
forgotten door would leak). OS network APIs linked in (a WinRT binding, a D-Bus crate) instead of the
system's own tools once a minute.

**Evidence.** Unit: day, month, total and top sites; progress counted once, a restart not negative,
a run's last bytes counted; NetworkManager's and Windows' answers read. Engine: with a 1 MiB quota a
3 MiB download was held part way and went back to waiting, a new one waited too, and raising the
quota let it finish byte-for-byte, the statistics showing one file and every byte; cookies kept for
a subdomain of an allowed site, dropped for another, in single and batch adds. That test first
showed a run's last bytes were lost when it ended between looks (fixed). Service: the four settings
round-trip (sites trimmed, an unknown mode refused), statistics and their clearing, `hold` in the
status. Window under Xvfb (screenshot checked): Statistics with 30 days and top sites, and the
waiting bar with the quota's reason.

**Follow-ups.** Metered detection on macOS (Low Data Mode has no command-line answer); per-queue
quotas.

---

## 2026-12-12 — The window your way: mini window, speed graph, columns, sidebar, colours, sounds (0.20.0)

**Context.** Prism has a mini window and a per-download speed graph; Prism and Mister let the
list's columns be reordered and hidden, the sidebar trimmed, the accent colour changed, and sounds
played on completion.

**Decision.** All of it is the window's own preference (`gui.json`), not the service's: these
describe one user's window. **Columns:** the table became a loop over `Prefs::columns()` (each
once, *File Name* always), and the table's id includes the layout, so another order starts with
fresh widths instead of mismatched ones. A *Columns…* window with Up/Down rather than dragging
headers, which `egui_extras` doesn't offer. **Accent:** `palette_with` darkens (fills, light-theme
text) or lightens (dark-theme text) the chosen colour in small steps until WCAG's 4.5:1 holds
against white labels and every background — tested for the presets and for white, black, yellow,
cyan and pink. **Sounds:** a chime written as a WAV in code (two rising notes, two falling for a
failure) and any file of the user's, played by the system's player (`afplay`; `pw-play`, `paplay`
or `aplay`; PowerShell's `Media.SoundPlayer` with the path in the environment, never in the
script), at most once every two seconds — no audio library, so no ALSA headers to build against.
**Mini window:** an egui immediate viewport, always on top. **Speed graph:** one sample a second
per running download, five minutes kept in the window, drawn in Properties.

**Alternatives.** `rodio` for sound (pulls in cpal and ALSA development files on Linux CI).
Column drag-and-drop in the header (not supported by the table widget; Up/Down is also
keyboard-reachable). Accent colours as given (a yellow accent would make white labels unreadable).

**Evidence.** Unit: the accent stays readable for 13 colours in both themes; the chime is a valid
WAV of the right length; column preferences dedupe, keep *File Name*, and read an old `gui.json` as
before. Under Xvfb (screenshots checked): a purple accent with columns reordered, *Last Try*
hidden and the grabber section hidden; the Columns and Colours windows; Properties' speed graph;
the mini window (a separate window — under Xvfb, with no window manager, "always on top" has no one
to obey). The mini window first showed a box for its "↓": the window's font has no arrow glyphs,
and torrents' "↑" in the list had the same box; both are words now.

**Follow-ups.** The mini window from the tray menu; remembering its position.

---

## 2026-12-12 — Debrid accounts (0.19.0)

**Context.** Mister Download Manager downloads file hosts' links through debrid accounts
(Real-Debrid, AllDebrid, Premiumize, TorBox, and Mega-Debrid as experimental). Mister is GPL-3.0;
this is written from each service's public API documentation, not its code.

**Decision.** **Resolve at run time, not at add time.** The list keeps the file host's link (its
key, what Properties shows, what Mark of the Web records); each run asks the account for a direct
link, because direct links expire within hours and a download resumed tomorrow must still work.
The run then is an ordinary HTTP download of the direct link — many connections, resume — with the
host's cookies, Referer and authorization dropped, since they belong to the host. **Which links:**
those whose host the service lists as supported (fetched per service, kept six hours), for the
first enabled account that supports it; no account is asked about links it can't take, and a host
both don't list is fetched directly as before. **Waiting:** AllDebrid's *delayed* links and
TorBox's web downloads are polled every 5 s for up to five minutes. **Tokens** live in the
settings file (written 0600 on Unix); the settings answer and `/api/debrid` give only
`token_set`, and a patch that leaves a token out keeps the saved one — so the window can save a
change without ever having the token, and never shows it. The CLI reads a token from standard input
or `REIDM_DEBRID_TOKEN`, never an argument. Mega-Debrid is left out: Mister itself marks it
experimental and its API is the least documented.

**Alternatives.** Replacing the link at add time (expires; a resumed download would fail). Asking
every account about every link (slow, and tells services about links that aren't theirs).
Keeping tokens in the OS keychain (better on a desktop, but a server or Docker install has none;
a follow-up).

**Evidence.** Against a local stand-in for each API: Real-Debrid (Bearer token, form body,
user), AllDebrid (a delayed link polled until ready), Premiumize (a folder, the largest file
taken), TorBox (create, then request); refusals (a hoster error with its code, a 401 pointing at
the token page, a host not supported, a non-http link refused). End to end: a
`www.filehost.example` link (an unreachable host) downloaded through the account byte-for-byte,
named *Holiday Movie.mkv* as the service said, the list keeping the host's link; with the token
refused, the download failed saying so. That test first found the run going back to the host's
link after the probe reloaded the item — fixed. Service: tokens never in any answer, kept when left
out, required for a new service; 404 with no account for a host. Window under Xvfb (screenshot
checked; the token fields were too narrow in the grid, fixed).

**Follow-ups.** Magnets through a debrid account; the OS keychain for tokens.

---

## 2026-12-12 — Image galleries through gallery-dl (0.18.0)

**Context.** Mister Download Manager downloads image galleries through gallery-dl; reIDM had no
way to take a gallery's page.

**Decision.** gallery-dl only *lists* (`--resolve-json`); every file becomes an ordinary reIDM
download, so a 2,000-image profile gets many connections, resume, the queue, the speed limits and
one row each, instead of disappearing into a child process. Names come from gallery-dl's metadata
(`filename`, `extension`), made unique within the gallery; the folder is `Images/<site>/<gallery>`
from the directory metadata (title, album, id, owner), slashes replaced so a title can't make
folders. Each file carries the Referer gallery-dl asks for (`_http_headers`), else the gallery's
page. `ytdl:` entries go through yt-dlp; `text:` entries are skipped. **Getting gallery-dl:** the
project's stable executables are now on Codeberg with GPG signatures only; its official nightly
builds (`gdl-org/builds`, linked from its README) are on GitHub, where the release API gives each
file's SHA-256. reIDM fetches that build (Windows x64/x86, Linux x64, macOS), refuses a file whose
SHA-256 differs, and checks daily, as for yt-dlp; elsewhere the `PATH`'s. A proxy goes to gallery-dl
in a config file readable by this user only (never on the command line), and the browser's
cookies, when given, in a cookies file likewise, both deleted after.

**Alternatives.** Letting gallery-dl download (`gallery-dl -d`): one opaque process per gallery,
no per-file progress, resume or queue. Verifying Codeberg's GPG signatures: an OpenPGP
implementation for one file. Requiring the user to install gallery-dl: Windows users mostly
can't.

**Evidence.** Unit: a listing with a directory message, two files of one name, a `text:` entry,
a `ytdl:` video, a percent-encoded name and a queued child gallery → the right names, folder,
Referers; empty and non-JSON answers refused. Fetching, against a local stand-in for GitHub: a file
whose SHA-256 differs is not installed; a matching one is, with its version stamp. Engine, with a
stand-in gallery-dl script and a local image server: listing (arguments, cookies file removed
after), adding one file into Download Later, adding all and both arriving byte-for-byte in
`Images/examplesite/Trip_ Day 1/`, each with the right Referer, and gallery-dl's own error shown.
MCP: `add_gallery` (twelve tools). Window under Xvfb: 24 files listed and ticked (screenshot
checked); it also showed the *Download later ▾* glyph missing from the window's font, fixed to
*Download later…* (also in #20).

**Follow-ups.** The browser extension's "download this gallery"; gallery-dl's archive (skip what
was downloaded before) for galleries that grow.

---

## 2026-12-12 — RSS and Atom feeds (0.17.0)

**Context.** Mister Download Manager watches RSS feeds and downloads what matches; reIDM had
nothing that looked for new files by itself.

**Decision.** Feeds are a list in the settings (`FeedDef`: address, filter, how often, which queue,
folder), edited all at once like the queues, and checked by the scheduler's existing 15-second
tick when due. What a feed has seen lives apart, in `feeds.json`, so the settings stay small and
a feed's state can be dropped with it. **The first check only remembers** (unless
`take_existing`): adding a podcast must not download its whole back catalogue by surprise.
**An entry is taken once**: its key is the guid or id, else its link, else its title; keys are
remembered per address, so a feed moved to a new address starts again rather than matching
against another feed's keys. **The filter is words, not regular expressions**: every word of
*Titles with* (`a|b` for either), none of *But not*, any case — what people type, with nothing to
escape, and *Preview* shows what it takes before saving. **The link** prefers the entry's file
(enclosure, magnet, media content) to its web page, since a podcast entry's link is a page about
the episode. New entries default to *Download Later* from the command line, so a feed added from a
terminal doesn't start downloads unasked. Parsing uses `quick-xml`, already in the build through
another crate, rather than a feed crate.

**Alternatives.** A feed crate (`feed-rs`): more formats than RSS 2.0, RSS 1.0 and Atom, but a
larger tree for formats nobody uses for downloads. Regular expressions in the filter: more power,
and more ways to write a filter that silently matches nothing. Keeping seen keys in the settings:
every check would rewrite settings.json.

**Evidence.** Unit: RSS 2.0 (enclosure with an escaped `&`, CDATA title, `torrent:magnetURI`,
`media:content`, numeric entities), Atom (`rel="enclosure"` before `alternate`), RSS 1.0
(`rdf:about`), and HTML, JSON and empty bodies refused; the filter; invalid feeds refused
(non-http, duplicates, every < 5 min, a missing queue, a relative folder). Engine, against a
local server: the first check remembers two entries and adds nothing; of two new ones the trailer
is skipped and the episode goes into *Night* paused; nothing new adds nothing; a feed answering
HTML records the error and isn't due again at once; after a restart only the newest is new; a
`take_existing` feed started its entry at once and it finished; deleting the queue moved the feed
to *Download Later*; deleting the feed forgot its state. Service: saved, listed, refused for
`file://`, a failing check is 502 and listed with its error, `all`, 404, preview validation. By
hand: `reidm feed add/preview/check/list` against `python3 -m http.server`, the second episode
downloaded byte-for-byte into Music; the window's *Preview* under Xvfb ticked 2 of 5 entries
(screenshot checked).

**Follow-ups.** Feeds from sites behind a login (cookies); a feed's own speed limit (use a queue).

---

## 2026-12-11 — Named queues, each with a schedule and a speed limit (0.16.0)

**Context.** Prism and Mister both have several queues, each started and stopped by its own
schedule, with its own speed limit; reIDM had one, *Download Later*.

**Decision.** *Download Later* stays as it was — `Item.scheduled`, `settings.schedule`, the old
`/api/queue/start|stop` — and is queue 1. A named queue adds `Item.queue: Some(n)` and a
`QueueDef` in `settings.queues` (schedule, `speed_limit`, `max_concurrent`). Keeping queue 1 as
the old fields means old lists, settings, extensions and scripts mean the same thing, with nothing
to migrate. The queues are edited as one list in the settings, so the window saves them in one
call and a queue left out is deleted. A deleted queue's downloads go to *Download Later* rather
than out of every queue: "nothing is lost" here means they still wait to be started, not that
they start. The speed limit is one token bucket per queue, shared by its running downloads and
taken after the download's own and before the global one, so the lowest wins. `max_concurrent`
is enforced in `pump()`, under the lock that reserves slots. The window's *Scheduler* became
*Queues and schedules…*, one form per queue; menus and the Add dialog show queue choices only
once a queue exists, so the window is unchanged for people who never make one.

**Alternatives.** A queue per download as an id with no "scheduled" flag (cleaner, but every
list, extension and script that reads `scheduled` would change meaning). Limits per queue as
an even share of the global limit (Mister's model): simpler, but people asked for a queue's own
limit. A separate `queues.json` (it would need its own saving and validation; settings already
have both).

**Evidence.** Engine: a queue with a 256 KiB/s limit and one at a time ran its two downloads
one after the other in ≥ 2.3 s, left *Download Later* alone, and on being deleted handed its
download to *Download Later*; bad queues (number 1, names that differ only in case, *Download
later*, a 25:00 start) are refused. Service: made, listed, added into (one and a batch), moved,
started and stopped by number (404 for a missing one), deleted. MCP: `queue` by name, and a
missing queue answers with the queue names. GUI view: each named queue's view and count, and
*Download Later* leaving named ones out. Also fixed two tests that failed now and then on CI: the
test server held a connection slot for 50 ms after a response was sent in full, so the probe
counted against `max_conns` (8 of 12 runs failed on one CPU, 0 of 20 after); and the torrent
restart test read the list before the finished path was saved (flush, as PR #12 does).

**Follow-ups.** Dragging downloads between queues in the sidebar; a queue's own folder.

---

## 2026-12-11 — Remote control from the local network; reIDM in Docker (0.15.0)

**Context.** Mister Download Manager can be run on a server and controlled from a phone. reIDM's
web view answered only `127.0.0.1`, with the API token embedded in its page — fine for this
computer, unusable from another.

**Decision.** A separate listener (`remote.rs`), off by default, started by `listeners.rs` like
aria2 RPC, on every IPv4 address — and a check of every request's peer address: loopback, private,
link-local or CGNAT (Tailscale), else 403. Checking the peer rather than choosing interfaces means a
router forwarding the port can't bring the internet in, and a container's bridge network works.
Sign-in is a password, stored as a salted PBKDF2-SHA256 hash (100,000 iterations; written on
`sha2` with a test against RFC 7914's vector rather than another dependency), compared in
constant time, five wrong ones per address per minute; the session is a random cookie,
`HttpOnly; SameSite=Strict`, kept in memory (a restart signs devices out; so does a new password,
since the listener restarts on it). Cross-site requests: every change needs `X-Reidm-Remote`,
which a page of another site can't send without a preflight that is never answered, and a
same-page `Origin` when there is one. What a device may do is deliberately less than the window:
add (web, FTP, magnet), list, pause, resume, restart, remove keeping files — nothing that opens or
deletes files on this computer, changes settings or stops reIDM. The settings API takes the
password and stores only the hash; it never answers either, only `remote_password_set`.

A server sets it up from its environment (`REIDM_REMOTE`, `REIDM_REMOTE_PORT`,
`REIDM_REMOTE_PASSWORD`, applied at each start; the password re-hashed only when it changed, so a
restart doesn't sign devices out). `packaging/docker/Dockerfile` builds only `reidm` (no window),
with ffmpeg, running as uid 1000, `/data` and `/downloads` as volumes.

**Alternatives rejected.** Serving the existing web view to the LAN with its token (anyone on the
network could read it from the page). HTTPS with a self-signed certificate (phones warn loudly
and people click through; the local network and a password are what MDM and Prism offer too).
Pairing codes (a password works from any browser, with nothing to install).

**Evidence.** Unit tests: which addresses are local (IPv4, IPv6, mapped), the PBKDF2 vector and
salted hashes, the same-page rule. A web test over real HTTP: on without a password says so; a
short password is refused; the hash never in the settings answer or the file's plain text;
signed out gets the sign-in page and 401; a wrong password sets no cookie; the right one sets an
`HttpOnly; SameSite=Strict` cookie; a change without the header is 403, with it adds; `file://` and
`open` are refused; the sixth guess in a minute is 429; off, an open connection gets 503 and the
port closes. `tools/remote-test.mjs`, the page in Chromium: **8/8** — set up from the environment,
the sign-in form, a wrong password said, the list, a pasted link downloaded byte for byte and shown
done, another site's form and `fetch` in the same browser adding nothing, sign-out. The Docker image
built (782 MB, two compile jobs) and ran: signed out 401, signed in, a download added through
remote control finished whole into the `/downloads` volume.

## 2026-12-11 — AI models from Hugging Face; portable mode (0.14.0)

**Context.** The owner asked for all the other projects' features. Prism downloads models from
Hugging Face by name; all three have a portable build.

**Models** (`hf.rs`). The Hub's `/api/models/<repo>/tree/<rev>?recursive=true`, every page (it
pages with a `Link` header), gives each file's size and, for large files, the SHA-256 Git LFS
keeps. The pick is what a person would take: one GGUF quantization (Q4_K_M, then the nearest
common ones, else the smallest; a split model whole), else the weights in the first format of
safetensors, bin, pt… with everything that isn't weights. Patterns override it, and a link to one
file is that file. Each is a plain reIDM download — so many connections, resume, the queue — with
the SHA-256 as its checksum, which reIDM already checks: a mismatch fails the file and keeps it.
A gated model's token became a new `Request::authorization`, sent as `Authorization` (reqwest
drops it on the redirect to the CDN's other host) and hidden from every API answer like the
cookies. The token is read from `HF_TOKEN`, never taken on the command line, where other users
could see it. The window lists the files with the pick ticked; the CLI's `--list` marks them.

**Portable.** A `portable` file beside the programs: `default_data_dir` is `data/` there and the
default download folder `Downloads/` (reidm-host follows the same rule, and the test keeping the
two equal still holds), sign-in start is unavailable, and the service registers no browser helpers
— a USB copy leaves nothing on the computer. A marker file rather than a command-line switch: a
switch would have to be passed by every way reIDM is started (the browser's helper starts the
service too). The Windows release gains a portable zip.

**Evidence.** Unit tests: names and links, the pick (GGUF quantizations, split models, weight
formats, patterns in folders), addresses encoded per segment, the portable marker. `tests/hf.rs`
against a stand-in Hub: a two-page list, one quantization downloaded byte for byte and checked
(`checksum_ok`), the token on every request; a file whose published SHA-256 is wrong fails; a gated
model's error names `HF_TOKEN`. Portable by hand: a copy with the marker, started with an empty
HOME that has a Chrome profile, kept `data/` beside itself and wrote nothing to HOME.

## 2026-12-11 — FTP and FTPS; archives extracted (0.13.0)

**Context.** Items 6 and 7 of the review. reIDM's README listed "No FTP" among its limits; Prism and
Mister both download over FTP. Mister extracts archives after downloading them.

**FTP.** `ftp.rs`, on `suppaftp` 13 (MIT/Apache, tokio and rustls with ring, as reIDM already
uses): one connection, `TYPE I`, `REST` to resume. Not split: FTP servers rarely allow several
logins from one client, and the ones that do gain little over one stream on a local line. FTP has
no `ETag`, so `SIZE` and `MDTM` stand in: recorded on the first run, checked on every resume, and
a difference is `ChangedOnServer` — never continued, as for HTTP. Progress is recorded only once
it is on disk, as everywhere else, and *before* the server is asked how the transfer ended: the
test server's `426` after a cut-off made the first version drop the bytes it had (caught by the
resume test). A captured FTP download is checked by signing in and asking its size, as an HTTP one
is probed. `ftps://` is explicit FTPS with the web's certificate roots; credentials come from the
address, `anonymous` otherwise. Prism's and Mister's translators and aria2's `addUri` take FTP
addresses now; tests that used `ftp://` as an unsupported example use `gopher://`.

**Archives.** `extract.rs`: ZIP (the `zip` crate, deflate only) and tar.gz (`tar` + flate2) by
reIDM, everything else by 7-Zip when it is on the system (`-p` with no password so an encrypted
archive fails rather than waits; `-snl-`; `--` before the name; links it made are removed after).
Into a new folder beside the archive, which is kept: deleting a user's download is not something
an extractor should do. Entries are placed through `safe_path` (no `..`, roots or drive letters),
links skipped, the declared size checked against the free space less what Options keeps free, and
a failed extraction's folder renamed `(incomplete)` so half an archive doesn't pass for all of it.
Automatic after a download when *Extract archives when they finish* is on; by hand from
Properties, `reidm extract`, or `POST /api/downloads/{id}/extract`. The item's `extracted` says
how it went.

**Evidence.** FTP, against a small FTP server in `tests/ftp.rs`: a signed-in download byte for
byte (and a wrong password failing with its reason); a transfer cut off at 300 kB failing with its
bytes kept, then resumed with `REST` to the exact file; a file replaced on the server between the
two refused. Extraction: unit tests for names, volumes, hostile paths, ZIP (with `../evil.txt`),
tar.gz with a symlink to `/etc/passwd`, the free-space refusal, and 7-Zip's arguments with a
stand-in; an engine test downloads a ZIP with the setting on and finds it extracted beside it,
the escape entry skipped and the archive byte for byte. Not tested: FTPS against a real server
(the test server is plain), and real 7-Zip (none on this machine; its arguments are checked).

## 2026-12-11 — Servers' connection limits remembered; subtitles, SponsorBlock, FLAC; Mister's quality menu (0.12.0)

**Context.** Items 4, 5 and 8 of the review: Prism and Mister both remember a server's connection
limit; Prism saves subtitles and cuts sponsors; Mister's extension has a quality menu over videos
that 0.9 answered with "use the window".

**Decisions.**

- **Connection limits** (`hosts.rs`). A connection refused with 429/503 while others work was
  already handed back; now the number still working is learnt for that host, only ever lowered,
  kept two weeks in `hosts.json` (then the server is asked for the full number again, in case it
  allows more), and a run opens no more than that. Only refusals teach: a broken line says nothing
  about a server's limit. The learning happens outside the plan's lock, since it writes a file.
- **Subtitles and SponsorBlock** are settings for every video, not per-download fields: no stored
  request changes shape, and they are what people set once. Languages are filtered to language
  codes before they reach yt-dlp (`--exec` typed into the field is dropped, not passed). Subtitles
  go beside the video rather than embedded, so no ffmpeg is needed for them; SponsorBlock cuts need
  ffmpeg, so a YouTube video with it on fetches ffmpeg as merging does, and without one it is
  skipped rather than failing the video. The Advanced grid gained a text kind for the languages.
- **Mister's quality menu** is three messages — look up, poll, pick — each a separate start of the
  host, so the look-up lives in the service (`lookups.rs`): yt-dlp runs in the background, the
  choices are kept with the request's cookies and referrer, a pick adds the download. Two at a
  time and ten minutes, as that extension expects; tokens are hex, checked by the host before they
  become part of a path.

**Evidence.** Engine test: a server allowing two connections refuses the first download's extra
ones, the limit is learnt, and the second download from it is refused **zero** times. Media test
with the stand-in yt-dlp: `--sub-langs en,pt-BR,x`, `--write-auto-subs`, no `--exec`, SponsorBlock
exactly when ffmpeg is there, none of it once off. Real browser, Mister's extension: look-up, poll,
pick, and the chosen 720p downloads through a stand-in yt-dlp in the service's tools folder —
the three extensions now pass **29/29**.

Imitated machines (`tools/profile-test.mjs`, potato and laptop only: the desktop profile is
unlimited and this host runs other work), every file byte for byte and the SIGKILLed one intact:

| | potato (half a core, 256 MB) | laptop (two cores, 1 GB) |
|---|---|---|
| big 1024 MiB: MiB/s | 332 | 955 |
| big: CPU s per GiB | 0.9 | 0.7 |
| big: peak memory (resident) MiB | 16.9 | 16.3 |
| crash 512 MiB: transfer lost to SIGKILL, seconds | 2.4 | 4.2 |
| small 300×2 MiB: files/s | 116 | 231 |
| list 20000: seconds to add | 3.9 | 1.8 |
| list: memory (resident) MiB | 73.5 | 89.0 |
| list: one full rows fetch, ms | 60.0 | 51.0 |

Adding the 20,000-item list took longer than the table above this one records (0.9 s and 0.4 s).
`main` built and measured back to back on the same host under the same load took **4.1 s** on
potato, this branch 4.0 s: the machine's load, not this change.

## 2026-12-11 — reIDM for AI agents: `reidm mcp` (0.11.0)

**Context.** Prism and Mister Download Manager both serve AI agents over the Model Context
Protocol; third on the review's list. reIDM's API already had every call needed.

**Decision.** `reidm mcp`: an MCP server on stdio (newline-delimited JSON-RPC), protocol versions
2025-06-18, 2025-03-26 and 2024-11-05, ten tools in `mcp.rs` mapped onto the same API calls the
command line makes, with the token the command line reads. It starts the service when needed, as
an agent can't be expected to. Answers are one plain line per download plus `structuredContent`;
a link that can't be added is a tool error with the service's reason. Video sites' pages get yt-dlp
by default, a `quality` of `best`, `audio` or a height picks the format.

- **No deletion.** *remove* never purges: an agent that misunderstands must not cost a file.
  Prism made the same choice.
- **No extra switch.** Prism asks the user to allow agents in its settings. `reidm mcp` is a
  program the user adds to their agent themselves, with the same rights as the `reidm` command
  they could run; a second switch would add nothing but a step.
- **Speeds** come from progress between two looks, kept for the session, as in aria2 RPC.
- **stdout.** The command line's log lines went to stdout; under MCP that would corrupt the
  protocol, so they go to stderr for every command (where logs belong anyway).

**Evidence.** 4 unit tests (handshake and version choice, the tools' schemas, adding files and
videos and refusals, listing/waiting/acting, rates). `tools/mcp-test.mjs`: **14/14** against a real
service it has to start itself — files byte for byte, a paused and resumed slow download, the
limit and status, remove keeping the file, nothing on stdout but protocol. Its `--sdk` check (the
official MCP TypeScript client) was not run here: running that downloaded package was refused by
this session's safety rules.

## 2026-12-11 — aria2 RPC and Click'n'Load (0.10.0)

**Context.** The two ways Mister Download Manager takes downloads from software that isn't its own
extension, and the first two items of the review's list: every add-on made for aria2, AriaNg and
NAS tools speak aria2's JSON-RPC; link sites speak Click'n'Load. MDM is GPL-3.0, so both were
written from aria2's manual and the Click'n'Load form posts, not from its code.

**Decision.** Both listen on `127.0.0.1`, off by default, started and stopped by `listeners.rs` as
their settings change. aria2: the manual's methods mapped onto the `Manager`, over HTTP (POST,
GET without JSONP) and WebSocket with the notifications; GIDs are download numbers in hex; every
call needs a secret, made when the feature is first turned on, compared in constant time; extension
origins may read answers, web pages only with *Let web pages use it* (AriaNg in a tab), and a
rebound host name is refused. Click'n'Load: `/flash/add` and `/flash/addcrypted2`; the key
"function" is parsed for its hex literal and never run; the links become a list in *Links from the
browser*, because any page can post them — the picker 0.9 added is what makes Click'n'Load safe to
offer at all.

Points that needed a decision:

- **Speeds.** The engine counts bytes, not rates; aria2 front-ends ask about once a second. The
  speed is worked out from progress between two calls (≥ 0.5 s apart, nothing after 10 s unasked),
  which costs nothing while nobody asks.
- **Turning a listener off** must stop it for connections already open (a WebSocket, a keep-alive
  connection holding the old secret): each listener has an `alive` flag its handlers check, and the
  task is aborted and awaited so a restart can take the same port.
- **A taken port** (aria2 itself on 6800, JDownloader on 9666) is not an error of the service: it
  is reported in `/api/status`, `reidm aria2` and the integration window.
- **Destructive calls.** `remove` keeps the file, as aria2 does; `purgeDownloadResult` takes
  finished and failed downloads off the list (AriaNg's *Clear stopped*), files kept; `shutdown`
  is refused.
- **A download that starts and finishes between two looks** still sends `onDownloadStart` before
  `onDownloadComplete`, as aria2 always does (the browser test caught its absence).

**Alternatives rejected.** Bundling aria2 (another engine, another download list). Running the key
function in a JavaScript engine (it is code from any web page; every site seen uses a literal).
Click'n'Load starting its downloads, or putting them in *Download Later* (a page could fill the list).

**Evidence.** 9 unit tests (secret, options and headers, multicall and batches, refusals, rates,
every listed method answers; key parsing, AES, offers), 2 web tests over real HTTP (settings turn it
on and off, origins, rebinding, the GET form, a short secret refused, a taken port reported).
`tools/aria2-cnl-test.mjs`: **21/21** — the CLI, aria2 over WebSocket and HTTP with byte-for-byte
files and the cookie, notifications, pause/unpause/remove/purge, multicall, the GET form; and
Click'n'Load from a real page in Chromium, encrypted and plain, waiting until picked. The
`--ariang` check (the real AriaNg in a tab) was not run here: running that downloaded web app was
refused by this session's safety rules; it is left for a person to run.

## 2026-12-11 — Other download managers' extensions work with reIDM (0.9.0)

**Context.** The owner asked for features from three open-source download managers — Prism (MIT),
Mister Download Manager (GPL-3.0) and Awesome Downloader (MIT) — and for reIDM to work with their
browser extensions. All three extensions reach their app through a native-messaging host of the
app's own name, which makes them answerable by any program registered under that name for their
IDs. This is not the compatibility layer 0.8.0 removed: that one was built from a closed product's
decompiled extension; these protocols are open — Prism documents its own — and were implemented
from their message formats, with no code of those projects in reIDM (MDM's GPL forbids copying
into MIT code; talking to its extension is interoperability). The full comparison is in
`docs/reviews/2026-12/other-download-managers.md`.

**Decision.** `reidm-host` gains `compat/`: the browser names the caller, `compat::caller` maps it to
a protocol, and each message is translated into the requests reIDM's own extension makes
(`/ext/add` with `verify`), plus three token-guarded ones (`/api/media/info`, `/api/offers`,
`/api/window/show`). The service registers the three host names at every start **only where the
app isn't installed** — the rule MDM itself follows: a manifest naming an existing other program,
in the user's folder or the system's (HKCU or HKLM, both views, on Windows), wins; one naming a
program that is gone is replaced and kept as `.before-reidm`. A user who has both keeps the other
app's extension with that app.

Three things the protocols forced:

- **Prism waits 5 s** for a captured download's answer, then lets the browser download it. reIDM's
  check can take 12 s, so a slow server could end up downloaded twice. `/ext/add` takes
  `within_ms`: the service drops its own check and refuses before the caller gives up (4 s for
  Prism, 19 s for Mister's 30 s).
- **A page's links are not downloads.** Prism's `batch` and MDM's `links` carry every link of a
  page; their apps show a picker. They now wait in the service (`offers.rs`, in memory, bounded,
  an hour) and the window's new *Links from the browser* shows them, files ticked. The same
  window will serve Click'n'Load, which any web page can call: nothing reaches the download list
  without the user's click.
- **Awesome Downloader's YouTube** sends the player's own stream addresses or a SABR session. Both
  expire and SABR is the player's private protocol, so its choice becomes a yt-dlp download of
  the same video (from the page's address, or the session's video ID) by the same format numbers.

The window has to come forward for the picker and for *Open Prism*: it marks its `rows` polls with
`X-Reidm-Window`, the service counts show requests in `/api/status`, and the host starts
`reidm-gui` when no window polled in 15 s. Mister's video button downloads the best quality: its
quality menu needs the look-up to live in the service across one-shot host processes, which is a
follow-up. yt-dlp now gets `--referer` from the request, which all three extensions' streams need.

**Alternatives rejected.** One host binary per protocol (three more programs to sign, package and
keep registered; the caller already says who it is). Deciding the protocol from the message's shape
(an unknown extension admitted under one name could then speak another's protocol). Starting a
page's links at once, or as *Download later* (hundreds of web pages in the list). Building Prism's
extension for the tests (its build runs its own npm scripts; the published zip is used instead).

**Evidence.** Unit tests: 34 in `reidm-host` (each protocol against a stand-in service, the caller
rules, the 1 MiB answer limit), 6 new in `reidm` (registration: another app's working manifest kept,
a stale one replaced and backed up, an app installed for everyone wins, Awesome's unpacked ID found
in a profile; offers bounded and cookie-free), 4 new web tests (deadline, offers, window, setting),
2 in the window. Real browser, `tools/other-extensions-test.mjs` in Chromium 160 with Prism's
published extension 1.3.1, MDM's and Awesome Downloader's unpacked extensions: **25/25** — each
extension's downloads reach reIDM byte for byte with the page's cookie and the browser keeps
nothing, a web page named like a file stays with the browser, Prism's and MDM's hellos name them in
the status, links wait until picked, Awesome's ordinary downloads stay with the browser, and a
stopped reIDM is started by the first message.

**Follow-ups.** aria2 JSON-RPC and Click'n'Load (MDM's; from aria2's manual and the CNL description,
not MDM's code), an MCP server, MDM's quality menu, per-host connection memory; see the review.

## 2026-10-26 — The third-party extension support leaves, and the review's 15 findings are fixed (0.8.0)

**Context.** The owner asked for the decompiled reference material to leave the working tree
(history stays, as it always would) and for every company-name mention to go, with reIDM presented
as Zektopic's own work. The same pass ran a high-effort review over the extension, the torrent
engine, the API client and the service: 15 findings, all confirmed by the reviewer, several of them
serious (torrents over their speed share, deletions that kept files, two adds taking one torrent,
incognito cookies from the wrong profile).

**Decision.** The compatibility layer for the other download manager's browser extension is
removed whole: its WebSocket server (`ws.rs`, `session.rs`), its protocol crate, `.ef2`
import/export, the official-extension patcher, its native hosts and their packaging entries, and
the reverse-engineering documents and tools. reIDM now speaks only to its own extension over the
HTTP API and `com.zektopic.reidm`. The CHANGELOG and DEVLOG keep their history, but the current
docs, UI and comments carry no company name and no dead references.

**The review's fixes.** Each was verified before changing anything; the two that needed a design
change are worth naming. Torrents: the 500 ms share update now compares against the last values
before touching librqbit's limiter (setting the same limit rebuilt a full burst, letting torrents
run 2–3× over their share); a removal is registered by info hash the moment it starts, so a
re-add waits for it, and the same hash is checked again under the lock that records it. Files
recorded in the list are deleted directly when the engine has no copy to ask (a finished torrent
after a restart), with empty directories pruned and nothing else touched. The rest: the dialog
timer is armed when a request is shown, the saved extension status is read back at worker start,
the sending frame is the referrer, failed manifests retry after 30 s, in-page navigation clears
the tab's cache, the shadow-root walk is on-demand, the grabber carries its incognito flag, bulk
actions get a 300 s client, `reidm get` locks and keys its state, quit advice is platform-specific,
and a stopping service's lock is waited for.

**Evidence.** 94 core unit tests + 39 engine + 15 torrent + 33 compat + the rest of the workspace
pass; the real-browser suite is **109/109** (including the button flow, the shadow-root player and
the YouTube-shaped page); `tools/api-test.mjs` passes; clippy with Rust 1.99.1 is clean on Linux,
Windows and macOS targets; the Firefox build's shim self-test passes and `web-ext lint` reports 0
errors. The `AutoCleanDir` test cleanup already in the working tree was kept and passes.

## 2026-10-26 — The video button, proved end to end; and shadow roots (0.7.1-rc4, extension 1.9.0)

**Context.** The user asked for the extension to detect a video and show it in *Download with
reIDM*. The button, its closed-shadow UI and the picker already existed, but the browser suite
only checked the data behind them (the page hook's answers and the per-tab media store), never the
visible flow — and the page scan and the picker used `document.querySelectorAll`, which cannot see
a `<video>` inside a web component's shadow root; media events from one do not reach the document
either. That is a real detection gap on sites whose player is a custom element.

**Decision.** `content.js` scans open shadow roots (to depth 8) and observes each one it finds, so
changes inside it are seen as well as its current contents; the MAIN-world hook's on-demand answer
walks the same roots, so the picker lists a shadow-root video. Closed roots stay out of reach by
design. The browser suite gained the end-to-end button checks — the button appears inside the
video's box, opens, lists the video the page plays, asks, and reIDM receives the file — plus a
web-component fixture. The hand-over check turns the dialog on for its one hand-over because the
rest of the suite runs with it off.

**Alternatives.** Asking sites to keep their player in the light DOM (not theirs to do); walking
every element on every mutation (costly on a busy page — the shadow walk is limited to the tree
being scanned, and the scan is already debounced and run in idle time).

**Evidence.** 107/107 browser checks, including the new button and shadow-root checks. The
shadow-root fixture's video is reachable only through `shadowRoot`, so its passing check is the
new walk working; the gallery check covers the whole hand-over from the button to reIDM.

## 2026-10-26 — A magnet's description waits for peers, not two minutes (0.7.1-rc3)

**Context.** On the user's Windows PC a magnet download showed *Failed* with "the torrent engine
did not answer within 120s". The list records the error, and the log shows the download begun at
10:47:19 and failed at 10:49:19 — exactly the two-minute bound. A magnet carries only its info
hash: before it can be fetched, a peer must describe it (name, files, sizes, piece hashes).
`add_to_session` asks librqbit with `list_only: true`, and librqbit waits for that peer until the
peer stream ends — for a quiet swarm, a long time. The 120 s `OP_WAIT`, added in the hang audit
for engine calls that should answer, was applied to this wait too.

**Evidence it was the bound, not the machine.** With the installed 0.7.1-rc on the same PC and
network, a public-domain magnet (Big Buck Bunny) described itself in about a second and downloaded
276 MB in 52 s from up to 31 peers. The service log showed the TCP listener and DHT up, with no
firewall error, so DHT, trackers, the dual-stack sockets and the firewall were fine. Asked from
the same network for ten minutes, with DHT and the link's own trackers, the user's magnet got no
description at all: that swarm appears to have nobody left to serve it. The longer wait does not
rescue a lifeless torrent — what it guarantees is that a healthy but quiet one is no longer failed
at two minutes, and that a lifeless one ends with an explanation instead of an engine error.

**Decision.** A separate `METADATA_WAIT` of 30 minutes bounds only the magnet's description, not
the engine calls: session start and the real add keep `OP_WAIT` (120 s). The row says *Asking
peers for the torrent…* meanwhile; after 30 minutes it fails with what to check (nobody sharing
it, a firewall or VPN) and that *Resume* keeps looking. Both waits stay inside `unless_stopped`,
so Pause and Remove act at once. A description that took over a minute is logged with its time.
The service's default log filter now includes `librqbit=warn`, so the next torrent report carries
the engine's own warnings (a corrupt piece from a peer, a failed announce) instead of silence.

**Alternatives.** Leaving the 120 s bound (keeps failing magnets that merely met a quiet swarm);
waiting without any bound (a torrent nobody shares would hold one of the four download slots for
ever, and the row would never say why); giving metadata a state of its own outside the concurrency
slots (the better long-term shape, but it changes the scheduler; deferred); retrying a failed
magnet automatically (unexpected traffic, and failed HTTP downloads are not retried either).

**Tests.** A new offline test, `a_magnet_link_gets_its_description_from_a_peer`, adds a magnet with
no `.torrent` bytes and a local seeder as its only peer: reIDM asks it for the description, keeps
it, and downloads the file. On the Windows PC the fixed build kept a magnet nobody shares
*Running* past 130 s (the old one failed at 120 s), paused it in 277 ms, and then downloaded the
live public-domain magnet to completion. The workspace tests and clippy (Linux, Windows and macOS
targets, Rust 1.99.1) pass.

**Follow-ups.** The *Add torrent* window still gives its choose-files lookup two minutes, because
it is an interactive dialog; *Download all* beside it adds the magnet straight away with the long
wait. A later release could move metadata resolution out of the queue slots (a *Resolving* state)
so four quiet magnets cannot hold the queue.

## 2026-10-26 — An update replaces an older service that is still running (0.7.1-rc2)

**Context.** On the user's Mac the window showed *"the service answered 405"* and no list right
after installing 0.7.1-rc over 0.7.0. The 0.7.0 background service was still running from the old
app — closing the window does not stop the service — and the new window used it. The window's list
request is `GET /api/downloads/rows`; 0.7.0 has no such route, and its `/api/downloads/:id`
accepts DELETE only, so the request matched that path and axum answered **405**.

**Decision.** `ensure_daemon` now asks `/ext/ping` for the service's version. A service of another
version is stopped and replaced: its PID comes from `lsof -t -iTCP:<port> -sTCP:LISTEN` (Unix) or
`netstat -ano` (Windows), is checked with `ps`/`tasklist` to be a reIDM binary, and is sent
SIGTERM (a 0.8 service answers by flushing its list) — SIGKILL only if it will not go. The window
then starts the service beside itself; both versions share the data folder, so the new service
carries on from the list on disk. If the stop fails, the window says which process to quit and how
(`pkill -x reidm`), and a 405 from the rows request now produces that explanation rather than the
bare status.

**Alternatives.** A message only (leaves the user stuck); asking the old service to shut down via
`/api/shutdown` (0.7.0 has no such route, and a 0.8 one requires the window's token); `pkill -x
reidm` unconditionally (could stop another instance with its own data folder).

**Evidence.** A stand-in 0.7.0 service on 61002 (ping says 0.7.0, rows answers 405): the new
window stopped it, started the real service (its log shows the ports and the staged extension), and
showed a Ready window with the list instead of the 405. 47 GUI tests and clippy on Linux, Windows
and macOS pass. The Mac itself remains the user's to confirm.

**Follow-ups.** A login item left by the old app can start the old service again; removing it is
the user's (“Start reIDM when you sign in” in Options points at the current app).

## 2026-10-26 — The real Windows PC, tested (0.7.1-rc)

**Context.** The user's Windows 11 PC came back online. `0.7.1-rc` was installed over 0.7.0 and
the service and window were started in their desktop session as the user (session 1, not from the
elevated SSH session); the test downloads were removed afterwards.

**Evidence.**
- A 2 GiB download from a deterministic LAN server completed and **matched its SHA-256**. Windows
  marked it as from the internet (`Zone.Identifier` with `ZoneId=3` and `HostUrl`); removing it with
  purge deleted the file.
- With that download running, `/api/downloads/rows` answered in at most **15 ms** with no errors,
  and three cycles of 100 adds and 100 purges took **19–24 ms** each — the playlist-add/delete
  scenario that used to hang.
- `powercfg /requests` showed the reIDM service holding a SYSTEM request during the transfer; it
  was released after.
- When-done (*exit*): the countdown started only after the download finished (`fires_at` set), and
  `when-done/cancel` cleared it.
- A YouTube download with the picker's real *Best* selector finished as a **635,505-byte MP4** and
  was purged — the video path behind the reported 404.
- `reidm.log` was written; the staged extension is **1.8.0**; the Firefox native host was
  registered on Windows (`com.zektopic.reidm`, `reidm@zektopic.in`).
- The tray icon's hidden `tray_icon_app` window exists in the window process.

**Not observed.** The tray icon/menu and the completion fallback window while a full-screen game
covered and occluded the window: an occluded egui window stops painting, so it did not process the
completion during the test. Both paths were exercised on Linux with the real service; the user can
confirm them visually with the window visible. The user's Edge still has extension 1.5.0 loaded
until it is reloaded, and macOS remains untested (no Mac access).

**Follow-ups.** None in the code from this run.

## 2026-10-26 — Extension 1.8.0: Firefox, and the 0.7.1-rc release (PR #10)

**Context.** The user's Mac showed extension **1.5.0**'s console error *"Unsafe attempt to load URL
…/inject.js"* (reIDM 0.7.0 stages 1.5.0) and asked for the extensions to run smoothly and work in
Firefox. The inject error and the YouTube format bugs were already fixed in 1.6–1.7; a Firefox
build was genuinely missing. The user also asked for the release candidate to be called
**0.7.1-rc**.

**Decision.** One source tree, with a Firefox build made by `tools/build-firefox-extension.mjs`:
- `tools/firefox-shim.mjs` is prepended to every script and `chrome.` is renamed to `reidmApi.`.
  Firefox gives promises on `browser.*`; this code mixes awaits with Chrome-style callbacks and
  `runtime.lastError`. The shim returns promises when awaited, calls callbacks when given, sets
  `lastError` for them, and passes event objects through untouched.
- The Firefox manifest is a Firefox one: an event page with module scripts (Firefox has no MV3
  service workers; `background.scripts` + `type: module`, Firefox 112+), the gecko ID
  `reidm@zektopic.in` (which the native host now admits), `data_collection_permissions`
  (`browsingActivity`, `websiteContent` — what is handed to reIDM on this machine), and
  `strict_min_version` 128, the first Firefox whose registered content scripts take
  `world: "MAIN"`, which the page hook needs.
- `inject.js` stays a registered content script, not a web-accessible resource: the same
  `scripting.registerContentScripts` call as Chromium, so pages cannot probe for it. This is also
  why the 1.5.0 script-tag path was not brought back.
- Firefox has no `onDeterminingFilename`; the worker's existing non-Chromium path pauses a
  download on creation and offers it, cancelling the browser's copy when reIDM takes it and
  resuming it when declined. A tiny file can finish first and stays with Firefox; documented.
- Native host: `com.zektopic.reidm` now has a Firefox manifest (`allowed_extensions`) on
  Linux/macOS and in the Windows registry, alongside the Chromium `allowed_origins`.

**Alternatives.** A separate Firefox fork (rejected: drift); a web-accessible `inject.js` plus a
script tag (rejected: pages can probe it, and it is exactly the error the user reported); requiring
Firefox 140 for the data-permission key (rejected: the extension works from 128; the key is simply
ignored below 140, which the linter notes).

**Release naming.** `Cargo.toml` and the changelog's top section are **0.7.1-rc** — the user's
requested release name; the extension keeps its own version 1.8.0. `release.yml` now marks
hyphenated tags as GitHub prereleases, and its Linux job runs on GitHub's `ubuntu-22.04` because
the self-hosted runner `manupa-hnx` was offline (the .deb is built there; local equivalents pass).

**Evidence.** `web-ext lint`: 0 errors, 2 expected warnings (the data key's Firefox 140 note).
Headless Firefox under Xvfb installs the temporary add-on and its background pings
`/ext/ping?v=1.8.0` (verified against a throw-away endpoint). The Chromium browser suite passes
100/100, 48/48 and 20/20 on the 1.8.0 sources. The `reidm` tests (39, including the new Firefox
host test) and clippy pass. A real YouTube download through the service with the extension's own
*Best* selector (its fallback chain, not plain `best`) completed as a 635 KB MP4 — the 1.5.0-era
video failure is not reproducible on this RC.

**Release note.** The first tag run built all three jobs, but its publish step tried to upload the
unpacked `dist/firefox-extension/` directory as a release asset and failed. The workflow now
uploads files only and the Linux job removes the folder; the tag was moved to that commit so the
release is built by the fixed workflow.

**Follow-ups.** AMO signing is left to the user or the release process; Firefox's tiny-download
race is inherent to its API.

## 2026-10-26 — A service log on disk, for the next report (0.8.0, PR #10)

**Context.** The 0.7.0 hang report arrived with no logs: the service was started by the window (or
a login item), so its `tracing` output had no terminal to go to. A recurrence on Windows or macOS
would be as hard to diagnose.

**Decision.** The daemon writes the same events to `reidm.log` in its data folder as it prints to
stderr, through a small `MakeWriter` in `crates/reidm/src/logfile.rs`: opened lazily, 0600 on Unix
(a log can hold addresses and paths), rotated at 5 MB into `reidm.log.1` (about 10 MB at most). The
writer holds its lock for a whole event, so lines from different threads never interleave. CLI
commands keep to stderr: several can run at once, and two processes appending to one file would mix
their events. If the folder cannot be written, logging falls back to stderr and the daemon still
starts.

**Alternatives.** `tracing-appender` (rotates by time, not size, and adds a dependency). A log
viewer in the window (a larger feature; the file can be attached to a report). Unbounded logging
(rejected: fills disks).

**Evidence/tests.** `logfile.rs`: the file stays at or below the cap, `.1` is kept, a new process
appends, a missing folder is made on the first event, and the mode is 0600. A live daemon wrote its
startup lines to `reidm.log` with mode 600. TROUBLESHOOTING's *Getting more detail* now says where
the file is.

## 2026-10-26 — Hang report: no folder reads under the list's lock, and a moving note (0.8.0, PR #10)

**Context.** The user reported that 0.7.0 on Windows and macOS freezes after a while — window and
service, a beach ball on the Mac, fewer than 100 downloads, mostly with large downloads and after
downloading a playlist then deleting it — and only a restart recovers. Reading tag `v0.7.0`
confirms four causes, all already fixed on this branch: `save()` held the list lock across a
pretty-print and disk write every 3 s and on every add/remove; the window called the API
synchronously on its UI thread, one DELETE per selected item; the HTTP client had no
response-header or read timeout, and Pause could not wake a waiting request; stopping yt-dlp waited
without a deadline. A [separate review](reviews/2026-10/hang-audit.md) of the current code found
one residual of the same kind: adding downloads read the destination folder — `exists()` twice per
name, more on collisions — **while holding the list and live locks**. On a slow or synced folder
(OneDrive, iCloud, a network share) every checkpoint, torrent progress update and API handler then
waits on that lock: the same class of freeze.

**Decision.** Names for new downloads are worked out before the locks: `free_names` reads the
folder and returns up to eight free names, and under the lock `place` takes the first one the list
has not already claimed. The old in-lock search remains only as the fallback when the list has
claimed all eight (many downloads of one file name). The same is done when the server's name
arrives on a download's first run. A media re-download's leftover scan (`read_dir`) moved out of
`reset_item`, which runs under the lock, into `Effects`, applied after the lock is released. The
cross-drive final copy now sets a row note, *moving the finished file to the download folder*: a
multi-GB copy can take minutes and otherwise looks like a hang at 100%. Torrents get the same
treatment: where a torrent's folder goes is chosen from names read before the lock, and every call
into the torrent engine (start, add, pause, stop, delete) is bounded at two minutes instead of
keeping the download's slot for ever. Two smaller blockers of the
same kind moved too: a restart's file deletion now runs on the blocking pool, not a runtime worker,
and the Properties window shares its row and its full detail (`Arc`) instead of cloning them on
every frame. A torrent starting again no longer waits for ever on the old copy's removal: after
30 s it refuses to start, with an explanation, rather than race the removal. Accepted for now: the
"finished but its file was deleted" re-add still stats one path under the lock to decide between
*Already complete* and downloading again — one stat, and the browser hand-off needs the answer
before it drops its own copy.

**Alternatives.** Running every add on the blocking pool (the API already does; the problem was the
lock, not the thread). Picking names after inserting and renaming later (the row would change name
after it appeared). Making the cross-drive copy cancellable (a chunked copy — left as a follow-up;
the note explains the wait, and a removal during the move is still honoured afterwards).

**Evidence/tests.** The unit test `names_taken_on_disk_are_skipped_before_the_list_is_locked` pins
the ordering of candidates, and `many_links_with_one_name_get_one_name_each` the fallback past the
eight; the existing same-name tests (`two_downloads_with_the_same_name_do_not_share_a_file` and the
destination race in `tests/engine.rs`) still pass. `tools/stress-test.mjs` (run with `--soak 25
--cycles 30 --batch 300`) measured 25 s of 10 Hz row polling beside an 8 GiB download, then 30
cycles of adding 300 links and purging them: worst rows request 7.8 ms, batch add 5–14 ms, purge
13–22 ms, a stalled-server Pause 3.7 ms, deleting a running 8 GiB download 1.5 ms, RSS 10→85 MB,
no failures. On the imitated machines (`--profile potato` / `laptop`), half a core and 256 MB kept
the worst poll at 8.9 ms and Pause at 3.1 ms; two cores and 1 GB, 6.7 ms and 3.0 ms. A restart
under that load answered in 67 ms and started the download again. Deleting a video while it
downloads (`deleting_a_running_video_stops_ytdlp_and_removes_its_pieces`) takes its whole yt-dlp
process group and work folder away at once. `tools/api-test.mjs` runs 27 checks through the live
API and CLI: checksums (right and wrong), an HTTP proxy end to end, queue order and moving to the
top, the free-space pause and carry-on, restart, removing with and without files, and `reidm
list`/`add --later`/`rm`.

**Follow-ups.** A few small synchronous reads and writes remain in media tool setup.

## 2026-10-26 — A disk-space pause says its shortfall, and the cross-drive test stops depending on free space (0.8.0, PR #10)

**Context.** CI on the self-hosted Linux runner failed one test, `a_finished_file_moves_across_drives`:
it timed out waiting for *Done*. 0.8.0's free-space floor (200 MiB) can never be met on the
runner's 64 MB `/dev/shm`, which the test uses as the temporary folder to force a
cross-filesystem move, so the download correctly paused for space. Separately, the pause note
said "needs 1 B more" while the size was unknown: it printed the bytes still to write, not the
shortfall against the floor.

**Decision.** The test turns the floor off (`min_free_space_mib: 0`) — it is about moving a
finished file between drives, not about space policy — and its `wait_until` accepts `Paused`, so
a pause fails at once with the note instead of after the 90 s timeout. The engine keeps the
strict floor: silently capping or disabling it on a filesystem smaller than the floor could let
a small mount (a tmpfs, a small container volume) fill to ENOSPC; pausing with a note and the
Advanced setting is the safe, explained behaviour. The note now states the shortfall —
`need + keep - free` — so it reads "needs 100.0 MiB more free space, 100.0 MiB free (reIDM keeps
200.0 MiB free…)". A completed download's temporary drive counts as needing nothing
(`unreserved` is 0), so the final move off it is never blocked by that drive's own floor.

**Alternatives.** Disabling or capping the floor per filesystem (rejected: may fill the mount).
Leaving the note (rejected: it named no actionable number). Deferring the wording to 0.8.1
(rejected: it is one string, and 0.8.0 ships the note). Naming the volume's total capacity to
flag a floor that can never fit (left as a follow-up: it needs another disk call, and the free
and floor figures already show it).

**Evidence/tests.** With a 1 TiB floor the compat test fails in 0.08 s naming the folder, the
free space and the floor; with floor 0 all four compat tests pass. The new unit test
`a_download_short_of_space_is_told_the_shortfall_not_its_own_size` pins the arithmetic (100 MiB
free, 200 MiB floor, size unknown → 100.0 MiB more). The whole workspace's tests pass, and
clippy with CI's 1.99.1 is clean for Linux and Windows.

## 2026-10-21 — Measured on imitated machines (0.8.0)

**Context.** The request was for reIDM to be right on "potatoes" and on high-end PCs.
`tools/profile-test.mjs` runs a release-build service in a `systemd-run --user --scope` with CPU and
memory limits, downloads from a local server whose content is a function of name and offset, and
checks every file byte for byte; one download is killed with SIGKILL part way and must resume
intact. Each imitated machine uses the preset its owner would pick. Development machine: 12 CPUs,
13 GiB, NVMe; nothing else building.

| | potato (half a core, 256 MB) | laptop (two cores, 1 GB) | desktop (no limits) |
|---|---|---|---|
| settings | preset light | preset balanced | preset maximum |
| big 1024 MiB: MiB/s | 427 | 288 | 332 |
| big: CPU s per GiB | 0.8 | 1.0 | 2.2 |
| big: peak memory (resident) MiB | 16.7 | 26.4 | 59.9 |
| crash 512 MiB: transfer lost to SIGKILL, seconds | 2.4 | 4.2 | 3.7 |
| crash: file intact after resume | true | true | true |
| small 300×2 MiB: files/s | 73.2 | 89.5 | 115 |
| small: peak memory (resident) MiB | 23.0 | 35.9 | 88.9 |
| list 20000: seconds to add | 0.9 | 0.4 | 0.4 |
| list: idle CPU % | 0.0 | 0.0 | 0.1 |
| list: memory (resident) MiB | 69.4 | 86.8 | 135 |
| list: one full rows fetch, ms | 55.0 | 54.0 | 67.0 |

**Reading it.**
- *Every crash left an intact file*, and cost 2–4 s of transfer: progress is recorded every 3 s,
  and what arrived after the last record is fetched again.
- *Light on half a core outran Maximum on loopback.* With no real network, more connections only
  add disk writes and CPU (Maximum: 2.2 CPU-s per GiB, 16 connections × 1 MiB buffers; Light: 0.8).
  The presets pay off against real servers that cap each connection, which a local server does
  not imitate; this measures cost, not the gain. So the default stays Balanced.
- *Memory* follows the preset: 17 MB (Light) to 60 MB (Maximum) for one large download; a
  20,000-item list adds 50–75 MB, and costs 0.0–0.1% CPU while idle.
- *Many small files*: 73 (Light) to 115 (Maximum) files a second — downloads at once matter more
  than connections for small files.
**Follow-ups.** A run against a throttled-per-connection server would show what the presets buy;
a run on a spinning disk would show whether 16 interleaved connections need a larger buffer there.

## 2026-10-21 — Phase 2 merged: what the merge itself found (0.8.0)

**Keep awake outside a desktop session.** logind's polkit policy lets only a process in a local
session block *sleep* (`inhibit-block-sleep`: `allow_any=no`); a service started as a systemd
user unit, or over SSH, gets "Access denied" — which is what the engine stream saw and took for a
sandbox quirk. Any process may block *idle* (`allow_any=yes`), and idle is what lets a machine
suspend itself overnight. The service now asks for `sleep:idle`, then `idle`, and logs which.
Checked on the development machine from an SSH session: an idle lock is listed by
`systemd-inhibit --list` while a download runs and is gone after the service stops.

**Download folder.** With no `user-dirs.dirs` (a minimal Linux install) the system names no
Downloads folder and reIDM fell back to the working directory — `/` for a login item; the new
welcome screen said "Downloads go to .". It now falls back to `~/Downloads`.

**Options, looked at.** Screenshots of the new Options showed the downloads-at-once slider's
rail drawn in nearly the panel's colour, with 2–8 squeezed into the first tenth of a 1–64 rail,
and the General tab's last caption cut with no scroll bar visible (egui's floating bars show only
on hover; a solid bar uses the widgets' fill, also nearly invisible). Fixed: a filled,
logarithmic slider; Options takes the main window's spare height; a solid bar in the text colour.

**Browser suite against the merged service.** The 7 refresh checks that had been skipped now run
and pass. Two checks were racy, not wrong: "the browser kept nothing" looked before the worker
had let go of the browser's copy (it does so when reIDM's answer arrives), and the image-page
check counted the worker's own ping to reIDM (tab −1), which 1.7.0 sends more often. The second
now counts only requests from tabs and records the last ones it saw. 100/100, 48/48 and 20/20,
three runs in a row.

## 2026-10-21 — Phase 2, the window: simple Options, tray, when done, notifications, drag and drop, accessibility (0.8.0)

### Splitting app.rs

**Context.** `crates/reidm-gui/src/app.rs` was 3,275 lines in five `impl App` blocks (review
service-and-window §6.1). Every later change in this stream touches it.

**Decision.** A mechanical split into `app/` with one file per part of the window (`mod.rs` keeps
the `App` struct and the frame loop; `menu`, `toolbar`, `sidebar`, `status_bar`, `table`,
`banners`, one file per dialog, `commands` for what is sent to the service, `state` for the
dialogs' state). Done by a script over line ranges that checked every line landed exactly once;
methods used across files became `pub(super)`, nothing else changed. Its own commit, so later
diffs read as changes, not moves.

**Alternatives.** The review's deeper tree (`ui/`, `dialogs/…`) with a `Dialog` trait per window:
more churn in the same commit, and `pub(super)` across two levels of modules gets awkward; the
flat `app/` keeps every part one `use super::*` away from the `App` it draws.

**Evidence.** `cargo test -p reidm-gui` 13/13 and clippy `-D warnings` unchanged after the split.

### New dependencies

**Context.** The tray, OS notifications, screen-reader support and non-blocking file pickers each
need a crate. The `.deb` and CI builds avoid GTK (rfd uses the portal backend for that reason).

**Decision.** `tray-icon` 0.26 with `default-features = false, features = ["ksni"]`: one API on
all three systems, and on Linux it speaks StatusNotifierItem over D-Bus (pure Rust, zbus) instead
of libappindicator/GTK, so the build needs no GTK. `notify-rust` 4.18 (zbus on Linux,
WinRT toasts on Windows, `mac-notification-sys` on macOS). eframe's `accesskit` feature.
`pollster` to wait on `rfd::AsyncFileDialog` from a thread. `zbus` (Linux) and `windows`
(Windows) were already in the tree through those; they are direct dependencies only for two
questions — is there a tray host, and will Windows show a notification at all — and the
sign-in Run key.

**Alternatives.** `ksni` directly on Linux plus `tray-icon` elsewhere: two code paths for the same
menu. `tray-icon`'s default libappindicator backend: needs GTK 3 dev packages at build time and a
GTK main loop at run time. Hand-rolled D-Bus notifications: notify-rust is small and covers the
other two systems.

**Evidence.** Licences of the 60 crates the lockfile gained: MIT, Apache-2.0, MIT OR Apache-2.0,
and Unlicense (ksni). `cargo check -p reidm-gui --target x86_64-pc-windows-gnu` and
`--target aarch64-apple-darwin` (with `CC/AR=true`) both build the new dependencies.

### Options: simple tabs and Advanced settings

**Context.** Phase 2 adds a dozen service settings (presets, retries, timeouts, proxy, keep-awake,
free-space floor). Shown all at once they would bury the five options most people touch. The
competitor review (§3) recommends qBittorrent's split; the spec fixes the tabs.

**Decision.**
- Tabs General / Folders / Downloads / Network / Torrents, a caption under every option, and an
  *Advanced settings* checkbox at the bottom left (in `gui.json`, kept even on Cancel, since it
  is a choice of view) that adds an Advanced tab: a grid of name | value | unit | Default, with
  "requires restart" in the name. The grid is data (`options::ADVANCED`: key, label, unit, hint,
  range/default, getter/setter, and when the row applies), so the dialog draws it in a loop and
  the tests check every row's range and default. Labels have a fixed column (≤ 52 characters,
  tested); the long explanation is the hover text.
- Performance: the window derives the preset from the knobs (`Performance::detect`), so editing a
  knob in Advanced shows *Custom* at once, and putting it back shows the preset again. Choosing a
  preset writes its knobs into the form, so the Advanced tab shows what it means. The patch
  carries `performance` plus whichever knobs changed (harmless duplicates of what the service
  would write).
- Every phase-2 field is `Option` in `model::Settings`; `None` hides the option and its row, and
  `changes()` never sends a `None`. Unknown enum values from a newer service (`performance:
  "eco"`, proxy `mode: "pac"`) deserialize to `Custom` / `System` instead of failing the whole
  settings load (`#[serde(other)]`).
- Proxy password is write-only: the field starts empty; empty = keep (key omitted); typing sends
  it; *Forget it* sends `"password": ""`. A pasted `socks5://host:1080` fills type, host and port.
  Save is disabled with a reason while a manual proxy has no host or port.
- Speed limit moves into Downloads as a switch and a rate. Turning it on sends both
  `limit_enabled` and `speed_limit`, because the shown rate may be the suggested 1 MB/s rather
  than the service's 0 (a limit of 0 limits nothing).
- *Start reIDM when you sign in* (General) is the window's own job: HKCU `…\Run` value `reIDM`
  on Windows (the value `packaging/windows/reidm.iss` writes, so installer and checkbox agree),
  `~/.config/autostart/reidm.desktop` on Linux, `~/Library/LaunchAgents/com.zektopic.reidm.plist`
  on macOS; each runs `reidm-gui --background`.
- Port, DHT, connections and the temporary folder moved to Advanced; the download folder moved to
  Folders. "Ask before each download" has no service field: Downloads says it is in the
  extension's options instead of showing a control that can't work. The language "placeholder"
  is a line of text, not a dead combo box.
- Cancel now restores the window's preferences (the theme applies live, so Cancel used to leave
  it changed).

**Alternatives.** One scrolling page (FDM): harder to scan with five areas. Hiding the
Advanced grid's unsupported rows vs. greying them: hidden, since a 0.7 service can't take them
at all.

**Needs from the service (spec gaps found).**
- Proxy password: the spec says write-only but not what an absent `password` means. The window
  assumes **absent = keep the saved one, `""` = forget it**.
- The window sends the whole `proxy` object on any change (the service "replaces it whole" was
  assumed, as for `category_dirs`).

**Evidence.** 11 new unit tests in `options.rs` (unchanged → empty patch for 0.7 and 0.8 settings;
an older service is sent nothing it doesn't know and shows only 3 Advanced rows; presets ↔
Custom; unknown values load; limiter sends rate; password write-only; manual proxy needs an
address; pasted proxy address; Advanced rows' defaults/ranges/reset; labels fit). 3 tests in
`autostart.rs` (desktop-entry quoting per the XDG spec, plist escaping, idempotent removal).
End to end against a stand-in 0.8 service: choosing *Light* and Save posted exactly
`{"connections":4,"max_concurrent":2,"performance":"light","write_buffer_kib":64}`.

### Tray, close to tray, notifications, When done

**Context.** Competitor review §2 items 1, 2 and 10. Closing the window used to leave a service
running with nothing on screen to show for it. The window must keep reacting (tray menu,
completions, a shutdown countdown) while hidden.

**Decision.**
- *Where the work runs.* eframe 0.36 runs `App::logic` for hidden windows whenever something
  requests a repaint (it paints invisible windows directly every ≥100 ms on request, because
  Windows sends no `RedrawRequested` to them — `eframe/src/native/run.rs`, egui #5229). So
  everything that must go on while hidden — draining the poller, notifications, tray commands,
  When done, close handling, the poll pace — moved from `ui()` to `logic()` (`app/lifecycle.rs`);
  `ui()` only draws. `ViewModel::update` moved too (the tooltip needs counts while hidden); it is a
  key comparison when nothing changed.
- *Tray.* `tray-icon` with the ksni backend. On Linux the window first asks D-Bus whether
  `org.kde.StatusNotifierWatcher` reports `IsStatusNotifierHostRegistered` (on a thread; tray-icon
  itself registers with `assume_sni_available(true)`, so it never fails and a hidden window would
  be unfindable on GNOME without the AppIndicator extension). No host → no tray, normal close,
  and the *Download complete* window stays the default. The icon is created on the window's
  thread (macOS requires it). Menu and click events reach the window through a channel plus
  `request_repaint`; hover/move events are dropped without waking it. Tooltip and menu state are
  pushed only when they change (each change is a D-Bus message on Linux).
- *Closing.* With a tray and *close to tray* on: the window hides (`Visible(false)`); the first
  time, a one-time dialog says reIDM is still in the notification area (`tray_notified`), instead
  of an OS notification that might not show. *Tasks › Exit* closes the window even with a tray
  (the service keeps running, as before); *Quit reIDM* (tray, File) stops the service and asks
  first when downloads are running or waiting. Minimise-to-tray is an Advanced window option.
- *When done.* Downloads › When done and the tray submenu (radio), disabled when `/api/status`
  has no `when_done`. While `fires_at` is set, a countdown dialog with a focused Cancel (Esc
  too) shows, repainting once a second, and the window comes to the front for it even from the
  tray. `exiting: true` closes the window for real.
- *Notifications.* `notify::Watch` (pure) turns snapshots into Finished/Failed events (first look
  primes; a download already done when first seen is not news; each new failure once).
  `notify::messages` (pure) groups more than three at once into one notification. Sending runs on
  a thread (D-Bus/WinRT round trip); an error falls back to the *Download complete* window
  (failures: a message in the window). On Windows, `ToastNotifier::Setting()` is checked first
  for the same AUMID notify-rust uses, because toasts switched off globally "succeed" silently
  (AGENTS.md trap). `on_finish` is `None` until chosen: notification with a tray, dialog without.
  A 0.7 `gui.json` with `notify_complete: false` reads as *Nothing*.

**Alternatives.** Keeping logic in `ui()` and un-hiding via platform calls: eframe already solves
it. An OS notification for the "still in the tray" note: may not show (Windows, no server).
Actions on notifications (*Open*, *Show in folder*): on Linux they need a thread waiting per
notification until it is closed, and some servers never close them; left out.

**Evidence.** Unit tests: `when_done` (countdown text, wire values, unknown action loads),
`notify` (events, grouping), `tray` (menu ids round-trip, tooltip), `prefs` (0.7 migration).
End to end on a private D-Bus session (`dbus-run-session`, a Python stand-in watcher + host +
notification server, `scratchpad/p2gui/sni_host.py`, `drive.py --dbus`): the icon registered as
`org.kde.StatusNotifierItem-<pid>-1`; finishing and failing a download produced
`Download complete | holiday-video-1080p.mp4` and `Download failed | report-2026.pdf / HTTP 404`;
the tray's *When done › Shut down the computer* posted `{"action":"shutdown"}`, the countdown
showed "The computer shuts down in 55 seconds." and Cancel posted `/api/when-done/cancel`; tray
*Quit* with a queued download brought up the confirmation. With `--no-host --no-notifications`:
no icon registered and the *Download complete* window showed.

### Drag and drop, and watching the clipboard

**Context.** Competitor review §2 items 8 and 9.

**Decision.**
- *Drops.* winit delivers dropped **files** only (X11 XDND `text/uri-list` entries that aren't
  `file://` are discarded; Windows accepts only `CF_HDROP`), so "URLs/text → Add URL" is served
  by: a dropped item whose path is itself a link (some platforms), and shortcut files holding a
  link — `.url` (Windows; what dragging a link to the desktop makes), `.webloc` (macOS),
  `.desktop` `Type=Link` (Linux), read only if under 64 KiB. `.torrent` → Add torrent (the first;
  more than one is refused with a message, as the dialog holds one); `.txt`/`.list`/`.ef2` →
  the existing import. `dropped::classify` is pure and tested.
- *Clipboard.* A thread owns one `arboard::Clipboard`, reads text once a second while enabled
  and blocks on a channel while disabled (no polling at all when off, the default), and sends
  the text to the window only when it changed. The window decides (`dropped::ClipboardSeen`,
  pure): the first text after switching on is primed, not offered; a link is offered once per
  session; text the window copied itself (`App::copy_text`, used by Copy address / Copy path) is
  never offered. Only one-token links whose path ends in an extension from
  `reidm_core::grabber::COMMON_TYPES`, or magnet links with `xt=urn:`, qualify. Download/Later
  post to `/api/downloads`; a magnet opens Add torrent. A hidden window is shown without
  `Focus`, so typing elsewhere isn't interrupted.

**Alternatives.** Polling `arboard` in `ui()`: an X11 round trip every frame and a repaint loop
to keep polling. A change-count API (`GetClipboardSequenceNumber`, `NSPasteboard.changeCount`):
cheaper per tick, but per-OS code for a once-a-second read.

**Evidence.** 4 unit tests (classification incl. shortcuts of all three systems; which copied
text qualifies; once-per-session and own copies). End to end under Xvfb with a GTK program
owning the clipboard: copying `https://example.com/pub/new-release.iso` showed the prompt within
2 s, *Download* posted `{"url":…,"later":false}`; two copies in a row showed the first with "and
1 more copied".

### Queue order, checksums, free space

**Context.** Competitor review §2 items 12, 15 and 16; spec "Downloads".

**Decision.**
- *Which downloads take part in moves.* Only unfinished ones (`queue::queue`: not `Done`, by
  `order`). Moving past a finished download changes nothing anyone can see, so "Move up" over a
  finished neighbour would look broken. The window sends the selected unfinished ids in queue
  order to `POST /api/downloads/bulk {"action":"move","to",…}`, always the bulk form.
- *Semantics.* Top/bottom move the selection as a block in its own order; up/down move each
  selected download one place past its unselected neighbour (qBittorrent's queue up/down), which
  for a contiguous block is "the block moves one place" and for a selection already at the end
  is a no-op. `queue::can_move` greys out moves that change nothing.
  **For the service:** the spec says "moving a block keeps its internal order" but not what a
  non-contiguous selection does, nor whether finished downloads count as neighbours; the window
  assumes the above. The mock service used for testing does the same.
- *Feature detection.* `Item.order: Option<u64>` and `Item.checksum_ok: Option<Option<bool>>`
  (a custom deserializer tells *absent* — an older service — from `null` — no checksum given).
  The view model records whether any row has them; the move entries, the # column, *More
  options › Expected checksum* and the *Integrity* row appear only then. Limitation: with an
  empty list nothing can be detected, so the checksum field is hidden until the list has a row.
  **Suggestion for the service:** a `features` list in `/api/status` would remove that guess.
- *Checksum input.* `checksum::parse` accepts `algo:hex`, `ALGO hex`, `algo=hex` or bare hex
  (length → algorithm) and explains mistakes while typing. *Verify* runs on its own thread with a
  one-hour timeout (a large file on a slow disk), not the command thread, so it doesn't hold up
  Pause/Resume queued behind it.
- *Free space.* The download folder's entry from `free_space` (matched by path to
  `default_dir`, else the first), all entries in the tooltip, orange under 1 GB.

**Evidence.** Tests: `queue` (3), `checksum` (3), `model::free_space_line`. Against the mock:
Ctrl+↑ on the 3rd queued download posted the move and the # column showed it 2nd; the status bar
showed "123.5 GB free"; Properties of a finished download showed "Matches the checksum it was
added with", and Verify posted `{"algo":"sha256"}` and showed the value.

### Accessibility (review M11, §5.5)

**Context.** Painted widgets were invisible to screen readers and had no focus indication; three
colours failed WCAG AA; text went down to 10 pt; a Linux portal picker froze the window.

**Decision.**
- eframe `accesskit`. Painted widgets get `Response::widget_info` with a role and a name, and a
  2 px `accent_fg` outline when focused (`app/widgets.rs::accessible`). Rows speak
  "name, state, 36%".
- Colours: a WCAG contrast test over every (text colour × background) pair in both themes, which
  found two more failures than the review (light *ok* on the window background at 4.4:1, and
  white on the dark accent fill — the primary button — at 3.8:1). Fixed by darkening light warn
  and ok, and splitting the dark accent into a fill (#2272CC) and a text colour (#5AA2F0). The
  dark fill is 2.8:1 against the panel, under WCAG's 3:1 for components; acceptable because the
  primary button is identified by its label and position, not its fill.
- 12 pt minimum everywhere (the review's figure). The toolbar became 10 px taller (two caption
  lines of 12 pt) and its padding and search box narrower so it still fits 1080 px.
- Keyboard: list navigation with per-event modifiers (`egui::Event::Key { modifiers }`), because
  `InputState::modifiers` is the state when the frame runs — a Ctrl+↑ pressed and released
  between two frames arrives as a plain ↑ (found with XTest, but also possible with fast
  typists on a busy frame). Clicking a row calls `surrender_focus`, else egui keeps focus on the
  cell and treats the arrows as moves between widgets. Esc closes the topmost dialog in a fixed
  order (the confirmation and countdown handle their own). Shift+F10 / Menu for the context menu
  is left out: the menu opens at the pointer and has no row rectangle to anchor to from the
  keyboard handler.
- Pickers: `picker::Picker<T>` opens `rfd::AsyncFileDialog` on a thread and waits with
  `pollster`; the answer returns with the purpose (`PickFor`) and a repaint. One at a time.

**Evidence.** `theme::tests::text_is_readable_on_every_background`; `view::step` tests. Under Xvfb:
↓ moved the selection, Shift+↓ extended it, Ctrl+↑ posted
`{"action":"move","ids":[2,6],"to":"up"}`, Ctrl+N opened Add URL and Esc closed it.
(The harness needed `XSetInputFocus` on the window: without a window manager nothing gets the
keyboard; right-button XTest clicks don't register either, before or after these changes.)

### First-run welcome

**Decision.** One small window, not a three-step wizard (the brief: "keep it light"): where
downloads go with *Change…* (saved to the service at once), whether the extension is connected
with *Set up the extension…* (turns green live), and *Get started*. `welcomed` defaults to
`true` when a `gui.json` exists without it (a 0.7 user has used reIDM) and `false` only when
there is no `gui.json`. Help › *Welcome…* shows it again. The review's optional test download is
left out.

### Following the merged service (b2bb4a4)

**Context.** The engine/service stream landed with corrections to the spec.

**Decision.**
- *Presets.* The window drops its copy of the preset table and reads `profiles` from
  `GET /api/settings`; presets show only when the service sends both `performance` and all three
  profiles. Because "a knob given in the same patch as a preset wins", a chosen preset is now sent
  **alone**; the owned knobs (`connections`, `max_concurrent`, `write_buffer_kib`) are sent only
  when the result is `custom`. The form keeps `performance` as loaded and as chosen, and
  `knob_changed()` (called by the slider and the Advanced rows that own knobs) works it out
  again — so a service that reports `custom` for numbers that happen to match a preset is shown
  as it reports, until the user changes something.
- *Proxy host* validated like the service (letters, digits, `.-_:[]`), with the reason, before
  Save — the service refuses the whole change otherwise.
- `free_space[].free` may be `null`: `Option<u64>`, skipped (a hard `u64` made the whole list fail
  to parse and the status bar lose its line).
- Rows: `waiting_for_space` → "Waiting for disk space" with the note on hover; a `Failed` whose
  error starts with `checksum mismatch` → "Checksum mismatch". *Verify* is offered for
  `checksum_ok == false` too (the service computes it for those).
- `exiting`, the when-done endpoints, moves and verify matched what the window already did.
  "Countdown only after something has run" needs nothing from the window but words in the guide.

### Measurements

Release builds (`lto`, `opt-level = "s"`), throw-away service on 61101/61102 with a fake HOME
(`scratchpad/bench/measure.sh`, and `p2gui/measure2.sh` which also writes a `gui.json`), 10,000
finished downloads, 20 s to load then 30 s sampled, Xvfb. Session D-Bus hidden from the window
(`env -u DBUS_SESSION_BUS_ADDRESS`) so nothing touches the real desktop, except the tray run,
which used `dbus-run-session` with the stand-in host.

| | window CPU | window RSS |
|---|---|---|
| before (feature/parity-and-polish 42197c4 + split), idle | 0.1 % | 138 MB |
| before, one download at 1 MiB/s | 0.9 % | 96 MB |
| after (p2/gui), idle, no tray host | 0.1 % | 132 MB |
| after, one download at 1 MiB/s | 1.0 % | 90 MB |
| after, idle, watching the clipboard | 0.1 % | 135 MB |
| after, idle, tray icon shown (stand-in SNI host) | 0.2 % | 82 MB |

(Service CPU: 0.0–0.1 % idle, 16–17 % with the 1 MiB/s download, both before and after; the
service binary was the same debug build for both runs.)

### Against the real merged service

**Context.** End-to-end runs of the window against the service built from `p2/gui` after merging
b2bb4a4/27b9b3e: throw-away data folder and HOME, ports 61101/61102, a local web server with
sparse files (`scratchpad/p2gui/drive.py --real=…`).

**Evidence.**
- Limit 1 MiB/s, one at a time, four downloads: rows carried `order` from 2³²; Ctrl+↑ on the
  third waiting download made the service's order `big, third, other, small` (it was `big, other,
  third, small`).
- Options › Downloads › *Light* while the service said `custom` (after `max_concurrent: 1` by
  API): the service ended at `performance: "light"`, connections 4, at once 2, buffer 64.
- A wrong SHA-256: the row read *Checksum mismatch* (red); Properties showed the Integrity row
  with what Resume and Restart do, and Verify. `min_free_space_mib: 1000000`: the new download
  read *Waiting for disk space* with the service's note ("not enough space on …/parts: needs 1 B
  more, 33.7 GiB free (reIDM keeps 976.6 GiB free; …)") on hover.
- Manual proxy: pasting `socks5://127.0.0.1:1080`, user `me`, password `s3cret`, Save → the
  service stored kind `socks5`, host `127.0.0.1`, port 1080, `password_set: true`; reopening
  showed "saved; type to replace it" with *Forget it*; a second Save changing only the host kept
  `password_set: true`.
- *When done › Exit* with a 1 GB download: `fires_at` appeared when it finished, the countdown
  showed, and the window process had exited 80 s later (`exiting`).
- Status bar: `36.2 GB free` from `free_space`.

**Found and fixed.** Typing a proxy address, Save's "why not" text sat in the row of buttons; a
long one (the address check) stretched Options to the full screen width, where it stayed — and the
Save button moved out from under the pointer. The reason now has its own line, always reserved (so
the dialog doesn't jump 10 px when one appears), the dialog has a maximum width, and the address is
judged as Save will send it (after taking apart `scheme://host:port`).

**Found, not mine (for the engine stream).** `reidm_core::default_download_dir()` falls back to
`"."` when `directories` finds no Downloads folder (no `user-dirs.dirs`, as on minimal Linux
installs and in this test's fake HOME), so the service saves into whatever directory it was started
from — for a service the window starts, the window's working directory. Suggest falling back to
`$HOME/Downloads` (creating it) before `"."`.

## 2026-10-21 — Phase 2, engine and service: presets, proxy, queue order, checksums, space, power (0.8.0)

Branch `p2/engine` (commits e9dc348, a3eaa12, d775a3a, 674b5b5).
Spec: docs/design/0.8-phase2.md, corrected in the same branch where building it showed a gap.

### 1. Settings: presets, the old constants, the proxy

**Context.** Phase 2's settings table (presets, write buffer, retries, retry wait, idle and connect
time limits, proxy, keep-awake, space to keep free). The time limits and retries were constants;
the proxy did not exist; `reqwest::Client` was built once.

**Decision.**
- `Settings`/`SettingsPatch` move to `settings.rs`, with `Settings::apply(patch)` doing the whole
  change on a copy (validated first; the client rebuilt if the proxy or a time limit changed) and
  `normalize()` clamping and naming the preset. A preset writes its three knobs; a knob in the
  same patch wins (and so makes it `custom`); a knob changed later makes it `custom`; `custom`
  chosen explicitly stays. Old files read as the preset their numbers match, else `custom`.
  `custom`'s torrent peers are balanced's (100). `GET /api/settings` returns `profiles`.
- The client lives in an `RwLock<reqwest::Client>`; every request takes a clone (an `Arc`), so a
  running download uses the new proxy from its next connection. A proxy reqwest can't use is
  refused with nothing changed; one that fails at load falls back to the system's with a warning
  instead of refusing to start.
- Each run snapshots the settings (`RunCtx.opts`): retries (0 = for ever), the doubling wait
  (first wait, ×2, capped at 60 s or the first wait if longer), the two time limits, the buffer.
- Password: stored in `settings.json` (0600, like the list), never returned (`password_set`);
  a `proxy` without `password` keeps it, `""` removes it. yt-dlp gets `--proxy` through a
  `--config-locations` file written 0600 and deleted after the run — not on the command line,
  which other local users can read. Torrents: SOCKS5 only (librqbit's `ConnectionOptions`),
  next session. Page scans (`/api/grab`) use it too.

**Alternatives.** Passing the proxy to yt-dlp in its environment (`HTTPS_PROXY`): yt-dlp's
handlers don't all honour it for SOCKS. `--proxy` on the command line: leaks the password to `ps`.
Rejecting a bad proxy at load: a typo would stop the service.

**Evidence.** `settings::tests::*` (presets, ranges, retry waits, password kept/removed/never
shown, refused proxies, every proxy mode builds a client, a phase-1 file), engine
`downloads_go_through_the_proxy_when_one_is_set` (the test server answers proxy-form requests: a
file only reachable through it downloads; with `none` it can't), `retries_follow_the_settings`,
`media::tests::the_proxy_reaches_yt_dlp_in_a_private_file…` (content, 0600, removed),
`web::tests::the_proxy_password_is_kept_but_never_shown`.

### 2. Changed ids, and what a long list costs

**Context.** Phase 1's follow-up: with 50,000 downloads and one running, the row cache cloned and
re-serialised the whole list at every revision. Measured again here: 25–27% of a core.

**Decision.**
- `store::Items` wraps the map; `get_mut`, `values_mut`, `insert` and `remove` record ids. The
  guard's drop bumps the revision and appends `(rev, ids)` to a change log *under one mutex*, so a
  reader never sees a revision whose ids aren't recorded yet. The log keeps 65,536 ids; older →
  `None` (look at everything). Progress of running downloads moves the revision without a record,
  so `Manager::changed_since` adds the live ids. `start_queue`/`stop_queue` now find ids first and
  take only those (a `values_mut` over 50k would have marked all of them).
- `RowCache::update(rev, get_many(changed))`; the byte comparison stays, so a named-but-unchanged
  row is not sent.
- What remained was the saver: every 3 s checkpoint scheduled a save of the whole 50k list (~7% of a
  core). Debounced saves now wait up to 25× the last save's duration (2 s minimum, 30 s cap) —
  about 4% of a core at most; urgent saves (adds, removals, status, flush) never wait. Progress is
  still checkpointed durably; a crash can cost up to that much recorded progress (bytes on disk are
  re-fetched, never trusted).

**Alternatives.** A per-item revision in `Item` (makes every row carry engine bookkeeping, and the
cache still scans 50k to compare); a progress file per download (a new format; a bigger change
than this phase); keeping the 2 s debounce (the service then spends its time rewriting the list).

**Evidence.** Release builds (LTO off, 16 codegen units), a throw-away service on 61201/61202, one
download held to 1 MiB/s, a client polling `/api/downloads/rows?since=` every 500 ms
(`scratchpad/p2e-bench/measure.sh`), service CPU over 30 s:

| | before (42197c4) | after |
|---|---|---|
| 50k, one running, polled 2/s | 25.3%, 26.6% | 1.7%, 2.8% |
| 50k, one running, nobody polling | 7.4% | 2.8% |
| 5k, one running, polled 2/s | 2.8% | 1.0% |

With the row change alone (before the save change): 7.7% polled and 7.7% unpolled — i.e. the rows
went from ~18% to ~0, and the rest was saving. Tests: `store::tests::the_record_of_changes…`,
engine `the_list_says_which_downloads_changed`, `rows::tests::only_the_changed_downloads…`, and
the existing 50k web test.

### 3. Queue order

**Decision.** `Item.order` (serde default 0 → assigned on load in id order, from 2³²); new items
get `next_order`. `pump` sorts the waiting ones by `(order, id)`. `queue.rs`: top/bottom place the
selection (in its order) before/after every download; up/down swap positions within the
unfinished downloads plus the chosen ones (finished downloads never wait, so stepping over them is
what the user sees), a block moving together. Positions keep their numbers; only downloads whose
order changes are written (so a move is a few changed rows). Out of room below (after ~4 billion
*top*s) it renumbers.

**Evidence.** `queue::tests::a_block_moves_together…`, engine
`the_queue_starts_the_first_in_its_order_and_downloads_can_be_moved` (max_concurrent 1: the moved
one starts first), web `downloads_move_in_the_queue_one_or_many`, compat
`files_from_0_8_phase_1_load_with_the_new_defaults` (ids 7, 2, 5 → order 2, 5, 7; kept across a
restart).

### 4. Checksums

**Decision.** `Request.checksum {algo, value}` (md5/sha1/sha256/sha512 via `md-5`, `sha1`, `sha2`;
the only new crate is `md-5`, `sha1` was already in the lock file through librqbit). Validated and
lower-cased on add; refused for videos and torrents. Hashed on the blocking pool after
`finalize`; a mismatch sets `checksum_ok = false` and fails the download, **keeping the file**.
Resume of such a download re-hashes instead of downloading (the expected value may have been the
mistake); Restart replaces its own file (`replace` now also covers a checksum failure). `POST
/api/downloads/{id}/verify`.

**Evidence.** engine `a_checksum_is_checked_and_a_mismatch_keeps_the_file` (no new range requests
on resume), `checksum::tests`, web `a_finished_downloads_checksum_is_worked_out_on_demand`.

### 5. Not enough space

**Decision.** `space.rs`: per drive, what is still to be written — the part file's size minus
what is *allocated* (Unix `st_blocks`, so Linux's `fallocate` reservation counts as written;
Windows: minus what is written), plus the whole file on the download folder's drive when it is
another drive (the final copy). Unknown size = 1 byte. Short = still needs > 0 and free < need +
keep. Checked at start, after the probe, and in the checkpoint ticker (HTTP, 3 s); videos and
torrents every 10 s. A shortage stops the run like a Pause (`Live::stop_for_space`), so everything
written is kept and recorded; `launch` turns it into `Paused` + `waiting_for_space` + note. A
30 s task restarts those that fit, in queue order, subtracting each one's need from its drive.
Pause clears the flag (wait for the user); Resume clears it (check now).

**Alternatives.** Pausing whenever free < keep even with nothing left to write: pointless for a
reserved download and confusing ("why did it stop?"). Failing instead of pausing: violates "never
lose a download" in spirit (it would need the user).

**Evidence.** engine `a_download_waits_for_space_and_carries_on_when_there_is_some` and
`running_out_of_space_part_way_keeps_everything_downloaded` (temp on /dev/shm: every counted byte
is in the part file, the resumed file is identical); `disk::tests::free_space_…`.

### 6. Keep-awake and when-done

**Decision.** `power.rs`, behind `Inhibitor` and `PowerActions` traits; the daemon passes the
system ones. One task, once a second (O(1) unless an answer needs the list): hold while anything
transfers (and seeds, if asked), release 30 s after. Linux: `systemd-inhibit --what=sleep
--mode=block … cat` — `cat` reads reIDM's pipe, so if reIDM dies the pipe closes and the lock is
gone; release closes the pipe, waits ≤ 1 s, then kills and reaps (no zombie). macOS: `caffeinate
-i -w <pid>`. Windows: a thread holding `SetThreadExecutionState` (it belongs to the thread). A
refusal is logged once per busy period. Hold/release run on the blocking pool.
When-done: `Countdown` state machine; starts only after something ran since the action was chosen
(spec changed: choosing shut-down with an empty queue must not shut down a minute later), 60 s,
flush, then act once. Exit: the service answers `exiting: true` for 6 s, then shuts down.
Windows actions enable `SeShutdownPrivilege` first; macOS hibernate = `pmset sleepnow`.

**Evidence.** `power::tests` — the state machines; a paused-time test of the whole watcher with a
fake inhibitor and fake actions (held during a transfer, still held 2 s after, released after 30,
sleep fires once after 60, keep_awake off → no hold, exit calls the callback); the child
lifecycle with `cat` standing in for `systemd-inhibit` (alive while held, gone and reaped after,
an immediately failing helper is an error). Nothing ever calls the real power manager in tests.
web `when_done_is_set_shown_and_cancelled`, `exit_when_done_tells_the_window_then_stops`.

### 7. Extension contract (1.7.0)

- `/ext/ping` `refresh_armed: {id, name} | null`.
- `refresh_address` probes and checks before stopping; after stopping it checks again (first bytes
  may have arrived) and resumes the download if that fails.
- `/ext/add`: `refresh_id` refreshes exactly that download or refuses (never adds; the refresh
  stays armed); `no_refresh` skips the armed download (stays armed); `request_id` (≤ 64): a
  `tokio::sync::OnceCell` per id, so a repeat during the first check waits for its answer — the
  answer, refusals included, is kept 10 minutes, at most 4,096 (oldest evicted).
- Without these fields, behaviour is unchanged.

**Evidence.** web `a_refresh_aimed_at_one_download_refreshes_it_or_is_refused`,
`a_new_download_can_say_it_is_not_a_refresh`,
`a_repeated_request_id_gets_the_first_answer_even_while_it_is_still_being_checked` (two
concurrent requests, one probe at the server, same answer; refusals repeated; bound), engine
`a_new_address_is_checked_before_the_download_is_stopped` (still running, still moving).

### 8. Mark-of-the-Web for videos and torrents

yt-dlp's final file (its `after_move` path) and each selected file of a finished torrent are marked
like HTTP downloads (`disk::mark_from_internet`, on the blocking pool). Compile-checked for Windows
and macOS only (no-op on Linux).

### Not done / follow-ups
- The update check's blocking client ignores the proxy.
- A video keeps the space check every 10 s only while yt-dlp runs; its size before the first
  progress line is unknown (counted as one byte).
- Hibernate on macOS is sleep (the system decides).

## 2026-10-21 — Extension 1.7.0: "Use this link to refresh …?", idempotent hand-offs (0.8.0)

Source: docs/design/0.8-phase2.md ("Refresh address (extension M14)", "Idempotent /ext/add
(extension M19)"), and what the October extension review left open (L13, L18).

### Refreshing an address asks first (M14)

**Context.** After *Refresh download address* → "click the link again in the browser", reIDM
tries every link it is handed in the next 180 s against the waiting download. The extension
didn't know, so the user saw an ordinary *Download file info* dialog for what was really a
refresh; pressing Cancel ("it's a duplicate") lost the refresh, and any unrelated download in
that window went through the refresh attempt first.
**Decision.**
- Before each hand-off of an http(s) link without `media` (browser downloads, clicked links, the
  right-click menu and popup, a direct-address video format), the worker pings reIDM. If
  `/ext/ping` reports `refresh_armed: {id, name}` (a bare id is accepted too), the dialog first
  shows **Use this link to refresh *name*?** with **Refresh**, **New download** and **Cancel**,
  titled *Refresh download address*. Address, origin and size stay visible (the size helps decide
  "same file?"); name and folder are hidden, as they are the waiting download's.
- The question is shown **even with the dialog off**: the user armed it moments ago, and which
  link they meant is theirs to say. *New download* then starts at once; with the dialog on it
  turns into the usual form.
- The answer goes to `/ext/add`: Refresh → `refresh_id: <id>`; New download (Start or Later) →
  `no_refresh: true`. "Start all" and the no-window fallback send neither, so reIDM decides as
  before.
- Outcomes: `refreshed` → notification *Address refreshed — <name> continues from this link*, and
  *Just now* lists it under the waiting download's name. Refresh asked but reIDM added a new
  download instead (a service that ignores `refresh_id`) → *Added as a new download — this link is
  not the same file as <name>…*. A refusal of a held browser download → the browser keeps it, and
  the dialog says so, as for any refusal.
- Without the field (reIDM before 0.8) nothing changes: no ping-driven question, no new fields.
**Alternatives.** Using the once-a-minute ping's value (misses most of the 3-minute window).
Skipping the dialog and refreshing silently (the unrelated-download problem stays). Calling
`/api/downloads/{id}/refresh` directly (needs the API token, which the extension can't read).
Asking only when the dialog is on (then the user who switched the dialog off gets the old
guessing behaviour exactly when they armed something).
**Cost.** One localhost GET per hand-off. Negligible next to the hand-off itself, and it keeps the
content scripts' "is reIDM up" status fresh.
**Evidence.** Browser suite check 14 (five checks with the dialog on, two with it off). Against the
current service they print `skipped: service lacks refresh_armed`. Run once against a stand-in
proxy that adds `refresh_armed` to the current service's ping: all 19 checks in that run passed
(the dialog's question and title, Refresh moves the waiting download to the mirror with no new
item, *Just now* says `refreshed`, New download → usual form → new item with the waiting download
untouched and nothing left in the browser, dialog off → question still shown, New download starts
at once).

### Idempotent hand-offs (M19)

**Decision.** `send()` gives every `/ext/add` a `request_id` (`crypto.randomUUID()`, 36 chars) and
reuses it for the launch-then-retry and for the one retry after the 25 s timeout. The retry
against the original address after a redirect is a different request and gets its own id.
`/ext/add-batch` gets none: it has no retry.
**Evidence.** Suite check 15: a stand-in reIDM that never answers the first request; the extension
asks again after 25 s with the same id and takes the second answer. Costs ~25 s per default run.

### L13: the picked format keeps its container; stable-volume audio

**Context.** reIDM names a video download `<stem>.%(ext)s` (media.rs), so the extension's
extension was only ever what the dialog showed; but a WebM video joined with M4A audio becomes an
MKV under `--merge-output-format mp4/webm/mkv`.
**Decision.** Video-only formats get audio of their own container first (`<itag>+bestaudio[ext=webm]`
for WebM, `[ext=m4a]` for MP4), then any audio. "Stable volume" (DRC) audio is asked for as
yt-dlp's `<itag>-drc`, then the plain itag. The content script now passes `drc` to the worker.

### L18: host access stays required

Without host access the extension can read no cookies, so a fresh install would hand reIDM
signed-in downloads it then can't fetch (falling back to the browser), and click interception
couldn't run. Per-site grants make the first download from each site behave differently;
asking for all sites at first run is the same grant with an extra prompt. Documented in
BROWSER_INTEGRATION.md and extension/README.md instead.

### Not done

- **Expected checksum in the dialog.** The dialog has no *More* section to put it in, a checksum
  is rarely known at the moment of the click, and reIDM's own Add dialog, `reidm add --checksum`
  and Properties' *Integrity* row cover it. Revisit if users ask.
- L15 (PDF stays on the click list, as in IDM), as before.

### What the service must do (passed to the engine stream)

`/ext/ping` `refresh_armed`; `/ext/add` `refresh_id` (refuse, never add, when the link isn't the
armed file — a held browser download must stay with the browser) and `no_refresh` (an armed
download that was never probed accepts any link, so "New download" needs an explicit opt-out); a
repeated `request_id` waits for the first request's answer, refusals included.

## 2026-10-20 — Extension 1.6.0: never lose a held download, one dialog, cheap when idle (0.8.0)

Source: the October extension review (H1–H6, M1–M22, L1–L18).

### Held downloads: one storage key each, tagged with the worker that holds them

**Context.** A download held in `onDeterminingFilename` lived only in the worker's memory and in
one `storage.session` object (read-modify-write). The audit asked whether Chrome releases a dead
worker's filename hold (H3.5).
**Evidence.** Measured in Chrome 156 over CDP: after `ServiceWorker.stopAllWorkers`, or
`Target.closeTarget` on the worker, while a download was held and paused, Chrome **releases the
name hold** (the browser names the file), but the download **stays paused** (`in_progress`,
`paused: true`) until something resumes it. An extension reload also released it. So recovery
means "resume", not "restart the download".
**Decision.** Each held download is written to `storage.local` as `reidm-pending:<id>`:
`{url, paused, stage: 'asking'|'taken', instance, at}`. `instance` is a random id for each worker
start. At start-up, every record from another instance is an orphan, however young: if the
download is still `in_progress` with the same URL, it is resumed (`asking`) or cancelled and
erased (`taken`, meaning reIDM had already accepted). `taken` is written before the browser's copy
is cancelled. A dialog whose port disconnects sends a `wake` message, so the next worker starts at
once; the one-minute alarm is the backstop.
**Alternatives.** `storage.session` (cleared by an extension reload, and it shares a 10 MB quota a
page could fill: M4). The audit's 60-second "still in flight" heuristic (it misses orphans if the
next worker stays up). Restarting orphans with `downloads.download` (not needed, per the evidence).
Cost: three `storage.local` writes per download, and each wakes the content scripts'
`storage.onChanged`. Acceptable per download, unlike the per-minute status write (M6).

### One dialog window with a queue; four ways an answer can end

**Context.** Each request opened its own focused popup window at the same place (M3). A window
closed before its page connected left the download held for ever (H3.1). Enter on a focused
Cancel started the download (M1). After a refusal the dialog showed dead buttons (M2).
**Decision.** One window, port `confirm`, with requests queued in the worker ("N more waiting",
**Start all**). Every request ends in exactly one of four answers:
- `start` or `later`: the outcome is shown with `report()`;
- `cancel`: Cancel, Escape, or closing the window while it shows that request;
- `release`: the window closed before it ever showed (nobody saw it, so nobody declined it), or
  nobody answered for 10 minutes. The caller gives the download to the browser.

Closing the window while more requests wait reopens it for them. A refusal shows "reIDM couldn't
take it: … The browser downloads it instead." (or "Nothing was downloaded." for menu, popup and
picker requests) with only Close/Next. Enter acts only from the name field. *Don't ask again*
applies only on Start or Later.
**Alternatives.** Offsetting several windows and capping them (still steals focus). Treating "closed
before shown" as Cancel (it would lose a download the user never saw).
**Evidence.** Browser checks: Enter on Cancel; two at once give one window and 2 records; a refusal
leaves only Close; a window closed at the moment it appears; the worker stopped while two slow
downloads are held (both finish in the browser, intact).

### The live-manifest loop (H4) was real, and much worse than the audit thought

**Evidence.** A test page polled an HLS master and media playlist once a second. In 10 s the
extension fetched them **~9,800 times each** (`Sec-Fetch-Site: none`), against 11 fetches by the
page. The worker's own re-fetch is seen by its own `onBeforeRequest` (tab −1), and `noteManifest`
fetched again, without end.
**Decision.** `noteManifest` ignores tab < 0, and re-fetches a manifest at most once per tab and
address (origin + path, because tokens in the query change on every poll). It skips the fetch when
the hook already supplied the formats. Measured after the fix: 0–2 extension requests for the
whole run.

### Idle cost on weak PCs (M5–M8)

- `onBeforeRequest` for media is filtered in the browser to `*://*/*.<ext>*` for the 15 media
  extensions, and to the types main_frame, sub_frame, media, xmlhttprequest, object and other.
  `onHeadersReceived` is limited to media and xmlhttprequest. Both listeners are removed while
  *Look for video and audio* is off. Checked: a page with 60 images makes 0 listener calls. XHR
  and fetch responses still reach `onHeadersReceived`, because a media type is only known from
  the response.
- `reidm-status` is written only when up, version, media, dir or folders change. Checked: three
  pings produce no write.
- Content script: no 1 s `getBoundingClientRect` timer (the button is positioned on scroll,
  resize, ResizeObserver, `playing` and `mouseenter`); mutations scan only added or changed nodes,
  debounced to 2 s and run in idle time; URLs already sent are not sent again; the format queries
  run only when the picker opens; no button in frames under 200×150. SPA navigation comes from the
  Navigation API's `navigatesuccess` instead of polling. A browser check confirms it reaches the
  isolated world when the page itself calls pushState.
- `inject.js` became a `world: "MAIN"` `document_start` content script registered with
  `chrome.scripting.registerContentScripts`, only while media detection is on (M8 and M9). It now
  runs before page scripts, a page's CSP can't block it, and `web_accessible_resources` is gone,
  so pages can't fetch `chrome-extension://…/inject.js` to detect reIDM. Checked: off means
  `window.fetch` is native; on means hooked; the fetch probe is blocked.
- The MSE hook that reported the page itself as "media" is gone (M10).

### Cookies from the tab's real store (H5)

`chrome.cookies.getAllCookieStores()` maps tab ids to store ids. A download has no tab, so an
incognito download uses the store of an incognito tab. If none can be found, the result is `null`,
meaning **no cookies**, never the profile's. The menus, popup, grabber and picker all honour
*Also in incognito windows*, with an error that names the setting. Checked: a normal tab resolves
to `"0"`; incognito without an incognito tab resolves to `null`. Not exercised: a real incognito
window, because enabling an unpacked extension in incognito needs the profile's protected
preferences.

### YouTube SPA navigation (H6): confirmed and fixed

Confirmed with a fixture: the global `ytInitialPlayerResponse` stays on video A after pushState to
B. Player responses are now kept by `videoDetails.videoId` (from the global,
`/youtubei/v1/player`, and `movie_player.getPlayerResponse()`), and only the one matching the
`v=`, `/shorts/`, `/live/` or `/embed/` id in the address is offered. The page sent is the
canonical `watch?v=<id>`. With no match, the picker shows only **Best**, which is yt-dlp's best.
Checked: A, then B after pushState, then C with no response (empty list, C's title).

### Smaller decisions

- **M19 (timeouts).** reIDM's probe is limited to 12 s, under the 25 s client timeout, so a timeout
  is rare. After a timeout the extension asks again (60 s): reIDM answers a known address with
  `existing` without checking it again, which makes the retry an idempotency check rather than a
  guess. A real idempotency key needs the service (below).
- **M16 (size probe).** The dialog's size probe is a `HEAD` request and is never sent for held
  downloads, whose size the browser already knows. A ranged GET can use up a one-time link.
- **M15 (protection).** Programs (`.exe`, `.msi`, `.dmg`, `.apk`, scripts…) that a page starts
  always get the dialog, with a warning, even with *Ask* off. Downloads Chrome flags
  (`danger` not safe or accepted) stay with the browser. Marking the files reIDM saves
  (Mark-of-the-Web, quarantine) is the service's job (below).
- **M13.** "Download all links" opens the grabber with links to files ticked, instead of queueing
  up to 2,000 addresses, logout links included.
- **L14.** An HLS quality outside YouTube goes to reIDM as `media: {format: 'best'}`, so yt-dlp
  joins the segments instead of reIDM saving a playlist text file.
- **L4.** The click hand-back still replays `a.click()`. Navigating from the worker would drop the
  page as referrer, which download sites check. The dead `handedBack` WeakSet is removed.
- **Not done:** L13 (yt-dlp's output extension: depends on the service's merge flags), L15 (PDF
  stays on the click list, as in IDM), L18 (optional host permissions: a larger change).

### The browser test no longer hangs

A dialog button pressed through CDP `Runtime.evaluate` closes the window, and the evaluation's
answer then never comes. The suite waited for ever. Buttons and keys are now pressed
asynchronously. Every CDP call times out after 30 s and names its expression and session.
`inWorker` retries while a newly started worker finishes evaluating (`reidm is not defined`).
The test profile allows automatic downloads for the test site, which the several-at-once checks
need.

### What the service must change

1. **M14, refresh-address.** Add the armed download to `GET /ext/ping`, for example
   `"refresh_armed": {"id": 12, "name": "file.iso"}` or `null`. The extension can then say "Use
   this link to refresh *file.iso*?" instead of a new-download dialog. In `refresh_address`, probe
   and check the new address **before** `stop_and_wait`, and leave a running download untouched
   when the check fails. Today any unrelated browser download within 180 s stops the armed one.
   The extension already announces `outcome: "refreshed"` ("Address refreshed").
2. **M19.** An idempotency key in `POST /ext/add` (for example `"request_id"`), answered from a
   short-lived cache, so a retry after a client timeout can't add twice.
3. **M15.** Write `Zone.Identifier` (ZoneId=3, ReferrerUrl, HostUrl) on Windows and
   `com.apple.quarantine` on macOS for files reIDM saves from the extension.
4. Optional, M16: a `dry_run` on `/ext/add` returning size and name, so the dialog needs no
   request of its own.

## 2026-10-20 — Service and window: long lists, a thread that never blocks, safer control paths (0.8.0)

### 1. The list as rows, with deltas and 304s (C1, H1, F-PERF)

**Context.** The window fetched `GET /api/downloads` — every field of every download — every 300 ms,
through ureq 3, whose `read_to_string` stops at 10 MB. Reproduced: with 10,000 finished downloads
(8 segments each) the full list is 13.8 MB and the old window shows "Service unavailable" with an
empty list, permanently. At 5,000 it loads, and then costs ~20% of a core while idle.

**Decision.**
- `GET /api/downloads` keeps its shape (web view, CLI, scripts) and gains `ETag: "<boot>-r<revision>"`
  and `304` on `If-None-Match`. Browsers revalidate this automatically, so the web view benefits too.
- New `GET /api/downloads/rows[?since=<cursor>]`: a *row* per download (no segments, no torrent file
  list, no validators/user agent; `connections`/`parts` counts, torrent `files`/`skipped` counts,
  `folder`), and with a cursor only the rows that changed plus removed ids, or `304`.
- The service keeps each row's serialised JSON (`crates/reidm/src/rows.rs`) and decides "changed" by
  comparing bytes. So deltas need nothing from the engine but `Manager::revision()`, which only says
  when looking again is worthwhile. Removals are kept in a ring of 4,096; a caller further behind,
  with a cursor from another run (`boot` is random per run), or none, gets `full: true`.
- `GET /api/downloads/{id}`: the full item, fetched by Properties about once a second while open.
- The window's poller applies deltas to a `Vec<Arc<Item>>` (unchanged rows are shared, not copied),
  and lifts the body limit to 256 MB as a backstop.

**Alternatives.** Raising the ureq limit alone (keeps ~45 MB/s of JSON at 10k while idle); SSE push
(more moving parts, and the 304 path already makes idle free); per-item revisions in the engine
(better — see "Follow-up" — but not available, and the byte comparison works without it).

**Evidence.** `rows::tests::*`, `web::tests::fifty_thousand_downloads_are_served_and_an_unchanged_list_costs_nothing`
(50k items: full list 60 MB, rows 20.5 MB, a one-row delta < 1 KB, unchanged → 304 with no body),
screenshots of old vs new window at 10k/50k (old: "Service unavailable", 0 total; new: 50000 total).

### 2. A window that does nothing while nothing happens (H1, H2, H3)

**Decision.**
- View model (`crates/reidm-gui/src/view.rs`): visible order and all counts rebuilt only when
  `(snapshot rev, view, search, sort, desc)` changes; lower-cased name/URL and category computed once
  per row on arrival. Selection is a `HashSet`. No O(n²) `retain`s; rates tracked only for running
  downloads and seeding torrents.
- No unconditional `request_repaint_after(200ms)`: the poller and the command thread call
  `request_repaint()` when something changed; otherwise the frame asks for one in 30 s (relative
  "Last Try" times), sooner for a toast or a pending channel.
- Adaptive polling (`Pace`): 500 ms while something runs and the window is focused, 1 s idle,
  3 s unfocused, 5 s minimised; a command pokes the poller so its effect shows at once.

**Evidence.** `view::tests` (an unchanged frame does not rebuild; 50k build ≈ 90 ms debug, 1,000
unchanged frames 0.13 ms), `api::tests` (deltas in place, rates, pace), measurements below.

### 3. Nothing blocks the window's thread (H4, H5, M12, L5)

**Decision.**
- One command thread (`worker.rs`) with a queue; jobs run in order and hand back a closure the frame
  runs (toasts, dialog state). Bulk actions are one request (`POST /api/downloads/bulk`, ≤ 10,000 ids)
  instead of a thread and a request per download. Long calls (playlist, torrent inspect, page scan,
  refresh address) keep a thread each, so a 10-minute yt-dlp lookup doesn't hold up *Pause*.
- One token cell shared by poller and commands; a `401` re-reads the file once and retries once; a
  missing token is an immediate error (the 15 s sleep loop is gone from the UI path).
- `ensure_daemon` moved from before the window to the poller; the window opens at once with
  "Starting the download service…". `daemon_up` checks `/ext/ping` says `"app":"reIDM"` instead of a
  bare TCP connect, and stops waiting if the spawned service exits (port taken / already running).
- Dialogs open from the last polled settings instead of a blocking `fetch_settings`.

**Not done.** `rfd::FileDialog` remains synchronous (fine on Windows/macOS; on Linux the portal call
blocks the frame while the picker is open — judged acceptable, `AsyncFileDialog` is a later change).

**Evidence.** `worker::tests` (5,000 commands, one thread, in order), `api::tests::a_restarted_service_s_new_token…`,
`api::tests::no_token_means_an_answer_at_once…` (< 50 ms).

### 4. Options can't overwrite settings it never loaded (H6)

**Decision.** `options.rs`: the form remembers the settings it was opened with; Save sends only the
changed fields (`category_dirs` as a whole when any folder changed, since the API replaces them all),
and is disabled with "Loading the service's settings…" until they have loaded. Slider ranges are the
service's own (connections 1–32, at once 1–64). `POST /api/settings` now answers `500` (not `400`)
when the engine applied the settings but could not save them — detected by comparing settings before
and after, not by matching the message.

**Evidence.** `options::tests::*` (unchanged → empty patch; 32 at-once survives; one folder → all folders).

### 5. Security of the control paths (H8, M1, M2, L1, L2, L4)

**H8 — decision: the WebSocket no longer honours types 1001–1003.** Checked what the real IDM
extension sends: types 0, 1, 2, 13, 14 (and 15+ for media), never ≥ 1000 — those were reIDM's own CLI
additions. So dropping them breaks nothing for the original extension, while the
socket (no token; any local process, any user) could pause, remove and *delete files*. The CLI's
`pause`/`resume`/`rm` use the token-protected HTTP API and now fail for unknown ids. `reidm-host` also
refuses to relay types ≥ 1000 and relays only for the original extension's two Chromium IDs or
its Firefox ID.
*Alternative rejected:* requiring the IDM extension's `Origin` — native host and patched copies send
none, and a local process can forge it anyway.

**M1.** `/ext/*` (and its preflight) check `Host` like `/api/*` (`127.0.0.1`, `localhost`, `[::1]`
with the port). A ping marked `Sec-Fetch-Site: cross-site|same-site` is answered but not recorded as
the extension checking in (an `<img>` on a page can't fake "Browser: connected").
*Verified at merge by the browser suite.* The concern was: Chrome sends `Sec-Fetch-Site: none` (or no header) for the
extension service worker's own GET; if it sends `cross-site`, "Browser: connected" would stop showing
(capture is unaffected). I couldn't run `tools/capture-test.mjs` (ports in use by another agent).

**M2.** Per-route `DefaultBodyLimit`: torrent routes `MAX_TORRENT_FILE/3*4 + 1 MiB` (14.3 MiB for the
engine's 10 MiB cap), lists 8 MiB, 64 KiB elsewhere; a readable 413 (JSON on `/ext`). Batches capped at
10,000 with a message. **L1** constant-time compare. **L2** host caller check and 1 MiB reply cap.
**L4** one origin list (`chrome-`, `moz-`, `safari-web-`, `extension://`).

**Evidence.** `web::tests::{the_token_is_checked_whatever_its_length, ext_endpoints_refuse_other_host_names,
a_web_page_cannot_fake_the_extension_checking_in, oversized_requests_are_refused_with_an_explanation,
unknown_downloads_are_reported_not_silently_accepted}`, `session::tests::control_messages_cannot_remove_downloads`,
`reidm-host` `tests::{callers, control_messages_are_not_relayed}`.

### 6. Start-up, handlers, CLI (M5, M7, L3, L8)

- **M7:** a `daemon.lock` (std `File::try_lock`) in the data folder first, then both ports, then the
  list; losing either port is fatal with a message naming it. SIGTERM, Ctrl-C and `POST /api/shutdown`
  stop serving, remove the token file and `Manager::flush()` (logged if it fails).
- **M5:** every engine call that touches the disk or clones the list runs in `spawn_blocking`;
  helpers started by Open/Open folder are waited for on a thread (no zombies).
- **L3:** the `bin/../../extension` fallback only in debug builds; Windows uninstall removes the
  manifests it wrote. **L8:** `list` from the API (numeric order) with file fallback only when
  unreachable, `export` likewise; `get` resumes in a stable per-URL folder and removes it when done;
  `parse_rate` takes `MiB` and treats `8Mbps` as bits. `REIDM_UI_PORT`/`REIDM_LOCAL_PORT` for a
  throw-away second service (tests, measurements); the extension ignores them.

**Evidence.** `tests::a_second_service_for_the_same_folder_is_refused`, `tests::get_resumes_in_the_same_folder`,
`tests::rates`, `web::tests::shutdown_stops_the_service_and_removes_the_token`,
`web::tests::storage_problems_reach_the_status`; manual run: shutdown → token gone, list + `.bak` flushed.

### 7. Window behaviour (M8, M9, L6, L7, L10, 5.3)

Confirmations for Restart (says how much is thrown away, and that a finished file is replaced),
Remove completed (with the count) and deleting files; Enter takes the harmless choice, Esc cancels,
destructive buttons are red. First close explains downloads continue, with *Quit reIDM completely*
(also in File). Limiter "turn on" with no rate opens its dialog. Time Left sorts by remaining time,
Status by Running > Queued > Paused > Failed > Done, the last column is Address and sorts by URL.
Grabber results, Properties' torrent files, the torrent picker and playlist rows use `show_rows`; the
Add dialog's parse and the batch preview are cached; a batch range is checked (≤ 10,000) before
expansion, which also avoids the core M10 overflow from the GUI. Storage warnings
(`Manager::warnings()`, in `/api/status`) show as a banner. Wording: Pause/Resume everywhere, Remove
for list removal, "Ready" / "Background service not running".

### Measurements

Release builds (LTO off, 16 codegen units, same for both), Xvfb 1280×800, a throw-away service on
ports 61101/61102 with a fake `HOME` (no browser registrations touched), lists generated with 8
segments per item. CPU is the share of one core over 30 s after the list had loaded.

| Scenario | Window CPU | Service CPU | Window RSS | Service RSS |
|---|---|---|---|---|
| before, 5k idle | 19.6% | 9.0%¹ | 129 MB | 29 MB |
| before, 10k idle | 7.1% (list fails to load) | 17.6%¹ | 84 MB | 59 MB |
| before, 50k idle | 6.3% (list fails to load) | 53.7%¹ | 83 MB | 158 MB |
| before, 5k, one download running | 19.9% | 9.4%¹ | 174 MB | 88 MB |
| after, 5k idle | 0.1% | 0.0% | 133 MB | 31 MB |
| after, 10k idle | 0.1% | 0.0% | 138 MB | 50 MB |
| after, 50k idle | 0.0% | 0.0% | 193 MB | 156 MB |
| after, 5k, one download running | 1.0% | 1.1% | 133 MB | 38 MB |
| after, 50k, one download running | 1.3% | 11.7% | 163 MB | 218 MB |

¹ The "before" window had to be run against this branch's service (the old one can't move its
port off 61002), at a commit where the revision was still the temporary hash shim — so those service
numbers include an extra list hash per request. The window numbers are the old window's own.

Handler timings (debug build, from the tests): 50k full list 60 MB, rows 20.5 MB, a one-row delta
< 1 KB. View-model rebuild for 50k rows ≈ 90 ms in debug (≈ 10× less in release), unchanged frames free.

### Follow-up

- **Service CPU with a long history and something running** (11.7% at 50k, one download): each
  revision change makes the row cache clone and re-serialise the whole list to find the changed row.
  The engine could expose which ids changed since a revision (or a per-item revision); `RowCache`
  would then touch only those. Everything else in the design stays.
- `rfd::AsyncFileDialog` for the Linux portal; accessibility (M11) and the UX/settings redesign are
  phase 2. `reidm-host`'s `port_open` is still a bare TCP connect.
- ~~Verify the `Sec-Fetch-Site` gate with the real-browser suite~~ — verified at merge: the suite
  now checks that the real extension shows as connected (it does, version 1.6.0).

## 2026-10-20 — Engine: durable progress, a crash-safe list, and the HTTP engine's failure cases (0.8.0)

**Context.** The October engine review (reviews/2026-10/engine.md C1, H1–H7, M1–M4, M8, M9, M11–M13,
L1, L2, L4–L6, L11, L12, L14) and the app review's C2, H7, H9, M4, M6, M10 and L9. The worst of them
(C1): tokio's `File::write_all` returns before the write happens, so `segment.done` ran ahead of the
disk, and the "is the data on disk?" length check could never fire after `set_len`. A full disk or
a crash could leave a resumed download "complete" with zeros inside it. Next worst: `downloads.json`
was rewritten whole (pretty-printed) under the list's lock on a runtime thread, after every add,
with no fsync, and a damaged file either stopped the service or was silently treated as empty.

**Decisions.**
- *Count only what is written; record only what is durable.* Each connection collects 256 KiB (or
  1 s, whichever comes first) and writes it with a positional write (`write_all_at` /
  `seek_write`) on the blocking pool; `done` advances only after the write returns `Ok`, and a
  failed write releases its claim. A checkpoint reads the ranges, `sync_data`s the part file, and
  only then copies them into the list, so every counted byte was written before a flush that
  succeeded. Batching also fixes M8: one blocking-pool hop per 256 KiB instead of per 8–16 KiB
  network read, one plan lock per read instead of two, and one idle timer reset instead of a new
  timeout per read. The length check stays, for a part file deleted or truncated between runs.
  Memory: 256 KiB × connections (2 MiB for a default 8-connection download).
- *The list: copy-on-write items, a guard that notices changes, one saver thread.* `items` holds
  `Shared<Item>` (an `Arc` with `make_mut`), so a save copies pointers under the lock and
  serialises (compact JSON) and writes outside it. The lock returns a `DbGuard` whose `DerefMut`
  marks it touched; on drop it bumps the revision and asks for a save. That keeps
  `self.0.db.lock().unwrap().items.get_mut(&id)` working unchanged in media.rs and torrent.rs, and
  means no change can be forgotten by code that doesn't call `save()`. Saves are debounced to 2 s,
  or immediate (`save_now`) for adds, removals and status changes; the browser hand-off
  (`add_checked`) waits until the new download is on disk before answering, since the browser
  drops its own copy when it hears back.
- *Crash-safe files.* Write a temporary file with `create_new` (mode 0600 on Unix: it holds
  cookies), `sync_all`, hard-link the current file to `.bak` (copy where links don't work), rename
  over, fsync the folder (Unix). On load: a parse failure (including an empty file) is moved aside
  as `.corrupt-<time>` and the `.bak` used, else start empty with a warning; a missing main file
  with a `.bak` restores the backup; a file that exists but can't be read uses the `.bak` or
  refuses to start with an explanation, never an empty list saved over it. Settings are the same.
  Problems are kept for `Manager::warnings()`.
- *An address index.* `Db` keeps `url_key → ids` (not serialised, rebuilt on load); addresses change
  only through `Db::set_url`. `add_many_with` prepares every request first, creates each folder
  once, then places them all under one lock with one claimed-path set, and saves once.
- *`revision()`.* An `AtomicU64` bumped by the guard, by every progress change (`Progress::store`
  only when the value changes), and when a connection takes or lets go of a range (the segment map
  and connection count show that). Idle, it does not move.
- *Cancellation that wakes.* `Cancel` = flag + `tokio::sync::Notify`. `send()`, the body read, the
  limiter wait and retry naps all `select!` on it, so Pause works on a hung connection. Requests time
  out after 30 s without an answer; the client has `read_timeout(60s)`, TCP keepalive and a 30 s
  pool idle timeout. `restart`/`refresh_address` refuse ("still stopping; try again") instead of
  carrying on while the old run is live.
- *Retries.* A failure after progress resets the connection's retry count and carries on at once
  (resumable downloads only — a non-resumable retry starts from 0, so its retries must stay
  bounded). Every 30 s a run adds a connection back while it has fewer than configured and work
  is left.
- *Never replace at finalize.* `renameat2(RENAME_NOREPLACE)` / `renamex_np(RENAME_EXCL)` /
  `MoveFileExW` without `REPLACE_EXISTING`, with a check-then-rename fallback where the file system
  can't refuse. On `AlreadyExists` the next free name is chosen under the list lock and recorded.
  Across drives: copy beside the destination under `.<id>.reidm-move`, fsync, then the same
  rename. `Item.replace` (set by Redownload of a finished item) is the only way to replace. The
  server's name is chosen and recorded under a single lock.
- *Preallocation.* Linux: `fallocate` (reserves the space; a disk too small fails at once with a
  clear message), falling back to `set_len` where unsupported. Windows: `FSCTL_SET_SPARSE` then
  `set_len`, so NTFS doesn't zero-fill up to the first write of the last range. macOS: `set_len`
  (APFS is sparse). Raw `extern "system"` declarations for the two Win32 calls rather than a new
  dependency.
- *Mark-of-the-Web.* After the move: `:Zone.Identifier` with `ZoneId=3`, `ReferrerUrl`, `HostUrl`
  (credentials stripped) on Windows; `com.apple.quarantine` = `0081;<hex time>;reIDM;` via
  `setxattr` on macOS. Failures (FAT, network shares) are logged at debug and ignored.
- *Smaller ones.* Pause on a queued download pauses it (M1); Resume during a stop sets `requeue`
  (M2); re-adding a finished link whose file is gone downloads it again (M3) and re-adding takes
  fresh cookie/referer/user agent when not running (M4); Remove of a running download defers file
  deletion to the run's exit, including a file renamed into place meanwhile (app M4, L5); the part
  file's path is stored in the item (M9); a 206 needs `Content-Range` with the right start, 416 on
  resume and a different `Content-Length` without ranges are `ChangedOnServer`, and without an ETag
  a different `Last-Modified` is too (M11); `get` looks up one item (app M6); names are cut to 200
  bytes keeping the extension (L1) and bidi controls replaced (L12); query values are re-encoded and
  sorted by name only in `url_key` (L2); refresh before any bytes re-plans ranges for the new
  server (L4); a limiter wait cut short refunds its time (L6); the batch pattern count is checked
  and width capped at 20 (app M10); when the clocks go back, the scheduler keeps its mark for a step
  back under 2 h (L14).
- *Global limit (M5, the core half).* `Limiter::charge(n)` counts bytes paced elsewhere against the
  bucket without waiting, debt capped at 1 s of the rate. Media and torrents use it (the merge
  replaced their `take(n, &AtomicBool::new(true))`, which the refund would have turned into a
  no-op).

**Alternatives.**
- A writer task per download fed by a channel: one more queue and its back-pressure, for no gain
  over positional writes from each connection.
- `O_DSYNC`/fsync per write: correct but throttles to the disk's flush rate; one flush per 3 s
  checkpoint costs the same durability at a fraction.
- SQLite/redb, or a progress file per download (the review's long-term option): a bigger change
  and a new format; the copy-on-write snapshot removes the lock contention, and with compact JSON a
  10,000-item list serialises in tens of milliseconds on the saver thread.
- Serialising under the lock (only compact, off-runtime): still stalls the API for the
  serialisation. Rejected for the snapshot.
- `posix_fallocate`: glibc emulates it by writing zeros where unsupported — exactly what H7 is about.
- Clearing cookies and segments of finished items (M13): the GUI's segment map reads the
  segments, and Redownload needs the cookie. Not done.
- `CancellationToken` from tokio-util: not a dependency; `Notify` does the same in ten lines.
- Keeping `remove` synchronous: the daemon calls it from many places; the tombstone in `Live` gets
  the same ordering (no deletion while writers run) without an API change.

**Evidence/tests.** 77 unit tests and 31 + 15 + 3 + 1 integration tests in reidm-core; five
consecutive runs of lib/engine/resume/compat/scale clean; clippy `-D warnings` clean for Linux,
`x86_64-pc-windows-gnu` and `aarch64-apple-darwin`.
- C1: `a_failed_write_never_leaves_counted_bytes_missing` (a test-only fault injector fails writes
  like a full disk, with a short write at the boundary; every counted byte must match the source,
  the saved list must agree, and the resumed file must be identical). Mutation-checked: counting a
  failed write makes it fail ("range 1000000..1262144 is counted but not on disk").
- H1/H9: store unit tests (empty file → backup, truncated without backup → empty + warning,
  unreadable → error or backup, missing → backup, 0600) and `a_damaged_list_is_recovered_…`.
- 0.7.0: `a_list_from_0_7_0_loads_and_its_downloads_carry_on` writes a 0.7.0-shaped
  `downloads.json` (pretty, every 0.7.0 field) and part file, resumes, checks the bytes and that it
  continued from the saved offsets.
- C2/H6, measured (debug build, `tests/scale.rs`, `measure_batch_add`):

  | | before | after |
  |---|---|---|
  | `add_many` 2,000 links into an empty list | 51.1 s | 0.115 s |
  | 2,000 more into 2,000 | 153.7 s | 0.090 s |
  | 10,000 into empty / 10,000 more into 10,000 | (not run: minutes) | 0.38 s / 0.43 s |
  | `list()` of 4,000 items | 2.6 ms | 2.9 ms |

  `adding_thousands_of_links_is_quick` keeps 5,000 under 20 s (debug, generous for CI).
- The others each have an integration test in `tests/engine.rs` or `tests/compat.rs` (pause on a
  server that never answers, connections that keep breaking, a file appearing at the destination,
  two same-named downloads, pause queued, resume while stopping, deleted file re-added, fresh
  cookies, remove while running, temporary folder moved, no `Content-Range`, 416, length without
  ranges, `Last-Modified`, refresh to a no-range server, revision, 0600, move across drives via
  `/dev/shm` where it is another file system), plus unit tests for names, `url_key`, the limiter,
  the no-replace rename, preallocation, the Zone.Identifier/quarantine values and DST. Only the C1
  test was mutation-checked against the old behaviour; the H3/H4 tests are written so the 0.7.0
  code could not pass them (a 15-minute hang; a dozen breaks against five retries) but were not run
  against it.
- Not testable here: the Windows sparse file and Zone.Identifier stream, and the macOS xattr, are
  compile-checked by clippy for those targets only.

**Follow-ups (outside reidm-core).**
- The daemon should call `Manager::flush()` on Ctrl-C/SIGTERM before exiting (L8); without it the
  last ≤2 s of debounced changes (progress, notes) can be lost — never adds, removals or status
  changes, which are written at once, and never correctness, since progress is checkpointed safely.
- The HTTP API can use `Manager::revision()` for ETag/304, and `Manager::warnings()` for a banner
  in `/api/status` (app H9).
- `update_settings` now returns an error if the settings could not be saved (they still apply in
  memory); the API should show it.
- Media and torrent outputs could call `disk::mark_from_internet` (pub(crate)) per file (app H7).
- Any mutable access through the list's lock counts as a change (revision bump, save within 2 s).
  Torrent `record()` and `set_note` took `get_mut` twice a second and compared afterwards, so an
  idle seed rewrote the list every 2 s; fixed at merge (look first, write only on a change; test
  `repeating_a_note_is_not_a_change`). **Rule for new code: read with `get`, take `get_mut` only
  to change something.**

## 2026-10-20 — Torrents, videos and tools after the review (0.8.0)

**Context.** The engine review's torrent/video/tool findings (reviews/2026-10/engine.md M5–M7,
M10, L3, L9, L10, L13), plus one it missed. Checking librqbit 9.0.1 showed that with an explicit
`output_folder` it does **not** add the torrent's name as a subfolder (`session.rs:1286`), so 0.7.0
wrote a multi-file torrent's files loose into the category folder, over any same-named file, while
the list pointed at a folder that didn't exist.
**Decisions.**
- *Placement before creation.* Describe the torrent first (kept `.torrent`, a capped fetch, or peers
  for a magnet), choose a free place under the list lock, record it (`TorrentStatus.folder`) and save
  — only then let librqbit create files, with `overwrite: false` unless reIDM is carrying on its own
  files. Rejected: renaming single files (needs a custom librqbit storage); refusing outright
  ("explain, don't just fail" when a safe place exists). 0.7.0 torrents keep their layout.
- *Videos with holes.* yt-dlp's default skips a piece it can't fetch and reports success; reIDM now
  passes `--abort-on-unavailable-fragments` and re-runs yt-dlp (re-reading the page, so fresh
  addresses) up to 20 times while each run makes progress.
- *Speed limit.* yt-dlp gets `--limit-rate` = its share of the global limit, restarted (≤ every 5 s)
  when the limit changes; the torrent session's limit is its share, updated every 500 ms; both are
  charged to the shared allowance. Known gap: a running video keeps the share it started with when
  other downloads start or stop — restarting on every queue change would re-extract constantly.
- *Tools.* Streamed to disk with SHA-256 computed on the way; one lock per tool, taken after a
  lock-free "installed" check; 30 s answer/stall timeouts; failures remembered in memory (update
  check: 1 h, missing tool: 2 min) — a restart is a fair time to try again.
- *Bodies.* `.torrent` capped at 10 MiB, grabber pages 8 MiB, enforced while reading.
**Evidence.** 10 new integration tests (tests/torrent.rs, tests/media.rs) and 11 unit tests; the
lib, torrent and media tests passed 8 runs in a row. One honest gap: the restart-vs-delete test also
passes without the fix on this machine (the race window is small), so it guards behaviour, not the
race.
**Follow-ups.** Scheduler across a daylight-saving change (L14) belongs in `spawn_scheduler`: hold
`prev` when the clock goes back by less than 2 h.

## 2026-10-20 — Four reviews, and the plan they set (0.8.0, in progress)

**Context.** Before adding more features, the code was reviewed in four independent passes:
the download engine, the service and window, the extension, and what IDM, FDM and qBittorrent
offer that reIDM doesn't. The reports are kept in [reviews/2026-10](reviews/2026-10/) so later
work can see what was found, not only what was changed.
**What they found that matters most.**
- *Data integrity:* the engine counted bytes as downloaded when tokio accepted them, not when
  they were written, and the file was pre-sized, so the "is the data on disk?" check on resume
  could never fail — a crash or a full disk could resume past a hole of zeros. `downloads.json`
  was written without fsync, and a damaged one either blocked start-up or loaded as empty.
- *Scale:* the window fetched and parsed the whole list every 300 ms and broke beyond about
  7,000 downloads (a 10 MB response limit); a batch add rewrote the whole list once per link.
- *Security:* the IDM-protocol WebSocket accepted remove-and-delete-files from any local process;
  `/ext/*` had no `Host` check (DNS rebinding).
- *Extension:* the popup's "best quality" YouTube row always failed; a held browser download
  could be lost if the dialog or the worker went away at the wrong moment.
- *Gaps:* tray and close-to-tray, "when done" actions, keeping the PC awake, proxy and site
  logins, speed modes, user categories and queues, clipboard and drag-and-drop.
**Decision.** Fix the reviews' critical and high findings first (correctness before features),
in four parallel streams that own separate files: engine core, engine modules
(torrent/yt-dlp/tools), service and window, extension. Then add the most-used missing features
and simplify Options: everyday settings in plain tabs, everything else behind an *Advanced
settings* switch, and one *Performance* choice (Light / Balanced / Maximum) instead of a dozen
numbers for people who don't want to tune.
**Alternatives.** Features first (rejected: the integrity bug can corrupt files users already
have); one agent at a time (slower, no benefit, the files don't overlap).

## 2026-10-20 — Self-hosted CI, and a browser test that finds its own browser

**Context.** Linux CI and the `.deb` release job moved to the self-hosted runner `manupa-hnx`
(the runner initially lacked `clippy`; fixed by installing the component in the workflow).
Playwright replaced its Chromium build and deleted the one the browser test named; the test
crashed on spawn and left a test service holding reIDM's ports.
**Decision.** The test picks the newest Playwright Chromium and treats a spawn failure as an
ordinary error so cleanup runs. The release workflow is exercised on a branch
(`workflow_dispatch`, publishes nothing) before a real release depends on the runner.

## 2026-10-16 — Torrents through librqbit (0.7.0, PR #9)

**Context.** Users asked for torrent downloads and seeding.
**Decision.** Use librqbit (Rust, Apache-2.0, DHT/uTP/trackers/fast resume) rather than writing
BitTorrent or bundling a separate client (aria2/qBittorrent). One session for all torrents,
matched to reIDM's list by info hash; reIDM's list stays the source of truth and the session is
reconciled with it at start-up. A torrent is an ordinary list item (slots, pause, categories).
Seeding stops at a share ratio (default 1.0) so users don't silently upload forever.
`.torrent` files on the web are fetched by reIDM with the browser's cookies (private trackers),
not by librqbit. Magnet links are keyed by info hash.
**Alternatives.** aria2 (C++, separate process, weaker integration); qBittorrent-nox (huge,
separate UI). Writing BitTorrent ourselves (years).
**Evidence.** Offline e2e test with a local librqbit seeder; Debian swarm 40–69 peers,
pause/restart/resume repeatedly. A race was found and fixed: librqbit's pause during the
start-up check left a torrent paused after our unpause — the run loop now restarts any torrent
found paused while reIDM runs it.
**Costs.** ~600 crates in the dependency tree; Windows Firewall prompt on first listen.

## 2026-10-16 — Continue old single-connection videos the way they began (0.6.1, PR #8)

**Context.** 0.5.1 switched yt-dlp to parallel fragments; a 4.8 GB download begun by 0.5.0
failed on resume with "fragment 1 not found".
**Decision.** On that exact error, run yt-dlp once more over one connection. Narrow by design:
other failures fail as before.

## 2026-10-15 — Download file info dialog, category folders, temporary folder, playlists (0.6.0, PR #7)

**Context.** The 0.5.1 notification never showed on a user's PC (Windows notifications off
globally). Users wanted IDM's Start-Download dialog, IDM's category folders, part files out of
Downloads, and YouTube playlists.
**Decisions.**
- The dialog is an extension window (`confirm.html`), not the desktop app's: it works when the
  window is closed, and the held browser download stays paused (no *Save as*) while the user
  decides. A port with a heartbeat keeps the MV3 service worker alive. Cancel = nobody downloads.
- Categories live in the engine (`category.rs`) so service, window and extension agree.
  Folders default to `<Downloads>/<Category>` and follow the download folder unless set.
- Unfinished data waits in `<data>/parts` (yt-dlp pieces via `-P temp:`) and is moved into place
  when complete (copy across drives). Legacy part files beside the target are honoured, so
  in-flight downloads are not restarted.
- The playlist window lists with `--flat-playlist` (fast) and looks each video up in the
  background, three at a time; selectors always end in fallbacks so one video lacking a codec
  doesn't fail the batch, and "You get" predicts yt-dlp's choice exactly.

## 2026-10-15 — Faster, sturdier YouTube downloads; stage notes; notifications (0.5.1, PR #6)

**Context.** A 2K download "looked frozen": minutes at 0 B while yt-dlp was fetched, then <1 MB/s
over one connection, then a 403.
**Decision.** `--extractor-args youtube:formats=dashy` + `--concurrent-fragments N` (3× faster in
testing, no 403); an `Item::note` stage line; size announced up front; GUI actions off the UI
thread.

## 2026-10-15 — YouTube through yt-dlp (0.5.0, PR #5)

**Context.** YouTube formats are ciphered or missing; the extension can't resolve them.
**Decision.** Hand the page and a format selector to yt-dlp, fetched on first use from GitHub
releases and verified against published SHA-256 (plus Deno, and ffmpeg on Windows). Rejected:
reimplementing signature deciphering (moving target), bundling yt-dlp (goes stale within weeks).
Processes are killed as a group (`killpg`, `taskkill /T`) because PyInstaller builds are two
processes.

## 2026-10-15 — Windows installer fixes (0.4.1, 0.4.2, PRs #2, #4)

Setup stops reIDM before replacing files ("DeleteFile failed; code 5"); a reIDM started
elevated can't be stopped from normal rights, so Setup now says so instead of failing.

## 2026-10-14 — IDM parity, capture before the browser saves (0.4.0, PR #1)

The extension holds `onDeterminingFilename`, pauses the browser's download, asks reIDM to fetch
the first byte, and only then cancels the browser's copy — no bubble, no *Save as*, no partial
file; anything reIDM can't take is resumed in the browser. Dynamic segmentation, refresh of
expired addresses (same size, ranges if partial), queue/scheduler, limiter, site grabber, `.ef2`.
Found by testing on Windows: native-host manifests had `\\?\` paths browsers can't launch.
