// Firefox exposes `browser.*` with promises and `chrome.*` with callbacks. The shared extension
// code is written for Chrome's MV3 shape: some calls are awaited, some take a callback and read
// `runtime.lastError`. This shim wraps Firefox's `browser` so both styles work, under one name
// (`reidmApi`) that the Firefox build substitutes for `chrome`.
//
// Event objects (`runtime.onMessage`, `downloads.onCreated`, …) are returned untouched: wrapping
// them would break addListener's identity checks. Functions that return a value (getURL,
// getManifest, connect) keep returning it; promises are returned when no callback was given.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

export const SHIM = String.raw`/* Firefox: Chrome-style callbacks and browser.* promises under one name. */
var reidmApi = globalThis.reidmApi || (globalThis.reidmApi = (() => {
  const b = globalThis.browser;
  if (!b) return globalThis.chrome;
  let lastError;
  const isEvent = (v) => v && typeof v === 'object' && typeof v.addListener === 'function' && typeof v.removeListener === 'function';
  const wrap = (ns) => new Proxy(ns, {
    get(t, k) {
      if (k === 'lastError') return lastError;
      const v = t[k];
      if (typeof v === 'function') {
        return function () {
          const args = Array.prototype.slice.call(arguments);
          const cb = typeof args[args.length - 1] === 'function' ? args.pop() : null;
          let r;
          try {
            r = v.apply(t, args);
          } catch (e) {
            if (cb) {
              lastError = e;
              try { cb(undefined); } finally { lastError = undefined; }
              return;
            }
            throw e;
          }
          if (r && typeof r.then === 'function') {
            if (cb) {
              r.then(
                function (x) { lastError = undefined; cb(x); },
                function (e) { lastError = e; try { cb(undefined); } finally { lastError = undefined; } }
              );
              return;
            }
            return r;
          }
          if (cb) { cb(r); return; }
          return r;
        };
      }
      if (v && typeof v === 'object' && !isEvent(v)) return wrap(v);
      return v;
    },
    set(t, k, v) { t[k] = v; return true; }
  });
  return wrap(b);
})());
`;

/** A script of the extension's as the Firefox build ships it. */
export const forFirefox = (code) => `${SHIM}\n${code.replace(/\bchrome\./g, 'reidmApi.')}`;

/** Both call styles of the shim, then the background script's own handling of downloads. */
export async function selfTest(extension) {
  return [...(await shimTest()), ...(await downloadsTest(extension))];
}

/** A tiny fake of the Firefox APIs the extension uses, to prove both call styles work. */
function shimTest() {
  const fake = {
    runtime: {
      getURL: (p) => `moz-extension://x/${p}`,
      sendMessage: async (m) => ({ ok: true, got: m }),
      onMessage: { addListener() {}, removeListener() {} },
    },
    downloads: {
      pause: async (id) => id,
      onCreated: { addListener() {}, removeListener() {} },
    },
    storage: { local: { get: async () => ({ a: 1 }) } },
  };
  // The shim reads the real global `browser`, as it does in Firefox; stand one up for the test.
  const prevBrowser = globalThis.browser;
  const prevApi = globalThis.reidmApi;
  globalThis.browser = fake;
  delete globalThis.reidmApi;
  return (async () => {
    try {
      const api = new Function(`${SHIM}\nreturn reidmApi;`)();
      const out = [];
      const assert = (ok, what) => { if (!ok) throw new Error(`shim self-test: ${what}`); out.push(what); };
      assert(api.runtime.getURL('a.js') === 'moz-extension://x/a.js', 'sync getURL keeps its value');
      assert(typeof api.runtime.onMessage.addListener === 'function', 'events are passed through');
      assert((await api.storage.local.get()).a === 1, 'promises are returned when awaited');
      const sent = await api.runtime.sendMessage({ x: 1 });
      assert(sent.ok === true, 'promise results are kept');
      let seen;
      api.downloads.pause(7, (v) => { seen = v; });
      await new Promise((r) => setTimeout(r, 0));
      assert(seen === 7, 'a callback is called with the result');
      return out;
    } finally {
      globalThis.browser = prevBrowser;
      globalThis.reidmApi = prevApi;
    }
  })();
}

// ── the background script against a fake Firefox ────────────────────────
//
// What becomes of a download in Firefox can't be tested in the Chromium suite: a pause there is a
// cancel, `resume` works only when part of the file is already on disk and settles only when the
// whole of it is, a paused download is "interrupted", and unknown properties are errors. The fake
// does those things as Firefox's own `ext-downloads.js` does; everything else about it is empty.

const event = () => {
  const listeners = [];
  return { addListener: (f) => listeners.push(f), removeListener() {}, hasListener: () => false, fire: (...a) => listeners.forEach((f) => f(...a)) };
};

function storageArea(data) {
  return {
    async get(want) {
      if (want == null) return { ...data };
      if (typeof want === 'string') return want in data ? { [want]: data[want] } : {};
      return Object.fromEntries(Object.entries(want).map(([k, v]) => [k, k in data ? data[k] : v]));
    },
    async set(o) { Object.assign(data, o); },
    async remove(keys) { for (const k of [].concat(keys)) delete data[k]; },
  };
}

/** Refuse an object with a property Firefox doesn't know, as its schemas do. */
function onlyKnown(options, known) {
  for (const k of Object.keys(options)) if (!known.includes(k)) throw new Error(`Unexpected property "${k}"`);
}

/**
 * Run the background script once. `item` is a download Firefox has; `partial` says whether part of
 * it is on disk when it is paused; `refuse` is reIDM's refusal once it is, `lookRefuse` before that (null
 * from a reIDM that can't look); `ping` is what else it says of itself; `restart: false` makes Firefox
 * unable to start a download; `held` is a record an earlier run left. Returns what was asked of
 * the browser and of reIDM.
 */
async function runBackground(extension, { item, options = {}, partial = false, refuse = null, lookRefuse = '', ping = {}, restart = true, held = null, stored = {}, until }) {
  const did = { resumed: 0, paused: 0, looked: [], downloads: [], erased: [], added: [], notified: [], local: {}, session: {} };
  Object.assign(did.local, stored);
  if (held) did.local[`reidm-pending:${item.id}`] = { url: item.url, paused: true, instance: 'an earlier one', at: 0, ...held };
  const listed = new Map([[item.id, item]]);
  const get = (id) => {
    if (!listed.has(id)) throw new Error(`Invalid download id ${id}`);
    return listed.get(id);
  };
  const downloads = {
    onCreated: event(),
    async pause(id) {
      const d = get(id);
      did.paused++;
      if (d.state !== 'in_progress') throw new Error(`Download ${id} cannot be paused since it is in state ${d.state}`);
      Object.assign(d, { state: 'interrupted', paused: partial });
    },
    async resume(id) {
      const d = get(id);
      if (!d.paused) throw new Error(`Download ${id} cannot be resumed`);
      did.resumed++;
      Object.assign(d, { state: 'in_progress', paused: false });
      return new Promise(() => {}); // settles when the whole file has arrived
    },
    async download(options) {
      onlyKnown(options, ['allowHttpErrors', 'body', 'conflictAction', 'cookieStoreId', 'filename', 'headers', 'incognito', 'method', 'saveAs', 'url']);
      if (!restart) throw new Error('the browser is out of sorts');
      did.downloads.push(options);
      return 99;
    },
    async cancel(id) { Object.assign(get(id), { state: 'interrupted', paused: false }); },
    async erase({ id }) { if (listed.delete(id)) did.erased.push(id); },
    async search({ id }) { return listed.has(id) ? [{ ...listed.get(id) }] : []; },
  };
  const nothing = async () => {};
  const browser = {
    runtime: {
      id: 'reidm@zektopic.in',
      getURL: (p) => `moz-extension://x/${p}`,
      getManifest: () => ({ version: '0' }),
      sendNativeMessage: async () => ({ ok: false }),
      onMessage: event(), onConnect: event(), onInstalled: event(), onStartup: event(),
    },
    storage: { sync: storageArea({ askBeforeDownload: false, ...options }), local: storageArea(did.local), session: storageArea(did.session), onChanged: event() },
    downloads,
    cookies: {
      getAllCookieStores: async () => [{ id: 'firefox-default', tabIds: [1] }, { id: 'firefox-container-2', tabIds: [2] }],
      getAll: async ({ storeId }) => [{ name: 'account', value: storeId || 'firefox-default', path: '/', sameSite: 'lax' }],
    },
    notifications: {
      async create(id, options) {
        onlyKnown(options, ['type', 'iconUrl', 'appIconMaskUrl', 'title', 'message', 'contextMessage', 'priority', 'eventTime', 'buttons', 'imageUrl', 'items', 'progress', 'isClickable']);
        did.notified.push(`${options.title}: ${options.message}`);
      },
    },
    webRequest: Object.fromEntries(['onBeforeRequest', 'onResponseStarted', 'onCompleted', 'onErrorOccurred'].map((k) => [k, event()])),
    tabs: { query: async () => [], onRemoved: event(), onUpdated: event(), onCreated: event() },
    windows: { onRemoved: event() },
    action: { setBadgeText: nothing, setBadgeBackgroundColor: nothing },
    alarms: { create: nothing, onAlarm: event() },
    contextMenus: { onClicked: event() },
    scripting: { getRegisteredContentScripts: async () => [], registerContentScripts: nothing },
  };
  /** The reIDM service, as far as this goes. */
  const service = async (url, init) => {
    const reply = (status, body) => ({ ok: status === 200, status, json: async () => body });
    if (url.includes('/ext/look')) {
      if (lookRefuse === null) return reply(404, {});
      did.looked.push({ ...JSON.parse(init.body), pausedBefore: did.paused });
      return lookRefuse ? reply(400, { ok: false, error: lookRefuse }) : reply(200, { ok: true });
    }
    if (!url.includes('/ext/add')) return reply(200, { version: '0', ...ping });
    did.added.push(JSON.parse(init.body));
    return refuse ? reply(400, { ok: false, error: refuse }) : reply(200, { ok: true, id: 1, outcome: 'new' });
  };
  const quiet = Object.fromEntries(['log', 'info', 'debug', 'warn', 'error'].map((k) => [k, () => {}]));
  // The script's own long timers must not keep this process waiting.
  const timer = (fn, ms) => setTimeout(fn, ms).unref();
  const context = vm.createContext({ browser, fetch: service, console: quiet, setTimeout: timer, clearTimeout, crypto, URL, URLSearchParams, AbortController, navigator: { userAgent: 'Firefox' } });
  const source = (name) => forFirefox(fs.readFileSync(path.join(extension, name), 'utf8').replace(/^import '\.\/defaults\.js';$/m, ''));
  vm.runInContext(source('defaults.js'), context);
  vm.runInContext(source('service-worker.js'), context);
  if (!held) downloads.onCreated.fire({ ...item });
  for (let i = 0; i < 60 && !until(did); i++) await new Promise((r) => setTimeout(r, 50));
  // A little longer: what must not happen would happen now.
  await new Promise((r) => setTimeout(r, 200));
  did.recent = (did.session['reidm-recent-captures'] || [])[0] || {};
  did.pending = Object.keys(did.local).filter((k) => k.startsWith('reidm-pending:')).length;
  did.item = listed.get(item.id);
  return did;
}

async function downloadsTest(extension = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../extension')) {
  const file = () => ({ id: 7, url: 'https://files.example/report.zip', referrer: 'https://site.example/page?id=7#key=SECRET', filename: '/home/u/Downloads/report.zip', state: 'in_progress', paused: false, mime: 'application/zip', totalBytes: 5000, incognito: false, cookieStoreId: 'firefox-container-2' });
  const out = [];
  const wrong = [];
  const check = (what, ok, did) => (ok ? out.push(what) : wrong.push(`${what}: ${JSON.stringify(did)}`));
  const settled = (d) => d.recent || (d.session['reidm-recent-captures'] || []).length > 0;
  let did;

  did = await runBackground(extension, { item: file(), refuse: 'no', until: settled });
  const [again] = did.downloads;
  check('refused before any of it was on disk: Firefox starts it again, once',
    did.downloads.length === 1 && again.url === file().url && again.filename === 'report.zip' && again.cookieStoreId === 'firefox-container-2' && again.headers[0].value === 'https://site.example/' && did.erased.includes(7) && !did.pending, did);
  check('and that is said to have stayed with the browser', !!did.recent.error && !did.recent.nothing && did.notified.some((n) => /browser kept/.test(n)), did);

  did = await runBackground(extension, { item: file(), partial: true, refuse: 'no', until: settled });
  check('refused with part of it on disk: resumed, not started again', did.resumed === 1 && !did.downloads.length && did.item.state === 'in_progress' && !did.pending && !did.recent.nothing, did);

  did = await runBackground(extension, { item: file(), refuse: 'no', restart: false, until: settled });
  check('refused and not to be started again: the user hears that nobody has it', did.recent.nothing === true && did.notified.some((n) => /nobody/.test(n)) && !!did.item, did);

  did = await runBackground(extension, { item: file(), until: settled });
  check('taken: Firefox’s copy is removed', did.recent.outcome === 'new' && !did.item && !did.downloads.length && !did.resumed, did);
  check('taken: reIDM is told what Firefox knows of the file', did.added.length === 1 && did.added[0].refuse_html === true && did.added[0].expect_size === 5000, did);
  check('taken: reIDM gives up on its check before the extension gives up on reIDM', did.added.length === 1 && did.added[0].within_ms === 24000, did);
  check('taken: Firefox names the whole page, and another site gets only its site', did.added.length === 1 && did.added[0].referer === 'https://site.example/', did);
  check('taken: with the cookies of the container it was started in', did.added.length === 1 && did.added[0].cookie === 'account=firefox-container-2', did);

  did = await runBackground(extension, { item: { ...file(), state: 'complete' }, until: () => false });
  check('a file that has already arrived is not fetched a second time', !did.added.length && !did.erased.length && !did.pending, did);

  // A link that works once: the browser has used it, and a pause would be the end of it.
  did = await runBackground(extension, { item: file(), lookRefuse: 'the link has expired', until: settled });
  check('a link reIDM can’t have: Firefox’s download is never touched',
    did.looked.length === 1 && !did.paused && !did.added.length && !did.downloads.length && did.item.state === 'in_progress' && !!did.recent.error && !did.recent.nothing && !did.pending, did);
  did = await runBackground(extension, { item: file(), until: settled });
  check('reIDM looks before Firefox’s download is paused, with the same sign-in', did.looked.length === 1 && did.looked[0].pausedBefore === 0 && did.paused === 1 && did.looked[0].cookie === 'account=firefox-container-2' && did.looked[0].refuse_html === true && did.recent.outcome === 'new', did);
  did = await runBackground(extension, { item: file(), lookRefuse: null, until: settled });
  check('a reIDM that can’t look yet: as before', did.paused === 1 && did.added.length === 1 && did.recent.outcome === 'new', did);

  // Torrents switched off in reIDM. Said by the first answer, and known to the next background page.
  const torrent = (more) => ({ ...file(), url: 'https://files.example/a.torrent', filename: '/home/u/Downloads/a.torrent', mime: 'application/x-bittorrent', ...more });
  did = await runBackground(extension, { item: torrent(), ping: { torrents: false }, stored: { 'reidm-status': { up: true, torrents: false } }, until: settled });
  check('torrents off in reIDM: a .torrent file stays with the browser', !did.paused && !did.looked.length && !did.added.length && /torrents/.test(did.recent.kept) && did.item.state === 'in_progress', did);
  did = await runBackground(extension, { item: torrent(), ping: { torrents: true }, until: settled });
  check('torrents on: it is taken', did.added.length === 1 && did.recent.outcome === 'new', did);

  // Firefox says -1 until the server has answered.
  const unknown = (d) => ({ ...file(), get totalBytes() { return this.looked++ < 2 ? -1 : d; }, looked: 0 });
  did = await runBackground(extension, { item: unknown(5000), options: { minSizeKB: 100 }, until: settled });
  check('smaller than the setting, which Firefox knows a moment later: left alone', !did.added.length && did.recent.setting === 'minSizeKB' && did.item.state === 'in_progress', did);
  did = await runBackground(extension, { item: unknown(500000), options: { minSizeKB: 100 }, until: settled });
  check('larger than the setting, which Firefox knows a moment later: taken', did.added.length === 1 && did.added[0].expect_size === 500000, did);

  // The background page stopped while it held a download, and starts again.
  const held = (paused) => ({ ...file(), state: 'interrupted', paused });
  const given = (d) => !Object.keys(d.local).some((k) => k.startsWith('reidm-pending:'));
  did = await runBackground(extension, { item: held(true), held: { stage: 'asking' }, until: given });
  check('held when the background page stopped: resumed', did.resumed === 1 && !did.downloads.length && !did.pending, did);
  did = await runBackground(extension, { item: held(false), held: { stage: 'asking' }, until: given });
  check('held with nothing on disk when it stopped: started again', did.downloads.length === 1 && !did.pending, did);
  did = await runBackground(extension, { item: held(true), held: { stage: 'taken' }, until: given });
  check('taken when it stopped: removed, not brought back', did.erased.includes(7) && !did.resumed && !did.downloads.length && !did.pending, did);

  if (wrong.length) throw new Error(`the Firefox background script:\n  ${wrong.join('\n  ')}`);
  return out;
}
