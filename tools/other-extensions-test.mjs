#!/usr/bin/env node
// End-to-end test of other download managers' browser extensions handing their downloads to
// reIDM, in a real Chromium, with no dependencies.
//
// Each extension is loaded unpacked into a fresh profile of its own (only one extension can
// take the browser's downloads at a time), reIDM's hosts are registered into that profile with
// `reidm install-host --dir`, and a throw-away reIDM service runs on its own port. Checks:
//
//   Prism (its published build: pass --prism <folder>, or PRISM_EXT)
//     1. its `hello` reaches reIDM: the window's *Browser:* line names Prism's extension;
//     2. a click on a file link is taken from the browser, with the page's cookie, and the
//        browser keeps nothing;
//     3. a page's links (`batch`) wait in *Links from the browser*, are not downloaded, and are
//        downloaded with their cookie once picked.
//   Mister Download Manager (--mister <extension folder>)
//     4. a click on a file link is taken from the browser, with its cookie;
//     5. a "file" link that is really a web page stays with the browser;
//     6. the right-click menu's links (`links`) wait to be picked from;
//     6b. the video button's quality menu: look-up, poll and pick, through a stand-in yt-dlp in
//        the service's tools folder (so it runs offline), and the chosen quality downloads.
//   Awesome Downloader (--awesome <extension folder>; its unpacked ID is found in the profile)
//     7. its "Download with Awesome Downloader" (the extension's own `enqueue`) reaches reIDM;
//     8. an ordinary click stays with the browser, as that extension intends.
//   Any
//     9. with reIDM stopped, the extension's first message starts it.
//
// Usage (needs a display; use xvfb-run on a headless machine):
//   cargo build -p reidm -p reidm-host
//   xvfb-run -a node tools/other-extensions-test.mjs --prism ~/prism/chromium \
//     --mister ~/misterdownloadmanager/extension --awesome ~/awesome-downloader/extension
//
// An extension left out is skipped, saying so. Linux and macOS (Windows registers hosts in the
// registry, which this test does not touch). KEEP=1 keeps the profiles and logs.
//
// Exits non-zero if any check fails.

import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => (a.startsWith('--') ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
if (process.platform === 'win32') {
  console.error('This test registers hosts in profile folders, which Windows does not read; run it on Linux or macOS.');
  process.exit(2);
}
function playwrightChromium() {
  const root = path.join(os.homedir(), '.cache/ms-playwright');
  const builds = (fs.existsSync(root) ? fs.readdirSync(root) : [])
    .filter((d) => /^chromium-\d+$/.test(d))
    .sort((a, b) => Number(b.split('-')[1]) - Number(a.split('-')[1]));
  for (const b of builds) {
    for (const exe of [path.join(root, b, 'chrome-linux64', 'chrome'), path.join(root, b, 'chrome-linux', 'chrome')]) if (fs.existsSync(exe)) return exe;
  }
  return null;
}
const CHROME = args.chrome || process.env.CHROME_PATH || playwrightChromium();
if (!CHROME) {
  console.error('No browser: pass --chrome PATH, set CHROME_PATH, or run `npx playwright install chromium`.');
  process.exit(2);
}
const BIN = path.resolve(args.bin || path.join(ROOT, 'target/debug'));
const EXTS = {
  prism: args.prism || process.env.PRISM_EXT,
  mister: args.mister || process.env.MISTER_EXT,
  awesome: args.awesome || process.env.AWESOME_EXT,
};
const UI_PORT = Number(args['ui-port'] || 61702);
const SITE_PORT = Number(args['site-port'] || 18971);
const CDP_PORT = Number(args['cdp-port'] || 9433);
const API = `http://127.0.0.1:${UI_PORT}`;
const SITE = `http://127.0.0.1:${SITE_PORT}`;

const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-other-ext-'));
const DATA = path.join(WORK, 'data');
const REIDM_DL = path.join(WORK, 'reidm-downloads');
fs.mkdirSync(DATA, { recursive: true });
fs.mkdirSync(REIDM_DL, { recursive: true });

// A stand-in yt-dlp, marked as just checked so nothing is fetched: it lists two heights for a
// look-up (`-J`), and for a download writes the file yt-dlp would and prints what reIDM reads.
const TOOLS = path.join(DATA, 'tools');
fs.mkdirSync(TOOLS, { recursive: true });
fs.writeFileSync(path.join(TOOLS, 'yt-dlp'), `#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/runs.txt"
case " $* " in *" -J "*) echo '{"title":"Stand-in video","formats":[{"format_id":"18","height":360,"vcodec":"avc1.42001E","filesize":1000},{"format_id":"22","height":720,"vcodec":"avc1.64001F","filesize":2000}]}'; exit 0 ;; esac
out=""; home=""; prev=""
for a in "$@"; do [ "$prev" = "-o" ] && out="$a"; [ "$prev" = "-P" ] && case "$a" in home:*) home="\${a#home:}" ;; esac; prev="$a"; done
[ -n "$home" ] && out="$home/$out"
file=$(printf '%s' "$out" | sed 's/%(ext)s/mp4/; s/%(title)\.150B/Stand-in video/; s/%(id)s/sv1/; s/%(height&{}p|audio)s/720p/')
mkdir -p "$(dirname "$file")"
echo "REIDM-NAME $file"; echo "REIDM-PROGRESS 5 5 NA NA 22"; printf 'video' > "$file"; echo "REIDM-FILE $file"
`, { mode: 0o755 });
fs.writeFileSync(path.join(TOOLS, 'yt-dlp.version'), 'test');
fs.writeFileSync(path.join(TOOLS, 'deno'), '#!/bin/sh\n', { mode: 0o755 });
fs.writeFileSync(path.join(TOOLS, 'deno.version'), 'test');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
function check(name, ok, detail = '') {
  results.push({ name, ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
}
function skip(name, why) {
  console.log(`SKIP  ${name} — ${why}`);
}
async function waitFor(what, f, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f().catch(() => null);
    if (v) return v;
    if (Date.now() > end) return null;
    await sleep(200);
  }
}

// ── the test site ───────────────────────────────────────────────────────

const body = (n, seed) => Buffer.from(Array.from({ length: n }, (_, i) => (i * 7 + seed) % 251));
const FILES = {};
for (const [i, name] of ['prism.zip', 'mister.zip', 'awesome.zip', 'batch-a.zip', 'batch-b.zip', 'links-a.zip', 'plain.zip', 'started.zip'].entries()) FILES[`/${name}`] = body(300_000 + i * 1000, i);
const cookieSeen = new Map(); // path -> Cookie header of the last request for it
const site = http.createServer((req, res) => {
  const u = new URL(req.url, SITE);
  if (u.pathname === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html', 'Set-Cookie': 'session=s3cret; Path=/' });
    return res.end(`<!doctype html><title>Files</title>
      ${Object.keys(FILES).map((f) => `<p><a id="${f.slice(1).replace('.', '-')}" href="${f}">${f.slice(1)}</a></p>`).join('\n')}
      <p><a id="page-zip" href="/page.zip">a page named like a file</a></p>`);
  }
  if (u.pathname === '/page.zip') {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end('<!doctype html><title>Not a file</title><p>This is a page.');
  }
  const data = FILES[u.pathname];
  if (!data) {
    res.writeHead(404);
    return res.end();
  }
  cookieSeen.set(u.pathname, req.headers.cookie || '');
  const headers = { 'Accept-Ranges': 'bytes', ETag: '"v1"', 'Content-Type': 'application/zip' };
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

const env = { ...process.env, REIDM_DATA_DIR: DATA, REIDM_UI_PORT: String(UI_PORT), RUST_LOG: 'reidm=info,reidm_core=info' };
let daemon = null;
const portOpen = (port) =>
  new Promise((resolve) => {
    const c = net.connect({ host: '127.0.0.1', port }, () => (c.destroy(), resolve(true)));
    c.on('error', () => resolve(false));
  });
async function startDaemon() {
  daemon = spawn(path.join(BIN, 'reidm'), ['daemon', '--dir', REIDM_DL], { env, stdio: ['ignore', 'ignore', fs.openSync(path.join(WORK, 'daemon.log'), 'a')] });
  if (!(await waitFor('the service', () => portOpen(UI_PORT), 10000))) throw new Error('the reIDM service did not start');
  await waitFor('its token', async () => fs.existsSync(path.join(DATA, 'api-token')), 5000);
}
async function stopDaemon() {
  if (daemon) daemon.kill('SIGTERM');
  daemon = null;
  // One the native host started is not our child.
  for (let i = 0; i < 100 && (await portOpen(UI_PORT)); i++) {
    if (i === 30) spawnSync('fuser', ['-k', '-TERM', `${UI_PORT}/tcp`]);
    await sleep(100);
  }
}
const token = () => fs.readFileSync(path.join(DATA, 'api-token'), 'utf8').trim();
const api = async (p, init = {}) => {
  const r = await fetch(`${API}${p}`, { ...init, headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json', ...(init.headers || {}) } });
  return r.status === 204 ? null : r.json();
};
const items = () => api('/api/downloads');
const itemFor = (list, p) => list.find((i) => i.request && i.request.url.startsWith(SITE) && new URL(i.request.url).pathname === p);
// ── Chromium over CDP ───────────────────────────────────────────────────

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.id && this.pending.has(m.id)) {
        const { resolve, reject } = this.pending.get(m.id);
        this.pending.delete(m.id);
        if (m.error) reject(new Error(`${m.error.message} ${m.error.data || ''}`));
        else resolve(m.result);
      }
    };
  }
  static async connect(url) {
    const ws = new WebSocket(url);
    await new Promise((resolve, reject) => ((ws.onopen = resolve), (ws.onerror = reject)));
    return new Cdp(ws);
  }
  send(method, params = {}, sessionId) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => {
      const t = setTimeout(() => (this.pending.delete(id), reject(new Error(`no answer to ${method} in 30 s`))), 30000);
      this.pending.set(id, { resolve: (v) => (clearTimeout(t), resolve(v)), reject: (e) => (clearTimeout(t), reject(e)) });
    });
  }
}

/** The ID Chromium gives an unpacked extension without a key: the first 128 bits of the
 *  SHA-256 of its folder's path, written with the letters a to p. */
function unpackedId(dir) {
  const hex = crypto.createHash('sha256').update(fs.realpathSync(dir)).digest('hex').slice(0, 32);
  return [...hex].map((c) => String.fromCharCode(97 + parseInt(c, 16))).join('');
}
/** The ID an extension has: from its manifest's key, else from its folder. */
function extensionId(dir) {
  const m = JSON.parse(fs.readFileSync(path.join(dir, 'manifest.json'), 'utf8'));
  if (!m.key) return unpackedId(dir);
  const hex = crypto.createHash('sha256').update(Buffer.from(m.key, 'base64')).digest('hex').slice(0, 32);
  return [...hex].map((c) => String.fromCharCode(97 + parseInt(c, 16))).join('');
}

let browsers = 0;
class Browser {
  constructor(name, ext) {
    // Each its own debugging port: a browser slow to let go of one must not answer for the next.
    this.port = CDP_PORT + browsers++;
    this.name = name;
    this.ext = path.resolve(ext);
    this.id = extensionId(this.ext);
    this.profile = path.join(WORK, `profile-${name}`);
    this.downloads = path.join(WORK, `browser-downloads-${name}`);
  }
  async launch() {
    fs.mkdirSync(path.join(this.profile, 'Default'), { recursive: true });
    fs.mkdirSync(this.downloads, { recursive: true });
    fs.writeFileSync(
      path.join(this.profile, 'Default', 'Preferences'),
      JSON.stringify({ download: { default_directory: this.downloads, prompt_for_download: false, directory_upgrade: true }, savefile: { default_directory: this.downloads } }),
    );
    this.proc = spawn(
      CHROME,
      [
        `--user-data-dir=${this.profile}`,
        `--remote-debugging-port=${this.port}`,
        `--disable-extensions-except=${this.ext}`,
        `--load-extension=${this.ext}`,
        '--disable-features=DisableLoadExtensionCommandLineSwitch',
        '--no-first-run',
        '--no-default-browser-check',
        '--password-store=basic',
        'about:blank',
      ],
      { env, stdio: ['ignore', 'ignore', fs.openSync(path.join(WORK, `chrome-${this.name}.log`), 'a')] },
    );
    const version = await waitFor('the browser', async () => (await fetch(`http://127.0.0.1:${this.port}/json/version`)).json(), 15000);
    if (!version) throw new Error('Chromium did not start');
    this.cdp = await Cdp.connect(version.webSocketDebuggerUrl);
    this.version = version.Browser;
  }
  /** Register reIDM's hosts into this profile, as `reidm install-host --dir` does for any browser. */
  register() {
    fs.mkdirSync(path.join(this.profile, 'Default'), { recursive: true });
    const r = spawnSync(path.join(BIN, 'reidm'), ['install-host', '--dir', path.join(this.profile, 'NativeMessagingHosts')], { env, encoding: 'utf8' });
    if (r.status !== 0) throw new Error(`install-host failed: ${r.stderr}`);
    return r.stdout;
  }
  async worker() {
    for (let i = 0; i < 100; i++) {
      const { targetInfos } = await this.cdp.send('Target.getTargets');
      const sw = targetInfos.find((t) => t.type === 'service_worker' && t.url.startsWith(`chrome-extension://${this.id}/`));
      if (sw) {
        const { sessionId } = await this.cdp.send('Target.attachToTarget', { targetId: sw.targetId, flatten: true });
        return sessionId;
      }
      await sleep(100);
    }
    throw new Error(`${this.name}'s extension (${this.id}) has no service worker`);
  }
  /** Run `expression` in the extension's service worker: its own code, its own identity. */
  async inWorker(expression) {
    for (let attempt = 0; ; attempt++) {
      try {
        const s = await this.worker();
        const r = await this.cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, s);
        if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
        return r.result.value;
      } catch (e) {
        if (attempt >= 3) throw e;
        await sleep(500);
      }
    }
  }
  async open(url) {
    const { targetId } = await this.cdp.send('Target.createTarget', { url });
    const { sessionId } = await this.cdp.send('Target.attachToTarget', { targetId, flatten: true });
    this.page = sessionId;
    this.pageTarget = targetId;
    await this.cdp.send('Page.enable', {}, sessionId);
    await sleep(1500);
  }
  async evalPage(expression) {
    const r = await this.cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, this.page);
    return r.result.value;
  }
  /** A real, trusted click on the element. */
  async click(selector) {
    const box = await this.evalPage(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    if (!box) throw new Error(`no ${selector}`);
    for (const type of ['mousePressed', 'mouseReleased']) await this.cdp.send('Input.dispatchMouseEvent', { type, x: box.x, y: box.y, button: 'left', clickCount: 1 }, this.page);
  }
  /** What the browser itself saved. */
  saved() {
    return fs.readdirSync(this.downloads).filter((f) => !f.endsWith('.crdownload'));
  }
  async close() {
    try {
      await this.cdp.send('Browser.close');
    } catch {}
    await waitFor('the browser to close', async () => this.proc.exitCode !== null, 5000);
    if (this.proc.exitCode === null) this.proc.kill('SIGKILL');
  }
}

/** A click on `link` ends in reIDM with the page's cookie, and the browser keeps nothing. */
async function takenOnClick(b, label, link, file) {
  await b.click(link);
  const it = await waitFor(`${file} in reIDM`, async () => {
    const i = itemFor(await items(), file);
    return i && i.status && i.status.state === 'Done' ? i : null;
  }, 20000);
  check(`${label}: a click on a file link is downloaded by reIDM`, !!it, it ? `${it.downloaded} bytes` : 'reIDM never had it');
  check(`${label}: … with the page's cookie`, cookieSeen.get(file) === 'session=s3cret', `the server saw ${JSON.stringify(cookieSeen.get(file))}`);
  if (it) {
    const got = fs.readFileSync(it.path);
    check(`${label}: … byte for byte`, Buffer.compare(got, FILES[file]) === 0);
  }
  await sleep(1500);
  check(`${label}: … and the browser kept nothing`, !b.saved().includes(file.slice(1)), `browser folder: ${JSON.stringify(b.saved())}`);
}

/** A list of links waits for the user and is downloaded with its cookie once picked. */
async function offeredThenPicked(label, files, source) {
  const offer = await waitFor('the offered list', async () => {
    const o = (await api('/api/offers')).offers.find((x) => x.source === source);
    return o || null;
  }, 15000);
  check(`${label}: the links wait in Links from the browser`, !!offer, offer ? `${offer.items.length} links` : 'no list');
  if (!offer) return;
  const now = await items();
  check(`${label}: … and nothing is downloaded before the user picks`, files.every((f) => !itemFor(now, f)));
  const want = offer.items.map((x, i) => [x, i]).filter(([x]) => files.includes(new URL(x.url).pathname)).map(([, i]) => i);
  await api(`/api/offers/${offer.id}/take`, { method: 'POST', body: JSON.stringify({ indices: want }) });
  const done = await waitFor('the picked links', async () => {
    const l = await items();
    return files.every((f) => itemFor(l, f)?.status?.state === 'Done') ? l : null;
  }, 20000);
  check(`${label}: picked, they are downloaded with the page's cookie`, !!done && files.every((f) => cookieSeen.get(f) === 'session=s3cret'));
}

async function prismChecks() {
  const b = new Browser('prism', EXTS.prism);
  if (b.id !== 'mmcdeiglkbfbicdjboocmhehodogilfl') console.log(`note: Prism's extension has ID ${b.id}, not the store's`);
  // Its ID is fixed by its key, so reIDM is registered before the browser starts, as it would
  // be on a computer where reIDM was installed first.
  console.log(b.register().trim());
  await b.launch();
  console.log(`browser: ${b.version}; Prism's extension ${b.id}`);
  const st = await waitFor('the check-in', async () => {
    const s = await api('/api/status');
    return s.extension && /^Prism/.test(s.extension.version) ? s : null;
  });
  check("Prism: the extension's hello at start-up reaches reIDM, which names it", !!st, st ? `${st.extension.version} · ${st.extension.browser}` : '');
  await b.open(`${SITE}/`);
  await takenOnClick(b, 'Prism', '#prism-zip', '/prism.zip');
  const r = await b.inWorker(`chrome.runtime.sendNativeMessage('dev.prism.host', { id: 'test-batch', type: 'batch', pageUrl: '${SITE}/', title: 'Files', kind: 'links',
    items: [{ url: '${SITE}/batch-a.zip', kind: 'link', cookies: 'session=s3cret' }, { url: '${SITE}/batch-b.zip', kind: 'link', cookies: 'session=s3cret' }, { url: '${SITE}/about.html', kind: 'link' }] })`);
  check('Prism: a batch is accepted', r && r.ok && r.accepted && r.count === 3 && r.id === 'test-batch', JSON.stringify(r));
  await offeredThenPicked('Prism', ['/batch-a.zip', '/batch-b.zip'], 'Prism');
  await b.close();
}

async function misterChecks() {
  const b = new Browser('mister', EXTS.mister);
  console.log(b.register().trim());
  await b.launch();
  console.log(`browser: ${b.version}; Mister's extension ${b.id}`);
  const st = await waitFor('the check-in', async () => {
    const s = await api('/api/status');
    return s.extension && /^MDM/.test(s.extension.version) ? s : null;
  });
  check("Mister: the extension's hello at start-up reaches reIDM, which names it", !!st, st ? `${st.extension.version} · ${st.extension.browser}` : '');
  const rules = await b.inWorker(`chrome.runtime.sendNativeMessage('com.misterdownloadmanager.host', { rules: true, v: 'test' })`);
  check('Mister: its rules come from reIDM', rules && rules.ok && /ZIP/.test(rules.types) && rules.videoLookup === true, JSON.stringify(rules).slice(0, 120));
  await b.open(`${SITE}/`);
  await takenOnClick(b, 'Mister', '#mister-zip', '/mister.zip');
  await b.click('#page-zip');
  await sleep(4000);
  const pageItem = itemFor(await items(), '/page.zip');
  check('Mister: a "file" link that is a web page stays with the browser', !pageItem, pageItem ? 'reIDM took it' : '');
  const r = await b.inWorker(`chrome.runtime.sendNativeMessage('com.misterdownloadmanager.host', { links: ['${SITE}/links-a.zip', '${SITE}/about.html'], referrer: '${SITE}/', cookies: 'session=s3cret', v: 'test' })`);
  check("Mister: the menu's links are accepted", r && r.ok === true, JSON.stringify(r));
  await offeredThenPicked('Mister', ['/links-a.zip'], 'Mister Download Manager');
  // The video button's quality menu, as the extension asks for it.
  const MDM = 'com.misterdownloadmanager.host';
  const look = await b.inWorker(`chrome.runtime.sendNativeMessage('${MDM}', { videoLookup: { page: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ' }, v: 'test' })`);
  const token = look && look.lookup && look.lookup.token;
  check("Mister: the quality menu's look-up starts", look && look.ok && look.lookup.state === 'pending' && /^[0-9a-f]+$/.test(token || ''), JSON.stringify(look));
  const ready = await waitFor('the look-up', async () => {
    const p = await b.inWorker(`chrome.runtime.sendNativeMessage('${MDM}', { videoPoll: { token: '${token}' }, v: 'test' })`);
    return p && p.lookup && p.lookup.state === 'ready' ? p.lookup : null;
  }, 20000);
  check("Mister: polled, it offers the video's heights and its sound", ready && ready.title === 'Stand-in video' && ready.choices[0].height === 720 && ready.choices.some((c) => c.audio), JSON.stringify(ready && ready.choices.map((c) => c.label)));
  const picked = await b.inWorker(`chrome.runtime.sendNativeMessage('${MDM}', { videoPick: { token: '${token}', choice: 0 }, v: 'test' })`);
  check('Mister: picking a quality starts its download', picked && picked.lookup && picked.lookup.state === 'started', JSON.stringify(picked));
  const vid = await waitFor('the picked video', async () => (await items()).find((i) => i.request.url.includes('dQw4w9WgXcQ') && i.status.state === 'Done'), 20000);
  const runs = fs.existsSync(path.join(TOOLS, 'runs.txt')) ? fs.readFileSync(path.join(TOOLS, 'runs.txt'), 'utf8') : '';
  check('Mister: … in the chosen height', !!vid && /height<=720/.test(runs), vid ? vid.path : runs.split('\n').slice(-2).join(' | '));
  await b.close();
}

async function awesomeChecks() {
  const b = new Browser('awesome', EXTS.awesome);
  await b.launch();
  console.log(`browser: ${b.version}; Awesome Downloader's unpacked extension ${b.id}`);
  // Its ID depends on its folder: reIDM finds it in the profile, once the browser has
  // written it there.
  const found = await waitFor('the extension in the profile', async () => {
    for (const f of ['Secure Preferences', 'Preferences']) {
      const p = path.join(b.profile, 'Default', f);
      if (fs.existsSync(p) && fs.readFileSync(p, 'utf8').includes(b.id)) return true;
    }
    return null;
  }, 15000);
  const out = b.register();
  const manifest = JSON.parse(fs.readFileSync(path.join(b.profile, 'NativeMessagingHosts', 'com.awesome.downloader.json'), 'utf8'));
  check("Awesome: reIDM finds the unpacked extension's ID and admits it", !!found && manifest.allowed_origins.includes(`chrome-extension://${b.id}/`), out.trim());
  await b.open(`${SITE}/`);
  // The extension may not read tabs' addresses: the page just opened is the active one.
  const tab = await b.inWorker('chrome.tabs.query({ active: true, lastFocusedWindow: true }).then(t => t[0].id)');
  const r = await b.inWorker(`enqueue({ url: '${SITE}/awesome.zip', referer: '${SITE}/' }, ${tab})`);
  check('Awesome: "Download with Awesome Downloader" is answered by reIDM', r && r.ok && r.id, JSON.stringify(r));
  const it = await waitFor('awesome.zip', async () => itemFor(await items(), '/awesome.zip')?.status?.state === 'Done', 20000);
  check('Awesome: … and reIDM downloads it', !!it);
  await b.click('#plain-zip');
  await waitFor('the browser download', async () => b.saved().includes('plain.zip'), 10000);
  check('Awesome: an ordinary click stays with the browser, as that extension intends', b.saved().includes('plain.zip') && !itemFor(await items(), '/plain.zip'));
  // With reIDM stopped, the extension's message starts it.
  await stopDaemon();
  const r2 = await b.inWorker(`enqueue({ url: '${SITE}/started.zip', referer: '${SITE}/' }, ${tab})`).catch((e) => ({ error: String(e) }));
  const up = await portOpen(UI_PORT);
  check('Any: with reIDM stopped, an extension\'s download starts it', up && r2 && r2.ok, JSON.stringify(r2));
  if (up) await waitFor('started.zip', async () => itemFor(await items(), '/started.zip')?.status?.state === 'Done', 20000);
  await b.close();
}

async function main() {
  await new Promise((r) => site.listen(SITE_PORT, '127.0.0.1', r));
  if (await portOpen(UI_PORT)) throw new Error(`port ${UI_PORT} is taken; pass --ui-port`);
  await startDaemon();
  for (const [name, f] of [['prism', prismChecks], ['mister', misterChecks], ['awesome', awesomeChecks]]) {
    if (!EXTS[name]) {
      skip(name, `pass --${name} <extension folder>`);
      continue;
    }
    if (!(await portOpen(UI_PORT))) await startDaemon();
    try {
      await f();
    } catch (e) {
      check(`${name}: ran to the end`, false, e.stack || String(e));
    }
  }
}

try {
  await main();
} finally {
  await stopDaemon().catch(() => {});
  site.close();
  if (!process.env.KEEP) fs.rmSync(WORK, { recursive: true, force: true });
  else console.log(`kept ${WORK}`);
}
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
