<p align="center">
  <img src="packaging/icon/reidm-128.png" width="112" height="112" alt="reIDM logo">
</p>

<h1 align="center">reIDM</h1>

<p align="center">
  <b>A fast, cross-platform download manager that takes over your browser's downloads.</b><br>
  Windows · macOS · Linux — written in Rust, with a native desktop app and its own browser extension.
</p>

<p align="center">
  <a href="https://github.com/Zektopic/reIDM/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Zektopic/reIDM?sort=semver"></a>
  <a href="https://github.com/Zektopic/reIDM/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Zektopic/reIDM/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-informational">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/github/license/Zektopic/reIDM"></a>
</p>

<p align="center">
  <img src="docs/images/main-window.png" alt="The reIDM window: a toolbar, a category tree, and a list of downloads with progress, rate and time left" width="860">
</p>

---

reIDM does what a classic download manager does — splits each download across many connections,
resumes after a crash or a dropped link, queues and schedules — and adds the part that matters
most day to day: **when you click a download link in your browser, reIDM downloads it instead.**
The browser shows nothing and keeps nothing, and if reIDM ever can't fetch a file, the browser
quietly carries on as if reIDM weren't there.

reIDM is made by Zektopic, with its own browser extension.

## Highlights

**Browser takeover**
- Holds the browser's download *before* it is saved — no download bubble, no "Save as" dialog, no partial file — and lets go only after reIDM has fetched the first byte with your cookies.
- Clicks on file links go straight to reIDM without the browser requesting them at all.
- Starts reIDM by itself if it isn't running. Form submissions, page-generated files, Alt-clicks and sites you exclude stay with the browser.
- Finds video and audio on a page (HLS, DASH, progressive), lists every quality, and grabs every link, image, video and file a page offers.
- **YouTube**: pick any quality from the list over the video and reIDM downloads it, picture and sound joined into one file. It uses [yt-dlp](https://github.com/yt-dlp/yt-dlp), which it fetches and keeps up to date by itself.
- **YouTube playlists**: every video listed with the resolutions and codecs it comes in; choose per video or for all.
- **Torrents**: magnet links and `.torrent` files, from the browser or the window; pick the files, and seed until a share ratio.
- The **Download file info** dialog before each download: name, folder, size; Start, Later or Cancel.
- **For AI agents:** `reidm mcp` lets Claude, Cursor, VS Code and other MCP agents download with reIDM, follow and wait for downloads ([how](docs/AI_AGENTS.md)).
- **aria2 RPC and Click'n'Load** (off by default): AriaNg, aria2 browser add-ons and scripts, and link sites' Click'n'Load buttons send their downloads to reIDM ([how](docs/USER_GUIDE.md#aria2-rpc-and-clicknload)).
- **Already use Prism, Mister Download Manager or Awesome Downloader?** Keep its browser extension: where that app isn't installed, reIDM answers the extension in its place, and a page's links wait in reIDM's *Links from the browser* to be picked ([how](docs/BROWSER_INTEGRATION.md#other-download-managers-extensions)).

**Download engine**
- Up to 32 connections per download with **dynamic segmentation**: a connection that finishes early takes over half of the slowest one's remaining part.
- Survives crashes, restarts and servers that cap connections; never splices a file that changed on the server (`If-Range` and size checks).
- Global and per-download **speed limiter**, **queues of your own**, each with a **schedule** (start and stop times, weekdays) and a speed limit.
- **13 languages** for the window (English, Czech, German, Spanish, French, Indonesian, Italian, Japanese, Brazilian Portuguese, Russian, Turkish, Vietnamese, Simplified Chinese), following the system's or View › Language.
- **Your window**: a mini window always on top, each download's speed graph, columns in any order, sidebar sections to hide, an accent colour and sounds (View menu).
- **Statistics, a data quota, and waiting on metered connections**; which sites get the browser's sign-in cookies (Tasks › Statistics…, Options › Advanced).
- **Debrid accounts** (Real-Debrid, AllDebrid, Premiumize, TorBox): file hosts' links at full speed through your own account (Tasks › Debrid accounts…, `reidm debrid`).
- **Image galleries**: every image of a gallery, album or profile (Imgur, Reddit, Pixiv, DeviantArt and the many sites [gallery-dl](https://github.com/mikf/gallery-dl) knows), each an ordinary download (Tasks › Add image gallery…, `reidm gallery`).
- **RSS and Atom feeds**: new episodes and releases whose titles match are downloaded as they appear (Tasks › RSS feeds…, `reidm feed`).
- **AI models from Hugging Face** by name: one GGUF quantization or the weights in one format, every file checked against its SHA-256 (Tasks › Add AI model…, `reidm model`).
- **Remote control from a phone** on the home network (password, local network only), and **reIDM on a server or in Docker** ([how](docs/SERVER.md)).
- **Portable**: a `portable` file beside the programs keeps everything in their folder, for a USB stick.
- **FTP and FTPS** addresses, over several connections, resumed where they stopped and checked against the server's size and date.
- **Archives extracted** when they finish (Options › Advanced) or from Properties: ZIP and tar.gz built in, 7z and RAR with 7-Zip.
- Files sorted into **category folders** (Video, Compressed, Programs…), with unfinished downloads kept in a temporary folder until complete.
- **Refresh an expired link** and carry on where it stopped — by pasting the new address, or by clicking the link in the browser again.

**Everything else a download manager should have**
- *Download Later*, batch downloads from `*` patterns (`img001.jpg` … `img250.jpg`), site grabber, "Download complete" window, keyboard shortcuts, dark theme.
- A command line and a local JSON API for scripting; a web view for headless machines.
- No telemetry, no accounts, no ads. It checks GitHub for a new release once at start-up and tells you; it never downloads or installs anything by itself.

<p align="center">
  <img src="docs/images/properties.png" alt="A download's properties: addresses, size, rate, and a segment map showing eight connections" width="49%">
  <img src="docs/images/resource-grabber.png" alt="The browser extension's resource grabber listing images, video and files on a page" width="49%">
</p>

## Install

Download the latest release for your system from the [Releases page](https://github.com/Zektopic/reIDM/releases/latest).

| System | Package | |
|---|---|---|
| **Windows** 10/11 (x64) | `reIDM-setup-<version>.exe` | Per-user install, no admin rights. Starts with Windows. |
| **Windows**, portable | `reIDM-<version>-windows-x64-portable.zip` | Unzip anywhere — a USB stick. Keeps everything in its folder; registers nothing. |
| **macOS** 11+ (Intel and Apple silicon) | `reIDM-<version>-universal.dmg` | Open it and drag reIDM onto Applications. |
| **Debian / Ubuntu** (x64) | `reidm_<version>-1_amd64.deb` | `sudo apt install ./reidm_*.deb` |
| Any | `reidm-extension-<version>.zip` | The browser extension on its own (Chromium). |
| Any | `reidm-extension-firefox-<extension version>.zip` | The same extension for Firefox 115 and later. |

Then connect your browser once — it takes a minute:

1. Open reIDM and choose **Help › Browser integration**. It shows a folder.
2. In Chrome, Edge, Brave, Vivaldi or Opera, open the extensions page (`chrome://extensions`, `edge://extensions`, …), turn on **Developer mode**, choose **Load unpacked**, and pick that folder.
3. In Firefox 115 or later, open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on**, and pick `manifest.json` from the Firefox zip (or sign it for a permanent install; see the guide).

That's it: the status bar now says *Browser: Chrome 1xx*, and downloads you start in the browser go to reIDM.
The full walkthrough, including every browser and what to do when something doesn't connect, is in
[docs/BROWSER_INTEGRATION.md](docs/BROWSER_INTEGRATION.md).

> **macOS:** builds are ad-hoc signed unless the project's Developer ID is configured, so the first time,
> right-click the app and choose **Open**. **Windows:** SmartScreen may warn about an unknown publisher.
> See [docs/PACKAGING.md](docs/PACKAGING.md) for why, and how signing is set up.

## Quick start

- **From the browser** — just click download links. Hold **Alt** while clicking to let the browser have one.
- **In the window** — *Add URL* (Ctrl+N) accepts one address or a whole pasted list; *Download later* puts it in the scheduled queue.
- **From a terminal:**

```sh
reidm add https://example.com/big.iso                 # queue it in the running service
reidm batch 'https://example.com/photos/img*.jpg' --from 1 --to 250 --width 3
reidm limit 2M                                         # cap the total speed at 2 MiB/s
reidm list
reidm get https://example.com/file.zip -c 16           # one-off download, no service needed
```

## Documentation

| | |
|---|---|
| [User guide](docs/USER_GUIDE.md) | Every window, dialog and setting, the queue and scheduler, refreshing links, shortcuts |
| [Browser integration](docs/BROWSER_INTEGRATION.md) | Installing the extension, how takeover works, capture rules, media and the resource grabber |
| [Command line](docs/CLI.md) | Every `reidm` command and option |
| [Browser stores](docs/STORES.md), [Privacy](docs/PRIVACY.md) | publishing the extension; what reIDM sends where |
| [Server and remote control](docs/SERVER.md) | reIDM without a window, in Docker, and from a phone |
| [AI agents (MCP)](docs/AI_AGENTS.md) | `reidm mcp` for Claude, Cursor, VS Code and other agents |
| [HTTP API](docs/API.md) | The local JSON API, for scripts and other front-ends |
| [Architecture](docs/ARCHITECTURE.md) | How the engine, service, window and extension fit together, and the security model |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | When a download or the browser connection doesn't behave |
| [Building](docs/BUILDING.md) | Building from source, running the test suites, packaging |
| [Other download managers](docs/reviews/2026-12/other-download-managers.md) | Prism, Mister Download Manager and Awesome Downloader next to reIDM: features, their extensions' protocols, what reIDM takes from them |
| [Security](SECURITY.md) | Security architecture summary and responsible vulnerability reporting |

## Building from source

```sh
git clone https://github.com/Zektopic/reIDM && cd reIDM
cargo build --release          # target/release/{reidm, reidm-gui, reidm-host}
cargo test --workspace
```

Linux needs the usual windowing headers (`libxkbcommon-dev libwayland-dev libxcb1-dev libx11-dev libgl1-mesa-dev libfontconfig1-dev`).
See [docs/BUILDING.md](docs/BUILDING.md) for the real-browser test suite and the installers.

## Status and limits

reIDM is young and moving quickly; see the [changelog](CHANGELOG.md). Things it does not do (yet), stated plainly:

- The browser extension runs in **Chromium-based browsers** (109 and later, so Windows 7's last Chrome and Edge too) and in **Firefox 115 and later** (from extension 1.8; Firefox cannot hold a download before it starts, so a very small one may finish in the browser first). Firefox also needs the add-on signed for a permanent install, or Developer Edition/Nightly; see [docs/BROWSER_INTEGRATION.md](docs/BROWSER_INTEGRATION.md).
- Video streams on sites other than YouTube are found and listed, but reIDM does not merge their HLS/DASH segments into one file. DRM-protected media cannot be downloaded by any tool.
- No HTTP authentication prompts.
- The extension isn't on the Chrome Web Store or addons.mozilla.org yet, hence *Load unpacked* or a temporary Firefox add-on.

## Security and Contributing

- **Security:** See [SECURITY.md](SECURITY.md) for responsible vulnerability disclosure and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#security-model) for the local API and browser-extension threat model.
- **Contributing:** See [AGENTS.md](AGENTS.md) for repository layout, house rules, and test/lint commands.

## Legal

reIDM is made by Zektopic. Use it only for content you are entitled to download. Licensed under
the [MIT license](LICENSE); [NOTICE.md](NOTICE.md) says who made it.
