# HTTP API

The reIDM service offers its downloads, queues and settings as a small JSON API on
`http://127.0.0.1:61002`. The desktop window, the web view and the `reidm` command all use it;
so can your scripts.

- [Authentication](#authentication) · [Errors](#errors)
- [Downloads](#downloads) · [Adding](#adding) · [Controlling](#controlling) ·
  [Queue order](#queue-order) · [Checksums](#checksums) · [Not enough space](#not-enough-space) ·
  [Refreshing an address](#refreshing-an-address) · [Connections](#per-download-connections) ·
  [Speed limit](#per-download-speed-limit)
- [Queues](#queue) · [Settings](#settings) · [Status](#status) ·
  [When everything is done](#when-everything-is-done) · [Export and import](#export) ·
  [Statistics](#statistics) · [Servers' connection limits](#servers-connection-limits)
- [Videos](#videos) · [Video look-ups](#video-look-ups) · [Torrents](#torrents) ·
  [Site grabber](#site-grabber) · [Image galleries](#image-galleries) · [RSS feeds](#rss-feeds) ·
  [Debrid accounts](#debrid-accounts) · [AI models](#ai-models)
- [Browser-extension endpoints](#browser-extension-endpoints) ·
  [Links to pick from](#links-to-pick-from) · [aria2 RPC](#aria2-rpc) ·
  [Click'n'Load](#clicknload) · [The window](#the-window)

The service listens on the loopback interface only. Nothing here is reachable from another
machine, and nothing here is versioned yet: the API follows reIDM's releases.

## Authentication

Every `/api/` request (but [one](#the-web-views-way-in)) needs the header

```text
X-Reidm-Token: <token>
```

The token is random, created each time the service starts, and written to `api-token` in the
data folder — readable only by your user — and deleted when the service stops:

| | Token file |
|---|---|
| Windows | `%APPDATA%\Zektopic\reIDM\data\api-token` |
| macOS | `~/Library/Application Support/com.Zektopic.reIDM/api-token` |
| Linux | `~/.local/share/reidm/api-token` |

Two more rules keep web pages out (a page in your browser can send requests to `127.0.0.1`
too):

- the `Host` header must be `127.0.0.1:61002`, `localhost:61002` or `[::1]:61002`, which defeats
  DNS rebinding (this applies to the [extension endpoints](#browser-extension-endpoints) too);
- if an `Origin` header is present, it must be the service's own (`http://127.0.0.1:61002`).

Command-line tools send no `Origin` and the right `Host`, so the token is all they need:

```sh
TOKEN=$(cat ~/.local/share/reidm/api-token)
curl -s -H "X-Reidm-Token: $TOKEN" http://127.0.0.1:61002/api/downloads
```

```powershell
$h = @{ 'X-Reidm-Token' = Get-Content "$env:APPDATA\Zektopic\reIDM\data\api-token" }
Invoke-RestMethod -Headers $h http://127.0.0.1:61002/api/downloads
```

Request bodies are JSON (`Content-Type: application/json`). Fields not listed are ignored;
optional fields may be left out. Bodies are limited in size: 14.3 MiB where a `.torrent` file
(up to 10 MiB, base64) can ride along (`POST /api/downloads`, `/api/torrent/inspect`), 64 MiB for a
whole list (`/api/import`), 8 MiB for lists of links (`/api/downloads/batch`, `/api/downloads/bulk`,
`/api/offers`, `/ext/add-batch`) and 64 KiB everywhere else; a bigger one is refused with `413` and a
sentence saying so. A batch or bulk request names at most 10,000 downloads.

For a second, throw-away service beside the real one (a test, a measurement), set
`REIDM_UI_PORT` and `REIDM_DATA_DIR`, for both `reidm daemon` and the clients. The browser extension
has the port in its own Options.

### The web view's way in

`GET /` serves the web view without a token in it, because any user of the computer can ask for
that page. `reidm ui` lets a tab in like this; a program of yours can do the same:

- `POST /api/page-ticket` (with the token) answers `{ "ticket": "…" }`, a code for the address
  `http://127.0.0.1:61002/#<ticket>`. A new one replaces the last.
- `POST /api/page-token` with `{ "ticket": "…" }` (no token) answers `{ "token": "…" }` the first
  time, within two minutes; anything else gets `401`.

## Downloads

### `GET /api/downloads`

Every download, in the order they were added. Cookies are never included.

```json
[
  {
    "id": 7,
    "request": {
      "url": "https://example.com/big.iso",
      "referer": "https://example.com/downloads",
      "cookie": null,
      "user_agent": null,
      "filename": null,
      "dir": null
    },
    "path": "/home/me/Downloads/big.iso",
    "size": 40000000,
    "downloaded": 4849664,
    "status": { "state": "Running" },
    "segments": [
      { "start": 0, "end": 4999999, "done": 606208, "finished": false, "active": true },
      { "start": 5000000, "end": 9999999, "done": 606208, "finished": false, "active": true }
    ],
    "resumable": true,
    "added": 1792019963,
    "last_try": 1792019963,
    "finished_at": null,
    "etag": "\"5f3a-1c9\"",
    "last_modified": null,
    "speed_limit": null,
    "scheduled": false
  }
]
```

| Field | |
|---|---|
| `id` | the download's number |
| `request` | what is fetched: address, and the referrer, user agent, file name and folder it was added with |
| `path` | where the finished file goes; while it runs, the data is in the temporary folder, or on the drive it is for ([where](ARCHITECTURE.md#persistence)) |
| `size` | total bytes, or `null` while unknown |
| `downloaded` | bytes so far |
| `status` | `{"state": "Queued" \| "Running" \| "Paused" \| "Done"}`, or `{"state": "Failed", "error": "…"}`: what happened and what to do about it, for people to read; it never contains the address |
| `segments` | the byte ranges (`end` inclusive) and each one's progress; `active` while a connection is writing to it |
| `resumable` | whether the server serves byte ranges |
| `added`, `last_try`, `finished_at` | Unix times, in seconds |
| `server_date` | when the server says the file was last changed, in `GET /api/downloads/rows` (from 0.31); missing when it doesn't say |
| `etag`, `last_modified` | the validators reIDM checks when it resumes |
| `speed_limit` | this download's own cap in bytes per second, or `null` |
| `scheduled` | in the scheduled queue (*Download Later*) |
| `order` | its place in the queue: of the downloads waiting, the lowest starts first (see [Queue order](#queue-order)) |
| `checksum_ok` | `true`/`false` once the finished file has been checked against `request.checksum`; left out when there was none |
| `waiting_for_space` | stopped because a drive is too full; it carries on by itself when there is room (see [Not enough space](#not-enough-space)). Left out when not |
| `retry` | it failed for a reason that may pass (from 0.31): `{"at": 1766480000, "tries": 1, "had": 0}`. While it is `Paused` it is started again by itself at `at`; `tries` counts the failures in a row, `had` is what it had at the last. Left out when not |
| `note` | what a running download is busy with ("looking up the video"), or why one is waiting for space or to be tried again |
| `recording` | `true` while something live is being recorded, which `keep` can end (from 0.33); left out otherwise |
| `queue` | with `scheduled`: the number of its [named queue](#get-apiqueues); left out for *Download Later* |
| `max_connections` | its own number of [connections](#per-download-connections), when one was chosen |
| `active_secs` | the seconds it has spent downloading, over every run |
| `torrent` | a torrent's name, files, peers and what it has shared: see [Torrents](#torrents) |
| `extracted` | how a finished archive's extraction went: see [Controlling](#controlling) |

`request` also has `media`, `torrent` and `checksum`, when the download was added with them.

The transfer rate isn't a field: take two readings of `downloaded` a few seconds apart.

The answer carries an `ETag`. Send it back as `If-None-Match` and, while nothing in the list has
changed (progress included), the answer is `304 Not Modified` with no body — polling an idle
list costs next to nothing.

### `GET /api/downloads/rows`

The list as the window shows it: one small row per download, and after the first request only
what changed. This is what to poll for a long list — a row is about a third the size of an
item, and a poll while one download moves carries one row.

```json
{
  "cursor": "9f2c41d07a3be210-42",
  "full": true,
  "rows": [
    {
      "id": 7, "url": "https://example.com/big.iso", "referer": "https://example.com/downloads",
      "path": "/home/me/Downloads/big.iso", "size": 40000000, "downloaded": 4849664,
      "status": { "state": "Running" }, "added": 1792019963, "last_try": 1792019963,
      "finished_at": null, "resumable": true, "speed_limit": null, "scheduled": false,
      "order": 4294967303, "checksum_ok": null, "connections": 2, "parts": 2
    }
  ],
  "removed": []
}
```

A row has the item's fields except `request` (its `url` and `referer` are lifted out; `media`
too, when set), `segments`, `etag` and `last_modified`; instead `connections` counts the ranges
being written right now and `parts` all of them. A torrent's `torrent` has `files` and `skipped`
as counts rather than the file list, and `folder`, where its files are, when known.

Ask again with `?since=<cursor>` (or `If-None-Match: "<cursor>"`). The answer is then `304`
while nothing changed, or `"full": false` with only the rows that changed in `rows` and the ids
of downloads removed since in `removed`. When the cursor is too old, or from before the service
restarted, the answer is the whole list again with `"full": true`: replace what you had.

Rows carry `order`, `checksum_ok` (`null` when there is no checksum to check) and, when set,
`waiting_for_space` or `retry_at` (when a failed one is started again). The service rebuilds only the rows of the downloads that changed since the
last request (`Manager::changed_since`), so with 50,000 downloads and one running a poll costs
about what it does with five.

### `GET /api/downloads/{id}`

One download with every field, as in `GET /api/downloads` — for its segment map, or a torrent's
files. `404` if there is no such download.

### Adding

#### `POST /api/downloads`

```json
{
  "url": "https://example.com/big.iso",
  "referer": "https://example.com/downloads",
  "filename": "debian.iso",
  "cookie": "session=abc",
  "user_agent": "Mozilla/5.0 …",
  "dir": "/data/isos",
  "later": false
}
```

Only `url` is required. `filename` overrides the server's name; `dir` the download folder;
`later: true` puts it in the scheduled queue without starting it, and `"queue": 2` in
[queue 2](#get-apiqueues) (`400` when there is no such queue).

`"checksum": { "algo": "sha256", "value": "9f86d0…" }` (`md5`, `sha1`, `sha256` or `sha512`; hex,
any case) is checked once the file is in place. A file that differs is **kept** and the download
fails with `checksum mismatch: expected sha256 …, got …` and where the file is; resuming it
checks the file again (for when the expected value was the wrong one), restarting it downloads
it again. A video or a torrent can't be given one (`400`).

`"mirrors": ["https://…", …]` (from 0.32) are other web addresses of the same file, up to 16. When one
gives up, the next that has a file of that size takes over: where the last stopped when there is a
`checksum` to prove that the parts belong together, from the first byte otherwise. The download's
`request.url` is then the address in use, and `request.mirrors` the others.

`"headers": [{ "name": "X-Api-Key", "value": "…" }]` (from 0.33) are any other headers to ask with, for the
address's own host alone; see [Headers](#headers).

`"if_exists"` (from 0.33) says what to do when the folder has a file of that name already: `number` (keep
both, the new one as `name (1).zip`), `ask`, `replace` or `skip`; without it, the setting `if_exists`. With
`ask` and `replace` the download runs under the numbered name too, and only when it is whole, and its
checksum right, does it take the other one's place; not if that file was changed since. While nobody has
answered, the download's `there` is that file: `{ "path", "size", "modified" }`; answer with
[`existing`](#controlling). `skip` answers `400`, or for a name only the server knew, fails the download
saying so. Videos and torrents are always numbered. A batch takes `if_exists` for all of it.

With `"media": { "format": "137+bestaudio/best[height<=1080]" }`, `url` is a page with a video
and reIDM fetches it through yt-dlp in that format (a
[yt-dlp format selector](https://github.com/yt-dlp/yt-dlp#format-selection): letters, digits and
`+/[]<>=!*_.,-:^$~?`, at most 200 characters). Without `filename`, yt-dlp names the file after
the video's title. The same page in two formats, or two parts of its video, is two downloads.

`media` may also be (from 0.31):

| `media` | |
|---|---|
| left out | the page of one video on a site reIDM knows by its addresses (`VIDEO_PAGES` in `reidm-core/src/pages.rs`), or a manifest (`.m3u8`, `.mpd`), is fetched as the video, in the quality set in Options. Not with a `checksum`, nor when `filename` ends in `.html`, `.htm`, `.m3u8` or `.mpd` |
| `false` | save what `url` itself answers with |
| `true` | `url` is a page with a video, whatever its address looks like: in the quality set in Options |
| `"720"` | that, at most 720p. Also `"best"`, and for the sound alone `"mp3"` (or `"audio"`), `"m4a"`, `"opus"`, `"flac"`. `"picture"` is the picture that stands for the video, without the video (from 0.33) |
| `{ "quality": "720", … }` | one of those names with [more fields](#post-apimediainfo) beside it. An object with neither `quality` nor `format` is in the quality set in Options (from 0.33) |

```json
{ "id": 7, "outcome": "new" }
```

| `outcome` | |
|---|---|
| `new` | added |
| `existing` | reIDM already had this address; if it had stopped, it is running again |
| `already_complete` | already downloaded, and the file is still there |

Two addresses that differ only in the order of their query parameters or in their `#fragment`
are the same download.

#### `POST /api/downloads/batch`

Many at once. Each address is reported separately, so one bad address doesn't fail the rest.

```json
{
  "urls": ["https://example.com/a.zip", "https://example.com/b.zip"],
  "referer": "https://example.com/",
  "dir": "/data",
  "later": true
}
```

`filename` is honoured only when the batch holds a single address; `queue` works as for one
address. `media` is for the videos among them: how to fetch those, or `false` to save their pages.

Instead of `urls`, `items` (from 0.33) takes files that each go into a folder of their own under `dir`, or
under the download folder: `[{ "url": "…", "folder": "tool/doc" }]`, as [`/api/folder`](#post-apifolder)
gives them. `folder` can't lead out of `dir`: one with `..` in it is refused, and characters a file system
won't take are replaced.

```json
{
  "results": [
    { "url": "https://example.com/a.zip", "id": 8, "outcome": "new" },
    { "url": "not a url", "error": "invalid URL: relative URL without a base" }
  ]
}
```

### Controlling

| Request | |
|---|---|
| `POST /api/downloads/{id}/pause` | stop it, keeping what has arrived |
| `POST /api/downloads/{id}/resume` | carry on from where it stopped |
| `POST /api/downloads/{id}/keep` | end the recording of something live and make it the finished download (from 0.33); `400` when it isn't `recording` |
| `POST /api/downloads/{id}/same-file` | the user's word that a file which *changed on the server* is the same one, on another of the site's servers: three pieces of what is here are fetched again and compared, and if they are alike the download carries on; `400` says what differs (from 0.32) |
| `POST /api/downloads/{id}/restart` | discard what has arrived and start from the first byte |
| `POST /api/downloads/{id}/schedule` | put it in the scheduled queue (not a finished one) |
| `POST /api/downloads/{id}/unschedule` | take it out of the scheduled queue |
| `POST /api/downloads/{id}/open` | open the file, on the machine running reIDM |
| `POST /api/downloads/{id}/folder` | open its folder (a torrent's own folder, when it has one), on the machine running reIDM |
| `POST /api/certificate` | the certificate that a server is refused for: `{ "url": "https://nas.lan/x" }` (an `ftps://` address too, from 0.33) or `{ "id": 12 }` → `{ "host", "sha256", "why", "changed" }`; `changed` when another is allowed for it. `400` when nothing is wrong with it. Allowing it is the setting `allowed_certificates` (from 0.32) |
| `POST /api/downloads/{id}/extract` | extract a finished archive into a folder beside it, in the background; the download's `extracted` says how it goes: `{ "state": "running" }`, `{ "state": "done", "folder", "files" }` or `{ "state": "failed", "error" }` (from 0.13). With `{ "password": "…" }` that password is tried before the saved ones, and `"remember": true` saves it if it fits (from 0.32). For a split archive any of its volumes will do, and all of them say how it goes (from 0.33). `done` has `"trashed": true` when the archive went to the Trash afterwards |
| `POST /api/downloads/{id}/existing` | what to do about the file that had its name (`there`): `{ "answer": "keep" }` for both, `replace`, or `skip` to remove this download, a finished file into the Trash. `400` when there is nothing to decide, or when the old file can't be replaced: both are kept then (from 0.33) |
| `POST /api/downloads/{id}/stop-moving` | give up a move to another folder (see `relocate` below); the file stays where it was (from 0.32) |
| `DELETE /api/downloads/{id}` | remove it from the list; a finished file stays, what an unfinished one has so far is deleted |
| `DELETE /api/downloads/{id}?purge=true` | remove it, and move its file to the Trash (the Recycle Bin); the partial data is deleted. A file that can't go there is left where it is (from 0.26; before, deleted) |
| `DELETE /api/downloads/{id}?purge=true&for_good=true` | remove it and delete its file outright |

These take no body and answer `204 No Content`; `404` if there is no such download; or `400`
with the reason as text — for example `that download is already complete`.

#### `POST /api/downloads/bulk`

The same actions for many downloads in one request — *Delete completed*, *Start all*:

```json
{ "ids": [3, 4, 9], "action": "remove" }
```

`action` is `pause`, `resume`, `restart`, `remove`, `purge` (remove, files to the Trash),
`purge-for-good` (remove and delete the files),
`schedule`, `unschedule`, `seed`, `stop-seeding`, `extract`, `move` (with `"to"`, see
[Queue order](#queue-order)), or `relocate` and `stop-moving` (from 0.32). `relocate` moves them to the
folder `"dir"`, a full path, never over a file that is there: an unfinished download only changes where
it will go, a finished file is renamed, or to another drive copied in the background, compared and then
deleted where it was. Meanwhile the download has `moving`: `{ "state": "running", "to", "percent" }`, or
afterwards `{ "state": "failed", "error" }` with the file where it was. `stop-moving` gives such a copy
up. Torrents, and videos while they are fetched, are refused. Up to 10,000 ids. The answer is per download:

```json
{ "ok": 2, "failed": 1, "results": [ { "id": 3 }, { "id": 4 }, { "id": 9, "error": "there is no download #9" } ] }
```

### Queue order

#### `POST /api/downloads/{id}/move`

```json
{ "to": "top" }
```

`to` is `top`, `up`, `down` or `bottom`; `204`. Of the queued downloads, the one with the lowest
`order` starts first. `up` and `down` move a download past the next one still to do (finished
downloads never wait in the queue, so they are stepped over); `top` and `bottom` put it before or
after every other. The bulk call's `move` moves a selection as a block, in its own order: `up`
on downloads 3 and 4 of 1–5 gives 1, 3, 4, 2, 5. Only the downloads that change place change.

`before` and `after` (from 0.33) take a `"target"`, the number of another download, and put it, or a whole
selection, right beside that one: `{ "to": "after", "target": 7 }`.

### Checksums

#### `POST /api/downloads/{id}/verify`

```json
{ "algo": "sha256" }
```

→ `{ "algo": "sha256", "value": "9f86d0…" }`, the finished file's checksum worked out now (for
Properties' *Integrity* row; a large file takes a while). `algo` defaults to `sha256`. `400` when
the download isn't finished, or is a torrent of several files.

### Not enough space

Before a download starts, and every few seconds while it runs, reIDM checks that what it still has
to write fits on its drives above `min_free_space_mib`: the drive its unfinished data is on for what is
not yet written (space already reserved for the part file counts as written), and the download
folder's drive for the whole file when that is another drive (the finished file is copied
there). When it doesn't fit, the download stops — keeping everything it has — as `Paused` with
`waiting_for_space: true` and a `note` such as `not enough space on /home/me/Downloads: needs
528.8 MiB more free space, 900.0 MiB free (reIDM keeps 200.0 MiB free; it carries on by itself
when there is room)`. Every 30 s reIDM looks again and starts those that now fit, first in the
queue first,
counting each one started against its drive. Pausing such a download makes it wait for the user
instead; resuming it checks again at once.

#### `POST /api/shutdown`

Stop the service, as *Quit reIDM completely* in the window does. Downloads stop where they are
and continue from there the next time it starts. Answers `202 Accepted`.

With the body `{ "until_opened": true }` (from 0.31) the browser's helper doesn't start reIDM again when a
download comes along: only opening reIDM, or *Start reIDM* in the extension's popup, does.

#### `POST /api/downloads/{id}/play`

An address that plays a film or music while it is downloaded, and after (from 0.31):
`{ "url": "http://127.0.0.1:61002/play/<code>/film.mp4" }`. With the body `{ "open": true }` reIDM opens it in the
system's player too. A download that is paused is resumed. `409`, with the reason, for anything that is no video
or music by its name, and for an unfinished video from yt-dlp, torrent or FTP download.

The address needs no token: its code opens that one download, on this computer, until the service stops. It
answers `Range` requests; bytes that aren't there yet are waited for, and a connection goes to fetch them.

### Headers

#### `GET /api/downloads/{id}/headers`

What a download is asked with (from 0.33). `secret` ones come without their value: `Cookie`, `Authorization`,
and every name reIDM doesn't know to be harmless.

```json
[{ "name": "Referer", "value": "https://example.com/files", "secret": false }, { "name": "Cookie", "value": null, "secret": true }]
```

#### `POST /api/downloads/{id}/headers`

Either `{ "headers": […] }`, all of them in the form above: one left out is no longer sent, and a secret one
whose `value` is `null` stays as it is. Or `{ "paste": "…" }`: `Name: value` lines or a cURL command, which take
the place of those of the same names. A command for another host than the download's is refused. `204`; `400`
with the reason, and then nothing has changed. A running download goes on with the new ones when its server
can resume, else they count from its next start.

They are sent to the address's own host only, and forgotten when the download gets an address on another.
`Range`, `If-Range`, `Host`, `Accept-Encoding` and others that decide which bytes come and how are reIDM's own and
can't be set. Videos take `Referer`, `User-Agent` and `Cookie`; torrents and FTP have none.

### Refreshing an address

#### `POST /api/downloads/{id}/refresh`

Gives an unfinished download a new address for the same file — an expired link, a mirror — and
continues from where it was.

```json
{ "url": "https://cdn.example.com/file.bin?sig=fresh", "referer": "https://example.com/", "cookie": "session=new" }
```

reIDM asks the new address for its size first, while the download carries on, and refuses an
address that serves a different size, or that can't serve byte ranges when part of the file is
already done — leaving the download exactly as it was. Only then does it stop the download, check
once more (it may have got its first bytes meanwhile; if the check now fails, it carries on as
before) and switch it over. The new server's `ETag` is used from then on. `204` on success; `400` with the reason otherwise:

```text
the new address is a different file: it is 123 bytes, the download is 50000000 bytes
```

#### `POST /api/downloads/{id}/refresh-capture`

Makes the *next* download the browser extension hands over the candidate for this download's
new address, for three minutes. If that download is the same file, it becomes this download's
address and the browser doesn't download it a second time; if not, it is added as a normal
download and reIDM keeps waiting. `GET /api/status` reports the waiting download as
`refresh_armed`.

#### `POST /api/refresh-capture/cancel`

Stops waiting. `204`.

### Per-download connections

#### `POST /api/downloads/{id}/connections`

```json
{ "connections": 4 }
```

This download's own number of connections, 1–32, changed at once if it is running: more are
opened straight away, and those over a lower number stop where they are and hand their ranges to
the others. `null` goes back to the setting from its next start. Not for torrents or videos,
whose engines choose their own. `204`. A row carries it as `max_connections`, and the seconds a
download has spent downloading as `active_secs` (for its time taken and average speed).

### Per-download speed limit

#### `POST /api/downloads/{id}/limit`

```json
{ "limit": 524288 }
```

Bytes per second; `null` or `0` removes this download's own cap. It applies immediately, and on
top of the global limit — the lower one wins. `204`.

## Queue

#### `POST /api/queue/start` · `POST /api/queue/stop`

Start every stopped download in the scheduled queue (*Download Later*), or stop every one that
runs. Downloads still start only as slots free up (*downloads at the same time*).

```json
{ "count": 3 }
```

#### `GET /api/queues`

Every queue: *Download Later* first (number 1; its schedule is the `schedule` setting), then each
named queue, with how many unfinished downloads it holds and how many of those run.

```json
[
  { "id": 1, "name": "Download Later", "schedule": { "enabled": false, "start": null, "stop": null, "days": [] }, "speed_limit": 0, "max_concurrent": 0, "downloads": 0, "running": 0 },
  { "id": 2, "name": "Night", "schedule": { "enabled": true, "start": "01:00", "stop": "07:00", "days": [0, 1, 2, 3, 4] }, "speed_limit": 2097152, "max_concurrent": 2, "downloads": 4, "running": 0 }
]
```

Named queues are made, changed and deleted with the `queues` [setting](#settings), all at once.

#### `POST /api/queues/{id}/start` · `POST /api/queues/{id}/stop`

As above, for one queue. `404` for a queue that isn't there.

#### `POST /api/downloads/{id}/queue`

```json
{ "queue": 2 }
```

Move a download into queue 2 (`1`: *Download Later*; `null`: out of every queue). `400` for a
finished download or a queue that isn't there; `204` when done.

## Settings

#### `GET /api/settings`

```json
{
  "default_dir": "/home/me/Downloads",
  "connections": 8,
  "max_concurrent": 4,
  "speed_limit": 2097152,
  "limit_enabled": false,
  "schedule": { "enabled": true, "start": "23:00", "stop": "06:30", "days": [0, 1, 2, 3, 4] },
  "folders": {
    "sort": true,
    "dirs": { "General": "/home/me/Downloads", "Video": "/home/me/Downloads/Video", "Music": "/media/music", "…": "…" },
    "custom": ["Music"],
    "types": { "Video": ["mp4", "mkv", "…"], "…": [] },
    "temp_dir": "/home/me/.local/share/reidm/parts",
    "temp_custom": false
  },
  "seed_ratio": 1.0, "upload_limit": 0, "torrent_port": 6881, "torrent_dht": true, "torrent_watch_dir": "", "torrent_leave_out": [], "keep_server_date": false, "mark_downloads": true,
  "performance": "balanced",
  "profiles": {
    "light": { "connections": 4, "max_concurrent": 2, "write_buffer_kib": 64, "torrent_peers": 40 },
    "balanced": { "connections": 8, "max_concurrent": 4, "write_buffer_kib": 256, "torrent_peers": 100 },
    "maximum": { "connections": 16, "max_concurrent": 8, "write_buffer_kib": 1024, "torrent_peers": 200 }
  },
  "write_buffer_kib": 256, "retries": 5, "retry_wait_secs": 3, "idle_timeout_secs": 60, "connect_timeout_secs": 30,
  "proxy": { "mode": "manual", "kind": "socks5", "host": "proxy.lan", "port": 1080, "username": "me",
             "bypass": ["*.lan", "10.0.0.0/8"], "remote_dns": true, "torrents": false, "videos": true, "password_set": true },
  "keep_awake": true, "keep_awake_seeding": false, "min_free_space_mib": 200,
  "other_extensions": true
}
```

Shortened: the answer has every field of the table below, and `seven_zip` and `remote_password_set`.
`folders.dirs` is each category's folder in effect; `custom` the ones the user chose; `types` the
extensions that make each category. `profiles` are the numbers each `performance` preset sets.
The proxy's password is never sent back: `password_set` says whether there is one.

#### `POST /api/settings`

Any subset of the same fields; the rest stay as they are. Saved at once, and applied at once —
a new speed limit included, to transfers already running.

| Field | |
|---|---|
| `default_dir` | where new downloads go; created if missing |
| `connections` | per download, 1–32 |
| `max_concurrent` | downloads transferring at once, 1–64; the rest wait as `Queued` |
| `speed_limit` | the global cap in bytes per second, kept while the limiter is off |
| `limit_enabled` | whether the global cap is in force |
| `schedule.enabled` | run the scheduled queue at set times |
| `schedule.start`, `schedule.stop` | `"HH:MM"`, local time, 24-hour, or `null`. A stop earlier than the start means the next morning |
| `schedule.days` | Monday = 0 … Sunday = 6; empty means every day |
| `sort_by_category` | file downloads into their category's folder |
| `category_dirs` | `{ "Video": "/full/path", … }` — replaces every choice: a category left out, or empty, goes back to its default (under the download folder). Paths must be absolute; they are created |
| `categories` | the user's own, all at once: `[{ "name": "CAD", "extensions": ["step", "stl"], "folder": null }]` (from 0.33). `name` is also the folder's under the download folder, unless `folder`, a full path, is another. They come before reIDM's; an extension can be in one only. `400` when a rule still names one that is left out |
| `category_types` | further types for reIDM's categories, all at once: `{ "Video": ["braw"] }` (from 0.33) |
| `temp_dir` | where unfinished downloads wait; `""` is the default: `parts` in the data folder, or for a download to another drive a hidden `.reidm-parts` on it |
| `seed_ratio`, `upload_limit`, `torrent_port`, `torrent_dht`, `torrent_watch_dir`, `torrent_leave_out` | torrents (the port and DHT from the next time the torrent session starts); see [Torrents](#torrents) |
| `performance` | `light`, `balanced` (the default), `maximum` or `custom`. A preset sets `connections`, `max_concurrent` and `write_buffer_kib` (and the peers per torrent, from the next torrent session) in the same change; any of those three given in the same request wins, and makes it `custom`, as does changing one later. A file from before presets whose numbers aren't a preset's reads as `custom` |
| `write_buffer_kib` | what each connection collects before writing it, 64–4096 |
| `retries` | tries per connection without progress, 0–99; 0 tries for ever |
| `retry_wait_secs` | the first wait before trying again, 1–600; it doubles each time, up to a minute (or the first wait, if longer) |
| `idle_timeout_secs` | give up on a connection that sends nothing for this long, 10–3600 |
| `connect_timeout_secs` | give up on a server that doesn't answer within this long, 5–300 |
| `proxy` | the whole proxy, below. A change applies from each download's next connection |
| `keep_awake` | keep the computer from sleeping while a download transfers (not while only seeding); let go 30 s after the last one |
| `keep_awake_seeding` | …and while a torrent seeds |
| `min_free_space_mib` | the space to keep free on a drive; see [Not enough space](#not-enough-space) |
| `retry_failed` | start a download that failed for a passing reason (a busy server, a failed connection) again after 1, 5, 15, 30 and 60 minutes (on) (from 0.31) |
| `torrents` | whether torrents are used at all (on) (from 0.32). Off, the torrent engine doesn't run and nothing listens; torrents under way pause, sharing ends, and adding, inspecting or resuming one is refused with the reason. `/ext/ping` says it too |
| `seed_hours`, `seed_idle_minutes` | stop sharing a finished torrent after this many hours of it, or once nobody has taken anything for this many minutes; 0 (the default) for no such limit (from 0.32). The first of these and `seed_ratio` that is reached counts |
| `allowed_certificates` | certificates that nobody vouches for, each allowed for one server, all at once (from 0.32): `[{ "host": "nas.lan", "sha256": "ab12…", "added": 1790000000 }]`. One left out is refused again. There is no way to allow every certificate, nor a pattern of servers |
| `torrent_dir` | the folder torrents go to instead of the download folder, a full path; `""` for none (from 0.32). With `sort_by_category`, into their type's folder inside |
| `torrent_trackers` | trackers new torrents are announced to besides their own, a list of `udp://`, `http://` or `https://` addresses (none) (from 0.32). Private torrents never are |
| `sign_ins` | user names and passwords for sites that ask for them (HTTP Basic, FTP), all at once (from 0.31): `[{ "site": "https://nas.example.com", "user": "me", "password": "…" }]`, one for each site (scheme, name and port). `password` left out keeps the one saved for that site and user; the answer never includes passwords |
| `user_agent` | what reIDM calls itself to servers when the request doesn't say (from 0.31). `""`: as the browser that last checked in with reIDM's extension, else `Mozilla/5.0 (compatible; reIDM/…)` |
| `continue_at_start` | when the service starts, carry on with what was running or queued when it last stopped (on) (from 0.31). In a queue with a schedule, only within its hours |
| `aria2_rpc`, `aria2_port`, `aria2_secret`, `aria2_web_pages` | aria2's JSON-RPC (off, 6800): see [aria2 RPC](#aria2-rpc). A secret is made when it is first turned on; a new one must be at least 16 characters without spaces, a port 1024 or above. Changing any of them restarts the listener before the answer (from 0.10) |
| `click_n_load` | answer Click'n'Load on port 9666 (off) (from 0.10) |
| `browser_cookies` | which sites the browser's sign-in cookies are used for (from 0.21): `{ "mode": "all" \| "only" \| "except" \| "none", "sites": ["example.com"] }` (a site covers its subdomains). Others' downloads arrive without the browser's cookies |
| `pause_when_metered` | wait while the connection is metered (Windows; Linux with NetworkManager) (from 0.21; off) |
| `data_quota_mib`, `data_quota_per` | downloads wait once this many MiB were downloaded per `day` or `month` (from 0.21; 0 for none) |
| `debrid` | debrid accounts, all at once (from 0.19): `[{ "service": "real-debrid", "token": "…", "enabled": true, "endpoint": null }]`, services `real-debrid`, `alldebrid`, `premiumize`, `torbox`, `debrid-link` (from 0.32), one account each. `token` left out or empty keeps the saved one (a new service needs one); the answer never includes tokens, only `token_set`. `endpoint`: another http(s) address for the service's API, where its usual one is blocked |
| `feeds` | the RSS and Atom feeds, all at once (from 0.17): `[{ "id": 1, "name": "Podcast", "url": "https://…", "enabled": true, "every_mins": 30, "include": "episode", "exclude": "trailer", "queue": 1, "dir": null, "take_existing": false }]`. `url` http(s); `every_mins` 5 or more; `queue` `null` starts entries at once, `1` is *Download Later*, another number one of `queues` (a feed whose queue is deleted fills *Download Later*); `dir` a full path or `null`. One left out is deleted, with what it had seen |
| `queues` | the named queues besides *Download Later*, all at once: `[{ "id": 2, "name": "Night", "schedule": {…}, "speed_limit": 0, "max_concurrent": 0 }]` (from 0.16). Numbers from 2; names unique (any case); one left out is deleted and its downloads move to *Download Later*. `speed_limit` is bytes per second shared by the queue's running downloads (0: none), `max_concurrent` how many of them run at once (0: no cap of its own) |
| `rules` | folders and queues by site and name, all at once and in order: `[{ "site": "uni.example", "name": "*.pdf", "folder": "/home/me/Study", "queue": 2 }]` (from 0.31). Each needs `site` (its subdomains count; where the file is, or the page it came from) or `name` (a pattern with `*` and `?`, or a word in the name). The first that fits a new download decides, before sorting by type; `"category": "CAD"` in place of `folder` means that category's folder, one of reIDM's too (from 0.33). With none of these it is an exception. A `dir` or `queue` in the request that adds it wins |
| `remote_access`, `remote_port`, `remote_password` | remote control from the local network (off, 61080) (from 0.15). `remote_password` (at least 8 characters) is only ever sent: it is kept as a hash, and the settings answer says `remote_password_set` instead. A new one signs every device out |
| `extract_archives` | extract a finished archive beside it (off) (from 0.13). The settings answer also says `seven_zip`: 7-Zip's path when installed, else `null` |
| `extract_then_trash` | with it: the archive, every volume of it, goes to the Trash once everything in it came out (off) (from 0.32) |
| `archive_passwords` | how many passwords for archives are saved, never which (from 0.32). To change them send `archive_passwords_add`, a list of passwords to add to them, or `archive_passwords_forget: true`, which drops those there are first |
| `keep_server_date` | date finished files as the server does, not when they were downloaded (off) (from 0.31) |
| `mark_downloads` | mark finished files, videos and torrents as from the internet, as the browser would (on) (from 0.26) |
| `run_after` | a program to run for each finished download, by its full path; `""` (the default) for none (from 0.33). Only this API can set it, with the token: remote control, the extension's endpoints, aria2 RPC and a restored backup can't. A `.bat` or `.cmd` file is refused, since a shell would run it |
| `run_after_args` | its arguments, a list; `{file}` in one stands for the file (a torrent of several files: its folder), which otherwise comes last (from 0.33). It is started without a shell, two at a time, and stopped after ten minutes. When it ends with another code than 0, the download's `program_said` says so, and it isn't extracted by itself |
| `if_exists` | when a download's folder has a file of its name already: `number` the new one (the default), `ask` in the window, or `replace` the old one once the new one is whole (from 0.33) |
| `forget_finished_after_days` | take finished downloads off the list this many days after they finished, `0` (the default) never; at most 3650. The files stay. A torrent still sharing stays, and a download that failed, or whose extraction did (from 0.32) |
| `keep_statistics` | keep download statistics in `stats.json` (on). Off deletes them and keeps none; the data quota then counts in memory, from when the service started (from 0.29) |
| `video_cookie_file` | the full path of a Netscape `cookies.txt` for video sites, used when the browser hands over no cookies with a video; `""` for none (from 0.27). yt-dlp gets a private copy |
| `video_default` | what a video comes in when nobody chose: `{ "height": 1080, "codec": "H264", "container": "mp4" }`, whole. `height` 0 is the best there is; `codec` is `Any`, `H264`, `Vp9` or `Av1`, preferred where the video has it; `container` is `mp4`, `mkv`, `webm` or `""` for whatever it comes in (from 0.31) |
| `video_metadata` | put the title, artist and chapters into videos and music, and the cover into music (on); needs ffmpeg, and is left out without it (from 0.31) |
| `video_name` | how the files of videos are named when neither `filename` nor `media.name` does: a template as for `media.name`, `""` (the default) for the title, id and quality. Taken when the download is added (from 0.33) |
| `ytdlp_nightly` | use yt-dlp's nightly builds, not its releases (off). The other kind is fetched with the next video, or by `POST /api/tools/update` (from 0.33) |
| `video_subtitles`, `video_auto_subtitles`, `video_sponsorblock` | for every video: subtitle languages to save beside it (`"en, de"`; checked, so anything but language codes is dropped), the site's automatic subtitles too, SponsorBlock cuts on YouTube (from 0.12) |
| `video_embed_subtitles` | put those subtitles into the video instead of beside it (off); needs ffmpeg, and sound alone keeps them beside it (from 0.32) |
| `other_extensions` | take downloads from Prism's, Mister Download Manager's and Awesome Downloader's extensions where those apps aren't installed (default `true`). Changing it registers or removes reIDM's registrations of their hosts at once; see [Browser integration](BROWSER_INTEGRATION.md#other-download-managers-extensions) |

`proxy`:

```json
{ "mode": "manual", "kind": "socks5", "host": "proxy.lan", "port": 1080,
  "username": "me", "password": "secret", "bypass": ["*.lan", "10.0.0.0/8"],
  "remote_dns": true, "torrents": false, "videos": true }
```

`mode` is `system` (the default: the setting of Windows, its proxy script included, else the environment's `HTTPS_PROXY`
and friends; on other systems the environment first, then macOS' setting, its proxy script included), `none` (directly, whatever the system says) or `manual`. For `manual`: `kind` is
`http`, `https` or `socks5`; `host` a name or address, without `http://` or a port; `bypass` the
names (`*.lan` or `.lan`: the domain and everything under it), addresses and networks reached
directly; `only` (from 0.32) the only sites to use it for, each with its subdomains, or `[]` for all;
`remote_dns` lets a SOCKS5 proxy look names up; `torrents` sends torrents' peer
connections through a SOCKS5 proxy (from the next torrent session); `videos` passes it to yt-dlp too, with `bypass` and `only` asked of the page's site
(in a private options file, so the password is never on a command line). Leave `password` out to
keep the one there is; `""` removes it. A proxy that can't work is refused with the reason, and
nothing changes. Page scans (`/api/grab`, `/api/folder`) use it too.

```sh
curl -s -H "X-Reidm-Token: $TOKEN" -H 'Content-Type: application/json' \
     -d '{"speed_limit": 1048576, "limit_enabled": true}' http://127.0.0.1:61002/api/settings
```

`204`, or `400` with the reason, for example `the start time "25:00" is not a time of day (use HH:MM)`.
`500` means the new settings are in effect but could not be saved, so they will not outlast a
restart of the service; the text says why.

## Status

#### `GET /api/status`

What the service is able to do right now.

```json
{
  "version": "0.33.0",
  "platform": "windows",
  "ui_port": 61002,
  "extension": { "seconds_ago": 12, "version": "1.1.0", "browser": "Chrome 153" },
  "extension_dir": "C:\\Users\\me\\AppData\\Roaming\\Zektopic\\reIDM\\data\\browser-extension",
  "refresh_armed": null,
  "warnings": [],
  "free_space": [ { "path": "/home/me/Downloads", "free": 41234567168 }, { "path": "/home/me/.local/share/reidm/parts", "free": 41234567168 } ],
  "when_done": { "action": "shutdown", "fires_at": 1792020123 },
  "exiting": false,
  "show": 0,
  "offers": 0
}
```

| Field | |
|---|---|
| `extension` | when reIDM's browser extension last checked in, its version and browser; `null` if it hasn't since the service started. It checks in once a minute |
| `extension_dir` | the folder to load in the browser |
| `refresh_armed` | the download waiting for a new address from the browser, if any |
| `warnings` | problems to tell the user about — the list was damaged and restored from its backup, saving is failing, or a when-done action failed. The window shows them as a banner |
| `free_space` | the free space (bytes, or `null` when it can't be read) on the download folder's drive and, when it is another, the one unfinished downloads wait on; for the status bar |
| `when_done` | as [`GET /api/when-done`](#get-apiwhen-done) |
| `hold` | why downloads are waiting (a metered connection, a used-up data quota), or `null` (from 0.21) |
| `exiting` | the service is stopping because everything is done and the action was `exit`: a window should quit too. It stops a few seconds later |
| `show` | goes up by one each time something asks for the window ([`POST /api/window/show`](#post-apiwindowshow)); a window that sees it go up comes forward (from 0.9) |
| `offers` | how many lists of links wait in *Links from the browser* ([Links to pick from](#links-to-pick-from)) (from 0.9) |
| `listeners` | `{ "aria2": { "on", "address", "error" }, "click_n_load": { "on", "error" }, "remote": { "on", "addresses", "error" } }`: whether each answers, and why not when it should (a port another program holds) (from 0.10) |

## When everything is done

#### `GET /api/when-done`

```json
{ "action": "sleep", "fires_at": 1792020123 }
```

`action` is `none`, `exit`, `sleep`, `hibernate` or `shutdown`. Once something has run since the
action was chosen and then nothing is running or queued (paused, failed and seeding downloads
don't count), a 60-second countdown starts: `fires_at` is when it ends (Unix seconds), `null`
otherwise. Anything starting again stops the countdown and keeps the action. At the end the list
is saved and the action done, once: `exit` stops the service (status `exiting: true` first);
`sleep`, `hibernate` and `shutdown` ask the system (Windows: `SetSuspendState`/`ExitWindowsEx`;
macOS: `pmset sleepnow` — which hibernates when the Mac is set up to — and System Events' *shut
down*; Linux: `systemctl suspend|hibernate|poweroff`, through logind). Not saved: it lasts until
the service stops.

#### `POST /api/when-done`

`{ "action": "shutdown" }` → the new state, as above. `400` for anything else.

#### `POST /api/when-done/cancel`

Stops a countdown and sets the action to `none`.

## Export

#### `GET /api/export`

The list as plain text: one address per line. Never includes cookies.

#### `GET /api/export?format=reidm`

The whole list as JSON, to import on this computer or another:

```json
{ "format": "reidm-list", "version": 1, "exported": 1798000000,
  "downloads": [ { "url": "https://example.com/a.iso", "path": "/home/me/Downloads/a.iso", "done": true, "size": 792723456,
                   "added": 1797000000, "finished_at": 1797000600 },
                 { "url": "https://example.com/b.zip", "path": "/home/me/Downloads/b.zip", "done": false, "scheduled": true,
                   "speed_limit": 102400, "max_connections": 4 } ] }
```

Also `referer`, `media`, `torrent_files`, `checksum` and `queue` (a named queue, by name). No
cookies or user agent. The password in an address (`ftp://me:password@…`) is left out, and
`passwords_left_out` says of how many addresses (from 0.31); `&passwords=true` keeps them. The plain list
does the same, and says so in a comment.

#### `POST /api/backup` and `POST /api/restore`

From 0.31. `{ "path": "/home/me/reidm.zip", "unfinished": true, "replace": false }` writes a ZIP file on this
computer with the list, the options and, with `unfinished`, the data of unfinished downloads. Answers
`{ "downloads": 12, "parts": 2, "passwords_left_out": 0 }`. Without `replace`, a file that is there is an error.

`{ "path": "/home/me/reidm.zip", "options": true }` restores one: the answer is that of `/api/import`, with
`carried_on` (unfinished downloads that kept what they had) and `options`. Without `options`, only the list.
Either answers `400` with the reason, and once it is done, which can take minutes.

#### `POST /api/metalink`

`{ "data": "<the .meta4 or .metalink file's text>", "dir", "later", "queue" }` (from 0.32) adds every
file it lists, each from its best web server with the others as `mirrors`, and with its checksum.
Answers like the batch add: `{ "results": [ { "url", "id", "outcome" } ] }`.

#### `POST /api/import`

That JSON back. A finished download whose file is at `path` is listed as finished; the others are
added paused (into their queue, if this computer has one of that name), in `path`'s folder if it
exists here and the download folder otherwise. One already in the list is left as it is.

```json
{ "finished": 12, "paused": 3, "already": 2, "failed": [] }
```

`400` for a file of another format, or of a newer version.

## Videos

Both run yt-dlp (which reIDM fetches the first time), so they can take a few seconds — or, on
first use, a minute.

#### `POST /api/media/playlist`

`{ "url": "https://www.youtube.com/playlist?list=…" }` — a playlist, a channel's videos, or one
video. The videos, without looking into each:

```json
{ "title": "Blender Studio - Videos", "entries": [ { "url": "https://www.youtube.com/watch?v=Q1fMMYyt0I4", "id": "Q1fMMYyt0I4", "title": "Raising the Steaks", "duration": 855.0 } ] }
```

`cut_short` is there when the site stopped answering before the end of the list: a sentence with how many came and why
(from 0.33).

#### `POST /api/media/info`

`{ "url": "https://www.youtube.com/watch?v=…" }` — the heights one video comes in, tallest first,
each with its codecs (`H264`, `Vp9`, `Av1`), the size of what is downloaded when none of them is asked for, with its sound
(before 0.33 the largest format's, without), and the same for each codec:

```json
{ "title": "Big Buck Bunny", "heights": [ { "height": 1080, "codecs": ["H264", "Av1"], "size": 157619653, "sizes": [["H264", 257619653], ["Av1", 157619653]] } ] }
```

To download one, `POST /api/downloads` with `media` (see above): a format selector, and, for sound
converted to MP3 or Opus, `"audio": "mp3"`. From 0.27, also:

| `media` field | |
|---|---|
| `container` | `mkv`, `mp4` or `webm`: the video joined into that container, and remuxed into it when it comes in one piece (with ffmpeg) |
| `subtitles` | languages for this video (`"en, de"`), instead of the `video_subtitles` setting |
| `subtitles_only` | `true`: only the subtitles, as SRT with ffmpeg. The download's file is the first of them, and the others are beside it. A video with none in those languages (English by default) fails, saying so |
| `audio_lang` | the language of the sound, for a video dubbed in several: `de`, `pt-BR`. `de` also takes `de-DE`. Tried before every choice in `format`, all of which stay as they are for a video without it (from 0.32) |
| `part` | only this part of the video: `{ "from": "1:20", "to": "3:05", "exact": false }` (from 0.33). Times are text (`1:20`, `1:02:03.5`) or seconds; without `from` it starts at the beginning, without `to` it goes to the end. `exact` cuts right there by making the part anew, which is slow; otherwise it may begin some seconds early. ffmpeg fetches it, so it needs ffmpeg, doesn't go through a SOCKS proxy (it is refused then), keeps to no speed limit and begins again when stopped. Its name ends with the times, and it comes without subtitles, chapters and SponsorBlock |
| `chapters` | `true`: the video, and beside it a folder named after it with each of its chapters as a file, `01 Intro.mp4` (from 0.33). Needs ffmpeg. The download's file is the video; removing it with its file leaves the folder. A video without chapters comes alone |
| `picture_only` | `true`: what `"picture"` asks for, a JPG with ffmpeg, else as the site has it, in `Images` |
| `name` | the file's name: text with `{title}`, `{artist}`, `{channel}`, `{track}`, `{album}`, `{date}`, `{quality}`, `{site}` and `{id}` in it (all but title, channel, date and id from 0.33), whatever `filename` says. A `/`, `\` or `..` makes it ignored, as does an unknown `{…}` |

Of `part`, `chapters`, `subtitles_only` and `picture_only`, one at a time.

For the picture without sound, the selector is `bestvideo…` (as `reidm_core::media::video_only_selector` makes it).

#### `POST /api/media/name`

`{ "name": "{artist} - {title}" }` — what a file would be called by such a template, for a video made up:
`{ "preview": "Blender Studio - Big Buck Bunny.mp4" }`. `400` with the reason for one that can't be used (from 0.33).

#### `GET /api/tools`, `POST /api/tools/update`

The programs videos and galleries are fetched with (from 0.32):

```json
{ "updating": false, "tools": [
  { "name": "yt-dlp", "purpose": "finds the videos", "own": true, "path": "/home/me/.local/share/reIDM/tools/yt-dlp",
    "version": "2026.12.12", "checked": 1798000000, "error": null } ] }
```

`own` is `true` for reIDM's own copy, `false` for one installed on the computer; `path` and `version` are `null` where there is
none. `checked` is when reIDM last looked for a newer one, `error` why that failed. The first answer can take some
seconds, as each program is asked for its version.

`POST /api/tools/update` (`{}`) gets the newest of reIDM's own copies, and yt-dlp if there is none. It answers `202` at once;
`updating` in the list says when it is done.

## Torrents

A magnet link, a torrent's info hash alone (from 0.33), or the address of a `.torrent` file, given to `POST /api/downloads` (or
`/ext/add`) is a torrent. To send a `.torrent` file itself, or to choose its files:

```json
{ "url": "", "later": false, "torrent": { "data": "<the .torrent, base64>", "files": [0, 2], "peers": ["192.168.1.20:6881"] } }
```

`files` are indices in the torrent: all when missing, but those the `torrent_leave_out` setting
leaves out. `peers` (`ip:port` or `host:port`, at most 20) are tried before any others, as are a
magnet link's own `x.pe` peers. A torrent's download carries `torrent` in
`GET /api/downloads`:

```json
"torrent": { "info_hash": "7acf8f…", "name": "debian-13.7.0-amd64-netinst.iso", "uploaded": 52428800, "peers": 41, "seeding": true,
             "files": [ { "path": "debian-13.7.0-amd64-netinst.iso", "size": 792723456, "done": 792723456, "selected": true } ] }
```

| | |
|---|---|
| `POST /api/torrent/inspect` | `{ "url": "magnet:…" }` or `{ "data": "<base64>" }` → `{ "name", "info_hash", "size", "files": [ { "path", "size", "selected" } ] }`, without adding it; `selected` is false for a file `torrent_leave_out` leaves out. For a magnet link it waits for a peer to describe the torrent (up to two minutes) |
| `POST /api/downloads/{id}/files` | `{ "files": [0, 2] }`: choose again which files to download (at least one). A file chosen now that isn't complete makes a finished torrent a download again; one no longer chosen stops and keeps what it has. `400` for a torrent whose files aren't known yet (not started) or one still checking its files |
| `POST /api/downloads/{id}/seed` | share a finished torrent again |
| `POST /api/downloads/{id}/stop-seeding` | stop sharing it |

Settings: `seed_ratio` (0: don't seed; above 0: until that ratio; below 0: as long as reIDM runs),
`upload_limit` (bytes per second, 0: none), `torrent_port` (0: any), `torrent_dht`. The port and
the DHT take effect when the torrent engine next starts. `torrent_watch_dir`: a folder whose
`.torrent` files are added (and renamed `….torrent.added`, or `….torrent.invalid`); `""` for none.
`torrent_leave_out`: shell-style names (`*.nfo`, `sample*`; with a `/`, matched against the path
in the torrent) of files not downloaded unless chosen; the list replaces the old one.

## Site grabber

#### `POST /api/grab`

Reads a page and returns the files it links to. Nothing is downloaded.

```json
{
  "url": "https://example.com/papers/",
  "options": {
    "depth": 0,
    "types": ["pdf", "epub"],
    "same_host_only": true,
    "include": [],
    "exclude": ["draft"],
    "sizes": false,
    "max_pages": 50
  }
}
```

All options are optional. `depth` 0 reads only the page; 1 also the pages it links to, and so
on, up to `max_pages` pages. `types` empty means every link that looks like a file. `sizes`
asks each server for the size (one request per file).

```json
{
  "files": [
    { "url": "https://example.com/papers/a.pdf", "filename": "a.pdf", "ext": "pdf", "size": null, "found_on": "https://example.com/papers/" }
  ]
}
```

To download them, send the addresses to [`/api/downloads/batch`](#post-apidownloadsbatch).

#### `POST /api/folder`

The files of a whole folder (from 0.33): a server's "Index of" page, an `ftp://` or `ftps://`
folder, or a Google Drive folder that is shared with everybody (from 0.33), with the folders in it. Nothing is downloaded. `depth` is how many folders further down to go
(10 when left out, 20 at most; 0 for this folder alone).

```json
{ "url": "https://mirror.example.org/pub/tool/", "depth": 3 }
```

```json
{
  "name": "tool",
  "files": [
    { "url": "https://mirror.example.org/pub/tool/doc/guide.pdf", "filename": "guide.pdf", "ext": "pdf", "size": 2097152, "found_on": "https://mirror.example.org/pub/tool/doc/", "folder": "tool/doc" }
  ],
  "folders": 2,
  "skipped": 0
}
```

`folder` begins with the folder's own name. `size` is what the list says, often rounded, or `null`.
`skipped` counts folders that could not be read or show a page of their own, and `stopped` says why
there may be more files than these. Only addresses below the one given are ever asked for. A page that
isn't such a list is refused with `400`. To download the files with their folders, send each `url`,
`folder` and `filename` (from 0.33; without it the name is the address's) as `items` to [`/api/downloads/batch`](#post-apidownloadsbatch).

## Browser-extension endpoints

reIDM's browser extension uses three endpoints of its own. A browser extension's service worker
can't read reIDM's token file, so these are authorised by **origin** instead: they accept
requests whose `Origin` is a browser extension (`chrome-extension://…`), or that have no `Origin`
at all (local programs, which could read the token anyway), and refuse everything else — a web
page can neither forge an extension's origin nor leave its own off. CORS preflights are answered
for extension origins only.

#### `GET /ext/ping?v=<extension version>`

Is reIDM running, and with what defaults? A ping that carries `v` is recorded as the extension
checking in (shown in `/api/status`) — unless the browser marks it as coming from a web page
(`Sec-Fetch-Site: cross-site` or `same-site`), so that an `<img>` on some page can't make the
window report the extension connected.

```json
{ "app": "reIDM", "version": "0.33.0", "extension": "1.16.0", "default_dir": "/home/me/Downloads", "connections": 8, "max_concurrent": 4, "media": true,
  "media_default": true, "refresh_armed": { "id": 7, "name": "big.iso" }, "folders": { "…": "as in GET /api/settings" },
  "torrents": true, "recent_folders": [ { "id": 1, "dir": "/data/isos" } ], "queues": [ { "id": 2, "name": "Night" } ] }
```

`extension` is the version of the extension that comes with this reIDM (from 0.31): the popup says which of
the two is older.

`torrents` is `false` when they are switched off: magnet links and `.torrent` files are then the browser's.
`recent_folders` are the folders used lately that are no category's, each with the number that chooses it
in `/ext/add` while this reIDM runs; `queues` those besides *Download Later* (both from 0.31).

`refresh_armed` is the download waiting for a new address (see
[`refresh-capture`](#post-apidownloadsidrefresh-capture)), with its file name, or `null`.

`media: true` means `/ext/add` accepts `media` (from 0.5.0), and `media_default: true` that it may be `true`
or a quality's name (from 0.31). `video_name: true` says that a name for videos is set, so the extension sends only one
that the user typed (from 0.33). An older reIDM would save a video's
web page instead, so the extension checks this first.

#### `POST /ext/add`

```json
{
  "url": "https://example.com/get?id=123",
  "filename": "report.pdf",
  "referer": "https://example.com/reports",
  "cookie": "session=abc",
  "user_agent": "Mozilla/5.0 …",
  "verify": true,
  "refuse_html": true,
  "later": false
}
```

`media` works as in [`POST /api/downloads`](#post-apidownloads); `verify` is then ignored, since
yt-dlp finds the video's address when the download runs. With `verify` or `refresh_id` and no `media`,
`url` is a file, whatever it looks like: the browser is getting it.

With `verify`, reIDM fetches the first byte before accepting, so that the extension can hand a
download back to the browser when reIDM can't fetch it; `refuse_html` also refuses an address
that answers with a web page (unless its name ends in `.html`). The extension sends both when it
is holding a browser download.

An address that is in the list already is checked too, unless reIDM is fetching it at that moment.
If it can't be fetched, the answer is a refusal, also for a download that had failed before. If it
now serves another file than the one downloaded (its size, `ETag` or date differ, or nothing says that
they are the same), it is a `new` download beside the old one, not `already_complete`.

```json
{ "ok": true, "id": 9, "outcome": "new", "name": "report.pdf" }
```

`name` is what the list calls it (from 0.31), or `null` for a video that has no name yet. Leave `filename`
out unless somebody chose it: with one, the server's own name for the file is not used.

`outcome` is `refreshed` when the address became the new address of a download waiting in
[`refresh-capture`](#post-apidownloadsidrefresh-capture). A refusal is `400` with
`{ "ok": false, "error": "the link answers with a web page, not a file" }`, and `"forbidden": true` when the server
refused reIDM (403, or a site that wants a browser), which it may not refuse the browser (from 0.33).

Optional fields (an extension that sends none of them gets the behaviour above):

| Field | |
|---|---|
| `checksum` | as in [`POST /api/downloads`](#post-apidownloads) |
| `queue` | into this queue, waiting for it; into *Download Later* if there is none of that number (from 0.31) |
| `folder` | where to save it: a number from `recent_folders`, or a category's name (`"Video"`). Never a path: anything else is refused, as is a folder that is not there any more (from 0.31) |
| `request_id` | a string of 1–64 characters that makes the request safe to send again. A repeat with the same id within ten minutes gets the first request's answer — refusals included — and one that arrives while the first is still being checked waits for its answer instead of checking again. At most 4,096 answers are kept |
| `refresh_id` | this link is the new address of exactly that download. If that download is no longer waiting for one, or the link is not the same file, the answer is a refusal saying why — it is never added as a new download, so a download the extension is holding stays with the browser. The download stays waiting after a wrong link |
| `no_refresh` | `true`: this is a new download — don't try it against a download waiting for a new address (which stays waiting). Without it, a waiting download that has never been checked (its size unknown) would take any link |
| `expect_size` | with `verify`: the file's size in bytes, when the browser knows it. An address that answers with another size is refused: a used one-time link or a sign-in page often answers with something (from 0.31) |
| `site_cookies` | those of the cookies that are for a whole domain: `[{ "name", "value", "domain", "path", "secure" }]`. Sent on to another machine of that domain, reIDM gives it these, and never the rest (from 0.32) |
| `origin` | `{ "url", "cookie", "referer" }`: the address the browser asked for, when redirects led it to `url`. Once `url` has expired, reIDM asks this one for a new address of the same file (from 0.32) |
| `check` | `true`: look at the address first, as with `verify`, for a link that the browser isn't downloading: a video's page is still taken as the video (from 0.33) |
| `within_ms` | with `verify` or `check`: if the check takes longer than this (0.5–120 s), refuse — "the server did not answer within …, so the browser keeps the download" — rather than take a download the caller has stopped waiting for (from 0.9; `reidm-host` sends it for other download managers' extensions, which give up after a few seconds) |

#### `POST /ext/look`

Looks at a link as `/ext/add` with `verify` does, and adds nothing (from 0.33): the same fields, of which `url`,
`filename`, `referer`, `cookie`, `site_cookies`, `user_agent`, `refuse_html`, `expect_size` and `within_ms` count.
`{ "ok": true }`, or `400` with `error`. For a browser that can't hold a download without ending it (Firefox).

#### `POST /ext/add-batch`

```json
{
  "items": [ { "url": "https://example.com/a.jpg", "referer": "https://example.com/", "cookie": "k=v", "filename": null } ],
  "user_agent": "Mozilla/5.0 …",
  "later": false
}
```

Up to 5,000 items, each with `site_cookies` if you like; `queue` as for `/ext/add`. The answer is per item, as for
[`/api/downloads/batch`](#post-apidownloadsbatch), with `"ok": true`.

## Statistics

#### `GET /api/stats` · `DELETE /api/stats`

From 0.21. `{ "today", "month", "total": { "bytes", "files", "failed" }, "days": [{ "date":
"2026-12-12", "bytes", "files", "failed" }] (the last 30, oldest first), "hosts": [{ "host",
"bytes" }] (the top 10) }`. `DELETE` forgets it all (`204`). `/api/status`'s `hold` says why
downloads are waiting (a metered connection, a used-up data quota), or is `null`.

## Debrid accounts

From 0.19. Accounts are set with the `debrid` [setting](#settings).

#### `GET /api/debrid`

Every service reIDM knows: `[{ "service": "real-debrid", "name": "Real-Debrid", "token_page",
"configured", "enabled", "endpoint" }]`. Never a token.

#### `POST /api/debrid/check`

`{ "service": "alldebrid" }` → `{ "service", "user", "premium", "expires" }` as the service says;
`502` with its reason (a refused token, no such account).

#### `POST /api/debrid/unrestrict`

`{ "url": "https://1fichier.com/?abc" }` → `{ "link", "filename", "size", "service" }` from the
first enabled account whose service supports the host; `404` when none does, `502` when it
refuses.

## Image galleries

#### `POST /api/galleries`

From 0.18. `{ "url": "https://imgur.com/a/abc", "list": true }` lists a gallery through
gallery-dl: `{ "url", "site", "title", "folder": "imgur/Holiday", "files": [{ "url", "name",
"video", "referer", "user_agent" }] }`. Without `list`, adds them: `indices` (places in that list;
all when missing), `dir` (a full path, instead of `<Images>/<site>/<gallery>`), `later`, `queue`,
and `cookie` (the browser's, for a site behind a sign-in) →
`{ "title", "folder", "results": [{ "name", "id", "outcome" } | { "name", "error" }] }`. `502` when
gallery-dl can't read the page, with its reason. Listing a big profile can take minutes.

## RSS feeds

From 0.17. Feeds are made, changed and deleted with the `feeds` [setting](#settings), all at once. A
feed's `url` may also be the page of a YouTube channel or playlist (from 0.31): reIDM finds its feed.

#### `GET /api/feeds`

Each feed as set, with what it last did: `title` (the feed's own), `checked` (Unix seconds, or
`null`), `error` (why the last check failed, or `null`), `source` (the feed's own address, when `url` is
a YouTube page) and `taken` (the last 20 entries it added,
newest first: `title`, `url`, `id`, `error`, `at`).

#### `POST /api/feeds/{id}/check` · `POST /api/feeds/all/check`

Check now. `{ "id": 1, "entries": 12, "new": 1, "added": 1, "first": false }`; `first: true` is the
first check, which only remembers. `all` answers a list, one per enabled feed, with `error` for
those that failed; one feed that fails answers `502` with why. `404` for a feed that isn't there.

#### `POST /api/feeds/preview`

`{ "url": "https://…/feed.xml", "include": "episode, 1080p|720p", "exclude": "trailer" }` →
`{ "title": "…", "entries": [{ "title", "link", "key", "date", "matches" }] }`, at most 200
entries, nothing saved.

## AI models

#### `POST /api/models/huggingface`

From 0.14. `{ "model": "org/name" (or an address), "include": ["*Q4_K_M*"], "folder": null,
"lm_studio": false, "endpoint": null, "token": null, "later": false, "list": false }`. With
`list`, the files and which reIDM would take:
`{ "model", "revision", "files": [ { "path", "size", "sha256", "picked" } ] }`. Otherwise it adds the
picked files (or `include`'s), each with the Hub's SHA-256 as its checksum and the token as its
`Authorization` header (kept like cookies, never shown back): the answer is per file, as for
[`/api/downloads/batch`](#post-apidownloadsbatch). `400` with the reason for a model that doesn't
exist, or a gated one without a token.

## Servers' connection limits

From 0.12. `GET /api/hosts` → `{ "hosts": [ { "host": "dl.example.com", "connections": 2, "learnt": 1797000000 } ] }`:
servers that refused extra connections (429/503), with how many worked; a download from one of
them opens no more. Kept two weeks. `DELETE /api/hosts?host=<host>` forgets one,
`DELETE /api/hosts` all: `{ "forgotten": 1 }`.

## Video look-ups

From 0.12, for a quality menu that asks, polls and picks (Mister Download Manager's extension,
through `reidm-host`). `POST /api/media/lookup` `{ "url", "referer", "cookie", "user_agent" }` →
`{ "state": "pending", "token" }` (or `{ "state": "busy" }`: two run at once at most).
`GET` or `POST /api/media/lookup/{token}` → `pending`, `ready` with `title` and `choices`
(`label`, `height`, `size`, `audio`, `ext`), `failed` with `message`, or `gone` (look-ups are
kept ten minutes). `POST /api/media/lookup/{token}/pick` `{ "index", "later" }` adds that choice
with the look-up's cookies and referrer: `{ "ok": true, "id", "outcome" }`.

## Links to pick from

From 0.9. Lists of links that another download manager's extension sent (*Download all links*,
a selection's links) wait here, in memory, until the window takes or dismisses them: nothing is
downloaded before the user picks. `reidm-host` posts them; the window shows them in *Links from
the browser*. All need the token. At most 20 lists of 5,000 links wait; the oldest goes first,
and a list is dropped an hour after it arrived.

#### `POST /api/offers`

```json
{
  "source": "Prism",
  "page": "https://example.com/files",
  "title": "Files",
  "user_agent": "Mozilla/5.0 …",
  "items": [ { "url": "https://example.com/a.zip", "referer": "https://example.com/files", "cookie": "k=v", "kind": "link", "filename": null, "text": "A" } ]
}
```

→ `{ "ok": true, "id": 3, "count": 1 }`.

#### `GET /api/offers`

The lists waiting, oldest first, **without** their cookies and referrers:
`{ "offers": [ { "id": 3, "source": "Prism", "page": …, "title": …, "items": [ { "url", "filename", "kind", "text" } ] } ] }`.

#### `POST /api/offers/{id}/take`

`{ "indices": [0, 2], "later": false, "dir": null }` downloads those links (all of them without
`indices`), each with the cookie and referrer it came with; the answer is per link, as for
[`/api/downloads/batch`](#post-apidownloadsbatch). The list is gone afterwards. `404` if it is no
longer waiting.

#### `DELETE /api/offers/{id}`

Dismiss a list: `204`, or `404`.

## aria2 RPC

From 0.10, with `aria2_rpc` on: aria2's JSON-RPC on `http://127.0.0.1:<aria2_port>/jsonrpc` (and
`/rpc`), as aria2's manual describes it — `POST` with a request or a batch, `GET` with
`method`, `id` and base64 `params` (no JSONP), and the WebSocket form on the same address with
`aria2.onDownloadStart/Pause/Stop/Complete/Error` and `aria2.onBtDownloadComplete`. Every method
but `system.listMethods` and `system.listNotifications` takes `"token:<aria2_secret>"` first.
GIDs are reIDM's download numbers as 16 hex digits; numbers are strings, as in aria2.
`getVersion` answers `"version": "1.37.0"` (what the answered methods match) and `"reidm"`.

Callers with an extension `Origin` (`chrome-extension://…`, `moz-extension://…`) or none may read
the answers; another `Origin` is refused unless `aria2_web_pages` is on. A `Host` other than
`127.0.0.1`, `localhost` or `[::1]` with the port is refused.

| Answered | |
|---|---|
| `addUri` | the first http(s) or magnet address of the list; options `dir`, `out` (a name, never a path), `referer`, `user-agent`, `header` (`Cookie`, `User-Agent`, `Referer`), `pause`, `max-download-limit`, `checksum` (`sha-256=…`) |
| `addTorrent` | the file, base64; `select-file`, `pause` |
| `remove`, `forceRemove` | off the list; a finished file stays, partial data is deleted |
| `pause`, `forcePause`, `pauseAll`, `forcePauseAll`, `unpause`, `unpauseAll` | |
| `tellStatus`, `tellActive`, `tellWaiting`, `tellStopped`, `getFiles`, `getUris` | with `keys`; a negative offset counts from the end. Speeds are worked out from progress between calls |
| `getPeers`, `getServers` | empty lists |
| `changePosition` | `POS_SET` 0 = top, `POS_END` = bottom, `POS_CUR` ± = up/down one |
| `getOption`, `changeOption` | `dir`, `out`, `max-download-limit` |
| `getGlobalOption`, `changeGlobalOption` | `max-overall-download-limit`, `max-overall-upload-limit`, `max-concurrent-downloads`; others accepted and ignored |
| `getGlobalStat`, `purgeDownloadResult`, `removeDownloadResult`, `getVersion`, `getSessionInfo`, `saveSession`, `system.multicall` | `purgeDownloadResult` takes finished downloads off the list (files kept), and failed ones that have nothing yet; a failed one with part of its file stays, as it can still be resumed |
| refused | `changeUri`, `shutdown`, `forceShutdown` |

## Click'n'Load

From 0.10, with `click_n_load` on, `127.0.0.1:9666` answers `GET /jdcheck.js`,
`/crossdomain.xml` and `/flash/`, and takes `POST /flash/add` (`urls`, one per line) and
`/flash/addcrypted2` (`crypted`, base64 AES-128-CBC; `jk`, a function returning the hex key —
read as a literal, never run) with `source` and `package`. The links become a list in
[Links to pick from](#links-to-pick-from) with `"source": "Click'n'Load"`; nothing is
downloaded. The answer is `success` or `failed: <why>`. `/flash/addcrypted` (DLC) is refused.

## The window

#### `POST /api/window/show`

Ask the window to come forward (from 0.9): `{ "ok": true, "window": true }`. `window` says whether
a window has asked for the list in the last 15 seconds; when it is `false`, starting one is the
caller's to do (`reidm-host` starts `reidm-gui`). The window says it is one by sending
`X-Reidm-Window: 1` with `GET /api/downloads/rows`.

## Errors

| Status | |
|---|---|
| `400` | refused, with the reason in plain text (JSON on `/ext/`) — or the body isn't valid JSON |
| `401` | missing or wrong `X-Reidm-Token` |
| `403` | wrong `Host`, or an `Origin` that isn't allowed |
| `404` | no such endpoint or action, or no such download |
| `413` | the body is bigger than this endpoint accepts (see [Authentication](#authentication)) |
| `415` | a JSON body without `Content-Type: application/json` |
| `422` | valid JSON of the wrong shape, such as a missing `url` |
| `500` | new settings are in effect but couldn't be saved |
| `502` | another service or site refused, or didn't answer (debrid, galleries, feeds), with its reason |
