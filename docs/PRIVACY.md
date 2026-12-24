# Privacy

reIDM and its browser extension are made to keep what you download, and how, on your computer.

**What the extension reads, and where it goes.** For each download it hands over: the address, the
page it came from, your browser's name and version, and your cookies for that address. While *Look
for video and audio* is on (the default), it also watches the pages you open for videos, audio and
streams, to list them; when you open the grabber, it lists that page's links and files. All of this
goes to the reIDM app on the same computer (`http://127.0.0.1:61002`) and to nobody else. reIDM
throws away the cookies of sites you exclude in its options.

The extension makes a few requests of its own, only to the site a file or video is on: it reads a
stream's list of qualities, and asks for a file's size. They carry your cookies for that site, as the
page's own requests do.

**What reIDM sends, and to whom.** Only what a download needs, to the site you download from.
Besides that, and only when used:

- **Updates:** when the window opens, it asks GitHub once for the newest reIDM release — a single
  request that says which version asks, and nothing about you (if a GitHub token is set in the
  environment as `REIDM_GH_TOKEN`, it is used). A new version is downloaded from GitHub only when you press *Download*, and never installed by itself.
- **Videos and galleries:** the first time they are needed, it fetches yt-dlp, Deno, ffmpeg (Windows
  only) and gallery-dl from GitHub, and checks each against its published SHA-256. It looks for a
  newer yt-dlp and gallery-dl at most once a day and a newer Deno and ffmpeg once a month, when you use them,
  and whenever you press *Update now*. They then contact the site
  itself, with your cookies for it when the browser gave them. *Cut sponsor segments* (off unless
  you turn it on) asks SponsorBlock's server about the video.
- **Torrents:** trackers, the DHT and other people sharing the torrent. They see your IP address. A
  finished torrent is shared with others until it has sent as much as its own size, unless you
  change that in Options › Torrents. One that nobody is sharing is fetched from the web site its
  `.torrent` names, if it names one. Extra trackers are only those you enter. Torrents can be switched
  off altogether there.
- **Proxy scripts:** on Windows, the script your proxy settings name, which Windows fetches and runs.
- **AI models:** the Hugging Face Hub, with your token when you give one.
- **Debrid accounts:** the service you set up (Real-Debrid, AllDebrid, Premiumize, TorBox or Debrid-Link), with
  your token and the links you download through it.
- **RSS feeds:** the feeds you add.

**What it keeps.** The download list (with the cookies its downloads need), settings (with the
passwords and tokens you gave it), statistics, feeds' state and a log, in reIDM's data folder on your
computer, readable by your user only on Linux and macOS. Statistics can be turned off in
Options › Advanced. Nothing is collected for the developers: no analytics, no telemetry, no account.

**Remote control** (off by default) answers devices on your local network only, after a password.

Questions: https://github.com/Zektopic/reIDM/issues
