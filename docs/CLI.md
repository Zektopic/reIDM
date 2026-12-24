# Command line

`reidm` is the service and its command-line client in one program. Most commands talk to the
running service (`reidm daemon`); a few work on their own. Every command has `--help`.

```text
reidm <command> [options]
```

| Command | Needs the service | |
|---|:---:|---|
| [`daemon`](#daemon) | — | run the service |
| [`get`](#get) | no | download one address in this terminal |
| [`add`](#add) | yes | queue addresses |
| [`batch`](#batch) | yes | queue a numbered or lettered series |
| [`import`](#import) | yes | queue a list of addresses, or bring back a whole list |
| [`backup`](#backup), [`restore`](#restore) | yes | everything in one file, to keep or for another computer |
| [`export`](#export) | no¹ | write the list as addresses, or whole (`--full`) |
| [`list`](#list) | no¹ | show the downloads |
| [`pause`, `resume`, `keep`, `rm`](#pause-resume-keep-rm) | yes | control one download |
| [`restart`](#restart) | yes | start a download again from the first byte |
| [`refresh`](#refresh) | yes | give a download a new address |
| [`headers`](#headers) | yes | see, change or paste the headers a download is asked with |
| [`limit`](#limit) | yes | show or set the speed limit |
| [`stats`](#stats) | yes | what was downloaded: today, this month, in all, by day and by site |
| [`quota`](#quota-metered-cookies), [`metered`](#quota-metered-cookies), [`cookies`](#quota-metered-cookies) | yes | a data quota; wait on metered connections; which sites get the browser's cookies |
| [`category`](#category) | yes | types of files and their folders, your own among them |
| [`rule`](#rule) | yes | folders and queues by site and name |
| [`sign-in`](#sign-in) | yes | user names and passwords for sites that ask for them |
| [`debrid`](#debrid) | yes | debrid accounts for file hosts' links: set, turn on or off, check, test a link |
| [`gallery`](#gallery) | yes | every image of a gallery, album or profile, through gallery-dl |
| [`feed`](#feed) | yes | watch RSS and Atom feeds: add, change, remove, check, preview |
| [`queue`](#queue) | yes | list, start, stop, make, change or delete queues; move a download into one |
| [`when-done`](#when-done) | yes | sleep, hibernate, shut down or quit once every download is done |
| [`grab`](#grab) | only with `--add` | find the files a web page links to |
| [`folder`](#folder) | yes | a whole "Index of" page, FTP folder or public Google Drive folder, with the folders in it |
| [`extension`](#extension) | no | print the browser extension's folder |
| [`ui`](#ui) | starts it | open the web view |
| [`model`](#model) | yes | download an AI model from Hugging Face |
| [`extract`](#extract) | yes | extract a finished archive |
| [`move`](#move) | yes | move downloads to another folder, finished files too |
| [`certificate`](#certificate) | yes | allow a self-signed or expired certificate for one server |
| [`archive-passwords`](#archive-passwords) | yes | the passwords tried on archives |
| [`options`](#options) | yes | list, show or set any option |
| [`hosts`](#hosts) | yes | the servers' connection limits reIDM has learnt |
| [`remote`](#remote) | yes | remote control from a phone |
| [`aria2`](#aria2), [`click-n-load`](#click-n-load) | yes | answer aria2 programs, and Click'n'Load |
| [`mcp`](#mcp) | starts it | serve reIDM to an AI agent |
| [`tools`](#tools) | yes | the programs videos are fetched with, their versions, and `--update` |
| [`update-check`](#update-check) | no | look for a newer release |
| [`install-host`, `uninstall-host`](#install-host-uninstall-host) | no | register the browser helper |

¹ `export` and `list` use the service when it runs, and read the saved list when it doesn't.

Downloads are identified by the number `reidm list` shows in its first column.

## Starting the service

On Windows the installer starts the service at login. Elsewhere — or to run it by hand —
`reidm daemon`. Opening the desktop window (`reidm-gui`), running `reidm ui`, or a download in
the browser (through the extension's helper) also start it when it isn't running. Only one
service runs at a time for a data folder: a second one says the first is running and exits
before touching the download list. If another program holds port 61002, the service says so and
exits.

### `daemon`

```text
reidm daemon [-c N] [-d DIR]
```

| Option | |
|---|---|
| `-c`, `--connections N` | connections per download (default 8) |
| `-d`, `--dir DIR` | download folder (default: your Downloads folder) |

`--connections` and `--dir` are the starting values for a new installation. Once options have
been saved (in the window, or through the API), the saved ones win.

The service listens on `127.0.0.1` only:

| Port | |
|---|---|
| 61002 | the HTTP API, the web view, and reIDM's browser extension |

At start-up it also refreshes the browser-extension folder and re-registers the native-messaging
helper with every Chromium-based browser it finds and with Firefox (a portable copy registers
nothing); both only write what changed.

Stop it with Ctrl+C, by ending the process (`SIGTERM` is handled the same way), or with *Quit
reIDM completely* in the window. Downloads that were running or waiting carry on the next time the
service starts, from where they stopped (Options › Advanced can turn that off; `reidm resume`
then continues them).

`REIDM_UI_PORT` moves the port and `REIDM_DATA_DIR` the data folder, to run a second, throw-away
service beside the real one — for tests. The commands below follow the same variables; the browser
extension doesn't, but has a *reIDM port* in its own Options.

## Adding downloads

### `get`

```text
reidm get URL [-c N] [-d DIR] [-o NAME] [--referer URL] [--cookie COOKIES]
```

Downloads one address in the foreground, with a progress line, and exits when it is done. It
doesn't need — or touch — the service and its list. Interrupted, the same command run again
continues where it stopped.

```sh
reidm get https://example.com/big.iso -c 16
reidm get 'https://example.com/report?id=7' -o report.pdf --cookie 'session=abc'
```

### `add`

```text
reidm add URL... [--referer URL] [-o NAME] [--later | --queue QUEUE]
                 [--video [FORMAT] | --no-video] [--checksum ALGO:HEX]
                 [--mirror URL]... [--if-exists HOW] [--from TIME] [--to TIME] [--exact]
                 [--chapters] [--picture] [--name TEMPLATE]
```

Queues one or more addresses in the service — web links, **magnet links** (or a torrent's info hash alone), and **`.torrent`
files** on disk, which are sent to the service whole. `--output` names the file and is only
allowed with a single address; `--later` puts them in the scheduled queue without starting
them, and `--queue NAME` puts them in one of [your queues](#queue).

The page of a video on YouTube, Vimeo, TikTok, Instagram, Facebook, X and a few more, and a stream
(`.m3u8`, `.mpd`), are downloaded as the video; `--no-video` saves what the address itself answers
with. For any other site, `--video` says the addresses are pages with a video — the
[many other sites yt-dlp supports](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md)
— and reIDM fetches each through yt-dlp (see
[YouTube](BROWSER_INTEGRATION.md#youtube) for what it fetches the first time). `FORMAT` is a
[yt-dlp format selector](https://github.com/yt-dlp/yt-dlp#format-selection); without one, the
video comes in the quality set in Options. Without `--output`, the file is named after the video's title and
height:

```text
$ reidm add --video 'bestvideo[height<=720]+bestaudio/best[height<=720]' 'https://www.youtube.com/watch?v=aqz-KE-bpKQ'
1 queued, 0 resumed, 0 already complete, 0 failed
$ reidm list
   7  Done        153.7 MiB/153.7 MiB   /home/me/Downloads/Big Buck Bunny 60fps 4K - Official Blender Foundation Short Film [aqz-KE-bpKQ] 720p.mp4
```

`--from` and `--to` get only a part of a video, between two times such as `1:20`, `1:02:03` or `80`
(seconds); either may be left out. The part can begin some seconds early; `--exact` cuts it right there by
making it anew, which is slow. This needs ffmpeg. Such an address is taken for a video without `--video`.

```sh
reidm add 'https://www.youtube.com/watch?v=aqz-KE-bpKQ' --from 1:20 --to 3:05
```

`--chapters` also saves each chapter of a video as a file, in a folder beside it (with ffmpeg; a video without
chapters comes alone). `--picture` gets the picture that stands for a video, not the video.

`--name` names the file of each video by a template: text with `{title}`, `{artist}`, `{channel}`, `{track}`,
`{album}`, `{date}`, `{quality}`, `{site}` and `{id}` in it, in quotes. To name every video like that, set the option once; an
example shows what comes of it:

```text
$ reidm options video_name '{artist} - {title}'
video_name = "{artist} - {title}"   (such as: Blender Studio - Big Buck Bunny.mp4)
```

Adding an address reIDM already has doesn't create a duplicate: a stopped download carries on,
and one that is finished — with the file still there — is reported as already complete. The
summary line says which happened:

```text
$ reidm add https://example.com/a.zip https://example.com/b.zip
  already have: https://example.com/a.zip
1 queued, 0 resumed, 1 already complete, 0 failed
```

`--checksum` gives the checksum the finished file should have, as download pages publish them:
`sha256:9f86d0…` (or `md5:`, `sha1:`, `sha512:`; a bare value is recognised by its length). It is
checked once the file is in place; a file that differs is kept, and the download fails saying
what was expected and what it got — `reidm resume` checks it again, `reidm restart` downloads it
again. A single web address only (not a video or a torrent):

```text
$ reidm add --checksum sha256:5c4e…1f0a https://cdimage.example.org/debian.iso
1 queued, 0 resumed, 0 already complete, 0 failed
```

### `batch`

```text
reidm batch PATTERN --to LAST [--from FIRST] [--width N] [--dry-run] [--later]
```

A batch download: the address has one `*`, replaced by every value from `--from`
(default 1) to `--to`. Numbers can be zero-padded with `--width`; a single letter for both ends
makes a letter range in one case. One pattern can make up to 10,000 addresses.

```sh
reidm batch 'https://example.com/scans/page*.png' --from 1 --to 120 --width 3   # page001 … page120
reidm batch 'https://example.com/archive.part*.rar' --from a --to f              # parta … partf
reidm batch 'https://example.com/v*.mp4' --to 5 --dry-run                        # just print them
```

`--mirror` names another web address of the same file, as often as there are any. When the first
gives up, the next takes over: with `--checksum` it goes on where the first stopped, without one it
starts again, since nothing would show that the two servers have the same file.

`--if-exists` says what to do when a file of that name is there already: `number` the new one, `ask` in
the window, `replace` the old one once the new one is whole, or `skip` the download. Without it,
`reidm options if_exists` holds.

### `import`

```text
reidm import FILE [-d DIR] [--later]
```

Queues every address in `FILE` (`-` reads standard input): one address per line, blank lines and
`#` comments ignored. A Metalink file (`.meta4`, `.metalink`) is read as one: its files, each with its
servers and checksum.

A whole list from `reidm export --full` (or the window's *Tasks › Export the whole list (.json)…*)
comes back as it was: a finished download whose file is where the list says is listed as finished,
without downloading it again; the others are added paused. Downloads already in the list are left as
they are. `--dir` and `--later` are for lists of addresses, and change nothing here. It says how many
of each:

```text
12 finished, 3 paused to download, 2 already in the list
```

```sh
reidm import ~/links.txt
grep -o 'https://[^"]*\.pdf' page.html | reidm import -
```

## Looking at downloads

### `list`

```text
reidm list
```

Prints each download's number, state, progress and file, and under a failed one, why:

```text
   1  Done          1.2 GiB/1.2 GiB     /home/me/Downloads/debian-13.iso
   2  Running     310.4 MiB/2.0 GiB     /home/me/Downloads/dataset.tar.zst
   3  Paused        4.0 MiB/?           /home/me/Downloads/stream.mp4
   4  Scheduled       0.0 B/?           /home/me/Downloads/backup.7z
   5  Failed          0.0 B/?           /home/me/Downloads/old.zip
      the file is not there any more (HTTP 404): look for a new link on the page it came from
```

The states are *Queued* (waiting for a free slot), *Running*, *Paused*, *Scheduled* (in the
scheduled queue, not started), *Done* and *Failed*.

It asks the service for the live list, in order of number. When the service isn't running it
reads the list as last saved instead.

### `backup`

```text
reidm backup FILE [--unfinished]
```

The list, options, queues, categories, rules and feeds in one ZIP file; with `--unfinished`, what unfinished downloads
have so far too. Passwords, tokens and cookies are left out, as are the options that belong to one computer
(proxy, remote control, aria2 RPC). An existing file is never overwritten.

### `restore`

```text
reidm restore FILE [--list-only]
```

Adds a backup's downloads to the list, the unfinished ones paused; nothing in the list is replaced. Its
options replace those here, queues, categories, rules and feeds are added, unless `--list-only` is given.

### `export`

```text
reidm export [FILE] [--full] [--with-passwords]
```

Writes every download's address to `FILE` (default `-`, standard output), one per line. With
`--full`, the whole list as JSON instead: each download's address, where it was saved, whether it
finished, its size, queue, own speed limit and connections — to keep, or to take to another
computer and `reidm import` there (an unfinished download starts again from the beginning
there). `--full` needs the service running. Exports never include cookies or the
passwords in reIDM's settings. A password that is part of an address (`ftp://me:password@…`) is left out
as well, and the file says of how many; the user name stays. `--with-passwords` keeps them: such a file is
for yourself, not to share.

```sh
reidm export backup.txt
reidm export | wc -l
```

## Controlling downloads

### `pause`, `resume`, `keep`, `rm`

```text
reidm pause ID
reidm resume ID
reidm keep ID
reidm rm ID [--purge [--for-good]]
```

`resume` continues a paused or failed download from where it stopped. `keep` ends the recording of something live, and
makes what there is of it the finished download. `rm` takes it off the
list and deletes what an unfinished download has so far (its `.reidm` file). A finished file stays,
unless you add `--purge`, which moves it to the Trash (the Recycle Bin), or `--purge --for-good`, which
deletes it outright. Each says what it
did, and fails with the reason (`there is no download #12`) when it couldn't.

### `move`

```text
reidm move ID... --to FOLDER
```

Moves downloads to another folder: finished files as well, never over a file that is there (the name
gets a number). To another drive the file is copied and compared before the original is deleted; the
command waits until that is done. An unfinished download goes there when it is finished.

### `restart`

```text
reidm restart ID
```

Throws away what has been downloaded and fetches the file again from the first byte. This is the
way out when a download stopped because *the file changed on the server*.

### `refresh`

```text
reidm refresh ID NEW-URL
```

Refreshing a download address: points an unfinished download at a new address — an expired
signed link replaced by a fresh one, or a mirror — and carries on from where it was. reIDM first
checks the new address, while the download carries on: it must serve a file of the same size
and, if part of the download is already done, serve byte ranges so it can continue. An address
that fails either check is refused and the download is left as it was — still running, if it
was.

```text
$ reidm refresh 7 'https://cdn.example.com/file.bin?expires=…&sig=…'
download #7 continues from https://cdn.example.com/file.bin?expires=…&sig=…
$ reidm refresh 7 https://example.com/something-else.bin
Error: the new address is a different file: it is 123 bytes, the download is 50000000 bytes
```

### `headers`

```text
reidm headers ID [list | set | remove NAME]
```

What a download is asked with. `set` reads standard input, so that no key is on a command line: `Name: value`
lines, or a request copied as cURL from the browser's developer tools; those of the same names are replaced
and the others stay. Secret ones are listed without what they say. See
[the user guide](USER_GUIDE.md#the-headers-a-download-is-asked-with).

```sh
echo 'Referer: https://example.com/files' | reidm headers 12 set
reidm headers 12 set < copied-as-curl.txt
reidm headers 12 remove X-Api-Key
```

### `limit`

```text
reidm limit            # show it
reidm limit RATE       # set it and turn it on
reidm limit off        # turn it off (the rate is kept)
reidm limit on         # turn it back on
```

The global speed limit, shared by every download and connection, applied at once to transfers
already running. `RATE` is bytes per second, in binary units: `500K` = 500 KiB/s,
`2M` = 2 MiB/s, `1.5MB`, `1.5MiB`, `800kb/s`, or plain bytes (`65536`). A connection speed in bits
— `8Mbps`, `500kbps`, with a lowercase `b` — is divided by eight: `8Mbps` is 1 MiB/s.

A limit for a single download is set in its Properties window, or with
[`POST /api/downloads/{id}/limit`](API.md#per-download-speed-limit).

### `stats`

```text
reidm stats           # today, this month, in all; the last 14 days; the top sites
reidm stats --clear
```

```text
$ reidm stats
today         1.2 GiB      4 file(s)
this month   13.4 GiB    174 file(s), 2 failed
in all       53.8 GiB    674 file(s), 15 failed
…
```

### `quota`, `metered`, `cookies`

```text
reidm quota                     # show it, and whether downloads are waiting for it
reidm quota 5G                  # per day; 500M, 1.5T, or MiB
reidm quota 50G --per month
reidm quota off
reidm metered on|off            # wait while the connection is metered (Windows, Linux)
reidm cookies                   # which sites get the browser's sign-in cookies
reidm cookies only example.com example.org
reidm cookies except tracker.example
reidm cookies all|none
```

### `category`

```text
reidm category                          # every category, its folder and its types
reidm category set NAME [--types LIST] [--dir FOLDER]
reidm category remove NAME
```

A category of your own has a name, the extensions of the files in it, and a folder: the one of its name under
the download folder, unless `--dir` says another. For one of reIDM's, `--types` are further ones besides its own.

```sh
reidm category set CAD --types step,iges,stl
reidm category set Video --types braw,r3d
```

### `rule`

```text
reidm rule                          # the rules, numbered
reidm rule add [--site SITE] [--name PATTERN] [--dir FOLDER | --category NAME] [--queue QUEUE] [--at N]
reidm rule remove N
```

The first rule that fits a new download decides its folder and queue; what none fits is sorted by type as
ever. `--site` is where the file is or the page it came from, subdomains included; `--name` a pattern such as
`*S??E??*` (in quotes, or the shell reads it) or a word that is in the name. `--category` sends it to
that category's folder, whatever its type. A rule with neither a folder nor `--queue` is an exception to those below it.

```console
$ reidm rule add --site uni.example --dir ~/Study
rule 1 added
$ reidm rule add --name '*.iso' --queue Night
rule 2 added
```

### `sign-in`

```text
reidm sign-in                       # the sites, and the user name for each
reidm sign-in set SITE USER         # the password is read from standard input (or REIDM_SIGN_IN_PASSWORD)
reidm sign-in remove SITE
```

For a server that asks for a user name and password (HTTP Basic, as a NAS or a course's server does) or
an FTP server. `SITE` is `https://nas.example.com`, `http://192.168.1.5:8080` or `ftp://files.example.com`:
scheme, name and port together, and a name alone means `https://`. The password goes to that very site
and nowhere else, not to where it sends a download on, and one given for `https://` never over `http://`. An
address with a password of its own keeps it. Passwords are never shown again. A sign-in page on a web
site is something else: hand such downloads over from the browser.

```text
$ reidm sign-in set https://nas.example.com me
password of me at https://nas.example.com: ••••••••
https://nas.example.com: saved for me
```

### `debrid`

```text
reidm debrid                        # the services, and which accounts are set and on
reidm debrid set SERVICE            # the token is read from standard input (or REIDM_DEBRID_TOKEN)
reidm debrid on|off|remove SERVICE
reidm debrid check [SERVICE]        # does the token work; premium until when
reidm debrid test LINK              # the direct link an account gives for LINK
```

`SERVICE` is `real-debrid`, `alldebrid`, `premiumize`, `torbox` or `debrid-link`. The token is never an argument,
since other users can read a command line. With an account on, a file host's link it supports
downloads through it whenever it starts or resumes.

```text
$ reidm debrid set real-debrid
Real-Debrid token (from https://real-debrid.com/apitoken): ••••••••
Real-Debrid: signed in as you, premium
$ reidm add https://1fichier.com/?abc123
1 queued, 0 resumed, 0 already complete, 0 failed
```

### `gallery`

```text
reidm gallery URL --list                         # number its files
reidm gallery URL [--only 1,3-9] [--later | --queue QUEUE] [--dir FOLDER]
```

Lists a gallery's, album's or profile's files through gallery-dl, or downloads them (all, or
`--only` those numbers from `--list`) into `Images/<site>/<gallery>/`, each as an ordinary
download. The first run fetches gallery-dl, so it can take a moment.

```text
$ reidm gallery https://imgur.com/a/abc123 --list
Iceland road trip 2026 — 24 file(s), into Images/imgur/Iceland road trip 2026
    1  IMG_4311.jpg
    …
$ reidm gallery https://imgur.com/a/abc123 --only 1-10
Iceland road trip 2026 → Images/imgur/Iceland road trip 2026
10 queued, 0 resumed, 0 already complete, 0 failed
```

### `feed`

```text
reidm feed                                      # list the feeds, what each last did
reidm feed add URL [--name NAME] [--include WORDS] [--exclude WORDS] [--every MINUTES]
               [--queue QUEUE|now] [--dir FOLDER] [--take-existing]
reidm feed set FEED [the same options] [--off | --on]
reidm feed remove FEED                          # what it added stays in the list
reidm feed check [FEED]                         # every feed when none is named
reidm feed preview URL [--include WORDS] [--exclude WORDS]
```

Watches RSS and Atom feeds, and YouTube channels and playlists by the address of their page, and
downloads each new entry whose title matches: every word of
`--include` (commas between words; `a|b` for either) and none of `--exclude`, any case. New
entries go into *Download Later* by default, into another queue with `--queue NAME`, or start at
once with `--queue now`. `FEED` is a feed's name or number. `add` names the feed after its own
title unless `--name` is given, and checks it once: that first check only remembers what is there,
unless `--take-existing`. `preview` shows what a filter would take, ✔ or ·, without saving anything.

```text
$ reidm feed add https://example.com/podcast.xml --include episode --queue now
added Example Podcast (feed 1); new entries start at once
12 entries there now; new ones are taken from the next check on
$ reidm feed check
feed 1: 1 new, 1 added
```

### `queue`

```text
reidm queue                                    # list the queues
reidm queue start [QUEUE]                      # Download Later when no queue is named
reidm queue stop [QUEUE]
reidm queue new NAME [--start HH:MM] [--stop HH:MM] [--days DAYS] [--limit KIB_S] [--at-once N]
reidm queue set QUEUE [the same options]
reidm queue delete QUEUE                       # its downloads move to Download Later
reidm queue move DOWNLOAD QUEUE                # QUEUE `none` takes it out of every queue
reidm queue order DOWNLOAD top|up|down|bottom  # which starts first; or `before OTHER`, `after OTHER`
```

`QUEUE` is a queue's name (any case) or its number, as `reidm queue` lists them; *Download Later*
is number 1 and is always there.

```text
$ reidm queue new Night --start 01:00 --stop 07:00 --days weekdays --limit 2048 --at-once 2
made Night (queue 2)
$ reidm add --queue night https://example.com/big.iso
1 queued, 0 resumed, 0 already complete, 0 failed
$ reidm queue
  1  Download Later  (0 download(s), 0 running) — no schedule
  2  Night  (1 download(s), 0 running) — starts 01:00, stops 07:00, Mon,Tue,Wed,Thu,Fri; 2048 KiB/s, 2 at once
```

`start` and `stop` act on every download in that queue and print how many — `1 download(s)
started`. No more than *downloads at the same time* run at once, nor more than a queue's
`--at-once`; the rest wait their turn. `--days` takes `mon,tue,…`, `weekdays`, `weekend` or `all`;
`--start off` / `--stop off` remove a time. *Download Later*'s own schedule is set in the window's
*Queues and schedules…*, or through [`/api/settings`](API.md#settings).

### `when-done`

```text
reidm when-done                 # say what is set
reidm when-done ACTION          # none, exit, sleep, hibernate or shutdown
```

What happens once every download is done: `sleep`, `hibernate` or `shutdown` the computer, or
`exit` (stop reIDM — the service, and the window with it). Once something has run and nothing is
left running or queued (paused, failed and seeding downloads don't count), there is a minute's
countdown; anything starting again stops it. `reidm when-done none` cancels. The list is saved
first. The choice is not saved: it lasts until the service stops.

```text
$ reidm when-done shutdown
when everything is done: shutdown
$ reidm when-done
when everything is done: shutdown, in 54s (cancel with `reidm when-done none`)
```

## AI models

### `model`

```text
reidm model <org/name | address> [--include <pattern>]... [--folder <dir> | --lm-studio]
                                 [--endpoint <mirror>] [--list] [--later]
```

Downloads a model from Hugging Face: reIDM's pick (one GGUF quantization, or the weights in one
format), or the files matching `--include` patterns (`'*Q8_0*'`, `'*.onnx'`), each checked against
its SHA-256, into `<download folder>/Models/<org>/<name>/`. `--list` only shows the files, with
`*` beside the picked ones. A gated model's token comes from `HF_TOKEN` (never from the command
line); a mirror from `--endpoint` or `HF_ENDPOINT`.

```sh
reidm model TheBloke/Llama-2-7B-GGUF --list
reidm model TheBloke/Llama-2-7B-GGUF --include '*Q5_K_M*' --lm-studio
```

## Remote control

### `remote`

```text
reidm remote                     # on or off, and the addresses to open on a phone
reidm remote password            # set it: asked for, or REIDM_REMOTE_PASSWORD
reidm remote on [--port 61080]
reidm remote off
```

See [Server and remote control](SERVER.md).

## Archives

### `extract`

```text
reidm extract <id> [--password [--remember]]
```

Extracts a finished archive into a folder beside it and waits until it is done. ZIP and tar.gz
always; 7z and RAR with 7-Zip installed. See [Archives](USER_GUIDE.md#archives).
`--password` asks for the archive's password, or takes it from `REIDM_ARCHIVE_PASSWORD`; `--remember`
saves it for other archives if it fits.

A split archive is extracted whole, whichever of its volumes the number is of.

### `certificate`

```text
reidm certificate show ADDRESS
reidm certificate allow HOST FINGERPRINT
reidm certificate [list]
reidm certificate forget HOST
```

For a server of your own whose HTTPS certificate nobody vouches for. `show` tells its SHA-256
fingerprint and what is wrong with it; `allow` accepts that very certificate for that server. When the
server has another one later, it is refused again.

### `archive-passwords`

```text
reidm archive-passwords [list | add | forget]
```

How many passwords reIDM has for archives; `add` one (typed in, or from `REIDM_ARCHIVE_PASSWORD`), or
`forget` them all. They are never shown.

### `options`

```text
reidm options [NAME [VALUE…]]
```

Lists every option of the service, shows one, or sets it. The names are those of
[the API's settings](API.md). A value is `on` or `off`, a number or text; a list takes several values
(`""` empties it), and what is neither takes JSON:

```sh
reidm options extract_then_trash on
reidm options run_after /usr/bin/clamscan
reidm options run_after_args -- --no-summary '{file}'
reidm options torrent_leave_out '*.nfo' 'sample*'
```

## Servers

### `hosts`

```text
reidm hosts                      # what reIDM learnt: each server's connection limit
reidm hosts forget <host>
reidm hosts forget-all
```

When a server refuses extra connections, reIDM remembers how many worked and uses no more for
that server's next downloads, for two weeks. Forget one when a server has raised its limit.

## AI agents

### `mcp`

```text
reidm mcp
```

A Model Context Protocol server on standard input and output, for AI agents: add it to an agent
with `claude mcp add reidm -- reidm mcp` or its MCP settings. It starts the service if needed.
See [AI agents](AI_AGENTS.md) for its tools.

## aria2 RPC and Click'n'Load

### `aria2`

```text
reidm aria2                       # is it on? its address and secret
reidm aria2 on [--port 6800]
reidm aria2 off
reidm aria2 new-secret
```

reIDM answering aria2's JSON-RPC, for AriaNg, aria2 add-ons and scripts. See
[aria2 RPC and Click'n'Load](USER_GUIDE.md#aria2-rpc-and-clicknload).

### `click-n-load`

```text
reidm click-n-load [on|off]
```

reIDM answering Click'n'Load on port 9666; the links wait in the window's *Links from the browser*.

## Finding files on a page

### `grab`

```text
reidm grab URL [-d DEPTH] [-t TYPES] [--same-host] [--include TEXT]... [--exclude TEXT]...
               [--sizes] [--export FILE] [--add]
```

The site grabber: reads a page and lists the files it links to, without downloading anything.

| Option | |
|---|---|
| `-d`, `--depth N` | 0 = only this page; 1 = also the pages it links to, and so on (at most 50 pages are read) |
| `-t`, `--types LIST` | extensions to keep, comma-separated (`pdf,epub`); default: common file types |
| `--same-host` | only links on the page's own host |
| `--include TEXT` | only addresses containing `TEXT` (repeatable) |
| `--exclude TEXT` | drop addresses containing `TEXT` (repeatable) |
| `--sizes` | ask each server for the size (one request per file) |
| `--export FILE` | write the addresses to `FILE` (`-` for standard output) instead of a table |
| `--add` | queue everything found |

```sh
reidm grab https://example.com/papers/ -t pdf --same-host --sizes
reidm grab https://example.com/gallery/ -d 1 -t jpg,png --export images.txt
```

It reads the HTML as the server sends it, so pages that build their links with JavaScript, or
that need you signed in, show little; the browser extension's *Resource grabber* sees those.

### `folder`

```text
reidm folder URL [--depth N] [--add] [--dir DIR] [--later] [--queue QUEUE]
```

A whole folder: a server's "Index of" page, an `ftp://` or `ftps://` address, or a Google Drive folder shared with
everybody who has the link. Lists every file in it and
in the folders below, and with `--add` downloads them into the same folders inside `--dir` (or reIDM's
download folder). It never looks above the address or on another site.

| Option | |
|---|---|
| `--depth N` | how many folders further down to go (10; 0 for this folder's own files, 20 at most) |
| `--add` | download everything that was found |
| `-d`, `--dir DIR` | with `--add`: where to make the folder |
| `--later`, `--queue QUEUE` | with `--add`: wait in the scheduled queue, or in this one |

```sh
reidm folder https://mirror.example.org/pub/tool/
reidm folder ftp://files.lan/photos/ --add --dir /data
```

## Browser integration

### `extension`

```text
reidm extension
```

Prints the folder to choose in the browser's *Load unpacked* (and refreshes it). See
[Browser integration](BROWSER_INTEGRATION.md).

### `install-host`, `uninstall-host`

```text
reidm install-host
reidm install-host --dir <NativeMessagingHosts folder> [--firefox]
reidm uninstall-host
```

Registers — or removes — the native-messaging helper `com.zektopic.reidm` with Chrome,
Chromium, Edge, Brave, Vivaldi, Opera and Firefox for the current user (on Windows, Opera uses
Chrome's registration). On Linux and macOS also with LibreWolf, Waterfox and the beta and developer versions of
Chrome, Edge, Brave, Opera and Vivaldi, where they are installed. reIDM's extension uses it to start the service.

It also registers the helper under the names of Prism's, Mister Download Manager's and Awesome
Downloader's hosts (`dev.prism.host`, `com.misterdownloadmanager.host`,
`com.awesome.downloader`), so those extensions hand their downloads to reIDM — but only where
that app isn't installed: a working registration of the app's own, for you or for every user, is
left alone. Off when *Take downloads from other managers' extensions* is off in Options; see
[Browser integration](BROWSER_INTEGRATION.md#other-download-managers-extensions).
`uninstall-host` removes reIDM's registrations of those names too, never another app's.

`--dir` writes every manifest into one folder instead, for a browser reIDM doesn't know: a
profile of its own (`--user-data-dir`, whose `NativeMessagingHosts` folder it is), a portable
browser. `--firefox` says the folder is Firefox's. The same rule applies there, and Awesome
Downloader's unpacked extension is looked for in that profile as well.

The service registers everything by itself at every start, so `install-host` is mostly for
repairing. A registration made by an installer is left alone.

## Other

### `ui`

```text
reidm ui
```

Opens the web view, `http://127.0.0.1:61002/`, in your default browser, starting the service
first if it isn't running. It also prints the address, for a machine without a desktop: over SSH,
forward the port (`ssh -L 61002:127.0.0.1:61002 host`), run `reidm ui` there, and open the
printed address here.

The address ends in a code that lets one browser tab in, once, within two minutes. That tab stays
in until it is closed or the service restarts; the bare address shows a page that asks you to run
`reidm ui`. Without the code, every user of the computer could use your list.

### `tools`

```sh
reidm tools
reidm tools --update
```

The programs videos and galleries are fetched with (yt-dlp, Deno, ffmpeg, gallery-dl): the version of each, whether it
is reIDM's own copy or this computer's, and why the last look for a newer one failed. `--update` gets the newest of
reIDM's own copies now, and yt-dlp if there is none yet; the exit status is 1 if one of them failed.

### `update-check`

```text
reidm update-check
```

Asks GitHub whether a newer release exists and prints its notes and the package for this system.
It downloads and installs nothing. Exit status 1 if the check itself failed.

## Environment

| Variable | |
|---|---|
| `RUST_LOG` | log detail of `reidm daemon`, e.g. `RUST_LOG=reidm=debug,reidm_core=debug` (by default reIDM's own messages at `info`, the torrent library's at `warn`) |
| `REIDM_GH_TOKEN` | a GitHub token for `update-check`, only needed for a private fork |
| `REIDM_DATA_DIR` | uses this folder as the data folder, on any system — for a second, separate instance or a test (which needs a port of its own too) |
| `REIDM_UI_PORT` | the service's port instead of 61002, for the service, the window and the commands alike |
| `REIDM_REMOTE`, `REIDM_REMOTE_PORT`, `REIDM_REMOTE_PASSWORD` | remote control, set at each start of `reidm daemon` ([Server](SERVER.md)); `reidm remote password` takes the password from the last one too |
| `REIDM_DEBRID_TOKEN` | the token for `reidm debrid set` |
| `HF_TOKEN` (or `HUGGING_FACE_HUB_TOKEN`), `HF_ENDPOINT` | the Hugging Face token and mirror, for `reidm model`, `reidm mcp` and the window |
| `XDG_DATA_HOME` | (Linux) moves the data folder, `$XDG_DATA_HOME/reidm` |

## Exit status

0 on success; 1 with a message on standard error otherwise — including when a command needs the
service and it isn't running:

```text
Error: cannot reach the daemon at http://127.0.0.1:61002/api/downloads/batch (start it with `reidm daemon`)
```
