#!/usr/bin/env node
// End-to-end test of browser download capture, in a real Chromium, with no dependencies.
//
// Why not Playwright: Playwright manages downloads itself (CDP `Browser.setDownloadBehavior`),
// and with that in force Chrome decides download paths without asking extensions — the very
// hook reIDM's extension relies on would never run, and a test would pass or fail for reasons
// that have nothing to do with a real browser. This drives Chromium over plain CDP instead,
// leaves downloads entirely to the browser's own settings, and uses *trusted* input events
// (`Input.dispatchMouseEvent`), because the extension deliberately ignores synthetic clicks.
//
// What it checks, against a local test site and a real reIDM daemon:
//   1. a file link is taken on click, after the "Download file info" dialog shows its name and
//      size and the user presses Start download: reIDM has it, the browser never requested it,
//      and a notification says so;
//   1b. Cancel in that dialog, for a download the browser started: nobody downloads it;
//   2. a download only recognisable from its response headers is taken from the browser:
//      reIDM has it and the browser kept nothing — not even a 2 KB file;
//   3. cookies reach reIDM, so a download behind a login works;
//   4. a form POST that returns a file stays with the browser;
//   5. Alt+click leaves the download to the browser;
//   6. a "file" link that is really a web page opens in the browser instead of being saved;
//   7. with reIDM stopped, the extension starts it through the native host and still takes over;
//   8. with reIDM stopped and no native host, the browser simply downloads the file;
//   9. the resource grabber lists what the page offers, hides noise, and hands the selection over;
//  10. a magnet link goes to reIDM as a torrent, and the browser does nothing with it; with
//      "Take magnet links" off it is left alone; a site paused from the popup keeps its
//      downloads in the browser;
//  11. the dialog: Enter on Cancel cancels; two downloads at once share one window and are both
//      written down while held; the popup's "Download selected" survives the popup closing; the
//      "best quality" video row; a refusal says the browser has it; a window closed at once, or
//      a worker stopped while two downloads are held, never leaves a download stuck;
//  12. with the dialog off, a program still asks; a page cannot use privileged messages, spoof
//      a YouTube download or store junk; an unchanged status is not rewritten; cookie stores;
//  13. finding media: a live stream is not re-fetched in a loop, per-tab badges, relative and
//      SPA manifests, YouTube SPA navigation, images never wake the worker, and the page hook
//      exists only while media detection is on;
//  13b. the "Download with reIDM" button over a video: it appears inside the video, its picker
//      lists the video the page plays, a row hands it to reIDM, a video inside an open shadow
//      root is found too, and a YouTube page lists the player's qualities, Best first;
//  14. while reIDM waits for a new address, a captured link asks "Use this link to refresh …?":
//      Refresh moves the waiting download to the link, New download adds the link as its own
//      (at once with the dialog off). Skipped, saying so, against a service that doesn't report
//      `refresh_armed` in /ext/ping (before 0.8);
//  15. a hand-off that timed out is asked again with the same `request_id`.
//  16. somebody always has the file, and nobody else gets the user's cookies (the audit of
//      December 2026):
//      a tab left open while the extension was updated still downloads;
//      a web page is not taken in place of the file;
//      a download that can't be resumed is started again;
//      a page can't use the extension to make requests with the user's SameSite=Strict cookies, nor
//      hang it with a made-up manifest;
//      nothing from an incognito page is asked for with the normal profile's cookies;
//      other sites get no more of the page's address than the browser would tell them;
//      a slow form's file stays with the browser;
//      programs with a disguised name ask, "Never on this site" covers what a page starts elsewhere,
//      and a dialog that vanishes doesn't block the next one.
//  17. videos: a quality of an HLS stream whose sound is apart, and of a DASH video, is asked for by
//      its manifest, so that it comes whole; a stream ticked in the popup is a video, not a playlist;
//      a video's page pasted into the popup or right-clicked is the video, not a web page;
//      where a page gives nothing away, the button and the popup offer the video by its page, in a
//      feed by its post, and never by an address a page made up;
//      the button can be closed for a video and for a site, is an icon on a small video or by choice,
//      goes in full screen, and can be off;
//      a dubbed video's sound is picked by its language.
//  18. links: one whose file type has a long name is taken on click; the server's name for a file is
//      the one it gets, unless the user or the page gave it another; the links in a selection go to
//      reIDM, one at once, several through the grabber; a cookie that the browser keeps apart per site
//      reaches reIDM from the site it was set under, and from no other; the dialog's folders and queues,
//      and the grabber's queues; with "Only what I Alt+click" nothing else is taken; a link given by hand
//      that the site refuses reIDM, and not the browser, is downloaded by the browser; what stays with the
//      browser keeps the name another extension gives it, is the file and not the page before it after an
//      Alt+click, and follows the page's rules when its link hides the page; thousands of links at once.
//
// REIDM_PROMPT=1 turns on the browser's "Ask where to save each file" and runs checks 1–2 and
// the dialog checks that end with reIDM taking the download;
// REIDM_ONLY_GRABBER=1 runs check 9 only, REIDM_ONLY_SAFETY=1 check 16 only, REIDM_ONLY_VIDEO=1 check
// 17 only, REIDM_ONLY_LINKS=1 check 18 only; KEEP=1 keeps the temporary profile and logs.
//
// yt-dlp is a stand-in that notes what it was asked for: nothing here reaches the internet.
//
// Usage (needs a display; use xvfb-run on a headless machine):
//   cargo build -p reidm -p reidm-host
//   xvfb-run -a node tools/capture-test.mjs --chrome /path/to/chrome
//
// On Windows, browsers find native hosts through the registry, and the service registers itself
// for Chrome, Edge, Brave and Vivaldi when it starts. The test notes those registrations first and
// puts them back at the end; checks 7 and 8 add and remove the one under
// HKCU\Software\<--host-key>\NativeMessagingHosts (default Google\Chrome, which Chrome for
// Testing reads too). Stop any running reIDM first: the test needs its ports.
//
// Exits non-zero if any check fails.

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const args = Object.fromEntries(
  process.argv.slice(2).flatMap((a) => (/^--[\w-]+=/.test(a) ? [a.slice(0, a.indexOf('=')), a.slice(a.indexOf('=') + 1)] : [a])).reduce((acc, a, i, all) => (a.startsWith('--') ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const WIN = process.platform === 'win32';
const EXE = WIN ? '.exe' : '';
/** The newest Chromium that Playwright has installed (`npx playwright install chromium`). */
function playwrightChromium() {
  const root = path.join(os.homedir(), '.cache/ms-playwright');
  const builds = (fs.existsSync(root) ? fs.readdirSync(root) : [])
    .filter((d) => /^chromium-\d+$/.test(d))
    .sort((a, b) => Number(b.split('-')[1]) - Number(a.split('-')[1]));
  for (const b of builds) {
    const exe = path.join(root, b, 'chrome-linux64', 'chrome');
    if (fs.existsSync(exe)) return exe;
  }
  return null;
}
const CHROME = args.chrome || process.env.CHROME_PATH || playwrightChromium();
if (!CHROME) {
  console.error('No browser: pass --chrome PATH, set CHROME_PATH, or run `npx playwright install chromium`.');
  process.exit(2);
}
const BIN = path.resolve(args.bin || path.join(ROOT, 'target/debug'));
const EXT = path.resolve(args.extension || path.join(ROOT, 'extension'));
const EXT_ID = 'pgeonmdaagbiccimgojpafdjcipcfnlc';
const hostKey = (base) => `HKCU\\Software\\${base}\\NativeMessagingHosts\\com.zektopic.reidm`;
const HOST_KEY = hostKey(args['host-key'] || 'Google\\Chrome');
const REG_KEYS = ['Google\\Chrome', 'Microsoft\\Edge', 'BraveSoftware\\Brave-Browser', 'Vivaldi'].map(hostKey);
const regValue = (key) => /REG_SZ\s+(.*)/.exec(spawnSync('reg', ['query', key, '/ve'], { encoding: 'utf8' }).stdout || '')?.[1].trim();
const savedReg = WIN ? new Map(REG_KEYS.map((k) => [k, regValue(k)])) : new Map();
const SITE_PORT = Number(args['site-port'] || 18871);
const CDP_PORT = Number(args['cdp-port'] || 9333);
const API = 'http://127.0.0.1:61002';

const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-capture-'));
const DATA = path.join(WORK, 'data'); // the daemon's data folder
const REIDM_DL = path.join(WORK, 'reidm-downloads');
const BROWSER_DL = path.join(WORK, 'browser-downloads');
const PROFILE = path.join(WORK, 'profile');
for (const d of [DATA, REIDM_DL, BROWSER_DL, path.join(PROFILE, 'Default')]) fs.mkdirSync(d, { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
function check(name, ok, detail = '') {
  results.push({ name, ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
}

// ── the test site ───────────────────────────────────────────────────────

const body = (n, seed) => Buffer.from(Array.from({ length: n }, (_, i) => (i * 7 + seed) % 251));
const FILES = {
  '/files/app.zip': body(3 << 20, 1),
  '/files/alt.zip': body(64 << 10, 2),
  '/files/paused.zip': body(64 << 10, 3),
  '/files/some.torrent': body(3000, 21),
  '/dl/report': body(2 << 20, 3),
  '/dl/tiny': body(2048, 4),
  '/private/secret.bin': body(1 << 20, 5),
  '/dl/launched': body(512 << 10, 6),
  '/dl/fallback': body(300 << 10, 7),
  '/dl/cancelled': body(100 << 10, 8),
  '/dl/enter': body(90 << 10, 11),
  '/dl/two-a': body(120 << 10, 12),
  '/dl/two-b': body(130 << 10, 13),
  '/dl/refuse': body(150 << 10, 14),
  '/dl/closed': body(110 << 10, 15),
  '/files/q1.zip': body(70 << 10, 16),
  '/files/q2.zip': body(80 << 10, 17),
  '/files/setup.exe': body(60 << 10, 18),
  // Refreshing an address (M14): two downloads waiting for one, a mirror of the first, and two
  // other files that are not either.
  '/files/rfa.zip': body(140 << 10, 23),
  '/files/rfb.zip': body(150 << 10, 24),
  '/dl/other': body(160 << 10, 25),
  '/files/other.zip': body(170 << 10, 26),
  // Check 16.
  '/files/after.zip': body(50 << 10, 31),
  '/dl/once': body(52 << 10, 32),
  '/files/cross.zip': body(56 << 10, 34),
  '/files/named.zip': body(58 << 10, 35),
  '/files/dot.zip': body(60 << 10, 36),
  '/dl/vanished': body(62 << 10, 37),
  '/dl/next': body(64 << 10, 38),
  '/dl/skipped': body(66 << 10, 39),
  '/files/skipped.zip': body(68 << 10, 40),
};
// Check 18.
FILES['/files/model.safetensors'] = body(72 << 10, 41);
FILES['/files/soon.zip'] = body(74 << 10, 44);
FILES['/files/sorted.zip'] = body(76 << 10, 45);
FILES['/files/own.zip'] = body(78 << 10, 46);
FILES['/dl/hidden'] = body(80 << 10, 47);
FILES['/mirror/rfa.zip'] = FILES['/files/rfa.zip'];
/** Served a little at a time, so a download the extension pauses is really still unfinished. */
const SLOW = { '/slow/a': body(600 << 10, 21), '/slow/b': body(700 << 10, 22), '/slow/lost': body(400 << 10, 33) };
const log = [];

const PAGE = `<!doctype html><html><head><title>capture test</title>
<style>a,button{display:block;margin:6px;font:16px sans-serif}</style></head><body>
<a id="file" href="/files/app.zip">app.zip (file link)</a>
<a id="report" href="/dl/report?id=7">report (attachment, no extension)</a>
<a id="tiny" href="/dl/tiny?id=8">tiny (2 KB attachment)</a>
<a id="private" href="/private/secret.bin">secret.bin (needs the login cookie)</a>
<a id="alt" href="/files/alt.zip">alt.zip (Alt+click)</a>
<a id="paused" href="/files/paused.zip">paused.zip (the site is paused)</a>
<a id="fake" href="/files/fake.zip">fake.zip (really a web page)</a>
<a id="launched" href="/dl/launched?id=9">launched (reIDM stopped, host registered)</a>
<a id="fallback" href="/dl/fallback?id=10">fallback (reIDM stopped, no host)</a>
<a id="cancelled" href="/dl/cancelled?id=11">cancelled (Cancel in the dialog)</a>
<a id="enter" href="/dl/enter?id=12">enter (Enter on Cancel)</a>
<a id="refuse" href="/dl/refuse?id=13">refuse (reIDM is refused, the browser is not)</a>
<a id="closed" href="/dl/closed?id=14">closed (dialog closed at once)</a>
<a id="setup" href="/files/setup.exe">setup.exe (a program)</a>
<a id="mirror" href="/mirror/rfa.zip">rfa.zip from a mirror (refresh)</a>
<a id="other" href="/dl/other?id=30">other (not the download being refreshed)</a>
<a id="other2" href="/files/other.zip">other.zip (not the download being refreshed either)</a>
<a id="magnet" href="magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Test%20Torrent.bin">a magnet link</a>
<a id="torrentfile" href="/files/some.torrent">some.torrent (torrents are off)</a>
<form method="post" action="/post/export"><input type="hidden" name="q" value="1">
<button id="post" type="submit">POST export</button></form>
</body></html>`;

// Check 16. `localhost` and `127.0.0.1` are the same server, but two sites to a browser.
const OTHER = `http://localhost:${SITE_PORT}`;
const SAFETY = `<!doctype html><html><head><title>safety</title>
<style>a,button{display:block;margin:4px;font:14px sans-serif}</style></head><body>
<a id="here" href="#here">here (goes nowhere)</a>
<a id="after" href="/files/after.zip">after.zip (the extension was updated since)</a>
<a id="once" href="/dl/once">once (a one-time link)</a>
<a id="lost" href="/slow/lost">lost (cannot be resumed)</a>
<a id="cross" href="${OTHER}/files/cross.zip" download="cross.zip">cross.zip (on another site)</a>
<a id="named" href="${OTHER}/files/named.zip">named.zip (on another site)</a>
<a id="silent" rel="noreferrer" href="/files/named.zip?here">named.zip (here, noreferrer)</a>
<form method="post" action="/post/slow"><input type="hidden" name="q" value="1"><button id="slowpost" type="submit">slow export</button></form>
<a id="dot" href="/files/dot.zip" download="setup.exe.">dot.zip (saved as setup.exe)</a>
<a id="vanished" href="/dl/vanished">vanished (its dialog closes at once)</a>
<a id="next" href="/dl/next">next (the download after it)</a>
<a id="skipped" href="${OTHER}/dl/skipped">skipped (started by a page on the never list)</a>
<a id="skipped2" href="${OTHER}/files/skipped.zip">skipped.zip (the same, by its link)</a>
</body></html>`;
const HASH = '9f86d081884c7d659a2feaa0c55ad015';
FILES[`/dl/${HASH}`] = body(52 << 10, 43);
const LINKS = `<!doctype html><html><head><title>links</title><style>a{display:block;margin:4px;font:14px sans-serif}</style></head><body>
<a id="long" href="/files/model.safetensors">model.safetensors (a type with a long name)</a>
<a id="titled" href="/get/titled.zip">titled.zip (the server calls it something else)</a>
<button id="scripted" onclick="location.href = '/dl/next?scripted'">a download by script</button>
<a id="soon" href="/soon/x.zip">x.zip (a page that starts the download)</a>
<a id="sorted" href="/files/sorted.zip">sorted.zip (another extension names it)</a>
<a id="hidden" rel="noreferrer" href="${OTHER}/dl/hidden">hidden (another site, no referrer)</a>
<a id="nolength" href="/nolength">a small file that doesn't say its size</a>
<a id="hash" href="/dl/${HASH}">a file kept under its checksum</a>
<p id="before">Ten links: <a href="/files/n0.zip">n0</a> <a href="/files/n1.zip">n1</a></p>
<p id="some"><a href="/files/n2.zip">n2</a>, <a href="/about">a page</a>, and http://127.0.0.1:${SITE_PORT}/files/n4.zip as text.</p>
<p id="one">Only <a href="/get?id=9" download="nine.pdf">the ninth</a>.</p><p id="none">No link at all.</p>
<p id="after">${[5, 6, 7, 8].map((n) => `<a href="/files/n${n}.zip">n${n}</a>`).join(' ')}</p>
</body></html>`;
/** Two manifests made to take forever to read: openings that are never closed. */
const EVIL = {
  '/evil.mpd': '<Representation>'.repeat(130000),
  '/evil.m3u8': `#EXTM3U\n${'#EXT-X-STREAM-INF:BANDWIDTH=1\n'.repeat(70000)}`,
};
/** What the extension's own request for a manifest that never ends came to. */
const endless = { opened: 0, closed: 0, bytes: 0 };

// A live HLS stream whose player polls its playlists every second (H4).
const LIVE = `<!doctype html><title>live</title><script>
setInterval(() => fetch('/hls/master.m3u8').then(r => r.text()).then(() => fetch('/hls/media.m3u8')), 1000);
</script>`;
const MASTER = '#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS="avc1.4d401e,mp4a.40.2"\nmedia.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\nmedia.m3u8?hd\n';
const MEDIA_PLAYLIST = '#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nseg1.ts\n';
// Check 17. A film whose sound is a playlist of its own, so that a quality's own address has only the
// picture; and one in DASH, whose qualities have no address but the manifest's. Two of its three
// pictures are written as elements without a content, and what kind each is stands on the set.
const SPLIT = `#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="snd",NAME="English",DEFAULT=YES,URI="split-audio.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=2200000,AVERAGE-BANDWIDTH=2000000,RESOLUTION=1280x720,CODECS="avc1.4d401f,mp4a.40.2",AUDIO="snd"
split-720.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=5200000,AVERAGE-BANDWIDTH=5000000,RESOLUTION=1920x1080,CODECS="avc1.640028,mp4a.40.2",AUDIO="snd"
split-1080.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=140800,CODECS="mp4a.40.2",AUDIO="snd"
split-audio.m3u8
`;
const MPD = `<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static"><Period>
<AdaptationSet mimeType="video/mp4"><SegmentTemplate media="v$RepresentationID$-$Number$.m4s" initialization="v$RepresentationID$.mp4" duration="4"/>
<Representation id="1" codecs="avc1.4d401f" width="1280" height="720" bandwidth="2000000"/>
<Representation id="2" codecs="avc1.640028" width="1920" height="1080" bandwidth="5000000"/>
<Representation id="3" codecs="avc1.4d401e" width="640" height="360" bandwidth="800000"><BaseURL>low/</BaseURL></Representation></AdaptationSet>
<AdaptationSet mimeType="audio/mp4"><Representation id="4" codecs="mp4a.40.2" bandwidth="128000"/></AdaptationSet>
<AdaptationSet mimeType="application/ttml+xml"><Representation id="5" bandwidth="1000"/></AdaptationSet>
</Period></MPD>`;
const FILM = (manifest) => `<!doctype html><title>A film</title><video style="display:block;width:640px;height:360px"></video>
<script>fetch('${manifest}');</script>`;
// A player that gives nothing away: its video is made by a script. And a feed of three posts with one
// each, of which the second has no link of its own.
const PLAYER = 'style="display:block;width:480px;height:270px;margin:40px" muted';
const FEEDS = `<script>for (const v of document.querySelectorAll('video')) { v.src = URL.createObjectURL(new MediaSource()); }
window.play = (i) => document.querySelectorAll('video')[i].dispatchEvent(new Event('playing'));</script>`;
const CLOSED = `<!doctype html><title>Closed</title><a href="/about">about</a><video ${PLAYER}></video>${FEEDS}`;
const FEED = `<!doctype html><title>Feed</title>
<div class="post"><video ${PLAYER}></video><a href="/user/ann">ann</a> <a href="/post/41">2 h</a></div>
<div class="post"><video ${PLAYER}></video><a href="/user/bob">bob</a></div>
<article><video ${PLAYER}></video><a href="/post/43">4 h</a></article>${FEEDS}`;
// A single-page video site: a relative manifest fetch, then another video after pushState (M21, M22).
const hlsBody = (n) => '#EXTM3U\n' + Array.from({ length: n }, (_, i) => `#EXT-X-STREAM-INF:BANDWIDTH=${(i + 1) * 500000},RESOLUTION=${(i + 1) * 320}x${(i + 1) * 180}\nv${i}.m3u8\n`).join('');
const SPA = `<!doctype html><title>spa</title><script>fetch('hls/a.m3u8');
window.next = () => { history.pushState({}, '', '/spa/two'); return fetch('hls/b.m3u8').then(r => r.text()); };</script>`;
// A web-component player: its <video> lives in an open shadow root, where the document's own
// querySelectorAll cannot see it.
const SHADOW = `<!doctype html><title>shadow player</title>
<video-player></video-player>
<script>
customElements.define('video-player', class extends HTMLElement {
  connectedCallback() {
    const r = this.attachShadow({ mode: 'open' });
    const v = document.createElement('video');
    v.src = '/media/clip.mp4';
    v.style.cssText = 'display:block;width:640px;height:360px';
    r.appendChild(v);
  }
});
</script>`;
// YouTube's shape, on the test site: the global describes the first video, the player API the
// next one (H6).
const ytPlayer = (id, title, itag) => ({ videoDetails: { videoId: id, title }, streamingData: { formats: [{ itag, mimeType: 'video/mp4; codecs="avc1.42001E, mp4a.40.2"', qualityLabel: '360p', height: 360, url: `https://example.invalid/${id}` }] } });
const YT = `<!doctype html><title>Video A - YouTube</title><script>
window.ytInitialPlayerResponse = ${JSON.stringify(ytPlayer('AAAAAAAAAAA', 'Video A', 18))};
window.toB = () => { history.pushState({}, '', '/yt?v=BBBBBBBBBBB'); document.title = 'Video B - YouTube'; return fetch('/youtubei/v1/player', { method: 'POST' }).then(r => r.json()); };
window.toC = () => { history.pushState({}, '', '/yt?v=CCCCCCCCCCC'); document.title = 'Video C - YouTube'; };
</script><video id="player" style="display:block;width:640px;height:360px"></video>`;
// A dubbed video: each quality of its sound once for each language, the original not first.
const dubbed = [['de.3', 'German', false], ['en-US.4', 'English (United States) original', true], ['fil.10', 'Filipino', false]].flatMap(([id, displayName, audioIsDefault]) => [251, 140].map((itag) => (
  { itag, mimeType: itag === 251 ? 'audio/webm; codecs="opus"' : 'audio/mp4; codecs="mp4a.40.2"', bitrate: itag === 251 ? 130000 : 129000, audioTrack: { id, displayName, audioIsDefault } })));
const YT_DUB = `<!doctype html><title>Dubbed - YouTube</title><script>
window.ytInitialPlayerResponse = ${JSON.stringify({ videoDetails: { videoId: 'DDDDDDDDDDD', title: 'Dubbed' }, streamingData: { adaptiveFormats: [{ itag: 137, mimeType: 'video/mp4; codecs="avc1.640028"', qualityLabel: '1080p', height: 1080 }, ...dubbed] } })};
</script><video style="display:block;width:640px;height:360px"></video>`;
// Lots of images and scripts, none of them media (M5).
const BUSY = `<!doctype html><title>busy</title>${Array.from({ length: 60 }, (_, i) => `<img src="/img/icon.svg?${i}" width=4>`).join('')}`;

const svg = (w, h) => `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><rect width="100%" height="100%" fill="#3b8cff"/></svg>`;
const GALLERY = `<!doctype html><html><head><title>gallery</title>
<meta property="og:image" content="/img/card.svg"></head><body>
<img id="big" src="/img/big.svg" alt="big picture">
<img src="/img/icon.svg" alt="icon">
<img srcset="/img/a-480.svg 480w, /img/a-1080.svg 1080w" src="/img/a-480.svg" sizes="200px" alt="responsive">
<img data-src="/img/lazy.svg" src="/img/icon.svg" alt="lazy">
<div style="width:200px;height:100px;background-image:url('/img/bg.svg')"></div>
<video src="/media/clip.mp4" poster="/img/poster.svg"><track src="/media/subs.vtt" srclang="en"></video>
<a href="/files/doc.pdf">the manual</a>
<a href="/files/app.zip">the app</a>
<a href="/files/model.safetensors">the model</a>
<a href="/about">about us</a>
<script>fetch('/api/data.json').catch(() => {});</script>
</body></html>`;
const SVGS = { '/img/big.svg': svg(800, 600), '/img/icon.svg': svg(16, 16), '/img/a-480.svg': svg(480, 320), '/img/a-1080.svg': svg(1080, 720),
  '/img/lazy.svg': svg(640, 480), '/img/bg.svg': svg(400, 200), '/img/poster.svg': svg(1280, 720), '/img/card.svg': svg(1200, 630) };

const site = http.createServer((req, res) => {
  const u = new URL(req.url, `http://127.0.0.1:${SITE_PORT}`);
  if (u.pathname === '/gallery') {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end(GALLERY);
  }
  if (SVGS[u.pathname]) {
    res.writeHead(200, { 'Content-Type': 'image/svg+xml' });
    return res.end(SVGS[u.pathname]);
  }
  if (['/media/clip.mp4', '/media/subs.vtt', '/files/doc.pdf', '/api/data.json', '/about'].includes(u.pathname)) {
    const type = { '.mp4': 'video/mp4', '.vtt': 'text/vtt', '.pdf': 'application/pdf', '.json': 'application/json' }[path.extname(u.pathname)] || 'text/html';
    const data = body(u.pathname === '/media/clip.mp4' ? 300 << 10 : 4096, 9);
    res.writeHead(200, { 'Content-Type': type, 'Content-Length': data.length, 'Accept-Ranges': 'bytes' });
    return res.end(data);
  }
  log.push({ method: req.method, path: u.pathname, range: req.headers.range, cookie: req.headers.cookie || '', mode: req.headers['sec-fetch-mode'] || '', site: req.headers['sec-fetch-site'] || '', referer: req.headers.referer || '' });
  if (u.pathname === '/safety' && u.searchParams.has('strict')) res.setHeader('Set-Cookie', 'strict=1; Path=/; SameSite=Strict');
  const page = { '/safety': SAFETY, '/links': LINKS, '/live': LIVE, '/spa/one': SPA, '/yt': YT, '/yt-dub': YT_DUB, '/busy': BUSY, '/shadow': SHADOW, '/watch': '<!doctype html><title>a video page</title>',
    '/closed': CLOSED, '/feed': FEED, '/clip/7': CLOSED, '/framed': `<!doctype html><title>framed</title><iframe src="${OTHER}/clip/7" width="700" height="420"></iframe>`,
    '/small': CLOSED.replace('480px;height:270px', '320px;height:180px'),
    '/framing': `<!doctype html><title>framing</title><iframe src="${OTHER}/kept?v=yes"></iframe>`,
    '/film/hls': FILM('/hls/split.m3u8'), '/film/dash': FILM('/dash/film.mpd') }[u.pathname];
  if (page) {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end(page);
  }
  if (u.pathname === '/hls/master.m3u8' || u.pathname === '/hls/media.m3u8') {
    res.writeHead(200, { 'Content-Type': 'application/vnd.apple.mpegurl' });
    return res.end(u.pathname === '/hls/master.m3u8' ? MASTER : MEDIA_PLAYLIST);
  }
  if (u.pathname === '/hls/split.m3u8' || u.pathname === '/dash/film.mpd') {
    res.writeHead(200, { 'Content-Type': u.pathname.endsWith('.mpd') ? 'application/dash+xml' : 'application/vnd.apple.mpegurl' });
    return res.end(u.pathname.endsWith('.mpd') ? MPD : SPLIT);
  }
  if (u.pathname === '/spa/hls/a.m3u8' || u.pathname === '/spa/hls/b.m3u8') {
    res.writeHead(200, { 'Content-Type': 'application/vnd.apple.mpegurl' });
    return res.end(hlsBody(u.pathname.endsWith('a.m3u8') ? 3 : 1));
  }
  if (u.pathname === '/youtubei/v1/player') {
    req.resume();
    res.writeHead(200, { 'Content-Type': 'application/json' });
    return res.end(JSON.stringify(ytPlayer('BBBBBBBBBBB', 'Video B', 22)));
  }
  if (SLOW[u.pathname] && !(u.pathname === '/slow/lost' && req.headers.range)) {
    const data = SLOW[u.pathname];
    res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Disposition': `attachment; filename="${path.basename(u.pathname)}.bin"`, 'Content-Length': data.length });
    let at = 0;
    const tick = () => {
      if (res.destroyed) return;
      res.write(data.subarray(at, at + (20 << 10)));
      at += 20 << 10;
      if (at < data.length) setTimeout(tick, 150);
      else res.end();
    };
    return tick();
  }
  if (u.pathname === '/kept') {
    // Framed by a page of the other site: its cookie is kept for that page's site alone (CHIPS).
    res.writeHead(200, { 'Content-Type': 'text/html', 'Set-Cookie': `apart=${u.searchParams.get('v')}; Path=/; Secure; SameSite=None; Partitioned` });
    return res.end('<!doctype html><title>kept apart</title>');
  }
  if (u.pathname.startsWith('/get')) {
    // A file whose address says nothing of its name; it takes a moment to say so when asked for its size.
    const data = body(40 << 10, 42);
    const head = { 'Content-Type': 'application/pdf', 'Content-Disposition': `attachment; filename="Report ${u.searchParams.get('id') || 'x'}.pdf"`, 'Accept-Ranges': 'bytes' };
    if (req.method === 'HEAD') return void setTimeout(() => (res.writeHead(200, { ...head, 'Content-Length': data.length }), res.end()), 2500);
    const r = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
    const part = r ? data.subarray(Number(r[1]), r[2] ? Number(r[2]) + 1 : undefined) : data;
    res.writeHead(r ? 206 : 200, { ...head, 'Content-Length': part.length, ...(r ? { 'Content-Range': `bytes ${r[1]}-${Number(r[1]) + part.length - 1}/${data.length}` } : {}) });
    return res.end(part);
  }
  if (u.pathname === '/dl/refuse' && req.headers.range) {
    // reIDM checks with a ranged request; the browser's own request has none.
    res.writeHead(403);
    return res.end('no');
  }
  if (u.pathname === '/dl/never') {
    res.writeHead(403);
    return res.end('no');
  }
  if (u.pathname === '/dl/once' && req.headers.range) {
    // The browser used the link; whoever asks next gets a page about it.
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end('<!doctype html><title>This link has been used</title>');
  }
  if (u.pathname === '/act' || u.pathname === '/act/list.m3u8') {
    res.writeHead(200, { 'Content-Type': u.pathname === '/act' ? 'text/html' : 'application/vnd.apple.mpegurl' });
    return res.end(u.pathname === '/act' ? 'done' : MASTER);
  }
  if (EVIL[u.pathname]) {
    res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Length': EVIL[u.pathname].length });
    return res.end(EVIL[u.pathname]);
  }
  if (u.pathname === '/endless.m3u8') {
    const own = req.headers['sec-fetch-site'] === 'none';
    if (own) endless.opened++;
    res.on('close', () => own && endless.closed++);
    res.writeHead(200, { 'Content-Type': 'application/vnd.apple.mpegurl' });
    const chunk = `#EXTM3U\n${'# nothing here\n'.repeat(4000)}`;
    const more = () => {
      if (res.destroyed) return;
      if (own) endless.bytes += chunk.length;
      if (res.write(chunk)) setTimeout(more, 5);
      else res.once('drain', more);
    };
    return more();
  }
  if (u.pathname === '/post/slow') {
    // The form's file takes a while to make; the same address asked with GET is something else.
    const posted = req.method === 'POST';
    req.resume();
    return void setTimeout(() => {
      res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Disposition': 'attachment; filename="slow.csv"', 'Content-Length': 11 });
      res.end(posted ? 'a,b\n1,2\n3,4' : 'not,the one');
    }, posted ? 4000 : 0);
  }
  if (u.pathname === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html', 'Set-Cookie': 'session=ok; Path=/; HttpOnly' });
    return res.end(PAGE);
  }
  if (u.pathname === '/files/fake.zip') {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end('<!doctype html><title>Please sign in</title><h1 id="signin">Please sign in</h1>');
  }
  if (u.pathname === '/soon/x.zip') {
    // "Your download starts soon."
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end(`<!doctype html><title>soon</title><script>setTimeout(() => { location.href = '/files/soon.zip'; }, 500)</script>`);
  }
  if (u.pathname === '/nolength') {
    res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Disposition': 'attachment; filename="nolength.bin"' });
    res.write(body(5000, 48));
    return res.end(body(5000, 49));
  }
  if (u.pathname === '/api/live.mpd') {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    return res.end('{}');
  }
  if (u.pathname === '/sound/short') {
    res.writeHead(200, { 'Content-Type': 'audio/ogg', 'Content-Length': 9000 });
    return res.end(body(9000, 50));
  }
  if (u.pathname === '/post/export' && req.method === 'POST') {
    req.resume();
    res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Disposition': 'attachment; filename="export.csv"', 'Content-Length': 11 });
    return res.end('a,b\n1,2\n3,4');
  }
  const data = FILES[u.pathname];
  if (!data) {
    res.writeHead(404);
    return res.end();
  }
  if (u.pathname.startsWith('/private/') && !/(^|;\s*)session=ok(;|$)/.test(req.headers.cookie || '')) {
    res.writeHead(403);
    return res.end('login required');
  }
  const headers = { 'Accept-Ranges': 'bytes', ETag: '"v1"' };
  if (u.pathname.startsWith('/dl/')) {
    headers['Content-Type'] = 'application/octet-stream';
    headers['Content-Disposition'] = `attachment; filename="${path.basename(u.pathname)}.bin"`;
  } else {
    headers['Content-Type'] = 'application/zip';
  }
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  if (m) {
    const a = Number(m[1]);
    const b = m[2] ? Math.min(Number(m[2]), data.length - 1) : data.length - 1;
    res.writeHead(206, { ...headers, 'Content-Range': `bytes ${a}-${b}/${data.length}`, 'Content-Length': b - a + 1 });
    return res.end(data.subarray(a, b + 1));
  }
  res.writeHead(200, { ...headers, 'Content-Length': data.length });
  res.end(data);
});

// ── reIDM ───────────────────────────────────────────────────────────────

const env = { ...process.env, REIDM_DATA_DIR: DATA, RUST_LOG: 'reidm=info,reidm_core=info' };

// A stand-in for yt-dlp (and the JavaScript runtime reIDM would fetch for it): it notes its arguments,
// one run a line, and saves a few bytes under the name it was given. A shell script, so not on Windows.
const TOOLS = path.join(DATA, 'tools');
if (!WIN) {
  fs.mkdirSync(TOOLS, { recursive: true });
  fs.writeFileSync(path.join(TOOLS, 'yt-dlp'), `#!/bin/sh
echo "$*" >> "$(dirname "$0")/runs.txt"
out=""; home=""; prev=""
for a in "$@"; do
  [ "$prev" = "-o" ] && out="$a"
  [ "$prev" = "-P" ] && case "$a" in home:*) home="\${a#home:}" ;; esac
  prev="$a"
done
file="$home/$(printf '%s' "$out" | sed 's/%(ext)s/mp4/; s/%(title)\.150B/Clip/; s/%(id)s/abc/; s/%(format_id)s/18/; s/%(height&{}p|audio)s/360p/')"
echo "REIDM-NAME $file"
printf video > "$file"
echo "REIDM-FILE $file"
`, { mode: 0o755 });
  fs.writeFileSync(path.join(TOOLS, 'yt-dlp.version'), 'test');
  fs.writeFileSync(path.join(TOOLS, 'deno'), '#!/bin/sh\n', { mode: 0o755 });
  fs.writeFileSync(path.join(TOOLS, 'deno.version'), 'test');
}
let daemon = null;
async function startDaemon() {
  daemon = spawn(path.join(BIN, `reidm${EXE}`), ['daemon', '--dir', REIDM_DL], { env, stdio: ['ignore', 'ignore', 'inherit'] });
  for (let i = 0; i < 100; i++) {
    if (await apiUp()) return;
    await sleep(100);
  }
  throw new Error('daemon did not start');
}
async function stopDaemon() {
  if (daemon) daemon.kill('SIGTERM');
  daemon = null;
  // Wait for both ports, not just the API's: the service closes its HTTP port first and its
  // extension socket only once the list is flushed, and the next run needs both. A daemon the
  // native host started is not our child; stop whatever still holds a port after a grace period.
  for (let i = 0; i < 100; i++) {
    const held = [];
    for (const port of [61001, 61002]) if (await portOpen(port)) held.push(port);
    if (!held.length) return;
    if (i >= 20) {
      for (const port of held) {
        if (WIN) {
          const re = new RegExp(`127\\.0\\.0\\.1:${port}\\s.*LISTENING`);
          const pids = new Set(spawnSync('netstat', ['-ano', '-p', 'TCP'], { encoding: 'utf8' }).stdout.split('\n')
            .filter((l) => re.test(l)).map((l) => l.trim().split(/\s+/).pop()));
          for (const pid of pids) spawnSync('taskkill', ['/F', '/PID', pid]);
        } else {
          spawnSync('fuser', ['-k', '-TERM', `${port}/tcp`]);
        }
      }
    }
    await sleep(100);
  }
  throw new Error('reIDM still holds its ports 10 s after being asked to stop');
}
function portOpen(port) {
  return new Promise((resolve) => {
    const c = net.connect({ host: '127.0.0.1', port }, () => {
      c.destroy();
      resolve(true);
    });
    c.on('error', () => resolve(false));
  });
}
async function apiUp() {
  try {
    await fetch(`${API}/ext/ping`);
    return true;
  } catch {
    return false;
  }
}
function token() {
  return fs.readFileSync(path.join(DATA, 'api-token'), 'utf8').trim();
}
async function reidmItems() {
  const r = await fetch(`${API}/api/downloads`, { headers: { 'X-Reidm-Token': token() } });
  return r.json();
}
const itemFor = (items, p) => items.find((i) => new URL(i.request.url).pathname === p);

// ── Chromium over CDP ───────────────────────────────────────────────────

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    this.handlers = [];
    ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.id && this.pending.has(m.id)) {
        const { resolve, reject } = this.pending.get(m.id);
        this.pending.delete(m.id);
        if (m.error) reject(new Error(`${m.error.message} ${m.error.data || ''}`));
        else resolve(m.result);
      } else if (m.method) {
        for (const h of this.handlers) h(m);
      }
    };
  }
  static async connect(url) {
    const ws = new WebSocket(url);
    await new Promise((resolve, reject) => {
      ws.onopen = resolve;
      ws.onerror = reject;
    });
    return new Cdp(ws);
  }
  /** A reply that never comes (a session whose target went away) fails the call after 30 s
   *  instead of hanging the whole run. */
  send(method, params = {}, sessionId) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => {
      const t = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`no answer to ${method} in 30 s${params.expression ? `: ${params.expression.slice(0, 120)}` : ''} (session ${sessionId === worker ? 'worker' : sessionId === page ? 'page' : sessionId || 'browser'})`));
      }, 30000);
      this.pending.set(id, {
        resolve: (v) => (clearTimeout(t), resolve(v)),
        reject: (e) => (clearTimeout(t), reject(e)),
      });
    });
  }
}

// Another extension, which sorts downloads into folders. The last one loaded has the last word on a name:
// reIDM's is after it.
const SORTER = path.join(WORK, 'sorter');
fs.mkdirSync(SORTER);
fs.writeFileSync(path.join(SORTER, 'manifest.json'), JSON.stringify({ manifest_version: 3, name: 'Sorter', version: '1', permissions: ['downloads'], background: { service_worker: 'w.js' } }));
fs.writeFileSync(path.join(SORTER, 'w.js'), `chrome.downloads.onDeterminingFilename.addListener((d, suggest) => {
  suggest(/sorted/.test(d.url) ? { filename: 'by-the-sorter/' + d.filename } : { filename: '..', conflictAction: 'uniquify' });
});`);

let chrome = null;
let cdp = null;
let page = null; // session id
let worker = null; // session id
const contexts = new Map(); // session id -> execution contexts

async function launchChrome() {
  fs.writeFileSync(
    path.join(PROFILE, 'Default', 'Preferences'),
    JSON.stringify({
      download: { default_directory: BROWSER_DL, prompt_for_download: !!process.env.REIDM_PROMPT, directory_upgrade: true },
      savefile: { default_directory: BROWSER_DL },
      // Without it Chrome keeps an unpacked extension switched off after a reload.
      extensions: { ui: { developer_mode: true } },
      // A page that starts several downloads at once (the dialog-queue checks) would otherwise
      // meet Chrome's "download multiple files?" question.
      profile: { content_settings: { exceptions: { automatic_downloads: { [`http://127.0.0.1:${SITE_PORT},*`]: { setting: 1 } } } } },
    }),
  );
  chrome = spawn(
    CHROME,
    [
      `--user-data-dir=${PROFILE}`,
      `--remote-debugging-port=${CDP_PORT}`,
      `--disable-extensions-except=${SORTER},${EXT}`,
      `--load-extension=${SORTER},${EXT}`,
      // Chrome 137+ ignores --load-extension without this.
      '--disable-features=DisableLoadExtensionCommandLineSwitch',
      '--no-first-run',
      '--no-default-browser-check',
      '--password-store=basic',
      'about:blank',
    ],
    { env, stdio: 'ignore' },
  );
  // A browser that can't start is an error like any other, so the cleanup below still runs.
  let failed = null;
  chrome.once('error', (e) => (failed = e));
  let version;
  for (let i = 0; i < 100 && !version; i++) {
    if (failed) throw failed;
    try {
      version = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/version`)).json();
    } catch {
      await sleep(100);
    }
  }
  if (!version) throw new Error('Chromium did not start');
  cdp = await Cdp.connect(version.webSocketDebuggerUrl);
  // The execution contexts of every attached page, so a check can run code in the extension's
  // content script (its isolated world) rather than the page's.
  cdp.handlers.push((m) => {
    if (m.sessionId && m.sessionId === worker) {
      if (m.method === 'Runtime.exceptionThrown') console.log(`worker: ${m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text}`);
      else if (m.method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(m.params.type)) console.log(`worker ${m.params.type}: ${m.params.args.map((a) => a.value ?? a.description).join(' ')}`);
    }
    if (m.method !== 'Runtime.executionContextCreated') return;
    const list = contexts.get(m.sessionId) || [];
    list.push(m.params.context);
    contexts.set(m.sessionId, list);
  });
  console.log(`browser: ${version.Browser}`);
}

let workerTarget = null;
/** Attach to the extension's worker; `not` is one that is going away, to wait for the next. */
async function attachWorker(not) {
  for (let i = 0; i < 100; i++) {
    const { targetInfos } = await cdp.send('Target.getTargets');
    const sw = targetInfos.find((t) => t.type === 'service_worker' && t.url.startsWith(`chrome-extension://${EXT_ID}/`) && t.targetId !== not);
    if (sw) {
      const { sessionId } = await cdp.send('Target.attachToTarget', { targetId: sw.targetId, flatten: true });
      worker = sessionId;
      workerTarget = sw.targetId;
      // The worker's own errors, so a failure here says what went wrong in it.
      await cdp.send('Runtime.enable', {}, worker).catch(() => {});
      return sw.url;
    }
    await sleep(100);
  }
  return null;
}

async function inWorker(expression) {
  // The worker may have been stopped and restarted since we attached, and a worker just
  // started may not have finished running its script (`reidm` not defined yet).
  for (let attempt = 0; ; attempt++) {
    try {
      const r = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, worker);
      if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
      return r.result.value;
    } catch (e) {
      if (attempt >= 4) throw e;
      await sleep(300);
      await attachWorker();
    }
  }
}

let pageTarget = null;
async function openPage(url) {
  const { targetId } = await cdp.send('Target.createTarget', { url });
  pageTarget = targetId;
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  page = sessionId;
  await cdp.send('Page.enable', {}, page);
  await cdp.send('Runtime.enable', {}, page);
  await sleep(1500);
  // Loaded and drawn twice: before that a click falls on nothing, as it did on a machine that had
  // just started the browser for the first time.
  await Promise.race([
    evalPage(`new Promise((done) => {
      const drawn = () => requestAnimationFrame(() => requestAnimationFrame(() => done(1)));
      document.readyState === 'complete' ? drawn() : addEventListener('load', drawn, { once: true });
    })`).catch(() => {}),
    sleep(15000),
  ]);
}

/** Close every test page (the extension's own pages stay), so none of them is still talking. */
async function closeTestPages() {
  const { targetInfos } = await cdp.send('Target.getTargets');
  for (const t of targetInfos) {
    if (t.type === 'page' && /^https?:\/\/127\.0\.0\.1/.test(t.url)) await cdp.send('Target.closeTarget', { targetId: t.targetId }).catch(() => {});
  }
}

async function evalPage(expression) {
  const r = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, page);
  return r.result.value;
}

/** Press a button in the dialog. Asynchronously: the press may close the window, and an
 *  evaluation whose page goes away never answers. */
const press = (d, id) => d.run(`setTimeout(() => document.getElementById(${JSON.stringify(id)}).click(), 0), true`);

/** Run code as the extension's content script in the current page — what a compromised page
 *  could at worst get to say to the service worker. */
async function inContentScript(expression) {
  const ctx = (contexts.get(page) || []).filter((c) => c.auxData && c.auxData.type === 'isolated' && c.name === 'reIDM Integration').pop();
  if (!ctx) return { error: 'no content script context' };
  const r = await cdp.send('Runtime.evaluate', { expression, contextId: ctx.id, awaitPromise: true, returnByValue: true }, page);
  return r.result.value;
}

/** Ask the page hook for the page's formats, as the content script does. */
const hookAnswer = () => evalPage(`new Promise((resolve) => {
  const id = Math.random();
  addEventListener('message', function on(e) {
    if (e.data && e.data.kind === 'formats-answer' && e.data.id === id) { removeEventListener('message', on); resolve(e.data.payload); }
  });
  postMessage({ __reidmQuery: true, id }, '*');
  setTimeout(() => resolve(null), 3000);
})`);

const confirmTargets = async () => (await cdp.send('Target.getTargets')).targetInfos.filter((x) => x.type === 'page' && x.url.startsWith(`chrome-extension://${EXT_ID}/confirm.html`));
const browserDownloads = () => inWorker('chrome.downloads.search({}).then(d => d.map(x => ({ url: x.url, state: x.state, paused: x.paused, filename: x.filename })))');
/** What the dialog shows: the download's name, the waiting count, its message, which buttons. */
const dialogView = (d) => d.run(`({ url: document.getElementById('url').textContent, name: document.getElementById('name').value,
  waiting: document.getElementById('waiting').hidden ? 0 : parseInt(document.getElementById('waiting').textContent, 10),
  err: document.getElementById('err').textContent, asking: !document.querySelector('.ask').hidden && !document.getElementById('start').disabled,
  close: !document.getElementById('close').hidden, program: !document.getElementById('program').hidden })`);
const dialogShowing = (d, re) => waitFor('the dialog shows it', async () => {
  const v = await dialogView(d).catch(() => null);
  return v && v.asking && re.test(v.url) ? v : null;
}, 15000);
const recent = () => inWorker(`chrome.storage.session.get('reidm-recent-captures').then(o => o['reidm-recent-captures'] || [])`);
async function deleteItem(it) {
  if (it) await fetch(`${API}/api/downloads/${it.id}`, { method: 'DELETE', headers: { 'X-Reidm-Token': token() } });
}

/** A real, trusted click in the middle of the element. `modifiers`: 1 Alt, 2 Ctrl, 4 Meta, 8 Shift. */
async function click(selector, modifiers = 0) {
  const box = await evalPage(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  if (!box) throw new Error(`no ${selector} on ${await evalPage('location.href')}`);
  // Pressed again when the page never saw it: the browser drops input while it is still starting.
  await evalPage(`(window.pressSeen = 0, addEventListener('mousedown', () => { window.pressSeen = 1; }, { capture: true, once: true }))`);
  for (let i = 0; i < 5; i++) {
    for (const type of ['mousePressed', 'mouseReleased']) {
      await cdp.send('Input.dispatchMouseEvent', { type, x: box.x, y: box.y, button: 'left', clickCount: 1, modifiers }, page);
    }
    // No answer: the click has taken the page away, so it was seen.
    const seen = await Promise.race([evalPage('window.pressSeen').catch(() => 1), sleep(1000).then(() => 1)]);
    if (seen !== 0) return;
    await sleep(500);
  }
}

/** Optional: `REIDM_SHOT_CMD="python3 shot.py"` saves a screenshot of the whole display, to see
 *  whether the browser's own download UI ever appears. */
function shot(name) {
  const cmd = process.env.REIDM_SHOT_CMD;
  if (!cmd) return;
  const out = path.join(process.env.REIDM_SHOT_DIR || WORK, `${name}.png`);
  const [exe, ...rest] = cmd.split(' ');
  spawnSync(exe, [...rest, out], { env });
}

const browserFiles = () => fs.readdirSync(BROWSER_DL).filter((f) => !f.startsWith('.'));
const browserRequested = (p) => log.some((l) => l.path === p && l.mode === 'navigate');

async function waitFor(what, fn, ms = 20000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = await fn();
    if (v) return v;
    await sleep(200);
  }
  return null;
}

// ── the checks ──────────────────────────────────────────────────────────

async function grabberChecks() {
  await openPage(`http://127.0.0.1:${SITE_PORT}/gallery`);
  await sleep(1000);
  const tabId = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url.endsWith('/gallery')).id)`);
  const { targetId } = await cdp.send('Target.createTarget', { url: `chrome-extension://${EXT_ID}/grabber.html?tab=${tabId}` });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  await cdp.send('Runtime.enable', {}, sessionId);
  const inGrabber = async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value;
  const rows = await waitFor('grabber rows', async () => {
    const r = await inGrabber(`[...document.querySelectorAll('#rows .url')].map(e => e.textContent)`);
    return r && r.length ? r : null;
  });
  const shown = new Set((rows || []).map((u) => new URL(u).pathname));
  for (const p of ['/img/big.svg', '/img/a-1080.svg', '/img/lazy.svg', '/img/bg.svg', '/img/poster.svg', '/img/card.svg', '/media/clip.mp4', '/media/subs.vtt', '/files/doc.pdf', '/files/app.zip', '/files/model.safetensors']) {
    check(`grabber lists ${p}`, shown.has(p));
  }
  check('grabber hides a 16 px icon by default', !shown.has('/img/icon.svg'));
  check('grabber hides links to pages by default', !shown.has('/about'));
  check('grabber hides the page’s own API calls', !shown.has('/api/data.json'));
  shot('grabber');
  // Pick the documents and archives, and hand them over.
  await inGrabber(`(() => {
    for (const tr of document.querySelectorAll('#rows tr')) {
      const u = tr.querySelector('.url').textContent;
      if (/doc\.pdf$|clip\.mp4$/.test(u)) tr.querySelector('input').click();
    }
    document.getElementById('download').click();
  })()`);
  const msg = await waitFor('grabber result', async () => {
    const m = await inGrabber(`document.getElementById('msg').textContent`);
    return /queued|already|refused/.test(m || '') ? m : null;
  });
  check('grabber hands the selection to reIDM', /2 queued/.test(msg || ''), msg || 'no answer');
  const got = await reidmItems();
  check('reIDM has the grabbed files', !!itemFor(got, '/files/doc.pdf') && !!itemFor(got, '/media/clip.mp4'));
  check('grabbed files carry the page as referer', (itemFor(got, '/files/doc.pdf') || { request: {} }).request.referer?.endsWith('/gallery'));
  await cdp.send('Target.closeTarget', { targetId });

  // M13: "Download all links on this page" opens the grabber with the links to files ticked.
  const all = await cdp.send('Target.createTarget', { url: `chrome-extension://${EXT_ID}/grabber.html?tab=${tabId}&select=files` });
  const allS = (await cdp.send('Target.attachToTarget', { targetId: all.targetId, flatten: true })).sessionId;
  await cdp.send('Runtime.enable', {}, allS);
  const ticked = await waitFor('ticked rows', async () => {
    const r = (await cdp.send('Runtime.evaluate', { expression: `[...document.querySelectorAll('#rows tr.sel .url')].map(e => new URL(e.textContent).pathname)`, returnByValue: true }, allS)).result.value;
    return r && r.length ? r : null;
  });
  check('"all links": the links to files are ticked, pages and images are not', !!ticked && ticked.includes('/files/doc.pdf') && ticked.includes('/files/app.zip') && !ticked.includes('/about') && !ticked.some((u) => u.startsWith('/img/')), JSON.stringify(ticked));
  await cdp.send('Target.closeTarget', { targetId: all.targetId });
}

/** The "Download file info" dialog the extension opens, once it is up: a session in it. */
async function dialog() {
  const t = await waitFor('the download dialog', async () => {
    const { targetInfos } = await cdp.send('Target.getTargets');
    return targetInfos.find((x) => x.type === 'page' && x.url.startsWith(`chrome-extension://${EXT_ID}/confirm.html`));
  }, 10000);
  if (!t) return null;
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId: t.targetId, flatten: true });
  await cdp.send('Runtime.enable', {}, sessionId);
  const run = async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value;
  return { run, targetId: t.targetId, session: sessionId };
}


const noDialog = () => waitFor('no dialog window', async () => ((await confirmTargets()).length === 0 ? true : null), 8000);
const onRoot = () => `http://127.0.0.1:${SITE_PORT}`;
/** Downloads the browser made in these checks, removed so the later "the browser kept
 *  nothing" checks still mean what they say. */
async function forgetBrowserDownloads(names) {
  await inWorker('chrome.downloads.erase({}).then(() => true)');
  for (const f of browserFiles()) if (names.some((n) => f.startsWith(n))) fs.rmSync(path.join(BROWSER_DL, f), { force: true });
}
/** An extension page to send messages from, as the popup or the grabber would. */
async function extensionPage(file) {
  const { targetId } = await cdp.send('Target.createTarget', { url: `chrome-extension://${EXT_ID}/${file}` });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  await sleep(800);
  const run = async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value;
  return { run, targetId, close: () => cdp.send('Target.closeTarget', { targetId }).catch(() => {}) };
}

/** The dialog, with "Ask before each download" on. */
async function dialogChecks() {
  // M1, M20: Enter on a focused Cancel cancels; "Just now" says so.
  await noDialog();
  await click('#enter');
  let d = await dialog();
  check('Enter on Cancel: the dialog opens', !!d);
  if (d) {
    await dialogShowing(d, /\/dl\/enter/);
    await d.run(`document.getElementById('cancel').focus()`);
    // Not awaited: the key may close the window, and then no answer comes.
    cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' }, d.session).catch(() => {});
    cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 }, d.session).catch(() => {});
    await sleep(2500);
    check('Enter on Cancel: reIDM did not take it', !itemFor(await reidmItems(), '/dl/enter'));
    const left = async () => (await browserDownloads()).filter((x) => x.url.includes('/dl/enter'));
    await waitFor('it to go', async () => !(await left()).length, 20000);
    check('Enter on Cancel: the browser kept nothing', !(await left()).length, JSON.stringify(await left()));
    const r = (await recent())[0];
    check('Cancel: "Just now" says cancelled, not "browser kept it"', !!r && r.outcome === 'cancelled' && /enter/.test(r.url), JSON.stringify(r));
  }

  // M3, H3.3: two downloads at once share one window, and both are written down while held.
  await noDialog();
  await evalPage(`for (const p of ['/dl/two-a?id=20', '/dl/two-b?id=21']) { const f = document.createElement('iframe'); f.style.display = 'none'; f.src = p; document.body.appendChild(f); }`);
  d = await dialog();
  const both = d && (await waitFor('two waiting', async () => {
    const v = await dialogView(d).catch(() => null);
    return v && v.asking && v.waiting === 1 ? v : null;
  }, 15000));
  check('two downloads at once: one dialog window says "1 more waiting"', !!both && (await confirmTargets()).length === 1, JSON.stringify(both));
  const held = await inWorker(`chrome.storage.local.get(null).then(o => Object.keys(o).filter(k => k.startsWith('reidm-pending:')).length)`);
  check('two downloads at once: both are written down while held', held === 2, `${held} held`);
  if (d) {
    for (let i = 0; i < 2; i++) {
      const v = await dialogShowing(d, /\/dl\/two-/);
      if (v) await press(d, 'start');
      await sleep(400);
    }
  }
  const twoDone = await waitFor('both in reIDM', async () => {
    const items = await reidmItems();
    return itemFor(items, '/dl/two-a') && itemFor(items, '/dl/two-b') ? true : null;
  });
  check('two downloads at once: reIDM has both', !!twoDone);
  check('two downloads at once: the dialog closed after the last', !!(await noDialog()));

  // H2: the popup's "Download selected" for two links goes on after the popup has closed.
  const siteTab = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url === '${onRoot()}/').id)`);
  const pop = await extensionPage('popup.html');
  await pop.run(`chrome.runtime.sendMessage({ type: 'queue-media', tabId: ${siteTab}, items: [{ url: '${onRoot()}/files/q1.zip' }, { url: '${onRoot()}/files/q2.zip' }] }); true`);
  await pop.close();
  d = await dialog();
  if (d) {
    for (let i = 0; i < 2; i++) {
      const v = await dialogShowing(d, /\/files\/q[12]\.zip/);
      if (v) await press(d, 'start');
      await sleep(600);
    }
  }
  const queued = await waitFor('both popup items in reIDM', async () => {
    const items = await reidmItems();
    return itemFor(items, '/files/q1.zip') && itemFor(items, '/files/q2.zip') ? true : null;
  });
  check('popup closed at once: both selected items still reach reIDM', !!queued);
  await noDialog();

  // H1: the popup's YouTube row ("best quality", no format) with the dialog on.
  const opt = await extensionPage('options.html');
  await opt.run(`chrome.runtime.sendMessage({ type: 'download-video', tabId: ${siteTab}, page: '${onRoot()}/watch?v=best1', title: 'A video' }); true`);
  d = await dialog();
  const vv = d && (await dialogShowing(d, /watch\?v=best1/));
  check('best-quality video row: the dialog opens with the title as its name', !!vv && vv.name === 'A video.mp4', JSON.stringify(vv));
  if (d) await press(d, 'later');
  const vid = await waitFor('the video in reIDM', async () => (await reidmItems()).find((i) => i.request.url.endsWith('/watch?v=best1')));
  check('best-quality video row: reIDM gets it with yt-dlp’s best format', !!vid && /^bestvideo/.test((vid.request.media || {}).format || ''), vid && JSON.stringify(vid.request.media));
  await deleteItem(vid);
  await noDialog();

  await refreshChecks();
  if (!process.env.REIDM_PROMPT) await fallbackDialogChecks();
  await opt.close();
}

/** The dialog when the browser ends up downloading: reIDM refuses, the dialog vanishes, the
 *  extension's worker stops. Not with "Ask where to save" on, which would stop at Save As. */
async function fallbackDialogChecks() {
  // M2: reIDM refuses; the browser downloads it, and the dialog says so with one Close button.
  await click('#refuse');
  let d = await dialog();
  if (d) {
    await dialogShowing(d, /\/dl\/refuse/);
    await press(d, 'start');
  }
  const shown = d && (await waitFor('the refusal', async () => {
    const v = await dialogView(d).catch(() => null);
    return v && v.close && /couldn't take it/.test(v.err) ? v : null;
  }));
  check('reIDM refuses: the dialog says the browser downloads it instead, with only Close', !!shown && /browser downloads it instead/.test(shown.err) && !shown.asking, JSON.stringify(shown));
  const refused = await waitFor('refuse.bin in the browser folder', async () => browserFiles().find((f) => f === 'refuse.bin'));
  check('reIDM refuses: the browser downloaded it, intact', !!refused && Buffer.compare(fs.readFileSync(path.join(BROWSER_DL, refused)), FILES['/dl/refuse']) === 0);
  if (d) await press(d, 'close');
  check('reIDM refuses: Close closes the dialog', !!(await noDialog()));

  // H3.1: the dialog window is closed the moment it appears, before its page can connect.
  await cdp.send('Target.setDiscoverTargets', { discover: true });
  let closed = false;
  const closer = (m) => {
    const t = m.params && m.params.targetInfo;
    if (!closed && t && /^Target\.target(Created|InfoChanged)$/.test(m.method) && t.url.includes('/confirm.html')) {
      closed = true;
      cdp.send('Target.closeTarget', { targetId: t.targetId }).catch(() => {});
    }
  };
  cdp.handlers.push(closer);
  await click('#closed');
  await waitFor('the dialog closed', async () => closed || null, 10000);
  await sleep(4000);
  cdp.handlers.splice(cdp.handlers.indexOf(closer), 1);
  await cdp.send('Target.setDiscoverTargets', { discover: false });
  const left = (await browserDownloads()).filter((x) => x.url.includes('/dl/closed'));
  const file = browserFiles().find((f) => f === 'closed.bin');
  check('dialog closed at once: the download is not left stuck', !left.some((x) => x.state === 'in_progress' && x.paused), `${file ? 'the browser has it' : left.length ? JSON.stringify(left) : 'cancelled'}`);

  // H3.2, H3.5: the worker stops while two downloads are held in its dialog.
  await noDialog();
  await evalPage(`for (const p of ['/slow/a', '/slow/b']) { const f = document.createElement('iframe'); f.style.display = 'none'; f.src = p; document.body.appendChild(f); }`);
  d = await dialog();
  if (d) await waitFor('two waiting', async () => ((await dialogView(d).catch(() => null)) || {}).waiting === 1 || null, 15000);
  if (d) {
    await cdp.send('ServiceWorker.enable', {}, d.session);
    await cdp.send('ServiceWorker.stopAllWorkers', {}, d.session);
  }
  const gone = d && (await waitFor('the dialog notices', async () => {
    const v = await dialogView(d).catch(() => null);
    return v && v.close && /no longer waiting/.test(v.err) ? v : null;
  }, 15000));
  check('worker stopped while held: the dialog says the download is no longer waiting', !!gone, JSON.stringify(gone));
  const slow = await waitFor('both slow files in the browser folder', async () => {
    const f = browserFiles();
    return f.includes('a.bin') && f.includes('b.bin') ? f : null;
  }, 40000);
  check('worker stopped while held: the browser downloads both, intact',
    !!slow && Buffer.compare(fs.readFileSync(path.join(BROWSER_DL, 'a.bin')), SLOW['/slow/a']) === 0 && Buffer.compare(fs.readFileSync(path.join(BROWSER_DL, 'b.bin')), SLOW['/slow/b']) === 0,
    JSON.stringify(await browserDownloads()));
  if (d) await press(d, 'close').catch(() => {});
  await attachWorker();
  await forgetBrowserDownloads(['refuse', 'closed', 'a.bin', 'b.bin']);
}

/** What the dialog shows when it offers to refresh a waiting download's address. */
const offerView = (d) => d.run(`({ offer: !document.getElementById('offer').hidden && !document.getElementById('offerRefresh').disabled,
  name: document.getElementById('offerName').textContent, title: document.title, url: document.getElementById('url').textContent })`);
const offerShowing = (d, re) => waitFor('the refresh offer', async () => {
  const v = await offerView(d).catch(() => null);
  return v && v.offer && re.test(v.url) ? v : null;
}, 15000);

/** A download waiting in reIDM for a new address, as *Refresh download address* leaves it:
 *  added (checked, so its size is known) for later, then armed. Null when the service doesn't
 *  tell the extension about it (before 0.8), and then the checks are skipped. */
async function armRefresh(p) {
  let it = itemFor(await reidmItems(), p);
  if (!it) {
    await fetch(`${API}/ext/add`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ url: `${onRoot()}${p}`, verify: true, later: true }) });
    it = itemFor(await reidmItems(), p);
  }
  if (!it) return null;
  await fetch(`${API}/api/downloads/${it.id}/refresh-capture`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: '{}' });
  const info = await (await fetch(`${API}/ext/ping`)).json();
  if (!('refresh_armed' in info)) {
    console.log('skipped: service lacks refresh_armed');
    await disarmRefresh();
    return null;
  }
  return it;
}
const disarmRefresh = () => fetch(`${API}/api/refresh-capture/cancel`, { method: 'POST', headers: { 'X-Reidm-Token': token() } }).catch(() => {});

/** M14: while reIDM waits for a new address, a captured link first asks "Use this link to
 *  refresh …?". With the dialog on. */
async function refreshChecks() {
  await noDialog();
  const a = await armRefresh('/files/rfa.zip');
  if (!a) return;
  try {
    // Refresh: a click on a mirror of the same file becomes the waiting download's address.
    await click('#mirror');
    let d = await dialog();
    const v = d && (await offerShowing(d, /\/mirror\/rfa\.zip/));
    check('refresh armed: the dialog asks "Use this link to refresh rfa.zip?"', !!v && v.name === 'rfa.zip' && /^Refresh download address/.test(v.title), JSON.stringify(v));
    if (d) await press(d, 'offerRefresh');
    const moved = await waitFor('the waiting download on its new address', async () => {
      const i = (await reidmItems()).find((x) => x.id === a.id);
      return i && i.request.url.endsWith('/mirror/rfa.zip') ? i : null;
    });
    check('Refresh: the waiting download carries on from the new address, with no new download', !!moved && (await reidmItems()).filter((x) => /rfa\.zip$/.test(x.request.url)).length === 1);
    const r = (await recent())[0];
    check('Refresh: "Just now" says the address was refreshed', !!r && r.outcome === 'refreshed' && r.filename === 'rfa.zip', JSON.stringify(r));
    await noDialog();

    // New download: a download the browser started, which is another file, is added as its own;
    // the waiting download is left as it was.
    const b = await armRefresh('/files/rfb.zip');
    await click('#other');
    d = await dialog();
    const w = d && (await offerShowing(d, /\/dl\/other/));
    check('refresh armed, another file: the dialog offers the refresh first', !!w && w.name === 'rfb.zip', JSON.stringify(w));
    if (d) await press(d, 'offerNew');
    const form = d && (await dialogShowing(d, /\/dl\/other/));
    check('New download: the usual form follows, with the file’s own name', !!form && form.name === 'other.bin', JSON.stringify(form));
    if (d) await press(d, 'start');
    const added = await waitFor('other in reIDM', async () => itemFor(await reidmItems(), '/dl/other'));
    const still = (await reidmItems()).find((x) => x.id === b.id);
    check('New download: reIDM adds it, and the waiting download keeps its address', !!added && !!still && still.request.url.endsWith('/files/rfb.zip'), JSON.stringify(still && still.request.url));
    // The worker lets go of the browser's copy after reIDM's answer reaches it, a moment after
    // reIDM lists the download, so give it that moment.
    const gone = await waitFor('the browser to let go of it', async () => !(await browserDownloads()).some((x) => x.url.includes('/dl/other')), 10000);
    check('New download: the browser kept nothing', !!gone, gone ? '' : JSON.stringify((await browserDownloads()).filter((x) => x.url.includes('/dl/other'))));
    await deleteItem(added);
    await noDialog();
  } finally {
    await disarmRefresh();
  }
}

/** With the dialog off. */
async function quietChecks() {
  // M15: a program a page starts still asks first.
  await click('#setup');
  const d = await dialog();
  const v = d && (await dialogShowing(d, /setup\.exe/));
  check('a program asks even with the dialog off, and warns', !!v && v.program, JSON.stringify(v));
  if (d) await press(d, 'cancel');
  await noDialog();

  // M14 with the dialog off: the refresh is still offered (the user just armed it), and *New
  // download* then starts at once, with no form.
  const b = await armRefresh('/files/rfb.zip');
  if (b) {
    try {
      await click('#other2');
      const od = await dialog();
      const ov = od && (await offerShowing(od, /\/files\/other\.zip/));
      check('refresh armed, dialog off: the refresh is still offered', !!ov && ov.name === 'rfb.zip', JSON.stringify(ov));
      if (od) await press(od, 'offerNew');
      const added = await waitFor('other.zip in reIDM', async () => itemFor(await reidmItems(), '/files/other.zip'));
      check('refresh armed, dialog off: New download starts it at once', !!added && !!(await noDialog()));
      await deleteItem(added);
    } finally {
      await disarmRefresh();
    }
  }

  // H1 with the dialog off: straight to reIDM, best format.
  const opt = await extensionPage('options.html');
  await opt.run(`chrome.runtime.sendMessage({ type: 'download-video', page: '${onRoot()}/watch?v=best2', title: 'B' }).then(r => r.ok)`);
  const vid = await waitFor('the video in reIDM', async () => (await reidmItems()).find((i) => i.request.url.endsWith('/watch?v=best2')));
  check('best-quality video row, no dialog: reIDM gets yt-dlp’s best format', !!vid && /^bestvideo/.test((vid.request.media || {}).format || ''));
  await deleteItem(vid);

  // L1, M17: what a compromised page could make the content script say.
  const add = await inContentScript(`chrome.runtime.sendMessage({ type: 'add', details: { url: '${onRoot()}/files/q1.zip' } })`);
  check('a page cannot use the popup’s messages', !!add && add.ok === false, JSON.stringify(add));
  const spoof = await inContentScript(`chrome.runtime.sendMessage({ type: 'download-format', source: 'youtube', page: 'https://www.youtube.com/watch?v=spoofed', format: {} })`);
  check('a page that is not YouTube cannot ask for a YouTube download', !!spoof && spoof.ok === false && !(await reidmItems()).some((i) => i.request.url.includes('spoofed')), JSON.stringify(spoof));

  // M4: junk a page posts is not stored.
  await evalPage(`postMessage({ __reidm: true, items: [
    { url: 'javascript:alert(1)', kind: 'media' }, { url: '${onRoot()}/x.mp4', kind: 'mse' },
    { url: '${onRoot()}/' + 'a'.repeat(5000) + '.mp4', kind: 'media' }, { url: '${onRoot()}/real.mp4', kind: 'media' }] }, '*')`);
  await sleep(2500);
  const listed = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url === '${onRoot()}/').id).then(id => new Promise(r => chrome.storage.session.get('reidm-media:' + id).then(o => r((o['reidm-media:' + id] || []).map(e => e.url)))))`);
  check('page reports are checked: only the valid one is kept', listed.some((u) => u.endsWith('/real.mp4')) && !listed.some((u) => /javascript:|x\.mp4|aaaa/.test(u)), JSON.stringify(listed).slice(0, 300));

  // M6: an unchanged status is not written again (each write wakes every content script).
  const before = await inWorker('reidm.stats.statusWrites');
  await inWorker('reidm.ping().then(() => reidm.ping()).then(() => reidm.ping()).then(() => true)');
  check('an unchanged reIDM status is not written to storage again', (await inWorker('reidm.stats.statusWrites')) === before);

  // H5: the cookie store comes from the tab; incognito with no incognito tab means no cookies.
  const stores = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url === '${onRoot()}/').id).then(async id => [await reidm.cookieStoreFor(id, false), await reidm.cookieStoreFor(null, true)])`);
  check('cookies come from the tab’s own store, never the wrong profile’s', stores[0] === '0' && stores[1] === null, JSON.stringify(stores));
  await opt.close();
}

/** M19: a hand-off carries a `request_id`, and the retry after a timeout carries the same one,
 *  so reIDM can tell a repeat from a second download. Against a stand-in for reIDM whose first
 *  answer comes too late; it takes the extension's 25 s timeout to run. */
async function requestIdChecks() {
  const bodies = [];
  const stand = http.createServer((req, res) => {
    let b = '';
    req.on('data', (c) => (b += c));
    req.on('end', () => {
      if (!req.url.startsWith('/ext/add')) {
        res.writeHead(404);
        return res.end();
      }
      try {
        bodies.push(JSON.parse(b));
      } catch {
        bodies.push(null);
      }
      if (bodies.length === 1) return; // never answered: the extension gives up on it and asks again
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true, id: 1, outcome: 'existing' }));
    });
  });
  await new Promise((r) => stand.listen(0, '127.0.0.1', r));
  try {
    await inWorker(`chrome.storage.sync.set({ port: ${stand.address().port} }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
    await inWorker(`(globalThis.__sent = null, reidm.send({ url: '${onRoot()}/files/m19.zip' }).then(r => (globalThis.__sent = r)), true)`);
    const r = await waitFor('the retried hand-off', () => inWorker('globalThis.__sent'), 45000);
    const ids = bodies.map((x) => x && x.request_id);
    check('a timed-out hand-off is asked again with the same request id', !!r && r.ok && ids.length === 2 && !!ids[0] && ids[0] === ids[1], JSON.stringify({ ids, r }));
  } finally {
    await inWorker('chrome.storage.sync.set({ port: 61002 }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
    stand.closeAllConnections();
    stand.close();
  }
}

/** Finding media, cheaply. */
async function mediaChecks() {
  // H4: a live stream polled every second is fetched by the extension at most once per address.
  const from = log.length;
  await openPage(`${onRoot()}/live`);
  const liveTarget = pageTarget;
  await sleep(8000);
  const mine = log.slice(from).filter((l) => l.path.startsWith('/hls/') && l.site === 'none').length;
  const theirs = log.slice(from).filter((l) => l.path.startsWith('/hls/') && l.site !== 'none').length;
  check('live stream: the extension adds at most one request per playlist', mine <= 2, `${mine} by the extension, ${theirs} by the page`);
  const liveTab = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url.endsWith('/live')).id)`);
  const entries = await inWorker(`reidm.ping().then(() => new Promise(r => chrome.storage.session.get('reidm-media:${liveTab}').then(o => r(o['reidm-media:${liveTab}'] || []))))`);
  const master = entries.find((e) => e.url.endsWith('/hls/master.m3u8'));
  check('live stream: its two qualities are listed', !!master && (master.formats || []).length === 2, JSON.stringify(master).slice(0, 200));

  // M11: the media count is the tab's own.
  const badges = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url === '${onRoot()}/').id).then(async root => {
    const count = async (id) => ((await chrome.storage.session.get('reidm-media:' + id))['reidm-media:' + id] || []).length;
    return { live: [await chrome.action.getBadgeText({ tabId: ${liveTab} }), await count(${liveTab})], root: [await chrome.action.getBadgeText({ tabId: root }), await count(root)] };
  })`);
  check('each tab’s badge shows its own media count', badges.live[0] === String(badges.live[1]) && badges.root[0] === String(badges.root[1]) && badges.live[0] !== badges.root[0], JSON.stringify(badges));
  // A playing stream keeps the network busy; the checks below count the worker's work.
  await cdp.send('Target.closeTarget', { targetId: liveTarget });

  // M22, M21: a relative manifest fetch is understood; after SPA navigation the new video's.
  await openPage(`${onRoot()}/spa/one`);
  const a = await hookAnswer();
  check('relative manifest fetch: the picker gets its three qualities', !!a && a.formats.length === 3 && a.formats.every((f) => /^http:\/\/127\.0\.0\.1:\d+\/spa\/hls\/v\d\.m3u8$/.test(f.url)), JSON.stringify(a && a.formats.map((f) => f.url)));
  // The content script resets its picker on the Navigation API's event, which must reach its
  // isolated world when the page itself calls pushState.
  await inContentScript(`window.navigation.addEventListener('navigatesuccess', () => (window.__navSeen = location.pathname)); true`);
  await evalPage('next()');
  await sleep(300);
  check('the content script sees the page’s SPA navigation', (await inContentScript('window.__navSeen')) === '/spa/two');
  const b = await hookAnswer();
  check('SPA navigation: the picker offers the new video, not the old one', !!b && b.formats.length === 1, JSON.stringify(b && b.formats.map((f) => f.url)));

  // H6: YouTube's global describes the first video only.
  await openPage(`${onRoot()}/yt?v=AAAAAAAAAAA`);
  const ya = await hookAnswer();
  check('YouTube: the first video’s formats and title', !!ya && ya.source === 'youtube' && ya.title === 'Video A' && ya.formats[0].itag === 18, JSON.stringify(ya));
  await evalPage('toB()');
  await sleep(300);
  const yb = await hookAnswer();
  check('YouTube after SPA navigation: the new video’s formats, title and page', !!yb && yb.title === 'Video B' && yb.formats.length === 1 && yb.formats[0].itag === 22 && /v=BBBBBBBBBBB$/.test(yb.page), JSON.stringify(yb));
  await evalPage('toC()');
  const yc = await hookAnswer();
  check('YouTube, a video not seen yet: no other video’s formats, "best" only', !!yc && yc.source === 'youtube' && yc.formats.length === 0 && yc.title === 'Video C' && /v=CCCCCCCCCCC$/.test(yc.page), JSON.stringify(yc));

  // M5: images never reach the network listeners. The earlier test pages are still open and
  // some keep making requests of their own (the video fixtures fetch playlists), so close them
  // first and count from a quiet browser.
  await closeTestPages();
  await sleep(500);
  const sniffed = await inWorker('reidm.stats.sniffed');
  await openPage(`${onRoot()}/busy`);
  await sleep(500);
  check('a page full of images costs the worker nothing', (await inWorker('reidm.stats.sniffed')) === sniffed, `${(await inWorker('reidm.stats.sniffed')) - sniffed} listener calls: ${JSON.stringify(await inWorker('reidm.stats.lastSniffed'))}`);

  // M8, M9: with "Look for video and audio" off no page is hooked; inject.js is not reachable.
  check('the page hook runs before the page’s scripts', !(await evalPage('String(window.fetch).includes("[native code]")')));
  const probe = await evalPage(`fetch('chrome-extension://${EXT_ID}/inject.js').then(() => 'reachable', () => 'blocked')`);
  check('a page cannot detect reIDM by fetching its files', probe === 'blocked', probe);
  await inWorker('chrome.storage.sync.set({ sniffMedia: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => reidm.syncPageHook()).then(() => true)');
  await openPage(`${onRoot()}/busy`);
  check('media detection off: pages are not hooked', !!(await evalPage('String(window.fetch).includes("[native code]")')));
  await inWorker('chrome.storage.sync.set({ sniffMedia: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => reidm.syncPageHook()).then(() => true)');
  await openPage(`${onRoot()}/busy`);
  check('media detection back on: pages are hooked again', !(await evalPage('String(window.fetch).includes("[native code]")')));
}

/** The "Download with reIDM" button over a video, end to end: it appears on the video, its
 *  picker lists the video the page is playing, and a row hands it to reIDM. */
async function videoButtonChecks() {
  await openPage(`${onRoot()}/gallery`);
  // The gallery's video is below the images; bring it into view, as a user would.
  await evalPage(`document.querySelector('video').scrollIntoView({ block: 'center' }); true`);
  await evalPage(`document.querySelector('video').play().catch(() => {}); true`);
  await sleep(1200);

  /** The button and panel, read from the content script's world (the shadow root is closed to
   *  the page). */
  const look = () => inContentScript(`(() => {
    const host = [...document.documentElement.children].find((e) => e.__wrap);
    if (!host) return null;
    const w = host.__wrap;
    const b = w.querySelector('.btn');
    const p = w.querySelector('.panel');
    const findVideo = (r) => {
      const v = r.querySelector && r.querySelector('video');
      if (v) return v;
      for (const e of r.querySelectorAll ? r.querySelectorAll('*') : []) {
        if (e.shadowRoot) { const f = findVideo(e.shadowRoot); if (f) return f; }
      }
      return null;
    };
    const v = findVideo(document);
    const rb = b && b.getBoundingClientRect();
    const rv = v && v.getBoundingClientRect();
    const rect = (r) => r ? { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height), right: Math.round(r.right) } : null;
    return {
      text: b ? b.textContent : null,
      shown: w.style.display !== 'none',
      button: rect(rb),
      video: rect(rv),
      panelHidden: p ? p.hidden : null,
      rows: p ? [...p.querySelectorAll('.row')].map((r) => r.textContent) : [],
    };
  })()`);

  const seen = await waitFor('the Download with reIDM button', async () => {
    const r = await look();
    return r && r.shown && r.button && r.button.w > 80 ? r : null;
  }, 20000);
  check('a video on the page gets the “Download with reIDM” button', !!seen && seen.text === 'Download with reIDM', JSON.stringify(seen));
  check('the button sits inside the video’s box', !!seen && seen.button.x >= seen.video.x - 1 && seen.button.right <= seen.video.right + 1 && seen.button.y >= seen.video.y - 1, JSON.stringify(seen && { button: seen.button, video: seen.video }));
  shot('video-button');

  // Opening it lists what the page is actually playing; the hook answers with the element's
  // own source.
  await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); h.__wrap.querySelector('.btn').click(); return true; })()`);
  // The page's own video is there at once; what its player offers follows when the page has answered.
  const listed = await waitFor('the video in the picker', async () => {
    const r = await look();
    return r && r.panelHidden === false && r.rows.some((t) => /progressive/.test(t)) ? r : null;
  }, 20000);
  check('the picker lists the video the page plays', !!listed && listed.rows.some((t) => /progressive|\?/.test(t)), JSON.stringify(listed && listed.rows));

  // Choosing it hands the video over. The suite has the dialog off from the quiet checks on;
  // turn it back on for this hand-over, the way most users have it.
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: true })');
  await sleep(300);
  await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); h.__wrap.querySelector('.row').click(); return true; })()`);
  const d = await dialog();
  const shown = d && (await dialogShowing(d, /\/media\/clip\.mp4/));
  check('the picker asks before handing the video over', !!shown, JSON.stringify(shown));
  if (d) await press(d, 'later');
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false })');
  const got = await waitFor('the video in reIDM', async () => itemFor(await reidmItems(), '/media/clip.mp4'), 20000);
  check('the picker hands the video to reIDM', !!got);
  await deleteItem(got);
  await noDialog();

  // A web-component player: its <video> is in an open shadow root, invisible to the document's
  // querySelectorAll. The button and the picker have to find it there too.
  await openPage(`${onRoot()}/shadow`);
  await evalPage(`document.querySelector('video-player').shadowRoot.querySelector('video').play().catch(() => {}); true`);
  await sleep(1200);
  const sh = await waitFor('the button on a shadow-root video', async () => {
    const r = await look();
    return r && r.shown && r.button && r.button.w > 80 ? r : null;
  }, 20000);
  check('a video inside an open shadow root is detected', !!sh && sh.text === 'Download with reIDM', JSON.stringify(sh));
  await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); h.__wrap.querySelector('.btn').click(); return true; })()`);
  const shList = await waitFor('the shadow video in the picker', async () => {
    const r = await look();
    return r && r.panelHidden === false && r.rows.some((t) => /progressive/.test(t)) ? r : null;
  }, 20000);
  check('the picker lists a video inside a shadow root', !!shList && shList.rows.some((t) => /progressive|\?/.test(t)), JSON.stringify(shList && shList.rows));

  // YouTube's shape: the button sits on the player, and its picker lists the qualities the
  // player response offers, Best first.
  await openPage(`${onRoot()}/yt?v=AAAAAAAAAAA`);
  await sleep(1500);
  const yv = await waitFor('the button on a YouTube page', async () => {
    const r = await look();
    return r && r.shown && r.button && r.button.w > 80 ? r : null;
  }, 20000);
  check('a YouTube page gets the “Download with reIDM” button', !!yv && yv.text === 'Download with reIDM', JSON.stringify(yv));
  await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); h.__wrap.querySelector('.btn').click(); return true; })()`);
  const ytRows = await waitFor('the YouTube qualities in the picker', async () => {
    const r = await look();
    return r && r.panelHidden === false && r.rows.some((t) => /360p/.test(t)) ? r : null;
  }, 20000);
  check('the picker lists the YouTube qualities, Best first', !!ytRows && /Best/.test(ytRows.rows[0]) && ytRows.rows.some((t) => /360p/.test(t)), JSON.stringify(ytRows && ytRows.rows));
}

/** The button's picker in the current page, opened: what its rows say. */
async function openPicker() {
  const up = await waitFor('the button', () => inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); return !!h && h.__wrap.style.display !== 'none'; })()`), 15000);
  if (!up) return null;
  await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); if (h.__wrap.querySelector('.panel').hidden) h.__wrap.querySelector('.btn').click(); return true; })()`);
  await sleep(1500); // the page and the worker both answer
  return inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); return [...h.__wrap.querySelectorAll('.row')].map((r) => r.textContent); })()`);
}
const pickRow = (re) => inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); const r = [...h.__wrap.querySelectorAll('.row')].find((x) => ${re}.test(x.textContent)); if (r) r.click(); return !!r; })()`);

/** The popup, over the open tab whose address ends in `where`. */
async function popupOver(where) {
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  await cdp.send('Page.enable', {}, sessionId);
  // Opened as a tab, the popup would take itself for the page the user is on.
  await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: `{ const real = chrome.tabs.query.bind(chrome.tabs); chrome.tabs.query = async (q) => (q.active ? (await real({})).filter((t) => t.url.endsWith(${JSON.stringify(where)})).slice(0, 1) : real(q)); }` }, sessionId);
  await cdp.send('Page.navigate', { url: `chrome-extension://${EXT_ID}/popup.html` }, sessionId);
  await sleep(1200);
  const run = async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value;
  return { run, targetId, close: () => cdp.send('Target.closeTarget', { targetId }).catch(() => {}) };
}

const asVideo = (i) => i && { url: i.request.url.replace(onRoot(), ''), format: (i.request.media || {}).format, name: path.basename(i.path), referer: i.request.referer };
/** What reIDM has that is not in `before`, once it has something. */
const added = (before) => waitFor('a new download in reIDM', async () => (await reidmItems()).find((i) => !before.has(i.id)), 8000);
const ids = async () => new Set((await reidmItems()).map((i) => i.id));

/** Check 17, with the dialog off unless a check says otherwise. */
async function videoChecks() {
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  await streamChecks();
  await pastedChecks();
  await pageVideoChecks();
  await buttonChecks();
  await dubChecks();
}

/** A dubbed video: the language of the sound is picked above the qualities, and goes with whichever is taken. */
async function dubChecks() {
  await openPage(`${onRoot()}/yt-dub?v=DDDDDDDDDDD`);
  await openPicker();
  const PANEL = `[...document.documentElement.children].find((e) => e.__wrap).__wrap.querySelector('.panel')`;
  const look = () => inContentScript(`(() => { const p = ${PANEL}; const s = p.querySelector('select'); return { rows: [...p.querySelectorAll('.row .q')].map((r) => r.textContent), sounds: s && [...s.options].map((o) => o.textContent), on: s && s.value }; })()`);
  const first = await look();
  check('a dubbed video: its languages once each, the original first, and only that one’s sound', JSON.stringify(first) === JSON.stringify({ rows: ['Best', '1080p', '130k', '129k'], sounds: ['English (United States) original', 'Filipino', 'German'], on: 'en-US' }), JSON.stringify(first));
  await inContentScript(`(() => { const s = ${PANEL}.querySelector('select'); s.value = 'de'; s.dispatchEvent(new Event('change')); return true; })()`);
  const de = await look();
  check('another language stays picked, with as many rows', !!de && de.on === 'de' && de.rows.length === 4, JSON.stringify(de));
  // What the rows send: the worker takes a YouTube download only from YouTube, so it is asked in its place.
  await inContentScript(`(() => { const send = chrome.runtime.sendMessage; globalThis.__said = []; chrome.runtime.sendMessage = (m, ...r) => (m && m.type === 'download-format' ? (globalThis.__said.push(m), Promise.resolve({ ok: true })) : send.call(chrome.runtime, m, ...r)); for (const r of ${PANEL}.querySelectorAll('.row')) if (/^(Best|1080p|130k)/.test(r.textContent)) r.click(); return true; })()`);
  await sleep(300);
  const said = (await inContentScript('globalThis.__said')) || [];
  check('every row says the language', said.length === 3 && said.every((m) => m.format.lang === 'de'), JSON.stringify(said.map((m) => m.format)));
  for (const m of said) {
    const before = await ids();
    await inWorker(`reidm.downloadFormat(${JSON.stringify(m)}, { url: 'https://www.youtube.com/watch?v=DDDDDDDDDDD' }).then(() => true)`);
    const got = await added(before);
    check(`reIDM is asked for the German sound: ${m.format.quality || 'Best'}`, !!got && got.request.media.audio_lang === 'de', JSON.stringify(got && got.request.media));
    await deleteItem(got);
  }
}

/** The sound of a stream, and its picture, are asked for together. */
async function streamChecks() {
  for (const [where, manifest, low, high] of [
    ['/film/hls', '/hls/split.m3u8', /^720p/, 'bv*[height<=720][vcodec^=avc1][tbr<=2000]+ba/b[height<=720][vcodec^=avc1][tbr<=2000]/bv*[height<=720]+ba/b[height<=720]/bv*+ba/b'],
    ['/film/dash', '/dash/film.mpd', /^720p/, 'bv*[height<=720][vcodec^=avc1][tbr<=2000]+ba/b[height<=720][vcodec^=avc1][tbr<=2000]/bv*[height<=720]+ba/b[height<=720]/bv*+ba/b'],
  ]) {
    await openPage(`${onRoot()}${where}`);
    const rows = await openPicker();
    const heights = (rows || []).map((r) => (/^\d+p/.exec(r) || [])[0]).filter(Boolean);
    check(`${where}: the picker lists each quality once`, JSON.stringify(heights) === JSON.stringify(where.endsWith('dash') ? ['1080p', '720p', '360p'] : ['1080p', '720p']), JSON.stringify(rows));
    const before = await ids();
    await pickRow(low);
    const got = asVideo(await added(before));
    check(`${where}: 720p is asked for by the manifest, picture and sound`, !!got && got.url === manifest && got.format === high && /^A film 720p/.test(got.name), JSON.stringify(got));
    const was = await ids();
    await pickRow(/^1[24][18]k/);
    const snd = asVideo(await added(was));
    check(`${where}: the sound alone`, !!snd && snd.url === manifest && /^ba\[tbr<=1(28|41)\]\/ba\/b$/.test(snd.format), JSON.stringify(snd));
  }
  // Ticked in the popup.
  const pop = await popupOver('/film/hls');
  const listed = await pop.run(`[...document.querySelectorAll('#mediaList .row')].map((r) => r.textContent)`);
  const before = await ids();
  await pop.run(`(() => { for (const c of document.querySelectorAll('#mediaList input')) c.checked = /split\\.m3u8/.test(c.closest('.row').textContent); document.getElementById('downloadSelected').click(); return true; })()`);
  const got = asVideo(await added(before));
  check('popup: a ticked stream is a video, named after the page', !!got && got.url === '/hls/split.m3u8' && got.format === 'bestvideo*+bestaudio/best' && /^A film/.test(got.name), JSON.stringify({ got, listed }));
  await pop.close();
}

/** A link to a video's page, or to a stream, handed over by hand. */
async function pastedChecks() {
  const VIDEO = 'https://www.youtube.com/watch?v=dQw4w9WgXcQ';
  await openPage(`${onRoot()}/`);
  const pop = await popupOver('/');
  let before = await ids();
  await pop.run(`document.getElementById('url').value = '${VIDEO}'; document.getElementById('addUrl').click(); true`);
  let got = await added(before);
  check('popup: a pasted video page is the video, named by yt-dlp', !!got && got.request.url === VIDEO && /^bestvideo/.test((got.request.media || {}).format || '') && !got.request.filename, JSON.stringify(got && got.request));
  await deleteItem(got);

  // In the quality set in Options; what is picked from a list is not touched by it.
  const quality = (v) => fetch(`${API}/api/settings`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: JSON.stringify({ video_default: v }) });
  await quality({ height: 720, codec: 'H264', container: 'mp4' });
  before = await ids();
  await pop.run(`document.getElementById('url').value = '${VIDEO}'; document.getElementById('addUrl').click(); true`);
  got = await added(before);
  check('popup: a video comes in the quality set in reIDM’s Options', !!got && /^bestvideo\[height<=720\]\[vcodec\^=avc1\]/.test(got.request.media.format) && got.request.media.container === 'mp4', JSON.stringify(got && got.request.media));
  await deleteItem(got);
  await quality({ height: 0, codec: 'Any', container: '' });
  await pop.close();

  const menu = (link) => inWorker(`chrome.tabs.query({}).then((t) => reidm.onMenu({ menuItemId: 'reidm-link', linkUrl: '${link}' }, t.find((x) => x.url === '${onRoot()}/'))).then(() => true)`);
  before = await ids();
  await menu(`${onRoot()}/hls/split.m3u8?menu`);
  got = await added(before);
  check('right-click on a stream’s link: the video, not its playlist', !!got && /^bestvideo/.test((got.request.media || {}).format || '') && got.request.referer === `${onRoot()}/`, JSON.stringify(got && got.request));
  await deleteItem(got);

  // The page's title is only a proposal: a name for videos set in Options goes before it.
  const nameVideos = (v) => fetch(`${API}/api/settings`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: JSON.stringify({ video_name: v }) });
  for (const [set, want] of [['{id} {title}', [undefined, '{id} {title}']], ['', ['A film.mp4', undefined]]]) {
    await nameVideos(set);
    before = await ids();
    await inWorker(`chrome.tabs.query({}).then((t) => reidm.downloadFormat({ title: 'A film', url: '${onRoot()}/hls/split.m3u8?named', format: {} }, { tab: t.find((x) => x.url === '${onRoot()}/'), url: '${onRoot()}/', frameId: 0 })).then(() => true)`);
    got = await added(before);
    const has = got && [got.request.filename ?? undefined, (got.request.media || {}).name ?? undefined];
    check(set ? 'a name for videos in Options goes before the page’s title' : 'without one, the video is named after the page', JSON.stringify(has) === JSON.stringify(want), JSON.stringify(has));
    if (got) await deleteItem(got);
  }

  await inWorker('chrome.storage.sync.set({ askBeforeDownload: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  before = await ids();
  menu(VIDEO);
  const d = await dialog();
  const v = d && (await dialogShowing(d, /watch\?v=dQw4w9WgXcQ/));
  const named = d && (await d.run(`({ name: document.getElementById('name').value, hint: document.getElementById('name').placeholder, dir: document.getElementById('dir').textContent })`));
  check('right-click on a video’s link: the dialog leaves its name to the video, in the folder for videos', !!v && named.name === '' && /title/.test(named.hint) && /Video$/.test(named.dir), JSON.stringify(named));
  if (d) await press(d, 'later');
  got = await added(before);
  check('and reIDM has it, for later', !!got && got.status.state === 'Paused' && !!got.request.media && !got.request.filename, JSON.stringify(got && got.request));
  await deleteItem(got);
  await noDialog();
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
}

/** Videos that only their page leads to. */
async function pageVideoChecks() {
  await openPage(`${onRoot()}/closed`);
  await evalPage('play(0)');
  const rows = await openPicker();
  check('a player that gives nothing away: its page’s video is offered, and its sound', JSON.stringify((rows || []).map((r) => r.slice(0, 7))) === '["Bestthe","MP3its "]', JSON.stringify(rows));
  let before = await ids();
  await pickRow(/^Best/);
  let got = await added(before);
  check('it is asked for by the page’s address, and named by yt-dlp', !!got && got.request.url === `${onRoot()}/closed` && got.request.media.format === 'bestvideo*+bestaudio/best' && !got.request.filename, JSON.stringify(got && got.request));
  await deleteItem(got);
  await openPicker();
  before = await ids();
  await pickRow(/^MP3/);
  got = await added(before);
  check('and its sound as an MP3', !!got && got.request.media.format === 'bestaudio/best' && got.request.media.audio === 'mp3', JSON.stringify(got && got.request.media));
  await deleteItem(got);
  // A script of the page can say anything in the content script's place.
  before = await ids();
  await inContentScript(`chrome.runtime.sendMessage({ type: 'download-format', source: 'page', page: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ', format: {} })`);
  got = await added(before);
  check('another site’s address is not taken from the page', !!got && got.request.url === `${onRoot()}/closed`, got && got.request.url);
  await deleteItem(got);

  // On a site reIDM knows. This one stands in for it, so the list is another for a while.
  const LIST = `globalThis.REIDM_VIDEO_PAGES = ['127.0.0.1/post/#', '127.0.0.1/closed', 'localhost/clip/#'], true`;
  await inWorker(`(globalThis.realList = globalThis.REIDM_VIDEO_PAGES), ${LIST}`);
  await openPage(`${onRoot()}/feed`);
  await inContentScript(LIST);
  for (const [i, want, what] of [[0, '/post/41', 'its own post'], [1, '/feed', 'no other post'], [2, '/post/43', 'the post it is in']]) {
    await evalPage(`document.querySelectorAll('video')[${i}].scrollIntoView({ block: 'center' }), play(${i})`);
    await sleep(500);
    await openPicker();
    before = await ids();
    await pickRow(/^Best/);
    got = await added(before);
    check(`a feed: video ${i + 1} is asked for by ${what}`, !!got && got.request.url === `${onRoot()}${want}`, got && got.request.url);
    await deleteItem(got);
  }

  // The popup: surely a video on a known page, worth a try elsewhere, and one framed by another site.
  const listed = async (where, setUp) => {
    await openPage(`${onRoot()}${where}`);
    if (setUp) await setUp();
    const pop = await popupOver(where);
    const r = await pop.run(`[...document.querySelectorAll('#mediaList .row')].map((r) => [r.querySelector('input').checked, r.querySelector('.fn').textContent, r.querySelector('.sub').textContent])`);
    await pop.close();
    return r;
  };
  const tryIt = await listed('/film/hls');
  check('popup: a page with media offers its video too, unticked', !!tryIt && tryIt.length === 2 && tryIt[1][0] === false && /This page's video/.test(tryIt[1][1]) && /if yt-dlp knows/.test(tryIt[1][2]), JSON.stringify(tryIt));
  const framed = await listed('/framed', async () => {
    const id = await inWorker(`chrome.tabs.query({}).then((t) => t.find((x) => x.url.endsWith('/framed')).id)`);
    // The frame's script knew the real list when it started, so it is asked again.
    await inWorker(`chrome.scripting.executeScript({ target: { tabId: ${id}, allFrames: true }, func: () => { if (window !== top) chrome.runtime.sendMessage({ type: 'media', items: [{ kind: 'page', title: document.title }] }); } }).then(() => true)`);
    await sleep(500);
  });
  check('popup: a video framed by another site is offered by its own page', !!framed && framed.some((r) => r[0] && r[1] === 'Closed' && /^localhost/.test(r[2])), JSON.stringify(framed));
  await inWorker(`(globalThis.REIDM_VIDEO_PAGES = globalThis.realList), true`);
}

/** The button itself: how it looks, and how to be rid of it. */
async function buttonChecks() {
  const set = (o) => inWorker(`chrome.storage.sync.set(${JSON.stringify(o)}).then(() => new Promise(r => setTimeout(r, 400))).then(() => true)`);
  /** What of it can be seen: its box, its caption's, the cross's, the line after closing, the list. */
  const seen = () => inContentScript(`(() => {
    const h = [...document.documentElement.children].find((e) => e.__wrap);
    if (!h) return {};
    const box = (e) => { const r = e && e.getBoundingClientRect(); return r && r.width ? { x: r.x + r.width / 2, y: r.y + r.height / 2, w: Math.round(r.width) } : null; };
    const w = h.__wrap;
    return { btn: box(w.querySelector('.btn')), words: box(w.querySelector('.btn b')), x: box(w.querySelector('.x')), never: box(w.querySelector('.parting span')), panel: box(w.querySelector('.panel')),
      rows: w.querySelectorAll('.row').length, label: w.querySelector('.btn').getAttribute('aria-label') };
  })()`);
  const shows = (what, ok) => waitFor(what, async () => { const s = await seen(); return s && ok(s) ? s : null; }, 6000);
  const pointer = async (p, press) => {
    const { x, y } = p || { x: 5, y: 5 };
    await cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }, page);
    for (const type of press ? ['mousePressed', 'mouseReleased'] : []) await cdp.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 }, page);
    await sleep(200);
  };
  const key = async (k) => {
    for (const type of ['keyDown', 'keyUp']) await cdp.send('Input.dispatchKeyEvent', { type, key: k, code: k, windowsVirtualKeyCode: { Escape: 27, ArrowDown: 40, Enter: 13 }[k] }, page);
    await sleep(200);
  };
  const open = async (where) => {
    await openPage(`${onRoot()}${where}`);
    await evalPage('play(0)');
  };

  await open('/closed');
  let s = await shows('the button', (v) => v.btn);
  check('the button: its words at rest, its cross only under the pointer', !!s && !!s.words && !s.x && s.label === 'Download with reIDM', JSON.stringify(s));
  if (!s) return;
  await pointer(s.btn, true);
  s = await seen();
  check('a click opens its list, with the page’s own video', !!s.panel && s.rows === 2, JSON.stringify(s));
  await key('ArrowDown');
  const at = await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); return h.__wrap.getRootNode().activeElement?.textContent || ''; })()`);
  await key('Escape');
  check('the list works by the keyboard: the arrows move, Escape folds it', /^Best/.test(at) && !(await seen()).panel, at);
  await inContentScript(`(() => { const h = [...document.documentElement.children].find((e) => e.__wrap); h.__wrap.querySelector('.x').click(); return true; })()`);
  check('a script can’t press the cross', !!(await seen()).btn);
  await pointer((await seen()).x, true);
  s = await seen();
  check('the cross: the button goes, and "Not on this site" is offered', !s.btn && !!s.never, JSON.stringify(s));
  await sleep(6500);
  check('for a moment only', !(await seen()).never);
  await evalPage('play(0)');
  await sleep(300);
  check('it stays away while the same video plays on', !(await seen()).btn);
  await evalPage(`history.pushState({}, '', '/closed?next'); new Promise((r) => setTimeout(() => r(play(0)), 300))`);
  check('and is back for the next one', !!(await shows('the button again', (v) => v.btn)));

  // Full screen: with the whole document in it, as some players do, the button would be on top.
  await cdp.send('Runtime.evaluate', { expression: 'document.documentElement.requestFullscreen().then(() => 1)', userGesture: true, awaitPromise: true }, page);
  await sleep(800);
  const full = [await evalPage('!!document.fullscreenElement'), !!(await seen()).btn];
  await evalPage('document.exitFullscreen().then(() => 1)');
  check('full screen: no button, and it is back after', full[0] && !full[1] && !!(await shows('the button after', (v) => v.btn)), JSON.stringify(full));

  // Never on this site.
  await pointer((await seen()).btn);
  await pointer((await seen()).x, true);
  await pointer((await seen()).never, true);
  await waitFor('the setting', () => inWorker(`chrome.storage.sync.get('buttonHideHosts').then((o) => (o.buttonHideHosts || []).includes('127.0.0.1'))`), 4000);
  await open('/closed');
  await sleep(1500);
  check('"Not on this site": it is gone there for good', !(await seen()).btn);
  await openPage(`${OTHER}/closed`);
  await evalPage('play(0)');
  check('and still there on another', !!(await shows('the button elsewhere', (v) => v.btn)));
  await open('/closed');
  const pop = await popupOver('/closed');
  const way = await pop.run(`({ line: !document.getElementById('noButton').hidden, rows: document.querySelectorAll('#mediaList .row').length })`);
  await pop.run(`document.getElementById('showButton').click(), new Promise((r) => setTimeout(r, 500))`);
  await pop.close();
  check('the popup brings it back', way.line && !!(await shows('the button back', (v) => v.btn)), JSON.stringify(way));

  // Its size, and none.
  await pointer(null);
  await set({ videoButton: 'icon' });
  s = await shows('the icon', (v) => v.btn && !v.words);
  check('only an icon, by choice', !!s && s.btn.w < 32 && s.label === 'Download with reIDM', JSON.stringify(s));
  if (s) await pointer(s.btn);
  check('its words come under the pointer', !!(await seen()).words);
  await set({ videoButton: 'full' });
  await open('/small');
  check('only an icon on a small video', !!(await shows('the icon', (v) => v.btn && !v.words)));
  await set({ videoButton: 'off' });
  check('off: no button', !!(await shows('none', (v) => !v.btn)));
  await openPage(`${onRoot()}/film/hls`);
  await sleep(1500);
  const list = await inWorker(`chrome.tabs.query({}).then((t) => t.find((x) => x.url.endsWith('/film/hls')).id).then((id) => chrome.storage.session.get('reidm-media:' + id)).then((o) => (Object.values(o)[0] || []).length)`);
  check('off: the popup’s list is still filled', list > 0 && !(await seen()).btn, `${list} listed`);
  await set({ videoButton: 'full' });
}

/** Check 18, with the dialog off unless a check says otherwise. */
async function linkChecks() {
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  const types = await inWorker('REIDM_DEFAULTS.fileTypes');
  await inWorker(`chrome.storage.sync.set({ fileTypes: '${types} SAFETENSORS' }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await openPage(`${onRoot()}/links`);
  await click('#long');
  const got = await waitFor('model.safetensors in reIDM', async () => itemFor(await reidmItems(), '/files/model.safetensors'));
  check('a type with a long name on the list: the link is taken on click', !!got && !browserRequested('/files/model.safetensors'));
  await deleteItem(got);
  await inWorker(`chrome.storage.sync.set({ fileTypes: '${types}' }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await nameChecks();
  await selectionChecks();
  await apartChecks();
  await choiceChecks();
  await keyChecks();
  await keptChecks();
  await leftChecks();
  await manyChecks();
}

/** What is left to the browser is left to it whole: its name, its folder, and the page it comes from. */
async function leftChecks() {
  const before = await ids();
  const none = async () => [...(await ids())].every((i) => before.has(i));
  const open = async () => (await closeTestPages(), openPage(`${onRoot()}/links`));
  await open();
  await click('#soon', 1);
  check('Alt+click on a page that starts the file: the browser has the file, not the page', !!(await browserHas('soon.zip', FILES['/files/soon.zip'], 10000)) && (await none()));
  await open();
  await click('#sorted', 1);
  const sorted = await browserHas('by-the-sorter/sorted.zip', FILES['/files/sorted.zip'], 8000);
  check('left to the browser: another extension’s name and folder for it hold', !!sorted, JSON.stringify((await browserDownloads()).map((d) => d.filename)));
  await inWorker(`chrome.downloads.download({ url: '${onRoot()}/files/own.zip', filename: 'folder/mine.zip' }).then(() => true)`);
  check('an extension’s own download keeps its folder', !!(await browserHas('folder/mine.zip', FILES['/files/own.zip'], 8000)));

  await inWorker("chrome.storage.session.set({ pausedSites: ['127.0.0.1'] }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)");
  await open();
  await click('#hidden');
  check('site paused: so is its link to another site that hides where it comes from', !!(await browserHas('hidden.bin', FILES['/dl/hidden'], 8000)) && (await none()));
  await inWorker("chrome.storage.session.remove('pausedSites').then(() => new Promise(r => setTimeout(r, 300))).then(() => true)");

  const limit = (kb) => inWorker(`chrome.storage.sync.set({ minSizeKB: ${kb} }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await limit(100);
  await open();
  await click('#nolength');
  check('smaller than the limit, and the server doesn’t say so: the browser’s', !!(await browserHas('nolength.bin', Buffer.concat([body(5000, 48), body(5000, 49)]), 10000)) && (await none()), JSON.stringify((await recent())[0]));
  await limit(0);
  for (const d of ['by-the-sorter', 'folder']) fs.rmSync(path.join(BROWSER_DL, d), { recursive: true, force: true });
  await forgetBrowserDownloads(['soon', 'sorted', 'mine', 'hidden', 'nolength', 'x']);

  const names = await inWorker(`[${['attachment; filename="r\u00c3\u00a9sum\u00c3\u00a9.pdf"', 'attachment; filename=a%20b.zip', 'attachment; filename="100% sure.txt"', 'attachment; filename="caf\u00e9.pdf"', "attachment; filename*=UTF-8''%e2%82%ac.txt"].map((s) => JSON.stringify(s)).join()}].map(reidm.dispositionName)`);
  check('a server’s name for a file is read as reIDM reads it', JSON.stringify(names) === JSON.stringify(['r\u00e9sum\u00e9.pdf', 'a b.zip', '100% sure.txt', 'caf\u00e9.pdf', '\u20ac.txt']), JSON.stringify(names));
  const kept = await inWorker(`['https://web.telegram.org/k/d/123/a.zip', 'https://web.telegram.org/a/progressive/doc1', 'https://wetransfer.com/download/local-bartender?x=1', 'https://web.telegram.org/k/', 'https://files.example/d/a.zip'].map((url) => (reidm.keepReason({ url, state: 'in_progress', filename: 'a.zip', totalBytes: 5 }) || {}).silent)`);
  check('what only the page can fetch is left to it', JSON.stringify(kept) === '[true,true,true,null,null]', JSON.stringify(kept));

  const tab = await inWorker(`chrome.tabs.query({}).then((t) => t.find((x) => x.url === '${onRoot()}/links').id)`);
  await evalPage(`Promise.all(['/api/live.mpd', '/sound/short'].map((u) => fetch(u).then((r) => r.arrayBuffer()))).then(() => 1)`);
  await sleep(700);
  const e = await extensionPage('options.html');
  const seen = await e.run(`chrome.runtime.sendMessage({ type: 'media-for-tab', tabId: ${tab} }).then((r) => r.items.map((i) => new URL(i.url).pathname))`);
  await e.close();
  check('a short sound is among the page’s media, and an answer in JSON isn’t', seen.includes('/sound/short') && !seen.includes('/api/live.mpd'), JSON.stringify(seen));
}

/** Two thousand links, each with 5 KB of cookies: more than reIDM reads in one request. */
async function manyChecks() {
  const n = 2000;
  await inWorker(`Promise.all([1, 2, 3, 4, 5].map((i) => chrome.cookies.set({ url: '${onRoot()}/', name: 'big' + i, value: 'x'.repeat(1000) }))).then(() => true)`);
  const r = await inWorker(`reidm.sendBatch(Array.from({ length: ${n} }, (_, i) => ({ url: '${onRoot()}/many/' + i + '.zip' })), '${onRoot()}/links', true).then((r) => ({ ok: r.ok, error: r.error, n: (r.results || []).filter((x) => x.outcome === 'new').length }))`);
  check(`${n} links with their cookies are all taken`, r.ok && r.n === n, JSON.stringify(r));
  const mine = (await reidmItems()).filter((i) => /\/many\//.test(i.request.url));
  await fetch(`${API}/api/downloads/bulk`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: JSON.stringify({ ids: mine.map((i) => i.id), action: 'purge-for-good' }) });
  for (const i of [1, 2, 3, 4, 5]) await inWorker(`chrome.cookies.remove({ url: '${onRoot()}/', name: 'big${i}' }).then(() => true)`);
}

/** The popup says which rule left a download to the browser, and leads to its setting. */
async function keptChecks() {
  const setting = (s) => inWorker(`chrome.storage.sync.set(${JSON.stringify(s)}).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await setting({ minSizeKB: 50000 });
  await closeTestPages();
  await openPage(`${onRoot()}/links`);
  await click('#scripted');
  const kept = await waitFor('the kept download in the list', async () => (await recent()).find((r) => r.kept && /\/dl\/next/.test(r.url)));
  check('kept by the smallest size: it is noted with its rule', !!kept && kept.kept === 'smaller than 50000 KB' && kept.setting === 'minSizeKB', JSON.stringify(kept));
  const pop = await extensionPage('popup.html');
  const row = await pop.run(`document.querySelector('#recent .row').innerText`);
  check('kept: the popup says why', /smaller than 50000 KB \(your setting\)/.test(row) && /browser kept it/.test(row), row);
  const fits = await pop.run(`[['1.13.0', '1.13.0'], ['1.12.0', '1.13.0'], ['1.13.0', undefined], ['1.10.0', '1.9.9']].map(([mine, theirs]) => olderOne({ version: '0.31.0', extension: theirs }, mine)).map((o) => o && o.extension)`);
  check('the popup knows which of the two is older', JSON.stringify(fits) === '[null,true,false,false]' && (await pop.run(`document.getElementById('older').hidden`)), JSON.stringify(fits));
  await pop.run(`document.querySelector('#recent .sub button').click(); true`);
  const t = await waitFor('the options page', async () => (await cdp.send('Target.getTargets')).targetInfos.find((x) => x.type === 'page' && x.url.endsWith('options.html#minSizeKB')));
  if (t) {
    const { sessionId } = await cdp.send('Target.attachToTarget', { targetId: t.targetId, flatten: true });
    const on = await waitFor('the setting', async () => (await cdp.send('Runtime.evaluate', { expression: 'document.activeElement.id' }, sessionId)).result.value === 'minSizeKB');
    check('kept: the link leads to the setting', !!on);
    await cdp.send('Target.closeTarget', { targetId: t.targetId }).catch(() => {});
  } else check('kept: the link leads to the setting', false);
  await pop.close();
  // A file the page made itself: reIDM couldn't have had it, so there is nothing to explain.
  const before = (await recent()).length;
  await evalPage(`(() => { const a = document.createElement('a'); a.href = URL.createObjectURL(new Blob(['made here'])); a.download = 'made.bin'; document.body.append(a); a.click(); return true; })()`);
  await waitFor('the page’s own file', async () => (await browserDownloads()).find((d) => /made/.test(d.filename) && d.state === 'complete'));
  check('a file made by the page is not in the list', (await recent()).length === before);
  await setting({ minSizeKB: 0 });
  await forgetBrowserDownloads(['next', 'made']);
}

/** The folder and the queue, chosen in the browser. */
async function choiceChecks() {
  const post = (p, body) => fetch(`${API}${p}`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  await post('/api/settings', { queues: [{ id: 2, name: 'Night' }] });
  const lately = path.join(WORK, 'lately');
  await post('/api/downloads', { url: `${onRoot()}/files/lately.zip`, dir: lately, later: true });
  await inWorker('reidm.ping().then(() => true)');
  await closeTestPages();
  await openPage(`${onRoot()}/links`);
  await ask(true);
  let before = await ids();
  await rightClick(`${onRoot()}/files/named.zip`, '/links');
  let d = await dialog();
  if (d) await dialogShowing(d, /named\.zip/);
  const offered = d && (await d.run(`({ shown: !document.getElementById('folder').hidden, first: document.getElementById('folder').options[0].text, all: [...document.getElementById('folder').options].map((o) => o.text) })`));
  check('the dialog offers folders: its own choice first, those used lately, each type’s', !!offered && offered.shown && /Compressed$/.test(offered.first) && offered.all[1] === lately && offered.all.some((t) => /^Video — /.test(t)), JSON.stringify(offered));
  if (d) await d.run(`(() => { const s = document.getElementById('folder'); s.value = [...s.options].find((o) => o.text === ${JSON.stringify(lately)}).value; document.getElementById('later').click(); return true; })()`);
  const menu = d && (await d.run(`[...document.querySelectorAll('.queues button')].map((b) => b.textContent)`));
  check('Download later lists the queues', JSON.stringify(menu) === '["Download Later","Night"]', JSON.stringify(menu));
  if (d) await d.run(`setTimeout(() => [...document.querySelectorAll('.queues button')].pop().click(), 0), true`);
  let got = await added(before);
  check('and the download goes to that folder and queue', !!got && path.dirname(got.path) === lately && got.queue === 2 && got.status.state === 'Paused', got && JSON.stringify([got.path, got.queue]));
  await deleteItem(got);
  await noDialog();
  await ask(false);

  const tab = await inWorker(`chrome.tabs.query({}).then((t) => t.find((x) => x.url.endsWith('/links')).id)`);
  const g = await extensionPage(`grabber.html?tab=${tab}`);
  await waitFor('grabber rows', () => g.run(`document.querySelectorAll('#rows tr').length`));
  before = await ids();
  await g.run(`(() => { document.querySelector('#rows input').click(); document.getElementById('later').click(); [...document.querySelectorAll('.queues button')].pop().click(); return true; })()`);
  got = await added(before);
  check('the grabber’s Download later has the queues too', !!got && got.queue === 2, got && String(got.queue));
  await deleteItem(got);
  await g.close();
  await deleteItem((await reidmItems()).find((i) => i.request.url.endsWith('/files/lately.zip')));
  await post('/api/settings', { queues: [] });
}

/** Options › "Only what I Alt+click". */
async function keyChecks() {
  await forgetBrowserDownloads(['model', 'next', 'named']);
  await inWorker(`chrome.storage.sync.set({ captureMode: 'key' }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await closeTestPages();
  await openPage(`${onRoot()}/links`);
  let before = await ids();
  await click('#long');
  check('only with Alt: a plain click is the browser’s', !!(await browserHas('model.safetensors', FILES['/files/model.safetensors'], 10000)) && (await ids()).size === before.size);
  await click('#long', 1);
  let got = await added(before);
  check('only with Alt: Alt+click gives reIDM a link of any type', !!got && got.request.url.endsWith('/files/model.safetensors'), got && got.request.url);
  await deleteItem(got);
  await click('#scripted', 1);
  got = await added(before);
  check('only with Alt: and what a script starts after it', !!got && got.request.url.endsWith('/dl/next?scripted'), got && got.request.url);
  await deleteItem(got);
  await inWorker(`chrome.storage.sync.set({ captureMode: 'all' }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await forgetBrowserDownloads(['model', 'next']);
}

/** Cookies that Chrome keeps per site of the page around: only a page of that site has them sent. */
async function apartChecks() {
  await openPage(`${onRoot()}/framing`);
  const seen = async (where, link) => {
    const from = log.length;
    const before = await ids();
    await rightClick(link, where);
    await deleteItem(await added(before));
    const asked = await waitFor('reIDM to ask', async () => log.slice(from).find((l) => link.endsWith(l.path) && !l.site), 5000);
    return asked && asked.cookie;
  };
  const here = await seen('/framing', `${OTHER}/files/q1.zip`);
  check('a cookie kept apart for this site goes with a link followed from it', here === 'apart=yes' || /(^|; )apart=yes(;|$)/.test(here || ''), String(here));
  await openPage(`${OTHER}/links`);
  const there = await seen('localhost:' + SITE_PORT + '/links', `${OTHER}/files/q2.zip`);
  check('and not with one from another site', there !== null && !/apart/.test(there), String(there));
}

/** *Download the selected links with reIDM*. */
async function selectionChecks() {
  await closeTestPages(); // there is another of these, without a selection
  await openPage(`${onRoot()}/links`);
  const choose = async (sel) => {
    const text = await evalPage(`(() => { const s = getSelection(); s.selectAllChildren(document.querySelector('${sel}')); return s.toString(); })()`);
    await inWorker(`chrome.tabs.query({}).then((t) => (reidm.onMenu({ menuItemId: 'reidm-selection', selectionText: ${JSON.stringify(text)}, frameId: 0 }, t.find((x) => x.url.endsWith('/links'))), true))`);
  };
  const grabbers = async () => (await cdp.send('Target.getTargets')).targetInfos.filter((t) => t.url.includes('grabber.html'));
  let before = await ids();
  await choose('#one');
  const one = await added(before);
  check('one link in the selection goes straight to reIDM, under the page’s name for it', (await nameOf(one)) === 'nine.pdf' && !(await grabbers()).length);

  before = await ids();
  await choose('#none');
  await sleep(1000);
  const said = await inWorker('chrome.notifications.getAll().then((n) => Object.keys(n).length)');
  check('none: nothing is downloaded, and it says so', (await ids()).size === before.size && !(await grabbers()).length && said > 0);

  await choose('#some');
  const t = await waitFor('the grabber', async () => (await grabbers())[0], 8000);
  if (!t) return check('several links in the selection: the grabber lists them', false);
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId: t.targetId, flatten: true });
  await sleep(1500);
  const run = async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value;
  const rows = await run(`[...document.querySelectorAll('#rows tr')].map((r) => [r.className === 'sel', new URL(r.querySelector('.url').textContent).pathname]).sort()`);
  check('several: the grabber lists those and no others, ticked, a page and an address written as text among them', JSON.stringify(rows) === '[[true,"/about"],[true,"/files/n2.zip"],[true,"/files/n4.zip"]]', JSON.stringify(rows));
  before = await ids();
  await run(`document.getElementById('later').click(), true`);
  const msg = await waitFor('the answer', async () => { const m = await run(`document.getElementById('msg').textContent`); return /added|refused/.test(m || '') ? m : null; });
  check('and hands them over', /^3 added for later/.test(msg || ''), msg);
  for (const i of (await reidmItems()).filter((x) => !before.has(x.id))) await deleteItem(i);
  await cdp.send('Target.closeTarget', { targetId: t.targetId });
}

const ask = (on) => inWorker(`chrome.storage.sync.set({ askBeforeDownload: ${on} }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
/** The menu's *Download with reIDM* on a link of the open page `where`; not waited for. */
const rightClick = (link, where) => inWorker(`chrome.tabs.query({}).then((t) => (reidm.onMenu({ menuItemId: 'reidm-link', linkUrl: '${link}' }, t.find((x) => x.url.endsWith('${where}'))), true))`);
/** The name `it` ends up with, once it is downloaded. */
const nameOf = async (it) => {
  const i = it && (await waitFor('it to finish', async () => (await reidmItems()).find((x) => x.id === it.id && x.status.state === 'Done')));
  if (i) await deleteItem(i);
  return i && path.basename(i.path);
};

/** The name of a file is the user's, else the page's, else the server's; the address's only without those. */
async function nameChecks() {
  await openPage(`${onRoot()}/links`);
  let before = await ids();
  await rightClick(`${onRoot()}/get?id=1`, '/links');
  let name = await nameOf(await added(before));
  check('right-click, no dialog: the server’s name', name === 'Report 1.pdf', name);

  // Some sites give a file only to the browser. What they give nobody is in reIDM's list, with the reason.
  before = await ids();
  await rightClick(`${onRoot()}/dl/refuse`, '/links');
  check('right-click, reIDM is refused: the browser downloads it, intact', !!(await browserHas('refuse.bin', FILES['/dl/refuse'], 15000)), browserFiles().join(', '));
  const said = await waitFor('the hand-off to be noted', async () => (await recent()).find((x) => /dl\/refuse/.test(x.url)));
  check('and it says so, with nothing in reIDM', !!said && /only to the browser/.test(said.error) && !said.nothing && (await ids()).size === before.size, JSON.stringify(said));
  await rightClick(`${onRoot()}/dl/never`, '/links');
  const none = await added(before);
  check('refused to the browser too: it is in reIDM, and nothing is left in the browser', !!none && none.request.url.endsWith('/dl/never') && !(await browserDownloads()).some((d) => d.url.endsWith('/dl/never')), JSON.stringify(none && none.request.url));
  if (none) await deleteItem(none);

  const pop = await popupOver('/links');
  before = await ids();
  await pop.run(`document.getElementById('url').value = '${onRoot()}/get?id=2'; document.getElementById('addUrl').click(); true`);
  name = await nameOf(await added(before));
  check('popup, no dialog: the server’s name', name === 'Report 2.pdf', name);
  await pop.close();

  before = await ids();
  await click('#titled');
  name = await nameOf(await added(before));
  check('a file link taken on click: the server’s name', name === 'Report x.pdf', name);

  before = await ids();
  await click('#hash');
  name = await nameOf(await added(before));
  check('a file named by its checksum gets the title of its page', name === 'links.bin', name);
  const says = await inWorker(`[['videoplayback', '9f86d081884c7d659a2feaa0c55ad015.zip', '3f2504e0-4f89-11d3-9a0c-0305e82c3301.pdf', 'dQw4w9WgXcQaB3xZ7Lm2Kp0.mp4'],
    ['videoplayback-guide.pdf', 'Ubuntu-24-04-desktop-amd64.iso', 'AnnualReport2024FinalVersion.docx', 'deadbeef.bin', 'holiday_photos_from_the_beach.zip', '20261223.log', '']].map((l) => l.map((n) => reidm.idOnly(n)))`);
  check('what is a name and what only an id', says[0].every((x) => x) && !says[1].some((x) => x), JSON.stringify(says));

  const put = await inWorker(`(() => { const s = reidm.status(), was = s.folders;
    s.folders = { ...was, rules: [{ site: '', name: 'keep', dir: null }, { site: 'uni.test', name: '', dir: '/study' }, { site: '', name: '*S??E??*', dir: '/series' }] };
    const r = [reidm.folderFor('a.pdf', 'https://cdn.test/a.pdf', 'https://www.uni.test/x'), reidm.folderFor('Show.s01e02.mkv', 'https://a.test/'), reidm.folderFor('keep.pdf', 'https://uni.test/'), reidm.folderFor('x.pdf', 'https://notuni.test/')];
    s.folders = was; return r; })()`);
  check('the dialog names the folder that a rule gives', put[0] === '/study' && put[1] === '/series' && [put[2], put[3]].every((d) => /Documents$/.test(d)), JSON.stringify(put));

  // The dialog, answered before the server has said the name; and with a name of the user's own.
  await ask(true);
  for (const [id, own] of [[3, null], [4, 'mine.pdf']]) {
    before = await ids();
    await rightClick(`${onRoot()}/get?id=${id}`, '/links');
    const d = await dialog();
    if (d) {
      await dialogShowing(d, new RegExp(`get\\?id=${id}`));
      if (own) await d.run(`(() => { const n = document.getElementById('name'); n.value = '${own}'; n.dispatchEvent(new Event('input')); return true; })()`);
      await press(d, 'start');
    }
    name = await nameOf(await added(before));
    check(own ? 'the dialog: a name the user typed' : 'the dialog, answered at once: the server’s name', name === (own || 'Report 3.pdf'), name);
    await noDialog();
  }
  await ask(false);
}

/** Check 16, with the dialog off unless a check says otherwise. */
async function safetyChecks() {
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  await openPage(`${onRoot()}/safety`);
  await leftOverTabChecks();
  await wrongFileChecks();
  await giveBackChecks();
  await crossSiteChecks();
  await refererChecks();
  await formChecks();
  await incognitoChecks();
  await smallChecks();
  await hostileManifestChecks();
}

/** The browser itself downloaded `name`, whole. */
const browserHas = (name, data, ms) => waitFor(`${name} in the browser folder`, async () => {
  const f = path.join(BROWSER_DL, name);
  return fs.existsSync(f) && fs.statSync(f).size === data.length && Buffer.compare(fs.readFileSync(f), data) === 0;
}, ms);
/** What the extension itself asked `p` for since `from`, or reIDM did: anything but the page. */
const notThePage = (from, p) => log.slice(from).filter((l) => l.path === p && (l.site === 'none' || !l.site) && l.mode !== 'navigate');

/** H3: reIDM's own request is answered with a web page, as for a link that works once. */
async function wrongFileChecks() {
  await click('#once');
  check('one-time link: the browser keeps the real file, intact', !!(await browserHas('once.bin', FILES['/dl/once'])), browserFiles().join(', '));
  check('one-time link: reIDM did not save the web page in its place', !itemFor(await reidmItems(), '/dl/once'));
  await forgetBrowserDownloads(['once']);
}

/** H1: reIDM refuses, and the browser can't resume its copy: it is started again. */
async function giveBackChecks() {
  // The next resume fails as Chrome's own does for a download it can't go on with.
  await inWorker(`(() => { const real = chrome.downloads.resume; chrome.downloads.resume = (id, cb) => { chrome.downloads.resume = real; real.call(chrome.downloads, 987654, cb); }; return true; })()`);
  await click('#lost');
  check('cannot be resumed: the browser starts it again and has it, intact', !!(await browserHas('lost.bin', SLOW['/slow/lost'], 15000)), JSON.stringify(await browserDownloads()));
  const left = await waitFor('the held copy to go', async () => ((await browserDownloads()).filter((x) => x.url.includes('/slow/lost')).length === 1 ? true : null), 5000);
  check('cannot be resumed: the held copy is not left behind', !!left, JSON.stringify(await browserDownloads()));
  const r = (await recent())[0];
  check('cannot be resumed: "Just now" says the browser kept it', !!r && /lost/.test(r.url) && !!r.error && !r.nothing, JSON.stringify(r));
  await forgetBrowserDownloads(['lost']);

  // The extension is reloaded while the dialog asks: that is not a Cancel.
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  await click('#lost');
  const d = await dialog();
  if (d) await dialogShowing(d, /slow\/lost/);
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => true)');
  await reloadExtension();
  check('reloaded while a download is held: the browser has it, intact', !!d && !!(await browserHas('lost.bin', SLOW['/slow/lost'], 15000)), JSON.stringify(await browserDownloads()));
  await forgetBrowserDownloads(['lost']);
  await openPage(`${onRoot()}/safety`);
}

/** M1: requests of the extension's own carry SameSite=Strict cookies, which another site's page
 *  must not be able to use. */
async function crossSiteChecks() {
  await openPage(`${OTHER}/safety?strict`);
  await openPage(`${onRoot()}/safety`);
  let from = log.length;
  await evalPage(`Promise.all(['/act?x=.m3u8', '/act/list.m3u8'].map(p => fetch('${OTHER}' + p, { mode: 'no-cors' }))).then(() => 1)`);
  await waitFor('the manifest to be read', async () => notThePage(from, '/act/list.m3u8').length || null, 5000);
  await sleep(500);
  check('an address that only ends like a manifest is not asked for again', !notThePage(from, '/act').length, JSON.stringify(notThePage(from, '/act')));
  const read = notThePage(from, '/act/list.m3u8');
  check('another site’s manifest is read without its cookies', read.length === 1 && !/strict/.test(read[0].cookie), JSON.stringify(read));

  // The same for the size in the dialog, asked before the user has said yes, and for reIDM.
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  from = log.length;
  await click('#cross');
  const d = await dialog();
  if (d) {
    await dialogShowing(d, /cross\.zip/);
    await press(d, 'start');
  }
  const got = await waitFor('cross.zip in reIDM', async () => itemFor(await reidmItems(), '/files/cross.zip'));
  const asked = notThePage(from, '/files/cross.zip');
  check('another site’s file: neither the size check nor reIDM sends its strict cookies', !!got && asked.some((l) => l.method === 'HEAD') && !asked.some((l) => /strict/.test(l.cookie)), JSON.stringify(asked.map((l) => [l.method, l.cookie])));
  await deleteItem(got);
  await noDialog();
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
}

/** M4: the Referer is what the browser would have sent. */
async function refererChecks() {
  await openPage(`${onRoot()}/safety?id=7#key=SECRET`);
  for (const [sel, p, want, what] of [
    ['#named', '/files/named.zip', `${onRoot()}/`, 'another site gets the page’s site only'],
    ['#silent', '/files/named.zip?here', undefined, 'rel="noreferrer" is obeyed'],
  ]) {
    const from = log.length;
    await click(sel);
    const got = await waitFor(`${p} in reIDM`, async () => (await reidmItems()).find((i) => i.request.url.endsWith(p)));
    const sent = notThePage(from, '/files/named.zip').map((l) => l.referer);
    check(`Referer: ${what}`, !!got && (got.request.referer || undefined) === want && sent.length > 0 && sent.every((r) => r === (want || '')), JSON.stringify({ listed: got && got.request.referer, sent }));
    await deleteItem(got);
  }
  await openPage(`${onRoot()}/safety`);
}

/** M6: a form whose file takes a while, and a worker that is stopped meanwhile. */
async function formChecks() {
  const opt = await extensionPage('options.html');
  await click('#slowpost');
  await sleep(700);
  const s = (await cdp.send('Target.attachToTarget', { targetId: opt.targetId, flatten: true })).sessionId;
  await cdp.send('ServiceWorker.enable', {}, s);
  await cdp.send('ServiceWorker.stopAllWorkers', {}, s);
  check('a slow form’s file, the worker stopped meanwhile: the browser has it', !!(await browserHas('slow.csv', Buffer.from('a,b\n1,2\n3,4'), 15000)), browserFiles().join(', '));
  check('a slow form’s file: reIDM did not ask for it with GET', !itemFor(await reidmItems(), '/post/slow') && !log.some((l) => l.path === '/post/slow' && l.method === 'GET'));
  await attachWorker();
  await opt.close();
  await forgetBrowserDownloads(['slow']);
}

/** M2: an incognito page's addresses are not asked for by the normal profile. The browser can't
 *  be told to allow the extension in incognito from here, so the worker is told a tab is. */
async function incognitoChecks() {
  const TAB = 990001;
  const note = (n) => inWorker(`(async () => {
    const before = reidm.stats.manifestFetches;
    reidm.incognitoTabs.add(${TAB});
    reidm.noteManifest(${TAB}, '${onRoot()}/hls/master.m3u8?${n}', {}, { from: '${onRoot()}' });
    await new Promise((r) => setTimeout(r, 600));
    const key = 'reidm-media:${TAB}';
    return { fetched: reidm.stats.manifestFetches - before, listed: ((await chrome.storage.session.get(key))[key] || []).length };
  })()`);
  const off = await note(1);
  check('incognito, switch off: nothing on the page is noted or asked for', off.fetched === 0 && off.listed === 0, JSON.stringify(off));
  const opt = await extensionPage('options.html');
  await inWorker(`(() => { const real = chrome.tabs.get; chrome.tabs.get = async (id) => (id === ${TAB} ? { id, incognito: true, url: '${onRoot()}/gallery' } : real.call(chrome.tabs, id)); return true; })()`);
  const refused = await opt.run(`chrome.runtime.sendMessage({ type: 'open-grabber', tabId: ${TAB} })`);
  await sleep(500);
  const { targetInfos } = await cdp.send('Target.getTargets');
  check('incognito, switch off: the grabber does not open, and says why', !!refused && refused.ok === false && /incognito/.test(refused.error) && !targetInfos.some((t) => t.url.includes('grabber.html')), JSON.stringify(refused));
  await inWorker('chrome.storage.sync.set({ captureIncognito: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  const on = await note(2);
  check('incognito, switch on: a manifest is listed but not read with the normal profile', on.fetched === 0 && on.listed === 1, JSON.stringify(on));
  await inWorker('chrome.storage.sync.set({ captureIncognito: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  await inWorker(`reidm.incognitoTabs.delete(${TAB})`);
  await opt.close();

  // The grabber itself, for a page that was incognito.
  await openPage(`${onRoot()}/`); // the session cookie
  await openPage(`${onRoot()}/gallery`);
  const tabId = await inWorker(`chrome.tabs.query({}).then(t => t.find(x => x.url.endsWith('/gallery')).id)`);
  const from = log.length;
  const g = await extensionPage(`grabber.html?tab=${tabId}&inc=1`);
  const rows = await waitFor('grabber rows', () => g.run(`document.querySelectorAll('#rows tr').length`));
  const view = await g.run(`({ thumbs: document.querySelectorAll('#rows img').length, title: document.title })`);
  check('incognito grabber: no thumbnails are fetched, and the tab does not name the page', !!rows && view.thumbs === 0 && !/gallery/.test(view.title), JSON.stringify(view));
  await g.run(`document.getElementById('sizes').click()`);
  const sized = await waitFor('the sizes', async () => (/Sizes checked/.test(await g.run(`document.getElementById('msg').textContent`)) ? true : null));
  const own = log.slice(from).filter((l) => l.site === 'none' && l.mode === 'cors');
  check('incognito grabber: sizes are asked for without cookies', !!sized && own.length > 0 && !own.some((l) => l.cookie), JSON.stringify(own.slice(0, 3)));
  await g.close();
  await openPage(`${onRoot()}/safety`);
}

async function smallChecks() {
  // L1: `setup.exe.` is saved as `setup.exe`.
  await click('#dot');
  const d = await dialog();
  const v = d && (await dialogShowing(d, /dot\.zip/));
  check('a program behind a trailing dot still asks, and warns', !!v && v.program, JSON.stringify(v));
  if (d) await press(d, 'cancel');
  await noDialog();

  // L6: only the dialog's own page may use the dialog's port.
  const heard = await inContentScript(`new Promise((resolve) => {
    const p = chrome.runtime.connect({ name: 'confirm' });
    p.onMessage.addListener((m) => resolve(m.type));
    p.onDisconnect.addListener(() => resolve('closed'));
    p.postMessage({ type: 'hello' });
  })`);
  check('a page’s script cannot stand in for the dialog', heard === 'closed', heard);

  // L7: a port that is not one can't send reIDM's requests somewhere else.
  await inWorker(`chrome.storage.sync.set({ port: '1@localhost' }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  check('a port setting that is not a port is not used', !!(await inWorker('reidm.ping().then(i => !!i)')));
  await inWorker('chrome.storage.sync.set({ port: 61002 }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  const seen = await inContentScript(`chrome.storage.local.get('reidm-status').then((o) => Object.keys(o['reidm-status'] || {}))`);
  check('pages’ scripts learn only whether reIDM is up, not its folders', JSON.stringify(seen) === '["up"]', JSON.stringify(seen));

  // L8: a dialog that is gone before the browser says it opened.
  await inWorker(`chrome.storage.sync.set({ askBeforeDownload: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => {
    const real = chrome.windows.create;
    chrome.windows.create = async (o) => { chrome.windows.create = real; const w = await real.call(chrome.windows, o); await chrome.windows.remove(w.id); await new Promise(r => setTimeout(r, 500)); return w; };
    return true;
  })`);
  await click('#vanished');
  await sleep(3000);
  const stuck = (await browserDownloads()).filter((x) => x.url.includes('/dl/vanished') && x.state === 'in_progress');
  check('a dialog that vanishes as it opens: the download is not left stuck', !stuck.length, JSON.stringify(stuck));
  await click('#next');
  const n = await dialog();
  check('a dialog that vanishes as it opens: the next download still gets one', !!(n && (await dialogShowing(n, /\/dl\/next/))));
  if (n) await press(n, 'cancel');
  await noDialog();

  // L11: "Never on this site" is about the page the user is on, wherever its files are.
  await inWorker(`chrome.storage.sync.set({ askBeforeDownload: false, skipHosts: ['127.0.0.1'] }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  for (const [sel, name, p] of [['#skipped', 'skipped.bin', '/dl/skipped'], ['#skipped2', 'skipped.zip', '/files/skipped.zip']]) {
    await click(sel);
    const kept = await browserHas(name, FILES[p], 10000);
    check(`never on this site: ${name} from another host stays with the browser`, !!kept && !itemFor(await reidmItems(), p));
  }
  await inWorker(`chrome.storage.sync.set({ skipHosts: [] }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)`);
  await forgetBrowserDownloads(['vanished', 'next', 'skipped']);

  // The dialog must not take the keyboard from somebody who is writing in the page.
  await evalPage(`(() => { const i = document.createElement('input'); i.id = 'writing'; document.body.prepend(i); i.focus(); })()`);
  const key = async (k) => {
    for (const type of ['keyDown', 'keyUp']) await cdp.send('Input.dispatchKeyEvent', { type, key: k, text: type === 'keyDown' && k.length === 1 ? k : undefined }, page);
  };
  await inWorker(`(() => {
    const real = chrome.windows.create;
    chrome.windows.create = (o) => { self.askedFocus = o.focused; return real.call(chrome.windows, o); };
    return chrome.storage.sync.set({ askBeforeDownload: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true);
  })()`);
  for (const [writes, last, focused] of [['while the user writes in the page the dialog leaves the keyboard alone', 'a', false], ['after Enter it takes it, as always', 'Enter', true]]) {
    await cdp.send('Page.bringToFront', {}, page);
    await evalPage(`document.getElementById('writing').focus()`);
    await key(last);
    await evalPage(`void (location.href = '/dl/next?typing-${last}')`);
    const w = await dialog();
    const shown = w && (await dialogShowing(w, /typing/));
    const asked = await inWorker('self.askedFocus');
    check(writes, !!shown && asked === focused, `focused: ${asked}`);
    if (w) await press(w, 'cancel');
    await noDialog();
  }
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');

  // A page of a hundred thousand elements that never rests is looked through in steps, and all of it.
  await inWorker(`(self.foundLinks = [], chrome.runtime.onMessage.addListener((m) => { if (m && m.type === 'media') self.foundLinks.push(...m.items.map((i) => i.url || '')); }), true)`);
  await evalPage(`(() => {
    const box = document.createElement('div'); box.id = 'many';
    box.innerHTML = '<p><span>x</span></p>'.repeat(50000);
    document.body.append(box);
    window.longest = 0;
    setTimeout(() => new PerformanceObserver((l) => { for (const e of l.getEntries()) window.longest = Math.max(window.longest, e.duration); }).observe({ type: 'longtask' }), 1500);
    let n = 0;
    window.busy = setInterval(() => { for (let i = 0; i < 120; i++) { const p = document.createElement('p'); p.textContent = n++; box.children[(n * 401) % 50000].replaceWith(p); } }, 200);
  })()`);
  await sleep(8000);
  await evalPage(`(() => { const a = document.createElement('a'); a.href = '/late/found.mkv'; document.getElementById('many').append(a); })()`);
  const late = await waitFor('the link is found', () => inWorker(`self.foundLinks.some((u) => u.endsWith('/late/found.mkv'))`), 25000);
  const longest = await evalPage('(clearInterval(window.busy), window.longest)');
  check('a huge page that never rests is still looked through', !!late, `the longest task took ${Math.round(longest)} ms`);
  if (process.env.REIDM_LONGEST) console.log(`   the longest task took ${Math.round(longest)} ms`);
}

/** What an update does to the extension. */
async function reloadExtension() {
  const old = workerTarget;
  await inWorker('setTimeout(() => chrome.runtime.reload(), 50), true');
  await sleep(2000);
  await attachWorker(old);
  await inWorker('reidm.ping().then(i => !!i)');
}

/** H2: the extension is reloaded, as an update does, while a tab stays open. Its old script is
 *  still in that tab, and must not swallow the click. */
async function leftOverTabChecks() {
  const somebodyHas = async () => {
    const has = await waitFor('after.zip somewhere', async () => itemFor(await reidmItems(), '/files/after.zip') || browserFiles().includes('after.zip') || null, 10000);
    await deleteItem(itemFor(await reidmItems(), '/files/after.zip'));
    await forgetBrowserDownloads(['after']);
    return !!has;
  };
  // A script that has looked at a click before keeps what it needs to take the next one.
  await click('#here');
  await reloadExtension();
  await click('#after');
  check('a tab open since before an update: a file link still downloads', await somebodyHas());

  // The same while a click is waiting for its answer: the dialog goes, and the click comes back.
  await openPage(`${onRoot()}/safety`);
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  await click('#after');
  const d = await dialog();
  if (d) await dialogShowing(d, /after\.zip/);
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false }).then(() => true)');
  await reloadExtension();
  check('the extension reloaded while the dialog asks: the click still downloads', !!d && (await somebodyHas()));
}

/** M3: a page's own manifests, made to keep the worker busy. While it is, no download anywhere is
 *  answered. The page asks another site without CORS, so that its own hook can't read them. */
async function hostileManifestChecks() {
  await openPage(`${onRoot()}/safety`);
  for (const p of Object.keys(EVIL)) {
    const from = log.length;
    await evalPage(`fetch('${OTHER}${p}', { mode: 'no-cors' }).then(() => 1)`);
    await waitFor('the worker to fetch it', async () => notThePage(from, p).length || null, 5000);
    await sleep(300);
    const at = Date.now();
    const answered = await Promise.race([inWorker('1').catch(() => 0), sleep(4000).then(() => 0)]);
    check(`${p}: a manifest made to hang the worker doesn’t`, answered === 1 && Date.now() - at < 2000, `${Date.now() - at} ms`);
  }
  await evalPage(`(() => { const c = new AbortController(); return fetch('${OTHER}/endless.m3u8', { mode: 'no-cors', signal: c.signal }).then(() => (setTimeout(() => c.abort(), 500), 1)); })()`);
  await waitFor('the worker to give up on it', async () => endless.closed || null, 20000);
  check('a manifest that never ends is given up', endless.opened === 1 && endless.closed === 1 && endless.bytes < 16 << 20, JSON.stringify(endless));
}

async function main() {
  await new Promise((r) => site.listen(SITE_PORT, '127.0.0.1', r));
  await startDaemon();
  await launchChrome();
  const sw = await attachWorker();
  check('the extension service worker runs', !!sw, sw || 'no worker');
  check('the extension has the fixed ID', !!sw && sw.includes(EXT_ID));
  // Let the worker publish reIDM's status for the content scripts.
  await inWorker('reidm.ping().then(i => !!i)');
  // The service counts a check-in only from the extension itself (not a web page pinging it), by
  // what Chrome says about where the request came from: make sure the real extension still counts.
  const want = JSON.parse(fs.readFileSync(path.join(ROOT, 'extension', 'manifest.json'), 'utf8')).version;
  const seen = await waitFor('the service to see the extension', async () => {
    const r = await fetch(`${API}/api/status`, { headers: { 'X-Reidm-Token': token() } });
    const ext = (await r.json()).extension;
    return ext?.version === want ? ext : null;
  }, 10000);
  check('the service reports the extension as connected', !!seen, seen ? `version ${seen.version}` : `expected ${want}`);
  if (process.env.REIDM_ONLY_GRABBER) return grabberChecks();
  if (process.env.REIDM_ONLY_SAFETY) return safetyChecks();
  if (process.env.REIDM_ONLY_VIDEO) return videoChecks();
  if (process.env.REIDM_ONLY_LINKS) return linkChecks();

  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // 1. a file link, taken on click — after the dialog
  await click('#file');
  const dlg = await dialog();
  check('file link: the "Download file info" dialog opens', !!dlg);
  if (dlg) {
    const shown = await waitFor('the size in the dialog', async () => {
      const v = await dlg.run(`({ name: document.getElementById('name').value, size: document.getElementById('size').textContent })`);
      return v && !/checking/.test(v.size) ? v : null;
    });
    check('file link: the dialog shows the name and the size', shown && shown.name === 'app.zip' && shown.size === '3.00 MB', JSON.stringify(shown));
    if (process.env.REIDM_SHOT_DIR) {
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' }, dlg.session);
      fs.writeFileSync(path.join(process.env.REIDM_SHOT_DIR, 'download-dialog.png'), Buffer.from(data, 'base64'));
    }
    await press(dlg, 'start');
  }
  let it = await waitFor('app.zip in reIDM', async () => itemFor(await reidmItems(), '/files/app.zip'));
  check('file link: reIDM has it', !!it);
  it = await waitFor('app.zip done', async () => {
    const i = itemFor(await reidmItems(), '/files/app.zip');
    return i && i.status.state === 'Done' && i;
  });
  check('file link: download completes', !!it, it ? '' : JSON.stringify(itemFor(await reidmItems(), '/files/app.zip')?.status));
  check('file link: the browser never requested it', !browserRequested('/files/app.zip'));
  const shown = await inWorker('chrome.notifications.getAll().then(n => Object.keys(n))');
  check('file link: a notification says reIDM is downloading it', shown.some((k) => k.startsWith('reidm-')), JSON.stringify(shown));
  if (it) check('file link: bytes are right', Buffer.compare(fs.readFileSync(it.path), FILES['/files/app.zip']) === 0);

  // 1b. Cancel, for a download the browser started (known only from its headers)
  await click('#cancelled');
  const cdlg = await dialog();
  check('Cancel: the dialog opens for a download the browser started', !!cdlg);
  if (cdlg) await press(cdlg, 'cancel');
  await sleep(2500);
  check('Cancel: reIDM did not take it', !itemFor(await reidmItems(), '/dl/cancelled'));
  const none = async () => !(await inWorker('chrome.downloads.search({}).then(d => d.length)')) && !browserFiles().some((f) => f.startsWith('cancelled'));
  // A busy machine takes its time over it; what is left is said, in case it stays.
  const gone = await waitFor("the browser's own download to go", none, 20000);
  check('Cancel: the browser kept no download either', !!gone, gone ? '' : `${JSON.stringify(await inWorker('chrome.downloads.search({})'))}; files: ${browserFiles()}`);
  await dialogChecks();
  // The rest of the checks are about the hand-off itself: no dialog.
  await inWorker('chrome.storage.sync.set({ askBeforeDownload: false })');
  await sleep(300);
  await quietChecks();

  // 2. downloads only recognisable from their headers: taken from the browser
  for (const [sel, p] of [['#report', '/dl/report'], ['#tiny', '/dl/tiny']]) {
    await click(sel);
    for (const ms of [150, 400, 900]) {
      await sleep(ms === 150 ? 150 : ms - 150);
      shot(`${p.split('/').pop()}-${ms}ms`);
    }
    const got = await waitFor(`${p} done`, async () => {
      const i = itemFor(await reidmItems(), p);
      return i && i.status.state === 'Done' && i;
    });
    check(`${p}: reIDM downloaded it`, !!got);
    if (got) check(`${p}: bytes are right`, Buffer.compare(fs.readFileSync(got.path), FILES[p]) === 0);
    check(`${p}: the browser did start it (it is a header-only download)`, browserRequested(p));
  }
  await sleep(1500);
  const kept = await inWorker('chrome.downloads.search({}).then(d => d.map(x => x.url + " " + x.state))');
  check('the browser kept no download entries', kept.length === 0, kept.join(', '));
  check('the browser wrote no files', browserFiles().length === 0, browserFiles().join(', '));
  // With "Ask where to save each file" on, the checks below would stop at the browser's own
  // Save dialog; the point of that run is only that captured downloads never open one.
  if (process.env.REIDM_PROMPT) return;

  // 3. cookies
  await click('#private');
  const priv = await waitFor('secret done', async () => {
    const i = itemFor(await reidmItems(), '/private/secret.bin');
    return i && i.status.state === 'Done' && i;
  });
  check('cookies reach reIDM: the login-only file downloaded', !!priv);

  // 4. a POST stays with the browser
  await click('#post');
  const csv = await waitFor('export.csv in the browser folder', async () => browserFiles().find((f) => f.startsWith('export')));
  check('POST download: the browser kept it', !!csv);
  check('POST download: reIDM did not take it', !itemFor(await reidmItems(), '/post/export'));
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // 5. Alt+click
  await click('#alt', 1);
  await sleep(1200);
  shot('alt-click-browser-download');
  const altFile = await waitFor('alt.zip in the browser folder', async () => browserFiles().find((f) => f.startsWith('alt')));
  check('Alt+click: the browser downloaded it', !!altFile);
  check('Alt+click: reIDM did not take it', !itemFor(await reidmItems(), '/files/alt.zip'));

  // 6. a "file" link that is a web page
  await click('#fake');
  const opened = await waitFor('the browser opened the page', async () => (await evalPage('location.pathname')) === '/files/fake.zip');
  check('page posing as a file: the browser opened it', !!opened);
  check('page posing as a file: reIDM did not save it', !itemFor(await reidmItems(), '/files/fake.zip'));
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // 10. a magnet link: a torrent for reIDM (kept off the network: no DHT)
  await fetch(`${API}/api/settings`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: JSON.stringify({ torrent_dht: false, torrent_port: 0 }) });
  await click('#magnet');
  const tor = await waitFor('the torrent in reIDM', async () => (await reidmItems()).find((i) => i.request.url.startsWith('magnet:')));
  check('magnet link: reIDM has it as a torrent', !!(tor && tor.request.torrent));
  check('magnet link: named after the link', !!tor && /Test Torrent\.bin$/.test(tor.path), tor && tor.path);
  check('magnet link: the page stayed where it was', (await evalPage('location.pathname')) === '/');
  if (tor) await fetch(`${API}/api/downloads/${tor.id}`, { method: 'DELETE', headers: { 'X-Reidm-Token': token() } });

  // Options › "Take magnet links" off: a magnet link is left to whatever program has them.
  await inWorker('chrome.storage.sync.set({ captureMagnets: false }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  const magnets = async () => (await reidmItems()).filter((i) => i.request.url.startsWith('magnet:')).length;
  const magnetsBefore = await magnets();
  await click('#magnet');
  await sleep(1500);
  check('magnets off: reIDM did not take the magnet link', (await magnets()) === magnetsBefore);
  await inWorker('chrome.storage.sync.set({ captureMagnets: true }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)');
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // Torrents switched off in reIDM: what it wouldn't take isn't taken from the browser.
  const torrents = async (on) => {
    await fetch(`${API}/api/settings`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: JSON.stringify({ torrents: on }) });
    await inWorker('reidm.ping().then(() => new Promise((r) => setTimeout(r, 300))).then(() => true)');
  };
  // Asked after the extension's own listener; the click then ends here, as no program takes it.
  const magnetLeft = async () => {
    await evalPage(`(window.addEventListener('click', (e) => { window.left = !e.defaultPrevented; e.preventDefault(); }, { once: true }), true)`);
    await click('#magnet');
    await sleep(500);
    return evalPage('window.left');
  };
  await torrents(false);
  check('torrents off in reIDM: a click on a magnet link is the browser’s', (await magnetLeft()) === true);
  await click('#torrentfile');
  const torrentFile = await waitFor('some.torrent in the browser folder', async () => browserFiles().find((f) => f.startsWith('some') && f.endsWith('.torrent')));
  check('torrents off in reIDM: the browser downloads a .torrent file', !!torrentFile);
  check('torrents off in reIDM: it has neither', (await magnets()) === magnetsBefore && !itemFor(await reidmItems(), '/files/some.torrent'));
  await torrents(true);
  check('torrents on again: the magnet link is taken', (await magnetLeft()) === false);
  for (const i of (await reidmItems()).filter((i) => i.request.url.startsWith('magnet:'))) await fetch(`${API}/api/downloads/${i.id}`, { method: 'DELETE', headers: { 'X-Reidm-Token': token() } });
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // The popup's "Pause here until the browser closes": the site's downloads stay with the
  // browser, from session storage, which the browser empties when it closes.
  await inWorker("chrome.storage.session.set({ pausedSites: ['127.0.0.1'] }).then(() => new Promise(r => setTimeout(r, 300))).then(() => true)");
  await click('#paused');
  const pausedFile = await waitFor('paused.zip in the browser folder', async () => browserFiles().find((f) => f.startsWith('paused')));
  check('site paused: the browser downloaded it', !!pausedFile);
  check('site paused: reIDM did not take it', !itemFor(await reidmItems(), '/files/paused.zip'));
  await inWorker("chrome.storage.session.remove('pausedSites').then(() => new Promise(r => setTimeout(r, 300))).then(() => true)");
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  await requestIdChecks();
  await mediaChecks();
  await videoButtonChecks();
  await safetyChecks();
  await videoChecks();
  await linkChecks();
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // 7. reIDM stopped; the native host starts it
  const hostDir = WIN ? WORK : path.join(PROFILE, 'NativeMessagingHosts');
  const hostFile = path.join(hostDir, 'com.zektopic.reidm.json');
  fs.mkdirSync(hostDir, { recursive: true });
  fs.writeFileSync(
    hostFile,
    JSON.stringify({ name: 'com.zektopic.reidm', description: 'test', type: 'stdio', path: path.join(BIN, `reidm-host${EXE}`), allowed_origins: [`chrome-extension://${EXT_ID}/`] }),
  );
  if (WIN) spawnSync('reg', ['add', HOST_KEY, '/ve', '/t', 'REG_SZ', '/d', hostFile, '/f']);
  // Quit with "Not until I open it": the browser doesn't start it again; its user does.
  await fetch(`${API}/api/shutdown`, { method: 'POST', headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' }, body: '{"until_opened": true}' });
  await stopDaemon();
  await openPage(`${onRoot()}/links`);
  await click('#scripted');
  check('quit until opened: the browser keeps a download', !!(await browserHas('next.bin', FILES['/dl/next'], 15000)) && !(await portOpen(61002)));
  const pop = await extensionPage('popup.html');
  await pop.run(`document.getElementById('start').click(); true`);
  check('quit until opened: the popup’s Start reIDM opens it', !!(await waitFor('reIDM', async () => (await portOpen(61002)) && !fs.existsSync(path.join(DATA, 'not-until-opened')))));
  await pop.close();
  await forgetBrowserDownloads(['next']);
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  await stopDaemon();
  await inWorker('reidm.ping().then(i => !!i)');
  await click('#launched');
  const launched = await waitFor('launched done', async () => {
    try {
      const i = itemFor(await reidmItems(), '/dl/launched');
      return i && i.status.state === 'Done' && i;
    } catch {
      return null;
    }
  }, 30000);
  check('reIDM not running: the extension started it and it took the download', !!launched);
  check('reIDM not running: the browser kept nothing', !browserFiles().some((f) => f.startsWith('launched')), browserFiles().join(', '));

  // the in-browser resource grabber
  await grabberChecks();
  await openPage(`http://127.0.0.1:${SITE_PORT}/`);

  // 8. reIDM stopped and no host: the browser keeps the download
  fs.rmSync(hostFile);
  unregisterHost();
  await stopDaemon();
  await inWorker('reidm.ping().then(i => !!i)');
  await click('#fallback');
  const fb = await waitFor('fallback in the browser folder', async () => browserFiles().find((f) => f.startsWith('fallback') && !f.endsWith('.crdownload')), 30000);
  check('reIDM unavailable: the browser downloaded it itself', !!fb);
  if (fb) check('reIDM unavailable: the browser’s file is intact', Buffer.compare(fs.readFileSync(path.join(BROWSER_DL, fb)), FILES['/dl/fallback']) === 0);
}

function unregisterHost() {
  if (WIN) spawnSync('reg', ['delete', HOST_KEY, '/f'], { stdio: 'ignore' });
}
/** Put back the registrations the test's service replaced. */
function restoreRegistry() {
  for (const [key, value] of savedReg) {
    if (value) spawnSync('reg', ['add', key, '/ve', '/t', 'REG_SZ', '/d', value, '/f'], { stdio: 'ignore' });
    else spawnSync('reg', ['delete', key, '/f'], { stdio: 'ignore' });
  }
}

// Never test against somebody else's reIDM: a service already on these ports would answer for
// ours, and the run would prove nothing. Checked before anything is started, because the clean-up
// below stops whatever holds the ports.
for (const port of [61001, 61002]) {
  if (await portOpen(port)) {
    console.error(`port ${port} is already in use: stop the running reIDM (or another test) first`);
    fs.rmSync(WORK, { recursive: true, force: true });
    process.exit(2);
  }
}
let failed = false;
try {
  await main();
} catch (e) {
  console.error(e);
  failed = true;
} finally {
  try {
    await cdp?.send('Browser.close');
  } catch {
    /* already gone */
  }
  chrome?.kill('SIGTERM');
  await stopDaemon();
  restoreRegistry();
  site.close();
}
const bad = results.filter((r) => !r.ok);
console.log(`\n${results.length - bad.length}/${results.length} checks passed`);
if (!process.env.KEEP) fs.rmSync(WORK, { recursive: true, force: true });
else console.log(`kept ${WORK}`);
process.exit(failed || bad.length ? 1 : 0);
