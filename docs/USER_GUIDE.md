# reIDM user guide

reIDM has two halves: a **service** that does the downloading, and the **window** you look at it
through. The service runs in the background — at login on Windows, on demand elsewhere — so
downloads carry on when the window is closed, and the browser extension can reach it at any time.
Opening the window starts the service if it isn't running.

- [The window](#the-window)
- [Adding downloads](#adding-downloads)
- [While a download runs](#while-a-download-runs)
- [Expired links: refreshing the address](#expired-links-refreshing-the-address)
- [Torrents](#torrents)
- [The queue and the scheduler](#the-queue-and-the-scheduler)
  - [Queues of your own](#queues-of-your-own)
- [Languages](#languages)
- [Making the window yours](#making-the-window-yours)
- [Statistics, data quota and metered connections](#statistics-data-quota-and-metered-connections)
- [The speed limiter](#the-speed-limiter)
- [The site grabber](#the-site-grabber)
- [Links from the browser](#links-from-the-browser)
- [AI models](#ai-models)
- [Debrid accounts](#debrid-accounts)
- [Image galleries](#image-galleries)
- [RSS feeds](#rss-feeds)
- [Remote control from a phone](#remote-control-from-a-phone)
- [Portable reIDM](#portable-reidm)
- [Archives](#archives)
- [FTP](#ftp)
- [aria2 RPC and Click'n'Load](#aria2-rpc-and-clicknload)
- [Import and export](#import-and-export)
- [Options](#options)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where reIDM keeps things](#where-reidm-keeps-things)

## The window

![The reIDM window](images/main-window.png)

**The first time** reIDM opens, a short welcome says where downloads go (*Change…* picks another
folder) and whether the browser extension is connected, with a way to set it up. *Get started*
or Esc closes it; Help › *Welcome…* shows it again.

**Toolbar.** Add URL · Resume · Pause · Pause All · Remove · Remove Completed · Options · Scheduler ·
Start Queue · Stop Queue · Site Grabber · Speed Limiter, and a search box that filters the list by
name or address.

**Categories** on the left sort downloads by type:

| Node | Shows |
|---|---|
| All Downloads › Video, Music, Images, Documents, Compressed, Programs, Other | by file type |
| *each category of your own* | the types of files you gave it (Options › Folders) |
| Unfinished / Finished | by state |
| Download Later | downloads added with *Download Later* or moved into the queue |
| *each queue you make* | the unfinished downloads in it ([Queues of your own](#queues-of-your-own)) |
| Queues and schedules… | opens the window that edits them |
| Site grabber… | opens the site grabber |

**The list** shows each download's name with a progress bar, size (or *x of y* while it runs),
status — *Downloading (8)* means eight connections are working — time left, transfer rate, when it
last ran, and its address (or the error, for a download that failed). Click a column header to
sort; click again to reverse. **Right-click a column header** to choose the columns: besides the
usual ones there are *Saved to* (the folder), *Added*, *Completed*, *Time taken* and *Average speed*
(both of finished downloads). View › *Columns…* also sets their order. Where they don't all fit, the
list scrolls sideways. A small clock before a name marks a download in the scheduled queue.

Select with a click anywhere on a row, Ctrl+click and Shift+click, or the checkboxes; **double-click** opens a
finished download, or shows the progress of an unfinished one. **Right-click** for: Open file, Open
containing folder, Pause/Resume, **Restart from the beginning…**, **Refresh download address…**,
add to or remove from the scheduled queue, move up or down the [queue](#the-queue-and-the-scheduler),
**Copy file** (or Ctrl+C), Copy address, **Properties…**, Remove from list, and Remove and delete the file…. A copied file can
be pasted into a folder, a chat or a mail, as if it had been copied in the file manager; with
several selected, all the finished ones are copied. Ctrl+C on downloads that haven't finished copies their
addresses. Deleted files go to the
**Trash** (the Recycle Bin on Windows), where you can get them back; tick *Delete for good, not to
the Trash* in the dialog to delete them outright. A file that can't go to the Trash (some network
drives) is left where it is. Windows deletes outright a file too large for its Recycle Bin.
Removing an *unfinished* download deletes what it has so far, whichever button you take; reIDM
says how much that is and asks first. It has no file in your folder yet: one of its name there,
the browser's own copy perhaps, is not touched. A search or a category unselects what it hides, so
nothing you can't see is removed along.

**Drag downloads onto a queue** in the sidebar (*QUEUES*, when shown) to move them into it: the
selection, or the row you drag.

**The status bar** counts downloads by state and says how much the unfinished ones still have to
download; with several selected, how many and how big those are instead. It shows whether the browser extension is connected
(*Browser: Chrome 153*; click it to set the extension up), the speed limit (click to change it),
the total transfer rate, and the free space on the download folder's disk (hover for the
drive unfinished downloads wait on, when that is another; it turns orange under 1 GB).

**The notification area.** reIDM puts an icon there (the system tray on Windows, the menu bar on
macOS, the panel on Linux desktops that show such icons). Closing the window hides it there —
downloads carry on — and clicking the icon brings it back; the first time, reIDM says so. The
icon's menu has Show reIDM, Add URL…, Pause all, Resume all, the speed limiter, *When done*, and
**Quit reIDM**, which stops the service too (it asks first if anything is downloading). After that, the next
download in the browser starts reIDM again; the question has a box, *Not until I open it*, that leaves it
closed (so does Options › General). Its
tooltip says how many downloads are running and how fast. Options › General turns the icon, and
closing into it, off; Advanced settings can make minimising hide the window there too. On a Linux
desktop with nowhere to show the icon (GNOME without the AppIndicator extension), there is none,
and closing the window closes it. So it does in a Wayland session, where a program has no way to
hide its window: the icon goes with it. *Tasks › Exit* always closes the window; the service keeps
downloading. Opening reIDM while its window is open or in the notification area brings that window
back rather than opening a second one.

**How far the downloads are** shows in the window's title, and on reIDM's button in the Windows
taskbar and the docks of Ubuntu, KDE and other Linux desktops that show a program's progress (with
reIDM installed from the `.deb`).

If the service stops while the window is open (*Background service not running*, top right),
**Start it again** beside it does; downloads carry on from where they were.

**When everything is done** (Downloads › *When done*, or the icon's menu): do nothing, exit reIDM,
sleep, hibernate or shut down the computer once nothing is downloading, waiting or being extracted
(paused, failed and sharing torrents don't count; one that reIDM tries again later does). It waits until something has run since you chose it, so
choosing *Shut down* with nothing to do doesn't shut the computer down a minute later. A
60-second countdown with **Cancel** comes up first, and the window comes to the front for it;
anything starting again stops the countdown. It happens once, and the choice goes back to *Do
nothing*; it is never kept when reIDM exits, so nobody's computer shuts down unexpectedly next
week.

## Adding downloads

**Add URL** (toolbar, Tasks menu, Ctrl+N, Insert, or just Ctrl+V with links on the clipboard).
The dialog fills itself with whatever links are on the clipboard when it opens.

- Paste one address or many, one per line.
- *Save as* names the file (single address only); leave it blank to use the server's name.
- *Save to* picks the folder for this download. **Recent** lists the last eight folders you
  saved into. The batch dialog and the site grabber have the same row. Under it is how much room
  that drive has. Where the size is known beforehand (a torrent's ticked files, an AI model, the
  site grabber with *Ask for file sizes*), *Doesn't fit* says how much more has to be free; you can
  start it all the same, and reIDM waits for room.
- **A video's page** — on YouTube, Vimeo, TikTok, Instagram, Facebook, X, Reddit, Twitch, SoundCloud and a
  few more — or a stream (`.m3u8`, `.mpd`) is downloaded as the video. Untick *This is a video* to save
  what the address itself answers with, and pick a quality beside it. The address of a playlist offers
  *Choose videos from the playlist…*. The same goes for lists you import, links you copy or right-click,
  and `reidm add`; never for a download the browser started. For a video on another site,
  use the button over it, or `reidm add --video`.
- **A video's picture, and its chapters.** *Its picture only*, the last of the qualities, saves the picture that stands
  for the video, in `Images`. *Each chapter as a file too*, under *Only a part of it, or its chapters*, puts the
  chapters into a folder beside the video, each a file of its own (`01 Intro.mp4`): with *Sound only*, the tracks
  of an album in one long video. It needs ffmpeg, and a site that gives chapters; a video without comes alone. Removing the video from the
  list with its file leaves the folder.
- **Only a part of a video**: under the address of one video, *Only a part of it, or its chapters* takes the times it begins and
  ends at (`1:20`, `1:02:03`); an empty one is the video's own beginning or end. The part is taken as it is and may
  begin some seconds early; *Exactly* cuts it right there by making it anew, which keeps the processor busy for a
  while. ffmpeg fetches the part and can't carry on where it stopped: after a pause it begins again, as the *Pause* entry says.
  The speed limit holds for it, except behind a proxy. With a SOCKS proxy it is refused, as ffmpeg would connect without it. The file's name ends with the times,
  and subtitles, chapters and SponsorBlock are left out, since they go by the whole video's times.
- **A link to a shared file** — on Google Drive, Dropbox, SharePoint (OneDrive for work or school), or a file's
  page on GitHub — is downloaded as the file, not as the page about it; a shared Dropbox folder comes as a ZIP
  file. In the same places, and only when the link opens without signing in: what is shared with your
  account alone is downloaded from the browser. Google Docs, shared Drive and SharePoint folders and personal
  OneDrive links are left as they are.
- **Start download** queues it now; **Download later** puts it in the scheduled queue without
  starting it.
- *More options › Expected checksum* (one address only): paste the MD5, SHA-1, SHA-256 or SHA-512
  the download page gives — `sha256:9f86d0…`, `SHA-256 9f86d0…` or just the hex. The finished
  file is checked against it; a mismatch shows *Checksum mismatch* and keeps the file. **Resume**
  checks the file again without downloading it (for when the expected value was wrong);
  **Restart** downloads it again.
  A finished file that is the right one isn't replaced by a wrong one when it is downloaded again: the new one is kept
  beside it as *name.wrong-checksum*.

**Drag and drop** onto the window: a `.torrent` file opens *Add torrent*; a `.txt` list of
addresses is imported; a link saved as a shortcut (`.url` on Windows,
`.webloc` on macOS, a `.desktop` link on Linux) opens Add URL with it filled in. Windows,
macOS and Linux hand programs dropped files only, not text, so a link dragged straight from a
browser page doesn't arrive unless the browser makes a shortcut of it.

**Watch the clipboard** (Options › General, off by default): when you copy a link to a file —
one of the types reIDM takes over from the browser, like `.zip`, `.iso` or `.mp4` — or a magnet
link, a small *Download this link?* box offers **Download**, **Later** (into the scheduled
queue) or **Dismiss**. Each link is offered once per session, and never one already in the
list or one reIDM copied itself (*Copy address*). reIDM looks about once a second while it is on, and not at all when
it is off.

**From any program.** Options › General › *Open magnet links, .torrent files and reidm:// links with
reIDM* (off until you tick it; on Windows also a box in the installer) makes a magnet link clicked
anywhere, or a `.torrent` file opened in the file manager, come to **Add torrent** here. It is set for you only, and
unticking it brings back the program that opened them before. On Windows the system's own
settings open next, because only there can you choose the program. Not on macOS yet, and not for a portable copy.

- `reidm-gui <address or .torrent file>…` does the same from a terminal or a launcher.
- `reidm://add?url=…` is a link that opens Add URL with an address filled in, for a web page or a
  script: the address percent-encoded, http, https, ftp or magnet, and `url=` again for each further one. Nothing else in
  the link is used.

Whatever comes this way only fills in the dialog: **nothing is downloaded until you press the button**,
and the buttons wait a moment, in case the dialog came up under a click meant for something else.

Adding an address reIDM already knows doesn't create a second copy: a paused or failed download
carries on, and a finished one is reported as already downloaded. Two addresses that differ only
in the order of their query parameters, or in a `#fragment`, count as the same download.

**Add batch download** (Tasks menu, or the button in Add URL) takes an address with one `*` and a
range:

| Pattern | From | To | Wildcard size | Gives |
|---|---|---|---|---|
| `https://site/img*.jpg` | 1 | 250 | 3 | `img001.jpg` … `img250.jpg` |
| `https://site/part-*.rar` | a | f | | `part-a.rar` … `part-f.rar` |

A preview shows how many addresses the pattern makes and the first and last one. One pattern can
make up to 10,000.

**From the browser,** downloads arrive by themselves — see
[Browser integration](BROWSER_INTEGRATION.md).

**A YouTube playlist** (Tasks › **Add YouTube playlist…**): paste the playlist's address — or a
channel's *Videos* page — and **List videos**. Every video is listed with its length, and, as
reIDM looks into each in the background, what it offers (*up to 2160p · VP9, AV1, H.264*). Choose
a resolution and a codec per video, or for all of them at once — **1080p H.264** (plays
anywhere), **720p H.264**, **4K**, **Best quality**, **Audio M4A**, **Audio MP3**, or any
resolution and codec by hand. *You get* says what each video will really be: where a video lacks
the codec at that height, it gets the nearest it has (*804p H.264*, *1080p VP9 (no H.264)*).
Besides the resolutions there are **Video only** (the picture without sound), **Audio only**,
**Subtitles only** (the subtitle files alone) and **Picture only**. Under the presets, for every video:

- **Save as MKV**: MKV holds every codec and the subtitles, and avoids a re-encode.
- **Subtitles**: languages to save with each video (`en, de`), instead of Options' own.
- **Sound language**: for videos dubbed in several, the one to download (`de`, `pt-BR`). A video without it
  keeps the language it was made in, which is also what an empty box gives.
- **Name files**: a template such as `{n} - {title}`. `{n}` is the video's number in the list,
  padded to the same width; the rest is as in *Names of videos* below, whose template is filled in here to begin with.

**Download** or **Download later** queues the selected videos, by default in a folder named after
the playlist inside `Video` (or `Music`, for sound only).

When a site stops answering partway through a long list, the window says how many of its videos came and why; *Try again*
asks once more.

**Videos from YouTube** come from the **Download with reIDM** button over the video: pick a
quality and it appears in the list, named after the video. reIDM fetches them with yt-dlp, which
it gets by itself the first time (see [YouTube](BROWSER_INTEGRATION.md#youtube)). They stop and
resume like any download; *Refresh download address* doesn't apply to them, because yt-dlp finds
the address afresh each time. Properties shows the format that was asked for. A video **dubbed in several languages** has
a **Sound** list above its qualities, the original first; what you pick goes with whichever quality you take.

**For every video**, Options › Advanced has four more: *Save videos' subtitles in these
languages* (language codes such as `en, de, pt-BR`; the subtitle files go beside the video),
*… and automatic subtitles where there are none* (YouTube's machine captions),
*… inside the video, not beside it* (one file with a track for each language, which players list by name; needs
ffmpeg. MKV takes every kind, MP4 and WebM only text ones. What doesn't go in, and the subtitles of sound alone, stays
beside it), and *Cut sponsor
segments out of YouTube videos* (SponsorBlock's community-marked sponsor, self-promotion and
"like and subscribe" parts; needs ffmpeg, which reIDM gets on Windows). All off by default. Sound
only also comes as **FLAC** — converted, so no better than what the site sends, but in a format
some players and editors want.

**Names of videos** (Options › Advanced, or `reidm options video_name`): how the file of every video is named that you
gave no name yourself. Text with any of `{title}`, `{artist}` (else the channel), `{channel}`, `{track}` (else the title),
`{album}`, `{date}` (2026-12-21), `{quality}` (1080p, or audio), `{site}` and `{id}` in it, such as `{artist} - {title}`; an example under
the box shows what comes of it. Characters that some system refuses in names are replaced, long parts are cut to
fit, and a name can't lead out of its folder. A name another file has already gets the video's id and format added. Empty, a
video is named after its title, id and quality.

**The programs behind it.** Options › Downloads › *Videos* lists what videos and galleries are fetched with —
yt-dlp, Deno, ffmpeg, gallery-dl — with the version of each, and whether it is reIDM's own copy or this computer's.
reIDM keeps its own up to date: yt-dlp and gallery-dl are looked at once a day, Deno and (on Windows) ffmpeg once a
month, when a video is fetched and never over a metered connection. **Update now** looks at once, which is the thing to try
when videos of a site stop working. Each new copy is checked against its published SHA-256 and takes the old one's
place only once it runs here. One installed on this computer is updated with the computer.
When the newest release doesn't help either, *Use yt-dlp's nightly builds* (Options › Advanced) takes the build of the
day, where a site's change is often mended weeks before the next release, though it is tested less. It comes with the next
video or with **Update now**, checked in the same way. Switched off again, the newest release comes back.

**A site that wants you signed in** (members-only videos, age checks): the browser hands its
cookies over with each video it sends. For a video added another way — a playlist, a pasted
address — Options › Advanced › *Cookies file for video sites* takes the full path of a
`cookies.txt` (the Netscape format that browser add-ons export). yt-dlp gets a private copy each
time, so it never changes your file. Keep that file private: it signs you in.
YouTube sometimes refuses a video to a signed-in viewer that it shows to anybody; reIDM then asks once
more without your sign-in.

**A stream that only says its bitrate** (many live recordings and HLS streams) gets a size worked
out from the bitrate and its length from the start, so the list shows how much is left.

**Something live** is recorded from the moment you add it until it ends, or until you right-click it › **Stop and keep
the recording** (also in Properties, and `reidm keep`): that finishes the file, and the download is complete. Pausing it instead ends that recording, which goes into
the download folder as *title (part 1).ts* and plays as it is; *Resume* begins the next one with what is on then. Nothing
recorded is written over, also when reIDM or the computer stops in between. A change of the speed limit waits for the
next recording.

### A file of that name is there already

The new download gets a number: `report (1).pdf`. To decide each time instead, choose *Ask* under Options ›
Advanced › **When a file of that name is there already**. The download goes on meanwhile, and the window
asks: **Keep both**, **Replace** or **Skip**. For one download, *Add URL* › *More options* has the same choice.

*Replace* deletes the old file only once the new one is whole, and its checksum right if it has one; until
then both are there. If the old file was changed or another download is using it, both are kept. As a
standing choice, *Replace the old one* also holds for what a web page offers under a name you have: *Ask* is
the safer one. Videos and torrents are always numbered.

## While a download runs

Every download is split into parts fetched in parallel — 8 connections by default, up to 32. When
a connection finishes its part early, it takes over half of whatever part has the most left. One that has come nearly to
a standstill while the others were fast is replaced by a new one, which goes on where it was: at most three times, not
while a speed limit applies, and the old one stays if the server refuses the new. A
server that refuses extra connections just ends up with fewer; the download carries on — and
reIDM remembers it: the next download from that server opens only as many connections as worked,
for two weeks, rather than being refused again. A server that is too busy for anyone for a moment
teaches nothing. `reidm hosts` lists what it has learnt.

**Properties** (double-click a running download, or right-click › Properties) shows:

![A download's properties](images/properties.png)

- the address (with *Copy*), the referrer and user agent it is sent with, and where it is saved;
- size, how much has arrived, the rate and time left;
- **Resume capability** — whether the server serves byte ranges. *No* means a stopped download
  has to start again;
- a **segment map**: the file as a bar, each part's progress filled in, and an orange mark where
  each connection is writing;
- **Limit this download to … KB/s** — a speed cap for this download alone, applied immediately;
- **Connections** — this download's own number of connections, changed at once while it runs:
  more are opened straight away, and those over a lower number stop where they are and hand their
  part to the others. *As in Options* goes back to the setting from its next start;
- for a finished download, **Time taken** and the average speed, counting only the time it was
  downloading (also in *Download complete*);
- for a finished download, **Integrity**: whether it matched the checksum it was added with, and
  **Verify**, which computes its MD5, SHA-1, SHA-256 or SHA-512 now and compares it with a value
  you paste;
- Pause/Resume, Open folder, Refresh address…, and Restart.

**Pausing and resuming.** *Pause* stops a download; *Resume* continues from where it stopped, even
after a restart of the computer. reIDM remembers each part's progress every few seconds, and if the
partial file on disk turns out to be shorter than its records — power loss, the file deleted — it
starts that download over rather than leave a hole.

**After a restart.** What was running or waiting when the computer or reIDM was shut down, or crashed,
carries on by itself when reIDM starts again (at sign-in, if it starts then). What you paused stays
paused, and a queue with hours of its own carries on only within them. If reIDM itself ends
unexpectedly three times in a row soon after starting, it leaves the downloads paused and says so in the
window, since one of them may be the cause. Options › Advanced › *Carry on with downloads when reIDM
starts* turns all this off; they are then listed as paused.

**When the file changed on the server.** When reIDM resumes, it tells the server which version of
the file it had (`If-Range`) and checks the total size. If the server now has a different file,
the download stops with *The file changed on the server since this download began*, instead of
splicing two versions together. Use **Restart** to fetch the new version.
Some sites keep one file on several servers which each name it differently, and the one your download
began with may be out of reach for good. If the file is still as long as before, the right-click menu
has **Same file: check and carry on**: with your word that it is the same, reIDM fetches three pieces
of what it has once more, compares them, and carries on if they are alike.

**Restart** never leaves you with less than you had: the finished file is replaced, or for a video
deleted, only once the new one is there. A torrent's files are checked again, and what is wrong or
missing is fetched.

**Retrying.** A connection that drops is retried five times, waiting 3 seconds, then twice as long
each time (up to a minute). A server that stops sending entirely for 60 seconds counts as a dropped
connection, and one that doesn't answer within 30 seconds too. All four numbers are in the
Advanced settings (retries 0 means for ever). A server that is busy or can't be reached when a
download starts is asked again in the same way.

When that doesn't help, the download gives its place to the next one and says *Trying again later*
(hover over it for why and when): after 1, 5, 15, 30 and 60 minutes, then it has failed. Getting further
starts the count again, *Resume* tries at once, and *Pause* leaves it to you. A download the server
refuses (an expired link, a sign-in), whose file changed, whose checksum is wrong or that has no room on
the disk is not tried again: it needs you. Videos and torrents have retries of their own. Options ›
Advanced › *Try downloads that failed again later* turns this off.

**How hard reIDM works.** The *performance* choice sets connections per download, downloads at the
same time, the disk-write buffer and the peers per torrent together: *Light* (4, 2, 64 KiB, 40) for
an old computer or a shared line, *Balanced* (8, 4, 256 KiB, 100, the default) and *Maximum* (16,
8, 1 MiB, 200) for a fast line and disk. Changing one of those numbers yourself makes it *Custom*.

**Not enough space.** reIDM doesn't fill a drive: before a download starts, and every few seconds
while it runs, it checks that what is left to write fits with 200 MiB to spare (Options › Advanced ›
*Pause downloads when the disk has less free than*). If not, the download stops with *Waiting for disk
space*, keeping everything it has; hover over it to see which drive, and how much more it needs. It
carries on by itself within half a minute of there being room (*Resume* checks at once; *Pause* makes
it wait for you).


**Proxy.** reIDM follows the system's proxy by default, can connect directly, or through a proxy
you set (HTTP, HTTPS or SOCKS5, with a user name and password, a list of hosts to reach
directly, and if you like the only sites to use it for). The system's proxy script (PAC) is followed on
Windows and macOS; elsewhere [enter the proxy it names](TROUBLESHOOTING.md#downloads). Videos use it too, and so do fetching the video tools and
looking for a new reIDM; torrents only through SOCKS5, if asked. The password is kept in the
settings file, readable by your user only, and never shown again.

**A server with a certificate of its own making.** An old router, a NAS or a lab server often has an HTTPS
certificate that it signed itself, or one that has expired, and reIDM refuses it. The failed download's
Properties has **Look at it…**, which shows what is wrong and the certificate's fingerprint. If the server
is yours and its settings page shows the same fingerprint, **Allow this certificate**: from then on that
certificate is good for that server, and for nothing else. Should the server ever answer with
another, it is refused again and reIDM says that it changed, since that is also what it looks like when
somebody else answers in its place. Options › Network lists those you allowed, and forgets them; so does
`reidm certificate`. It holds for `ftps://` servers too, not for videos.

**When a download finishes** reIDM shows a desktop notification (where there is a notification
area) or the small *Download complete* window, with *Open*, *Open folder* and *Close* — Options
› General chooses, or nothing at all. When many finish at once, one notification counts them.
Where notifications can't be shown (Windows can switch them off for every program, and a Linux
desktop may have no notification service), the *Download complete* window shows instead. A
download that fails is reported the same way (Advanced settings can turn that off). *Don't show
again* in the *Download complete* window turns it off.

When the window has something to say or to ask while you are in another program, its button in the
taskbar flashes (its icon in the Mac's dock jumps). It never takes the keyboard from what you are
typing, and a message about a failed download stays until you have looked at the window.

**Opening files by themselves.** Options › General › *Open these types of file by themselves* takes
a list such as `pdf, epub, mp3`; it is empty until you fill it in. One download can be told the same
in its Properties: *Open when it finishes*. Only documents, pictures, music and videos open this
way — never a program, a script, an archive or a web page, whatever is in the list, because a web page can
start a download without asking you. At most three open at once, and only while reIDM's window
or its icon is there.

**Play while it downloads**, in the right-click menu and in Properties of an unfinished film or song, opens it
in your player. The player can jump: a connection goes to fetch what it asks for next, and the player waits until
that is there. If it stutters, the film needs more than your connection gives; pause it for a while. It works for
files from a web server; what yt-dlp or a torrent puts together can be played once it is finished. The address the
player gets works for this one download, on this computer, until reIDM's service stops.

**The same file on several servers.** In *Add URL*, put the addresses one a line and tick *More options ›
These are one file, on several servers*; or drop a **Metalink** file (`.meta4`, `.metalink`, as Linux
distributions publish them) on the window, or *Import list…* it. The first server is used, and when it gives
up the next that has a file of the same size takes over. With a checksum (a Metalink file brings one) it goes
on where the first stopped, and the finished file is checked; should the parts not fit together after all,
it is fetched again from one server. Without a checksum it starts from the beginning, because nothing would
show that both servers have the same file; so a server that is only busy is waited for first. Properties lists
the other servers under *Also at*.

**Moving downloads to another folder.** Select them, right-click › **Move to folder…** (or `reidm move 12 13
--to FOLDER`). Finished files move there, and take a number if a file of that name is there already. To
another drive a file is copied, the copy is read back and compared, and only then is the original deleted;
the status says *Moving (40%)*, and *Stop moving* leaves it where it was. A download that isn't finished goes
to the new folder when it is. Torrents stay where they are, since they are shared from there, and a video has
to be paused first. Subtitles saved beside a video and what was extracted from an archive don't move along.

## Expired links: refreshing the address

Many download links stop working after a while — signed CDN links, session links. The download then
fails with *the link has expired*, and keeps what it has: it can carry on from where it was with a
fresh link to the same file: **right-click › Refresh download address…**

**Before it comes to that** reIDM tries by itself: a download the browser sent remembers the link it
began with, and when the address that link led to has expired, reIDM asks the link for a new one. It
is used only if the file at the end of it is the same, by its size and its version.

- **Open the download page.** reIDM opens the page the download came from, when it knows it, and waits up
  to three minutes: click the link there again, and it becomes this download's new address.
- **Paste the new address.** reIDM checks it is the same file — the same size — before switching,
  and refuses an address that leads to a different file.
- **Capture it from the browser.** Choose *Capture it from the browser*, then open the download
  page in the browser and click the download link again. The next download the browser hands over
  that is the same file becomes this download's new address — the browser doesn't start a second
  copy. reIDM waits up to three minutes.

From a terminal: `reidm refresh <id> <new-url>`.

### The headers a download is asked with

Some sites give a file only to a request that says the right things: the page it came from, a cookie, a key.
Properties › **Headers** › *See and change…* shows what reIDM says for this download, and lets you change it.
To take over what your browser says, open its developer tools (F12) › *Network*, right-click the request,
choose *Copy as cURL*, and paste that into the window. `Name: value` lines work too. Then resume the
download; one that is running goes on with the new ones by itself.

What may sign you in (cookies, `Authorization`, any name reIDM doesn't know) isn't shown again, only that it
is there. These headers go to the address's own host and nowhere else, and are forgotten when the download
gets an address on another host. Which part of the file is asked for, and how, stays reIDM's to say (`Range`,
`Host`, `Accept-Encoding` and the like). A video takes *Referer*, *User-Agent* and *Cookie*; FTP and torrents
have no headers.

## Torrents

reIDM downloads torrents, and shares them back — *seeding* — the way a torrent client does.

**Adding one.** Any of these:

- click a **magnet link** in the browser (reIDM's extension takes it; Alt+click leaves it to
  another program), or download a **`.torrent` file** — reIDM fetches it with your cookies, so a
  private tracker's work too, and adds the torrent it describes;
- **Tasks › Add torrent…**: paste a magnet link, a torrent's info hash or a `.torrent` address, or *Browse .torrent…*
  (one file or several; several are offered one after another, with *Skip this one*).
  **Show files** lists what is in it — tick only the files you want — then **Download** or
  **Download later**. For a magnet link, the list waits until a peer describes the torrent, which
  can take minutes in a quiet swarm (up to 30 before it gives up and says so; *Resume* keeps
  looking). *Peers to try first* takes the `address:port` of computers known to share it — one
  on your own network, say; a magnet link's own `x.pe` peers are tried first anyway;
- drop `.torrent` files on the window, or put them in the **watched folder** (Options ›
  Torrents): each one put there is added and starts, and is renamed `….torrent.added`;
- `reidm add 'magnet:?xt=…'` or `reidm add file.torrent` in a terminal.
- **An info hash alone**, as some sites give it (40 hex digits, or 32 letters and digits), counts as its magnet link in all of
  these places, and so does a line of its own in **Add URL**, where magnet links can be pasted too. Peers are then found
  through the DHT and your extra trackers only.

A torrent sits in the list like any download: it takes a turn in *Downloads at the same time*,
stops and resumes where it was (even across restarts), and is filed by what it holds (a film in
`Video`, an `.iso` in `Programs`; a torrent of many files is a folder of its name). A torrent
never writes over a file that is already there: if `debian.iso` or the folder `Album` already
exists, the new torrent goes into `debian/debian.iso` or `Album (1)` instead. The same torrent
can't be in the list twice, whether its link is a magnet (in either form of its hash) or a
`.torrent` from another site. The status column says
*Downloading · 25 peers*; *Transfer rate* shows the upload beside the download (*↑ 120 KB/s*).
Properties shows its info hash, what it has uploaded, its share ratio, its peers and — for a
torrent of several files — each file's progress. A torrent that has brought nothing for three minutes
goes on looking, but no longer counts as one of the downloads running at once, so it holds up no other.

**Choosing its files again.** In Properties (or right-click › **Choose files…**), tick or untick
a torrent's files and **Apply**. A file ticked later is downloaded, even after the torrent has
finished — it becomes a download again until that file is complete; one unticked stops and keeps
what it has.

While a torrent is downloaded or shared, the files you left out are there as empty ones. They go once it is
finished and no longer shared. One that shares a piece with a file you chose holds that piece, and stays.

**Files to leave out.** Options › Torrents › *Files to leave out* takes names, one a line, with `*`
for any letters: `*.nfo`, `sample*`, `*.txt`. A torrent's files with those names come unticked in
*Add torrent*, and aren't downloaded when a torrent is added without choosing its files — from a
feed, the watched folder, the browser or *Download all*. A name with a `/` is matched against the
file's path in the torrent (`Extras/*`). Names that would leave out every file leave out none.

**Seeding.** When a torrent is complete, it goes on sharing it with others until it has uploaded
as much as its own size (a *ratio* of 1.0), then stops: *Seeding · ratio 0.45 · 12 peers*.
Right-click › **Stop seeding** or **Seed again** for one torrent; Options › Torrents for all (the
port and the DHT are under *Advanced settings*):
A torrent that isn't shared any more is let go of, so programs from it start and others can open its files; *Seed again*
checks them once more first.

| Option | |
|---|---|
| When a torrent is complete | don't share it, share it until it has sent 0.5, 1, 2 or 5 times its size, or for as long as reIDM runs |
| Upload limit | the cap on what torrents send, in KB/s (0: none). The download limit is the speed limiter's |
| Folder for torrents | none: with the other downloads. Set, new torrents go there, into a folder for their type if *Folders* sorts by type. A rule, or a folder chosen for one torrent, still wins |
| Extra trackers (with *Advanced settings*) | none. One a line; every new torrent is announced to them as well as to its own, which can find people for one whose trackers are gone. Whoever runs a tracker learns your address, as with any. A torrent marked private is never announced to them, nor is a magnet link that names a tracker until its description says that it isn't private |
| Watched folder | `.torrent` files put here are added and start, then renamed `….torrent.added`; one that isn't a torrent is renamed `….torrent.invalid`. Looked at every few seconds |
| Files to leave out | names of files not to download unless ticked, one a line (see above) |
| Stop sharing a torrent after · Stop sharing a torrent nobody took from for (Advanced) | 0 · 0: no limit. Hours of sharing, and minutes in which nobody took anything. Whichever comes first, one of these or the ratio, ends it. Time reIDM was closed or waited doesn't count, and *Seed again* starts from zero |
| Torrent listening port (Advanced) | where other peers connect to you (default 6881); reIDM asks your router to forward it. 0 picks any free port. Another torrent program on the same port makes reIDM pick another |
| Use the DHT to find peers (Advanced) | needed for most magnet links |

**Torrents nobody shares, from the web.** Many torrents, all of the Internet Archive's among them, name a web
site that has the same files (a *web seed*). When a torrent has brought nothing for a minute, reIDM fetches
what is missing from there. Each piece is compared with the torrent before it is written, and all of them
are checked again when it is done, so a wrong or changed file on the site can't get in. Peers that turn up
meanwhile are used as well. Only public web sites are asked, whatever the torrent says.

**Without torrents.** Where using torrents is risky, or simply unwanted, untick *Use torrents and magnet
links* at the top of Options › Torrents (or `reidm options torrents off`). The torrent engine then doesn't
run: no port is open, no tracker or DHT is asked, nothing is shared, and the watched folder rests. Torrents
under way pause, and a new magnet link or `.torrent` is refused with a word of why. Switched on again,
*Resume* and *Seed again* carry on.

The first time, **Windows Firewall** asks whether reIDM may accept connections: allow it, or
others can't reach you and seeding does little. Removing a torrent with *delete the file* removes
all of its files.

## The queue and the scheduler

*Download Later* (in Add URL, the batch dialog, the site grabber and the extension's grabber) puts
downloads in the **scheduled queue** without starting them. Right-click › *Add to the scheduled
queue* moves any unfinished download into it.

- **Start Queue** / **Stop Queue** (toolbar) start or stop everything in it now.
- The **Scheduler** starts the queue at a time of day, and can stop it again:
  - *Start at* and *Stop at* are local time, 24-hour. A stop time earlier than the start time
    means the next morning (start 23:00, stop 06:00).
  - Pick the days; all days selected means every day.
  - If the computer was asleep at the start time, the queue starts when it wakes — and if it slept
    through the stop time as well, it stays stopped.

### Queues of your own

Besides *Download Later* you can make queues of your own — *Night*, *Work*, *Big ISOs* — each
started and stopped by its own schedule, with its own speed limit. Open **Queues and schedules…**
(at the bottom of the sidebar's QUEUES, in Tasks, or the toolbar's *Scheduler*):

- **New queue** adds one; give it a name. **Delete** removes it, and its downloads move to
  *Download Later* — nothing is lost.
- **Start and stop it on a schedule**: the same times and days as *Download Later*'s.
- **Limit this queue's speed to**: shared by all of the queue's running downloads, and applied
  together with the overall limit and each download's own — the lowest wins.
- **Downloads at once**: how many of this queue's downloads run together (0: up to the overall
  *Downloads at the same time*, which always applies as well).
- **Start now** / **Stop now** start or stop that queue alone.

In the list, a small clock marks a download that waits for a queue: grey for *Download Later*, and in the
queue's own colour, as in the sidebar, for the others. Point at it for the queue's name.

Put downloads in a queue with **Download later…** in Add URL, *Add batch download* or the site grabber (it
lists your queues; the one you chose last has a button of its own, *Download later: Night*), or
right-click › **Move to** *a queue* (and **Move to Download Later**). Each queue has its own entry
under QUEUES in the sidebar, with how many unfinished downloads it holds. A download that finishes
leaves its queue.

**Queue order.** Downloads waiting for a free slot start in the order of the queue, which you
can change: right-click › **Move to the top**, **Move up**, **Move down**, **Move to the
bottom**, or Ctrl+↑ / Ctrl+↓. Several selected downloads move together and keep their order.
Or drag them: sorted by that place, a row dropped between two others goes there.
View › *Show each download's place in the queue (#)* adds a column with it; click its header to
sort by it.

However many downloads the queue starts, no more than *Downloads at the same time* (Options) run
at once; the rest wait their turn. New downloads join at the back. That limit applies to all
downloads, not just the queue.

**Keeping the computer awake.** While a download transfers, reIDM keeps the computer from going to
sleep by itself (an option, on by default; also while seeding, if you ask), and lets it sleep 30
seconds after the last one.

**When everything is done**, reIDM can also quit, or put the computer to sleep, hibernate or shut it
down: Downloads › *When done* (see [The window](#the-window)), or `reidm when-done shutdown`.

## Languages

reIDM's window follows the system's language when it is one of these, or the one picked in
**View › Language**: English, Čeština, Deutsch, Español, Français, Bahasa Indonesia, Italiano,
日本語, Português (Brasil), Русский, Türkçe, Tiếng Việt, 简体中文 and 繁體中文 (also for a system set to
Hong Kong or Macau). The menus, toolbar, sidebar,
columns, statuses, the right-click menu, the notification-area icon's menu, the status bar and the common buttons are translated;
the longer explanations in dialogs are in English for now. Options › General has the same choice.
Letters the window's own font lacks, in these languages and in file names of any other, are drawn
with one of the computer's fonts; on Linux, a script shown as boxes needs a font installed
(`fonts-noto-cjk` for Chinese, Japanese and Korean, `fonts-noto` for most others). Arabic and
Persian aren't offered yet: the window can't be laid out from right to left. Translations were made for reIDM and may read stiffly in
places; corrections are welcome (`crates/reidm-gui/i18n/<language>.json`).

## Making the window yours

Everything here is under **View**, and saved for next time.

- **Columns…** — tick the columns the list shows and move them **Up** or **Down**; *File Name* is
  always there. **Reset** brings back every column in the usual order.
- **Sidebar** — show or hide the *Categories*, *Queues* and *Grabber* sections, or the whole
  sidebar.
- **Colours and sounds…** — an accent colour (seven, or any colour with the last swatch); a colour
  too light to read on is darkened just enough. A sound **when a download finishes** and **when
  one fails**: none, reIDM's chime, or a sound file of yours (WAV plays everywhere; other formats
  where the system's player knows them). **Play** tries it. A batch finishing together sounds once.
- **Mini window** — a small window that stays on top of others, with the download speed and what
  is downloading; close it, or untick it, to put it away. **Open** shows the main window.

A download's **Properties** show its speed over the last five minutes, with the peak.


## Statistics, data quota and metered connections

**Tasks › Statistics…** shows what was downloaded today, this month and in all (bytes, files
finished, files failed), a bar a day for the last 30 days (hover a bar for its day), and the sites
most downloaded from. Bytes count as they arrive, whatever the download is. **Clear statistics**
forgets it all. Options › Advanced › *Keep download statistics* off keeps none: what there was is
deleted, nothing is written, and no site is named. The data quota then counts from when reIDM
started.

**A data quota** (Options › Advanced › *Data quota*, in MiB; *Count the quota per month* for a
monthly one): once that much was downloaded, downloads stop and wait — a bar across the top of the
window says so — and carry on by themselves the next day (or month), or as soon as the quota is
raised or set to 0.

**Wait while the connection is metered** (Options › Advanced): when Windows, or NetworkManager on
Linux, marks the connection as metered — a phone's hotspot, a capped mobile plan — downloads wait,
and carry on by themselves on an unmetered one. Finished torrents stop sharing meanwhile too. reIDM
asks the system once a minute. macOS doesn't
say whether a connection is metered, so there this does nothing.

**The browser's sign-in cookies** (Options › Advanced › *Use the browser's sign-in cookies only
for*): sites separated by commas — `example.com` covers its subdomains. Empty is every site, as
usual. Tick *… for every site except those instead* to turn the list around. A download from
another site arrives without the browser's cookies, whichever extension, aria2 front-end or list
it came from. From a terminal: `reidm cookies only example.com`, `reidm cookies none`.

## The speed limiter

**Speed Limiter** (toolbar, Downloads menu, or click *Speed limit* in the status bar) caps the
total download speed — shared across every download and connection — and applies immediately to
transfers already running. Turning it off keeps the value for next time. A single download can
also have its own, lower limit in its Properties.

Videos and torrents are fetched by other engines (yt-dlp, and the torrent engine), which can't
draw from reIDM's shared allowance connection by connection. Each gets an even share of the limit
— with four downloads running, a video may use a quarter of it — and what they fetch is counted
against the rest, so together they stay close to the limit. Two differences remain: a video keeps
the share it started with until the limit itself changes (a new limit restarts its yt-dlp, which
carries on where it was, within a few seconds), and the total can briefly run over the limit
while downloads start and stop.

From a terminal: `reidm limit 500K`, `reidm limit 2M`, `reidm limit off`.

## The site grabber

**Site Grabber** scans a web page for links to files, optionally following links to other pages up
to three levels deep, and lists what it finds — nothing is downloaded until you choose.

- **Types** — extensions to keep, comma-separated; blank means the common file types.
- **Same host only**, **Include** / **Exclude** text, and **Ask for file sizes** (one request per
  file, so slower).
- Download the selection now or later, into the folder in *Save to*, or export the list.

The grabber reads the page's HTML as the server sends it. For pages that build their links with
JavaScript, or that need you signed in, use the browser extension's **Resource grabber** instead —
it sees the page as you do. reIDM says so when a page looks script-built rather than reporting
"nothing found".

### A whole folder

Many servers show a folder as a page called *Index of …*. Tick **The whole folder** in the site
grabber, and reIDM lists every file in it and in the folders below, whatever its type, and saves them
in the same folders inside *Save to*. An `ftp://` or `ftps://` address is always taken like that. Untick
what you don't want before you download.

It looks at nothing above the address you give, nor on another site, whatever the page links to. It
goes ten folders deep and stops at 10,000 files, 2,000 folders or two and a half minutes; when that cuts
something off, or a folder can't be read or shows a page of its own, a line above the list says so. The
sizes are the server's own, often rounded. Folder pages that scripts draw, and most cloud folders, are not lists
of this kind.

**A folder on Google Drive** that is shared with everybody who has the link is taken the same way: paste its address
(`https://drive.google.com/drive/folders/…`). Google's documents, sheets and slides come as Word, Excel and
PowerPoint files. Sizes aren't given. A folder that needs a sign-in isn't read, and Google gives a file that many
people have downloaded only the next day; reIDM then says so rather than save the page about it.

## Links from the browser

Another download manager's browser extension (Prism's, Mister Download Manager's, Awesome
Downloader's — see [Browser integration](BROWSER_INTEGRATION.md#other-download-managers-extensions))
can send a whole page's links: *Download all links*, *all images*, a selection's links. reIDM
doesn't download them straight away — a page's links are mostly other pages. They wait in **Links
from the browser**, which comes up by itself:

- **Files** and **Video and audio** are ticked; **Pictures** and **Web pages** are listed to tick by
  hand. The buttons along the top show one group at a time.
- **All**, **None** and **Invert** act on what is shown, and the **Filter** beside them narrows that:
  see [Long lists](#long-lists).
- **Download** adds the ticked links, each with the cookies it came with; **Download later** puts
  them in the scheduled queue; **Dismiss** drops the list.
- Several lists wait their turn; the window says how many. A list nobody acts on is dropped after
  an hour.

## Long lists

A torrent's files, a page's links, a playlist, a gallery and a model's files are ticked the same way:

- **Shift+click** gives every row between the last one clicked and this one the same tick.
- **Filter** shows only the rows that fit: words of the name (`cd1 live`), a type (`*.flac`), a size where it is
  known (`>100MB`, `<5MB`), or several together. What is hidden keeps its tick.
- **All**, **None** and **Invert** act on the rows shown: to take only the FLAC files, press *None*, filter by
  `*.flac`, and press *All*.

## AI models

**Tasks › Add AI model…** downloads a model from [Hugging Face](https://huggingface.co): type its
name (`TheBloke/Llama-2-7B-GGUF`) or paste its page's address, and **List files**. reIDM ticks
what you most likely want:

- a **GGUF** model: one quantization — Q4_K_M if there is one, else the nearest common choice
  (a model split into parts comes whole);
- otherwise the **weights in one format** — safetensors before `.bin` or `.pt` — with the
  configuration, tokenizer and model card beside them.

Tick other files to add them, then **Download**. Each file downloads over many connections into
`Models/<organisation>/<model>/` in your download folder, or LM Studio's model folder with *Into
LM Studio's model folder*, and is **checked against the SHA-256** the Hub publishes for it: a file
that doesn't match fails, saying so. `reidm model` does the same from a terminal, and AI agents can
ask for a model with the `add_model` tool.

**Gated or private models** (Llama, Gemma…) need you to accept their terms on their page and your
Hugging Face token: set `HF_TOKEN` in the environment reIDM starts in. **A mirror** such as
hf-mirror.com: `HF_ENDPOINT=https://hf-mirror.com`, or `reidm model --endpoint`.

## Debrid accounts

A debrid service (Real-Debrid, AllDebrid, Premiumize, TorBox, Debrid-Link) downloads from file hosts —
1fichier, Rapidgator, Uploaded and hundreds more — through your paid account, at full speed and
without the hosts' waiting pages. **Tasks › Debrid accounts…** (also in Options › Downloads): paste the
API token from the service's site (**Get token** opens the page), tick **On**, **Save**, then
**Check** to see that it works and until when your subscription runs.

Then add a file host's link as usual — Add URL, a pasted list, Click'n'Load, the command line.
When a download whose host your account supports starts, reIDM asks the account for a direct link
and downloads that, over many connections; the list keeps the host's link, and each resume asks
for a fresh direct link (they expire within hours). With more than one account, the first one
that supports the host is used. A link the account refuses fails with the service's reason.

The token is saved in reIDM's settings file, readable by your user only, and is never shown again:
the field stays empty, and an empty field keeps the saved token. From a terminal:
[`reidm debrid`](CLI.md#debrid).

## Image galleries

**Tasks › Add image gallery…** downloads every image of a gallery, album or profile: paste its page
(Imgur, Reddit, Pixiv, DeviantArt, Flickr, Tumblr and the many other sites
[gallery-dl](https://github.com/mikf/gallery-dl) knows) and **List files**. Every file is ticked;
untick what you don't want (**All** / **None**), then **Download** or **Download later…**. Each
file is an ordinary download — many connections, resumable, one line in the list — saved into
`Images/<site>/<gallery>/` in your download folder. A video in a gallery is fetched through yt-dlp,
as video pages are.

The first time, reIDM fetches gallery-dl (the project's own standalone build, checked against the
SHA-256 GitHub records for it) and keeps it up to date; on a system it has no build for (Linux on
Arm, say), install gallery-dl yourself (`pip install gallery-dl`) and reIDM uses that. Sites that
need you to sign in: gallery-dl's own configuration file (cookies, accounts) is used as usual. From
a terminal: [`reidm gallery`](CLI.md#gallery).

## RSS feeds

**Tasks › RSS feeds…** watches feeds — a podcast, a project's releases, a torrent site's feed — and
downloads each new entry whose title matches. **New feed**, then:

- **Address**: the feed's address (RSS or Atom; it usually ends in `.xml`, `/feed` or `/rss`), or the
  page of a **YouTube channel or playlist**, whose new videos then arrive by themselves.
- **Titles with**: words the title must all contain, separated by commas, any case; `1080p|720p`
  means either. Empty takes every entry.
- **But not**: words none of which the title may contain (`trailer, cam`).
- **New entries**: *Download Later*, one of [your queues](#queues-of-your-own), or *Start at once*.
- **Check every**: 5 minutes or more (30 by default). *Checking* turns a feed off without deleting it.
- **Folder**: where its downloads go; by category when empty.

**Preview** fetches the feed and ticks the entries the filter takes, before anything is saved, so
the filter can be tried. **Save**, then **Check now** to check at once.

The **first check** only remembers what the feed lists, so adding a podcast doesn't download every
past episode — tick *On the first check, also take what is already there* to take those too. From
then on each entry is taken once, even across restarts. One that can't be added for now, because
its folder's drive isn't there, is tried again at the next check. The window shows when each feed was last
checked, why the last check failed if it did, and what it took. An entry's enclosure (the file a
podcast episode is), magnet link or media link is downloaded rather than its web page; magnet and
`.torrent` links become torrents, and a link to a video's page the video, in the quality set in Options.
YouTube's feeds list the newest 15 videos: for the older ones use **Add YouTube playlist…**. From a terminal: [`reidm feed`](CLI.md#feed).

## Remote control from a phone

Options › Advanced › *Remote control from the local network* lets a phone or another computer at
home use reIDM from a browser: set a password in Help › Browser integration, which then shows the
address to open (`http://192.168.1.20:61080/`). Signed in, the page adds links, shows the list and
pauses, resumes or removes downloads. It answers devices on the local network only, and can't
open or delete files on this computer. Everything about it — and running reIDM on a server or in
Docker — is in [Server and remote control](SERVER.md).

**On Android (and iPhone)**, open the page and choose the browser's *Add to Home screen* (Chrome:
⋮ menu; Safari: Share): reIDM gets its own icon and opens on its own, like an app. There is no
separate reIDM app for phones — the phone is the remote control, and the downloads happen on the
computer or server running reIDM.

## New versions

When reIDM's window opens it asks GitHub whether there is a newer release (Options › General turns that off; *Help › About
reIDM › Check for updates* asks at any time), and a bar at the top says so. From there:

1. **Download** fetches the installer for your system from reIDM's releases into reIDM's own folder and checks it against the
   SHA-256 that GitHub gives for it. A file that doesn't match is deleted. Nothing is installed yet.
2. The button then says what comes next. **Windows:** *Close reIDM and install* starts the installer, which closes reIDM,
   replaces it and starts it again. **macOS:** *Open the disk image*; quit reIDM and drag the new one to Applications.
   **Debian, Ubuntu:** *Open in the system's installer*, which asks for your password; reIDM itself never does.

A portable copy, one from the plain Linux archive, the RPM or your distribution's packages is told how to update by hand
instead. So is a release whose file has no SHA-256 at GitHub.

**What the check is worth.** It catches a file that was damaged or swapped on its way to you. It can't tell a release that
somebody published after breaking into the project's GitHub account, because the SHA-256 comes from the same place: only
signed installers could, and reIDM's aren't signed.

## Portable reIDM

A copy of reIDM with a file named `portable` (or `portable.txt`) beside its programs keeps
everything in its own folder — its list and settings in `data/`, downloads in `Downloads/` — and
registers nothing with the computer: it doesn't start at sign-in, and doesn't register its browser
helpers (run `reidm install-host` if you want them there). That is what the Windows
`…-portable.zip` is: unzip it onto a USB stick and run `reidm-gui.exe`. Any copy becomes portable by
adding the file; deleting it makes it an ordinary installation again (its `data/` stays where it is).

## Archives

A finished ZIP, tar.gz, 7z or RAR can be **extracted** into a folder beside it, named after it
(`photos.zip` → `photos/`, or `photos (2)/` when that exists). The archive itself is kept, unless you say otherwise.

- **By hand:** a finished archive's Properties and the *Download complete* window have **Extract**. Properties shows how it went (*Extracted:
  12 file(s) in …*, with *Open that folder*). `reidm extract <id>` does the same from a terminal.
- **Every time:** Options › Advanced › *Extract archives when they finish* (off by default).
- **ZIP and tar.gz** are extracted by reIDM itself. **7z, RAR** and the rest need **7-Zip**: on
  Windows its installer's (`7-Zip\7z.exe`) or PeaZip's, on macOS and Linux `7zz`, `7z` or `7za` on the PATH
  (the `7zip` or `p7zip` package). Without it, Properties says so.
- Split archives (`film.part1.rar`, `backup.7z.001`) are extracted once, when the last of their volumes
  in the list has finished, in whatever order they come. *Extract* on any of them extracts the whole archive.
- **Passwords:** an archive that wants one is tried with those you saved (Options › Advanced ›
  *… and save this password for archives*, or `reidm archive-passwords add`), up to 20 of them. When none
  fits, Properties asks for this archive's own, and can save it for the next. This needs 7-Zip, for a ZIP
  too. reIDM types the password into 7-Zip rather than putting it on its command line, where other users
  of the computer could read it. The saved ones are kept in the settings file, readable by your user only,
  and never shown again.
- **Not keeping the archive:** Options › Advanced › *… and move them to the Trash afterwards* (off). Only
  archives extracted by themselves, all their volumes with them, and only when everything in them came out:
  one with a link or an entry that was skipped stays. The download then opens the extracted folder.
- Nothing is written outside that folder: entries stored with their full path (`C:\Users\…`, `/home/…`)
  land in folders of those names inside it, and entries with `..` and links are skipped. An archive that says it holds more than the drive can spare is refused before anything is
  written.

## A program after each download

Options › Advanced › **A program after each download** starts a program of yours for every download that
finishes: a virus scanner, a script that sorts files. Give its full path, and its arguments one a line;
`{file}` stands for the file, which comes last if you don't say where. Nothing is set to begin with.

- `/usr/bin/clamscan` with `--no-summary`, or on Windows
  `C:\Program Files\Windows Defender\MpCmdRun.exe` with `-Scan`, `-ScanType`, `3`, `-File`, `{file}`.
- A script needs its first line (`#!/bin/sh`) and to be executable; on Windows name the program that runs it
  (`powershell.exe`, `-File`, the script, `{file}`), since `.bat` and `.cmd` files are refused.

It gets the finished file under its final name, after its checksum was checked and before an archive is
extracted. If it ends with another code than 0, the status says *Problem reported*, Properties say what about,
the archive is left as it is, and what the program said is in reIDM's log. The file itself is not touched. It may
take ten minutes, two run at once, and the computer isn't shut down in the middle of it.

No shell is involved, so a file's name can't give orders. Still, choose only a program you trust with
files from anywhere, and one that other users of the computer can't change. It can be set here or with
`reidm options run_after`, never from a phone, a browser or a backup.

Keep the program, and a script it is given, in a folder of its own. In a folder that downloads are saved to it isn't
run, since a web site could put something beside it that it would load; the download then says so.

## FTP

`ftp://` and `ftps://` addresses download like web ones — paste them into Add URL, or send them
from the browser, the command line or an aria2 program. A file of 1 MiB or more goes over several
connections, as many as for web downloads (Options › Advanced), each a session of its own
fetching one part; a part whose connection breaks is fetched again by another in the same run. A
server that lets in fewer sessions gets every part through the ones it allows, and reIDM remembers
its limit for next time; a server that can't restart a transfer part way gets one connection. A
broken download resumes where it stopped. reIDM notes the file's size and date on the server, and
refuses to continue onto a file that has changed since.

Over several connections, one that breaks or is refused is tried again as often as Options says
(*Retries*). A server that goes quiet is given up on after the time it has to answer.

To sign in, save the user name and password for the server in Options › Network › *Site logins*, or put them
in the address: `ftp://me:password@ftp.example.org/file.iso` (they are kept with the download then, as part
of its address). Without either reIDM signs in as `anonymous`. `ftps://` means explicit FTPS (`AUTH TLS`); a server with a certificate of its
own making is allowed as [a web server is](#while-a-download-runs). Of a server with several addresses the first that answers is
taken, IPv4 ones first. FTP goes straight to the server: the
proxy in Options is for web addresses.

## aria2 RPC and Click'n'Load

Two ways for other programs to hand reIDM their downloads, both **off by default** and both
listening on this computer only (`127.0.0.1`). Options › Advanced turns them on; so do
`reidm aria2 on` and `reidm click-n-load on`.

**aria2 RPC.** Many programs send downloads to *aria2* over its JSON-RPC: AriaNg and other web
front-ends, browser add-ons made for aria2, NAS dashboards, scripts. With *Answer aria2 RPC
calls* on, reIDM answers in aria2's place: give those programs reIDM's **address**
(`http://127.0.0.1:6800/jsonrpc`, or `ws://…` for a WebSocket) and **secret** — Help › Browser
integration shows both with *Copy* buttons, and `reidm aria2` prints them. What they add is an
ordinary reIDM download: in its category, in the list, under the speed limit and the queue. They
see reIDM's whole list, and can pause, resume and remove (a finished file is kept, as in aria2).

- *aria2 RPC port* — 6800, aria2's own. If aria2 itself runs here, choose another (the window and
  `reidm aria2` say when the port is taken).
- *Let web pages use aria2 RPC (AriaNg in a tab)* — off: programs and browser add-ons can call
  reIDM, a web page of another site can't. Turn it on to use AriaNg in a browser tab.
- `reidm aria2 new-secret` makes a new secret; programs then need it.

Not there: changing a download's address (refresh it in reIDM instead), stopping reIDM
from an aria2 program. Options reIDM has no counterpart for are accepted and ignored.

**Click'n'Load.** Link-sharing sites offer a *Click'n'Load* button that sends a folder's links to
a download manager on port 9666, often encrypted. With *Answer Click'n'Load* on, they come to
reIDM. **Any web page can send links this way**, so they never download by themselves: they wait
in [Links from the browser](#links-from-the-browser) until you pick. DLC containers aren't read.

## Import and export

**Tasks › Import a list…** reads a plain list of addresses (one per line, `#` comments allowed), or a
whole list saved by reIDM. A file larger than 64 MB isn't read.

**Tasks › Export as a URL list (.txt)…** writes the addresses alone.

**Tasks › Export the whole list (.json)…** also writes where each download is, whether it finished, and
its queue and limits. Imported here or on another computer, a finished download whose file is there
comes back as finished; the others come back paused, and start again from the beginning. Neither file
holds cookies or passwords: one that is part of an address (`ftp://me:password@…`) is left out, and the
window says of how many. `reidm export --with-passwords` keeps them, for a copy of your own.

**Tasks › Back up…** puts the list, the options, queues, categories, rules and feeds into one ZIP file, and, if you tick
it, what unfinished downloads have so far. **Tasks › Restore a backup…** brings it back, here or on another
computer: its downloads are added to the list, those that aren't finished paused, and carry on where they
were if their data is in the file (videos and torrents start again). Nothing in the list is replaced. Its
options replace yours unless you untick that; queues, categories, rules and feeds are added to those there are, and a
folder this computer doesn't have becomes one of that name in the download folder.

Left out are passwords, tokens and cookies, and what belongs to one computer: the proxy, remote control, aria2
RPC, the temporary and the watched folder. Finished files aren't in it either. The addresses are, and some hold a
key to what they lead to, a private feed's for example: keep the file to yourself.

## Options

Options has five tabs, each option with a line under it saying what it does. Save sends only what
you changed; Cancel puts everything back. Some options appear only with a service of version 0.8
or later.

| Option | |
|---|---|
| **General** tab: | |
| Start reIDM when you sign in | starts the service in the background at sign-in, so browser downloads are caught before you open the window (the Windows installer turns it on) |
| Keep the computer awake while downloading | on by default; sleep waits until downloads finish |
| Show reIDM's icon in the notification area; Closing the window keeps reIDM in the notification area | on, where the desktop shows such icons |
| Theme | *Like the system* (the default), *Light* or *Dark*; also in the View menu |
| Size of everything in the window | 70 to 200 %; also Ctrl and `+`, `-` or `0`. Kept, as are the window's size and place and the columns' widths |
| Draw the window with (Windows, macOS; Advanced) | OpenGL, or Direct3D (on a Mac Metal), or on Windows the processor alone, from the next start. For a graphics driver that draws reIDM wrong, freezes it or ends it. When the window can't be drawn, or ended within ten seconds of opening, reIDM takes the next of these by itself at that or the next start, says so, and keeps to it. `reidm-gui --renderer direct3d` (`opengl`, `metal`, `software`) does it once |
| Draw the window without the graphics card (Linux) | for a graphics driver that draws reIDM wrong or not at all: Mesa's software renderer, from the next start. `reidm-gui --software` does it once |
| Show speeds in bits per second | off: speeds in MB/s. On: in Mbit/s, as internet plans are sold (8 bits a byte). Speed limits are still set in KB/s |
| Open magnet links, .torrent files and reidm:// links with reIDM | off by default; see [Adding downloads](#adding-downloads) |
| When a download finishes | a notification, the *Download complete* window, or nothing |
| Open these types of file by themselves | empty by default; for example `pdf, epub, mp3`. Never programs or scripts |
| Fill Add URL with links from the clipboard | |
| Watch the clipboard for download links | off by default; see [Adding downloads](#adding-downloads) |
| Browser | whether the extension is connected, and *Set up…* |
| A download in the browser starts reIDM again after I quit it | on. Off: once quit, reIDM stays closed until you open it, and downloads stay with the browser |
| Updates | *Check now*, and *Look for a new version when reIDM opens* (on). Off, reIDM asks GitHub nothing until you press *Check now* |
| Language | the system's, or one of the [fourteen](#languages) |
| **Folders** tab: | |
| Download folder | where new downloads go unless Add URL says otherwise |
| Save each download in the folder for its type | on by default: videos in `Video`, archives in `Compressed`, installers in `Programs`, and `Documents`, `Images`, `Music`; anything else in the download folder itself |
| One folder per type | each defaults to the folder of that name under the download folder (shown greyed), and follows it if the download folder moves; *Browse…* puts it anywhere, *Default* puts it back |
| Further types | a type listed beside one of these folders is filed there too: `braw` with the videos |
| Your own categories | none. Each has a name, the types of files in it (`step, iges, stl`) and a folder, the one of its name under the download folder unless you choose another. They stand in the sidebar with the others and in the dialog the browser's extension asks with. A type you give to one is taken from the category that had it; a type can be in one of yours only. What is downloaded already stays where it is, and shows under its new category |
| Rules by site and name | none. Each has a site (its subdomains count; where the file is, or the page it came from), a name (`*S??E??*`, or a word in it) or both, and a folder (or a category's name, whose folder it then is), a queue to wait in, or both. The first that fits a new download decides, before sorting by type; one with neither folder nor queue is an exception to those below it. A folder or queue you choose yourself wins. A name the server only tells once the download runs still decides the folder, but no longer the queue; for a video found by its page, only the site counts |
| **Downloads** tab: | |
| Performance | **Light** (4 connections per download, 2 downloads at once), **Balanced** (8 and 4, the default) or **Maximum** (16 and 8). *Custom* shows when Advanced settings were changed by hand |
| Downloads at the same time | 1–64; the rest wait their turn |
| Videos | the quality, codec and container of a video nobody chose them for: a link you paste, the browser's popup and right-click menu, feeds. *Plays anywhere* is 1080p, H.264, MP4. *Put the title and chapters into videos and music, and the cover into music* is on by default and needs ffmpeg |
| Limit the total download speed | the [speed limiter](#the-speed-limiter), here as one switch and a rate |
| Debrid accounts… | file hosts' links through [your own account](#debrid-accounts) |
| Queues and schedules… | opens the [queues and their schedules](#queues-of-your-own) |
| Asking before each download | a reminder: this is set in the browser extension's options |
| **Network** tab: | |
| Proxy | *Use the computer's proxy settings* (the default), *No proxy*, or *Use this proxy*: HTTP, HTTPS or SOCKS5, address and port, a user name and password if it asks for them, the servers to reach directly (`*.lan`, `10.0.0.0/8`, one per line), and under *Only for* the only sites to use it for, if not for all: the rest then goes directly. The password is kept by the service and never shown again; leave the field empty to keep it |
| Site logins | a user name and password for each site that asks for them (HTTP Basic, as a NAS does) or FTP server. The site is its scheme, name and port, `https://nas.example.com`, and the password goes to that very site only: not where it sends a download on, and never over `http://` when it was given for `https://`. Never shown again. A sign-in page on a web site is something else: start such downloads in the browser |
| **Torrents** tab: | |
| When a torrent is complete, Upload limit, Folder for torrents, Watched folder, Files to leave out, Extra trackers | see [Torrents](#torrents) |

**Advanced settings** (bottom left; reIDM remembers the choice) adds a sixth tab, a grid of
everything else, each with its unit and a **Default** button. Hover over a name for what it does.
Those marked *requires restart* apply the next time reIDM starts. Among them, *Take downloads
from other managers' extensions* (on by default) lets Prism's, Mister Download Manager's and
Awesome Downloader's browser extensions hand their downloads to reIDM where those apps aren't
installed; see [Browser integration](BROWSER_INTEGRATION.md#other-download-managers-extensions).

| Advanced | Default | |
|---|---|---|
| Connections per download | 8 | 1–32; part of the performance preset |
| Memory per connection before writing to disk | 256 KiB | 64–4096; part of the preset |
| Retries per connection without progress | 5 | 0 means for ever |
| First wait between retries | 3 s | doubles each time, up to a minute |
| Retry a connection that sends nothing for | 60 s | |
| Give up on a server that doesn't answer after | 30 s | |
| Pause downloads when the disk has less free than | 200 MiB | the download waits, and resumes by itself when there is room |
| When a file of that name is there already | number the new one | or ask, or replace the old one: see [below](#a-file-of-that-name-is-there-already) |
| Take finished downloads off the list after | 0 (never) | days since they finished. Only the entries go, not the files; torrents still sharing and downloads that failed stay. An address added again afterwards is downloaded again |
| Carry on with downloads when reIDM starts | on | what was running or waiting when it stopped; see [After a restart](#while-a-download-runs) |
| Try downloads that failed again later | on | when the cause may pass; see [Retrying](#while-a-download-runs) |
| Keep download statistics | on | off: none is kept, what there was is deleted, and the data quota counts from when reIDM started |
| Give files the server's date | off | a finished file is dated when the server last changed it, not when it was downloaded; in a folder sorted by date it may then not be on top. Videos too, where the site gives a date. Properties shows the *Server's date* either way |
| Mark downloads as from the internet | on | as the browser would (Windows' Mark of the Web, macOS's quarantine): the system warns before running a downloaded program, and Office opens documents in Protected View. Applies to files, videos and torrents |
| Keep the computer awake while sharing too | off | |
| Stop sharing a torrent after · Stop sharing a torrent nobody took from for | 0 · 0 | hours · minutes; see [Torrents](#torrents) |
| Torrent listening port | 6881 | where peers connect to you; 0 picks any free port |
| Use the DHT to find peers | on | needed for most magnet links |
| Take downloads from other managers' extensions | on | see above |
| Remote control from the local network · Remote control's port | off · 61080 | see [Remote control from a phone](#remote-control-from-a-phone) |
| Wait while the connection is metered | off | see [Statistics, data quota and metered connections](#statistics-data-quota-and-metered-connections), as for the next two rows |
| Data quota · Count the quota per month | 0 (none) · off | in MiB |
| Introduce reIDM to sites as (User-Agent) | as your browser | for links that don't come from the browser, since many sites refuse a program they don't know. *As your browser* once reIDM's extension has been in touch; before that, by its own name. Videos: yt-dlp's own, unless you set one |
| Use the browser's sign-in cookies only for · … for every site except those instead | every site · off | |
| Extract archives when they finish · … and move them to the Trash afterwards | off · off | see [Archives](#archives), as for the next row |
| … and save this password for archives · … and forget the archive passwords saved so far | none | |
| Save videos' subtitles in these languages · … and automatic subtitles where there are none · … inside the video, not beside it | none · off · off | see [Adding downloads](#adding-downloads), as for the next two rows |
| Cookies file for video sites | none | |
| Use yt-dlp's nightly builds | off | newer than its releases, and tested less; for when a site's videos stopped working |
| Names of videos | title, id and quality | below the list, with an example; see [Adding downloads](#adding-downloads) |
| Cut sponsor segments out of YouTube videos | off | needs ffmpeg |
| Answer aria2 RPC calls · aria2 RPC port · Let web pages use aria2 RPC | off · 6800 · off | see [aria2 RPC and Click'n'Load](#aria2-rpc-and-clicknload), as for the next row |
| Answer Click'n'Load (port 9666) | off | |
| Look up names through the SOCKS5 proxy · Torrents use the proxy · Videos use the proxy | on · off · on | with a manual proxy; torrents can only use a SOCKS5 one |
| Minimising the window hides it in the notification area too | off | |
| Icon in the notification area | in colour | or a plain arrow, white for a dark bar and black for a light one (on macOS in the menu bar's own colour) |
| Say so when a download fails, as when one finishes | on | |
| Temporary folder | none | where unfinished downloads wait; each moves to its folder when complete, so the download folder only ever holds finished files. With none chosen that is `parts` in the [data folder](#where-reidm-keeps-things), and for downloads to another drive a hidden folder `.reidm-parts` there, so that they don't fill the system's drive and aren't copied at the end. From a folder chosen here to another drive, the move is a copy |

## Keyboard shortcuts

| Keys | |
|---|---|
| Ctrl+N or Insert | Add URL |
| Ctrl+V | Add URL with the links on the clipboard |
| ↑ / ↓, Page Up / Page Down, Home / End | move through the list; with Shift, select as you go |
| Space | add the download under the cursor to the selection, or take it out |
| Enter | open the selected download if it's finished, otherwise its properties |
| F2 or Alt+Enter | properties |
| Ctrl+↑ / Ctrl+↓ | move the selected downloads up or down the queue |
| Delete | delete the selected downloads (asks first) |
| Ctrl+A | select everything shown |
| Ctrl+C | copy the selected finished files, or the addresses of unfinished ones |
| Ctrl+F | go to the search box |
| Shift+F10, or the Menu key | the selected download's right-click menu; the arrows walk it, Enter takes an entry, Esc closes it |
| Esc | close the dialog on top |
| ⌘W (macOS) | close the dialog on top; with none open, the window — into the menu bar when reIDM's icon is there |
| Tab / Shift+Tab | move between buttons and fields; the one with the keyboard has a blue outline |
| Ctrl+Plus / Ctrl+Minus | make everything bigger or smaller |
| Alt+click (in the browser) | let the browser download a link instead of reIDM |

On macOS, Ctrl is ⌘.

**Screen readers.** The window describes itself to screen readers (Narrator, VoiceOver, Orca):
every button, the category tree, the column headers and each download (name, state and
progress) have names.

## Where reIDM keeps things

| | Windows | macOS | Linux |
|---|---|---|---|
| Data folder | `%APPDATA%\Zektopic\reIDM\data` | `~/Library/Application Support/com.Zektopic.reIDM` | `~/.local/share/reidm` |
| Downloads | your Downloads folder, unless changed in Options |||

In the data folder:

| File | |
|---|---|
| `downloads.json` | the download list, with each part's progress and the cookies downloads need: don't share it |
| `settings.json` | the service's options, and the passwords and tokens you gave it: don't share it either |
| `downloads.json.bak`, `settings.json.bak` | the previous copy of each, used when the file is damaged |
| `gui.json`, `window.ron` | the window's own preferences; its size, place and columns |
| `reidm.log`, `reidm.log.1` | the service's log, at most about 10 MB |
| `stats.json`, `feeds.json`, `hosts.json` | the statistics; what each RSS feed has seen; how many connections each server allows |
| `starts` | there for the first minutes of each start, to notice when reIDM keeps crashing |
| `other-extensions.json` | choices made in other managers' extensions |
| `get/` | what `reidm get` needs to carry on where it stopped |
| `api-token` | the key the window uses to talk to the service (readable only by you) |
| `browser-extension/` | the extension folder your browser loads |
| `torrents/` | the torrent engine's records: what each torrent has, so a restart doesn't check every piece again, the peers it knows (`dht.json`), and the `.torrent` files added from disk (`files/`) |
| `tools/` | yt-dlp, gallery-dl and, where needed, Deno and ffmpeg, fetched for videos and galleries; safe to delete — they are fetched again when needed |
| `parts/` | unfinished downloads (below) |
| `update/` | a new version's installer, from *Download* in the bar at the top until it is installed |

An unfinished download is written to the temporary folder set in Options › Advanced, as
`<id>-<name>.reidm`, and moved to its folder when it completes; a video's pieces wait in
`video-<id>/` there. With no folder set, that is `parts/` in the data folder, or, for a download to
another drive, a hidden folder `.reidm-parts` in the download folder on that drive, which goes when
it is empty. (USB sticks and memory cards formatted as FAT or exFAT can't take a file in parts: for
them it is `parts/`, and the finished file is copied.) A download begun stays where it is when you
change this. Removing an unfinished download deletes its data. A download
begun before reIDM 0.6 carries on beside its file, where it started.

**The web view.** `reidm ui` opens the same list in a web browser at `http://127.0.0.1:61002/` —
handy on a machine without a desktop, where you open the address it prints ([over
SSH](CLI.md#ui), forward the port first). That address lets one browser tab in; for another one, run
`reidm ui` again.
