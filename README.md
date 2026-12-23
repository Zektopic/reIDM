<p align="center">
  <img src="packaging/icon/reidm-128.png" width="112" height="112" alt="reIDM logo">
</p>

<h1 align="center">reIDM</h1>

<p align="center">
  <b>A free, open-source download manager that takes over your browser's downloads.</b><br>
  Windows · macOS · Linux
</p>

<p align="center">
  <a href="https://github.com/Zektopic/reIDM/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Zektopic/reIDM?sort=semver"></a>
  <a href="https://github.com/Zektopic/reIDM/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Zektopic/reIDM/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-informational">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/github/license/Zektopic/reIDM"></a>
</p>

<p align="center">
  <img src="docs/images/main-window.png" alt="The reIDM window: a toolbar, a list of categories, and downloads with their progress, speed and time left" width="860">
</p>

---

Click a download link in your browser, and reIDM downloads the file instead: over several connections
at once, carrying on after a lost connection or a restart, into a folder for its type. If reIDM can't
fetch a file, the browser downloads it as usual.

It also downloads videos, torrents, FTP files, image galleries and podcasts. No account, no ads, and
nothing about you is sent to its makers ([what goes where](docs/PRIVACY.md)).

## Before you install

reIDM is young and changes quickly. Three things you will notice:

- **The browser extension isn't in the browsers' stores yet.** You load it from a folder, once per
  browser. Firefox forgets it each time it closes.
- **The programs aren't signed**, and the Mac app isn't notarized. Windows and macOS warn you before the
  first start.
- **There is no app for phones.** A phone on your home network can [control reIDM](docs/SERVER.md) from its
  browser.

## Install

Get the file for your system from the [latest release](https://github.com/Zektopic/reIDM/releases/latest).

**Windows 10 and 11 (x64).** Run `reIDM-setup-<version>.exe`; it needs no administrator rights. If Windows
says *Windows protected your PC*, choose **More info**, then **Run anyway**. From then on reIDM starts with
Windows, without its window. To run it from a USB stick instead, unzip
`reIDM-<version>-windows-x64-portable.zip` and start `reidm-gui.exe`.

**macOS 11 and later.** Open `reIDM-<version>-universal.dmg` and drag reIDM onto Applications. If macOS
refuses to open it, go to *System Settings › Privacy & Security* and choose **Open Anyway** (on macOS 14
and earlier you can also right-click the app and choose **Open**). For videos above 360p:
`brew install ffmpeg`.

**Debian, Ubuntu and systems made from them (x64).** `sudo apt install ./reidm_<version>-1_amd64.deb`

**Fedora, openSUSE and their relatives (x64).** `sudo dnf install ./reidm-<version>-1.x86_64.rpm`, or
`sudo zypper install --allow-unsigned-rpm ./reidm-<version>-1.x86_64.rpm`

**Arch and other Linux systems (x64, glibc 2.35 or newer).** Unpack `reidm-<version>-linux-x64.tar.gz` and run
`./install.sh` in it. It installs reIDM for you alone, in `~/.local`, without administrator rights;
`./install.sh --uninstall` removes it.

**Linux on ARM.** There is no package yet: [build it](docs/BUILDING.md), or run it without
a window [in Docker](docs/SERVER.md#in-docker).

### Connect your browser

Once in each browser. In **Chrome, Edge, Brave, Vivaldi or Opera** (109 and later):

1. In reIDM, open **Help › Browser integration** and choose **Copy the path**.
2. Open the browser's extensions page: `chrome://extensions`, `edge://extensions`, `brave://extensions`…
3. Turn on **Developer mode** and choose **Load unpacked**.
4. The folder is a hidden one, so paste the path: into the *Folder* box on Windows, after **Cmd+Shift+G**
   on macOS, after **Ctrl+L** on Linux.

In **Firefox** (115 and later): take `reidm-extension-firefox-<version>.zip` from the release, open
`about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on** and pick the zip.
[How to keep it](docs/BROWSER_INTEGRATION.md#install) after Firefox closes.

It worked when the bottom of reIDM's window says *Browser: Chrome 1xx*; that can take a minute. If it
doesn't: [Troubleshooting](docs/TROUBLESHOOTING.md#browser-integration).

## First steps

- **From the browser:** click a download link, and choose **Start download** in the dialog that opens.
  Hold **Alt** while clicking to leave a link to the browser.
- **A copied link:** **Ctrl+N** in reIDM, and paste one or many.
- **A video:** play it and use the **Download with reIDM** button over it. For a copied address, use
  **Tasks › Add YouTube playlist…**, for a single video too; *Add URL* would save the web page.
- **A torrent:** click a magnet link, or drop a `.torrent` file on the window.

Closing the window doesn't stop downloads, and after the computer restarts they go on by themselves when
you sign in. What you paused stays paused.

## If you know Internet Download Manager

| You look for | In reIDM |
|---|---|
| Taking over the browser's downloads | the extension; which files and sites, in its own Options |
| The download panel over a video | the **Download with reIDM** button, on YouTube and other sites |
| Scheduler, queues | **Scheduler** in the toolbar: queues with their own times and speeds |
| Refresh download address | right-click a download, or click the link in the browser again |
| Site Grabber | **Site Grabber** reads a page and up to three levels of links. For pages that need you signed in, *Grab resources…* in the extension |
| Batch download with `*` | **Tasks › Add batch download…** |
| Speed limiter | in the toolbar, and for each download in its Properties |
| Your list of downloads | save the addresses as text, one per line; then **Tasks › Import a list…** |
| From the command line | [`reidm add`, `reidm get`](docs/CLI.md) and more |

## What it does

- **Downloads:** up to 32 connections per file, shared out again as parts finish. It never joins two
  versions of a file that changed on the server. Speed limits, queues, checksums, a data quota, waiting on
  metered connections, archives extracted when they finish.
- **The browser:** takes a download before the browser saves it, with your sign-in for that site; lists the
  videos, images and files on a page. In private windows only if you allow it.
- **Videos:** YouTube and the many other sites [yt-dlp](https://github.com/yt-dlp/yt-dlp) knows. Pick the
  quality, take a whole playlist, save subtitles or only the sound.
- **Torrents:** magnet links and `.torrent` files. Pick the files, share back until a ratio you set.
- **And also:** [FTP](docs/USER_GUIDE.md#ftp), [image galleries](docs/USER_GUIDE.md#image-galleries),
  [RSS feeds](docs/USER_GUIDE.md#rss-feeds), [debrid accounts](docs/USER_GUIDE.md#debrid-accounts),
  [AI models](docs/USER_GUIDE.md#ai-models), [remote control and servers](docs/SERVER.md),
  [an API](docs/API.md), [AI agents](docs/AI_AGENTS.md),
  [aria2 and Click'n'Load](docs/USER_GUIDE.md#aria2-rpc-and-clicknload).

The window's menus and buttons come in 14 languages; its longer explanations are in English.

<p align="center">
  <img src="docs/images/properties.png" alt="A download's properties: its address, size and speed, and a bar showing the part each connection fetches" width="49%">
  <img src="docs/images/resource-grabber.png" alt="The browser extension's list of images, videos and files on a page" width="49%">
</p>

## Limits

- Firefox can't hold a download before it starts, so a very small file may finish in the browser first.
  Safari isn't supported.
- Files that a web form returns, and files a page makes itself, stay with the browser.
- Video protected against copying (DRM) can't be downloaded.
- reIDM doesn't ask for a name and password at the moment a server wants them. The download fails and says
  so; save them in **Options › Network › Site logins** and resume it.
- 7z and RAR archives need 7-Zip. On macOS and Linux, videos above 360p need ffmpeg.

Other open-source managers have things reIDM doesn't: an extension in a browser's store, an Android app,
priorities for a torrent's files, sending files between devices.
[A comparison with three of them](docs/reviews/2026-12/other-download-managers.md), last checked on 21
December 2026, has the details. If you use Prism's, Mister Download Manager's or Awesome Downloader's
browser extension, [reIDM can answer it](docs/BROWSER_INTEGRATION.md#other-download-managers-extensions)
where that program isn't installed.

## Updating and removing

reIDM looks for a new version when its window opens, and tells you. It can download the installer, check it and
open it, each when you press the button; it never installs one by itself. (It
does fetch yt-dlp and the other helpers for videos and galleries, and keeps them current.) Or install a new
version over the old one: your list and settings stay, and the extension is updated too.
[Removing reIDM](docs/FAQ.md#how-do-i-remove-reidm).

## Documentation

| | |
|---|---|
| [Common questions](docs/FAQ.md) | Short answers, and where to read more |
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

## Building and contributing

```sh
git clone https://github.com/Zektopic/reIDM && cd reIDM
cargo build --release          # target/release/{reidm, reidm-gui, reidm-host}
```

[docs/BUILDING.md](docs/BUILDING.md) says what each system needs first. Bug reports, translations and code
are welcome: [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems privately:
[SECURITY.md](SECURITY.md).

## Legal

reIDM is made by Zektopic. It is an independent project, not connected with Tonec or Internet Download
Manager. Use it only for content you are entitled to download. Licensed under the
[MIT license](LICENSE); [NOTICE.md](NOTICE.md) says who made it, and which other programs it runs.
