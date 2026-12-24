#!/usr/bin/env node
// reIDM's three programs run for real on the system this is started on: Windows, macOS or Linux.
// The unit tests ask the engine; this asks the installed thing whether it downloads, resumes,
// extracts, reaches the Trash, is found by the browsers, and has a window that opens and closes.
//
//   cargo build --locked -p reidm -p reidm-host -p reidm-gui
//   node tools/desktop-test.mjs                        # on Linux: xvfb-run -a node …
//
//   --bin=<folder>    where the programs are (target/debug)
//   --out=<folder>    where the log, the service's log and the screenshots go
//   --video           also a video from a local page, with the real yt-dlp, which reIDM fetches from
//                     GitHub. Not being able to fetch it is noted, and is no failure
//   --this-computer   run on a Windows computer that is somebody's own; see below
//
// Every check is made whatever the others say, and each failure says what was expected and what was
// found: whoever reads the log has no such computer at hand.
//
// Own ports (61502, and 61512 for the portable copy), site (61590), data folder and HOME. Windows
// has one registry and one Recycle Bin for a user, whatever the environment says, and the service
// registers itself with the browsers when it starts. There this test takes the place of a reIDM that
// is installed, so it runs on GitHub's machines, or with --this-computer.

import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const args = process.argv.slice(2);
const option = (name) => args.find((a) => a.startsWith(`--${name}=`))?.slice(name.length + 3);
const WIN = process.platform === 'win32';
const MAC = process.platform === 'darwin';
const exe = (name) => (WIN ? `${name}.exe` : name);
const BIN = path.resolve(option('bin') || process.env.REIDM_BIN_DIR || path.join(ROOT, 'target', 'debug'));
const UI = 61502;
const PORTABLE_UI = 61512;
const SITE = 61590;
const MiB = 1024 * 1024;
const HOST_NAME = 'com.zektopic.reidm';
const ORIGIN = 'chrome-extension://pgeonmdaagbiccimgojpafdjcipcfnlc/';
const FIREFOX_ID = 'reidm@zektopic.in';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

if (WIN && !process.env.CI && !args.includes('--this-computer')) {
  console.error('On Windows this registers reIDM\'s helper with the browsers of whoever runs it, and takes it away again at the end.\nWith a reIDM of your own installed, start that again afterwards. To go on: --this-computer');
  process.exit(2);
}

// The long spelling: Windows' TEMP is often C:\Users\RUNNER~1\…, and the service answers with the other.
const run = fs.realpathSync.native(fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), 'reidm-desktop-')));
const out = path.resolve(option('out') || path.join(run, 'out'));
const home = path.join(run, 'home');
const data = path.join(run, 'data');
const dl = path.join(run, 'dl');
const roaming = path.join(home, 'AppData', 'Roaming');
const local = path.join(home, 'AppData', 'Local');
for (const d of [out, data, dl, path.join(home, '.config'), path.join(home, '.local', 'share'), roaming, local]) fs.mkdirSync(d, { recursive: true });

const logFile = fs.createWriteStream(path.join(out, 'desktop-test.log'));
function say(line) {
  console.log(line);
  logFile.write(`${line}\n`);
}
const short = (v) => {
  const s = typeof v === 'string' ? v : JSON.stringify(v) ?? String(v);
  return s.length > 1200 ? `${s.slice(0, 1200)}… (${s.length} letters)` : s;
};

// ── counting ─────────────────────────────────────────────────────────────

let passed = 0;
const failures = [];
const notes = [];
let part = '';
function check(what, ok, expected, found) {
  if (ok) {
    passed++;
    say(`PASS  ${what}`);
  } else {
    say(`FAIL  ${what}\n        expected: ${short(expected)}\n        found:    ${short(found)}`);
    failures.push(`${part}: ${what} (expected ${short(expected)}; found ${short(found)})`);
  }
  return !!ok;
}
const same = (what, found, expected) => check(what, JSON.stringify(found) === JSON.stringify(expected), expected, found);
/** Something this computer can't show, which says nothing against reIDM. */
function note(text) {
  say(`NOTE  ${text}`);
  notes.push(`${part}: ${text}`);
}
/** One subject. What breaks it off is one failure, and the next begins all the same. */
async function about(name, fn) {
  part = name;
  say(`\n── ${name}`);
  const began = Date.now();
  try {
    await fn();
  } catch (e) {
    check(`${name}: went through to its end`, false, 'no error', e?.stack || String(e));
  }
  say(`      (${((Date.now() - began) / 1000).toFixed(1)} s)`);
}
async function until(what, fn, ms = 60000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try {
      const v = await fn();
      if (v) return v;
      last = v;
    } catch (e) {
      last = e.message;
    }
    await sleep(100);
  }
  throw new Error(`waited ${ms / 1000} s in vain for: ${what} (last seen: ${short(last)})`);
}

// ── the site ─────────────────────────────────────────────────────────────

const bytes = (n, a, b) => {
  const buf = Buffer.alloc(n);
  for (let i = 0; i < n; i++) buf[i] = (i * a + b + (i >> 11)) & 0xff;
  return buf;
};
const SMALL = bytes(MiB / 2, 31, 7);
const BIG = bytes(12 * MiB, 17, 3);

/** A ZIP of `files` ([name, content]), stored: enough to see whether one is unpacked right. */
function zip(files) {
  const crcOf = (buf) => {
    let c = ~0;
    for (const x of buf) {
      c ^= x;
      for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
    return ~c >>> 0;
  };
  const parts = [];
  const central = [];
  let at = 0;
  for (const [name, content] of files) {
    const n = Buffer.from(name);
    const crc = crcOf(content);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(20, 4);
    head.writeUInt16LE(0x0800, 6); // names in UTF-8
    head.writeUInt16LE(0x5b21, 12);
    head.writeUInt32LE(crc, 14);
    head.writeUInt32LE(content.length, 18);
    head.writeUInt32LE(content.length, 22);
    head.writeUInt16LE(n.length, 26);
    const c = Buffer.alloc(46);
    c.writeUInt32LE(0x02014b50, 0);
    c.writeUInt16LE(20, 4);
    head.copy(c, 6, 4, 30);
    c.writeUInt32LE(at, 42);
    parts.push(head, n, content);
    central.push(c, n);
    at += 30 + n.length + content.length;
  }
  const dir = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(dir.length, 12);
  end.writeUInt32LE(at, 16);
  return Buffer.concat([...parts, dir, end]);
}
const IN_ZIP = [
  ['read me.txt', Buffer.from('hello')],
  ['inner/größe 日本.txt', Buffer.from('a name in other letters')],
  ['inner/data.bin', SMALL],
];
const ZIP = zip(IN_ZIP);
// Names Windows can't have: a device, letters it forbids, a dot at the end.
const ODD_ZIP = zip([['CON.txt', Buffer.from('one')], ['a:b?.txt', Buffer.from('two')], ['inner/end.', Buffer.from('three')]]);

// A second of 64×64 pixels.
const CLIP = Buffer.from('AAAAIGZ0eXBpc29tAAACAGlzb21pc28yYXZjMW1wNDEAAAMObW9vdgAAAGxtdmhkAAAAAAAAAAAAAAAAAAAD6AAAA+gAAQAAAQAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgAAAl10cmFrAAAAXHRraGQAAAADAAAAAAAAAAAAAAABAAAAAAAAA+gAAAAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAEAAAABAAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAAAPoAAAAAAABAAAAAAHVbWRpYQAAACBtZGhkAAAAAAAAAAAAAAAAAABAAAAAQABVxAAAAAAALWhkbHIAAAAAAAAAAHZpZGUAAAAAAAAAAAAAAABWaWRlb0hhbmRsZXIAAAABgG1pbmYAAAAUdm1oZAAAAAEAAAAAAAAAAAAAACRkaW5mAAAAHGRyZWYAAAAAAAAAAQAAAAx1cmwgAAAAAQAAAUBzdGJsAAAAwHN0c2QAAAAAAAAAAQAAALBhdmMxAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAEAAQABIAAAASAAAAAAAAAABDExhdmMgbGlieDI2NAAAAAAAAAAAAAAAAAAAAAAAAAAAGP//AAAANmF2Y0MBZAAK/+EAGWdkAAqsTCIhNgIgAAADACAAAAMAgeJEwjABAAZo6EMPLIv9+PgAAAAAEHBhc3AAAAABAAAAAQAAABRidHJ0AAAAAAAAFXgAABV4AAAAGHN0dHMAAAAAAAAAAQAAAAIAACAAAAAAFHN0c3MAAAAAAAAAAQAAAAEAAAAcc3RzYwAAAAAAAAABAAAAAQAAAAIAAAABAAAAHHN0c3oAAAAAAAAAAAAAAAIAAAKhAAAADgAAABRzdGNvAAAAAAAAAAEAAAM+AAAAPXVkdGEAAAA1bWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAbWRpcmFwcGwAAAAAAAAAAAAAAAAIaWxzdAAAAAhmcmVlAAACt21kYXQAAAJyBgX//27cRem95tlIt5Ys2CDZI+7veDI2NCAtIGNvcmUgMTY0IHIzMTA4IDMxZTE5ZjkgLSBILjI2NC9NUEVHLTQgQVZDIGNvZGVjIC0gQ29weWxlZnQgMjAwMy0yMDIzIC0gaHR0cDovL3d3dy52aWRlb2xhbi5vcmcveDI2NC5odG1sIC0gb3B0aW9uczogY2FiYWM9MSByZWY9MTYgZGVibG9jaz0xOjA6MCBhbmFseXNlPTB4MzoweDEzMyBtZT11bWggc3VibWU9MTAgcHN5PTEgcHN5X3JkPTEuMDA6MC4wMCBtaXhlZF9yZWY9MSBtZV9yYW5nZT0yNCBjaHJvbWFfbWU9MSB0cmVsbGlzPTIgOHg4ZGN0PTEgY3FtPTAgZGVhZHpvbmU9MjEsMTEgZmFzdF9wc2tpcD0xIGNocm9tYV9xcF9vZmZzZXQ9LTIgdGhyZWFkcz0yIGxvb2thaGVhZF90aHJlYWRzPTEgc2xpY2VkX3RocmVhZHM9MCBucj0wIGRlY2ltYXRlPTEgaW50ZXJsYWNlZD0wIGJsdXJheV9jb21wYXQ9MCBjb25zdHJhaW5lZF9pbnRyYT0wIGJmcmFtZXM9MCB3ZWlnaHRwPTIga2V5aW50PTI1MCBrZXlpbnRfbWluPTIgc2NlbmVjdXQ9NDAgaW50cmFfcmVmcmVzaD0wIHJjX2xvb2thaGVhZD02MCByYz1jcmYgbWJ0cmVlPTEgY3JmPTIzLjAgcWNvbXA9MC42MCBxcG1pbj0wIHFwbWF4PTY5IHFwc3RlcD00IGlwX3JhdGlvPTEuNDAgYXE9MToxLjAwAIAAAAAnZYiCAp/+7Np+BTcMVvn10yG94AC3K6mnpiVgBO2YIariUCsUJ89/AAAACkGaHYgl//61K+8=', 'base64');

/** What each address was asked for: the requests open at once at most, and the bytes sent. */
const seen = {};
function serve(buf, req, res, { key, pace = 0, name, type = 'application/octet-stream' }) {
  const s = (seen[key] ??= { open: 0, most: 0, sent: 0, ranges: [] });
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  const start = m ? Number(m[1]) : 0;
  const end = m && m[2] ? Math.min(Number(m[2]), buf.length - 1) : buf.length - 1;
  const head = { 'Content-Length': end - start + 1, 'Accept-Ranges': 'bytes', ETag: `"${key}"`, 'Content-Type': type };
  if (name) head['Content-Disposition'] = `attachment; filename*=UTF-8''${encodeURIComponent(name)}`;
  if (m) head['Content-Range'] = `bytes ${start}-${end}/${buf.length}`;
  res.writeHead(m ? 206 : 200, head);
  if (req.method === 'HEAD') return res.end();
  s.ranges.push(req.headers.range || 'whole');
  s.most = Math.max(s.most, ++s.open);
  res.on('close', () => s.open--);
  res.on('error', () => {});
  let at = start;
  const step = () => {
    if (res.destroyed) return;
    if (at > end) return res.end();
    const to = Math.min(at + 64 * 1024, end + 1);
    s.sent += to - at;
    const more = res.write(buf.subarray(at, to));
    at = to;
    if (pace) setTimeout(step, pace);
    else if (more) setImmediate(step);
    else res.once('drain', step);
  };
  step();
}
const ODD_NAMES = ['CON.txt', 'nul', 'COM1.zip', 'what?.txt', 'a:b.txt', '<x>|"y".txt', 'ends with a dot.', 'größe 日本.txt', `${'long '.repeat(80)}.txt`];
const site = http.createServer((req, res) => {
  const u = new URL(req.url, 'http://x');
  const key = u.pathname + u.search;
  if (u.pathname === '/small.bin') return serve(SMALL, req, res, { key });
  if (u.pathname === '/big.bin') return serve(BIG, req, res, { key, pace: 20 });
  if (u.pathname === '/things.zip') return serve(ZIP, req, res, { key, type: 'application/zip' });
  if (u.pathname === '/odd.zip') return serve(ODD_ZIP, req, res, { key, type: 'application/zip' });
  if (u.pathname === '/named') return serve(SMALL, req, res, { key, name: ODD_NAMES[Number(u.searchParams.get('n'))] });
  if (u.pathname === '/clip.mp4') return serve(CLIP, req, res, { key, type: 'video/mp4' });
  if (u.pathname === '/watch') {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    return res.end('<!doctype html><title>A small clip</title><video src="/clip.mp4" controls></video>');
  }
  res.writeHead(404);
  res.end();
});
const url = (p) => `http://127.0.0.1:${SITE}${p}`;

// ── the programs ─────────────────────────────────────────────────────────

const env = {
  ...process.env,
  HOME: home,
  XDG_CONFIG_HOME: path.join(home, '.config'),
  XDG_DATA_HOME: path.join(home, '.local', 'share'),
  XDG_CACHE_HOME: path.join(home, '.cache'),
  APPDATA: roaming,
  LOCALAPPDATA: local,
  REIDM_DATA_DIR: data,
  REIDM_UI_PORT: String(UI),
  RUST_BACKTRACE: '1',
  RUST_LOG: 'reidm=info,reidm_core=info',
};
if (!WIN && !MAC) {
  // Under xvfb-run, on that screen: not on the desktop of whoever runs this, nor in its notifications.
  if (env.DISPLAY) delete env.WAYLAND_DISPLAY;
  env.DBUS_SESSION_BUS_ADDRESS = `unix:path=${path.join(run, 'no-bus')}`;
}
let token = '';
let svc = null;
const started = [];
function start(program, argv, { as, environment = env, dir = BIN } = {}) {
  const p = spawn(path.join(dir, exe(program)), argv, { env: environment, stdio: ['ignore', 'pipe', 'pipe'] });
  p.said = '';
  const to = fs.createWriteStream(path.join(out, `${as || program}.log`), { flags: 'a' });
  for (const s of [p.stdout, p.stderr]) {
    s.on('data', (d) => {
      p.said += d;
      to.write(d);
    });
  }
  p.on('error', (e) => (p.said += `could not be started: ${e.message}`));
  started.push(p);
  return p;
}
const over = (p) => p.exitCode !== null || p.signalCode !== null;
const how = (p) => (p.exitCode !== null ? `it ended with code ${p.exitCode}` : p.signalCode ? `it was ended by ${p.signalCode}` : 'it is running');
function tool(program, argv, input, environment = env, dir = BIN) {
  const r = spawnSync(path.join(dir, exe(program)), argv, { env: environment, input, encoding: 'utf8', timeout: 60000 });
  return { code: r.status, out: `${r.stdout ?? ''}${r.stderr ?? ''}${r.error ? ` (${r.error.message})` : ''}` };
}
const ping = async (port = UI) => {
  const r = await fetch(`http://127.0.0.1:${port}/ext/ping`, { signal: AbortSignal.timeout(3000) });
  return r.ok ? r.json() : null;
};
const answers = (port) => ping(port).catch(() => null);
async function api(method, p, body, port = UI, t = token) {
  const r = await fetch(`http://127.0.0.1:${port}${p}`, {
    method,
    headers: { 'X-Reidm-Token': t, ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}) },
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(60000),
  });
  const text = await r.text();
  let parsed = text;
  try { parsed = JSON.parse(text); } catch {}
  return { status: r.status, ok: r.ok, body: parsed };
}
/** The service, started if it isn't there: what one subject did to it is not the next one's trouble. */
async function service() {
  if (!(await answers())) {
    svc = start('reidm', ['daemon', '--dir', dl], { as: 'service' });
    await until('the service answers', () => {
      if (over(svc)) throw new Error(`${how(svc)}: ${svc.said.slice(-800)}`);
      return ping();
    });
  }
  token = fs.readFileSync(path.join(data, 'api-token'), 'utf8').trim();
}
async function stopService() {
  if (!(await answers())) return;
  await api('POST', '/api/shutdown');
  await until('the service has gone', async () => !(await answers()), 30000);
}
async function add(body) {
  const r = await api('POST', '/api/downloads', body);
  if (!r.ok) throw new Error(`reIDM refused ${JSON.stringify(body)}: ${r.status} ${short(r.body)}`);
  return r.body.id;
}
const item = async (id) => (await api('GET', `/api/downloads/${id}`)).body;
const ended = (id, ms) => until(`download ${id} has ended`, async () => {
  const it = await item(id);
  return ['Done', 'Failed'].includes(it.status?.state) ? it : null;
}, ms);
/** The download came to its end, and its file is `content` byte for byte. */
function whole(what, it, content) {
  if (!check(`${what}: it finishes`, it.status.state === 'Done', { state: 'Done' }, it.status)) return false;
  const there = fs.existsSync(it.path);
  const found = there ? fs.readFileSync(it.path) : null;
  const sum = (b) => crypto.createHash('sha256').update(b).digest('hex').slice(0, 16);
  return check(`${what}: every byte is right`, !!found && found.equals(content), `${content.length} bytes, sha256 ${sum(content)}…, at ${it.path}`, found ? `${found.length} bytes, sha256 ${sum(found)}…` : `no such file; the folder has ${short(listed(path.dirname(it.path)))}`);
}
function listed(dir) {
  try { return fs.readdirSync(dir); } catch (e) { return `${dir}: ${e.code}`; }
}

// ── the system ───────────────────────────────────────────────────────────

function powershell(script, extra = {}) {
  const r = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', `[Console]::OutputEncoding=[Text.Encoding]::UTF8; ${script}`], { env: { ...process.env, ...extra }, encoding: 'utf8', timeout: 60000 });
  return { code: r.status, out: (r.stdout || '').trim(), err: (r.stderr || '').trim() + (r.error ? r.error.message : '') };
}
/** Is a file that was called `name`, in `folder`, in the Trash? `null` where one may not look. */
function inTrash(name, folder) {
  if (WIN) {
    const r = powershell("(New-Object -ComObject Shell.Application).NameSpace(10).Items() | ForEach-Object { $_.ExtendedProperty('System.Recycle.DeletedFrom') + '\\' + $_.Name }");
    if (r.code !== 0) return null;
    // Explorer may be set to leave the ending out of names.
    const [full, bare] = [path.join(folder, name), path.join(folder, path.parse(name).name)].map((s) => s.toLowerCase());
    return r.out.split(/\r?\n/).some((l) => [full, bare].includes(l.trim().toLowerCase()));
  }
  // macOS' own call uses the account's real home folder, whatever HOME says, and doesn't let just
  // any program look into its Trash.
  const places = MAC ? [path.join(home, '.Trash'), path.join(os.userInfo().homedir, '.Trash')] : [path.join(home, '.local', 'share', 'Trash', 'files')];
  let shut = false;
  for (const p of places) {
    try {
      if (fs.readdirSync(p).includes(name)) return true;
    } catch (e) {
      shut ||= e.code !== 'ENOENT';
    }
  }
  return shut ? null : false;
}
/** A picture of the screen, where the system gives one. */
function screenshot(name) {
  const file = path.join(out, `${name}.png`);
  let r;
  if (WIN) {
    r = powershell('Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[System.Windows.Forms.SystemInformation]::VirtualScreen; $p=New-Object System.Drawing.Bitmap $b.Width,$b.Height; $g=[System.Drawing.Graphics]::FromImage($p); $g.CopyFromScreen($b.X,$b.Y,0,0,$p.Size); $p.Save($env:SHOT)', { SHOT: file });
  } else if (MAC) {
    r = spawnSync('screencapture', ['-x', file], { encoding: 'utf8', timeout: 30000 });
  } else {
    r = spawnSync('ffmpeg', ['-v', 'error', '-y', '-f', 'x11grab', '-i', process.env.DISPLAY || ':0', '-frames:v', '1', file], { encoding: 'utf8', timeout: 30000 });
  }
  if (fs.existsSync(file)) say(`      screenshot: ${file}`);
  else note(`no screenshot ${name}: ${short(r.err || r.stderr || r.error?.message || 'the system gave none')}`);
}
/** Ask the program `pid` to close its window, as a press of its X (on a Mac, Quit) does. */
function askToClose(pid) {
  if (WIN) {
    const r = spawnSync('taskkill', ['/PID', String(pid)], { encoding: 'utf8' });
    return `${r.stdout}${r.stderr}`.trim();
  }
  if (MAC) {
    const r = spawnSync('osascript', ['-l', 'JavaScript', '-e', `ObjC.import('AppKit'); const a = $.NSRunningApplication.runningApplicationWithProcessIdentifier(${pid}); a.isNil() ? 'no such application' : 'terminate: ' + a.terminate`], { encoding: 'utf8', timeout: 30000 });
    return `${r.stdout}${r.stderr}`.trim();
  }
  const r = spawnSync('python3', ['-I', '-c', `
import ctypes as C, sys
x = C.CDLL('libX11.so.6')
W = C.c_ulong
x.XOpenDisplay.restype = C.c_void_p
for f in (x.XInternAtom, x.XDefaultRootWindow): f.restype = W
d = C.c_void_p(x.XOpenDisplay(None))
atom = lambda n: x.XInternAtom(d, n, 0)
class E(C.Structure):
    _fields_ = [('type', C.c_int), ('serial', W), ('send', C.c_int), ('display', C.c_void_p), ('window', W), ('message', W), ('format', C.c_int), ('l', C.c_long * 5), ('pad', C.c_long * 24)]
def pid(w):
    t, f, n, a, p = W(), C.c_int(), W(), W(), C.POINTER(W)()
    x.XGetWindowProperty(d, W(w), W(atom(b'_NET_WM_PID')), C.c_long(0), C.c_long(1), 0, W(0), C.byref(t), C.byref(f), C.byref(n), C.byref(a), C.byref(p))
    return p[0] if n.value else None
def walk(w):
    r, q, k, n = W(), W(), C.POINTER(W)(), C.c_uint()
    x.XQueryTree(d, W(w), C.byref(r), C.byref(q), C.byref(k), C.byref(n))
    if pid(w) == int(sys.argv[1]):
        x.XSendEvent(d, W(w), 0, C.c_long(0), C.byref(E(33, 0, 1, d.value, w, atom(b'WM_PROTOCOLS'), 32, (C.c_long * 5)(atom(b'WM_DELETE_WINDOW'), 0, 0, 0, 0))))
        print('asked', hex(w))
    for i in range(n.value): walk(k[i])
walk(x.XDefaultRootWindow(d))
x.XSync(d, 0)
`, String(pid)], { encoding: 'utf8', timeout: 30000 });
  return `${r.stdout}${r.stderr}`.trim();
}

// ── the browsers' folders and keys ───────────────────────────────────────

const REGISTRY = {
  chrome: `HKCU\\Software\\Google\\Chrome\\NativeMessagingHosts\\${HOST_NAME}`,
  edge: `HKCU\\Software\\Microsoft\\Edge\\NativeMessagingHosts\\${HOST_NAME}`,
  brave: `HKCU\\Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts\\${HOST_NAME}`,
  vivaldi: `HKCU\\Software\\Vivaldi\\NativeMessagingHosts\\${HOST_NAME}`,
  firefox: `HKCU\\Software\\Mozilla\\NativeMessagingHosts\\${HOST_NAME}`,
};
const FOLDERS = MAC
  ? { chrome: 'Library/Application Support/Google/Chrome/NativeMessagingHosts', brave: 'Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts', firefox: 'Library/Application Support/Mozilla/NativeMessagingHosts' }
  : { chrome: '.config/google-chrome/NativeMessagingHosts', brave: '.config/BraveSoftware/Brave-Browser/NativeMessagingHosts', firefox: '.mozilla/native-messaging-hosts' };
const BROWSERS = Object.keys(WIN ? REGISTRY : FOLDERS);
/** The manifest that `browser` would find, or `null`. */
function manifestOf(browser) {
  if (!WIN) {
    const f = path.join(home, FOLDERS[browser], `${HOST_NAME}.json`);
    return fs.existsSync(f) ? f : null;
  }
  const r = spawnSync('reg', ['query', REGISTRY[browser], '/ve'], { encoding: 'utf8' });
  return /REG_SZ\s+(.+?)\r?\n/.exec(r.stdout || '')?.[1].trim() ?? null;
}

// ── what is looked at ────────────────────────────────────────────────────

say(`reIDM on ${process.platform} ${os.release()} ${process.arch}, node ${process.version}\nprograms: ${BIN}\nwork folder: ${run}`);
for (const port of [UI, PORTABLE_UI]) {
  // One left by a run that was broken off would be asked in place of the one tested.
  if (await answers(port)) {
    say(`a reIDM already answers on port ${port}: end it first`);
    process.exit(2);
  }
}
await new Promise((r, no) => site.on('error', no).listen(SITE, '127.0.0.1', r));
let version = '';

await about('The programs', async () => {
  for (const p of ['reidm', 'reidm-host', 'reidm-gui']) check(`${p} is there`, fs.existsSync(path.join(BIN, exe(p))), path.join(BIN, exe(p)), listed(BIN));
  const v = tool('reidm', ['--version']);
  version = /^reidm (\S+)/.exec(v.out)?.[1] ?? '';
  check('reidm says its version', v.code === 0 && !!version, 'reidm <version>, code 0', v);
  // Windows gives a program's first thread 1 MiB of stack, the others 8: what needs more ends there at once.
  if (!WIN) {
    const r = spawnSync('sh', ['-c', 'ulimit -s 1024 && exec "$0" --version', path.join(BIN, exe('reidm'))], { env, encoding: 'utf8', timeout: 60000 });
    check('reidm starts with the stack that Windows gives', r.status === 0, 'code 0', { code: r.status, signal: r.signal, out: `${r.stdout}${r.stderr}` });
  }
  // Before the service first starts, or it finds no browser to tell of its helper.
  if (!WIN) for (const d of Object.values(FOLDERS)) fs.mkdirSync(path.dirname(path.join(home, d)), { recursive: true });
});

await about('The service', async () => {
  await service();
  same('it says the same version', (await ping()).version, version);
  check('its token and list are in its own data folder', fs.existsSync(path.join(data, 'api-token')), 'api-token among them', listed(data));
  const r = await api('POST', '/api/settings', { min_free_space_mib: 0, max_concurrent: 3, connections: 6, sort_by_category: false, video_metadata: false });
  check('it takes options', r.ok, '2xx', r);
  const page = await fetch(`http://127.0.0.1:${UI}/`);
  check('its web page is there', page.ok && (await page.text()).includes('<title>reIDM</title>'), 'a page called reIDM', page.status);
});

await about('A download in several connections', async () => {
  await service();
  const it = await ended(await add({ url: url('/big.bin?several') }), 180000);
  whole('the download', it, BIG);
  const s = seen['/big.bin?several'];
  check('it came over several connections at once', s?.most >= 2, 'at least 2 requests open at once', s);
  same('it is in the download folder', path.dirname(it.path), dl);
  check('nothing unfinished is left beside it', !listed(dl).some((n) => /part/i.test(n)), 'no part file', listed(dl));
});

await about('Paused, killed, resumed', async () => {
  await service();
  const key = '/big.bin?stopped';
  const id = await add({ url: url(key) });
  await until('a third of it has arrived', async () => (await item(id)).downloaded > BIG.length / 3);
  const p = await api('POST', `/api/downloads/${id}/pause`);
  same('Pause is taken', p.status, 204);
  const held = await until('it is paused', async () => { const it = await item(id); return it.status.state === 'Paused' && seen[key].open === 0 ? it : null; });
  await sleep(1000);
  same('nothing more arrives while it is paused', (await item(id)).downloaded, held.downloaded);
  svc?.kill('SIGKILL');
  await until('the killed service has gone', async () => !(await answers()), 30000);
  await service();
  const after = await item(id);
  same('after the service was killed, it is still paused', after.status.state, 'Paused');
  check('and has kept what had arrived', after.downloaded >= held.downloaded * 0.9 && after.downloaded > 0, `about ${held.downloaded} bytes`, after.downloaded);
  const before = seen[key].sent;
  await api('POST', `/api/downloads/${id}/resume`);
  whole('resumed', await ended(id, 180000), BIG);
  const again = seen[key].sent - before;
  check('only the rest was fetched', again <= BIG.length - after.downloaded + 2 * MiB, `at most ${BIG.length - after.downloaded} bytes and 2 MiB more`, `${again} bytes, as ${short(seen[key].ranges.slice(-8))}`);

  const running = await add({ url: url('/big.bin?crash') });
  await until('the saved list knows of some of it', () => JSON.parse(fs.readFileSync(path.join(data, 'downloads.json'), 'utf8')).items[running]?.downloaded > 0);
  svc?.kill('SIGKILL');
  await until('the killed service has gone again', async () => !(await answers()), 30000);
  await service();
  whole('one that was running goes on by itself', await ended(running, 180000), BIG);
});

await about('Moved to another folder', async () => {
  await service();
  const it = await ended(await add({ url: url('/small.bin?move'), filename: 'to move.bin' }));
  const to = path.join(run, 'another folder ü');
  fs.mkdirSync(to);
  const r = await api('POST', '/api/downloads/bulk', { ids: [it.id], action: 'relocate', dir: to });
  check('the move is taken', r.ok && r.body.ok === 1, { ok: 1 }, r);
  const moved = await until('the list has the new place', async () => { const n = await item(it.id); return n.path !== it.path && !n.moving ? n : n.moving?.state === 'failed' ? n : null; });
  same('it is where it was sent', moved.path, path.join(to, 'to move.bin'));
  whole('after the move', moved, SMALL);
  check('and no longer where it was', !fs.existsSync(it.path), `no ${it.path}`, listed(path.dirname(it.path)));
});

const files = (dir, base = dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(path.join(dir, e.name), base) : [path.relative(base, path.join(dir, e.name)).split(path.sep).join('/').normalize('NFC')])).sort();
async function extracted(id) {
  const r = await api('POST', `/api/downloads/${id}/extract`);
  if (!check('extracting is taken', r.ok, '2xx', r)) return null;
  const e = await until('it has been extracted', async () => { const x = (await item(id)).extracted; return x && x.state !== 'running' ? x : null; });
  return check('the archive is extracted', e.state === 'done', { state: 'done' }, e) ? e.folder : null;
}

await about('A ZIP extracted', async () => {
  await service();
  const it = await ended(await add({ url: url('/things.zip') }));
  if (!whole('the archive', it, ZIP)) return;
  const folder = await extracted(it.id);
  if (!folder) return;
  same('its files are there, by their names', files(folder), IN_ZIP.map(([n]) => n).sort());
  for (const [n, content] of IN_ZIP) {
    const f = path.join(folder, n);
    check(`${n} is right`, fs.existsSync(f) && fs.readFileSync(f).equals(content), `${content.length} bytes`, fs.existsSync(f) ? `${fs.statSync(f).size} bytes` : 'no such file');
  }
});

await about('A file of that name is there already', async () => {
  await service();
  const dir = path.join(run, 'same');
  fs.mkdirSync(dir);
  const mine = path.join(dir, 'small.bin');
  fs.writeFileSync(mine, 'mine');
  const it = await ended(await add({ url: url('/small.bin?asks'), dir, if_exists: 'ask' }));
  same('the new one has a number for now', path.basename(it.path), 'small (1).bin');
  same('and the old one is as it was', fs.readFileSync(mine, 'utf8'), 'mine');
  const r = await api('POST', `/api/downloads/${it.id}/existing`, { answer: 'replace' });
  same('Replace is taken', r.status, 204);
  const now = await until('it has the name', async () => { const n = await item(it.id); return path.basename(n.path) === 'small.bin' ? n : null; }, 15000).catch(async () => item(it.id));
  same('the new one has the old one\'s name', now.path, mine);
  whole('the replacement', now, SMALL);
  same('there is one file', listed(dir), ['small.bin']);
});

await about('The Trash', async () => {
  await service();
  const name = `reIDM test ${process.pid}-${Date.now()}.bin`;
  const it = await ended(await add({ url: url('/small.bin?trash'), filename: name }));
  whole('the download', it, SMALL);
  const r = await api('DELETE', `/api/downloads/${it.id}?purge=true`);
  check('Remove with its file is taken', r.ok, '2xx', r);
  check('the file has left its folder', !fs.existsSync(it.path), `no ${it.path}`, 'it is still there');
  const there = inTrash(name, path.dirname(it.path));
  if (there === null) note('this system doesn\'t let the test look into the Trash');
  else check('it is in the Trash, to be had back', there, `${name} in the Trash`, 'it isn\'t there: deleted, or put elsewhere');
});

await about('A program after each download', async () => {
  await service();
  const script = path.join(run, 'after it.cjs');
  const wrote = path.join(run, 'after.json');
  // node itself, the one program sure to be on each of these systems.
  fs.writeFileSync(script, 'require("fs").writeFileSync(process.argv[2], JSON.stringify(process.argv.slice(3))); process.exitCode = 3;');
  const set = await api('POST', '/api/settings', { run_after: process.execPath, run_after_args: [script, wrote, '{file}', 'last one'] });
  check('the program is taken', set.ok, '2xx', set);
  const it = await ended(await add({ url: url('/small.bin?program'), filename: "it's & a %PATH% $HOME file.bin" }));
  await until('the program has written what it was given', () => fs.existsSync(wrote) && fs.statSync(wrote).size > 0);
  same('it is given the file, as one argument', JSON.parse(fs.readFileSync(wrote, 'utf8')), [it.path, 'last one']);
  const said = await until('the list says how it ended', async () => (await api('GET', '/api/downloads/rows')).body.rows.find((x) => x.id === it.id)?.program_said, 30000);
  check('and that it reported a problem', /exit code 3/.test(said), '… (exit code 3) …', said);
  await api('POST', '/api/settings', { run_after: '', run_after_args: [] });
});

await about('Names that Windows forbids', async () => {
  await service();
  const dir = path.join(run, 'names');
  const device = /^(con|prn|aux|nul|com\d|lpt\d)(\.|$)/i;
  const fine = (n) => !/[<>:"/\\|?*\u0000-\u001f]/.test(n) && !/[. ]$/.test(n) && !device.test(n) && Buffer.byteLength(n) <= 255;
  for (const [n, name] of ODD_NAMES.entries()) {
    const shown = name.length > 40 ? `${name.slice(0, 40)}…` : name;
    const it = await ended(await add({ url: url(`/named?n=${n}`), dir }));
    whole(`"${shown}"`, it, SMALL);
    const got = path.basename(it.path);
    check(`"${shown}" becomes a name every system takes`, fine(got), 'no <>:"/\\|?*, no dot or space at its end, no device', got);
    check(`and the folder has it by that name`, fs.existsSync(dir) && listed(dir).map((x) => x.normalize('NFC')).includes(got.normalize('NFC')), got, listed(dir));
  }
  const it = await ended(await add({ url: url('/odd.zip') }));
  const folder = whole('an archive with such names', it, ODD_ZIP) && (await extracted(it.id));
  if (folder) {
    const got = files(folder);
    const texts = got.map((f) => fs.readFileSync(path.join(folder, f), 'utf8')).sort();
    same('all that is in it comes out', texts, ['one', 'three', 'two']);
    if (WIN) check('under names Windows takes', got.every((f) => f.split('/').every(fine)), 'three names without anything forbidden', got);
  }
});

await about('The browsers\' helper, registered and taken away', async () => {
  const none = Object.fromEntries(BROWSERS.map((b) => [b, null]));
  const all = () => Object.fromEntries(BROWSERS.map((b) => [b, manifestOf(b)]));
  let r = tool('reidm', ['uninstall-host']);
  check('uninstall-host works', r.code === 0, 'code 0', r);
  same('no browser knows of it then', all(), none);
  r = tool('reidm', ['install-host']);
  check('install-host works', r.code === 0, 'code 0', r);
  for (const [b, file] of Object.entries(all())) {
    if (!check(`${b} is told of it`, !!file && fs.existsSync(file), WIN ? `a manifest's path in ${REGISTRY[b]}` : `${HOST_NAME}.json in ${FOLDERS[b]}`, file ?? 'nothing')) continue;
    let m;
    try { m = JSON.parse(fs.readFileSync(file, 'utf8')); } catch (e) { m = { unreadable: e.message }; }
    same(`${b}: its name and kind`, [m.name, m.type], [HOST_NAME, 'stdio']);
    // Browsers can't start a program by an extended-length path (\\?\C:\…).
    check(`${b}: it names the helper by a plain, full path`, path.isAbsolute(m.path ?? '') && !m.path.startsWith('\\\\?\\') && fs.existsSync(m.path) && path.basename(m.path) === exe('reidm-host'), path.join(BIN, exe('reidm-host')), m.path);
    if (b === 'firefox') same(`${b}: it lets reIDM's extension in, and no other`, m.allowed_extensions, [FIREFOX_ID]);
    else same(`${b}: it lets reIDM's extension in, and no other`, m.allowed_origins, [ORIGIN]);
  }
  r = tool('reidm', ['uninstall-host']);
  check('uninstall-host works again', r.code === 0, 'code 0', r);
  same('and nothing of it is left', all(), none);
});

/** Speak to the helper as a browser does: a length and JSON, each way; then the pipe is closed. */
function askHost(message, argv = [ORIGIN, ...(WIN ? ['--parent-window=0'] : [])]) {
  return new Promise((resolve) => {
    const p = spawn(path.join(BIN, exe('reidm-host')), argv, { env, stdio: ['pipe', 'pipe', 'pipe'] });
    let got = Buffer.alloc(0);
    let err = '';
    const done = (r) => { clearTimeout(timer); resolve({ ...r, err, code: p.exitCode }); };
    const timer = setTimeout(() => { p.kill(); done({ failed: 'no answer in 40 s' }); }, 40000);
    p.on('error', (e) => done({ failed: e.message }));
    p.stderr.on('data', (d) => (err += d));
    p.stdin.on('error', () => {});
    p.stdout.on('data', (d) => {
      got = Buffer.concat([got, d]);
      if (got.length >= 4 && got.length >= 4 + got.readUInt32LE(0)) p.stdin.end();
    });
    p.on('exit', () => {
      try {
        done({ reply: JSON.parse(got.subarray(4, 4 + got.readUInt32LE(0)).toString()), left: got.length - 4 - got.readUInt32LE(0) });
      } catch {
        done({ failed: `not an answer: ${got.toString('hex').slice(0, 80) || 'nothing at all'}` });
      }
    });
    const body = Buffer.from(JSON.stringify(message));
    const head = Buffer.alloc(4);
    head.writeUInt32LE(body.length);
    p.stdin.write(Buffer.concat([head, body]));
  });
}

await about('The helper, spoken to as a browser does', async () => {
  await service();
  let r = await askHost({ cmd: 'ping' });
  same('it knows that reIDM runs', r.reply ?? r, { ok: true, running: true, version });
  same('and says nothing besides', r.left, 0);
  await stopService();
  r = await askHost({ cmd: 'ping' });
  same('and that it doesn\'t', r.reply ?? r, { ok: true, running: false, version });
  r = await askHost({ cmd: 'launch' });
  same('it starts reIDM', r.reply ?? r, { ok: true, started: true, version });
  await sleep(2000);
  same('which outlives it', (await answers())?.version, version);
  r = await askHost({ cmd: 'ping' }, ['someone else']);
  check('somebody who is no extension gets no answer', !!r.failed && r.code !== 0, 'an end with another code than 0, and no answer', r);
  await service();
  await stopService();
});

// ── the window ───────────────────────────────────────────────────────────

const guiPrefs = path.join(data, 'gui.json');
/** Open the window, watch it for 20 seconds, and close it. */
async function windowRun(name, argv) {
  // As somebody who has used reIDM before: no welcome, no question on closing, and closed when it closes.
  const prefs = fs.existsSync(guiPrefs) ? JSON.parse(fs.readFileSync(guiPrefs, 'utf8')) : {};
  fs.writeFileSync(guiPrefs, JSON.stringify({ ...prefs, welcomed: true, close_explained: true, tray: false, look_for_updates: false }));
  const p = start('reidm-gui', argv, { as: `window ${name}` });
  const upFor = Date.now();
  const alive = () => { if (over(p)) throw new Error(`${how(p)} after ${Math.round((Date.now() - upFor) / 1000)} s; it said: ${p.said.slice(-1500) || 'nothing'}`); };
  try {
    // It starts the service, and then asks it for the list, which counts as a window that is up.
    await until('the service the window starts', () => { alive(); return ping(); }, 60000);
    token = fs.readFileSync(path.join(data, 'api-token'), 'utf8').trim();
    const shown = () => api('POST', '/api/window/show').then((r) => r.body.window === true);
    const up = await until('the window asks for the list', () => { alive(); return shown(); }, 60000).catch((e) => e.message);
    check(`${name}: the window comes up`, up === true, 'a window that asks the service for its list', up);
    await sleep(Math.max(0, 20000 - (Date.now() - upFor)));
    check(`${name}: it is there after 20 seconds`, !over(p), 'it is running', `${how(p)}; it said: ${p.said.slice(-1500) || 'nothing'}`);
    if (!over(p)) check(`${name}: and still answers`, await shown(), 'it asks for the list', 'it hasn\'t asked for 15 seconds: frozen, or showing a message instead');
    screenshot(`window ${name}`);
    if (over(p)) return;
    const asked = askToClose(p.pid);
    await until('the window has closed', () => over(p), 20000).catch(() => {});
    check(`${name}: it closes when asked`, p.exitCode === 0, 'it ended with code 0', `${how(p)}; asked by: ${asked}`);
    check(`${name}: without a word of an error`, !/panicked|could not/.test(p.said), 'nothing', p.said);
    if (/can't be drawn/.test(p.said)) note(`${name}: ${/.*can't be drawn.*/.exec(p.said)[0]}`);
    check(`${name}: the downloads would go on`, !!(await answers()), 'the service still answers', 'it has gone');
  } catch (e) {
    screenshot(`window ${name}`);
    check(`${name}: the window opens`, false, 'a window', e.message);
  } finally {
    if (!over(p)) p.kill('SIGKILL');
    await until('the window has gone', () => over(p), 10000).catch(() => {});
    await stopService().catch(() => {});
  }
}

if (!WIN && !MAC && !process.env.DISPLAY && !process.env.WAYLAND_DISPLAY) {
  part = 'The window';
  note('there is no screen: run this under xvfb-run to have the window looked at');
} else {
  await about('The window', () => windowRun('as it is', []));
  // Each way to draw it that this system has; the one it came up with first was among them, or the
  // one that took over from it, as on GitHub's Windows machines, which have no OpenGL.
  const ways = /here there is (.+)/.exec(tool('reidm-gui', ['--renderer', '?']).out)?.[1].trim().split(', ') ?? [];
  await about('The ways to draw it', async () => {
    check('the window says what it can be drawn with', ways.includes('opengl') && ways.length >= (WIN ? 3 : MAC ? 2 : 1), WIN ? 'opengl, direct3d, software' : MAC ? 'opengl, metal' : 'opengl', ways);
    const now = JSON.parse(fs.readFileSync(guiPrefs, 'utf8')).draw_with ?? 'opengl';
    say(`      it was drawn with ${now}`);
    for (const w of ways.filter((x) => x !== 'opengl')) await windowRun(`drawn with ${w}`, ['--renderer', w]);
  });
  if (ways.length > 1) {
    await about('A driver that ended the window', async () => {
      // As a start leaves things when the driver ends or freezes the program in its first seconds.
      fs.writeFileSync(guiPrefs, JSON.stringify({ ...JSON.parse(fs.readFileSync(guiPrefs, 'utf8')), draw_with: 'opengl' }));
      fs.writeFileSync(path.join(data, 'gui-drawing'), 'opengl');
      await windowRun('after a crash', []);
      same('it is drawn with the next way', JSON.parse(fs.readFileSync(guiPrefs, 'utf8')).draw_with, ways[1]);
      check('which has proved to work', !fs.existsSync(path.join(data, 'gui-drawing')), 'no note of a start under way', listed(data));
    });
  }
}

// ── the keyboard ─────────────────────────────────────────────────────────

/** Whose window has the keyboard, by process, and whether `pid` has a window to be seen. */
function windows(pid) {
  if (WIN) {
    const r = powershell(`Add-Type @'
using System; using System.Runtime.InteropServices;
public class W {
  public delegate bool F(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool EnumWindows(F f, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr h);
  public static string Look(uint pid) {
    uint front; GetWindowThreadProcessId(GetForegroundWindow(), out front); bool seen = false;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h) && GetWindowTextLength(h) > 0) seen = true; return true; }, IntPtr.Zero);
    return front + " " + seen;
  }
}
'@
[W]::Look(${pid})`);
    const m = /^(\d+) (True|False)$/m.exec(r.out);
    if (!m) throw new Error(`Windows didn't say which window is in front: ${short(r)}`);
    return { front: Number(m[1]), seen: m[2] === 'True' };
  }
  const r = spawnSync('osascript', ['-l', 'JavaScript', '-e', `ObjC.import('AppKit'); ObjC.import('CoreGraphics');
    const l = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
    JSON.stringify({ front: $.NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier, seen: l.some((w) => w.kCGWindowOwnerPID === ${pid} && w.kCGWindowLayer === 0) })`], { encoding: 'utf8', timeout: 30000 });
  try {
    return JSON.parse(r.stdout);
  } catch {
    throw new Error(`macOS didn't say which window is in front: ${short(`${r.stdout}${r.stderr}`)}`);
  }
}
/** Close the window of `pid` into the notification area, as its X does; not ending the program. */
function closeToTray(pid) {
  if (WIN) return askToClose(pid);
  const r = spawnSync('osascript', ['-e', `tell application "System Events" to tell (first process whose unix id is ${pid})`, '-e', 'set frontmost to true', '-e', 'delay 1', '-e', 'keystroke "w" using command down', '-e', 'end tell'], { encoding: 'utf8', timeout: 30000 });
  return `${r.stdout}${r.stderr}`.trim();
}

if (WIN || MAC) {
  await about('A window that comes up by itself', async () => {
    const prefs = fs.existsSync(guiPrefs) ? JSON.parse(fs.readFileSync(guiPrefs, 'utf8')) : {};
    fs.writeFileSync(guiPrefs, JSON.stringify({ ...prefs, welcomed: true, close_explained: true, tray_notified: true, tray: true, close_to_tray: true, watch_clipboard: true, look_for_updates: false }));
    const p = start('reidm-gui', [], { as: 'window in the tray' });
    let other = null;
    try {
      await until('the window is there', () => { if (over(p)) throw new Error(`${how(p)}: ${p.said.slice(-800)}`); return windows(p.pid).seen; }, 90000);
      await sleep(5000);
      const asked = closeToTray(p.pid);
      const hidden = await until('it has gone into the notification area', () => !over(p) && !windows(p.pid).seen, 20000).catch(() => false);
      if (!hidden) return note(`the window could not be sent to the notification area here (${asked || how(p)}), so what comes up from there wasn't looked at`);
      // Somebody at work in another program.
      if (WIN) {
        other = spawn('notepad.exe', [], { stdio: 'ignore' });
        await sleep(3000);
        powershell(`$s = New-Object -ComObject WScript.Shell; $s.SendKeys('%'); [void]$s.AppActivate(${other.pid})`);
      } else {
        spawnSync('open', ['-a', 'TextEdit', '-n']);
      }
      await sleep(4000);
      const before = windows(p.pid);
      if (before.front === p.pid || (other && before.front !== other.pid)) return note(`no other program could be brought to the front here (${short(before)})`);
      const link = url('/small.bin?copied');
      if (WIN) powershell(`Set-Clipboard -Value '${link}'`);
      else spawnSync('pbcopy', [], { input: link });
      const seen = await until('it comes up for a copied link', () => windows(p.pid).seen, 40000).catch((e) => e.message);
      check('it comes up for a copied link', seen === true, 'a window to be seen', seen);
      await sleep(2000);
      const after = windows(p.pid);
      screenshot('window that came up by itself');
      same('and the keyboard stays where it was', after.front, before.front);
    } finally {
      if (!over(p)) p.kill('SIGKILL');
      if (other) other.kill();
      else if (MAC) spawnSync('pkill', ['-x', 'TextEdit']);
      await until('the window has gone', () => over(p), 10000).catch(() => {});
      await stopService().catch(() => {});
      fs.writeFileSync(guiPrefs, JSON.stringify(prefs));
    }
  });
}

// ── the rest ─────────────────────────────────────────────────────────────

await about('A portable copy', async () => {
  tool('reidm', ['uninstall-host']);
  const dir = path.join(run, 'a stick ü', 'reIDM');
  fs.mkdirSync(dir, { recursive: true });
  for (const p of ['reidm', 'reidm-host', 'reidm-gui']) fs.copyFileSync(path.join(BIN, exe(p)), path.join(dir, exe(p)));
  fs.writeFileSync(path.join(dir, 'portable'), 'This copy keeps its settings, list and downloads in this folder.');
  const own = { ...env, REIDM_UI_PORT: String(PORTABLE_UI) };
  delete own.REIDM_DATA_DIR;
  const p = start('reidm', ['daemon'], { as: 'portable service', environment: own, dir });
  try {
    await until('the portable copy\'s service answers', () => { if (over(p)) throw new Error(`${how(p)}: ${p.said.slice(-800)}`); return ping(PORTABLE_UI); });
    const its = path.join(dir, 'data');
    check('it keeps its data beside itself', fs.existsSync(path.join(its, 'api-token')), `api-token in ${its}`, listed(its));
    const t = fs.readFileSync(path.join(its, 'api-token'), 'utf8').trim();
    const settings = (await api('GET', '/api/settings', undefined, PORTABLE_UI, t)).body;
    check('it downloads into its own folder', settings.default_dir?.startsWith(dir + path.sep), `a folder in ${dir}`, settings.default_dir);
    await api('POST', '/api/settings', { min_free_space_mib: 0 }, PORTABLE_UI, t);
    const added = await api('POST', '/api/downloads', { url: url('/small.bin?portable') }, PORTABLE_UI, t);
    const it = await until('its download has ended', async () => { const x = (await api('GET', `/api/downloads/${added.body.id}`, undefined, PORTABLE_UI, t)).body; return ['Done', 'Failed'].includes(x.status?.state) ? x : null; });
    whole('its download', it, SMALL);
    same('it tells no browser of itself', Object.fromEntries(BROWSERS.map((b) => [b, manifestOf(b)])), Object.fromEntries(BROWSERS.map((b) => [b, null])));
    await api('POST', '/api/shutdown', undefined, PORTABLE_UI, t);
    await until('it has ended', () => over(p), 30000).catch(() => {});
    same('it ends when told to', p.exitCode, 0);
  } finally {
    if (!over(p)) p.kill('SIGKILL');
  }
});

if (args.includes('--video')) {
  await about('A video, with the real yt-dlp', async () => {
    await service();
    // One that is on this computer would be used in place of reIDM's own.
    const before = (await api('GET', '/api/tools')).body.tools?.find((t) => t.name === 'yt-dlp');
    if (!before?.path) {
      await api('POST', '/api/tools/update', {});
      const got = await until('yt-dlp has been fetched', async () => {
        const t = (await api('GET', '/api/tools')).body;
        const y = t.tools.find((x) => x.name === 'yt-dlp');
        return !t.updating && (y.version || y.error) ? y : null;
      }, 300000).catch((e) => ({ error: e.message }));
      if (!got.version) return note(`yt-dlp could not be had from GitHub, so no video was tried: ${got.error}`);
      say(`      yt-dlp ${got.version}, ${got.path}`);
    }
    const it = await ended(await add({ url: url('/watch'), media: { format: 'best' } }), 300000);
    if (whole('the video', it, CLIP)) check('it is named after its page', /A small clip/.test(path.basename(it.path)), '… A small clip ….mp4', path.basename(it.path));
  });
}

// ── the end ──────────────────────────────────────────────────────────────

await about('Leaving nothing behind', async () => {
  await service();
  await stopService();
  if (svc) await until('the service has ended', () => over(svc), 15000).catch(() => {});
  check('the service ends when told to', !svc || svc.exitCode === 0, 'code 0', svc && how(svc));
  const r = tool('reidm', ['uninstall-host']);
  check('the browsers are told that it has gone', r.code === 0 && BROWSERS.every((b) => manifestOf(b) === null), 'no registration', r);
});
for (const p of started) if (!over(p)) p.kill('SIGKILL');
for (const f of listed(data)) {
  // Not the token, nor the list; what helps to find out what went wrong.
  if (/\.log(\.1)?$/.test(f)) fs.copyFileSync(path.join(data, f), path.join(out, `data ${f}`));
}
site.close();
site.closeAllConnections();
say(`\n${passed} passed, ${failures.length} failed${notes.length ? `, ${notes.length} not to be seen here` : ''}`);
for (const n of notes) say(` ·  ${n}`);
for (const f of failures) say(` ✗  ${f}`);
say(`logs and pictures: ${out}`);
if (!failures.length && !out.startsWith(run + path.sep)) fs.rmSync(run, { recursive: true, force: true, maxRetries: 5 });
logFile.end(() => process.exit(failures.length ? 1 : 0));
