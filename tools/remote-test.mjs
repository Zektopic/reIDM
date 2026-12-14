#!/usr/bin/env node
// End-to-end test of remote control's page in a real Chromium, as a phone uses it: a throw-away
// reIDM service set up from its environment (REIDM_REMOTE*, as on a server; API on 61952, remote
// control on 61980) and a local site.
//
//   1. signed out, the page is the sign-in form; a wrong password says so;
//   2. the right password opens the list;
//   3. a link pasted into the page downloads, byte for byte, and the page shows it done;
//   4. a page of another site, open in the same browser, can't add a download with the session;
//   5. Sign out returns to the sign-in form.
//
// Usage: cargo build -p reidm && xvfb-run -a node tools/remote-test.mjs
// Linux and macOS. KEEP=1 keeps the work folder. Exits non-zero if any check fails.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const BIN = path.join(ROOT, 'target/debug');
const UI_PORT = 61952, REMOTE_PORT = 61980, SITE_PORT = 18995, EVIL_PORT = 18996, CDP_PORT = 9633;
const PASSWORD = 'correct horse battery';
const REMOTE = `http://127.0.0.1:${REMOTE_PORT}`;
function playwrightChromium() {
  const root = path.join(os.homedir(), '.cache/ms-playwright');
  const builds = (fs.existsSync(root) ? fs.readdirSync(root) : []).filter((d) => /^chromium-\d+$/.test(d)).sort((a, b) => Number(b.split('-')[1]) - Number(a.split('-')[1]));
  for (const b of builds) for (const exe of [path.join(root, b, 'chrome-linux64', 'chrome'), path.join(root, b, 'chrome-linux', 'chrome')]) if (fs.existsSync(exe)) return exe;
  return null;
}
const CHROME = process.env.CHROME_PATH || playwrightChromium();
const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-remote-'));
const DATA = path.join(WORK, 'data'), DL = path.join(WORK, 'dl');
fs.mkdirSync(DATA, { recursive: true });
fs.mkdirSync(DL, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
const check = (name, ok, detail = '') => (results.push({ ok: !!ok }), console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`));
async function waitFor(f, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f().catch(() => null);
    if (v) return v;
    if (Date.now() > end) return null;
    await sleep(200);
  }
}
const portOpen = (port) => new Promise((resolve) => {
  const c = net.connect({ host: '127.0.0.1', port }, () => (c.destroy(), resolve(true)));
  c.on('error', () => resolve(false));
});

const FILE = Buffer.from(Array.from({ length: 400_000 }, (_, i) => (i * 3) % 251));
const site = http.createServer((req, res) => {
  if (req.url !== '/phone.bin') return res.writeHead(404), res.end();
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  const a = m ? Number(m[1]) : 0, b = m && m[2] ? Math.min(Number(m[2]), FILE.length - 1) : FILE.length - 1;
  const h = { 'Accept-Ranges': 'bytes', ETag: '"v"', 'Content-Length': b - a + 1 };
  res.writeHead(m ? 206 : 200, m ? { ...h, 'Content-Range': `bytes ${a}-${b}/${FILE.length}` } : h);
  res.end(FILE.subarray(a, b + 1));
});
// Another site, open in the same browser: it tries to add a download with the phone's session.
const evil = http.createServer((req, res) => {
  res.writeHead(200, { 'Content-Type': 'text/html' });
  res.end(`<!doctype html><form id="f" method="post" action="${REMOTE}/api/downloads" enctype="text/plain"><input name='{"url":"http://127.0.0.1:${SITE_PORT}/evil.bin","x":"' value='"}'></form>
<script>fetch("${REMOTE}/api/downloads",{method:"POST",credentials:"include",mode:"no-cors",headers:{"Content-Type":"text/plain"},body:JSON.stringify({url:"http://127.0.0.1:${SITE_PORT}/evil2.bin"})});document.getElementById("f").submit();</script>`);
});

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

let daemon, chrome;
try {
  await new Promise((r) => site.listen(SITE_PORT, '127.0.0.1', r));
  await new Promise((r) => evil.listen(EVIL_PORT, '127.0.0.1', r));
  if (!CHROME) throw new Error('no Chromium (npx playwright install chromium)');
  for (const p of [UI_PORT, REMOTE_PORT]) if (await portOpen(p)) throw new Error(`port ${p} is taken`);
  const env = { ...process.env, REIDM_DATA_DIR: DATA, REIDM_UI_PORT: String(UI_PORT), REIDM_REMOTE: 'on', REIDM_REMOTE_PORT: String(REMOTE_PORT), REIDM_REMOTE_PASSWORD: PASSWORD, RUST_LOG: 'reidm=info' };
  daemon = spawn(path.join(BIN, 'reidm'), ['daemon', '--dir', DL], { env, stdio: ['ignore', 'ignore', fs.openSync(path.join(WORK, 'daemon.log'), 'a')] });
  check('the service set up from its environment answers remote control', await waitFor(() => portOpen(REMOTE_PORT)));

  const profile = path.join(WORK, 'profile');
  fs.mkdirSync(profile);
  chrome = spawn(CHROME, [`--user-data-dir=${profile}`, `--remote-debugging-port=${CDP_PORT}`, '--no-first-run', '--no-default-browser-check', '--password-store=basic', 'about:blank'], { stdio: 'ignore' });
  const v = await waitFor(async () => (await fetch(`http://127.0.0.1:${CDP_PORT}/json/version`)).json());
  const ws = new WebSocket(v.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  const cdp = new Cdp(ws);
  const { targetId } = await cdp.send('Target.createTarget', { url: `${REMOTE}/` });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  const run = async (expression) => (await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId)).result.value;
  const text = () => run('document.body ? document.body.innerText : ""');
  const signIn = (pw) => run(`(() => { const i = document.querySelector('input[type=password]'); i.value = ${JSON.stringify(pw)}; i.form.submit(); return true; })()`);

  check('signed out, the page is the sign-in form', await waitFor(async () => (await run(`!!document.querySelector('input[type=password]')`)) || null));
  await signIn('wrong password');
  check('a wrong password says so', await waitFor(async () => /not the password/.test(await text()) || null), (await text()).slice(0, 80));
  await signIn(PASSWORD);
  check('the right password opens the list', await waitFor(async () => /Nothing here yet|active ·/.test(await text()) || null));

  await run(`(() => { document.getElementById('u').value = 'http://127.0.0.1:${SITE_PORT}/phone.bin'; document.getElementById('f').requestSubmit(); return true; })()`);
  const shown = await waitFor(async () => {
    const t = await text();
    return /phone\.bin/.test(t) && /Done/.test(t) ? t : null;
  }, 20000);
  check('a link pasted into the page downloads, and the page shows it done', !!shown);
  const got = fs.readdirSync(DL, { recursive: true }).find((f) => String(f).endsWith('phone.bin'));
  check('… byte for byte', got && Buffer.compare(fs.readFileSync(path.join(DL, String(got))), FILE) === 0);

  // Another site, in the same browser, with the session cookie there.
  const evilTab = await cdp.send('Target.createTarget', { url: `http://127.0.0.1:${EVIL_PORT}/` });
  await sleep(3000);
  await cdp.send('Target.closeTarget', { targetId: evilTab.targetId }).catch(() => {});
  await sleep(500);
  const listing = await run(`fetch('/api/downloads',{headers:{'X-Reidm-Remote':'1'}}).then(r => r.json())`);
  check("another site can't add a download with the session", Array.isArray(listing) && listing.length === 1, JSON.stringify(listing.map((i) => i.request.url)));

  await run(`document.querySelector('form[action="/logout"]').submit(), true`);
  check('Sign out returns to the sign-in form', await waitFor(async () => (await run(`!!document.querySelector('input[type=password]')`)) || null));
} catch (e) {
  check('ran to the end', false, e.stack || String(e));
} finally {
  if (chrome) chrome.kill('SIGKILL');
  if (daemon) daemon.kill('SIGTERM');
  site.close();
  evil.close();
  await sleep(500);
  if (!process.env.KEEP) fs.rmSync(WORK, { recursive: true, force: true });
}
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
