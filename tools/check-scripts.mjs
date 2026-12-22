#!/usr/bin/env node
// Does every piece of JavaScript in the repository parse? The extension's files, the tools, and
// the scripts inside the pages the service serves (crates/reidm/assets/*.html), which no
// compiler ever looks at: one stray quote there once shipped as a web view that did nothing.
//
//   node tools/check-scripts.mjs
//
// Needs Node only. Exits non-zero if anything doesn't parse.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'reidm-scripts-'));
let failed = 0;
let checked = 0;

function parses(file, name) {
  checked++;
  const r = spawnSync(process.execPath, ['--check', file], { encoding: 'utf8' });
  if (r.status !== 0) {
    failed++;
    console.error(`FAIL ${name}\n${r.stderr.split('\n').filter((l) => l.length < 300).slice(0, 6).join('\n')}`);
  }
}

for (const dir of ['extension', 'tools']) {
  for (const f of fs.readdirSync(path.join(root, dir), { recursive: true })) {
    if (/\.m?js$/.test(f)) parses(path.join(root, dir, f), `${dir}/${f}`);
  }
}
const assets = path.join(root, 'crates/reidm/assets');
for (const f of fs.readdirSync(assets).filter((f) => f.endsWith('.html'))) {
  const scripts = [...fs.readFileSync(path.join(assets, f), 'utf8').matchAll(/<script>([\s\S]*?)<\/script>/g)];
  if (!scripts.length) {
    failed++;
    console.error(`FAIL ${f}: no script found in it`);
  }
  scripts.forEach((m, i) => {
    const file = path.join(tmp, `${f}-${i}.js`);
    fs.writeFileSync(file, m[1]);
    parses(file, `crates/reidm/assets/${f}`);
  });
}
fs.rmSync(tmp, { recursive: true, force: true });
console.log(`${checked - failed}/${checked} scripts parse`);
process.exit(failed ? 1 : 0);
