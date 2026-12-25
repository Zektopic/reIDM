#!/usr/bin/env node
// Do the guides hold together? Every link between them leads to a file that is there, and to a
// heading that is in it; docs/CLI.md has a row and a section for every command of `reidm`, and
// docs/API.md names every address the service answers. A renamed heading or a new command is
// easily forgotten there, and nobody notices until a reader does.
//
//   node tools/check-docs.mjs
//
// Needs Node only. Links to other sites are not tried. Exits non-zero if anything is missing.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (f) => fs.readFileSync(path.join(root, f), 'utf8');
let failed = 0;
const fail = (what) => {
  failed++;
  console.error(`FAIL ${what}`);
};

// This repository's own files, linked to by their address on GitHub.
const HERE = /^https:\/\/(?:github\.com\/Zektopic\/reIDM\/blob|raw\.githubusercontent\.com\/Zektopic\/reIDM)\/main\//;

/** The lines of a Markdown file outside its code blocks, as `[number, text]`. */
function prose(text) {
  let fence = null;
  return text.split('\n').map((l, i) => [i + 1, l]).filter(([, l]) => {
    const mark = l.match(/^\s*(`{3,}|~{3,})/)?.[1];
    if (mark && !fence) fence = mark;
    else if (mark && mark.startsWith(fence)) fence = null;
    else return !fence;
    return false;
  });
}

/** A heading's anchor, made as GitHub makes it. */
const slug = (heading) => heading
  .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
  .replace(/[`*]/g, '')
  .trim()
  .toLowerCase()
  .replace(/[^\p{L}\p{N}\p{M}_\- ]/gu, '')
  .replace(/ /g, '-');

const anchorsOf = new Map();
function anchors(file) {
  if (!anchorsOf.has(file)) {
    const seen = new Map();
    const all = new Set();
    for (const [, l] of prose(read(file))) {
      for (const m of l.matchAll(/<a [^>]*(?:id|name)="([^"]+)"/g)) all.add(m[1]);
      const h = l.match(/^ {0,3}#{1,6}\s+(.*?)\s*#*\s*$/);
      if (!h) continue;
      const s = slug(h[1]);
      const n = seen.get(s) ?? 0;
      seen.set(s, n + 1);
      all.add(n ? `${s}-${n}` : s); // a second heading of the same words gets `-1`
    }
    anchorsOf.set(file, all);
  }
  return anchorsOf.get(file);
}

let links = 0;
function follow(file, line, target) {
  const own = HERE.test(target);
  if (!own && /^([a-z][a-z+.-]*:|\/\/)/i.test(target)) return;
  links++;
  const [to, anchor] = target.replace(HERE, '').split('#');
  const dest = to ? path.posix.normalize(path.posix.join(own ? '.' : path.posix.dirname(file), decodeURI(to))) : file;
  if (dest.startsWith('..') || !fs.existsSync(path.join(root, dest))) fail(`${file}:${line}: ${target} is not there`);
  else if (anchor && dest.endsWith('.md') && !anchors(dest).has(anchor)) fail(`${file}:${line}: ${dest} has no heading for #${anchor}`);
}

const under = (dir) => (fs.existsSync(path.join(root, dir)) ? fs.readdirSync(path.join(root, dir), { recursive: true }) : [])
  .map((f) => path.posix.join(dir, f.split(path.sep).join('/')));
const pages = [...fs.readdirSync(root), ...under('docs'), ...under('extension'), ...under('.github')].filter((f) => f.endsWith('.md'));
for (const f of pages) {
  for (const [n, l] of prose(read(f))) {
    const text = l.replace(/(`+)(?!`).*?[^`]\1(?!`)/g, (code) => (code.includes('](') ? '' : code));
    for (const m of text.matchAll(/\]\(<?([^)\s>]+)>?(?:\s+"[^"]*")?\)/g)) follow(f, n, m[1]);
    for (const m of text.matchAll(/(?:href|src)="([^"]+)"/g)) follow(f, n, m[1]);
  }
}
// Links to the guides from outside them: the issue forms, the installer, the software centres.
const others = [...under('.github').filter((f) => f.endsWith('.yml')), ...under('packaging').filter((f) => /\.(xml|iss)$/.test(f))];
for (const f of others) {
  read(f).split('\n').forEach((l, i) => {
    for (const m of l.matchAll(/https:\/\/[^\s"'<>)]+/g)) if (HERE.test(m[0])) follow(f, i + 1, m[0]);
  });
}

// Every command: a row in the table at the top, and a section.
const main = read('crates/reidm/src/main.rs');
const cmds = [...main.slice(main.indexOf('enum Cmd {')).split('\n}\n')[0].matchAll(/^ {4}([A-Z]\w*)\b(?= \{|,)/gm)]
  .map((m) => m[1].replace(/(?!^)[A-Z]/g, '-$&').toLowerCase()); // as clap names them: WhenDone is when-done
const cli = read('docs/CLI.md').split('\n');
if (cmds.length < 30) fail(`only ${cmds.length} commands found in main.rs: has its enum changed?`);
for (const c of cmds) {
  if (!cli.some((l) => l.startsWith('|') && l.split('|')[1].includes(`\`${c}\``))) fail(`docs/CLI.md: no row for \`reidm ${c}\``);
  if (!cli.some((l) => /^#{2,3} /.test(l) && l.includes(`\`${c}\``))) fail(`docs/CLI.md: no section for \`reidm ${c}\``);
}

// Every address of the API, and every action a download's address can end in.
const web = read('crates/reidm/src/web.rs');
const router = web.slice(web.indexOf('pub fn router(')).split('\n}\n')[0];
const routes = [...router.matchAll(/\.route\("([^"]+)"/g)].map((m) => m[1]);
if (routes.length < 40) fail(`only ${routes.length} addresses found in web.rs: has its router changed?`);
const actions = [...(web.match(/const ACTIONS: \[[^\]]*\] = \[([^\]]*)\]/)?.[1] ?? '').matchAll(/"([^"]+)"/g)].map((m) => `/api/downloads/{id}/${m[1]}`);
if (!actions.length) fail('no actions found in web.rs: has ACTIONS changed?');
const api = read('docs/API.md');
for (const r of [...routes, ...actions]) {
  const re = r.split('/').map((p) => (p.startsWith(':') || (p.startsWith('{') && p.endsWith('}')) ? '[^/\\s`]+' : p.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'))).join('/');
  if (!new RegExp(`${re}(?![\\w/{-])`).test(api)) fail(`docs/API.md: nothing about ${r}`);
}

console.log(`${links} links in ${pages.length + others.length} files, ${cmds.length} commands, ${routes.length + actions.length} addresses: ${failed ? `${failed} wrong` : 'all right'}`);
process.exit(failed ? 1 : 0);
