# Changelog

## Unreleased

### Added
* **macOS: the system's proxy script (PAC) is followed**, as on Windows. On both, videos follow it now too, by their page's site.

## 0.33.0

### Added
* **The window opens without OpenGL, and gets over a bad driver** (Windows, macOS). Where OpenGL can't start, or the window ended within ten seconds of opening the last time, reIDM draws it with Direct3D (on a Mac Metal), and on Windows after that with the processor alone; it says so and keeps to what works. The choice is under Options › Advanced › *Draw the window with*; `reidm-gui --renderer direct3d` (`opengl`, `metal`, `software`) does it once.
* What comes up by itself, *Download this link?* or the countdown to a shutdown, no longer takes the keyboard on Windows and macOS: it is put in front of the other windows, and what you type goes on where you type it.
* **Stop and keep a recording**: right-click something live that is being recorded › *Stop and keep the recording* (also in Properties, `reidm keep ID`, `POST /api/downloads/{id}/keep`). It ends the recording, finishes the file, and the download is complete. *Pause* still puts what there is aside as *(part 1)* and lets you go on.
* **Categories of your own** (Options › Folders, `reidm category`): a name, the types of files and a folder, in the sidebar beside the others and in the dialog the browser asks with. reIDM's own categories can get further types. A rule can send downloads into a category instead of a folder. Backups take them along.
* **A Google Drive folder** that is shared with everybody comes with the folders in it, from its address: Site Grabber's *The whole folder*, `reidm folder`. Google's documents, sheets and slides come as Office files.
* **The speed limit holds for a part of a video**, also when it changes on the way. Not behind a proxy.
* While a part of a video is fetched, reIDM says that a pause begins it again, in its status and on *Pause* itself.
* **A whole folder.** Site Grabber's *The whole folder* (always on for `ftp://`), `reidm folder` and `POST /api/folder` take a server's "Index of" page or an FTP folder with the folders in it, saved in the same folders. Nothing above the address, or on another site, is asked for.
* **A file of that name is there already:** Options › Advanced lets you choose between numbering the new one (as before), being asked (*Keep both*, *Replace*, *Skip*) and replacing. The old file goes only when the new one is whole. Also in *Add URL*, `reidm add --if-exists` and the API's `if_exists`.
* **The headers a download is asked with**, to see, change, and paste from the browser (`Name: value` lines or *Copy as cURL*): Properties › Headers, `reidm headers`, `GET`/`POST /api/downloads/{id}/headers`. They go to the address's own host alone.
* **A program after each download** (Options › Advanced, off by default): a virus scanner or a script of yours, started without a shell with the file as an argument. When it ends with another code than 0 the download says *Problem reported*, and its archive isn't extracted.
* **Reorder the queue by dragging**: sorted by #, a row dropped between two others goes there. Also `reidm queue order`, and `before`/`after` in the API.
* Each queue has its own colour in the list and the sidebar, with its name on hover, and *Download later* offers the queue chosen last (Add URL, batch, site grabber).
* **Extract** in the *Download complete* window, which stays and says how it goes. With *Extract archives when they finish* on, a split archive is extracted by itself once the last of its volumes is here, whichever that is; before, it was tried with the first, and failed.
* **IPv4 when a server refuses over IPv6**: after a 403 over IPv6 the same is asked once over IPv4, and the download stays there if that works (file hosts tie a link to the address that opened the page). FTP tries a server's next address when one doesn't answer, and works over IPv6.
* **A self-signed certificate can be allowed for an `ftps://` server too.**
* **Files of a torrent that weren't chosen no longer stay behind as empty files** once the torrent is finished and not shared.
* **Only a part of a video**: from one time to another, under a video's address in *Add URL*, or
  `reidm add ADDRESS --from 1:20 --to 3:05`. It may begin some seconds early; *Exactly* (`--exact`) cuts it right
  there, slowly. Needs ffmpeg.
* **Names of videos** (Options › Advanced, `reidm options video_name`): a template such as `{artist} - {title}` for every
  video you give no name yourself, with an example of what comes of it. Also for one download: `--name`.
* **A video's picture alone** (*Its picture only*, `--picture`), and **its chapters as files** in a folder beside it
  (`--chapters`): the tracks of an album in one long video, say.
* **yt-dlp's nightly builds** as a choice (Options › Advanced), for when a site's videos stopped working and the
  newest release doesn't help. Checked against their published checksums like the releases; switched off, the
  release comes back.
* **A file that a site gives only to the browser is downloaded there**: a link given to reIDM by hand is looked at
  first, and where reIDM is refused (403) the browser takes it, and says so.
* **A torrent's info hash alone** counts as its magnet link, in *Add torrent*, *Add URL* and `reidm add`. *Add URL* takes
  magnet links too.

### Fixed
* **Firefox: a link that works only once isn't lost any more** when reIDM can't have it: reIDM looks first, and Firefox's own download is not touched until then (extension 1.16 with reIDM 0.33).
* With torrents switched off in reIDM, the extension leaves magnet links and `.torrent` files to the browser.
* Google Drive's "too many people have downloaded this file" page is no longer saved under the file's name: the download says why.
* An FTP server with an address that is silent is reached through its next one after a quarter of a second, not after the whole wait for the first.
* A dollar sign in a video's title stays one.
* A program that is run after each download isn't run from a folder that downloads are saved to, and a download never takes the place of it, nor of a script it is given.
* **A live stream's recording is never written over.** Pause, a restart, an error or a new speed limit used to begin the same file
  again. What was recorded so far is now put into the download folder as *title (part 1).ts*, and a new speed limit waits.
* **Behind a proxy set in Options**, the video tools are fetched, new versions of reIDM are found and fetched, and `reidm grab` works.
* **A connection that has come nearly to a standstill is replaced**, at most three times in a run: the last piece of a download no
  longer takes minutes. The old one stays when the server refuses a new one.
* **reIDM no longer ends at its start** where the environment variable `OPENSSL_ia32cap` asks for something the processor lacks, nor at
  its first torrent connection on processors whose clock fails a self-test: the C library that did so (AWS-LC) is gone.
* **A finished torrent that isn't shared is let go of**: programs in it start, and 7-Zip can open its archives, while reIDM runs.
* **Several downloads from a server that allows few connections** take turns instead of failing one after another.
* **A right file isn't replaced by a wrong one**: downloaded again and not matching its checksum, the new one is kept beside it as
  *name.wrong-checksum*.
* **The clipboard** is read on one thread of its own: a program that is slow to give out what it copied no longer holds the window up,
  and on Windows two threads can't have it open at once.
* **A list that a site cut short** says how many of its videos came and why, with *Try again*.
* **A damaged ffmpeg** of reIDM's own is fetched again; somebody else's is named in the message.
* Looking a video up no longer waits 20 seconds for each server that a network drops; sizes beside the heights are those of what is
  downloaded, with its sound; a video ends when yt-dlp does, whoever still holds its output.
* The update check works for people who share an address with many (GitHub's 60 questions an hour) and with an old token in the
  environment. Only `REIDM_GH_TOKEN` counts now.
* A page the grabber can't read is an error with its reason, not a page without files.
* The proxy of an environment variable is named when it doesn't answer; on Windows the computer's own proxy setting comes before it.
* A server that gives a file to anything but a browser is asked under reIDM's own name for links from the browser too.
* A 403 of Akamai's is explained as what it is: the file is for browsers only. An unheard-of 4xx in the middle is tried again later.
* *Start at sign-in* and the entry for magnet links survive an update of the package and a move of the program.
* Windows: bringing the window forward no longer presses Alt for every program; the tray's tooltip is set every five seconds at most;
  the policy not to mark downloads is followed; run from inside a ZIP, reIDM doesn't register itself with the browsers.
* The window's preferences are written on a thread, whole or not at all; a list is imported without stopping the window, and one
  larger than 64 MB is refused. A dropped `.url` in UTF-16 is read.
* Trackers in the local network are left out of magnet links. A torrent one piece short after a pause is looked at again.
* aria2's `addTorrent`, `addMetalink` and GET form take base64 without `=` and with `-` and `_`.
* **Alt+click** gives the browser what a plain click would have: in Firefox it did nothing, in Chrome it saved the page before the file.
* What stays with the browser keeps the name and the folder that another extension, or the page, gives it.
* *Download all links* takes thousands of links: they go to reIDM in parts.
* *Never on this site* and *Pause here* hold for links that hide where they come from.
* *Smaller than … KB* also holds where the browser doesn't know the size when a download begins, as in Firefox, and for clicked links.
* Files only the page itself can fetch (Telegram Web, some of WeTransfer's) are left alone. A server's name for a file is read as reIDM
  reads it. Short sounds are among a page's media; an answer in JSON at an address ending in `.mpd` isn't.
* *Restart* of a finished download whose name came from the server left the old file where it was and saved the new one as `name (1)`. It takes the old one's place, as other restarts do.
* A file that a server sends packed with Brotli, though it wasn't asked to, is unpacked, as with gzip.
* Long MP4s joined by ffmpeg 9.1 or later should no longer go silent after some minutes on Apple's players (not tried on one).
* Subtitles fetched alone showed 0 B once they were done.

## 0.32.0

### Added
* **Move downloads to another folder**: right-click › *Move to folder…*, or `reidm move 12 13 --to FOLDER`.
  Finished files move too, never over a file that is there; to another drive they are copied, compared and
  only then deleted where they were. *Stop moving* leaves them. An unfinished download goes to the new folder
  when it is done.
* **Archives with a password**: save the passwords you use (Options › Advanced, or `reidm archive-passwords
  add`) and archives open with the one that fits, encrypted ZIPs too; when none does, Properties asks. Needs
  7-Zip.
* **Extracted archives can go to the Trash** (*… and move them to the Trash afterwards*, off by default): only
  once everything in them came out, all volumes of a split archive with it.
* 7-Zip is also found where PeaZip, or Homebrew on a Mac, puts it.
* **`reidm options`** lists, shows and sets any option from a terminal.
* **Mirrors and Metalink**: give a file's other addresses too (*Add URL › More options*, `--mirror`, or a
  `.meta4`/`.metalink` file dropped on the window), and the next server takes over when one gives up. With a
  checksum it goes on where the other stopped; without one it starts again rather than join two files that
  may differ. aria2's `addMetalink` and further addresses in `addUri` work too.
* **A folder of their own for torrents** (Options › Torrents), and **extra trackers** for torrents whose own
  find nobody. Private torrents are never announced to them.
* **Two torrents added at the same moment could end up as one**: the second took the first one's place in the
  torrent engine, and the first said *Looking for peers* for ever. They are handed over one at a time now.
* **Stop sharing a torrent after some hours**, or once nobody took anything of it for some minutes (Options ›
  Advanced), as well as at its ratio.
* **A switch that turns torrents off** (Options › Torrents): the torrent engine doesn't run, nothing listens or
  is shared, and magnet links are refused with a word of why.
* **Torrents nobody is sharing come from the web** where they name a site that has the files, as every
  Internet Archive torrent does: after a minute without anything, the missing pieces are fetched from there,
  each checked against the torrent.
* **A proxy for some sites only**: *Only for* in Options › Network. Everything else goes directly. A video goes by
  its page's site.
* **"Use the computer's proxy settings" works on Windows and macOS**: only the environment variables were
  read there, and the system's own setting was passed over. On Windows a proxy script (PAC) that the settings
  name is followed too, through Windows itself. Where a script can't be followed, Options and Troubleshooting
  say so and what to do.
* **Debrid-Link accounts**, beside Real-Debrid, AllDebrid, Premiumize and TorBox.
* **A server of your own with a self-signed or expired certificate** can be allowed: the failed download's
  Properties shows the certificate's fingerprint, and allows that one certificate for that one server. A
  different certificate later is refused again. (`reidm certificate` in a terminal.)
* **Pick the sound's language of a dubbed video:** a *Sound* list above the qualities on YouTube, the original first, and a
  *Sound language* for playlists. Before, every dub was the same row, and the original came whichever you took.
* **Subtitles inside the video**, as named tracks, instead of files beside it (Options › Advanced; needs ffmpeg).
* **The video tools and their versions** in Options › Downloads › *Videos* and with `reidm tools`, with **Update now** for when a
  site's videos stop working. Deno and ffmpeg are looked at once a month now, not fetched once and kept for ever; a new
  copy of any tool takes the old one's place only once it runs.
* **Update from the bar that announces a new version:** *Download* fetches the installer, checked against the SHA-256 GitHub gives, and a
  second button opens it. Never by itself; portable copies and other packages are told what to do.
* **Take finished downloads off the list after some days** (Options › Advanced; off). The files stay.
* **The window in 繁體中文**, also for systems set to Hong Kong or Macau.
* **LibreWolf, Waterfox and beta browsers** can start reIDM: the helper is registered with them where they are installed (Linux, macOS).
* **An RPM for Fedora and openSUSE, and a plain archive for every other Linux** with an `install.sh` that needs no administrator
  rights. Each release has `SHA256SUMS`.

### Security
* yt-dlp reads no settings but reIDM's own. **Everyone who downloads videos should update.** (Your own yt-dlp settings for the
  terminal no longer change reIDM's videos.)

### Fixed
* **Torrents don't come back by themselves.** A finished torrent that is still shared, and whose files you deleted or moved, was
  downloaded again in full after a restart, unseen. It now stops sharing. A power cut can no longer leave all torrents failing at each start.
* **Restart never leaves you with less than you had.** The old video is deleted only once the new one is there; a torrent's files
  are checked again and mended instead of deleted.
* **Links that last a minute.** A download the browser sent remembers the link it began with, and gets itself a new address when
  the old one has expired, if the file is still the same.
* **Redirects as in a browser.** The page stays the referrer (another site learns only its origin), a cookie set on the way is sent
  back, and a domain's cookies reach its other machines. Cookies and passwords go nowhere else.
* **"The file changed on the server" on sites with several servers:** *Same file: check and carry on* in the right-click menu
  compares three pieces and goes on, with your word for it.
* **YouTube** videos refused to a signed-in viewer (*The page needs to be reloaded*, *Requested format is not available*, 403) are
  tried once without the sign-in. Videos work behind an antivirus or company network that looks into HTTPS.
* **Windows:** reIDM starts on a computer without Microsoft's C runtime; an update no longer turns *Start with the computer* on
  again; signing out soon after a start is no longer counted as a crash.
* **Mac:** downloads to a network share finish.
* Downloads started together no longer fill the disk: room that a running download still needs isn't there for the next.
* Files that a server sends packed (gzip) are unpacked; a file of unknown size that was cut short is no longer called finished;
  servers that refuse "browsers" are asked under reIDM's own name; a server with too old encryption is named as such.
* The window's button in the taskbar flashes when something in it needs you, and a failure stays until you have seen it. The
  download dialog doesn't take the keyboard while you are writing in the page.
* Smaller: raising a speed limit takes effect at once; `FileName = "x"` in a server's answer is read; lists saved as UTF-16 (Notepad,
  PowerShell) can be imported; *Remove and delete* of a torrent takes the files that weren't chosen too; ffmpeg no longer crashes when
  Vivaldi started reIDM; the video button no longer blurs the video behind it.
* Quitting always saves the list first; now and then it ended with an error instead, and counted as a crash.

## 0.31.0

**If you use 0.24.0 or older, update now:** a right-click on a download froze the window for good, and
in 0.24 the web view (`reidm ui`) did nothing.

### Security

* **Other users of a shared computer could take reIDM's API token** from the web view's page, and with
  it do everything the window can. `reidm ui` now opens an address that lets one browser tab in, once.
* **Browser extension: a page could use it to make requests as you**, with all your cookies, or keep it
  busy so that every download waited. Other sites also saw the full address of the page a link was on.
* The token and your downloads' cookies went through `HTTP_PROXY` when one was set.
* Refreshing a download's address sent the old site's cookies and sign-in to the new one. A redirect
  from https to http on the same port repeated a sign-in in the open.
* A hostile mirror of an AI model hub could write files outside the model's folder.
* Exported lists leave out the passwords in addresses (`reidm export --with-passwords` keeps them).

### Added

* **Downloads carry on after a restart**, an update or a crash, and **a failed one is tried again by
  itself** when the reason may pass. Both can be turned off in Options › Advanced.
* **Paste a video's page and get the video**: YouTube, Vimeo, TikTok, Instagram, Facebook, X, Reddit,
  Twitch, SoundCloud and more. The video button works on every site yt-dlp knows; it can be closed,
  kept off a site or made small. Quality, codec and container by default; titles, chapters and covers.
* **Play a film or song while it downloads**, in your own player.
* **Rules by site and file name** for the folder and queue (Options › Folders, `reidm rule`).
* **Back up and restore** the list, options, queues, rules, feeds and unfinished data in one file.
* **Magnet links, `.torrent` files and `reidm://` links open in reIDM** from any program, if you want.
* **Pasted links to shared files** on Google Drive, Dropbox, SharePoint and GitHub get the file.
* **Site logins** for servers that ask for a name and password (Options › Network, `reidm sign-in`).
* A YouTube channel or playlist as a feed. *Download the selected links* in the browser, and a choice of
  folder and queue there. An option to take only what you Alt+click.
* The extension's popup says which rule left a download to the browser.
* *Copy file*; open a file when it finishes, by type; recent folders; free space before a download starts;
  columns for folder, dates, time and speed; progress in the title, on the taskbar and in the dock;
  ranges and a filter in long lists of files.
* Theme *Like the system*, *Size of everything in the window*, a plain tray icon, *File missing* for a
  finished file that has gone, the server's date for files, and a switch for the update check.
* A new README, [common questions](docs/FAQ.md) and [how to contribute](CONTRIBUTING.md).

### Changed

* **A download is written on the drive it is for**, not on the system's drive first and copied at the end.
* Errors say what happened and what to do, without the address.
* reIDM trusts the certificates installed on the computer, so HTTPS works where an antivirus or a company
  checks it.
* *Remove from list* says how much of an unfinished download will be deleted, and asks.

### Fixed

* **A right-click froze the window.** It opens the menu, anywhere on a row.
* **Names in Chinese, Japanese, Korean, Thai, Arabic, Hindi or Sinhala, and most of the Vietnamese window,
  showed as boxes.**
* **Two versions of a file could be joined** when a server ignored which one was asked for.
* **An address already in the list** was "already downloaded" though its file had changed.
* A web page could be taken in place of the file, and the browser's real download cancelled. In Firefox a
  download reIDM didn't take was lost.
* FTP over several connections could finish a file with zeros in it, or try for ever.
* Removing an unfinished download could delete another program's file of that name.
* A server "too busy" for a moment could fail a download, or hold its site to one connection for two weeks.
* Picked qualities of HLS videos came without sound, and of DASH videos as a small XML file.
* Torrents nobody shares held up all other downloads. On Windows, torrents stopped finding peers.
* A feed that was empty when added never downloaded its first entry.
* The window forgot its size, place and column widths, opened twice, and on Wayland couldn't be closed.
* Many smaller ones: see the [development log](docs/DEVLOG.md).

## 0.30.1

### Security

* **Files extracted from a downloaded archive keep the "from the internet" mark**, so Windows and
  macOS warn before running a program that came out of one, as they do for the archive.
* **7z and RAR archives are held to the drive's free space**, as ZIP and tar were: by what they say
  they hold before extracting, and by what really comes out while extracting.
* **Remote control: wrong passwords are counted before they are checked.** Guesses sent all at once
  could all be tried, past the limit of five a minute.
* **`ftp://` addresses with a line break in them are refused.** One could send the server commands
  of the link's choosing.
* **A shared drive's Trash is used only when it is your own folder**, not one another user made
  there.
* What yt-dlp, debrid services and Hugging Face answer is read only up to a limit.

### Fixed

* Lowering a running download's connections could end it as failed, with nothing wrong with it,
  when the other connections finished at that moment.
* An imported list can no longer ask for any number of connections, nor name a folder as a
  download's finished file (removing it with its files would have moved the folder to the Trash).
* The watched folder looks at a `.torrent` file's size before reading it.
* An archive being extracted when reIDM closed stayed "extracting" for ever; it can be extracted
  again.
* **Windows**: the browsers' connection to reIDM is set up without `reg.exe`, which managed PCs
  often block. Paths with accented letters are read right; before, another download manager's
  registration at such a path could be taken for nobody's and replaced.

## 0.30.0

### Added

* **Awesome Downloader 0.2's extension**: reIDM answers its new `getPreferences` and
  `setPreferences` (where a website's own downloads go: reIDM, the browser, or ask), and keeps the
  choice. Before, each browser download began with a failed call to reIDM.
* `docs/reviews/2026-12/other-download-managers.md` compares reIDM again with Prism 1.4.2, Mister
  0.6.1 and Awesome Downloader 0.2.2.

## 0.29.0

### Added

* **Keep download statistics** switch (Options › Advanced). Off, the statistics are deleted and
  none are kept; the data quota counts from when reIDM started.
* **Drawing without the graphics card on Linux** (Options › General, or `reidm-gui --software`):
  Mesa's software renderer, for drivers that draw the window wrong or not at all.
* **⌘W on macOS** closes the dialog on top, or with none open the window, into the menu bar.
* **AppStream metadata** for software centres and Flathub (`in.zektopic.reidm`), installed by the
  `.deb`.

## 0.28.0

### Added

* **Browser extension 1.10**:
  * *Pause here until the browser closes*, in the popup.
  * *Take magnet links*, in Options, to leave every magnet link to another program.
  * It runs in Chrome and Edge 109 and Firefox ESR 115, the last versions on Windows 7 and 8.
    Not tried on them: it uses nothing newer, and on Firefox before 128 the page hook steps aside
    for what `webRequest` sees.

## 0.27.0

### Added

* **Video only** (the picture without sound), **Subtitles only**, and **Save as MKV** in *Add
  YouTube playlist*; `container` and `subtitles_only` in the API's `media`.
* **Playlists: a Subtitles row** (languages for every video) and **Name files** — a template with
  `{n}`, `{title}`, `{channel}`, `{date}` and `{id}`.
* **A cookies file for video sites** (Options › Advanced), for videos added without the browser's
  cookies; yt-dlp gets a private copy, never the file itself.
* **A size for streams that only give their bitrate**, from the bitrate and length, so the time
  left shows from the start.

## 0.26.0

### Added

* **A running download's connections changed at once**: Properties › *Connections*. More are
  opened straight away; those over a lower number stop where they are and hand their part to the
  others. API: `POST /api/downloads/{id}/connections`.
* **Time taken and average speed** of a finished download, in Properties and *Download complete*
  (downloading time only, not paused or queued time).
* **Deleted files go to the Trash** (the Recycle Bin on Windows), with *Delete for good, not to the
  Trash* in the Remove dialog. A file that can't go to the Trash is left where it is.
* **The whole list in one file**: File › *Export the whole list (.json)* and *Import a list…*,
  `reidm export --full` and `reidm import`. Finished downloads whose files are there come back
  finished; the others come back paused; ones already listed are left alone. No cookies or
  passwords are written.
* **Drag downloads onto a queue** in the sidebar.
* **Speeds in bits per second** (Options › General).
* **A switch for marking downloads as from the internet** (Options › Advanced; on by default).

### Changed

* *Watch the clipboard* no longer offers a link that is already in the list.
* `purge` (API, `DELETE …?purge=true`, the bulk action) moves files to the Trash instead of
  deleting them; `purge-for-good` (`for_good=true`) deletes them.

## 0.25.0

### Added

* **A torrent's files chosen again after adding it**: tick or untick them in Properties (or
  right-click › *Choose files…*) and *Apply*. A file ticked later is downloaded even once the
  torrent has finished; one unticked stops and keeps what it has. API:
  `POST /api/downloads/{id}/files`.
* **A watched folder for `.torrent` files** (Options › Torrents): each one put there is added and
  starts, then renamed `….torrent.added`.
* **Several `.torrent` files at once**: *Browse .torrent…* takes several, and dropping several on
  the window no longer opens only the first; *Add torrent* offers them one after another.
* **Files to leave out** (Options › Torrents): names such as `*.nfo` or `sample*` come unticked in
  *Add torrent* and aren't downloaded from torrents added without choosing — from feeds, the
  watched folder, the browser or *Download all*.
* **A magnet link's own peers** (`x.pe`) are tried first, and *Add torrent* takes peers to try
  first by address (`192.168.1.20:6881`).

### Fixed

* A remote-control test could fail on a busy machine: its unoptimised password hashing outlasted
  the one-minute window the sign-in throttle counts guesses in. The hashing is now optimised in
  test builds too.

## 0.24.0

### Added

* **reIDM on a phone's home screen.** The remote-control page has a web-app manifest and icon:
  *Add to Home screen* on Android or iPhone gives reIDM its own icon, opening without the browser's
  bars. (There is no separate phone app: the phone controls the reIDM on your computer or server.)
* **Ready for the browser stores**: [docs/STORES.md](docs/STORES.md) has the listing text, every
  permission's justification, the privacy answers, the steps for the Chrome Web Store, Edge and
  Firefox Add-ons, and where to add the store's extension ID; [docs/PRIVACY.md](docs/PRIVACY.md) is
  the privacy policy they ask for. Publishing needs the project's own developer accounts.
* **Windows 7 and 8, experimental**: `.github/workflows/win7.yml` builds the service and command
  line with Rust's `x86_64-win7-windows-msvc` target (the window doesn't build for it yet); see
  BUILDING.md. Not tested on Windows 7, not in releases.

### Security

* Updated three libraries with published security advisories: **zip** 9 (unpacking downloaded
  archives), **rustls** 0.23.49 (every encrypted connection) and **cookie** 0.18.4.
* Hardening: video look-ups and downloads take only `http`/`https` addresses; the cookie file
  handed to yt-dlp drops cookies with line breaks or NUL characters; a torrent's recorded file
  paths that would lead outside its folder are ignored when its files are deleted or marked as
  from the internet; the API token file is always created private, even over a stale temporary
  file; the API and web view send `X-Content-Type-Options: nosniff`, and the web view
  `Referrer-Policy: no-referrer`; `reidm` opens only web addresses in the browser, and the window signals
  only numeric process IDs. A file name of dots and spaces becomes `download`.
* `SECURITY.md`: how to report a vulnerability privately. The release workflow writes to the
  repository only in its final publishing job.

## 0.23.0

### Added

* **The window in 13 languages**: English, Czech, German, Spanish, French, Indonesian, Italian,
  Japanese, Brazilian Portuguese, Russian, Turkish, Vietnamese and Simplified Chinese — the
  system's language, or View › Language. The menus, toolbar, sidebar, columns, statuses, the
  right-click menu, the status bar and the common buttons are translated; dialogs' longer
  explanations are still in English. Japanese and Chinese use the system's CJK font (Noto Sans CJK on
  Linux, Yu Gothic or Microsoft YaHei on Windows, Hiragino or PingFang on macOS). Arabic and Persian
  aren't offered: the window's toolkit can't yet shape Arabic script or lay out right-to-left text.

### Fixed

* The toolbar's search box gives way when the tools need the room (longer labels in other
  languages ran under it).

## 0.22.0

### Added

* **FTP over several connections.** An FTP or FTPS file of 1 MiB or more downloads over as many
  connections as a web download (Options › Connections), each a session of its own fetching one
  range (`REST` at its start); a range whose connection breaks is taken up again in the same run.
  A server that lets in fewer sessions gets the rest of the ranges through those, and its limit is
  remembered, as for web servers. A server without `REST` gets one plain connection.

### Fixed

* Resuming an FTP download from a server that can't restart a transfer part way failed instead of
  starting again from the beginning: whether the server takes `REST` is now asked outright.

## 0.21.0

### Added

* **Statistics** (Tasks › Statistics…, `reidm stats`, `GET /api/stats`): what was downloaded today,
  this month and in all, a bar a day for the last 30 days, and the sites most downloaded from.
  Counted as bytes arrive, for every kind of download.
* **A data quota** (Options › Advanced, `reidm quota 5G [--per month]`): once that much was
  downloaded today or this month, downloads wait, and carry on by themselves the next day or month,
  or when the quota is raised.
* **Wait while the connection is metered** (Options › Advanced, `reidm metered on`): on a phone's
  hotspot or a capped plan, as Windows or NetworkManager on Linux marks it, downloads wait and carry
  on by themselves on another connection. A bar across the window says why they wait.
* **Which sites the browser's sign-in cookies are for** (Options › Advanced, `reidm cookies only
  example.com`): every site (as before), only some, every site but some, or none. A download from
  another site arrives without the browser's cookies, from any extension, aria2 or the picker.

## 0.20.0

### Added

* **Mini window** (View › Mini window): a small window, always on top, with the download speed and
  what is downloading, each with its progress; *Open* brings back the main window.
* **Each download's speed graph** in its Properties: the last five minutes, with the peak.
* **Columns your way** (View › Columns…): show or hide any column but File Name, and put them in
  any order.
* **Sidebar sections** (View › Sidebar): hide the categories, the queues or the grabber, or the
  whole sidebar.
* **Accent colour and sounds** (View › Colours and sounds…): seven accents or any colour —
  adjusted just enough to stay readable in both themes — and a sound when a download finishes or
  fails: reIDM's chime or a sound file of yours, played by the system's own player.

### Fixed

* A torrent's upload rate in the list showed a box for its arrow (the window's font has none): it
  now reads "up …".

## 0.19.0

### Added

* **Debrid accounts**: Real-Debrid, AllDebrid, Premiumize and TorBox. A link of a file host the
  account supports (1fichier, Rapidgator and hundreds more) downloads at full speed through your
  own account: each time such a download starts or resumes, the account gives a direct link on its
  servers, which reIDM fetches over many connections; the list keeps the host's link, so a
  download resumed tomorrow gets a fresh one. Tasks › *Debrid accounts…* (also in Options),
  `reidm debrid set|on|off|remove|check|test`, `GET /api/debrid`, `POST /api/debrid/check`,
  `POST /api/debrid/unrestrict` and the `debrid` setting. Tokens are kept in the settings file
  (readable by you only) and never sent back by the API or shown in the window.

## 0.18.0

### Added

* **Image galleries.** A gallery's, album's or profile's page on Imgur, Reddit, Pixiv, DeviantArt,
  Flickr, Tumblr and the many other sites [gallery-dl](https://github.com/mikf/gallery-dl) knows
  becomes a list of its files — all ticked, untick what you don't want — each then an ordinary
  download (many connections, resumable, in the list) into `Images/<site>/<gallery>/`. Videos in a
  gallery go through yt-dlp. Tasks › *Add image gallery…*, `reidm gallery URL [--list] [--only
  1,3-9]`, the MCP tool `add_gallery`, and `POST /api/galleries`. reIDM fetches gallery-dl's own
  standalone build on first use (Windows, Linux x64, macOS), checks it against the SHA-256 GitHub
  records for the file, and looks for a newer one once a day; elsewhere it uses the gallery-dl on
  the `PATH`.

## 0.17.0

### Added

* **RSS and Atom feeds.** reIDM watches a feed (a podcast, a release page, a torrent site's feed)
  and downloads each new entry whose title matches — every word of *Titles with* (`a|b` for
  either), none of *But not* — into a queue, *Download Later*, or started at once. The first check
  only remembers what is already there, unless asked to take it. Tasks › *RSS feeds…* (with
  *Preview*, which ticks what the filter takes), `reidm feed add|set|remove|check|preview`, and
  `GET /api/feeds`, `POST /api/feeds/{id}/check`, `POST /api/feeds/preview` and the `feeds` setting.
  An entry's enclosure, magnet link or media link is preferred to its page; magnet and `.torrent`
  links become torrents.

## 0.16.0

### Added

* **Queues of your own**, besides *Download Later*: each with its own schedule (start and stop
  times, days), a speed limit its running downloads share, and how many of them run at once.
  Make them in *Queues and schedules…* (the sidebar, Tasks or the toolbar's Scheduler), add into
  one with *Download later…*, move downloads between them with a right-click; each has its own
  entry in the sidebar. A deleted queue's downloads move to *Download Later*. From the command
  line: `reidm queue new|set|delete|move|start|stop` and `reidm add --queue NAME`; for AI agents,
  `add_download`'s `queue`; in the API, `GET /api/queues`, `POST /api/queues/{id}/start|stop`,
  `POST /api/downloads/{id}/queue` and `queue` when adding.

### Fixed

* Two tests that failed now and then on CI: the test server held a connection slot for 50 ms after
  a response was sent in full (the connection-limit test), and the torrent restart test read the
  list before the finished path was saved.

## 0.15.0

### Added

* **Remote control from a phone** or another computer on the local network: sign in with a
  password at `http://<this computer>:61080/` and add links (web, FTP, magnet), watch the list,
  pause, resume and remove downloads. Off by default: Options › Advanced and Help › Browser
  integration, or `reidm remote password` and `reidm remote on`. It answers local-network
  addresses only (private, link-local, Tailscale), keeps the password only as a salted PBKDF2
  hash, makes a guesser wait, and can't open or delete files, change settings or stop reIDM.
* **reIDM on a server, and in Docker**: `packaging/docker/Dockerfile` builds the service alone,
  with ffmpeg, as an unprivileged user, downloading into `/downloads`; `REIDM_REMOTE`,
  `REIDM_REMOTE_PORT` and `REIDM_REMOTE_PASSWORD` set remote control at start-up. See
  [docs/SERVER.md](docs/SERVER.md).

## 0.14.0

### Added

* **AI models from Hugging Face.** Tasks › *Add AI model…*, `reidm model <org/name>`, the MCP tool
  `add_model` or `POST /api/models/huggingface`: a model by name or link, with reIDM's pick — one
  GGUF quantization (Q4_K_M first), or the weights in one format (safetensors first) with the
  configuration and tokenizer — or the files you tick or name with patterns. Each file is an
  ordinary download over many connections, into `Models/<org>/<name>/` (or LM Studio's model
  folder), checked against the SHA-256 the Hub publishes. Gated models use `HF_TOKEN`; mirrors
  (hf-mirror.com) via `--endpoint` or `HF_ENDPOINT`.
* **Portable mode.** A file named `portable` beside reIDM's programs makes that copy keep its list,
  settings and downloads in its own folder (`data/`, `Downloads/`) and register nothing with the
  computer (no start at login, no browser helpers), for a USB stick. Releases include
  `reIDM-<version>-windows-x64-portable.zip`.

## 0.13.0

### Added

* **FTP and FTPS.** `ftp://` and `ftps://` addresses download like any other — from Add URL, the
  browser (Prism's and Mister's extensions send them too), aria2 RPC, the command line or an AI
  agent — over one connection, resumed with `REST` where they stopped. The server's size and date
  are recorded and checked on every resume, so a file that changed is never continued onto the
  old one. The address's user name and password sign in; without them, `anonymous`. `ftps://` is
  explicit FTPS (`AUTH TLS`), checked against the usual certificate roots. Taken from the browser,
  an FTP address is checked first (signing in and asking its size), as an HTTP one is.
* **Archives are extracted** into a folder beside them, named after them; the archive is kept.
  Options › Advanced › *Extract archives when they finish* (off by default), or *Extract* in a
  finished archive's Properties, or `reidm extract <id>`. ZIP and tar.gz by reIDM itself; 7z, RAR
  and other formats with 7-Zip when it is installed. Nothing lands outside the folder (`..`,
  absolute paths and links are skipped), and what an archive holds is checked against the free
  space first. Split archives are extracted from their first volume.

## 0.12.0

### Added

* **reIDM remembers how many connections each server allows.** When a server refuses extra
  connections (429 or 503), the next download from it opens only as many as worked, instead of
  being refused all over again. Kept two weeks; `reidm hosts` lists what was learnt and
  `reidm hosts forget <host>` forgets it.
* **Subtitles and SponsorBlock for videos** (Options › Advanced): subtitles in the languages you
  list (`en, de`) saved beside each video, optionally the site's automatic ones too; sponsor
  segments cut out of YouTube videos (needs ffmpeg). Both off by default.
* **FLAC** as a sound-only format, in the playlist window and for other extensions' menus.
* **Mister Download Manager's quality menu**: its extension's button over a video now lists the
  qualities reIDM's yt-dlp finds, and downloads the one picked. Look-ups run in the service
  (`/api/media/lookup`), two at a time, kept ten minutes.

## 0.11.0

### Added

* **reIDM for AI agents.** `reidm mcp` is a Model Context Protocol server: Claude, Cursor, VS Code
  and other agents add downloads (files, video pages, magnet links), follow them, wait until they
  finish, pause, resume and remove them (their files kept) and set the speed limit. It starts
  reIDM's service when needed. `claude mcp add reidm -- reidm mcp`; see
  [docs/AI_AGENTS.md](docs/AI_AGENTS.md).

### Changed

* The command line's log lines go to standard error, never standard output.

## 0.10.0

### Added

* **aria2 RPC.** Options › Advanced › *Answer aria2 RPC calls* (off by default), or `reidm aria2 on`:
  reIDM answers aria2's JSON-RPC on `http://127.0.0.1:6800/jsonrpc`, over HTTP and WebSocket, so
  AriaNg, browser add-ons made for aria2, NAS tools and scripts send their downloads to reIDM —
  give them reIDM's address and secret instead of aria2's. The methods of aria2's manual are
  answered (adding by address or `.torrent`, status, pause, resume, remove, the lists, global and
  per-download speed limits, `system.multicall`) with the WebSocket notifications. Every call needs
  the secret, made when it is first turned on; browser add-ons may call it, web pages only when
  *Let web pages use aria2 RPC* is on (AriaNg in a tab).
* **Click'n'Load.** Options › Advanced › *Answer Click'n'Load* (off by default), or
  `reidm click-n-load on`: link sites' Click'n'Load buttons send their links to reIDM on port
  9666, plain or encrypted. Since any web page can do this, the links only ever wait in *Links
  from the browser* for you to pick.
* `reidm aria2 [on|off|new-secret]`, `reidm click-n-load [on|off]`; Help › Browser integration
  shows the aria2 address and secret with *Copy* buttons; `/api/status` reports both listeners,
  and a port another program holds is said there instead of failing.

## 0.9.0

### Added

* **Other download managers' browser extensions work with reIDM.** Prism's, Mister Download
  Manager's and Awesome Downloader's extensions hand their downloads to reIDM where their own app
  isn't installed — nothing to change in the browser. reIDM registers its helper under each app's
  native-messaging host name at every start, and leaves alone any working registration of the
  app itself (for the user or for every user, and in the Windows registry's HKCU and HKLM, both
  views). Downloads taken from the browser are tried with its cookies first and stay with the
  browser if reIDM can't take them within the few seconds the extension waits. Prism's video
  button lists the video's qualities from reIDM's yt-dlp; Awesome Downloader's YouTube choices are
  downloaded through yt-dlp by the same format numbers; Mister's popup settings are kept. Options ›
  Advanced › *Take downloads from other managers' extensions* (on by default) turns it off and
  removes reIDM's registrations. Tested in Chromium with the three real extensions (25 checks).
* **Links from the browser**: a page's links that another extension sends (*Download all links*,
  a selection's) wait in this new window, files ticked, until you choose Download, Download later
  or Dismiss. Nothing is downloaded before; their cookies stay in the service.
* `reidm install-host --dir <folder>` registers every host into one folder, for a browser profile
  reIDM doesn't know.
* API: `/api/offers` (list, add, take, dismiss), `/api/window/show`, `show` and `offers` in
  `/api/status`, `other_extensions` in the settings, `within_ms` on `/ext/add`.
* A review of Prism, Mister Download Manager and Awesome Downloader next to reIDM, with what to port
  next: [docs/reviews/2026-12/other-download-managers.md](docs/reviews/2026-12/other-download-managers.md).

### Fixed

* **Videos from a page's stream** are fetched with the page as Referer: yt-dlp was sent none, and
  many sites refuse a stream's pieces without it.

## 0.8.0

### Changed

* **The browser-extension compatibility layer for another download manager is gone.** reIDM ships
  only its own extension. Removed with it: the reverse-engineering reference material, the
  WebSocket server on ports 1001/61001, `.ef2` list import/export, the official-extension patcher,
  and the native hosts that existed only for that extension. Plain URL-list import/export and
  reIDM's own extension are unaffected; the project is Zektopic's alone.

### Fixed

* **Torrents** no longer exceed their share of the speed limit: the engine's limiter was rebuilt
  with a fresh burst every 500 ms. Removing a finished torrent after a restart now deletes its
  files, a torrent added again while its old copy is still being removed waits for it, and two
  adds of one torrent can no longer both take it. A failed engine add keeps its real reason unless
  a file really already exists.
* **The window survives a quick Quit and reopen** — a new service waits briefly for the old one's
  lock — and tells Windows users to use Task Manager rather than `pkill`. Large bulk actions
  (restart, remove, purge) are no longer cut off at ten seconds.
* **`reidm get`** locks its temporary state and keys it by the requested file name, so two runs
  cannot overwrite each other or resume into the wrong file.
* **Extension privacy:** the resource grabber's cookies follow its source window after that tab
  has been closed, so an incognito grab never reads the normal profile's cookies.
* **Extension reliability:** the download dialog's timeout starts when a request is shown, not
  when it was queued; a stale "connected" status is corrected after a browser restart; capture
  sends the clicked frame as the referrer; a failed manifest fetch is retried after 30 seconds and
  an in-page navigation clears that tab's media cache; the shadow-root video lookup runs only when
  the picker asks, so pages without a video stay cheap.

### Extension 1.9.1

* The video button and its picker find videos inside open shadow roots, and the browser checks now
  drive the whole visible flow — the button appears over the video, lists what the page plays, and
  hands it to reIDM (109 checks, with a web-component player and a YouTube-shaped page).

## 0.7.1-rc4

### Extension 1.9.0

* **The *Download with reIDM* button now finds videos inside web components.** A player that keeps
  its `<video>` in an open shadow root was invisible to the page scan and to the quality picker;
  both now look inside open shadow roots (a closed one cannot be reached by any extension). The
  browser suite now checks the whole button flow — it appears over the video, the picker lists
  what the page is playing, the dialog asks, and reIDM receives the file — including a shadow-root
  player.

## 0.7.1-rc3

### Fixed

* **A magnet link no longer fails after two minutes while peers are still answering.** Its files
  and sizes come from another peer, which a quiet swarm can take minutes to provide; reIDM gave
  that the same two-minute limit as an engine call and marked the download *Failed* (a real
  report: a magnet failed after exactly 120 s). It now waits up to 30 minutes and says *Asking
  peers for the torrent…* meanwhile; if it gives up, the error explains that nobody may be
  sharing it or that a firewall or VPN may block torrent traffic, and that *Resume* keeps looking.
  Pause and Remove act at once throughout. The service's log now includes the torrent engine's
  warnings.

## 0.7.1-rc2

### Fixed

* **After updating, the window could say "the service answered 405" and show no list.** A background
  service from the previous reIDM was still running (closing the window does not stop it) and the
  new window used it. The window now checks the service's version, stops an older one — its
  downloads carry on from the list on disk — and starts its own; if it cannot, it says in plain
  words which process to quit.

## 0.7.1-rc

### New

* **Simpler Options.** Five plain tabs — General, Folders, Downloads, Network, Torrents — with a
  line under each option saying what it does. Everything else is behind **Advanced settings**: a
  table of each setting, its unit and a *Default* button.
* **Performance: Light, Balanced or Maximum.** One choice sets connections, downloads at once, the
  disk-write buffer and torrent peers together — Light for an old laptop, Maximum for a desktop on
  a fast line. Changing any of them by hand makes it *Custom*.
* **A notification-area icon.** Closing the window keeps reIDM running there; its menu adds a link,
  pauses or resumes everything, switches the speed limiter, or quits. (On Linux it needs a desktop
  that shows tray icons; without one, closing works as before.)
* **When done: exit, sleep, hibernate or shut down** once the downloads finish, after a one-minute
  countdown you can cancel. Chosen per session, never remembered — so nobody's computer shuts down
  unexpectedly next week. Also `reidm when-done`.
* **Keeps the computer awake** while downloads run (on by default), and lets it sleep again 30 s
  after the last one.
* **Never fills the disk.** A download pauses, keeping everything, before a drive would drop below
  200 MiB free, and carries on by itself when there is room. A paused one says how much more free
  space it needs, and the status bar shows free space.
* **Proxy:** the system's (default), none, or an HTTP, HTTPS or SOCKS5 proxy with user name,
  password (never shown again) and exceptions. Videos use it too; torrents through SOCKS5 if asked.
* **Queue order:** move downloads to the top, up, down or to the bottom (right-click, Ctrl+↑/↓);
  the queue starts them in that order. An optional *#* column shows it.
* **Checksums:** give a download its published MD5, SHA-1, SHA-256 or SHA-512 (Add URL › More
  options, or `reidm add --checksum sha256:…`); a mismatch is reported and the file kept.
  Properties › *Integrity* works out a finished file's checksum.
* **Notifications** when a download finishes or fails — or the *Download complete* window, or
  nothing. Where the system has notifications switched off, the window shows instead.
* **Drag and drop** a `.torrent`, a `.txt` or IDM `.ef2` list, or a link onto the window.
* **Watch the clipboard** for download links (off by default): a copied link to a file, or a
  magnet link, offers *Download / Later / Dismiss*, once.
* **Start reIDM when you sign in** (Options › General).
* **Settable retries and time limits** (Advanced): retries per connection (0 = for ever), the wait
  between them, how long a silent connection or server is given.
* **Screen readers** can read the window; every colour meets WCAG AA contrast in both themes; text
  is at least 12 points; the list works from the keyboard (arrows, Page Up/Down, Home/End, Shift to
  select, Space, F2 for Properties, Esc to close a dialog).
* A short **welcome** on the first run: where downloads go, and connecting the browser.

### Fixed

* **A download could be left with a hole in it after a crash, power cut or full disk**: progress
  was counted before it reached the disk. It is now recorded only once it is safely written.
* **The download list survives a crash or power cut**: it is written safely, the previous copy is
  kept as `downloads.json.bak`, and a damaged list is recovered from it instead of stopping reIDM.
* **A finished download never replaces a file that is already there**: it is saved as
  `name (1).ext`.
* Pause works straight away even when the server has stopped answering, and on downloads waiting
  in the queue; Resume pressed while a download is stopping is no longer lost.
* Downloads on a flaky connection keep their connections and finish, instead of dropping to one
  connection and failing.
* Re-adding a link whose finished file was deleted downloads it again; re-adding a stopped link
  uses the browser's fresh cookies.
* Changing the temporary folder no longer restarts unfinished downloads from nothing.
* More changed files are noticed instead of being joined to the old version: a server that drops
  byte ranges, a file that got shorter, or a new modification date.
* A batch pattern with a huge range is refused at once instead of freezing the window.
* The scheduler no longer starts or stops the queue twice when the clocks go back.
* **Torrents of several files were put straight into the download folder** — every file loose in
  *Compressed*, *Video*… — instead of a folder named after the torrent, and a file already there
  with the same name was overwritten. A torrent now gets a folder of its own, and a new torrent never
  writes over a file that is already there: if the name is taken it goes into `Name (1)/`, or a
  single file into a folder beside it. Torrents begun by 0.7.0 carry on where their files are.
* **A video could be reported finished with a hole in it** when yt-dlp couldn't fetch one piece. It
  now stops instead, and carries on by itself when YouTube's addresses expire partway (after about
  six hours) or the connection drops.
* The same torrent can't be added twice, whether its magnet link gives the hash in hex or base32 or
  it comes as a `.torrent` from another site. *Start again* on a torrent waits for its old files to
  be removed first, and says so if they are still being removed after 30 s instead of waiting for
  ever. Starting, pausing, stopping or removing a torrent that the torrent engine does not answer
  fails with an explanation after two minutes instead of keeping the download's slot for ever.
* A video whose title isn't UTF-8 could hang; `reidm update-check` crashed.
* A partially unpacked ffmpeg was taken for installed.
* The site grabber's *include* filter keeps links containing any one of the patterns, as documented
  (it required all of them).

### The window and the service

* **The window and the service no longer freeze** during a long download or a large batch: waits
  that used to have no limit now time out, Pause takes effect at once, and the service no longer
  reads the download folder while it holds the list.
* **Very long lists work**: the window no longer stops with "Service unavailable" past about 7,000
  downloads, and it fetches only what changed — nothing at all while the list is idle. Idle CPU
  drops from about 20% of a core to near zero (measured with 5,000 downloads; 50,000 load fine).
* The window never freezes on a click: commands run in the background, actions on many downloads
  are a single request, and it opens at once while the background service starts.
* After the background service restarts, the window carries on instead of failing every command.
* Options never resets your folders or torrent settings: Save sends only what you changed, and waits
  until the current settings have loaded. *Downloads at the same time* goes up to 64.
* Restart, Remove completed and deleting files ask first. Closing the window the first time explains
  that downloads continue, with *Quit reIDM completely* (also in the File menu).
* Only one service runs per data folder, and it stops with a clear message if its ports are taken.
  Quitting saves the list first. Problems with the list's storage show as a banner.
* Adding a playlist or a large batch no longer stalls on a slow or synced download folder
  (OneDrive, iCloud, a network share): names are checked before the service takes the list's lock.
  A torrent's folder is chosen the same way.
* A finished download being copied to another drive says *moving the finished file to the download
  folder* instead of sitting at 100% with no explanation.
* Properties no longer re-copies the whole download — its segments, a torrent's hundreds of files —
  on every frame, so it stays smooth while it is open.
* API: `GET /api/downloads/rows` (rows and deltas), `GET /api/downloads/{id}`,
  `POST /api/downloads/bulk`, `POST /api/shutdown`; `ETag`/`304` on `GET /api/downloads`;
  `warnings` in `/api/status`; `404` for unknown downloads.
* CLI: `reidm list` shows the live list in numeric order; `reidm get` resumes when run again; rates
  accept `MiB` and bits (`8Mbps`).

### Security

* The IDM-extension socket (port 1001/61001) can no longer pause, remove or delete downloads — any
  program on the computer could. The official extension never used those messages; `reidm pause`,
  `resume` and `rm` now use the token-protected API and report unknown downloads.
* The extension endpoints check the `Host` header (DNS rebinding), request sizes are limited per
  endpoint with a clear message, and a web page can no longer make the window show the extension
  as connected. The native-messaging host relays only for IDM's own extension.
* Pages can no longer detect the extension through `inject.js`, use its privileged messages, or
  plant fake formats in the video picker.

### Extension 1.8.0

* **Firefox 128 and later is supported.** The same extension, built for Firefox: an event-page
  background (Firefox has no MV3 service workers), its own promise/callback bridge, and the page
  hook registered in the page's own world. Clicked links, the right-click menu, the video picker,
  playlists and the resource grabber work as in Chromium. A download Firefox starts by itself is
  paused as soon as it is seen and offered; if you decline, Firefox carries on. A very small file
  may finish before the pause lands and then stays with Firefox. reIDM's native host admits the
  Firefox extension (`reidm@zektopic.in`), so it can start the service too.
* The console error **"Unsafe attempt to load URL …/inject.js"** seen with extension 1.5 and
  earlier is gone: the page hook is registered by the worker, not added as a script tag.
* The resource grabber's filter buttons and the video button are built from elements instead of
  HTML strings (Firefox's add-on linter flags the latter).
* While reIDM waits for a new address (*Refresh download address*), a link the browser hands over
  asks **"Use this link to refresh *name*?"** — Refresh, New download or Cancel — instead of looking
  like a new download; the result is announced by the download's name.
* A hand-off that reIDM is slow to answer is retried with the same request id, so it can never be
  added twice.
* A YouTube quality without sound is joined with sound in its own container (a WebM stays a WebM),
  and a "stable volume" audio track is downloaded as that track.
* **A download held while the dialog was open could be lost** if the dialog closed early or the
  extension restarted. The browser now always gets it back.
* **On live streams the extension re-fetched the playlist in a loop**, thousands of times a second.
* The popup's YouTube *best quality* row did nothing; *Download selected* with several items stopped
  after the first.
* On YouTube, after moving to another video, the picker offered the previous video's qualities and
  title.
* Incognito downloads went without cookies, and the menus, popup and grabber used the normal
  profile's cookies. Each now uses its own window's cookies, and nothing works in incognito unless
  allowed.
* Enter on a focused Cancel or *Download later* started the download.
* Several downloads at once share one *Download file info* dialog ("2 more waiting", *Start all*).
  After a refusal it says the browser has the download.
* Programs a page starts always ask first. Downloads the browser flags as dangerous stay with it.
* *Download all links on this page* opens the grabber with the file links ticked.
* Much lighter on busy pages: network listeners see only media addresses, nothing is written to
  storage unless it changed, and with *Look for video and audio* off no page is touched.
* HLS qualities outside YouTube are joined into one video by yt-dlp. The media badge is per tab.
  *Just now* shows cancelled downloads as cancelled.
* The options page puts the main settings first and the rest under *Advanced*.

### Improved

* The service keeps a small log in its data folder (`reidm.log`, rotated at 5 MB into
  `reidm.log.1`), so a hang or a failed download can be looked at afterwards even when the window
  started it with no terminal. *Troubleshooting › Getting more detail* says where it is.
* A long list costs far less while something downloads: with 50,000 downloads and one running, the
  service uses about 2–3% of a core instead of about 26%.
* *Refresh download address* checks the new link before stopping the download.
* Without a Downloads folder named by the system (a minimal Linux install), downloads go to
  `~/Downloads` instead of wherever reIDM was started.
* File and folder pickers no longer freeze the window while they are open.
* Adding thousands of links at once takes a moment instead of minutes (2,000 links: 51 s → 0.1 s),
  and the service stays responsive while the list is saved.
* Files taken from the browser are marked as downloaded from the internet (Windows SmartScreen,
  macOS Gatekeeper), as the browser would have marked them.
* On Linux, a disk too small for a download says so when it starts. On Windows, large downloads no
  longer stall while the disk is filled with zeros.
* The download list and settings are readable only by you on Linux and macOS (they hold cookies).
* Videos and torrents keep to the global speed limit: each gets its share, and what they fetch counts
  against the rest. A new limit reaches a running video within seconds.
* yt-dlp, Deno and ffmpeg are downloaded to disk and checked as they arrive, not held in memory. A
  video no longer waits while another download fetches a tool; *Pause* works while a tool
  downloads; a failed update check is tried again after an hour, not at every video.
* A `.torrent` link that sends more than 10 MiB, or a page for the site grabber over 8 MiB, is
  refused instead of being read into memory.

## 0.7.0

### Torrents

* **reIDM downloads and seeds torrents**, with [librqbit](https://github.com/ikatson/rqbit):
  magnet links and `.torrent` files, trackers, the DHT and uTP. A torrent is a download like any
  other in the list — queued, stopped, resumed across restarts, filed by what it holds, removed
  with its files — showing its peers and its upload beside its download.
* **Choose the files** in **Tasks › Add torrent…**, from a magnet link, a `.torrent` address or a
  file on disk.
* **Seeding**: a finished torrent shares until it has uploaded as much as its size, then stops;
  **Options › Torrents** sets that ratio (or none, or forever), an upload limit, the listening
  port (forwarded by UPnP) and the DHT. Right-click › *Stop seeding* / *Seed again*. Seeding
  carries on after a restart.
* **The browser**: a clicked magnet link goes to reIDM (Alt+click leaves it to another program);
  a `.torrent` the browser downloads is fetched by reIDM with the site's cookies — so a private
  tracker's work — and added as the torrent it describes.
* `reidm add magnet:…` and `reidm add file.torrent`; `POST /api/torrent/inspect`, `seed` and
  `stop-seeding` actions, and `torrent` on downloads in the API.

## 0.6.1

### Fixed

* **A video download begun by reIDM 0.5.0 failed when resumed** with "fragment 1 not found,
  unable to continue": 0.5.0 fetched videos over one connection, and since 0.5.1 yt-dlp resumes
  in pieces, which can't continue such a file. reIDM now carries it on the way it began, keeping
  what was already downloaded.

## 0.6.0

### IDM's "Download file info" dialog

* Before a download starts, the extension shows the address, the file name (to change if you
  like), the folder it will go to and its size, with **Start download**, **Download later** and
  **Cancel** — for downloads it takes from the browser, clicked file links, the right-click menu
  and a video's qualities. Cancel means nobody downloads it, neither reIDM nor the browser. *Don't
  ask again*, or *Ask before each download* in the extension's Options, turns it off.
* Notifications alone weren't enough: with Windows' notifications switched off, nothing at all
  said a download had started.

### Folders

* **Downloads are filed by type**, as in IDM: `Compressed`, `Documents`, `Images`, `Music`,
  `Programs` and `Video` under the download folder, anything else in the download folder itself.
  **Options › Folders** — a new tab — moves any of them, or turns sorting off.
* **Unfinished downloads wait in a temporary folder** (`parts` in the data folder, or one set in
  Options › Folders) and move to their folder when complete, so the download folder no longer
  fills with `.reidm` and yt-dlp part files. Downloads already under way carry on where they are.
* The window's categories (and the new *Images*) follow the same rules as the folders.
* `GET`/`POST /api/settings` carry `sort_by_category`, `category_dirs` and `temp_dir`.

### YouTube playlists

* **Tasks › Add YouTube playlist…** lists every video of a playlist or a channel, with its length
  and — looked up in the background — the resolutions and codecs it comes in. Pick a resolution
  and codec per video, or for all at once (*1080p H.264*, *720p H.264*, *4K*, *Best quality*,
  *Audio M4A*, *Audio MP3*); *You get* shows what each will really be. Download now or later, by
  default into a folder named after the playlist.
* New endpoints `POST /api/media/playlist` and `POST /api/media/info`; `media.audio` converts the
  sound to MP3 or Opus.

## 0.5.1

* **A notification when reIDM takes a download.** The extension shows *Downloading in reIDM* with
  the file's name — for a captured download, a clicked link, a video from the list, the
  right-click menu and the grabber — and says why when reIDM can't take one. The browser's own
  download bubble doesn't appear for what reIDM takes, so this is how you know it started. It can
  be turned off in the extension's Options.
* **YouTube downloads are faster and sturdier:** yt-dlp now fetches a video in pieces over as many
  connections as *Connections per download* (up to 16). One connection is throttled by YouTube, and
  a long one is often cut off with a 403. About three times faster in testing.
* **A video download says what it's doing** before its bytes start: *Getting yt-dlp (first time
  only)*, *Looking up the video*, then *Joining video and audio* at the end. A first YouTube
  download used to sit at "0 B" for minutes while reIDM fetched yt-dlp, which looked like a hang.
  `reidm list` shows the same.
* **The size of a video is right from the start,** video and audio together, instead of an
  estimate that swung by gigabytes while it downloaded in pieces.
* The window no longer waits on the download service when you pause, resume or open a download,
  so a slow answer can't freeze it.

## 0.5.0

### YouTube

* **Every quality in YouTube's list can now be downloaded.** They were all greyed out: YouTube
  gives the browser scrambled addresses (`signatureCipher`), or none, and only its player's code
  unscrambles them. reIDM now hands the page and the chosen format to
  [yt-dlp](https://github.com/yt-dlp/yt-dlp), which keeps up with YouTube's changes.
* **Picture and sound in one file.** Qualities above 360p come as separate video and audio;
  ffmpeg joins them. The quality clicked is the one fetched when yt-dlp offers it, else the best
  at that height, H.264 with AAC first.
* **reIDM fetches what it needs by itself** the first time: yt-dlp (checked for a newer release
  once a day), Deno for yt-dlp to read YouTube's player when no Deno, Node or Bun is installed,
  and on Windows ffmpeg — each from its project's GitHub releases, checked against the SHA-256
  the release publishes. On macOS and Linux, ffmpeg comes from the system (the `.deb` recommends
  it).
* Video downloads live in the list like any other: progress, stop and resume, the speed limit,
  *Downloads at the same time*. They are named after the video and quality; Properties shows the
  format; removing one also removes yt-dlp's partial files.
* The popup offers the video on a YouTube page as one row, in the best quality, instead of the
  player's internal addresses (which would have saved a web page).
* Audio formats are labelled by bitrate ("130k") instead of YouTube's "tiny", and YouTube's
  loudness-normalised copies are marked *stable volume*.
* `reidm add --video [FORMAT] URL…` does the same from a terminal, for YouTube and the other
  sites yt-dlp supports. The API's `POST /api/downloads` and `/ext/add` take `media`, and
  `/ext/ping` says `media: true`; the extension won't send a video to an older reIDM, which would
  save the page instead.

### Fixed

* `reidm list` showed a download that had just started as *Queued* until its first progress was
  saved.

## 0.4.2

### Fixed

* **Windows: Setup still failed with "DeleteFile failed; code 5" when reIDM had been started as
  administrator.** Setup runs with your normal rights, so it can neither stop such a reIDM nor
  see where it runs from. It now notices one, and stops with a message saying how to close it,
  instead of failing on the first file. The uninstaller does the same.

## 0.4.1

### Fixed

* **Windows: installing over a running reIDM failed with "DeleteFile failed; code 5".** reIDM's
  service runs all the time, so an upgrade found `reidm.exe` in use and Setup couldn't replace it.
  Setup now stops the reIDM programs running from the install folder first (the service, the
  window, a native host the browser started), and starts the service again when it's done. The
  uninstaller stops them too. Unfinished downloads resume where they were.

## 0.4.0

The browser now hands its downloads to reIDM *before* saving anything, the engine gains IDM's
remaining core features, and the desktop window catches up with IDM's.

### Browser integration

* **Downloads are taken before the browser saves them.** The extension holds Chrome's
  file-name decision (`onDeterminingFilename`) for every download, pauses it, and asks reIDM to
  take it with the browser's cookies, referrer and user agent. Only after reIDM has fetched the
  first byte is the browser's copy cancelled and erased — so there is no download bubble, no
  *Save as* dialog and no partial file, even for a 2 KB file or with *Ask where to save each
  file* on. If reIDM can't take it, the download is resumed exactly as it was.
* **File links are taken on click**, before the browser requests anything. Links that turn out to
  be web pages (login walls, "your download will start" pages) are handed back to the browser.
* **reIDM is started on demand.** A new native-messaging host, `com.zektopic.reidm`, lets the
  extension start reIDM when it isn't running. The extension has a fixed ID, so the host admits
  only it. The service re-registers the host with every Chromium-based browser at each start.
* **Form submissions, `blob:`/`data:` files, other extensions' downloads, Alt+click, excluded
  sites and incognito windows stay with the browser**, and the popup says which rule kept each one.
* **Resource grabber.** Lists everything a page offers, from every frame — links, images (the
  largest `srcset` candidate, lazy-load attributes, CSS backgrounds), video, audio, subtitles,
  embeds, and every resource the page actually loaded — with filters, sizes on request, and one
  batch hand-off, or *Download later*, or an `.ef2` export.
* **New popup and options.** Status with *Start reIDM*, recent hand-offs, media on the page,
  *Never on this site*; capture rules for file types, minimum size, excluded sites and incognito.
* Media is also recognised by the type the server reports, with sizes from the response headers.
* **Every installer ships the extension**, and reIDM keeps a copy in the data folder up to date,
  so updating reIDM updates the extension. **Help › Browser integration** shows the folder to load
  and whether the extension is connected; `reidm extension` prints it. Releases add
  `reidm-extension-<version>.zip`.

### Download engine

* **Dynamic segmentation.** A connection that finishes its part takes over half of the largest
  remaining one, so a download doesn't wait on its slowest connection.
* **Servers that limit connections** (`429`, `503`) no longer fail a download: the refused
  connection hands its range to the others.
* **Never splices a changed file.** Resumed requests carry `If-Range` with the server's `ETag`,
  and every range's total size is checked; a file that changed on the server stops the download
  with a clear message, and *Restart* fetches the new one.
* **Speed limiter**, global and per download, applied immediately to running transfers.
* **Scheduled queue and scheduler.** *Download Later*, *Start/Stop Queue*, and start and stop
  times on chosen weekdays, in local time, including overnight windows. A finished download
  leaves the queue.
* **Refresh download address.** Give a stopped download a new link to the same file — typed, or
  captured from the browser's next download — and it carries on from where it was.
* **Restart** a download from the first byte.
* **IDM `.ef2` import and export**, with each download's referrer, cookies and user agent; form
  (POST) entries are reported rather than fetched with a GET. **Batch downloads** from `*`
  patterns, numbers or letters, up to 10,000 addresses.
* Responses are no longer transparently decompressed, so the bytes saved are the bytes the
  server stores.

### Desktop window

* Toolbar: Scheduler, Start Queue, Stop Queue, Site Grabber, Speed Limiter. Tree: Unfinished,
  Finished and the scheduled queue next to the file types.
* **Properties** with a live segment map — each range, its progress, and where each connection is
  writing — and the download's own speed limit.
* Windows for refreshing an address, batch downloads, the scheduler, the speed limiter, browser
  integration, and IDM's *Download complete*.
* *Add URL* takes a folder, offers *Download later*, and fills itself from the clipboard.
* Multi-select delete; keyboard shortcuts (Delete, Ctrl+A, Enter, Ctrl+N/Insert, Ctrl+V); the
  rate is averaged over three seconds instead of flickering; preferences persist in `gui.json`.

### Command line and API

* New commands: `batch`, `limit`, `queue`, `refresh`, `restart`, `extension`; `add --later`,
  `import` of `.ef2` files, `export --format ef2`. `list` shows scheduled downloads and why a
  download failed.
* New endpoints for each of the above, and `/api/status` reports the connected extension.
* Documentation: a user guide, browser integration, command-line and HTTP API references,
  architecture and security model, troubleshooting and building guides.
* `REIDM_DATA_DIR` moves the data folder on every system, for a separate instance or a test.

### Packages

* **The macOS disk image is a proper drag-to-Applications installer**: its window shows reIDM,
  an arrow and the Applications folder on a drawn background, and nothing else. Everything
  reIDM needs is inside the app now — the service, the browser's native host, the extension — so
  there is no install script to run; open reIDM once and it registers itself with your browsers.
* The real-browser test (`tools/capture-test.mjs`) runs on Windows too.

### New look

* A new icon: a download button in front of a globe, with a small "re". Generated by
  `tools/make_icon.py`, with the small sizes drawn rather than scaled.

### Fixed

* **Two transfers could run the same download** when two parts of reIDM started queued downloads
  at the same moment; they wrote one file until one renamed it away from the other. The slot is
  now reserved under the lock that chooses it.
* On Windows, a reIDM service started through the browser's native host is no longer killed
  when the browser closes the host: it now leaves the browser's job object.
* **On Windows, the browser couldn't start reIDM when reIDM had registered its native host
  itself** (rather than the installer): the registration named the host by an extended-length
  path (`\\?\C:\…`), which browsers can't launch — Chrome said only "Error when communicating
  with the native messaging host". Paths are now written plainly, and existing registrations are
  rewritten at the next start. Found by running the browser test on Windows.
* On Windows, registering the native host no longer writes "The operation completed
  successfully." into the service's log, or flashes a console window.
* The release workflow's notes had an unindented line that made the whole file invalid YAML,
  so the 0.4.0 release would not have built.

## 0.3.1

### Added

* **A video quality picker in the extension.** A *Download with reIDM* button appears over a playing
  video and opens a list of what the player actually offers — resolution, codec, fps, bitrate and
  size, best first, with audio-only tracks tagged and last. It understands YouTube's
  `streamingData`, HLS `#EXT-X-STREAM-INF` and DASH `<Representation>`. The button is anchored to the
  video's own box and follows it on scroll and resize; it is hidden when the player is too small.
* The picker is rendered inside a closed shadow root, because a page's own CSS on a site like
  YouTube is aggressive enough to break a plain element.

### Fixed

Five bugs in the extension, all found by loading it in a real Chromium and watching what it did:

* **The service worker never started.** A top-level `await` before the listeners were registered is
  the pattern the docs show, and Chrome accepts it silently: the extension loaded, logged nothing,
  and did nothing at all. Listeners are now registered synchronously and the settings are corrected
  asynchronously.
* **A refused download was destroyed.** The browser's copy was cancelled before reIDM was asked, so
  if reIDM was not running the file was simply lost. It is now paused, offered, and cancelled only
  on acceptance — otherwise resumed.
* **A manifest fetched inline was never seen.** A page that loads its manifest from an inline
  `<script>` does so before the injected hook exists. The worker now re-fetches and parses manifests
  it observes through `webRequest`, which does not depend on timing.
* **A richer format list was being downgraded.** The page hook's answer overwrote the worker's list,
  silently collapsing a four-variant stream to one progressive file. The two sources are now kept
  apart and shown as a union.
* **Everything was lost when the service worker was torn down.** Chrome stops the worker freely, and
  the per-tab media index lived only in module scope. It is persisted to session storage now.

## 0.3.0

### Added

* **Batch downloads.** `Add URL` now takes a list, one per line; `reidm import <file>` reads one from
  a text file or stdin, and `POST /api/downloads/batch` answers per URL so the caller can report
  "8 queued, 2 resumed, 1 failed".
* **A queue.** `max_concurrent` (default 4, settable in Options) caps how many downloads transfer at
  once; the rest wait and start as slots free. Adding a hundred links no longer opens a hundred
  connections.
* **Resume by re-adding the link.** Queueing a URL that is already known resumes it instead of
  creating a second copy: a paused or failed download carries on from where it stopped, and a
  finished one is reported as already downloaded. URL identity ignores the fragment and sorts the
  query, so `?b=2&a=1` and `?a=1&b=2` are the same download.
* **Site grabber** (`reidm grab`, the Site Grabber window, `POST /api/grab`). Scans a page for files,
  optionally follows links to a chosen depth, filters by extension, host and include/exclude
  patterns, and can ask each server for the size. It reports when a page's links are built by
  JavaScript rather than pretending it found none.
* **Import and export.** URL lists in and out as plain text, from the File menu, the grabber window,
  or `reidm import` / `reidm export`.
* **reIDM's own browser extension** (`extension/`): MV3, takes over browser downloads by pausing
  them and cancelling only once reIDM has accepted the URL, right-click entries for links, pages,
  selections and media, and media sniffing through `webRequest` plus a page-side `fetch`/`XHR` hook.
  It has its own `/ext/ping` and `/ext/add` endpoints, authorised by origin rather than by token.

### Fixed

* The scheduler hands a freed slot to a waiting download when one finishes, is removed, or the limit
  is raised.
* The grabber reads `Content-Length` from the header rather than `Response::content_length()`, which
  reports the empty body of a HEAD response as zero.

## 0.2.2

* The window checks for a new release **once shortly after it starts**, so a newer version is
  noticed without the user going looking for it. It is a single GET to api.github.com; nothing is
  reported back, and nothing is downloaded or run automatically.
* Fixed a clippy failure on the macOS job (`chunks_exact` with a constant size).

## 0.2.1

### Added

* **Update checking.** The window, the Options dialog and `reidm update-check` now compare the
  running version against the repository's latest GitHub release. It reports and links; it never
  downloads or runs anything by itself. The repository is private, so a check needs a token —
  set `REIDM_GH_TOKEN` (or `GH_TOKEN`/`GITHUB_TOKEN`), or make the repository public and it works
  unauthenticated.
* A **redesigned window** closer to IDM's own: a menu bar (Tasks/File/Downloads/View/Help), an
  icon-over-label toolbar with Resume, Stop, Stop All, Delete, Delete Completed, Options and
  Scheduler, a category tree with expanders and per-type icons, and columns for Time Left,
  Transfer Rate and Last Try alongside the existing ones, plus a row-selection checkbox column.
  Clicking a column header sorts.
* The **queue, grabber and quota nodes** are shown greyed with a tooltip saying they are not
  implemented, rather than omitted, so the window does not look like it quietly lost features.
* A new **application icon** with a gradient, an optical-size-aware glyph, and a multi-size
  `.ico` (16/24/32/48/64/128/256) instead of one large bitmap, so Explorer and the taskbar each
  get a crisp one. `tools/make_icon.py` still has no third-party dependencies.
* `docs/PACKAGING.md`, covering how each artifact is built and what signing needs.

### Fixed

* **The macOS build could not run on Apple silicon.** `lipo` does not carry code signatures into
  the universal binary it produces, and macOS refuses to execute an unsigned arm64 binary — the
  symptom is a bare `Killed: 9` with no dialog. Each binary is now re-signed after `lipo`, and
  the bundle is signed too.
* Every `.strong()` label in the window rendered **white on white**, because egui resolves strong
  text to `widgets.active.fg_stroke` and the theme used that slot for the primary button's white
  caption. The column headers were invisible as a result.
* Tree expanders pointed the wrong way: expanded nodes showed a collapsed chevron.
* The sort indicator was drawn with `▲`/`▼`, which the bundled font has no glyph for and rendered
  as a missing-character box; it is painted now.

## 0.2.0

The first release with a real desktop application, and a correctness pass over the download engine.

### Added

* **Native desktop window** (`reidm-gui`, `reIDM.app`): toolbar, category tree, sortable download table
  with progress/size/status/time-left/rate columns, status bar, Add-URL and Options dialogs, light and
  dark themes. It is a front-end for the background service, so downloads continue when the window closes.
* An application icon for every platform (`.ico` for Windows, `.icns` in the macOS bundle, PNGs plus a
  `.desktop` entry for Linux), generated by `tools/make_icon.py` with no image-library dependency.
* `GET /api/status` on the daemon, and a status-bar warning when another program (typically an installed
  IDM) holds port 1001 on Windows, so the browser-integration problem is visible instead of buried in a log.
* `Options` can change the download folder and the connections per download at runtime; they persist in
  `settings.json` next to the download list.

### Fixed

A code audit of the 0.1 engine found several ways a download could end up wrong. Each fix has a
regression test in `crates/reidm-core/tests/resume.rs`.

* **Silent corruption when resuming from a server that ignores `Range`.** The engine asked for the whole
  body but wrote only the outstanding byte count at offset 0, leaving a stale tail from the previous
  attempt — then reported the download as complete. It now restarts the transfer properly.
* **Silent corruption when the part file is shorter than the database believes** (deleted, truncated, or a
  power loss between the two writes). `set_len` filled the gap with zeros. The engine now verifies the
  bytes are on disk and starts over when they are not.
* **`rm --purge` / "Remove and delete the file" never deleted a finished download**, because a completed
  item has no part file left for the old code to match on.
* **A lock-order inversion between `list()` and `resume()`** that could wedge the whole daemon (web UI,
  CLI and extension) permanently. All locks are now taken `db` before `live`.
* **Two downloads could be given the same path and part file**, corrupting each other, because the temp
  file only appears after the probe completes. Paths are now reserved at queue time.
* **An orphaned `.reidm` part file** was left behind whenever an unfinished download was removed, which
  made every later download of that name become `name (1).ext`.
* **Zero-byte files could not be downloaded at all** (the probe treated `416` as an error).
* **A hostile or buggy peer could panic the connection task** with a negative string length in a protocol
  frame; lengths are now validated.
* **A stalled server hung the download forever** and Pause had no effect, because cancellation was only
  checked after a chunk arrived. There is now an idle timeout and a 1-second cancellation tick.
* **Removing a download while its probe was in flight could resurrect it** from a stale copy.
* **A second daemon overwrote the API token file before discovering the port was taken**, breaking the
  running daemon's clients until it was restarted.
* Windows: a filename of `NUL`/`CON.txt`/`COM1` resolved to a device and discarded the data; filenames are
  now escaped.
* Windows: "Show in folder" failed for any path containing a space, because `explorer /select,` does not
  use the normal argument-quoting rules.
* `Content-Disposition` with a quoted semicolon (`filename="a;b.zip"`) lost the extension, and RFC 5987
  language tags (`filename*=UTF-8'en'…`) were not handled.
* The download reply sent to the extension claimed the download was taken even when the queue had
  rejected it, which made the browser drop it silently.
* The API token is generated with a real fallback instead of a constant if the OS random source is
  unavailable, and the token file is created private rather than chmod-ed afterwards.

### Changed

* The no-console launcher that used to be called `reidm-gui` is gone; `reidm-gui` is now the desktop app.
  `reidm-gui --background` keeps its old job of starting the service at login.

## 0.1.1

* Web UI, no-console Windows launcher, hidden autostart.

## 0.1.0

* Initial release: segmented resumable download engine, daemon, CLI, native-messaging host, packages.
