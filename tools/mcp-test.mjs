#!/usr/bin/env node
// End-to-end test of `reidm mcp`, as an AI agent uses it: over stdin/stdout, against a
// throw-away reIDM service (API on 61902) that `reidm mcp` has to start itself, and a local site.
//
//   1. the MCP handshake, and the eleven tools listed with their schemas;
//   2. the first tool call starts reIDM's service;
//   3. add_download of two files, wait_for_download until done, byte for byte;
//   4. list_downloads (finished, search), get_download;
//   5. a slow download: pause_downloads, resume_downloads, set_speed_limit, get_status;
//   6. remove_downloads keeps the file; a bad link is reported as a tool error;
//   7. (--sdk <dir with node_modules/@modelcontextprotocol/sdk>) the official MCP client
//      connects, lists the tools and calls one.
//
// Usage: cargo build -p reidm && node tools/mcp-test.mjs [--sdk <dir>]
// Linux and macOS. KEEP=1 keeps the work folder. Exits non-zero if any check fails.

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath, pathToFileURL } from 'node:url';

const args = Object.fromEntries(process.argv.slice(2).reduce((acc, a, i, all) => (a.startsWith('--') ? [...acc, [a.slice(2), all[i + 1]]] : acc), []));
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const BIN = path.resolve(args.bin || path.join(ROOT, 'target/debug'));
const UI_PORT = 61902;
const SITE_PORT = 18991;
const SITE = `http://127.0.0.1:${SITE_PORT}`;
const WORK = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-mcp-'));
const DATA = path.join(WORK, 'data');
const DL = path.join(WORK, 'dl');
fs.mkdirSync(DATA, { recursive: true });
fs.mkdirSync(DL, { recursive: true });
const env = { ...process.env, REIDM_DATA_DIR: DATA, REIDM_UI_PORT: String(UI_PORT), RUST_LOG: 'reidm=warn' };

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
const check = (name, ok, detail = '') => {
  results.push({ name, ok: !!ok });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
};
const portOpen = (port) => new Promise((resolve) => {
  const c = net.connect({ host: '127.0.0.1', port }, () => (c.destroy(), resolve(true)));
  c.on('error', () => resolve(false));
});

const body = (n, seed) => Buffer.from(Array.from({ length: n }, (_, i) => (i * 11 + seed) % 251));
const FILES = { '/a.bin': body(300_000, 1), '/b.bin': body(200_000, 2), '/slow.bin': body(4_000_000, 3) };
const site = http.createServer((req, res) => {
  const u = new URL(req.url, SITE);
  const data = FILES[u.pathname];
  if (!data) return res.writeHead(404), res.end();
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  const a = m ? Number(m[1]) : 0;
  const b = m && m[2] ? Math.min(Number(m[2]), data.length - 1) : data.length - 1;
  const h = { 'Accept-Ranges': 'bytes', ETag: '"v"', 'Content-Type': 'application/octet-stream', 'Content-Length': b - a + 1 };
  res.writeHead(m ? 206 : 200, m ? { ...h, 'Content-Range': `bytes ${a}-${b}/${data.length}` } : h);
  if (u.pathname !== '/slow.bin') return res.end(data.subarray(a, b + 1));
  // 100 KB/s, so there is time to pause it.
  let at = a;
  const t = setInterval(() => {
    if (res.destroyed || at > b) return clearInterval(t), res.end();
    const end = Math.min(at + 10_000, b + 1);
    res.write(data.subarray(at, end));
    at = end;
  }, 100);
  res.on('close', () => clearInterval(t));
});

/** A minimal MCP client over a child's stdio, as agents are. */
class Client {
  constructor(proc) {
    this.proc = proc;
    this.id = 0;
    this.pending = new Map();
    readline.createInterface({ input: proc.stdout }).on('line', (l) => {
      let m;
      try {
        m = JSON.parse(l);
      } catch {
        this.junk = l;
        return;
      }
      if (this.pending.has(m.id)) this.pending.get(m.id)(m), this.pending.delete(m.id);
    });
  }
  request(method, params) {
    const id = ++this.id;
    this.proc.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    return new Promise((resolve, reject) => {
      const t = setTimeout(() => reject(new Error(`no answer to ${method}`)), 60000);
      this.pending.set(id, (m) => (clearTimeout(t), resolve(m)));
    });
  }
  notify(method, params) {
    this.proc.stdin.write(JSON.stringify({ jsonrpc: '2.0', method, params }) + '\n');
  }
  async tool(name, a = {}) {
    const r = await this.request('tools/call', { name, arguments: a });
    return r.result;
  }
}

async function main() {
  await new Promise((r) => site.listen(SITE_PORT, '127.0.0.1', r));
  if (await portOpen(UI_PORT)) throw new Error(`port ${UI_PORT} is taken`);
  // The service's settings, so its downloads land in the test's folder when `reidm mcp` starts it.
  fs.writeFileSync(path.join(DATA, 'settings.json'), JSON.stringify({ default_dir: DL, connections: 4, max_concurrent: 4, sort_by_category: false }));
  const proc = spawn(path.join(BIN, 'reidm'), ['mcp'], { env, stdio: ['pipe', 'pipe', fs.openSync(path.join(WORK, 'mcp.log'), 'a')] });
  const c = new Client(proc);

  const init = await c.request('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'reidm-test', version: '1' } });
  check('the handshake answers with the protocol version and reIDM', init.result?.protocolVersion === '2025-06-18' && init.result.serverInfo.name === 'reidm', JSON.stringify(init.result?.serverInfo));
  c.notify('notifications/initialized', {});
  const tools = (await c.request('tools/list', {})).result.tools;
  check('eleven tools, each with a schema', tools.length === 11 && tools.every((t) => t.inputSchema?.type === 'object'), tools.map((t) => t.name).join(', '));

  check('reIDM is not running before the first call', !(await portOpen(UI_PORT)));
  const add = await c.tool('add_download', { urls: [`${SITE}/a.bin`, `${SITE}/b.bin`] });
  check('the first call starts reIDM and adds the files', !add.isError && (await portOpen(UI_PORT)) && add.structuredContent.downloads.length === 2, add.content[0].text.replace(/\n/g, ' | '));
  const [ida, idb] = add.structuredContent.downloads.map((d) => d.id);
  const wa = await c.tool('wait_for_download', { id: ida, timeout_seconds: 60 });
  const wb = await c.tool('wait_for_download', { id: idb, timeout_seconds: 60 });
  check('wait_for_download answers when each is done', wa.structuredContent.state === 'Done' && wb.structuredContent.state === 'Done', `${wa.content[0].text} | ${wb.content[0].text}`);
  check('… and the files are the server\'s, byte for byte', Buffer.compare(fs.readFileSync(wa.structuredContent.path), FILES['/a.bin']) === 0 && Buffer.compare(fs.readFileSync(wb.structuredContent.path), FILES['/b.bin']) === 0);
  const fin = await c.tool('list_downloads', { status: 'finished', search: 'b.bin' });
  check('list_downloads filters and searches', fin.structuredContent.downloads.length === 1 && fin.structuredContent.downloads[0].id === idb, fin.content[0].text);

  const slow = await c.tool('add_download', { urls: [`${SITE}/slow.bin`] });
  const ids = slow.structuredContent.downloads[0].id;
  await sleep(2500);
  const running = await c.tool('get_download', { id: ids });
  check('get_download reports progress and a speed', running.structuredContent.state === 'Running' && running.structuredContent.downloaded > 0, running.content[0].text);
  await c.tool('pause_downloads', { ids: [ids] });
  await sleep(1000);
  const paused = await c.tool('wait_for_download', { id: ids, timeout_seconds: 10 });
  check('pause_downloads pauses it', paused.structuredContent.state === 'Paused', paused.content[0].text);
  const lim = await c.tool('set_speed_limit', { limit: '2M' });
  const st = await c.tool('get_status', {});
  check('set_speed_limit and get_status', !lim.isError && /speed limit 2\.0 MiB\/s/.test(st.content[0].text), st.content[0].text);
  await c.tool('set_speed_limit', { limit: 'off' });
  await c.tool('resume_downloads', { ids: [ids] });
  const done = await c.tool('wait_for_download', { id: ids, timeout_seconds: 120 });
  check('resume_downloads finishes it from where it stopped, byte for byte', done.structuredContent.state === 'Done' && Buffer.compare(fs.readFileSync(done.structuredContent.path), FILES['/slow.bin']) === 0, done.content[0].text);

  const rm = await c.tool('remove_downloads', { ids: [ida] });
  const left = await c.tool('list_downloads', {});
  check('remove_downloads takes it off the list and keeps the file', !rm.isError && !left.structuredContent.downloads.some((d) => d.id === ida) && fs.existsSync(wa.structuredContent.path));
  const bad = await c.tool('add_download', { urls: ['gopher://example.com/x'] });
  check('a link reIDM can\'t download is a tool error, explained', bad.isError === true && /gopher/.test(bad.content[0].text), bad.content[0].text);
  check('nothing but protocol messages on stdout', !c.junk, c.junk);
  proc.stdin.end();

  if (args.sdk) {
    const sdk = path.resolve(args.sdk, 'node_modules/@modelcontextprotocol/sdk/dist/esm');
    const { Client: SdkClient } = await import(pathToFileURL(path.join(sdk, 'client/index.js')));
    const { StdioClientTransport } = await import(pathToFileURL(path.join(sdk, 'client/stdio.js')));
    const client = new SdkClient({ name: 'reidm-test-sdk', version: '1' });
    await client.connect(new StdioClientTransport({ command: path.join(BIN, 'reidm'), args: ['mcp'], env }));
    const listed = await client.listTools();
    const status = await client.callTool({ name: 'get_status', arguments: {} });
    check('the official MCP client connects, lists the tools and calls one', listed.tools.length === 11 && /reIDM/.test(status.content[0].text), status.content[0].text);
    await client.close();
  }
}

try {
  await main();
} catch (e) {
  check('ran to the end', false, e.stack || String(e));
} finally {
  // `reidm mcp` started the service; it is not our child.
  spawnSync('fuser', ['-k', '-TERM', `${UI_PORT}/tcp`]);
  site.close();
  await sleep(500);
  if (!process.env.KEEP) fs.rmSync(WORK, { recursive: true, force: true });
  else console.log(`kept ${WORK}`);
}
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
