# Browser integration

reIDM's browser extension makes reIDM — not the browser — download the files you click. This
page covers installing it, exactly what it does with a download, every capture setting, media
and the resource grabber, and what to check when it doesn't connect.

It works in Chromium-based browsers — **Google Chrome, Microsoft Edge, Brave, Vivaldi, Opera and
Chromium** (109 and later) — and from extension 1.8 in **Firefox** (115 and later from 1.10), on Windows, macOS and Linux
alike.

## Install

reIDM ships the extension with every installer and keeps a copy of it in a stable folder in your
profile, which is the folder to load:

| System | Folder |
|---|---|
| Windows | `%APPDATA%\Zektopic\reIDM\data\browser-extension` |
| macOS | `~/Library/Application Support/com.Zektopic.reIDM/browser-extension` |
| Linux | `~/.local/share/reidm/browser-extension` |

You don't have to remember it: **Help › Browser integration** in the reIDM window shows it with
*Open the folder* and *Copy the path* buttons, and `reidm extension` prints it.

Then, once per browser:

1. Open the extensions page — `chrome://extensions`, `edge://extensions`, `brave://extensions`,
   `vivaldi://extensions` or `opera://extensions`.
2. Turn on **Developer mode** (top right; bottom left in Edge).
3. Choose **Load unpacked** and select the folder.

The extension's ID is always `pgeonmdaagbiccimgojpafdjcipcfnlc`. Within a minute reIDM's status
bar changes from *Browser: extension not connected* to *Browser: Chrome 1xx* (or Edge, Brave…).

**Updates are automatic.** reIDM refreshes that folder whenever it starts, so after you update reIDM
the browser picks up the new extension the next time it starts — no reloading by hand.

**Without the installer** (a source build, or just the zip from the Releases page): unzip
`reidm-extension-<version>.zip` anywhere and load that folder instead; or load `extension/` from a
checkout of this repository. reIDM doesn't update a copy loaded from elsewhere.

**Firefox 115 and later** uses a Firefox build of the same extension:
`reidm-extension-firefox-<version>.zip` from the Releases page, or build it from a checkout with
`node tools/build-firefox-extension.mjs`. Then open `about:debugging#/runtime/this-firefox`,
choose **Load Temporary Add-on**, and pick the zip (or its `manifest.json`). Firefox removes a
temporary add-on when it closes. To keep it, sign the build for addons.mozilla.org (`npx web-ext
sign --source-dir dist/firefox-extension`, with AMO credentials) and install the signed file, or
use Firefox Developer Edition or Nightly, where `xpinstall.signatures.required` can be turned off.
The extension's Firefox ID is `reidm@zektopic.in`; reIDM's native host admits that ID, so the
extension can start the service just as it does in Chromium.

## What happens when you download

There are two ways a download reaches reIDM, and they are layered so that nothing slips through.

### 1. File links are taken on click

When you click a link whose address ends in a file type on the capture list (`.zip`, `.iso`,
`.mp4`, `.exe` … — see [Capture rules](#capture-rules)), the extension stops the click and hands
the address to reIDM. **The browser never requests the file.** reIDM first fetches a single byte
to make sure it can download it with your cookies:

- If it can, the download starts in reIDM.
- If the address turns out to be a web page — a login wall, a "your download will start shortly"
  page — or reIDM can't reach it, the click is handed back and the browser does exactly what it
  would have done.

reIDM tells the file's server where the link was as a browser would: the page's address for a file
on the same site, only the page's site for any other, never what follows `#`, and nothing when the
link says `rel="noreferrer"`.

Only plain left clicks are taken. Ctrl/Shift/Cmd-clicks (new tab or window), clicks the page
handles itself (single-page apps, script-built links), and **Alt+click** go to the browser. An
Alt+click on a file's link does there what a plain click would, in Firefox too, and a file that the page it
leads to starts within a quarter of a minute is the browser's as well.

**The other way round:** with the extension's Options › *Which ones* › *Only what I Alt+click*, reIDM leaves
the browser's downloads alone, and Alt+click gives it any link, whatever its type, or what a button starts.

### 2. Every other download is taken before the browser saves it

Plenty of downloads can't be recognised from the link: `/download?id=123`, a button that runs a
script, a redirect to a CDN. Those reach the browser's own downloader, and the extension takes
them from there — before anything is saved:

1. Chrome decides a download's file name before it shows the download, opens a *Save as* dialog,
   or writes the file. The extension holds that decision.
2. It pauses the transfer and shows reIDM's **Download file info** dialog: the
   address, the file name (yours if you change it, else the one the server gives the file), the folder
   it will be saved in and its size. *Folder* offers the ones used lately and each type's, for this
   download only. **Start download** carries on; **Download later** puts it in reIDM's scheduled queue,
   or in one of [your own queues](USER_GUIDE.md#queues-of-your-own) if you have any;
   **Cancel** (or Escape, or closing the dialog) means nobody downloads it — neither reIDM nor
   the browser. Enter starts the download from the name field; on a focused button it does what
   that button says. (*Don't ask again*, or Options › *Ask before each download*, turns the
   dialog off; programs a page starts — `.exe`, `.msi`, `.dmg`, `.apk`, scripts — always ask,
   with a warning, because reIDM saves them without the browser's download protection.)

   Several downloads at once share **one** dialog window, which says how many more are waiting
   and offers **Start all**. If nobody answers for 10 minutes, or the window closes before it
   could show anything, the browser gets the download, as if reIDM weren't there.
3. It asks reIDM to take the download, sending the final address, the referring page, your
   cookies for that site, and the browser's user agent. When a page of another site led to the
   file, the cookies its site marked `SameSite=Strict` stay behind, as they do in the browser.
   Cookies the browser keeps apart per site (Cloudflare's check, embedded players') go along for the
   page you are on, from Chrome 119; never those the same host has under other sites.
4. reIDM fetches the first byte to prove it can download it. A web page, when the browser was
   getting a file, is refused: a link that works only once, or a site that wants you to sign in,
   answers the second request with one.
5. **Only then** is the browser's copy cancelled and removed from its download list. You see no
   download bubble, no *Save as* dialog, and no partial file.
6. If reIDM can't take it — it isn't running and can't be started, the site refuses it, it's a
   one-time link the browser has already used — the download is resumed and released exactly as
   it was, and the dialog says so. **The worst case is "the browser downloads it", never "nobody
   does".** That includes the extension itself stopping half-way (an update, a crash): every
   download it holds is written down, and the next start of the extension hands each one back
   to the browser.

This holds for files of any size — even a few kilobytes — and with Chrome's *Ask where to save
each file* turned on.

A hand-off that reIDM is slow to answer (a slow server, checked within 12 s) is asked again once
with the same request id, so reIDM answers with what it made of the first instead of adding the
file twice — and the browser is never left downloading a file reIDM took as well.

### Refreshing an expired address

When a download's address has expired, use **Refresh download address…** in reIDM and choose to
click the link again in the browser. For the next three minutes, a link the extension hands over
first asks **Use this link to refresh *name*?** — even with the dialog off, because you just asked
for it:

- **Refresh** — reIDM checks that the link serves the same file (the same size, and byte ranges
  if part of it is already downloaded), then the waiting download carries on from it. A
  notification says *Address refreshed*. If it is another file, reIDM refuses, and a download the
  browser started stays with the browser.
- **New download** — the link is downloaded as a download of its own (through the usual dialog,
  if it is on); the waiting download keeps waiting.
- **Cancel** — nothing is downloaded.

With a reIDM older than 0.8, which doesn't tell the extension it is waiting, there is no
question: reIDM tries every link against the waiting download itself.

### When reIDM isn't running

The extension starts it. reIDM registers a small helper with your browsers
(`com.zektopic.reidm`, the native-messaging host) that the extension uses to launch the reIDM
service and wait for it. The installers register it; reIDM also re-registers it every time it
starts, for every Chromium-based browser it finds and for Firefox when it is installed, which
keeps it right after reIDM is moved or updated. If the helper is missing, downloads simply stay
with the browser until you open reIDM — the popup's **Start reIDM** button tries the helper too.

### In Firefox

Firefox has no `onDeterminingFilename`, the Chromium API that lets the extension decide a
download's name before it starts, and a pause there usually ends the download. Firefox downloads are
therefore looked at first: while Firefox downloads the file, reIDM asks the server whether it can have it
too (`/ext/look`). If not — a link that works only once, a server that allows one connection — Firefox's
download goes on untouched. Only then is it paused, the dialog asks as usual, and reIDM cancels the browser's
copy when it takes the file; should it fail after all, Firefox goes on with it, from where it was or from the
start. A file that has arrived by then, in a second or so, is the browser's. (With a reIDM before 0.34
the download is paused at once, and a link that works only once is lost.) Links you click, the right-click menu,
the video picker, playlists and the resource grabber work exactly as in Chromium, and the page
hook needs Firefox 128 or later (older versions fall back to the manifests `webRequest` sees).

### Files that only the browser gets

Some servers give a file to the browser and refuse it to anything else (403). For a download the browser started,
that changes nothing: it goes on there. A link that you give reIDM by hand, from the right-click menu, the popup or a
file in a video's list, is looked at first, and when reIDM is refused, the browser downloads it itself, with its
own sign-in: a notification says so, and so does *Just now* in the popup. If the browser is refused too, the link is in
reIDM's list with the reason. Links for later, several at once, and in Chromium those of incognito windows go straight to
reIDM. A stream in pieces can't be left to the browser: put together by the extension, all of it would have to fit in
the computer's memory.

### What always stays with the browser

| | Why |
|---|---|
| Form submissions (`POST`) that return a file | reIDM would have to repeat the form, which the server would answer differently or not at all |
| Files a page builds itself (`blob:`, `data:`) | they exist only inside the page |
| Files the page's own service worker gives out (Telegram Web, some of WeTransfer's) | the server knows nothing of their addresses |
| Downloads started by other extensions | they asked for the browser's downloader specifically |
| Downloads the browser flags as dangerous | the browser's own warning applies |
| Alt+click | "let the browser have this one" (with *Only what I Alt+click*: everything else) |
| Sites on your never-capture list | your choice |
| Sites paused from the popup, until the browser closes | your choice, for a while |
| Incognito windows, unless enabled | reIDM keeps a history of what it downloaded |
| Magnet links and `.torrent` files, while torrents are switched off in reIDM (Options › Torrents) | reIDM would refuse them |
| Anything smaller than the minimum size, if you set one | your choice |

## The toolbar popup

Click the reIDM icon in the toolbar to see:

- whether reIDM is running (with **Start reIDM** if it isn't), and, when the extension and reIDM are of
  different versions, which of the two is older, with a button that loads or gets the newer;
- **Take over browser downloads** — the master switch — **Never on *this site***, and **Pause here
  until the browser closes** (the site is taken over again the next time the browser starts);
- **Just now** — the last downloads: *in reIDM*, *cancelled*, *browser kept it* (with the rule that
  decided it, and a link to its setting), or *not downloaded*;
- **Media on this page** — video and audio the extension has seen, with type and size.
  **Download selected** hands over what you tick, each through the *Download file info* dialog;
  it carries on after the popup closes. A stream arrives as a video, named after the page. *This page's video* is the page's address for yt-dlp to look at: ticked on the sites reIDM
  knows, there to try on any other page with media. A player of such a site framed by another page,
  such as an embedded YouTube video, has a row of its own;
- **Grab resources…** — the resource grabber for the current page;
- a box to paste any link. A [video's page or a stream](USER_GUIDE.md#adding-downloads) gives the video.

The badge counts the media found on the tab you are looking at — each tab its own. It briefly
shows ✓ when a download was handed over, = when reIDM already had the file, and ! when the browser
kept one.

## Right-click menu

| On | Entry |
|---|---|
| a link | **Download with reIDM** — a link to a video's page (YouTube, Vimeo, TikTok, X, …) gives the video |
| an image, video or audio | **Download this media with reIDM** |
| selected text | **Download the selected links with reIDM** — the links in it, and addresses written as text. One goes to reIDM at once; several open in the grabber, ticked, to look over first |
| the page, a frame or a video | **Download this page's video with reIDM** — through yt-dlp, in the quality set in reIDM's Options |
| the page | **Download all links on this page with reIDM…** — opens the grabber with the links to files (video, audio, documents, archives, programs) ticked; press *Download* to hand them over |
| the page or a frame | **Grab resources from this page with reIDM…** |

## Video and audio

The extension watches what the page loads — by address (`.m3u8`, `.mpd`, `.mp4`, `.webm`, …) and
by the type the server reports (`video/*`, `audio/*`, HLS and DASH manifests) — and ignores the
small pieces a stream is made of. Once a page has loaded a manifest, the extension fetches it too
and parses it, so that each **quality** is listed separately; your cookies go with that only when
the manifest is on the page's own site.

When a video plays, a **Download with reIDM** button appears over it. It opens a list of what the
player actually offers — resolution, codec, frame rate, bitrate and size, best first, audio-only
tracks last. It understands YouTube's player data, HLS master playlists and DASH manifests. A
player inside a web component is found too when its shadow root is open; a closed one is invisible
to every extension.

**The button in the way?** Its cross hides it on that video, and offers *Not on this site* for a moment
after; the popup brings it back. It is only an icon on a small video, and never there in full screen. The
extension's Options › *The button over a video* make it always an icon, or turn it off; the popup and the
right-click menu still offer what was found.

**Best** and **MP3** in that list are the video of the page itself, and its sound alone, whether or not
the player gave anything away: reIDM hands the page's address to yt-dlp, which knows
[many sites](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md). They come first on
Vimeo, TikTok, Instagram, Facebook, X, Reddit, Twitch, SoundCloud and a few more, whose players often load
picture and sound apart, and last anywhere else, where they are worth a try. In a feed the video is the
one in the post, as long as the post links to its own page. If yt-dlp finds nothing, the download says so;
pick one of the streams listed instead. Your cookies for the site go with it, so yt-dlp sees what you see
when signed in, and the site may count it as you. Not every site is known: Threads, for one, isn't.

### YouTube

On YouTube every quality in the list can be clicked. YouTube doesn't give the browser plain
addresses for its videos — they are scrambled, or missing — so reIDM hands the page and your
choice to [yt-dlp](https://github.com/yt-dlp/yt-dlp), which keeps up with YouTube's changes:

- **The quality you click is the one you get** when yt-dlp's list has it; otherwise the best at
  that height, H.264 with AAC first (it plays anywhere). A picture-only quality gets sound in its
  own container (WebM with Opus, MP4 with AAC), so a WebM stays a WebM; a *stable volume* audio
  track is fetched as that track.
- **Several connections at once,** as many as *Connections per download* in reIDM's Options:
  yt-dlp fetches the video in pieces, in parallel. One connection is throttled by YouTube, and a
  long one is often cut off.
- **The list says what it's doing** before the bytes start: *Getting yt-dlp (first time only)*,
  *Looking up the video*, and at the end *Joining video and audio*. The size shown is the whole
  file's, video and audio together, from the start.
- **Picture and sound arrive as one file.** Qualities above 360p come from YouTube as separate
  video and audio; reIDM has ffmpeg join them.
- The file is named after the video and the quality, e.g. *Me at the zoo 240p.mp4*.
- The download sits in reIDM's list like any other: progress, stop, resume (yt-dlp carries on
  where it stopped), *Downloads at the same time*, the speed limit.
- Your YouTube cookies go with it, so what you can watch signed in (age-checked videos, members'
  videos) you can download. They are written to a file only yt-dlp reads, and deleted when it
  finishes.
- The list starts with **Best**: yt-dlp's own choice of the best picture and sound, which works
  even before the page has shown its list for that video. After moving to another video, the list
  is always that video's, never the previous one's.
- A video dubbed in several languages has a **Sound** list on top: the language picked there goes with whichever row
  you take (reIDM 0.32 or later; an earlier one takes the original).
- The toolbar popup offers the video on a YouTube page as one row, in the quality set in reIDM's Options ›
  Downloads › *Videos*: the best there is, unless you changed it. Pasted links and the right-click menu
  follow it too.

**The first YouTube download takes a minute longer:** reIDM fetches what it needs, once, into
the `tools` folder of its data folder, from each project's GitHub releases, and checks each file
against the SHA-256 the release publishes:

| | Size | When |
|---|---|---|
| yt-dlp | about 20–40 MB | the first time; checked for a newer release once a day |
| Deno, the JavaScript runtime yt-dlp needs to read YouTube's player | about 40 MB download | only if no Deno, Node or Bun is installed; checked for a newer release once a month |
| ffmpeg (Windows only) | about 90 MB download | the first time a quality above 360p is chosen. On macOS and Linux, install it yourself: `brew install ffmpeg`, `sudo apt install ffmpeg` (the `.deb` recommends it) |

`reidm add --video URL` does the same from a terminal, for YouTube and the
[many other sites yt-dlp supports](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md).

### Torrents

A click on a **magnet link** goes to reIDM as a torrent — through the *Download file info* dialog,
named after the link — and starts reIDM if it isn't running; **Alt+click** leaves it to whatever
other program your system opens magnet links with, and the extension's Options › *Take magnet
links* (on by default) leaves them all to it. A **`.torrent` file** the browser downloads is
taken like any download, and reIDM adds the torrent in it rather than saving the file. See
[Torrents](USER_GUIDE.md#torrents).

### Limits

- A quality of an HLS or DASH stream is downloaded through reIDM's yt-dlp, which fetches the pieces and
  joins picture and sound into one video. On macOS and Linux that needs ffmpeg installed.
- DRM-protected streams (Widevine, PlayReady, FairPlay) can't be captured by any tool.

## The resource grabber

**Grab resources…** (popup or right-click) opens a page listing everything the current page
offers, from every frame:

- links, with their text;
- images — the largest `srcset` candidate, lazy-loading attributes (`data-src` and friends), CSS
  background images, and social-card images;
- video and audio sources, posters and subtitle tracks;
- embedded objects and frames;
- **everything the page actually loaded** — which is how addresses built by scripts show up;
- what the extension saw on the network, with types and sizes from the response headers.

Filter by type (Video, Audio, Images, Documents, Archives, Programs, Streams, Subtitles), by text
or `/regular expression/`, by site, and by minimum image size (icons and spacers are hidden by
default; so are links to other web pages). **Get sizes** asks each server for its file size —
only for addresses that name a file, never for plain page links.
Then **Download with reIDM** sends the selection in one batch, with the page as the referrer and
your cookies for each site — or **Download later** to put it in the scheduled queue or one of yours, **Copy
addresses**, or **Export** as a URL list.

## Capture rules

Open the extension's **Options** (popup › Options, or right-click the toolbar icon). The settings
most people need are at the top; the rest are under **Advanced**.

| Setting | Default | |
|---|---|---|
| Take over browser downloads | on | The master switch. |
| Which ones | all of them, unless I Alt+click | Or *Only what I Alt+click*. |
| Take file links before the browser opens them | on | Click interception, for links whose address names a type on the list. |
| Every download, whatever its type | on | Off: only downloads whose name has one of the listed types. |
| File types | The built-in list | Space-separated extensions; `R0*` style wildcards work. |
| Leave downloads smaller than (KB) | 0 | 0 takes everything. Where the browser doesn't know a size yet, the extension waits up to three seconds for it. |
| Never take downloads from these sites | — | One host per line; subdomains are included. It counts both where a file is and the page it was started from, also for a link that tells its site nothing of that page. |
| Also in incognito windows | off | Also needs *Allow in incognito* on the extension's details page. While off, reIDM does nothing in incognito windows — the right-click menu, the popup and the grabber included. When on, the incognito window's own cookies are used, never the normal profile's: a stream's qualities are not looked up there, and the grabber shows no thumbnails and asks for sizes without cookies. |
| Ask before each download | on | The *Download file info* dialog — name, folder, size; Start download, Download later, Cancel — for downloads the extension takes, clicked file links, the right-click menu, the popup and a video's qualities. While you are writing something in the page, it comes up without taking the keyboard. Off: they start at once, except programs a page starts by itself, and links offered to [refresh a waiting download](#refreshing-an-expired-address). |
| Take magnet links | on | A click on a magnet link becomes a torrent in reIDM. Off: it opens in whatever program your system has for them. |
| Show a notification when reIDM takes a download | on | A desktop notification, *Downloading in reIDM*, with the file's name — the browser's own download bubble doesn't appear for what reIDM takes. Also when reIDM can't take one, and why. |
| Start reIDM when it is not running | on | Uses the `com.zektopic.reidm` helper. Not after you quit reIDM with *Not until I open it*. |
| reIDM port | 61002 | Only change it if you run reIDM on another port. |
| The button over a video | *Download with reIDM* | Or *Only a small icon*, whose words come under the pointer, or *No button*. |
| No button on these sites | — | One host per line; subdomains are included. The button's *Not on this site* adds to it. |
| Look for video and audio | on | Media detection, the popup's list and the quality picker. Off: no page is watched — the extension's page hook isn't loaded and the video button doesn't appear. |
| Never capture or list addresses starting with | `blob:`, `data:`, … | Address prefixes the extension ignores entirely. |

## Other download managers' extensions

Already have the browser extension of **Prism**, **Mister Download Manager** or **Awesome
Downloader**? You can keep it. reIDM answers those extensions in place of their apps (from 0.9),
so what they hand over goes to reIDM — there is nothing to install in the browser, and reIDM's
own extension isn't needed alongside.

| Extension | What reIDM takes from it | Differences from its own app |
|---|---|---|
| **Prism** (Chrome Web Store; Firefox) | downloads it takes from the browser; *Download with Prism*; the video button's qualities (listed by reIDM's yt-dlp) and the streams it found on a page; *Download all links / images / videos / selection links* | *Open Prism* opens reIDM. Its FTP downloads, and a form's download, stay with the browser |
| **Mister Download Manager** (Chrome Web Store; Firefox) | downloads it takes from the browser; *Download with …*; the button over a video, with its quality menu (the heights reIDM's yt-dlp finds, and MP3, M4A, Opus, FLAC; from 0.12); the right-click menu's links | The popup's *don't download from this site* and *hide the button here* are kept by reIDM. Its popup's list of downloads stays empty |
| **Awesome Downloader** (store or unpacked) | *Download with Awesome Downloader*; its menu over a video | Its YouTube qualities are downloaded through yt-dlp, by the same format numbers. An HLS stream whose sound is a separate playlist is refused with an explanation. Ordinary downloads stay with the browser, as that extension intends |

**How.** Each of these extensions talks to its app through a native-messaging host of the app's
own name: `dev.prism.host`, `com.misterdownloadmanager.host`, `com.awesome.downloader`. At every
start, reIDM registers its helper (`reidm-host`) under those names, for each browser it knows —
**only where that app isn't installed**:

- a registration of the app's own that works (its program exists), for you or for every user, is
  left alone — the app keeps its extension;
- a registration naming a program that is gone (the app was uninstalled) is replaced, and the
  old file kept beside it as `<name>.json.before-reidm`;
- Awesome Downloader's unpacked extension has no fixed ID, so reIDM finds it in the browsers'
  profiles — reading only their list of installed extensions — and admits exactly the IDs that
  are that extension.

The helper then checks who is calling (the browser says which extension) and translates its
messages into the same requests reIDM's own extension makes, with the same checks: a download
taken from the browser is tried with your cookies first, and if reIDM can't take it — within the
few seconds that extension waits — the browser keeps it.

**Links from the browser.** *Download all links* and the like start nothing. The links wait in
reIDM's **Links from the browser** window — files ticked, pages and pictures to tick by hand —
until you choose *Download*, *Download later* or *Dismiss*. Their cookies stay in the service and
never reach the window; a list nobody looked at is dropped after an hour.

**Turning it off.** Options › Advanced › *Take downloads from other managers' extensions*. reIDM
then removes its registrations of those names at once (never another app's).

**A browser reIDM doesn't know** — a profile of its own, a portable browser:
`reidm install-host --dir <that profile's NativeMessagingHosts folder>`.

Only one program can answer a host name, so with both reIDM and, say, Prism installed, Prism's
extension goes to Prism. reIDM's own extension is the one to use with reIDM: it holds downloads
before the browser saves them, asks with its *Download file info* dialog, and has the resource
grabber.

## Add-ons made for aria2, and Click'n'Load

Browser add-ons that send downloads to **aria2** (and AriaNg in a tab) work with reIDM once
*Answer aria2 RPC calls* is on: give them reIDM's address and secret. Link sites' **Click'n'Load**
buttons work once *Answer Click'n'Load* is on; their links wait in *Links from the browser*. Both
are off by default; see [aria2 RPC and Click'n'Load](USER_GUIDE.md#aria2-rpc-and-clicknload).

## Privacy and permissions

The extension talks only to reIDM on your own machine (`127.0.0.1`). It reads cookies **only for
the address being handed over, at the moment it is handed over**, and sends their values — HttpOnly
ones included — only to reIDM, so reIDM can download what you, signed in, can. Nothing is
collected, stored remotely or sent anywhere else. The extension's own files can't be fetched by
web pages, so a site can't tell that it is installed.

| Permission | Used for |
|---|---|
| `downloads` | holding, pausing, cancelling and resuming the browser's downloads |
| `cookies` | the cookies a hand-off needs, for that one address |
| `nativeMessaging` | starting reIDM when it isn't running |
| `webRequest` | noticing media and form submissions (observation only) |
| `contextMenus`, `tabs`, `scripting` | the right-click entries, the grabber, and per-tab media lists |
| `storage`, `alarms` | settings, and a once-a-minute check that reIDM is running |
| `notifications` | *Downloading in reIDM*, and why reIDM couldn't take a download |
| host access to all sites | reading media manifests, the grabber, and click interception; with `cookies`, reading the cookies of the one address being handed over. Taking over the browser's downloads needs no host access itself. |

Why host access isn't optional: without it the extension can read no site's cookies, so every
download that needs you signed in would fail in reIDM and fall back to the browser, and file
links couldn't be taken on click. Asking for access site by site would make the first download
from each site behave differently from the next, and asking for all sites at once is the same
permission with an extra prompt. So the breadth is stated here instead.

## How it is secured

The service only listens on `127.0.0.1`. Its extension endpoints accept requests from browser
extensions and local programs, and refuse web pages: browsers set the `Origin` header themselves,
a page can't fake an extension's origin, and reIDM answers cross-origin preflights only for
extension origins. The control API used by the window needs a per-run token kept in reIDM's data
folder. The native-messaging helper admits only this extension's ID, and — under the other
download managers' host names — only theirs. See
[ARCHITECTURE.md](ARCHITECTURE.md#security-model) for the details and the limits of each.

## When it doesn't connect

See [TROUBLESHOOTING.md](TROUBLESHOOTING.md#browser-integration). The usual causes, quickly:

- **Status bar still says "not connected".** The extension pings reIDM once a minute; give it a
  minute, or open the popup, which checks immediately.
- **Downloads still go to the browser.** Check the popup: is takeover on, and is the site on the
  never-capture list? The popup's *Just now* list says why the browser kept a download.
- **Another extension takes over downloads too.** Two extensions both taking over downloads will
  fight; disable one of them.
