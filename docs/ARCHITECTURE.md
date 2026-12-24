# Architecture

How reIDM is put together: the pieces, how a download travels through them, how the engine
works, and what keeps the local service safe.

- [The pieces](#the-pieces)
- [How a browser download reaches reIDM](#how-a-browser-download-reaches-reidm)
- [The download engine](#the-download-engine)
- [Persistence](#persistence)
- [Security model](#security-model)
- [Source map](#source-map)

## The pieces

```mermaid
flowchart LR
  subgraph Browser
    CS[content.js<br>click interception]
    SW[service-worker.js<br>download takeover]
    GR[grabber page]
  end
  subgraph reIDM
    D[reidm daemon<br>engine + service]
    H[reidm-host<br>native-messaging helper]
    G[reidm-gui<br>desktop window]
    C[reidm CLI]
  end
  CS --> SW
  GR --> SW
  SW -- "HTTP 61002 /ext/*" --> D
  SW -- "native messaging: launch" --> H
  OX[Prism / Mister / Awesome<br>extensions] -- "native messaging:<br>their own protocols" --> H
  H -- "starts; /ext/add, /api/offers" --> D
  G -- "HTTP 61002 /api/* + token" --> D
  C -- "HTTP 61002 /api/* + token" --> D
```

| Component | What it is |
|---|---|
| **`reidm daemon`** | The service: the download engine, the HTTP API and web view on port 61002. Everything else is a client of it. |
| **`reidm-gui`** | The desktop window (egui). It polls `/api/downloads/rows` twice a second while something downloads, less often otherwise, and renders it; every button is an API call. Starts the service if it isn't running. |
| **`reidm` CLI** | The same binary as the service, with commands that call the API ([CLI.md](CLI.md)). `reidm mcp` is the same calls as an MCP server for AI agents ([AI_AGENTS.md](AI_AGENTS.md)). |
| **`reidm-host`** | The native-messaging helper the browser runs. For reIDM's extension (`com.zektopic.reidm`) it does one thing — start the service. Registered under Prism's, Mister Download Manager's and Awesome Downloader's host names (where those apps aren't installed), it translates their extensions' messages into the service's `/ext/add` and `/api/*` requests ([below](#other-download-managers-extensions)). |
| **reIDM's extension** | `extension/`, a Manifest V3 extension for Chromium browsers and, through a build of its own, Firefox ([BROWSER_INTEGRATION.md](BROWSER_INTEGRATION.md)). |

All four programs run as the user, not as a system service, and talk to each other over `127.0.0.1`
only. Remote control, when it is on, also answers the local network, and torrents have a port of their
own.

## How a browser download reaches reIDM

There are two paths, layered so that nothing slips through. Both end at the same endpoint,
`POST /ext/add`, with the cookies the extension read for that one address.

**Click interception** (`content.js`). A plain left click on a link whose address names a type
on the capture list is stopped before the browser follows it and sent to the service worker,
which asks reIDM to take it (`verify` + `refuse_html`). If reIDM refuses — the link is a web page,
or it can't be reached — the click is replayed for the browser.

**Download takeover** (`service-worker.js`). Every other download reaches Chrome's downloader,
and is taken from there before anything is saved:

```mermaid
sequenceDiagram
  participant P as Page
  participant C as Chrome downloader
  participant E as Extension
  participant R as reIDM
  P->>C: navigation or click starts a download
  C->>E: onDeterminingFilename (download held)
  E->>C: pause()
  E->>E: keep it? (POST, blob:, incognito, rules)
  E->>R: POST /ext/add {url, cookies, referer, UA, verify}
  R->>R: GET Range: bytes=0-0 with those cookies
  alt reIDM can fetch it
    R-->>E: 200 {ok, id}
    E->>C: cancel() + erase()
    E->>C: suggest() (releases the held callback)
  else reIDM can't
    R-->>E: 400 {error}
    E->>C: suggest() + resume()
    Note over C: the browser downloads it as if reIDM weren't there
  end
```

Holding `onDeterminingFilename` is what makes this invisible: Chrome decides the file name before
it shows the download bubble, opens a *Save as* dialog or writes the file, so a download that is
cancelled while held leaves nothing behind. The extension must call `suggest()` for every
download it holds, on every path, or Chrome waits forever; the code is structured around that.

If the service isn't running, the extension asks `reidm-host` (`{"cmd":"launch"}`) to start it.
The helper starts `reidm daemon` detached from the browser — in its own process group on Unix,
and outside the browser's job object on Windows, where Chrome would otherwise kill it along with
the helper — and answers once the service accepts connections (it waits up to 12 seconds). The
extension then sends the download again. Meanwhile the browser's download stays paused and
held, so nothing is lost either way.

Downloads that stay with the browser on purpose — form submissions, `blob:`/`data:`, other
extensions' downloads, Alt+click, excluded sites, incognito — are listed in
[BROWSER_INTEGRATION.md](BROWSER_INTEGRATION.md#what-always-stays-with-the-browser).

**Media and the resource grabber.** The service worker registers `inject.js` as a content script in
the page's own JavaScript context, where it can see the page's `fetch`/XHR responses — player data, HLS and
DASH manifests — which `chrome.webRequest` can't read. It reports what it sees and never changes
a request. The grabber page asks every frame's content script for links, images, media and the
page's `performance` resource entries, merges in what the service worker saw on the network, and
sends the selection to `/ext/add-batch`.

**Videos that need a player to resolve (YouTube).** The page's own addresses are scrambled or
missing, so the extension sends `/ext/add` the *page* and a yt-dlp format selector (`media`)
instead of a file address. The engine runs such a download through yt-dlp instead of its own
connections (`media.rs`): it fetches yt-dlp (and Deno, and on Windows ffmpeg) into `tools/`,
checked against each release's published SHA-256 and tried before it takes an older copy's place (`tools.rs` lists them
and updates them on request), and runs it with a progress template it can
parse, a cookies file made from the browser's cookies, and the page after `--`. yt-dlp reports
the file name before downloading and the final path after merging; progress goes into the same
fields as any download's. Stopping kills yt-dlp's whole process tree (its process group on Unix,
`taskkill /T` on Windows); resuming runs it again and it carries on from its `.part` files.

### Other download managers' extensions

From 0.9, `reidm-host` also answers the browser extensions of Prism, Mister Download Manager and
Awesome Downloader. Each extension finds its app through a native-messaging host of the app's
name; the service registers `reidm-host` under those names at every start
(`install::ensure_other_hosts`), **only where the app itself isn't installed**: a manifest that
names an existing program other than `reidm-host` — in the user's folder, the system's, or (on
Windows) the HKCU or HKLM registry in either view — is left alone; one naming a program that is
gone is replaced and kept as `.json.before-reidm`. Turning the option off removes only reIDM's.

```mermaid
flowchart LR
  P[Prism extension] -- "dev.prism.host" --> H
  M[Mister extension] -- "com.misterdownloadmanager.host" --> H
  A[Awesome Downloader extension] -- "com.awesome.downloader" --> H
  H[reidm-host<br>compat::Caller] -- "/ext/add (+ within_ms)" --> D[service]
  H -- "/api/media/info, /api/offers, /api/window/show (token)" --> D
  D -- "show, offers in /api/status" --> G[window: Links from the browser]
```

The browser passes the caller's identity (Chromium: the extension's origin; Firefox: its add-on
ID); `compat::caller` maps it to a protocol, and each message is answered on a thread of its own
(Prism's extension keeps one connection open and correlates answers by `id`). The translations,
in `crates/reidm-host/src/compat/`:

- **Prism** (`prism.rs`, its documented protocol 1): `hello`/`status` check the extension in and
  hand over reIDM's file types; `download` becomes `/ext/add` with `verify` and `within_ms` under
  the extension's 5 s limit; `batch` becomes an offer; `probeVideo` lists heights from
  `/api/media/info`; `video` adds the chosen quality or stream; `open` shows the window.
- **Mister** (`mister.rs`): `hello`/`rules` are answered without starting the service; a bare
  `url` is a download; `links` an offer; `video` downloads the best quality; the sites its popup
  excludes or hides the button on are kept in `other-extensions.json` in the data folder.
- **Awesome Downloader** (`awesome.rs`): `download` only (it captures nothing); YouTube choices,
  sent as the player's expiring stream addresses or a SABR session, become yt-dlp downloads of the
  same video by the same format numbers.

Links a page offers wait in the service's memory (`offers.rs`) — at most 20 lists of 5,000 links,
for an hour — until the window's *Links from the browser* takes or dismisses them. The window
marks its own `rows` polls with `X-Reidm-Window`, which is how `/api/window/show` knows whether
to ask the open window forward or let the host start one.

### aria2 RPC and Click'n'Load

Two more listeners, each off by default and each on `127.0.0.1` only, started, stopped and
restarted by `listeners.rs` as their settings change (a listener turned off stops answering on the
connections it already has, too):

- **aria2 RPC** (`aria2.rs`, port 6800): aria2's JSON-RPC over HTTP and WebSocket, written from
  aria2's manual, mapped onto the `Manager`. Speeds are worked out from progress between calls;
  the WebSocket sends aria2's notifications from a once-a-second look at the list.
- **Click'n'Load** (`cnl.rs`, port 9666): the form posts link sites make. The links become a list
  in *Links from the browser* (`offers.rs`), never downloads, because any web page can post them.

## The download engine

`reidm-core` holds the engine; one `Manager` owns the list, the settings and every running
transfer.

**Adding.** An address is normalised to a key (query parameters sorted, fragment dropped). A key
already in the list resumes or reports that download rather than adding a copy. New downloads
are `Queued` and go to the back of the queue (`Item.order`); `pump()` starts queued downloads,
lowest `order` first, while fewer than *downloads at the same time* are running, reserving the
slot under the same lock that checks it, so two callers can't start the same download twice.
Moving downloads in the queue (`queue.rs`) changes the `order` of only those that change place.

**Probing.** The first request is `GET` with `Range: bytes=0-0`. A `206` with a total size
means the server serves ranges; the answer also gives the file name (`Content-Disposition`), a
strong `ETag`, `Last-Modified` and the content type. The connection is dropped after the
headers. (A `416` means an empty file.) When the extension asked for a check, this probe is
done before the download is accepted, and reused to start it.

**Segmentation.** A resumable file of 1 MiB or more is cut into one range per connection.
Each connection *claims* a range, streams it to its offset in the part file, and claims another
when it's done. When nothing unclaimed is left, a connection splits the range with the most
remaining bytes — taking its second half, if that half is at least 256 KiB — so fast
connections keep working until the end instead of waiting for the slowest one. A server that
answers extra connections with `429`/`503` just ends up with fewer: the refused connection hands
its range back to the others, and every 30 seconds the download tries to get back to its full
number of connections. A connection that breaks off after making progress carries on from where
it got to without using up a retry; only failures that get nowhere count towards the retries.

A connection collects what it receives into a buffer (`write_buffer_kib`, 256 KiB by default, or
a second's worth when it is slow) and writes that at its offset with a positional write on the
blocking pool; the bytes count as downloaded only once the write has returned. A request that
gets no answer within `connect_timeout_secs` (30), or a body that goes quiet for
`idle_timeout_secs` (60), is retried, and Pause wakes a connection whatever it is waiting on — the
server, or the speed limit. The performance presets (`settings.rs`, `Performance::apply`) set the
connections, downloads at once and this buffer together.

**Network.** Every request goes through one `reqwest` client built from the settings: the proxy
(`system`, `none` or a manual HTTP/HTTPS/SOCKS5 one with a bypass list) and the two time limits.
A change builds a new client; a running download takes it at its next connection. It trusts the web's
certificates, built in, and the system's own, read when a client is built (FTPS likewise). yt-dlp is
given the proxy in a private options file (never on its command line), and torrents' peer
connections go through a SOCKS5 proxy when asked, from the next torrent session.

**Site logins** (`signin.rs`, setting `sign_ins`) belong to a site: scheme, host and port together. The
header is made for each run from the address as it is then and isn't stored with the download, so a new
address or a debrid service's link doesn't take it along. The client takes it off when a request is sent on
to another host or port, and doesn't follow a redirect from `https` to `http` on the same port, which it
would otherwise answer with the password.

**Space.** Before a download starts, and with each checkpoint while it runs (every 10 s for videos
and torrents, whose writes reIDM doesn't see), `space.rs` checks that what is still to be written
fits on its drives above `min_free_space_mib` — space already reserved for the part file counts as
written, and a download folder on another drive needs the whole file for the final copy. If not,
the run stops like a Pause (everything written is kept and recorded), the download is `Paused`
with `waiting_for_space` and a note saying how much more free space it needs, and every 30 s the downloads waiting
for space that now fit — counted against each drive's free space in queue order — are queued
again.

**Checksums.** A download given a checksum is hashed (MD5, SHA-1, SHA-256 or SHA-512) on the
blocking pool once it is in place; a mismatch fails the download and keeps the file. Resuming it
hashes the file again instead of downloading.

**Correctness checks.** Range requests carry `If-Range` with the strong `ETag` from the probe,
so a server whose file has changed answers with the whole new file (`200`) instead of the range.
Every answer's own ETag (its date, where there is none) is compared too, since not every server heeds
`If-Range`. No byte of an answer that names another version is written. Several machines behind one
address may each name the same file differently, so the connection asks again, up to 8 times: the
machine whose name the download has will answer one of them. If it was seen again after another had
answered, the others' answers only cost a try; if not, or if the total size differs, the download
stops with *the file changed on the server*. Nothing is concluded from the bytes being alike, unless the user says that it is the same file
(`Manager::same_file_after_all`).

A server that answers a range with the whole file, or `416`, though it is the same version, doesn't
serve that part: the range goes to the others, as for a refused connection. A run that began with
nothing and has nothing from further on in the file (at most half of it, from the start) then starts
over with one plain request (`Manager::fetch_whole`), whose one answer needs no other. A response that starts at a
different byte than the one asked for is rejected before anything is written. Responses are
never transparently decompressed: the bytes on disk are the bytes the server stores.

**Failures.** A failed connection is retried `retries` times (5; 0 for ever), waiting
`retry_wait_secs` (3) first and twice as long each time, up to a minute; a connection that
delivers nothing for `idle_timeout_secs` counts as failed. A run's first request is repeated the same
way. `Retry-After` is followed, up to 5 minutes. Errors that retrying can't fix (a changed file, a
disk error, a refusal) stop the download at once.

What a server answered instead of the file, or that it didn't answer, is a `Trouble` (`trouble.rs`): a
type that says whether the cause may pass, and the one place that puts it in words, with what to do
and never with the address. A run that ends in one that may pass leaves the download `Paused` with
`Item::retry`, the time it is started again (`again.rs`, five times in two hours, setting
`retry_failed`); a task looks every 15 seconds. Only the service does this: elsewhere (`reidm get`)
nobody would start it, so it fails.

**Speed limits.** A token bucket (half a second of burst) shared by every connection of every
download enforces the global limit; each download has its own bucket for its own limit; a named
queue with a limit has one bucket its running downloads share; and a connection waits for each
that applies. Changing a limit applies to transfers already running.

**Scheduler.** A task checks every 15 seconds whether a schedule's start or stop time was
crossed since the last check — in local time, on the selected days — and starts or stops that
queue: *Download Later*'s (`settings.schedule`), then each named queue's (`settings.queues`). A
stop time before the start time means the next morning. Missing a start while asleep starts the
queue on waking, unless the stop time also passed.

**Statistics and holds.** Every three seconds a task adds what each running download received
since the last look (and each run adds its last bytes as it ends) to today and to its site; files
finished and failed are counted as runs end. The same task works out whether downloads should be
held — the connection metered (asked once a minute, when the option is on), or the day's or month's
bytes at the data quota. Holding stops each running download with `requeue` set, so it goes back
to *waiting* when it stops, and makes `pump()` start nothing; lifting the hold just pumps.
`/api/status` gives the reason. **Cookies:** every add path (`add`, `add_many_with`,
`add_checked`) drops the request's cookie first unless `browser_cookies` allows its host.

**Debrid.** When a plain HTTP download starts and an account is on, `run()` asks which enabled
account's service lists the link's host (lists fetched once per six hours per service) and, if one
does, that service's API for a direct link; the run then probes and fetches the direct link with
the host's cookies, Referer and authorization dropped, while the list keeps the host's link (also
re-applied after the probe reloads the item). A refusal fails the download with the service's
reason. The direct link's server name, or else the service's file name, names the file.

**Feeds.** The scheduler's tick also checks each enabled feed whose `every_mins` has passed since
its last check (`feeds_due`), one task per feed, never two at once for one feed. A check fetches
the feed (8 MiB at most), reads it with `quick-xml` (RSS 2.0, RSS 1.0, Atom), and marks every entry
whose key (guid/id, else link, else title) it hasn't seen; the first check for an address stops
there unless `take_existing`. New matching entries are added oldest first, with the feed's queue
and folder. `feeds.json` keeps per feed the address the keys belong to (a new address starts
again), the last 2,000 keys, when it was checked, its last error and the last 20 it took.

**Queues.** *Download Later* is queue 1: `Item.scheduled` with no `Item.queue`. A named queue is
`scheduled` plus `queue: Some(n)`, n ≥ 2, defined in `settings.queues` with its schedule, a shared
speed limit and `max_concurrent`. `pump()` steps over a waiting download whose queue already runs
its `max_concurrent`, and gives the ones it starts the queue's shared limiter. Deleting a queue
from the settings moves its downloads to *Download Later* in the same update; a download that
finishes leaves its queue.

**Power.** Once a second the service looks at whether anything transfers (`power.rs`). While
something does, and for 30 s after, it holds the system's sleep inhibitor (`keep_awake`; also
while seeding with `keep_awake_seeding`): a `systemd-inhibit --what=sleep … cat` child on Linux and
`caffeinate -i -w <pid>` on macOS — each ends by itself if reIDM dies, `cat` when reIDM's end of its
input pipe closes — and a thread holding `SetThreadExecutionState(ES_SYSTEM_REQUIRED)` on Windows.
The same look runs the when-done countdown: once something has run since an action was chosen
and nothing is running or queued, 60 s, then the list is saved and the action done — `exit`
through the service's shutdown, the others through the system (`PowerActions`). Both the
inhibitor and the actions are traits, faked in the tests.

## Persistence

| File (in the data folder) | Written |
|---|---|
| `downloads.json` | the list, including each range's progress: within 2 seconds of a change (longer for a list that takes long to save, up to 30 s), at once for adds, removals and status changes (mode 0600: it holds cookies) |
| `downloads.json.bak` | the previous copy of the list, kept by each save |
| `settings.json` | on every settings change (mode 0600, with a `.bak` as well) |
| `api-token` | at service start (mode 0600); removed at shutdown |
| `browser-extension/` | synced from the bundled extension at service start |
| `gui.json`, `window.ron` | the window's preferences; its size, place and columns |
| `stats.json`, `feeds.json` | the statistics; what each feed has seen and taken (mode 0600) |
| `hosts.json` | each server's connection limit, as learnt |
| `starts` | at service start, the starts in a row that ended in a crash; removed after 5 minutes, or at shutdown |
| `other-extensions.json` | choices made in other managers' extensions |
| `reidm.log`, `reidm.log.1` | the service's log (mode 0600), 5 MB each at most |
| `daemon.lock` | held while the service runs, so that a second one for this folder exits |
| `get/` | the list and part file of each `reidm get` that hasn't finished |

The list lives in memory behind one lock (`store.rs`), its items copy-on-write. Whatever changes
it through that lock moves the revision (`Manager::revision`, for clients polling for changes) on
and schedules a save; one thread does the saving. Taking an item for writing also records its id
against the new revision (`Manager::changed_since`, the last 65,536 ids), so the service's row
cache serialises only the rows that changed — with running downloads, whose progress moves the
revision without such a record, always counted as changed. The saver waits up to 25 times as long
as the last save took (2–30 s) for more changes, so a long list costs at most a few per cent of a
core to keep on disk. It copies the list's pointers under the lock and
serialises and writes outside it, so a list of thousands never holds up the service while it is
written. A save goes to a temporary file, which is flushed to the disk, then renamed over the old
one; the old one becomes `.bak` (a hard link), and the folder is flushed too. On start, a damaged
list or settings file is kept aside as `<name>.corrupt-<time>` and its `.bak` used; with neither,
reIDM starts empty and says so (`Manager::warnings`). A file that exists but can't be read is an
error instead, since saving an empty list over it would destroy it. `Manager::flush` writes
what is pending at once and waits for it, for shutting down.

The data being downloaded goes to `<id>-<file>.reidm` in the temporary folder. With none set that
is `parts/` in the data folder, or for a download to another drive `.reidm-parts` in the download
folder there (`Manager::unfinished_dir`): nothing is written twice, and the system's drive isn't
filled. `parts/` is used all the same when that folder can't be made or written to, and on FAT and
exFAT, which fill a file with zeros up to where it is written. The folder is removed when it is
empty. Where a download's data is, is settled when it first runs and recorded in the list, so
changing the temporary folder does not orphan it. It is given its full size when the size is known: on Linux the space is
reserved (`fallocate`), so a disk too small for it says so at once; on Windows the file is made
sparse first, or NTFS would fill everything below the first write with zeros before that write
returns. When complete it is moved to its folder with a rename that refuses to replace anything:
a file that has appeared there since (the browser's own copy, one the user saved) is kept, and the
download takes the next free name. Across drives it is copied beside its destination under a
temporary name first. Only *Redownload* of a finished download replaces that download's own file.
The finished file is marked as downloaded from the internet — `Zone.Identifier` on Windows,
`com.apple.quarantine` on macOS — as the browser would have marked it. The folder is
its type's (`category.rs`: the user's own categories and further types first, then Compressed, Documents, Images,
Music, Programs, Video, else the download folder), chosen from the likely name when added and again from the server's name after
the probe. A part file already beside its final file (from before 0.6) is used where it is.

Opening a list marks what was running or queued as paused; the service then queues it again
(`carry_on.rs`, setting `continue_at_start`), except in a queue whose hours it is not, and starts it
after the first look at the connection and the data quota. A start that lasted under 5 minutes and
ended without a shutdown counts as a crash; after three in a row nothing is queued, and a warning
says why. Progress reaches the list only through a
checkpoint (every 3 seconds, and when a run ends), which reads the ranges, flushes the part file to
the disk, and only then records them: every byte the list counts was written before that flush.
So a crash, a power cut or a full disk can cost the last few seconds, never a hole in the file.
Before resuming, the engine still checks that the part file is at least as long as the progress
recorded; if not — the part file was deleted or truncated — it starts that download over.

## Security model

The service accepts downloads, reads cookies passed to it, and writes files, so who may talk to
it matters. Its rule: **the local user may; web pages may not.** Any web page can send requests
to `127.0.0.1`, so each entry point says how it tells the two apart.

| Entry point | Who is let in | How |
|---|---|---|
| `/api/*` (port 61002) | the window, the CLI, your scripts | a random token, new at every start, in a file only your user can read, sent as `X-Reidm-Token` and compared in constant time. The `Host` must be `127.0.0.1:61002`/`localhost:61002`/`[::1]:61002` (stops DNS rebinding) and any `Origin` must be the service's own. |
| `/` (the web view) | the browser tab `reidm ui` opens | the page itself is served to anyone on this computer and holds no token. `reidm ui` puts a code after the `#` of the address it opens; the tab trades it for the token (`POST /api/page-token`), and the code works once, for two minutes. It isn't the token itself because other users can read a program's command line. `Host` and `Origin` checks as above; `frame-ancestors 'none'` so no page can frame it. |
| `/ext/*` (port 61002) | reIDM's browser extension | the same `Host` rule as `/api/*`, and an `Origin` that is a browser extension, or no `Origin` at all. Browsers set `Origin` themselves; a page can't claim an extension's origin, and can't leave its own off. CORS preflights are answered only for extension origins, so a page can't even send the JSON request. A ping a browser marks `Sec-Fetch-Site: cross-site` (an `<img>` on a page) is answered but not counted as the extension checking in. |
| `reidm-host` | reIDM's extension | the native-messaging manifest lists exactly one extension ID in `allowed_origins`; the browser refuses every other caller, and the host itself refuses to start the service for any caller but that one. It can start the service and answer a ping, nothing else. |
| aria2 RPC (off by default) | programs, aria2 add-ons, AriaNg | a secret (32 hex digits, made when turned on; ≥ 16 characters) in every call, compared in constant time; `Host` must be the loopback name and port (DNS rebinding); an `Origin` other than an extension's is refused unless *Let web pages use it* is on. Off, the port is closed and open connections are refused. |
| Remote control (off by default) | devices on the local network | the peer's address must be loopback, private, link-local or CGNAT (checked per request, so a router's port forwarding can't bring the internet in; a proxy or tunnel on the same machine does look local); a password kept as a salted PBKDF2-SHA256 hash, checked in constant time, five wrong ones a minute per address; a random session cookie, `HttpOnly`, `SameSite=Strict`; every change needs `X-Reidm-Remote` (a preflighted header never answered) and a same-page `Origin`. It can add, pause, resume, restart and remove (finished files kept) — nothing that opens or deletes files, changes settings or stops the service. |
| Click'n'Load (off by default) | any web page, by design | none: what it can do is put links in *Links from the browser*, which download nothing until the user picks them; lists are bounded (20 × 5,000, an hour). The encrypted form's key function is parsed for a literal, never run. |
| `reidm-host` under another app's name | that app's extension | each manifest lists only that extension's IDs (for Awesome Downloader's unpacked build, the IDs found to be it in the browsers' profiles). The host decides the protocol from the caller the browser names and refuses anyone else; what it may ask of the service is what the extension endpoints allow anyway, plus listing qualities, offering links (which download nothing until the user picks them in the window) and bringing the window up — the last three with the token, which it reads as the window does. Links offered keep their cookies in the service, never in the window. |

What this does and doesn't protect against:

- A **web page** can't add downloads, read the list, change settings or learn the token: it
  can't read the token file, and the browser won't let it fake the headers the checks rely on.
- A **program running as you** can do all of these. It could read the token file anyway, just
  as it could read your browser's cookies; reIDM doesn't try to defend your account against
  itself. Note that the `Origin` checks are no barrier to a local program, which can send any
  header it likes — they exist to tell web pages apart.
- **Other users** on the same machine can't read your token (mode 0600 on Unix; on Windows the
  data folder is in your profile), so they can't use `/api/`. They *can* reach the extension
  endpoints, which can't tell a local program from the extension, and so could add downloads to
  your list — but not pause, remove or delete any. On a personal machine it doesn't arise; on a
  shared one, bear it in mind.
- **A program after each download** (off by default) is chosen with the token only: `/ext/*`, remote control,
  aria2 RPC and a restored backup have no way to it. Once chosen, whoever can add a download decides what
  it is started with: a finished file and its name, as one argument, without a shell.
- **Cookies.** The extension reads cookies only for the address it is handing over, only when it
  hands it over. reIDM keeps them with the download so it can resume, never returns them from
  the API, and never writes them into exports.
- **Downloads go where you said.** Server-supplied file names are sanitised — path separators,
  `..`, reserved Windows names and control characters are removed — so a server can't place a
  file outside the download folder.
- **Updates.** reIDM checks GitHub for a newer release and tells you; it never downloads or runs one by itself.
  When asked (`update.rs`), the window fetches the installer over HTTPS from `Zektopic/reIDM`'s releases only, into
  `update/` in the data folder (readable by the user alone), and checks it against the SHA-256 that GitHub's API gives
  for the file. A second press checks it once more and opens it: Setup on Windows, the disk image on macOS, the system's own
  package installer for the `.deb`; reIDM never asks for administrator rights itself. This guards against a file damaged or
  swapped on its way, or changed on the disk. It doesn't guard against somebody who can publish releases of the
  repository, since the digest comes from the same place as the file: that needs signed installers, which reIDM hasn't.

## Source map

| Path | |
|---|---|
| `crates/reidm-core/src/lib.rs` | the engine: `Manager`, probing, segmentation, retries |
| `crates/reidm-core/src/store.rs` | the list in memory, its saver thread, and crash-safe loading and saving |
| `crates/reidm-core/src/disk.rs` | positional writes, preallocation, the no-replace rename, Mark-of-the-Web, free space |
| `crates/reidm-core/src/settings.rs` | the settings, their patch, the performance presets and the proxy |
| `crates/reidm-core/src/queue.rs` | the queue's order and moving downloads in it |
| `crates/reidm-core/src/space.rs` | the not-enough-space pause and its retry |
| `crates/reidm-core/src/checksum.rs` | expected checksums and hashing files |
| `crates/reidm-core/src/power.rs` | the sleep inhibitor and the when-done countdown and actions |
| `crates/reidm-core/src/limiter.rs` | the token-bucket speed limiter, shared by every download (videos and torrents charge their bytes to it) |
| `crates/reidm-core/src/schedule.rs` | the scheduler's time windows |
| `crates/reidm-core/src/lists.rs` | batch patterns |
| `crates/reidm-core/src/torrent.rs` | torrents through [librqbit](https://github.com/ikatson/rqbit): one session for all, matched to the list by info hash; downloading, seeding to the share ratio, and the session's records in `torrents/` |
| `crates/torrent-hash` | the hashes librqbit checks torrents with, in Rust, in place of a crate of the same name that takes them from AWS-LC, a C library (`[patch.crates-io]` in `Cargo.toml`) |
| `crates/reidm-core/src/cut.rs` | a part of a video, from one time to another: read, checked, and named for yt-dlp |
| `crates/reidm-core/src/media.rs` | video downloads through yt-dlp: fetching and checking yt-dlp, Deno and ffmpeg, running yt-dlp, its progress, stopping it |
| `crates/reidm-core/src/grabber.rs` | the site grabber, URL-list parsing |
| `crates/reidm-core/src/listing.rs` | a whole folder: "Index of" pages and FTP folders, and where their files go on disk |
| `crates/reidm-core/src/update.rs` | the release check |
| `crates/reidm/src/main.rs` | the CLI and service start-up |
| `crates/reidm/src/web.rs` | the HTTP API, extension endpoints and web view |
| `crates/reidm/src/install.rs` | native-messaging registration, extension staging |
| `crates/reidm-host` | the native-messaging helper; `compat/` translates other download managers' extensions |
| `crates/reidm/src/offers.rs` | links from the browser waiting to be picked |
| `crates/reidm/src/remote.rs`, `assets/remote.html` | remote control from the local network |
| `packaging/docker/Dockerfile` | the service alone, for a server or NAS |
| `crates/reidm/src/mcp.rs` | `reidm mcp`, the MCP server for AI agents |
| `crates/reidm/src/lookups.rs` | video look-ups for a quality menu that asks, polls and picks |
| `crates/reidm-core/src/hosts.rs` | each server's connection limit, as learnt from its refusals |
| `crates/reidm-gui/src/i18n.rs`, `crates/reidm-gui/i18n/*.json` | the window's languages: `tr`/`trf`, the catalogs (English → language), the system language, a CJK font when needed |
| `crates/reidm-gui/src/opened.rs`, `links.rs` | links and `.torrent` files from outside (`reidm-gui <link>`, `reidm://add?url=…`): what is taken from them, and handing them to the window that is open; registering reIDM for them with the desktop |
| `crates/reidm-gui/src/opens.rs` | which finished files may open by themselves |
| `crates/reidm-gui/src/app/look.rs` | the window's look: the columns, colours and sounds windows, the mini window, speed history and its graph |
| `crates/reidm-gui/src/room.rs` | how much room a folder's drive has, and whether a download of a known size fits |
| `crates/reidm-gui/src/ticks.rs` | long lists of tick boxes: ranges with Shift, the filter, All / None / Invert |
| `crates/reidm-gui/src/taskbar.rs` | the progress on the taskbar button (Windows) or in the dock (Linux, over D-Bus) |
| `crates/reidm-gui/src/sound.rs` | the chime (a WAV made in code), and playing a sound through the system's player |
| `crates/reidm-core/src/stats.rs` | statistics: bytes per day and per site, files finished and failed (`stats.json`) |
| `crates/reidm-core/src/recording.rs` | *Stop and keep*: ends the recording of something live and makes it the finished file |
| `crates/reidm-core/src/dial.rs` | connecting to whichever of a server's addresses answers first, for FTP and the meter; the HTTP library races IPv6 and IPv4 by itself |
| `crates/reidm-core/src/meter.rs` | the speed limit for what ffmpeg fetches: a small proxy on this computer, for one run and with a password of its own |
| `crates/reidm-core/src/network.rs` | whether the connection is metered, as Windows or NetworkManager says |
| `crates/reidm-core/src/debrid.rs` | debrid accounts: each service's API for a direct link, its account answer and its hosts list |
| `crates/reidm-core/src/gallery.rs` | image galleries: gallery-dl fetched and checked, its `--resolve-json` listing read into named files, each added as a download |
| `crates/reidm-core/src/feeds.rs` | RSS and Atom feeds: reading them, the filter, what each feed has seen and taken (`feeds.json`) |
| `crates/reidm-core/src/hf.rs` | AI models from Hugging Face: the Hub's file list, the pick, SHA-256 checksums |
| `crates/reidm-core/src/ftp.rs` | FTP and FTPS downloads: several sessions, one range each (`REST`), or one connection for small files and servers without `REST`; size and date checked on resume |
| `crates/reidm-core/src/extract.rs` | extracting finished archives (ZIP, tar.gz; 7-Zip for the rest and for those with a password, which it is told on its standard input) |
| `crates/reidm-core/src/mirrors.rs`, `metalink.rs` | one file on several servers: the next takes over, joined only under a checksum; Metalink files |
| `crates/reidm-core/src/certs.rs` | certificates the user allowed for one server, by fingerprint, after the usual check has refused them |
| `crates/reidm-core/src/sysproxy.rs` | Windows' proxy settings and proxy script, asked of WinHTTP |
| `crates/reidm-core/src/webseed.rs` | web seeds: the pieces of a torrent nobody shares from its web site, each checked before it is written and all again by the engine |
| `crates/reidm-core/src/relocate.rs` | moving downloads to another folder: a rename, or to another drive a copy that is compared before the original goes |
| `crates/reidm/src/aria2.rs`, `cnl.rs`, `listeners.rs` | aria2 RPC, Click'n'Load, and starting/stopping them with their settings |
| `crates/reidm-gui` | the desktop window |
| `extension/` | reIDM's browser extension |
| `tools/capture-test.mjs` | the real-browser test suite ([BUILDING.md](BUILDING.md#the-real-browser-tests)) |
