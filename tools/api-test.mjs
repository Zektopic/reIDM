#!/usr/bin/env node
// Live permutations against a throw-away reIDM service: the API and CLI surfaces that the unit
// tests exercise one layer down, here through HTTP and the real binaries.
//
//   cargo build --release --locked -p reidm
//   node tools/api-test.mjs
//
// Own ports (61401/61402), site (61490), proxy (61491), data folder and HOME. Linux.

import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const BIN = process.env.REIDM_BIN || path.join(ROOT, 'target', 'release', 'reidm');
const UI = 61402;
const LOCAL = 61401;
const SITE = 61490;
const PROXY = 61491;
const MiB = 1024 * 1024;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const run = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-perms-'));
const home = path.join(run, 'home');
const data = path.join(run, 'data');
const dl = path.join(run, 'dl');
for (const d of [home, data, dl, path.join(home, '.config'), path.join(home, '.local/share')]) fs.mkdirSync(d, { recursive: true });

const F = Buffer.alloc(MiB / 2);
for (let i = 0; i < F.length; i++) F[i] = (i * 31 + 7) & 0xff;
const SLOW = Buffer.alloc(3 * MiB);
for (let i = 0; i < SLOW.length; i++) SLOW[i] = (i * 17 + 3) & 0xff;
const LONG = Buffer.concat([SLOW, SLOW, SLOW, SLOW]);
const GOOD = crypto.createHash('sha256').update(F).digest('hex');

function serve(buf, req, res, pace) {
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  const start = m ? Number(m[1]) : 0;
  const end = m && m[2] ? Math.min(Number(m[2]), buf.length - 1) : buf.length - 1;
  const head = { 'Content-Length': end - start + 1, 'Accept-Ranges': 'bytes' };
  if (m) head['Content-Range'] = `bytes ${start}-${end}/${buf.length}`;
  res.writeHead(m ? 206 : 200, head);
  res.on('error', () => {});
  if (!pace) { res.end(buf.subarray(start, end + 1)); return; }
  let at = start;
  const step = () => {
    if (res.destroyed || res.writableEnded) return;
    if (at > end) { res.end(); return; }
    const to = Math.min(at + 64 * 1024, end + 1);
    res.write(buf.subarray(at, to));
    at = to;
    setTimeout(step, 64);
  };
  step();
}

const site = http.createServer((req, res) => {
  const u = new URL(req.url, 'http://x');
  if (u.pathname === '/f.bin') return serve(F, req, res, false);
  if (u.pathname === '/slow.bin') return serve(SLOW, req, res, true);
  if (u.pathname === '/private.bin') {
    if (req.headers.authorization === `Basic ${Buffer.from('me:s3cret').toString('base64')}`) return serve(F, req, res, false);
    res.writeHead(401, { 'WWW-Authenticate': 'Basic realm="nas"' });
    return res.end();
  }
  if (u.pathname === '/keyed.bin') {
    if (req.headers['x-key'] === 'k3y') return serve(F, req, res, false);
    res.writeHead(403);
    return res.end();
  }
  if (u.pathname.startsWith('/pub/')) {
    const lists = { '/pub/': ['../', 'f.bin', 'in%20here/', '/slow.bin'], '/pub/in%20here/': ['../', 'f.bin'] };
    if (u.pathname.endsWith('/f.bin')) return serve(F, req, res, false);
    const l = lists[u.pathname];
    res.writeHead(l ? 200 : 404, { 'Content-Type': 'text/html' });
    return res.end(l && `<title>Index of /pub/</title>${l.map((h) => `<a href="${h}">${h}</a>\n`).join('')}`);
  }
  if (u.pathname === '/long.bin') return serve(LONG, req, res, true);
  res.writeHead(404); res.end();
});

let proxyHits = 0;
const proxy = http.createServer((req, res) => {
  proxyHits++;
  let u;
  try { u = new URL(req.url); } catch { res.writeHead(400); res.end(); return; }
  const up = http.request({ hostname: u.hostname, port: u.port, path: u.pathname + u.search, method: req.method, headers: req.headers }, (r) => {
    res.writeHead(r.statusCode, r.headers);
    r.pipe(res);
  });
  up.on('error', () => { try { res.writeHead(502); res.end(); } catch {} });
  req.pipe(up);
});

const env = {
  ...process.env,
  HOME: home,
  XDG_CONFIG_HOME: path.join(home, '.config'),
  XDG_DATA_HOME: path.join(home, '.local/share'),
  XDG_CACHE_HOME: path.join(home, '.cache'),
  REIDM_DATA_DIR: data,
  REIDM_UI_PORT: String(UI),
  // `reidm ui` opens a browser: a stand-in writes down the address instead.
  PATH: `${path.join(run, 'bin')}${path.delimiter}${process.env.PATH}`,
  RUST_LOG: 'reidm=warn,reidm_core=warn',
};
let svcErr = '';
function startService() {
  const p = spawn(BIN, ['daemon', '--dir', dl], { env, stdio: ['ignore', 'ignore', 'pipe'] });
  p.stderr.on('data', (d) => (svcErr += d));
  return p;
}
let svc = startService();
let token = null;
const failures = [];
const check = (what, ok, why = '') => { console.log(ok ? 'PASS' : 'FAIL', what, ok ? '' : why); if (!ok) failures.push(`${what}: ${why}`); };
async function api(method, p, body) {
  const r = await fetch(`http://127.0.0.1:${UI}${p}`, {
    method,
    headers: { 'X-Reidm-Token': token, ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}) },
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(30000),
  });
  const text = await r.text();
  return { status: r.status, ok: r.ok, body: text ? (() => { try { return JSON.parse(text); } catch { return text; } })() : null };
}
const add = async (b) => { const r = await api('POST', '/api/downloads', b); if (r.status >= 300) throw new Error(`add ${JSON.stringify(b)}: ${r.status} ${JSON.stringify(r.body)}`); return r.body.id; };
const item = async (id) => (await api('GET', `/api/downloads/${id}`)).body;
async function until(what, fn, ms = 20000) {
  const end = Date.now() + ms;
  while (Date.now() < end) { const v = await fn(); if (v) return v; await sleep(50); }
  throw new Error(`timed out: ${what}`);
}
async function done(id, ms = 30000) {
  return until(`#${id} done`, async () => { const it = await item(id); return it && ['Done', 'Failed'].includes(it.status.state) ? it : null; }, ms);
}
const cli = (args, input) => new Promise((resolve) => {
  const p = spawn(BIN, args, { env });
  if (input !== undefined) p.stdin.end(input);
  let out = '';
  p.stdout.on('data', (d) => (out += d));
  p.stderr.on('data', (d) => (out += d));
  p.on('exit', (code) => resolve({ code, out }));
});

try {
  await new Promise((r) => site.listen(SITE, '127.0.0.1', r));
  await new Promise((r) => proxy.listen(PROXY, '127.0.0.1', r));
  for (let i = 0; i < 200; i++) { try { if ((await fetch(`http://127.0.0.1:${UI}/ext/ping`)).ok) break; } catch {} await sleep(50); }
  token = fs.readFileSync(path.join(data, 'api-token'), 'utf8').trim();
  await api('POST', '/api/settings', { min_free_space_mib: 0, max_concurrent: 1, connections: 2 });

  // 1. A plain download, through the API.
  const a = await add({ url: `http://127.0.0.1:${SITE}/f.bin` });
  const ia = await done(a);
  check('plain download finishes', ia.status.state === 'Done', JSON.stringify(ia.status));
  check('plain download is byte-identical', fs.readFileSync(ia.path).equals(F));

  // 2. Checksums: the right one passes and is recorded; a wrong one fails and keeps the file.
  const g = await add({ url: `http://127.0.0.1:${SITE}/f.bin?good`, checksum: { algo: 'sha256', value: GOOD } });
  const ig = await done(g);
  check('matching checksum: Done', ig.status.state === 'Done' && ig.checksum_ok === true, JSON.stringify([ig.status, ig.checksum_ok]));
  const b = await add({ url: `http://127.0.0.1:${SITE}/f.bin?bad`, checksum: { algo: 'sha256', value: '0'.repeat(64) } });
  const ib = await done(b);
  check('wrong checksum: Failed with the reason', ib.status.state === 'Failed' && /checksum mismatch/.test(ib.status.error || ''), JSON.stringify(ib.status));
  check('wrong checksum: the file is kept', fs.existsSync(ib.path));

  // 3. Proxy: the HTTP client goes through it, and a proxy that cannot work is refused.
  let r = await api('POST', '/api/settings', { proxy: { mode: 'manual', kind: 'http', host: '127.0.0.1', port: PROXY, bypass: [] } });
  check('proxy settings accepted', r.status < 300, `${r.status} ${JSON.stringify(r.body)}`);
  proxyHits = 0;
  const p = await add({ url: `http://127.0.0.1:${SITE}/f.bin?proxy` });
  const ip = await done(p);
  check('proxied download finishes', ip.status.state === 'Done', JSON.stringify(ip.status));
  check('proxied download is byte-identical', fs.readFileSync(ip.path).equals(F));
  check('the proxy saw the request', proxyHits > 0, `${proxyHits} hits`);
  r = await api('POST', '/api/settings', { proxy: { mode: 'manual', kind: 'http', host: '', port: 0, bypass: [] } });
  check('an unusable proxy is refused with a reason', r.status === 400 && String(r.body).length > 10, `${r.status} ${JSON.stringify(r.body)}`);
  await api('POST', '/api/settings', { proxy: { mode: 'none' } });

  // 4. Queue order: three later downloads, the last moved to the top, and it starts first.
  const q = [];
  for (let i = 0; i < 3; i++) q.push(await add({ url: `http://127.0.0.1:${SITE}/slow.bin?q${i}`, later: true }));
  const orders = (await Promise.all(q.map(item))).map((it) => it.order);
  check('queued downloads have a place', orders.every((o) => typeof o === 'number'), JSON.stringify(orders));
  r = await api('POST', `/api/downloads/${q[2]}/move`, { to: 'top' });
  check('move to top accepted', r.status < 300, `${r.status}`);
  check('the moved download is first in the queue', (await item(q[2])).order < Math.min(...orders), JSON.stringify((await item(q[2])).order));
  r = await api('POST', '/api/queue/start');
  check('queue start reports a count', r.status < 300 && typeof r.body.count === 'number', JSON.stringify(r.body));
  const running = await until('one queued download starts', async () => {
    const all = await Promise.all(q.map(item));
    return all.find((it) => it.status.state === 'Running');
  });
  check('the download moved to the top started first', running.id === q[2], `${running.id} vs ${q[2]}`);
  await api('POST', '/api/queue/stop');
  for (const id of q) await api('DELETE', `/api/downloads/${id}?purge=true`);

  // 5. Not enough space: it waits, says why, and carries on once there is room.
  await api('POST', '/api/settings', { min_free_space_mib: 1 << 20 });
  const sp = await add({ url: `http://127.0.0.1:${SITE}/f.bin?space` });
  const isp = await until('stopped for space', async () => { const it = await item(sp); return it && it.waiting_for_space ? it : null; });
  check('a download short of space waits', isp.status.state === 'Paused', JSON.stringify(isp.status));
  check('the wait explains itself', /not enough space on .*more free space/.test(isp.note || ''), JSON.stringify(isp.note));
  await api('POST', '/api/settings', { min_free_space_mib: 0 });
  await api('POST', `/api/downloads/${sp}/resume`);
  check('it carries on when there is room', (await done(sp)).status.state === 'Done');

  // 6. Restart: the old part file is dropped and the download starts again at once.
  const rs = await add({ url: `http://127.0.0.1:${SITE}/slow.bin?restart` });
  await until('some progress', async () => (await item(rs)).downloaded > 0);
  r = await api('POST', `/api/downloads/${rs}/restart`);
  check('restart answers', r.status < 300, `${r.status}`);
  const rsState = await until('running again', async () => { const st = (await item(rs)).status.state; return ['Running', 'Queued'].includes(st) ? st : null; }, 5000);
  check('the download is running again', !!rsState, String(rsState));
  await api('POST', `/api/downloads/${rs}/pause`);
  await api('DELETE', `/api/downloads/${rs}?purge=true`);

  // Beside another one in the queue, a selection as a block.
  const line = [];
  for (const n of [1, 2, 3, 4]) line.push(await add({ url: `http://127.0.0.1:${SITE}/f.bin?line${n}`, later: true }));
  const inLine = async () => { const all = (await api('GET', '/api/downloads')).body.filter((x) => line.includes(x.id)); return all.sort((a, b) => a.order - b.order).map((x) => line.indexOf(x.id) + 1).join(''); };
  await api('POST', '/api/downloads/bulk', { ids: [line[3], line[0]], action: 'move', to: 'before', target: line[2] });
  check('two are put before a third', (await inLine()) === '2143', await inLine());
  const ordered = await cli(['queue', 'order', String(line[1]), 'after', String(line[2])]);
  check('cli queue order', ordered.code === 0 && (await inLine()) === '1432', `${ordered.out} ${await inLine()}`);
  check('beside nobody is refused', (await api('POST', `/api/downloads/${line[0]}/move`, { to: 'after' })).status === 400);
  await api('POST', '/api/downloads/bulk', { ids: line, action: 'remove' });

  // 7. Remove with and without the file.
  const pu = await add({ url: `http://127.0.0.1:${SITE}/f.bin?purge` });
  const ipu = await done(pu);
  await api('DELETE', `/api/downloads/${pu}?purge=true`);
  check('remove and delete deletes the file', !fs.existsSync(ipu.path));
  const ke = await add({ url: `http://127.0.0.1:${SITE}/f.bin?keep` });
  const ike = await done(ke);
  await api('DELETE', `/api/downloads/${ke}`);
  check('remove alone keeps the file', fs.existsSync(ike.path));

  // 8. CLI: list, add --later, rm against the same service.
  const list1 = await cli(['list']);
  check('cli list works', list1.code === 0 && list1.out.includes('f.bin'), list1.out.slice(0, 120));
  const cliUrl = `http://127.0.0.1:${SITE}/f.bin?cli`;
  const added = await cli(['add', '--later', cliUrl]);
  check('cli add --later works', added.code === 0, added.out.slice(0, 120));
  const all = (await api('GET', '/api/downloads')).body;
  const cliItem = all.find((it) => it.request.url === cliUrl);
  check('cli add queued the download', !!cliItem, JSON.stringify(all.map((x) => x.request.url)));
  if (cliItem) {
    const removed = await cli(['rm', String(cliItem.id)]);
    check('cli rm works', removed.code === 0, removed.out.slice(0, 120));
    check('cli rm removed it', (await api('GET', `/api/downloads/${cliItem.id}`)).status === 404);
  }

  // 9. The web view: its page holds no token, and `reidm ui`'s address lets one tab in, once.
  const page = await (await fetch(`http://127.0.0.1:${UI}/`)).text();
  check('the web view is served without the token', page.includes('<title>reIDM</title>') && !page.includes(token));
  if (process.platform === 'linux') {
    const opened = path.join(run, 'opened');
    fs.mkdirSync(path.join(run, 'bin'), { recursive: true });
    fs.writeFileSync(path.join(run, 'bin', 'xdg-open'), `#!/bin/sh\nprintf %s "$1" > '${opened}'\n`, { mode: 0o755 });
    const ui = await cli(['ui']);
    const address = await until('reidm ui opens an address', () => fs.existsSync(opened) && fs.readFileSync(opened, 'utf8'), 5000);
    check('cli ui prints the address it opens', ui.code === 0 && ui.out.includes(address) && !address.includes(token), ui.out);
    const enter = () => fetch(`http://127.0.0.1:${UI}/api/page-token`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ ticket: new URL(address).hash.slice(1) }) });
    const first = await enter();
    check('its code is worth the token', first.ok && (await first.json()).token === token, `${first.status}`);
    check('and only once', (await enter()).status === 401);
  }

  // 10. A site that asks for a user name and password: saved from the command line, used for that
  // site, and never shown again.
  const nas = `http://127.0.0.1:${SITE}`;
  const locked = await done(await add({ url: `${nas}/private.bin` }));
  check('a site that wants a password says so', /user name and password/.test(locked.status.error || ''), JSON.stringify(locked.status));
  const set = await cli(['sign-in', 'set', nas, 'me'], 's3cret\n');
  check('cli sign-in set saves it', set.code === 0 && set.out.includes('saved for me'), set.out);
  await api('POST', `/api/downloads/${locked.id}/resume`);
  const opened = await done(locked.id);
  check('the download goes through with it', opened.status.state === 'Done' && fs.readFileSync(opened.path).equals(F), JSON.stringify(opened.status));
  const shown = JSON.stringify((await api('GET', '/api/settings')).body) + JSON.stringify(opened) + (await cli(['sign-in'])).out + (await cli(['export', '--full', '--with-passwords'])).out;
  check('and is never shown again', shown.includes(nas) && !shown.includes('s3cret') && !shown.includes(Buffer.from('me:s3cret').toString('base64')));
  check('cli sign-in remove forgets it', (await cli(['sign-in', 'remove', nas])).code === 0 && (await api('GET', '/api/settings')).body.sign_ins.length === 0);

  // What videos are fetched with: a stand-in for yt-dlp, looked at just now, so nothing goes to the internet.
  if (process.platform !== 'win32') {
    fs.mkdirSync(path.join(data, 'tools'), { recursive: true });
    fs.writeFileSync(path.join(data, 'tools', 'yt-dlp'), '#!/bin/sh\necho 2026.12.12\n', { mode: 0o755 });
    fs.writeFileSync(path.join(data, 'tools', 'yt-dlp.version'), '2026.12.12');
    const tools = (await api('GET', '/api/tools')).body;
    const yt = (tools.tools || []).find((t) => t.name === 'yt-dlp') || {};
    check('the video tools are listed with their versions', tools.updating === false && yt.own === true && yt.version === '2026.12.12' && yt.checked > 0 && yt.error === null, JSON.stringify(yt));
    const listed = await cli(['tools']);
    check('cli tools says the same', listed.code === 0 && /yt-dlp +2026\.12\.12 +reIDM's own/.test(listed.out), listed.out);
  }
  await api('POST', '/api/settings', { video_embed_subtitles: true, forget_finished_after_days: 99999 });
  const chosen = (await api('GET', '/api/settings')).body;
  check('settings of 0.32 are kept, within bounds', chosen.video_embed_subtitles === true && chosen.forget_finished_after_days === 3650, JSON.stringify([chosen.video_embed_subtitles, chosen.forget_finished_after_days]));
  await api('POST', '/api/settings', { forget_finished_after_days: 0 });
  const named = await api('POST', '/api/media/name', { name: '{artist} - {title}' });
  check('a name for videos is shown by an example', named.body.preview === 'Blender Studio - Big Buck Bunny.mp4', JSON.stringify(named.body));
  const odd = await api('POST', '/api/downloads', { url: `http://127.0.0.1:${SITE}/watch`, media: { format: 'best', audio_lang: "de'] x" } });
  check('a sound language that is none is refused', odd.status === 400, `${odd.status}`);

  // 11. Killed, as by a power cut, and started again: the download goes on by itself, from where
  // it was, and the paused one stays paused.
  // 0.33: a whole folder, into the same folders.
  const folder = await cli(['folder', `http://127.0.0.1:${SITE}/pub/`, '--add', '--dir', path.join(run, 'whole')]);
  check('cli folder finds the files and adds them', folder.code === 0 && folder.out.includes('pub/in here/f.bin') && folder.out.includes('2 queued') && !folder.out.includes('slow'), folder.out);
  const inside = path.join(run, 'whole', 'pub', 'in here', 'f.bin');
  await until('the file in its folder', () => fs.existsSync(inside) && fs.existsSync(path.join(run, 'whole', 'pub', 'f.bin')));
  check('each file is in its folder', fs.readFileSync(inside).equals(F));
  const out = await api('POST', '/api/downloads/batch', { items: [{ url: `http://127.0.0.1:${SITE}/f.bin?up`, folder: '../up' }] });
  check('a folder that leads out is refused', out.status === 400, `${out.status}`);

  // A file of that name is there already.
  const same = path.join(run, 'same');
  fs.mkdirSync(same);
  fs.writeFileSync(path.join(same, 'f.bin'), 'mine');
  const numbered = await done(await add({ url: `http://127.0.0.1:${SITE}/f.bin?n`, dir: same, if_exists: 'ask' }));
  const row = (await api('GET', '/api/downloads/rows')).body.rows.find((r) => r.id === numbered.id);
  check('both are kept while it is asked', path.basename(numbered.path) === 'f (1).bin' && row.there?.size === 4 && fs.readFileSync(path.join(same, 'f.bin'), 'utf8') === 'mine', JSON.stringify(row));
  const answered = await api('POST', `/api/downloads/${numbered.id}/existing`, { answer: 'replace' });
  check('replaced when told to', answered.status === 204 && fs.readFileSync(path.join(same, 'f.bin')).equals(F) && !fs.existsSync(path.join(same, 'f (1).bin')), `${answered.status}`);
  const skipped = await api('POST', '/api/downloads', { url: `http://127.0.0.1:${SITE}/f.bin?s`, dir: same, if_exists: 'skip' });
  check('skipped when asked to', skipped.status === 400 && /skipped/.test(JSON.stringify(skipped.body ?? skipped.text)), JSON.stringify(skipped));
  const opt = await cli(['options', 'if_exists', 'ask']);
  check('cli options sets what to do', opt.code === 0 && (await api('GET', '/api/settings')).body.if_exists === 'ask', opt.out);
  await cli(['options', 'if_exists', 'number']);

  // The headers of one download.
  const keyed = await add({ url: `http://127.0.0.1:${SITE}/keyed.bin`, cookie: 'sid=s3cret' });
  check('refused without the key', (await done(keyed)).status.state === 'Failed');
  const pasted = await cli(['headers', String(keyed), 'set'], 'X-Key: k3y\nRange: bytes=5-\n');
  const heads = await cli(['headers', String(keyed)]);
  check('cli headers sets and lists them, the secret ones unsaid', pasted.code === 0 && heads.out.includes('X-Key: (secret)') && heads.out.includes('Cookie: (secret)') && !/s3cret|k3y/.test(heads.out), pasted.out + heads.out);
  const seenBy = JSON.stringify([(await api('GET', '/api/downloads')).body, (await api('GET', `/api/downloads/${keyed}`)).body, (await api('GET', '/api/downloads/rows')).body]);
  check('nor told in the list', !/s3cret|k3y/.test(seenBy));
  await api('POST', `/api/downloads/${keyed}/resume`);
  check('and it goes through', (await done(keyed)).status.state === 'Done');
  const leftOut = await cli(['headers', String(keyed), 'remove', 'x-key']);
  check('cli headers remove', leftOut.code === 0 && !(await cli(['headers', String(keyed)])).out.includes('X-Key'), leftOut.out);

  // A program after each download, which only whoever has the token may choose.
  const program = path.join(run, 'after.sh');
  fs.writeFileSync(program, `#!/bin/sh\necho "$1|$2" > '${run}/after.out'\nexit 3\n`, { mode: 0o755 });
  for (const [who, headers, want] of [['without the token', {}, 401], ['an extension', { Origin: 'chrome-extension://abcdefgh', 'X-Reidm-Token': token }, 403], ['a web page', { Origin: 'https://evil.example', 'X-Reidm-Token': token }, 403]]) {
    const r = await fetch(`http://127.0.0.1:${UI}/api/settings`, { method: 'POST', headers: { 'Content-Type': 'application/json', ...headers }, body: JSON.stringify({ run_after: program }) });
    check(`${who} cannot choose a program`, r.status === want, `${r.status}`);
  }
  check('nor is one by its name alone', (await api('POST', '/api/settings', { run_after: 'sh' })).status === 400);
  const chosenProgram = await cli(['options', 'run_after', program]);
  const chosenArgs = await cli(['options', 'run_after_args', '--', '--scan']);
  check('cli options chooses it', chosenProgram.code === 0 && chosenArgs.code === 0, chosenProgram.out + chosenArgs.out);
  const scanned = await done(await add({ url: `http://127.0.0.1:${SITE}/f.bin?scan`, filename: 'a b;c.bin' }));
  const saidNo = await until('the program', async () => (await api('GET', '/api/downloads/rows')).body.rows.find((r) => r.id === scanned.id && r.program_said));
  check('it is run with the file, and heard', fs.readFileSync(path.join(run, 'after.out'), 'utf8') === `--scan|${scanned.path}\n` && /exit code 3/.test(saidNo.program_said), JSON.stringify(saidNo));
  await cli(['options', 'run_after', '']);
  check('and off again', (await api('GET', '/api/settings')).body.run_after === '');

  const cut = await add({ url: `http://127.0.0.1:${SITE}/long.bin` });
  const held = await add({ url: `http://127.0.0.1:${SITE}/slow.bin?held` });
  await api('POST', `/api/downloads/${held}/pause`);
  await until('progress in the saved list', () => JSON.parse(fs.readFileSync(path.join(data, 'downloads.json'), 'utf8')).items[cut]?.downloaded > 0);
  svc.kill('SIGKILL');
  await until('it has gone', () => svc.exitCode !== null || svc.signalCode !== null);
  svc = startService();
  await until('the service again', async () => { try { return (await fetch(`http://127.0.0.1:${UI}/ext/ping`)).ok; } catch { return false; } });
  token = fs.readFileSync(path.join(data, 'api-token'), 'utf8').trim();
  const kept = (await item(cut)).downloaded;
  const icut = await done(cut);
  check('a download goes on after a crash, by itself', icut.status.state === 'Done' && kept > 0 && fs.readFileSync(icut.path).equals(LONG), `${icut.status.state}, ${kept} kept`);
  check('a paused one stays paused', (await item(held)).status.state === 'Paused');

  // Set by people for other programs' sake, this variable had a C library end reIDM before it began.
  const odd1 = spawnSync(BIN, ['--version'], { env: { ...env, OPENSSL_ia32cap: '0x20000000' }, encoding: 'utf8' });
  check('it starts whatever OPENSSL_ia32cap says', odd1.status === 0 && /^reidm \d/.test(odd1.stdout), odd1.stderr);

  await api('POST', '/api/shutdown');
  await until('the service ends', () => svc.exitCode !== null);
  check('a proper end is not counted as a crash', !fs.existsSync(path.join(data, 'starts')));
} catch (e) {
  failures.push(String(e));
  console.error('ERROR', e);
  console.error(svcErr.slice(-1500));
} finally {
  site.close();
  proxy.close();
  if (svc.exitCode === null) svc.kill('SIGKILL');
  console.log(`\n${failures.length} failure(s)`);
  for (const f of failures) console.log(' -', f);
  console.log(`work dir ${run}`);
  process.exit(failures.length ? 1 : 0);
}
