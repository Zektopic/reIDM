#!/usr/bin/env node
// End-to-end test of reIDM answering aria2's JSON-RPC and Click'n'Load, against a throw-away
// reIDM service (API on 61802, aria2 on 16800, Click'n'Load on 19666) and a local site.
//
//   aria2, as AriaNg and aria2 add-ons talk to it (WebSocket and HTTP):
//     1. `reidm aria2 on` turns it on and prints the address and secret;
//     2. getVersion, getGlobalOption, a wrong secret refused;
//     3. addUri with a Cookie header: onDownloadStart and onDownloadComplete arrive, tellStopped
//        reports it complete, and the file is byte for byte the server's, fetched with the cookie;
//     4. addUri with pause=true waits (tellWaiting), unpause finishes it, remove takes it off the
//        list and keeps the file, purgeDownloadResult clears what is finished;
//     5. system.multicall, a batch, the GET form;
//     6. (--ariang <folder with AriaNg's index.html>) the real AriaNg in Chromium, set up through
//        its own address, lists reIDM's downloads and adds one through its command URL.
//   Click'n'Load, from a real web page in Chromium (needs a display: xvfb-run):
//     7. the page finds a download manager (`jdcheck.js`) and posts its links encrypted
//        (`addcrypted2`) and plain (`add`); they wait in Links from the browser, nothing is
//        downloaded; picked, they download;
//     8. `reidm click-n-load off` closes the port.
//
// Usage:
//   cargo build -p reidm
//   xvfb-run -a node tools/aria2-cnl-test.mjs [--ariang <dir>]
// Linux and macOS. KEEP=1 keeps the work folder. Exits non-zero if any check fails.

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
const BIN = path.resolve(args.bin || path.join(ROOT, 'target/debug'));
const UI_PORT = 61802;
const ARIA2_PORT = 16800;
const CNL_PORT = 19666;
const SITE_PORT = 18981;
const CDP_PORT = 9533;
const API = `http://127.0.0.1:${UI_PORT}`;
const SITE = `http://127.0.0.1:${SITE_PORT}`;
const RPC = `http://127.0.0.1:${ARIA2_PORT}/jsonrpc`;

function playwrightChromium() {
  const root = path.join(os.homedir(), '.cache/ms-playwright');
  const builds = (fs.existsSync(root) ? fs.readdirSync(root) : []).filter((d) => /^chromium-\d+$/.test(d)).sort((a, b) => Number(b.split('-')[1]) - Number(a.split('-')[1]));
  for (const b of builds) for (const exe of [path.join(root, b, 'chrome-linux64', 'chrome'), path.join(root, b, 'chrome-linux', 'chrome')]) if (fs.existsSync(exe)) return exe;
  return null;
}
const CHROME = args.chrome || process.env.CHROME_PATH || playwrightChromium();

const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-aria2-'));
const DATA = path.join(WORK, 'data');
const DL = path.join(WORK, 'dl');
fs.mkdirSync(DATA, { recursive: true });
fs.mkdirSync(DL, { recursive: true });
const env = { ...process.env, REIDM_DATA_DIR: DATA, REIDM_UI_PORT: String(UI_PORT), REIDM_CNL_PORT: String(CNL_PORT), RUST_LOG: 'reidm=info' };

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
function check(name, ok, detail = '') {
  results.push({ name, ok: !!ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
}
async function waitFor(f, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f().catch(() => null);
    if (v) return v;
    if (Date.now() > end) return null;
    await sleep(200);
  }
}
const portOpen = (port) =>
  new Promise((resolve) => {
    const c = net.connect({ host: '127.0.0.1', port }, () => (c.destroy(), resolve(true)));
    c.on('error', () => resolve(false));
  });

// ── the site ────────────────────────────────────────────────────────────

const body = (n, seed) => Buffer.from(Array.from({ length: n }, (_, i) => (i * 13 + seed) % 251));
const FILES = {};
for (const [i, n] of ['ws.bin', 'later.bin', 'ariang.bin', 'cnl-a.bin', 'cnl-b.bin', 'plain.bin'].entries()) FILES[`/${n}`] = body(250_000 + i * 777, i);
const cookies = new Map();
const KEY = crypto.randomBytes(16);
function crypted(text) {
  const padded = Buffer.alloc(Math.ceil(Buffer.byteLength(text) / 16) * 16 || 16);
  padded.write(text);
  const c = crypto.createCipheriv('aes-128-cbc', KEY, KEY);
  c.setAutoPadding(false);
  return Buffer.concat([c.update(padded), c.final()]).toString('base64');
}
let ariangDir = args.ariang ? path.resolve(args.ariang) : null;
const site = http.createServer((req, res) => {
  const u = new URL(req.url, SITE);
  if (u.pathname === '/cnl.html') {
    // As link sites do: look for a download manager, then post the links when it answers.
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end(`<!doctype html><title>Links</title>
<script>var jdownloader = false;</script>
<script src="http://127.0.0.1:${CNL_PORT}/jdcheck.js"></script>
<form id="enc" action="http://127.0.0.1:${CNL_PORT}/flash/addcrypted2" method="post" target="sink">
  <input type="hidden" name="passwords" value=""><input type="hidden" name="source" value="${SITE}/cnl.html">
  <input type="hidden" name="package" value="Test package">
  <input type="hidden" name="jk" value="function f(){ return '${KEY.toString('hex')}';}">
  <input type="hidden" name="crypted" value="${crypted(`${SITE}/cnl-a.bin\r\n${SITE}/cnl-b.bin`)}">
</form>
<form id="plain" action="http://127.0.0.1:${CNL_PORT}/flash/add" method="post" target="sink">
  <input type="hidden" name="urls" value="${SITE}/plain.bin">
  <input type="hidden" name="source" value="${SITE}/cnl.html">
</form>
<iframe name="sink"></iframe>
<p id="found"></p>
<script>document.getElementById('found').textContent = jdownloader ? 'found' : 'none';</script>`);
  }
  if (u.pathname === '/ariang/' && ariangDir) {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end(fs.readFileSync(path.join(ariangDir, 'index.html')));
  }
  const data = FILES[u.pathname];
  if (!data) {
    res.writeHead(404);
    return res.end();
  }
  cookies.set(u.pathname, req.headers.cookie || '');
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  const h = { 'Accept-Ranges': 'bytes', ETag: '"v"', 'Content-Type': 'application/octet-stream' };
  if (m) {
    const a = Number(m[1]);
    const b = m[2] ? Math.min(Number(m[2]), data.length - 1) : data.length - 1;
    res.writeHead(206, { ...h, 'Content-Range': `bytes ${a}-${b}/${data.length}`, 'Content-Length': b - a + 1 });
    return res.end(data.subarray(a, b + 1));
  }
  res.writeHead(200, { ...h, 'Content-Length': data.length });
  res.end(data);
});

// ── reIDM ───────────────────────────────────────────────────────────────

let daemon;
const reidm = (...a) => spawnSync(path.join(BIN, 'reidm'), a, { env, encoding: 'utf8' });
const token = () => fs.readFileSync(path.join(DATA, 'api-token'), 'utf8').trim();
const api = async (p, init = {}) => {
  const r = await fetch(`${API}${p}`, { ...init, headers: { 'X-Reidm-Token': token(), 'Content-Type': 'application/json' } });
  return r.status === 204 ? null : r.json();
};
const items = () => api('/api/downloads');
const itemFor = (list, p) => list.find((i) => i.request && i.request.url === `${SITE}${p}`);

let secret = '';
let rpcId = 0;
async function rpc(method, params = [], opts = {}) {
  const r = await fetch(RPC, { method: 'POST', headers: { 'Content-Type': 'application/json', ...(opts.headers || {}) }, body: JSON.stringify({ jsonrpc: '2.0', id: `t${++rpcId}`, method, params: opts.noToken ? params : [`token:${secret}`, ...params] }) });
  return r.json();
}

/** A WebSocket client as AriaNg is one: calls by id, notifications as they come. */
class Ws {
  constructor() {
    this.pending = new Map();
    this.notes = [];
  }
  async open() {
    this.ws = new WebSocket(`ws://127.0.0.1:${ARIA2_PORT}/jsonrpc`);
    await new Promise((resolve, reject) => ((this.ws.onopen = resolve), (this.ws.onerror = reject)));
    this.ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.method) this.notes.push(m);
      else if (this.pending.has(m.id)) this.pending.get(m.id)(m), this.pending.delete(m.id);
    };
  }
  call(method, params = []) {
    const id = `w${++rpcId}`;
    this.ws.send(JSON.stringify({ jsonrpc: '2.0', id, method, params: [`token:${secret}`, ...params] }));
    return new Promise((resolve) => this.pending.set(id, resolve));
  }
  saw(method, gid) {
    return this.notes.some((n) => n.method === method && n.params[0].gid === gid);
  }
}

// ── Chromium, for AriaNg and the Click'n'Load page ───────────────────────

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
        m.error ? reject(new Error(m.error.message)) : resolve(m.result);
      }
    };
  }
  send(method, params = {}, sessionId) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
}
let chrome;
let cdp;
async function launchChrome() {
  const profile = path.join(WORK, 'profile');
  fs.mkdirSync(profile, { recursive: true });
  chrome = spawn(CHROME, [`--user-data-dir=${profile}`, `--remote-debugging-port=${CDP_PORT}`, '--no-first-run', '--no-default-browser-check', '--password-store=basic', 'about:blank'], { stdio: 'ignore' });
  const v = await waitFor(async () => (await fetch(`http://127.0.0.1:${CDP_PORT}/json/version`)).json());
  const ws = new WebSocket(v.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  cdp = new Cdp(ws);
}
async function openPage(url) {
  const { targetId } = await cdp.send('Target.createTarget', { url });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  await sleep(2500);
  return {
    eval: async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value,
    go: (u) => cdp.send('Page.navigate', { url: u }, sessionId),
  };
}

// ── the checks ──────────────────────────────────────────────────────────

async function aria2Checks() {
  const on = reidm('aria2', 'on', '--port', String(ARIA2_PORT));
  secret = /secret:\s+(\S+)/.exec(on.stdout)?.[1] || '';
  check('aria2: `reidm aria2 on` turns it on and prints its address and secret', on.status === 0 && on.stdout.includes(RPC) && secret.length >= 16, on.stdout.trim().replace(/\n/g, ' | '));
  const v = await rpc('aria2.getVersion');
  check('aria2: getVersion answers', v.result && v.result.version && v.result.reidm, JSON.stringify(v.result));
  const bad = await rpc('aria2.getVersion', ['token:wrong'], { noToken: true });
  check('aria2: a wrong secret is refused', bad.error && bad.error.message === 'Unauthorized');
  const g = await rpc('aria2.getGlobalOption');
  check('aria2: getGlobalOption gives the download folder', g.result && g.result.dir === DL, g.result && g.result.dir);

  const ws = new Ws();
  await ws.open();
  const add = await ws.call('aria2.addUri', [[`${SITE}/ws.bin`], { header: ['Cookie: session=c00kie'] }]);
  const gid = add.result;
  check('aria2: addUri over WebSocket gives a GID', /^[0-9a-f]{16}$/.test(gid || ''), JSON.stringify(add));
  const done = await waitFor(async () => {
    const s = (await ws.call('aria2.tellStatus', [gid, ['status', 'totalLength', 'completedLength', 'files']])).result;
    return s && s.status === 'complete' ? s : null;
  }, 20000);
  check('aria2: tellStatus reports it complete, every byte', done && done.totalLength === done.completedLength && Number(done.totalLength) === FILES['/ws.bin'].length);
  await sleep(1500);
  check('aria2: onDownloadStart and onDownloadComplete were sent', ws.saw('aria2.onDownloadStart', gid) && ws.saw('aria2.onDownloadComplete', gid), ws.notes.map((n) => n.method).join(', '));
  const file = done && done.files[0].path;
  check('aria2: the file is the server\'s, fetched with the cookie', file && Buffer.compare(fs.readFileSync(file), FILES['/ws.bin']) === 0 && cookies.get('/ws.bin') === 'session=c00kie', cookies.get('/ws.bin'));
  const stopped = await rpc('aria2.tellStopped', [0, 10, ['gid', 'status']]);
  check('aria2: tellStopped lists it', stopped.result.some((s) => s.gid === gid && s.status === 'complete'));

  const later = (await rpc('aria2.addUri', [[`${SITE}/later.bin`], { pause: 'true' }])).result;
  const waiting = await rpc('aria2.tellWaiting', [0, 10, ['gid', 'status']]);
  check('aria2: pause=true waits (Download Later)', waiting.result.some((s) => s.gid === later));
  await rpc('aria2.unpause', [later]);
  const fin = await waitFor(async () => ((await rpc('aria2.tellStatus', [later, ['status']])).result.status === 'complete' ? true : null), 20000);
  check('aria2: unpause finishes it', fin);
  const multi = await rpc('system.multicall', [[{ methodName: 'aria2.getGlobalStat', params: [`token:${secret}`] }, { methodName: 'aria2.tellActive', params: [`token:${secret}`] }]], { noToken: true });
  check('aria2: system.multicall answers each call', Array.isArray(multi.result) && multi.result[0][0].numStopped >= '2');
  const enc = Buffer.from(JSON.stringify([`token:${secret}`])).toString('base64');
  const get = await (await fetch(`${RPC}?method=aria2.getGlobalStat&id=g1&params=${encodeURIComponent(enc)}`)).json();
  check('aria2: the GET form answers', get.id === 'g1' && get.result);
  const laterFile = (await rpc('aria2.getFiles', [later])).result[0].path;
  await rpc('aria2.remove', [later]);
  const gone = (await rpc('aria2.tellStatus', [later])).error;
  check('aria2: remove takes it off the list and keeps the file', gone && fs.existsSync(laterFile));
  await rpc('aria2.purgeDownloadResult');
  check('aria2: purgeDownloadResult clears what is finished', (await rpc('aria2.tellStopped', [0, 10])).result.length === 0);
  ws.ws.close();
}

async function ariangChecks() {
  if (!ariangDir) return console.log('SKIP  AriaNg — pass --ariang <folder with its index.html>');
  // AriaNg in a tab is a web page: it needs *Let web pages use aria2 RPC*.
  await api('/api/settings', { method: 'POST', body: JSON.stringify({ aria2_web_pages: true }) });
  const sec = Buffer.from(secret).toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const page = await openPage(`${SITE}/ariang/#!/settings/rpc/set/ws/127.0.0.1/${ARIA2_PORT}/jsonrpc/${sec}`);
  await sleep(3000);
  const add = Buffer.from(`${SITE}/ariang.bin`).toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  await page.go(`${SITE}/ariang/#!/new/${add}`);
  const it = await waitFor(async () => itemFor(await items(), '/ariang.bin')?.status?.state === 'Done', 20000);
  check('AriaNg: its "new task" command adds a download reIDM finishes', it);
  await page.go(`${SITE}/ariang/#!/stopped`);
  const listed = await waitFor(async () => ((await page.eval(`document.body.innerText`)) || '').includes('ariang.bin'), 15000);
  check('AriaNg: its list of finished downloads shows reIDM\'s', listed);
  const connected = await page.eval(`document.body.innerText`);
  check('AriaNg: it calls itself connected', !/Disconnected|未连接/.test(connected || '') && /ariang\.bin/.test(connected || ''));
}

async function cnlChecks() {
  const on = reidm('click-n-load', 'on');
  check("Click'n'Load: `reidm click-n-load on` turns it on", on.status === 0 && on.stdout.includes(`on, port ${CNL_PORT}`), on.stdout.trim());
  const page = await openPage(`${SITE}/cnl.html`);
  check("Click'n'Load: the page finds a download manager (jdcheck.js)", (await page.eval(`document.getElementById('found').textContent`)) === 'found');
  await page.eval(`document.getElementById('enc').submit(), true`);
  await sleep(1500);
  await page.eval(`document.getElementById('plain').submit(), true`);
  const offers = await waitFor(async () => {
    const o = (await api('/api/offers')).offers.filter((x) => x.source === "Click'n'Load");
    return o.length >= 2 ? o : null;
  });
  check("Click'n'Load: encrypted and plain links wait in Links from the browser", offers && offers[0].items.length === 2 && offers[0].title === 'Test package', JSON.stringify(offers?.map((o) => o.items.map((i) => i.url))));
  const now = await items();
  check("Click'n'Load: … and nothing is downloaded before the user picks", !['/cnl-a.bin', '/cnl-b.bin', '/plain.bin'].some((p) => itemFor(now, p)));
  if (offers) for (const o of offers) await api(`/api/offers/${o.id}/take`, { method: 'POST', body: JSON.stringify({}) });
  const got = await waitFor(async () => {
    const l = await items();
    return ['/cnl-a.bin', '/cnl-b.bin', '/plain.bin'].every((p) => itemFor(l, p)?.status?.state === 'Done') ? l : null;
  }, 20000);
  check("Click'n'Load: picked, they download byte for byte", got && ['/cnl-a.bin', '/cnl-b.bin', '/plain.bin'].every((p) => Buffer.compare(fs.readFileSync(itemFor(got, p).path), FILES[p]) === 0));
  const off = reidm('click-n-load', 'off');
  check("Click'n'Load: `reidm click-n-load off` closes the port", off.status === 0 && !(await portOpen(CNL_PORT)), off.stdout.trim());
}

try {
  await new Promise((r) => site.listen(SITE_PORT, '127.0.0.1', r));
  for (const p of [UI_PORT, ARIA2_PORT, CNL_PORT]) if (await portOpen(p)) throw new Error(`port ${p} is taken`);
  daemon = spawn(path.join(BIN, 'reidm'), ['daemon', '--dir', DL], { env, stdio: ['ignore', 'ignore', fs.openSync(path.join(WORK, 'daemon.log'), 'a')] });
  if (!(await waitFor(async () => (await portOpen(UI_PORT)) && fs.existsSync(path.join(DATA, 'api-token'))))) throw new Error('reIDM did not start');
  await aria2Checks();
  if (CHROME) {
    await launchChrome();
    await ariangChecks();
    await cnlChecks();
  } else {
    console.log("SKIP  AriaNg and Click'n'Load — no Chromium (npx playwright install chromium)");
  }
} catch (e) {
  check('ran to the end', false, e.stack || String(e));
} finally {
  if (chrome) chrome.kill('SIGKILL');
  if (daemon) daemon.kill('SIGTERM');
  site.close();
  await sleep(500);
  if (!process.env.KEEP) fs.rmSync(WORK, { recursive: true, force: true });
  else console.log(`kept ${WORK}`);
}
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
