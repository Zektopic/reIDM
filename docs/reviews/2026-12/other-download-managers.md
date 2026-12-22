# Three open-source download managers next to reIDM: Prism, Mister Download Manager, Awesome Downloader

Researched 2026-12-10/11 against reIDM `main` at `0817228` (0.8.0), to decide what to port and
how to make reIDM work with these projects' browser extensions.

## Sources and how far to trust them

| Project | Source read | Licence | Trust |
|---|---|---|---|
| **Prism** | `FortoGraphy/prism-download-manager` at `7caa077` (Prism 1.3.3): `README.md`, `ARCHITECTURE.md`, `docs/guide/*`, `docs/RELEASE_NOTES.md`, `extension/README.md` (its protocol, documented in full), `extension/src/shared/settings.ts`, the crates' layout. Its published `prism-chromium.zip` (extension 1.3.1) was run in Chromium against reIDM; nothing of it was built or installed | MIT | Primary source; the protocol was confirmed in a real browser |
| **Mister Download Manager** (MDM) | `anefzaoui/misterdownloadmanager` at `f02620d` (shallow clone; the full history is ~1.6 GB of site translations): `README.md`, `docs/*.md`, `crates/nmhost/src/main.rs`, `crates/ipc/src/extension.rs`, `crates/ipc/src/capture.rs` (rule names), `extension/background.js` (timeouts, version check). Its unpacked `extension/` was run in Chromium against reIDM | **GPL-3.0** | Primary source; the protocol was read from the host and confirmed in a real browser. **No code was copied** (see *Licences*) |
| **Awesome Downloader** | `Ahmadkhattak1/awesome-downloader` at `7c4fcff` (61 commits): `README.md`, `integration/README.md`, `extension/*.js`, `integration/native-host.cjs`, `core/bridge.mjs`, `desktop/browser-registration.cjs`. Its unpacked `extension/` was run in Chromium against reIDM | MIT | Primary source; confirmed in a real browser |

Nothing was run on the host from these repositories: no `npm install`, no build, no binary.

## The projects at a glance

| | reIDM 0.8.0 | Prism 1.3.3 | Mister Download Manager 0.6-pre | Awesome Downloader 0.1.x |
|---|---|---|---|---|
| Language, UI | Rust; egui window, HTTP service | Rust engine; React UI in Tauri 2 | Rust; its own immediate-mode UI; also Android | JavaScript; Electron |
| Platforms | Windows, macOS, Linux | Windows, macOS, Linux | Windows (x64/ARM64/x86, Win7 experimental), Linux, macOS (experimental), Android preview | Windows only |
| Architecture | background service owns downloads; window, CLI and extension are clients over a local API | one app; native host relays to the app's local HTTP API (token) | one app; native host relays over `mdm-ipc`; optional remote control and automation API | one Electron app; native host relays to a loopback bridge (token) |
| Size / maturity | ~31 k lines; 255 tests + 109 browser checks | large; Chrome Web Store listing; 4.1 k stars | very large (one UI file is 1.2 MB); 87 languages; 23 k stars | small early preview; 207 stars |
| Telemetry | none | none | crash reports (opt-in relay) | none |

## Features, side by side

✔ has it · ◐ partly · — no

| Feature | reIDM 0.8 | Prism | MDM | Awesome |
|---|---|---|---|---|
| Segmented HTTP, dynamic re-splitting, crash-safe resume | ✔ | ✔ | ✔ | ◐ (parallel ranges) |
| Per-host connection memory | — | ✔ | ✔ | — |
| FTP / FTPS | — | ✔ | ✔ | — |
| Browser capture before the save dialog | ✔ | ✔ | ✔ | — (explicit actions only) |
| Firefox extension | ✔ | ✔ | ✔ (AMO) | ◐ |
| Extension in a store | — (0.24: packages, listing and privacy answers ready; needs the project's accounts) | ✔ Chrome | ✔ Chrome + Firefox | — |
| YouTube and other sites through yt-dlp | ✔ | ✔ | ✔ | ◐ (own SABR client) |
| HLS from any site, joined | ✔ (yt-dlp) | ✔ | ✔ | ✔ (FFmpeg) |
| Subtitles, SponsorBlock, chapters | — | ✔ | ◐ (subtitles) | — |
| Audio-only MP3/M4A/Opus | ✔ | ✔ (+FLAC) | ✔ | ◐ (MP3) |
| Image galleries (gallery-dl) | — (✔ 0.18) | — | ✔ | — |
| Torrents and magnets | ✔ | ✔ | ✔ | — |
| Queues, scheduler, speed limiter, *when done* | ✔ | ✔ | ✔ | ◐ |
| Several named queues, each with a schedule and a speed limit | — (✔ 0.16) | ✔ | ✔ | — |
| Site grabber / link grabber | ✔ | ✔ | ✔ (packages) | — |
| Archive extraction after download | — | — | ✔ (zip; 7z/rar via 7-Zip) | — |
| Clipboard watch, drop target | ✔ | ✔ | ✔ | — |
| Checksums | ✔ | ✔ | ✔ | — |
| Mark of the Web on Windows | ✔ | ✔ | ✔ | — |
| Command line | ✔ | ✔ | ✔ (IDM-style switches too) | — |
| Local JSON API | ✔ | ◐ (host's) | ✔ (automation API) | ◐ (bridge) |
| **MCP server for AI agents** | — | ✔ | ✔ | — |
| **aria2 JSON-RPC server** (AriaNg, aria2 add-ons) | — | — | ✔ | — |
| **Click'n'Load** (JDownloader's port 9666) | — | — | ✔ | — |
| Debrid accounts | — (✔ 0.19) | — | ✔ | — |
| RSS | — (✔ 0.17) | — | ✔ | — |
| Hugging Face models by name | — | ✔ | — | — |
| Remote control from a phone, web view | ◐ (web view) | — | ✔ | — |
| Headless server / Docker | ◐ (service) | — | ✔ | — |
| Interface languages | English (13 from 0.23) | 13 | 87 | English |
| Portable mode | — | ✔ (zip) | ✔ | ✔ |

## The extensions' protocols

Each extension talks to its app over Chrome/Firefox **native messaging** (a program the browser
starts, length-prefixed JSON on stdin/stdout), under a host name of its own. That makes them
replaceable: a program registered under the same name, admitting the same extension IDs, receives
their messages. This is what reIDM 0.9 does.

| | Prism | Mister Download Manager | Awesome Downloader |
|---|---|---|---|
| Host name | `dev.prism.host` | `com.misterdownloadmanager.host` | `com.awesome.downloader` |
| Chromium IDs | `mmcdeiglkbfbicdjboocmhehodogilfl` (store and unpacked, from its key) | `oogbclbbninliongijffeeggalppliok` (unpacked), `ejoleppdfgjdndddcjoehopknmlglojp` (store) | `dnolinbkicmedadaigcedkmndcpahmml` (store); unpacked has no key, so its ID follows its folder |
| Firefox ID | `prism@prismdl.site` | `integration@misterdownloadmanager.com` | `awesome-downloader@morluto.local` |
| Transport | one long-lived port (`connectNative`), id-correlated, one-shot fallback | one-shot `sendNativeMessage` per message (30 s) | one-shot (`sendNativeMessage`) |
| Shape | `{id, type, …}` → `{ok, …}` / `{ok:false, error:{code, message}}`; documented as "Protocol v1" | flags select the purpose (`hello`, `rules`, `url`, `links`, `video`, `panel`, `open`, `excludeSite`…) → `{ok, why?, error?}` | `{action:"download"|"formats", …}` → `{ok, id}` / `{ok:false, error}` |
| Capture timeouts | 5 s (12 s when the app may need starting) | 30 s | n/a (no capture) |
| What the app decides | capture on/off, file types, MIME types, min size, excluded sites, bypass key, video sites | file types, capture, excluded sites/addresses, min size, torrents, quality menu | nothing |

Details worth knowing, met while making reIDM answer them:

- **Prism** asks for the app's settings at every start (`hello`) and applies them unless the user
  edited the extension's own Options; a reply must come within 5 s or the browser keeps the
  download. Its `batch` expects a selection dialog, not a download of every link.
- **MDM** answers its rules without its app running and never starts the app for them; the
  quality menu (`videoLookup`/`videoPoll`/`videoPick`) is only used when `hello` says so; its
  extension nags "update the app" when the app's version is older than the extension's (compared
  on major.minor).
- **Awesome Downloader** never captures ordinary downloads (by design since its #100), and sends
  YouTube choices as the player's own stream addresses or a SABR session — addresses that expire
  and a protocol private to YouTube's player.

## What reIDM 0.9 takes from this

**Done in 0.9 (this branch):**

1. **The three extensions work with reIDM.** `reidm-host` speaks each protocol and translates it
   to reIDM's service; reIDM registers their host names only where their app isn't installed. A
   page's links wait in a new *Links from the browser* window. Real-browser test: 25 checks with
   the three real extensions (`tools/other-extensions-test.mjs`).
2. **yt-dlp gets the page as Referer** for streams found on a page (all three send streams that
   need it; reIDM's own extension does too).
3. **A captured download whose check outlasts the caller's patience is never taken twice**
   (`within_ms` on `/ext/add`), an idea forced by Prism's 5 s limit.

**Worth porting next, in order of value for the effort:**

| # | Feature | From | Why | Effort |
|---|---|---|---|---|
| 1 | ✔ 0.10 — **aria2 JSON-RPC server** (off by default, loopback, secret token) | MDM | Every aria2 browser add-on, AriaNg and NAS tools then work with reIDM: the widest "compatible with other software's extensions" there is | medium: a JSON-RPC method subset over the existing API |
| 2 | ✔ 0.10 — **Click'n'Load** (port 9666, `addcrypted2`) | MDM | Link-protector sites and JDownloader-minded extensions; links must go to *Links from the browser*, never start by themselves, since any web page can call it | small–medium, needs AES-128-CBC |
| 3 | ✔ 0.11 — **MCP server** (`reidm mcp`) | Prism, MDM | AI agents add, follow and wait for downloads; reIDM's API already has every call it needs | small |
| 4 | ✔ 0.12 — **Per-host connection memory** | Prism, MDM | A server that refuses extra connections is remembered instead of rediscovered | small |
| 5 | ✔ 0.12 — **Subtitles, SponsorBlock, FLAC** for videos | Prism | yt-dlp flags behind the existing video window | small |
| 6 | ✔ 0.13 — **Archive extraction after download** | MDM | Common request; 7-Zip on the system for 7z/rar | medium |
| 7 | ✔ 0.13 — **FTP/FTPS** (one connection; resume) | Prism, MDM | Stated as missing in reIDM's README | medium |
| 8 | ✔ 0.12 — **Mister's quality menu** (`videoLookup`) | MDM | Its extension's button would offer qualities instead of downloading the best | small, needs a look-up cache in the service |
| 9 | ✔ 0.23 — **Interface languages**: Prism's set (13) less Arabic, plus Russian; the window's core translated | Prism, MDM | Reach | large, ongoing |
| — | ✔ 0.15 — **Remote control from a phone**, **server / Docker** | MDM | "All the features" | medium |
| — | ✔ 0.14 — **Hugging Face models by name**, **portable mode** | Prism; Prism, MDM, Awesome | Asked for: "all the features" | small |
| — | ◐ 0.24 — **Phone, stores, Windows 7**: the phone page installs to the home screen; store listing and privacy material; an experimental Windows 7 build | MDM | Asked for: "all the features"; a native Android app, store submissions and Windows 7 testing are outside this repository | small |
| — | ✔ 0.22 — **FTP over several connections** | MDM | Asked for: "all the features" | small |
| — | ✔ 0.21 — **Statistics, data quota, metered-connection wait, per-site browser cookies** | Prism, MDM | Asked for: "all the features" | medium |
| — | ✔ 0.20 — **Mini window, speed graph, columns, sidebar sections, accent colours, sounds** | Prism, MDM | Asked for: "all the features" | medium |
| — | ✔ 0.19 — **Debrid accounts**: Real-Debrid, AllDebrid, Premiumize, TorBox | MDM | Asked for: "all the features" | medium |
| — | ✔ 0.18 — **Image galleries** through gallery-dl, each file an ordinary download | MDM | Asked for: "all the features" | medium |
| — | ✔ 0.17 — **RSS and Atom feeds**, with a filter, into a queue | MDM | Asked for: "all the features" | medium |
| — | ✔ 0.16 — **Named queues**, each with its own schedule, speed limit and downloads at once | Prism, MDM | Asked for: "all the features" | medium |

Debrid accounts, RSS and the Windows 7 build were first thought not worth it; they were done when
"all the features" was asked for. An Android app stays outside this repository.

## Checked again on 2026-12-14: Prism 1.3.4 and Mister 0.6.0

After the comparison above, Prism released 1.3.4 and Mister 0.6.0 (126 commits from 10 to 14
December). Their new features, from their release notes and commit messages
(`FortoGraphy/prism-download-manager` at `1ad5f28`, `anefzaoui/misterdownloadmanager` at `1db584a`),
against reIDM 0.24. Awesome Downloader has no new commits.

✔ reIDM has it · ◐ partly · — not yet · ✗ not portable as things stand (why given)

| Feature | From | reIDM 0.24 |
|---|---|---|
| **Torrents** | | |
| Choose a torrent's files again after adding it | Prism, MDM | ✔ 0.25: Properties or *Choose files…*; a finished torrent downloads a file ticked later |
| Priorities per file and folder (Maximum, High, Normal, Skip) | MDM | ◐ each file is downloaded or skipped; librqbit has no priority levels |
| A folder watched for `.torrent` files; several opened at once | MDM | ✔ 0.25: Options › Torrents › *Watched folder*; *Browse .torrent…* and dropping take several |
| File names to leave out, unticked in *Add torrent* and skipped by RSS rules | MDM | ✔ 0.25: *Files to leave out*, for every torrent whose files aren't chosen by hand |
| A magnet's named peers (`x.pe`), a peer added by address | MDM | ✔ 0.25: `x.pe`, and *Peers to try first* in Add torrent (librqbit takes peers only when a torrent is added) |
| Edit a running torrent's trackers, ban a peer, rename a file inside a torrent | MDM | ✗ librqbit 9 has no calls for them |
| Protocol encryption (MSE/PE), web seeds | MDM | ✗ librqbit 9 implements neither |
| Stop seeding once enough other seeds share | MDM | ◐ the share ratio |
| Torrents through the SOCKS5 proxy | Prism | ✔ |
| Leave magnet links to another program | MDM | ✔ 0.28: the extension's *Take magnet links*; Alt+click per link |
| **Downloads** | | |
| Change a running download's number of connections | MDM | ✔ 0.26: Properties › *Connections*, at once |
| The clipboard skips links already in the list | MDM | ✔ 0.26 |
| Retries; a silent or unreachable server given up on in time | MDM | ✔ retries, idle and connect timeouts are settings |
| Time taken and average speed in *Download complete* and *Properties* | MDM | ✔ 0.26: downloading time only |
| Finished files deleted to the Recycle Bin or Trash, with a box to delete for good | MDM | ✔ 0.26: freedesktop Trash, Recycle Bin, macOS Trash; a file that can't go there is kept |
| The whole list exported to one file and imported back | MDM | ✔ 0.26: *Export the whole list (.json)*, `reidm export --full`; finished ones come back finished |
| An unfinished download taken to another computer | MDM | ◐ 0.26: in the whole list, but it starts again there (its part file stays behind) |
| Speeds in bits per second | MDM | ✔ 0.26: Options › General |
| Mark of the Web on videos, streams and torrents too; a switch to turn it off | Prism | ✔ 0.26: Advanced › *Mark downloads as from the internet* |
| A per-download speed limit kept | Prism | ✔ |
| *When done* counts down before acting | MDM | ✔ |
| Shortcut files (`.url`) dropped on the window add their address | MDM | ✔ |
| Downloads dragged onto a queue | MDM | ✔ 0.26: onto *QUEUES* in the sidebar |
| Finished downloads dragged out onto the desktop or into an app | MDM | ✗ the window's toolkit (egui) can't start a drag out of the window |
| **Videos** | | |
| Save as MKV; *Video only* (no sound); *Subtitles only* | MDM | ✔ 0.27: in *Add YouTube playlist*, and `media` in the API |
| Playlists: a subtitles row; file names from a template (number, title, channel, date, id) | MDM | ✔ 0.27: *Subtitles* and *Name files* (`{n}`, `{title}`, `{channel}`, `{date}`, `{id}`) |
| Cookies for video sites from a cookie file | MDM | ✔ 0.27: Advanced › *Cookies file for video sites* (a private copy each time) |
| A look-up that fails for want of a JavaScript runtime says so | MDM | ✔ Deno is fetched when none is installed |
| A streamed video previewed while it downloads | MDM | — |
| A stream known only by its bitrate given a size from the start | MDM | ✔ 0.27 |
| A daily yt-dlp update check | Prism | ✔ |
| Douyin | Prism | ◐ through yt-dlp; untested |
| **Browser extension** | | |
| Pause capturing on a site until the browser closes | MDM | ✔ 0.28: the popup's *Pause here until the browser closes* |
| Works in Chrome/Edge 109 and Firefox ESR 115 (Windows 7's browsers) | MDM | ✔ 0.28 (extension 1.10), not tried on those versions: it uses no newer API; on Firefox 115 the page hook (128+) falls back to what `webRequest` sees |
| A second button in download windows whose action is chosen | Prism | ◐ a *Download later…* menu |
| **Window and platform** | | |
| Software drawing (View › Draw with › Software) | MDM | ◐ 0.29: Linux (Mesa's software renderer), Options › General or `--software`; reIDM draws with OpenGL only, which has no software fallback on Windows |
| Statistics: a switch to keep no record | MDM | ✔ 0.29: Advanced › *Keep download statistics* |
| macOS: Cmd+W closes dialogs, the window hides to the menu bar | MDM | ✔ 0.29: ⌘W; the window closes into the menu bar icon, as its close button does |
| Flatpak metadata (AppStream, desktop entry) | MDM | ✔ 0.29: `in.zektopic.reidm.metainfo.xml`, validated; no Flatpak manifest yet |
| Bangla | Prism | ✗ egui can't yet shape Bengali script, as with Arabic |
| Themes' own title bars (Luna, Aero, Aqua, Adwaita, Breeze) | MDM | ✗ skins after other systems' looks; reIDM has accent colours |
| An Android app | MDM | ✗ outside this repository; the phone page instead |

Of these, about 30 are missing or partial and could be ported. The ones worth most: choosing a
torrent's files again, a watched `.torrent` folder, deleting to the Trash, *Video only* / MKV /
*Subtitles only*, playlist name templates, a cookie file for video sites, changing a running
download's connections, and time taken with average speed.

## Checked again on 2026-12-21: Prism 1.4.2, Mister 0.6.1, Awesome Downloader 0.2.2

Since 14 December all three released again:
- Prism 1.3.5, 1.4.0, 1.4.1 and 1.4.2 (`FortoGraphy/prism-download-manager` at `79916ec`);
- Mister 0.6.1 and 12 commits after it (`anefzaoui/misterdownloadmanager` at `e9d7081`);
- Awesome Downloader 0.2.0–0.2.2, its first releases since 0.1.2 (`Ahmadkhattak1/awesome-downloader` at `4b0b9d9`).

These are compared against reIDM with this round's branches (0.25–0.29) in.

**The extensions still work with reIDM.**

| Extension | What changed in what it sends | reIDM |
|---|---|---|
| Awesome Downloader 0.2 | `getPreferences` / `setPreferences`: where a website's own downloads go (app, browser, ask), kept by the app | ✔ 0.30 answers both, keeping the choice in `other-extensions.json`. Before, each browser download began with a failed call and the extension fell back to its own copy |
| Prism 1.4 | `holdToCapture` (optional, default off) in the hello settings and on captures; `language` in the hello reply; magnet links through `download` | ✔ compatible as it is: the new fields are optional, and magnet links were already taken |
| Mister 0.6.1 | a video pick may carry `subsOnly` and a subtitle language, sent only when the app's look-up says `subs_only` | ◐ compatible (reIDM doesn't say `subs_only`, so the extension doesn't offer it); reIDM 0.27 can now save subtitles alone, so it could |

**Their two security advisories don't apply.** Prism's GHSA-65fm-7m56-7r96 is about Prism Send's device identity, and reIDM has no such feature. GHSA-83f9-cv3p-5rmj is the ZIP and cookie library updates, which reIDM made in #32.

**New features.** ✔ reIDM has it · ◐ partly · — not yet · ✗ not portable as things stand

| Feature | From | reIDM |
|---|---|---|
| Send files and text to phones and computers on the network (LocalSend's protocol) | Prism *Send* | — a feature of its own; the phone page controls downloads, but doesn't transfer files |
| Open a file when it finishes, by type (never programs) | Prism | — |
| Hide sites from the statistics | Prism | ◐ 0.29 keeps none at all; no list of hidden sites |
| Capture only while a key is held | Prism ext. | — (Alt+click leaves one link to the browser) |
| Move the video button, per site | Prism ext. | — |
| Subtitles only in one click from the video button | MDM ext. | ◐ 0.27 in the window; not from the button |
| A pasted link to a video in a playlist asks: this video or the whole playlist | MDM | — |
| *Move to queue › New queue*; drag rows to reorder a queue; Alt+↑/↓ | Prism | ◐ 0.26 drags onto a queue; Ctrl+↑/↓ reorders; no new queue from the menu |
| Sizes of a list of links shown before downloading | Prism | — |
| Progress in the download window's title (on the taskbar) | Prism | — |
| A sound when a download is added | Prism | — (sounds when finished or failed) |
| *Refresh download address* shows the page the download came from | Prism, MDM | — |
| Columns shown or hidden from the list header's right-click | Prism | — (in *View*) |
| A link only the browser can get (404 to reIDM while the browser receives it) stays in the browser | Prism | ✔ reIDM's own check declines it and the browser keeps it |
| Bigger pieces for servers slow to start (debrid) | Prism | ◐ the write buffer; pieces don't grow by themselves |
| A free connection takes the part that would finish last, in proportion to speed | MDM | ◐ it takes half of the largest part left |
| Downloads started together count the space the others still need | MDM | — each checks the free space alone |
| Browser integration on Windows without `reg.exe` (blocked by the "registry tools" policy on managed PCs) | MDM | — reIDM runs `reg.exe`: a follow-up for the registry API |
| Its own yt-dlp before one found on the PATH | MDM | ✔ the PATH only when its own can't be fetched |
| Download time | Prism | ✔ 0.26 |
| `.torrent` files from the command line | Prism | ✔ `reidm add file.torrent` |
| Archives unpacked when they finish; split and password-protected RAR | Prism | ◐ ZIP and tar, and 7z/RAR with 7-Zip; no password list |
| Kick, Facebook and Instagram videos, TikTok and Facebook share links | Prism, MDM, Awesome | ◐ through yt-dlp; untested |
| Torrent settings in tabs | MDM | ✔ Options › Torrents |
| Persian (with the Solar Hijri calendar) and Armenian | Prism | ✗ the window's toolkit can't yet shape Persian script; Armenian could be added as a 14th language |
| Setup guide; announcements; Discord | Prism | ◐ the Welcome dialog; the rest isn't for reIDM |
| Android browser, signed APKs | MDM | ✗ outside this repository |

The ones worth doing next:
1. Windows registration through the registry API, since managed PCs block `reg.exe`.
2. Advertising `subs_only` to Mister's extension.
3. Open-when-finished by type.
4. Sizes in a list of links.
5. The playlist-or-video question.

## Licences

- **Prism** and **Awesome Downloader** are MIT: code may be adapted with their notice. None was
  needed: reIDM's translators are its own code, written against Prism's documented protocol and
  the messages the extensions send.
- **Mister Download Manager** is **GPL-3.0**. reIDM is MIT, so no MDM code may be copied into it.
  Talking to MDM's extension is interoperability — implementing the messages a program exchanges
  — and was written from the message formats alone. Features ported from MDM in future (aria2
  RPC, Click'n'Load) must likewise be written from the public specifications (aria2's manual,
  the Click'n'Load description), not from MDM's sources.
- Running an extension unchanged is fine under all three licences; reIDM does not ship any of
  them.

## Notable engineering in the others

- **Prism**: a documented, versioned extension protocol with error codes that drive the
  extension's connection indicator; a fail-open rule stated as a requirement; benchmarks against
  curl and aria2 with SHA-256 checks; Firefox capture through blocking `webRequest` for
  `Content-Disposition: attachment`.
- **MDM**: registration that repairs only broken registrations and never touches a working one,
  per browser and for HKLM/HKCU and 32/64-bit registry views — the same rule reIDM 0.9 adopts;
  a fuzzing corpus for its parsers; separate help pages for every error the extension can show.
- **Awesome Downloader**: strict validation of everything crossing the native boundary (sizes,
  header values, base64 round-trips), credentials kept in the extension's memory only and stripped
  on cross-origin redirects.
