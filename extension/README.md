# reIDM Integration (browser extension)

A Manifest V3 extension for Chromium-based browsers (Chrome, Edge, Brave, Vivaldi, Opera,
Chromium; version 109 or later, from 1.10) and, from 1.8, for Firefox through the Firefox build (115 or later from 1.10; 128 or later for the page hook),
that hands the browser's downloads, links and page media to the **reIDM** download manager. It is
reIDM's own and doesn't depend on, or talk to, any other download manager's extension.

**For users:** installing, what it does with your downloads, every setting, and privacy are in
[docs/BROWSER_INTEGRATION.md](../docs/BROWSER_INTEGRATION.md). This file is for working on the
extension.

## Loading it from this folder

1. Open `chrome://extensions` (or `edge://`, `brave://`, `vivaldi://`, `opera://extensions`).
2. Turn on **Developer mode**.
3. **Load unpacked** → this `extension/` folder.

The ID is always `pgeonmdaagbiccimgojpafdjcipcfnlc`: it is derived from the public `key` in
`manifest.json`, so the native-messaging host manifests can name it ahead of time. Keep the key
when packing or publishing, or the ID — and with it the native host's `allowed_origins` — changes.

After editing a file, press the reload arrow on the extension's card. Run reIDM (`reidm daemon`,
or open the window) for it to talk to.

## Firefox

Firefox 115 and later runs the same extension from a build of this folder:

```sh
node tools/build-firefox-extension.mjs          # dist/firefox-extension/ and the zip
npx web-ext lint --source-dir dist/firefox-extension
```

Then open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on**, and pick
`dist/firefox-extension/manifest.json`. Firefox removes temporary add-ons when it closes; sign the
zip for a permanent install (see [docs/BROWSER_INTEGRATION.md](../docs/BROWSER_INTEGRATION.md)).

The build makes three changes to the shared sources:

* `tools/firefox-shim.mjs` is prepended to every script and `chrome.` is renamed to `reidmApi.`.
  Firefox gives promises on `browser.*`, while this code is written for Chrome's mix of promises
  and callbacks (including `runtime.lastError`); the shim supports both under one name.
* The manifest becomes a Firefox one: an event page with module scripts (Firefox has no MV3
  service workers), the gecko ID `reidm@zektopic.in` (which reIDM's native host admits), the
  required data-collection declaration, and Firefox 115 as the minimum (ESR 115 is the last on
  Windows 7 and 8). The page hook needs Firefox 128, the first whose
  `scripting.registerContentScripts` supports `world: "MAIN"`; on 115 its registration fails and
  the worker carries on with the manifests `webRequest` sees.
* `inject.js` stays a registered content script, not a web-accessible resource: pages cannot
  fetch it, exactly as in Chromium.

Firefox has no `chrome.downloads.onDeterminingFilename`. The worker's non-Chromium path pauses a
download when it is created and offers it; reIDM's taking the file cancels the browser's copy, and
declining gives it back. In Firefox a pause is a cancel that keeps what has arrived so far, so a
download caught before its first bytes can't be resumed: `giveBack()` then starts it again, in its
own container, and says so if even that fails. A very small file may finish before the pause
lands, and then stays with Firefox. Links, the right-click menu, the video picker, playlists and the grabber are unchanged.

## How it works

| Part | Does |
|---|---|
| `defaults.js` | Every setting's default, loaded by the worker, the content scripts and the options page alike. |
| `service-worker.js` | Holds each browser download in `chrome.downloads.onDeterminingFilename` (Chromium; Firefox pauses it on creation instead, in the same function), pauses it, writes it down (`storage.local`, `reidm-pending:<id>`, with the holding worker's id), offers it to reIDM with the cookies for that address from the right cookie store, and only then cancels the browser's copy (or resumes it, if reIDM refused). A worker that starts resumes whatever another worker left held. Also: the dialog queue, the media list, context menus, the popup's data, starting reIDM through native messaging, and a once-a-minute check that reIDM is running. |
| `confirm.html`, `confirm.js` | The *Download file info* dialog: one window, a queue of requests, over a port named `confirm`. |
| `later-menu.js` | *Download later* with the user's own queues, in the dialog and the grabber. |
| `content.js` | Stops plain left clicks on links to listed file types and asks the service worker to hand them over, replaying the click for the browser when reIDM declines. While media detection is on: reports media it sees in the DOM (only added nodes, debounced into idle time) and shows the video button and picker, over the video that plays; a video inside an open shadow root is found too. |
| `inject.js` | Registered by the service worker as a `document_start` content script in the page's own world (`chrome.scripting.registerContentScripts`, `world: "MAIN"`), only while media detection is on. Sees the page's `fetch`/XHR responses — YouTube player data (kept per video id), HLS and DASH manifests — which `chrome.webRequest` can't read. Observes only; never changes a request. It is not a web-accessible resource, so pages can't fetch it; one that looks closely can still tell from its wrapped `fetch` that something like reIDM is there. |
| `grabber.html`, `grabber.js` | The resource grabber: everything a page offers, from every frame, with filters, sizes, and batch hand-off. |
| `popup.html`, `popup.js` | The toolbar popup: status, the capture switches, recent hand-offs, the media on this page. |
| `options.html`, `options.js` | Capture rules, file types, excluded sites, the port, media detection. |

The rules for which downloads stay with the browser are in `keepReason()` in
`service-worker.js`; the reasons it returns are what the popup shows under *Just now*.

### Talking to reIDM

Over HTTP to `http://127.0.0.1:61002`: `GET /ext/ping`, `POST /ext/add`, `POST /ext/add-batch`
([docs/API.md](../docs/API.md#browser-extension-endpoints)). Two details matter:

- **Requests come from the service worker, never from a content script.** A content script's
  `fetch` carries the *page's* origin and is subject to CORS; the service worker's POST carries
  `Origin: chrome-extension://<id>`, which reIDM accepts.
- **reIDM authorises these endpoints by origin, not by a token** — the extension can't read
  reIDM's token file. Browsers set `Origin` themselves, a page can't forge an extension's, and
  reIDM answers CORS preflights only for extension origins.

Every `/ext/add` carries a `request_id` (a random UUID), the same on the one retry after a
timeout, so reIDM can answer a repeat with its first answer. Before each hand-off of an http(s)
link the worker pings reIDM: if `/ext/ping` reports `refresh_armed: {id, name}`, the dialog first
asks "Use this link to refresh *name*?", and the answer goes to `/ext/add` as `refresh_id: <id>`
(Refresh) or `no_refresh: true` (New download). Without the field, nothing is asked or sent.

To start reIDM, it sends `{"cmd":"launch"}` to the native-messaging host `com.zektopic.reidm`
(`reidm-host`), which starts the service and replies once it answers.

### Debugging

Click *service worker* on the extension's card for its console. `globalThis.reidm` exposes
`reidm.status()`, `await reidm.ping()`, `await reidm.launchReidm()`, and `reidm.stats` — how
often the network listeners ran, how many manifests were re-fetched, how often the status was
written. On an idle browser all three should stand still.

Messages from content scripts are limited to `media`, `formats-for-tab`, `capture-link`,
`bypass`, `open-tab`, `download-format`, `page-navigated`, `hide-button` and `wanted`, and what they carry is checked; everything else is
accepted only from the extension's own pages.

The end-to-end test, `tools/capture-test.mjs`, loads this folder into a real Chromium and checks
the whole hand-off — see [docs/BUILDING.md](../docs/BUILDING.md#the-real-browser-tests). Run it
after any change to the capture path.

## Limits that come from the platform

- **DRM-protected streams** (Widevine, PlayReady, FairPlay) can't be captured by any tool — the keys
  never reach the page. Any other quality of an HLS or DASH stream goes to reIDM's yt-dlp by the
  address of its *manifest* (`manifest` on each format, `manifestFormat()` in the worker), never by its
  own: that one often has the picture alone, or doesn't exist.
- **A page's own video** (*Best* and *MP3* in the picker, *This page's video* in the popup and the
  menu) is asked for by the page's address, for yt-dlp to look at. `reidmVideoPage()` in `defaults.js`
  knows what a video's address looks like on the big sites, by the same list as reIDM; `pageOf()` in
  `content.js` finds the post a video is in. The worker takes such an address from a page only when it
  is on that page's own site; otherwise it uses the one the browser has for the tab or frame.
- **YouTube's formats are resolved by reIDM, not here.** They carry a `signatureCipher` (or no
  address at all) that only the player's own obfuscated code unscrambles; an extension mustn't
  reimplement that. On YouTube the picker sends the page and a yt-dlp format selector instead
  (`media` in `/ext/add`, built by `ytdlpFormat()` in `service-worker.js`), and reIDM runs
  yt-dlp. A reIDM older than 0.5 says nothing about `media` in `/ext/ping`; the extension then
  refuses rather than have it save the watch page.
- **Addresses built and used inside a Web Worker, WebSocket or WebAssembly player** are outside
  the page hook's reach; `chrome.webRequest` still sees the resulting requests, so most media is
  found anyway.
- **Safari** isn't supported. In **Firefox** a download can't be held before it starts, only paused
  once it has: Firefox lacks Chromium's `onDeterminingFilename` (see [Firefox](#firefox)).

## Permissions

| Permission | Why |
|---|---|
| `downloads` | hold, pause, cancel, erase and resume the browser's downloads |
| `cookies` | the cookies a hand-off needs, read for that one address at that moment |
| `nativeMessaging` | start reIDM when it isn't running |
| `webRequest` | notice media and form submissions (observation only) |
| `contextMenus` | the right-click entries |
| `tabs`, `scripting` | per-tab media lists, the grabber, and registering the page hook |
| `storage`, `alarms` | settings, held downloads and recent hand-offs; the once-a-minute check that reIDM is running |
| `notifications` | *Downloading in reIDM*, and why reIDM couldn't take a download |
| host access to all sites | media detection, click interception, the grabber, and (with `cookies`) the cookies of the address handed over |

Host access is not made optional (`optional_host_permissions`, review L18): without it no
cookies can be read, so a fresh install would hand reIDM signed-in downloads it then can't fetch,
and click interception wouldn't run. Asking per site would make the first download from each
site behave differently from the next; asking for all sites at first run is the same grant with
an extra prompt.
