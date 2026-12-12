# Privacy

reIDM and its browser extension are made to keep what you download, and how, on your computer.

**What the extension reads, and where it goes.** The addresses of downloads you start, the
cookies and page headers a download needs (for the download's own site, and only the sites you
allow in reIDM's options), and the links, videos and streams on a page when you ask for them. All
of it goes to the reIDM app on the same computer through the browser's native messaging, and
nowhere else. The extension sends nothing over the network itself.

**What reIDM sends, and to whom.** Only what a download needs, to the site you download from.
Besides that, and only when used:

- **Updates:** when the window opens, it asks GitHub once for the newest reIDM release — a single
  request that sends nothing about you; nothing is downloaded or installed by itself.
- **Videos and galleries:** it fetches yt-dlp, ffmpeg (Windows) and gallery-dl from those projects'
  releases on GitHub, and checks them against their published checksums.
- **AI models:** the Hugging Face Hub, with your token when you give one.
- **Debrid accounts:** the service you set up (Real-Debrid, AllDebrid, Premiumize or TorBox), with
  your token and the links you download through it.
- **RSS feeds:** the feeds you add.

**What it keeps.** The download list, settings, statistics and feeds' state, in reIDM's data
folder on your computer, readable by your user only on Linux and macOS. Nothing is collected for
the developers: no analytics, no telemetry, no account.

**Remote control** (off by default) answers devices on your local network only, after a password.

Questions: https://github.com/Zektopic/reIDM/issues
