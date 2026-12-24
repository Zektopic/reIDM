// reIDM Integration — background service worker.
//
// Jobs:
//   1. Take over the downloads the browser starts, so that reIDM — not the browser — downloads
//      them. This is the extension's main job and most of this file.
//   2. Take over download links the page's content script intercepted on click, before the
//      browser has requested anything.
//   3. Watch network requests for media (HLS/DASH manifests, progressive video/audio) so the
//      popup and the quality picker can offer them, including inside cross-origin iframes.
//   4. Answer the popup, the resource grabber page and the context menus.
//
// How a browser download is taken over (Chrome's download events: `onCreated` pauses,
// `onDeterminingFilename` decides, then `downloads.cancel()` for "taken", `downloads.resume()`
// otherwise):
//
//   * Chrome does not show a download in its download bubble or shelf, does not open a "Save as"
//     dialog, and cannot finish writing the file, until the file name has been decided. An
//     extension that answers `onDeterminingFilename` asynchronously holds that decision.
//   * So the download is held there and paused, and reIDM is asked to take the URL — with the
//     browser's cookies and user agent, and with `verify`, which makes reIDM fetch the first
//     byte before saying yes.
//   * Only once reIDM has said yes is the browser's copy cancelled and erased; the user never
//     sees the browser download anything. If reIDM says no, or is not running and cannot be
//     started, the download is resumed and released exactly as it was. The failure mode is
//     "the browser downloads it", never "nobody does".
//   * Every held download is written down (`storage.local`, one key each) with the identity of
//     the worker holding it. A worker that dies mid-decision releases Chrome's hold on the name
//     (checked in a real browser: Chrome then names the file), but the download stays paused.
//     The next worker to start resumes whatever another worker left behind.
//
// Other architecture notes:
//   * Requests to 127.0.0.1 go out from *here*, never from a content script: a content script's
//     fetch carries the page's origin and would be subject to CORS, while this service worker's
//     requests carry `Origin: chrome-extension://<id>`, which reIDM accepts.
//   * Every listener is registered synchronously at the top level. Chrome wakes a service worker
//     for an event only if the listener was declared in the first run of the script; a listener
//     added after an `await` can miss the very event that woke the worker.
//   * Idle cost matters on weak PCs: the network listeners are filtered in the browser process
//     to media addresses, nothing is written to storage unless it changed, and the page-side
//     hook is registered only while media detection is on.

import './defaults.js';

const DEFAULTS = globalThis.REIDM_DEFAULTS;

/** Starts at the defaults and is corrected as soon as storage answers; handlers that decide
 *  something important `await settingsReady` first, so a worker woken by a download never
 *  acts on defaults the user has changed. */
const settings = { ...DEFAULTS };

const settingsReady = (async () => {
  try {
    Object.assign(settings, await chrome.storage.sync.get(DEFAULTS));
  } catch {
    /* keep the defaults */
  }
})();
chrome.storage.onChanged.addListener((changes, area) => {
  if (area !== 'sync') return;
  // A removed key means "back to the default", not "undefined": a cleared sync store must not
  // switch capture off or lose the port.
  for (const [k, v] of Object.entries(changes)) settings[k] = v.newValue ?? DEFAULTS[k];
  if ('sniffMedia' in changes) applySniffing();
});

const VERSION = chrome.runtime.getManifest().version;
const NATIVE_HOST = 'com.zektopic.reidm';
/** Firefox refuses calls with properties Chrome has and it doesn't, and the other way round. */
const FIREFOX = chrome.runtime.getURL('').startsWith('moz-extension:');
/** This worker's identity, written next to every download it holds; see `reconcilePending`. */
const INSTANCE = crypto.randomUUID();
/** Only a whole number can stand after `127.0.0.1:`; anything else there could name another host. */
const portOr = (port, other) => (Number.isInteger(Number(port)) && port >= 1 && port <= 65535 ? Number(port) : other);
const api = (path, port = settings.port) => `http://127.0.0.1:${portOr(port, DEFAULTS.port)}${path}`;
const isHttp = (url) => /^https?:/i.test(url || '');
const isIgnored = (url) => !url || (settings.ignore || []).some((p) => url.startsWith(p));
const errText = (e) => String((e && e.message) || e || 'unknown error');

/** How long a held download waits for an answer in the dialog before the browser gets it. */
const DIALOG_TIMEOUT_MS = 10 * 60 * 1000;
/** How long reIDM may take to accept a link (it checks the first byte within 12 s). */
const ADD_TIMEOUT_MS = 25000;
const BATCH_TIMEOUT_MS = 60000;
/** The most of a batch in one request, in links and in characters. */
const BATCH_LINKS = 200;
const BATCH_BYTES = 4 << 20;
/** How long reIDM may look at a link before it is simply added. */
const CHECK_MS = 5000;
/** A submitted form's address is remembered this long: its server may take minutes to make the
 *  file. A link to the same address stays with the browser meanwhile, which does no harm. */
const POST_MEMORY_MS = 30 * 60 * 1000;
const MAX_POSTS = 200;
/** A "let the browser have it" mark lasts this long. */
const BYPASS_MS = 15000;

function hostOf(url) {
  try {
    return new URL(url).hostname.toLowerCase();
  } catch {
    return '';
  }
}

/** `a.example.com` is skipped by an entry `example.com`. */
/** Sites where taking over is paused until the browser closes (the popup's switch). Kept in
 *  session storage, which the browser empties when it closes. */
const PAUSED_KEY = 'pausedSites';
let pausedSites = [];
const pausedReady = chrome.storage.session
  .get(PAUSED_KEY)
  .then((o) => (pausedSites = o[PAUSED_KEY] || []))
  .catch(() => {});
chrome.storage.onChanged.addListener((changes, area) => {
  if (area === 'session' && changes[PAUSED_KEY]) pausedSites = changes[PAUSED_KEY].newValue || [];
});

/** Whether the site of `url` (or a parent domain of it) is paused. */
function sitePaused(url) {
  const h = url ? hostOf(url) : '';
  return !!h && pausedSites.some((e) => h === e || h.endsWith(`.${e}`));
}

function hostSkipped(url) {
  const h = hostOf(url);
  return !!h && (settings.skipHosts || []).some((s) => {
    const e = String(s).trim().toLowerCase().replace(/^\*\./, '');
    return e && (h === e || h.endsWith(`.${e}`));
  });
}

/** The type a name ends in. `.safetensors` and `.unitypackage` are long; longer than 16 is no type but
 *  the likes of a checksum. */
function extOf(name) {
  const m = /\.([a-z0-9]{1,16})$/i.exec(String(name || '').split(/[?#]/)[0]);
  return m ? m[1].toUpperCase() : '';
}

function typeListed(name) {
  const ext = extOf(name);
  if (!ext) return false;
  const list = String(settings.fileTypes || '').toUpperCase().split(/[\s,;|]+/).filter(Boolean);
  return list.some((t) => (t.endsWith('*') ? ext.startsWith(t.slice(0, -1)) : t === ext));
}

/** Files that run as programs. A page can start one without the user asking, and reIDM saves
 *  it without the browser's download protection, so these always get the dialog. */
const PROGRAM_EXT = new Set('EXE MSI MSIX MSIXBUNDLE MSP APPX APPXBUNDLE APPINSTALLER BAT CMD COM SCR PIF CPL HTA JS JSE VBS VBE WSF WSH PS1 PSM1 REG LNK JAR APK DMG PKG APP DEB RPM APPIMAGE FLATPAKREF RUN SH DESKTOP URL SCF MSC COMMAND XLL PY'.split(' '));
/** By the name reIDM would save it under, which has no dots or spaces at its end. */
const isProgram = (name) => {
  const m = /\.([a-z0-9]+)[\s.]*$/i.exec(String(name || ''));
  return !!m && PROGRAM_EXT.has(m[1].toUpperCase());
};

/** A sensible file name for a URL, so reIDM does not have to guess. */
function nameFromUrl(url) {
  try {
    const u = new URL(url);
    const last = decodeURIComponent(u.pathname.split('/').filter(Boolean).pop() || '');
    return last || null;
  } catch {
    return null;
  }
}

const baseName = (p) => (p ? String(p).split(/[\\/]/).pop() || null : null);

/** A name that is only what a server keeps the file under: `videoplayback`, a checksum, a random id.
 *  Random letters change between capitals, small letters and digits at every other step; words
 *  written together do so at each word. */
function idOnly(name) {
  const stem = String(name || '').replace(/\.[a-z0-9]{1,16}$/i, '');
  if (/^(videoplayback|[0-9a-f]{16,}|[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12})$/i.test(stem)) return true;
  if (!/^[\w-]{20,}={0,2}$/.test(stem)) return false;
  const kind = (c) => (/[a-z]/.test(c) ? 1 : /[A-Z]/.test(c) ? 2 : /\d/.test(c) ? 3 : 4);
  let changes = 0;
  for (let i = 1; i < stem.length; i++) if (kind(stem[i]) !== kind(stem[i - 1])) changes++;
  return changes / (stem.length - 1) >= 0.5;
}

const originOf = (url) => {
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
};

/** The page a browser's download came from, as far as the browser tells: the tab in front, if it is
 *  of the site that the download names. */
async function pageOf(item) {
  const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
  return tab && !!tab.incognito === !!item.incognito && originOf(tab.url) && originOf(tab.url) === originOf(item.referrer) ? tab : null;
}

// ── talking to reIDM ────────────────────────────────────────────────────

/** The last thing we know about reIDM. Whether it is up goes to `storage.local`, so that content
 *  scripts can decide synchronously whether to intercept a click; the rest, the user's folders
 *  among it, is none of theirs, and is kept for the next worker in session storage. */
let status = { up: false, version: null };
const STATUS_KEY = 'reidm-status';

/** Seed from the stored copy: a worker that starts with reIDM down must be able to correct a
 *  stored "up" left by the previous session. Without this, `publishStatus` compares against an
 *  in-memory status that is already `false` and never writes the correction. */
let publishedUp = null;
/** What content scripts are told, as text to compare: that it is up, and that it takes no torrents. */
const forPages = (s) => JSON.stringify({ up: !!s.up, torrents: s.torrents === false ? false : undefined });
const statusSeeded = Promise.all([chrome.storage.local.get(STATUS_KEY), chrome.storage.session.get(STATUS_KEY)])
  .then(([shared, own]) => {
    if (publishedUp !== null) return; // this worker has found out for itself meanwhile
    const { up, torrents, ...more } = shared[STATUS_KEY] || {};
    // Versions before 1.11 left the folders there as well: that is written over.
    if (typeof up === 'boolean' && !Object.keys(more).length) publishedUp = forPages({ up, torrents });
    status = { ...status, ...own[STATUS_KEY], up: !!up, torrents };
  })
  .catch(() => {});

/** Torrents are switched off in reIDM: magnet links and .torrent files are the browser's. One that doesn't
 *  say takes them. */
const torrentsOff = () => status.torrents === false;

/** Every write to `storage.local` wakes the `storage.onChanged` listener of every content
 *  script in every frame of every tab, so the status is written only when it changes. */
function publishStatus(next) {
  const same = JSON.stringify({ ...status, up: 0 }) === JSON.stringify({ ...next, up: 0 });
  status = next;
  if (!same) chrome.storage.session.set({ [STATUS_KEY]: status }).catch(() => {});
  const pages = forPages(status);
  if (pages === publishedUp) return;
  publishedUp = pages;
  stats.statusWrites++;
  chrome.storage.local.set({ [STATUS_KEY]: JSON.parse(pages) }).catch(() => {});
}

/** Ask reIDM how it is. `port` tests another port without adopting it (the options page). */
async function ping(port) {
  const other = port != null && Number(port) !== Number(settings.port);
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), 3000);
  try {
    const r = await fetch(api(`/ext/ping?v=${encodeURIComponent(VERSION)}`, other ? port : settings.port), { cache: 'no-store', signal: ctl.signal });
    if (!r.ok) return null;
    const info = await r.json();
    if (!other) publishStatus({ up: true, version: info.version || null, media: !!info.media, mediaDefault: !!info.media_default, videoName: !!info.video_name, dir: info.default_dir || null, folders: info.folders || null, recent: info.recent_folders || [], queues: info.queues || [], torrents: info.torrents !== false });
    return info;
  } catch {
    if (!other) publishStatus({ up: false, version: null, torrents: status.torrents });
    return null;
  } finally {
    clearTimeout(t);
  }
}

/** POST to reIDM. Never throws: `{ok:false, unreachable?, timedOut?, error}` on any failure. */
async function post(path, body, timeoutMs = ADD_TIMEOUT_MS) {
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), timeoutMs);
  try {
    const r = await fetch(api(path), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
      signal: ctl.signal,
    });
    const j = await r.json().catch(() => ({}));
    if (!status.up) publishStatus({ ...status, up: true });
    if (!r.ok) return { ok: false, error: j.error || `HTTP ${r.status}`, forbidden: j.forbidden, unknown: r.status === 404 };
    return j;
  } catch (e) {
    if (e && e.name === 'AbortError') return { ok: false, timedOut: true, error: 'reIDM did not answer in time' };
    publishStatus({ up: false, version: null, torrents: status.torrents });
    return { ok: false, unreachable: true, error: 'reIDM is not running' };
  } finally {
    clearTimeout(t);
  }
}

/** Start reIDM through the native host. Resolves to whether it is now reachable. One launch
 *  at a time: a burst of downloads must not start a burst of daemons. */
let launching = null;
/** The user quit reIDM with *Not until I open it*, as the last start that was refused said. */
let quitByUser = false;
function launchReidm(byHand = false) {
  if ((!settings.launchReidm && !byHand) || !chrome.runtime.sendNativeMessage) return Promise.resolve(false);
  // Asked for by hand, one that has just been refused for want of that is no answer.
  if (!launching || (byHand && quitByUser)) {
    launching = (async () => {
      try {
        const r = await chrome.runtime.sendNativeMessage(NATIVE_HOST, { cmd: 'launch', by_hand: byHand });
        quitByUser = !!(r && r.quit);
        if (!(r && r.ok)) return false;
        return !!(await ping());
      } catch {
        return false; // host not registered: reIDM was installed without it, or not at all
      } finally {
        setTimeout(() => (launching = null), 2000);
      }
    })();
  }
  return launching;
}

/** Hand one URL to reIDM, starting reIDM first if it is not running. */
async function send(details) {
  // One id for this hand-off, the same on every attempt below: a reIDM that knows it (0.8 and
  // later) answers a repeat with its first answer instead of adding the link a second time.
  const body = { ...details, request_id: details.request_id || crypto.randomUUID() };
  // reIDM stops checking a link just before this stops waiting for it (`within_ms`), or it could
  // still take one that the browser has gone on with.
  const add = (ms) => post('/ext/add', body.verify ? { ...body, within_ms: ms - 1000 } : body, ms);
  let r = await add(ADD_TIMEOUT_MS);
  if (!r.ok && r.unreachable) {
    if (await launchReidm()) r = await add(ADD_TIMEOUT_MS);
    // As the user wanted it, so it is nothing to notify about.
    else if (quitByUser) r = { ...r, quit: true, error: 'you quit reIDM until you open it' };
  }
  // A timeout leaves open whether reIDM took the link. Asking once more settles it instead of
  // guessing — guessing "no" would have both reIDM and the browser download it. reIDM answers
  // the repeated `request_id` with what it made of the first; an older reIDM still answers an
  // address it already has with "existing", without checking it again.
  if (!r.ok && r.timedOut) r = await add(BATCH_TIMEOUT_MS);
  return r;
}

/**
 * The download reIDM is waiting to give a new address, if any: `{id, name}`. The user armed it in
 * reIDM (*Refresh download address*, then "click the link again in the browser"), and for the
 * next three minutes reIDM tries every link it is handed against it. Asked afresh for each
 * capture, because the once-a-minute ping would miss most of that window. A reIDM older than
 * 0.8 doesn't say, and then nothing changes: no question, and reIDM decides as before.
 */
async function refreshArmed(url) {
  if (!isHttp(url)) return null;
  const a = (await ping())?.refresh_armed;
  const id = a && typeof a === 'object' ? a.id : a;
  if (!Number.isInteger(id)) return null;
  const name = a && typeof a.name === 'string' ? a.name.slice(0, 260) : null;
  return { id, name };
}

/** What `/ext/add` is told about an armed refresh: the user's answer to "Use this link to
 *  refresh …?". Without an answer ("Start all", or no dialog could open) nothing is said, and
 *  reIDM tries the link against the waiting download as it always has. */
function refreshFields(choice, armed) {
  if (!armed || !choice.refresh) return {};
  return choice.refresh === 'yes' ? { refresh_id: armed.id } : { no_refresh: true };
}

/** Many links at once, in parts: with every link go its cookies, and reIDM reads 8 MiB of a request. What
 *  became of each link is in `results`, also of those that a part which failed was to bring. */
async function sendBatch(items, from, later, storeId, queue) {
  const results = [];
  for (let at = 0; at < items.length;) {
    const some = await Promise.all(
      items.slice(at, at + BATCH_LINKS).map(async (it) => ({ ...it, referer: refererFor(from, it.url), ...(await cookiesFor(it.url, storeId, from)) })),
    );
    let bytes = 0;
    const over = some.findIndex((it) => (bytes += JSON.stringify(it).length) > BATCH_BYTES);
    const part = over > 0 ? some.slice(0, over) : some;
    const body = { items: part, user_agent: navigator.userAgent, later: !!later, queue };
    let r = await post('/ext/add-batch', body, BATCH_TIMEOUT_MS);
    if (!r.ok && r.unreachable && (await launchReidm())) r = await post('/ext/add-batch', body, BATCH_TIMEOUT_MS);
    if (!r.ok) {
      if (!at) return r;
      results.push(...items.slice(at).map((it) => ({ url: it.url, error: r.error })));
      break;
    }
    results.push(...(r.results || []));
    at += part.length;
  }
  return { ok: true, results };
}

// ── cookies, from the right profile ─────────────────────────────────────

/**
 * The cookie store a tab uses: Chrome's are "0" (the profile) and "1" (incognito), but the ids
 * are the browser's business, so they are looked up rather than assumed. A download has no
 * tab; for an incognito one, the store of any incognito tab is the incognito store.
 * Resolves to a store id, `undefined` for the default store, or `null` when an incognito store
 * should be used but cannot be found — then no cookies are sent, rather than the profile's.
 */
async function cookieStoreFor(tabId, incognito) {
  try {
    const stores = await chrome.cookies.getAllCookieStores();
    if (tabId != null && tabId >= 0) {
      const s = stores.find((x) => x.tabIds.includes(tabId));
      if (s) return s.id;
    }
    if (!incognito) return undefined;
    const tabs = await chrome.tabs.query({});
    const inc = new Set(tabs.filter((t) => t.incognito).map((t) => t.id));
    const s = stores.find((x) => x.tabIds.some((id) => inc.has(id)));
    if (s) return s.id;
  } catch {
    /* no cookie access */
  }
  return incognito ? null : undefined;
}

/**
 * Whether two addresses are one site to a browser: the same scheme and registrable domain. That
 * domain is guessed without a public-suffix list: the last two labels, or three under a
 * two-letter country code with a short second level (`example.co.uk`). So people who share a
 * domain such as `github.io` count as one site here, though not to the browser.
 */
const sameSite = (a, b) => !!siteOf(a) && siteOf(a) === siteOf(b);

/** The site of an address, as the browser writes it (`https://example.com`); null when it has none. */
function siteOf(url) {
  try {
    const { protocol, hostname } = new URL(url);
    const labels = hostname.split('.');
    const cc = labels.length > 2 && labels[labels.length - 1].length === 2 && labels[labels.length - 2].length <= 3;
    // An IP address's numbers are not labels.
    return hostname ? `${protocol}//${/^[\d.]+$|^\[/.test(hostname) ? hostname : labels.slice(cc ? -3 : -2).join('.')}` : null;
  } catch {
    return null;
  }
}

/**
 * Whether a request of this worker's own may carry cookies. The browser counts such a request as
 * coming from the site itself, so it would carry the `SameSite=Strict` cookies that sites rely on
 * other sites' pages not being able to use; and it carries the normal profile's, in Firefox the
 * default container's. So: only for the page's own site (`from`; `undefined` when the user gave the
 * address, not a page), and only when the page (`store`) uses those cookies.
 */
function credentialsFor(url, from, store) {
  if (FIREFOX && store && store !== 'firefox-default') return 'omit';
  return from === undefined || sameSite(url, from) ? 'include' : 'omit';
}

/** The cookies the browser itself would send for `url`, so reIDM can fetch what the signed-in
 *  user can: `cookie`, the header, and `site_cookies`, those of them that are for a whole domain
 *  and so also for another of its machines, should the server send the request on to one. Read only at the moment of a hand-off, for that one URL. `from` is the page
 *  that led there: another site's gets no `SameSite=Strict` cookies, as in the browser. `top` is the
 *  page the user is on, where that is known to be another (`from` may be a frame in it). */
async function cookiesFor(url, storeId, from, top = from) {
  if (!chrome.cookies || !isHttp(url) || storeId === null) return {};
  try {
    const where = storeId ? { url, storeId } : { url };
    let list = await chrome.cookies.getAll(where);
    // Some cookies are kept apart by the site of the page around (`Partitioned`; in Firefox any of
    // another site): Cloudflare's, which file hosts sit behind, and embedded players'. The browser
    // sends those of the page the user is on, or the file's own once the link is followed; none that
    // this site has under still other sites are asked for.
    for (const topLevelSite of new Set([siteOf(url), siteOf(top)])) {
      if (!topLevelSite) continue;
      // Chrome before 119 doesn't know of them.
      const apart = await (async () => chrome.cookies.getAll({ ...where, partitionKey: { topLevelSite } }))().catch(() => []);
      const same = (a, b) => a.name === b.name && a.domain === b.domain && a.path === b.path;
      list = [...list.filter((c) => !apart.some((a) => same(a, c))), ...apart];
    }
    if (from && !sameSite(url, from)) list = list.filter((c) => c.sameSite !== 'strict');
    if (!list.length) return {};
    // Longer paths first, as browsers send them.
    list.sort((a, b) => b.path.length - a.path.length);
    const wide = list.filter((c) => !c.hostOnly && !c.partitionKey).map(({ name, value, domain, path, secure }) => ({ name, value, domain, path, secure }));
    const cookie = list.map((c) => `${c.name}=${c.value}`).join('; ');
    // reIDM takes 64 KiB for a link: a site with more cookies than anybody needs goes without.
    return { cookie, site_cookies: wide.length && cookie.length < 10000 ? wide : undefined };
  } catch (e) {
    console.debug('reIDM: could not read cookies', e);
    return {};
  }
}

/** The Referer a browser would send for `to` from the page `from`: the page's address for its own
 *  site's files, only the site for anybody else's, nothing from https to http — and never the
 *  part after `#`, where some sites keep keys and sign-in tokens. */
function refererFor(from, to) {
  let page;
  let file;
  try {
    page = new URL(from);
    file = new URL(to);
  } catch {
    return undefined;
  }
  if (!isHttp(page.href) || (page.protocol === 'https:' && file.protocol === 'http:')) return undefined;
  if (page.origin !== file.origin) return `${page.origin}/`;
  return page.origin + page.pathname + page.search;
}

/** Where an action from the popup, the grabber or a menu came from: the tab, whether it is
 *  incognito, and its cookie store. `fallbackIncognito` matters when the source tab has been
 *  closed since: the window the action came from still knows, and the cookies must follow it. */
async function tabContext(tabOrId, fallbackIncognito = false) {
  let tab = tabOrId && typeof tabOrId === 'object' ? tabOrId : null;
  if (!tab && Number.isInteger(tabOrId) && tabOrId >= 0) tab = await chrome.tabs.get(tabOrId).catch(() => null);
  const incognito = !!((tab && tab.incognito) || (!tab && fallbackIncognito));
  return { tab, incognito, url: tab ? tab.url : undefined, storeId: await cookieStoreFor(tab ? tab.id : null, incognito) };
}

const INCOGNITO_OFF = 'reIDM is off in incognito windows. Turn on "Also in incognito windows" in the extension\'s options to use it here.';

/** Tabs of incognito windows: `webRequest` doesn't say in Chrome which its requests come from. */
const incognitoTabs = new Set();
const tabsKnown = chrome.tabs.query({}).then((tabs) => {
  for (const t of tabs) if (t.incognito) incognitoTabs.add(t.id);
}, () => {});
chrome.tabs.onCreated.addListener((t) => {
  if (t.incognito) incognitoTabs.add(t.id);
  // The link that was Alt+clicked opens a tab of its own.
  if (bypassTabs.has(t.openerTabId)) bypassTabs.set(t.id, bypassTabs.get(t.openerTabId));
});

// ── things the browser must keep ────────────────────────────────────────

/** Form submissions that turned into downloads. reIDM would fetch the URL with GET, which the
 *  server would answer differently (or not at all), so these stay with the browser. Kept in session
 *  storage too, as this worker may be stopped before the server answers. */
const recentPosts = new Map(); // url -> time
const POSTS_KEY = 'postedForms';
const postsReady = chrome.storage.session
  .get(POSTS_KEY)
  .then((o) => {
    for (const [url, t] of o[POSTS_KEY] || []) if (!recentPosts.has(url)) recentPosts.set(url, t);
  })
  .catch(() => {});

/** URLs the user asked the browser to handle itself: Alt+click, or a hand-off reIDM refused
 *  that the content script then gave back to the browser. */
const bypass = new Map(); // url -> expiry
/** Tabs in which something was Alt+clicked: the file may come from another address than the link's. */
const bypassTabs = new Map(); // tab -> expiry

/** An address without the part after `#`, which a download's doesn't have. */
const bare = (url) => String(url).split('#')[0];

/** Which tab asked for a page or a frame, and which site had it do so. Asked when a download says
 *  nothing of where it comes from, as one of a `noreferrer` link does; never sent on. */
const asked = new Map(); // url -> { tab, from }
const MAX_ASKED = 200;

/** With *Only what I Alt+click*: downloads are taken until then. A click may lead to its file by way of a
 *  redirect, a script or a page that starts it, none of which says whose click it was. */
let wantedUntil = 0;
const WANTED_MS = 15000;

function prune(map, maxAgeMs) {
  const now = Date.now();
  for (const [k, t] of map) if (now - t > maxAgeMs) map.delete(k);
}

chrome.webRequest.onBeforeRequest.addListener(
  (d) => {
    asked.delete(d.url);
    asked.set(d.url, { tab: d.tabId, from: d.originUrl || d.initiator });
    if (asked.size > MAX_ASKED) asked.delete(asked.keys().next().value);
    if (d.method && d.method !== 'GET') {
      recentPosts.set(d.url, Date.now());
      postsReady.then(() => {
        prune(recentPosts, POST_MEMORY_MS);
        for (const url of recentPosts.keys()) if (recentPosts.size > MAX_POSTS) recentPosts.delete(url);
        return chrome.storage.session.set({ [POSTS_KEY]: [...recentPosts] });
      }).catch(() => {});
    }
  },
  { urls: ['http://*/*', 'https://*/*'], types: ['main_frame', 'sub_frame'] },
);

function bypassed(...urls) {
  const now = Date.now();
  const fresh = (map, key) => map.get(key) > now;
  const known = urls.filter(Boolean).map(bare);
  const tab = known.map((u) => (asked.get(u) || {}).tab).find((t) => fresh(bypassTabs, t));
  const url = known.find((u) => fresh(bypass, u));
  // One click, one download.
  bypass.delete(url);
  bypassTabs.delete(tab);
  return url !== undefined || tab !== undefined;
}

// ── 1. taking over browser downloads ────────────────────────────────────

/** Held downloads, one key each: `{url, paused, stage, instance, at}`. One key per download
 *  means two held at once can't overwrite each other's record. `storage.local` rather than
 *  `session`, so that a reload of the extension (which clears `session`) still finds them. */
const PENDING_PREFIX = 'reidm-pending:';

async function pendingSet(id, entry) {
  try {
    await chrome.storage.local.set({ [PENDING_PREFIX + id]: { ...entry, instance: INSTANCE, at: Date.now() } });
  } catch (e) {
    console.warn('reIDM: could not note a held download', e);
  }
}

async function pendingDelete(id) {
  await chrome.storage.local.remove(PENDING_PREFIX + id).catch(() => {});
}

/** Why a download should stay with the browser, or null to take it: `why`, as the popup says it, and
 *  the `setting` that decided it (its id on the options page), if one did. `silent`: not a download
 *  of the user's that reIDM could have had, so the popup doesn't list it. */
function keepReason(item) {
  const from = item.referrer || [item.url, item.finalUrl].map((u) => (asked.get(bare(u || '')) || {}).from).find(Boolean);
  if (item.byExtensionId) return { why: 'started by an extension', silent: true }; // including our own fall-backs
  if (item.state && item.state !== 'in_progress') return { why: 'not a new download', silent: true };
  const url = item.finalUrl || item.url;
  if (!isHttp(item.url) || !isHttp(url)) return { why: 'made by the page itself (blob/data), nothing to hand over', silent: true };
  if (reidmPageOnly(item.url)) return { why: 'answered by the page itself, nothing to hand over', silent: true };
  // Said nowhere: what is done in such a window leaves no trace.
  if (item.incognito && !settings.captureIncognito) return { why: 'incognito', silent: true };
  if (!settings.capture) return { why: 'taking over downloads is off' };
  if (item.danger && !['safe', 'accepted'].includes(item.danger)) return { why: 'the browser warns about this file' };
  if (isIgnored(item.url) || isIgnored(url)) return { why: 'its address is on your list never to capture', setting: 'ignore' };
  if (hostSkipped(item.url) || hostSkipped(url) || hostSkipped(from)) return { why: 'the site is on your never-take list', setting: 'skipHosts' };
  if (sitePaused(item.url) || sitePaused(url) || sitePaused(from)) return { why: 'paused on this site until the browser closes' };
  if (bypassed(item.url, item.finalUrl)) return { why: 'an Alt+click, or a link reIDM could not take' };
  if (torrentsOff() && isTorrentFile(item)) return { why: 'torrents are switched off in reIDM' };
  const byKey = settings.captureMode === 'key';
  if (byKey && Date.now() > wantedUntil) return { why: 'only what you Alt+click is taken', setting: 'captureMode' };
  const posted = recentPosts.get(item.url) || recentPosts.get(item.finalUrl);
  if (posted && Date.now() - posted < POST_MEMORY_MS) return { why: 'sent with a form, which reIDM cannot repeat' };
  if (byKey) return null; // asked for by hand, whatever its size and type
  if (item.totalBytes > 0 && item.totalBytes < smallest()) return tooSmall();
  if (!settings.captureAll && !typeListed(item.filename) && !typeListed(url)) return { why: 'its type is not on your list', setting: 'fileTypes' };
  return null;
}

const isTorrentFile = (item) => /^application\/x-bittorrent\b/i.test(item.mime || '') || [item.filename, item.finalUrl || item.url].some((n) => /\.torrent$/i.test(String(n || '').split(/[?#]/)[0]));

/** The setting *Leave downloads smaller than*, in bytes; 0 for none. */
const smallest = () => (Number(settings.minSizeKB) || 0) * 1024;
const tooSmall = () => ({ why: `smaller than ${Number(settings.minSizeKB)} KB`, setting: 'minSizeKB' });

/** Whether a download whose size the browser didn't say when it began turns out smaller than that. Firefox
 *  begins one before the server has answered; some servers never say. Watched for up to three seconds:
 *  the size arrives, or more than that does, or all there is has come. */
async function provesSmall(item) {
  for (let had = -1, still = 0, i = 0; i < 12; i++) {
    const [d] = await chrome.downloads.search({ id: item.id }).catch(() => []);
    if (!d) return false;
    if (d.totalBytes > 0) return (item.totalBytes = d.totalBytes) < smallest();
    if (d.bytesReceived >= smallest()) return false;
    if (d.state === 'complete') return true;
    still = d.bytesReceived > 0 && d.bytesReceived === had ? still + 1 : 0;
    if (still >= 4) return true;
    had = d.bytesReceived;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  return false;
}

const isHtml = (mime) => /^\s*(text\/html|application\/xhtml\+xml)\b/i.test(mime || '');

const callback = (fn) => new Promise((resolve) => fn(() => resolve(!chrome.runtime.lastError)));
const cancelAndErase = async (id) => {
  await callback((done) => chrome.downloads.cancel(id, done));
  await callback((done) => chrome.downloads.erase({ id }, done));
};

/**
 * Let the browser go on with a download held here; `item` is what the browser says about it.
 * True when the browser has the file or is fetching it, false when nobody is: that has to be told
 * to the user, not hoped away.
 */
async function giveBack(item) {
  // Firefox settles `resume` only once the whole file has arrived, so after a moment the answer
  // is read off the download itself.
  const moment = new Promise((resolve) => setTimeout(resolve, 500));
  if (await Promise.race([callback((done) => chrome.downloads.resume(item.id, done)), moment])) return true;
  const [d] = await chrome.downloads.search({ id: item.id }).catch(() => []);
  if (d && (d.state === 'complete' || (d.state === 'in_progress' && !d.paused))) return true;
  // Not to be resumed. In Firefox a pause is a cancel, and one that came before the first bytes
  // (or any on a *Save Link As*) leaves nothing to resume from. So the browser fetches the file
  // again, as this extension's own download, which `keepReason` leaves alone.
  const again = { url: item.url };
  if (FIREFOX) {
    Object.assign(again, { incognito: !!item.incognito, cookieStoreId: item.cookieStoreId || undefined });
    const referer = refererFor(item.referrer, item.url);
    if (referer) again.headers = [{ name: 'Referer', value: referer }];
  } else if (item.incognito) return false; // Chrome would fetch it with the normal profile
  // Once more without the name, should the browser object to that.
  for (const filename of new Set([baseName(item.filename) || undefined, undefined])) {
    try {
      await chrome.downloads.download({ ...again, filename });
      await cancelAndErase(item.id);
      return true;
    } catch (e) {
      console.warn('reIDM: the browser would not start a download again', e);
    }
  }
  return false;
}

/** Nobody is downloading `item`, and only the user can change that. */
function sayLost(item, error) {
  const name = baseName(item.filename) || nameFromUrl(item.url) || item.url;
  recordCapture({ url: item.url, filename: name, error, nothing: true });
  notify('nobody is downloading this file', `${name}: ${error}, and the browser could not go on with it. Click its link again.`);
}

/** Answer Chrome's question for a name without giving one. It takes an answer without a name for a name like
 *  any other, and would put it in the place of what another extension said, the one that started the
 *  download included. This one isn't a name that may be, so it drops it, and goes on as if nobody had
 *  said anything. */
function nothingToSay(suggest) {
  try {
    suggest({ filename: '..', conflictAction: 'uniquify' });
  } catch {
    /* the download is gone already */
  }
}

/** Whether reIDM can have a file that the browser is downloading: it asks the server, and adds nothing. */
async function lookAt(item) {
  const url = isHttp(item.finalUrl) ? item.finalUrl : item.url;
  const store = item.cookieStoreId || (await cookieStoreFor(null, item.incognito));
  const body = {
    url,
    filename: baseName(item.filename) || undefined,
    referer: refererFor(item.referrer, url) || undefined,
    ...(await cookiesFor(url, store, item.referrer)),
    user_agent: navigator.userAgent,
    refuse_html: !isHtml(item.mime),
    expect_size: item.totalBytes > 0 ? item.totalBytes : undefined,
    within_ms: ADD_TIMEOUT_MS - 1000,
  };
  let r = await post('/ext/look', body);
  if (r.unreachable) {
    if (await launchReidm()) r = await post('/ext/look', body);
    else if (quitByUser) r = { ...r, quit: true, error: 'you quit reIDM until you open it' };
  }
  // A reIDM before 0.33 can't look without adding: as it was until then.
  return r.unknown ? { ok: true } : r;
}

/** The core hand-off. `suggest` releases Chrome's filename decision; it must be called exactly
 *  once, and — when reIDM took the download — only after the browser's copy is cancelled, or
 *  Chrome would carry on and open its "Save as" dialog. */
async function takeOver(item, suggest) {
  let released = false;
  const release = () => {
    if (released) return;
    released = true;
    nothingToSay(suggest);
  };
  let paused = false;
  /** Decided that the browser's copy isn't wanted: nothing may bring it back. */
  let unwanted = false;
  /** reIDM doesn't get it after all. What the dialog, *Just now* and the notification say about
   *  the browser's copy is what really became of it. */
  const leave = async (error, { choice, quiet } = {}) => {
    const kept = !paused || (await giveBack(item));
    release();
    await pendingDelete(item.id);
    if (choice) choice.report({ ok: false, error, lost: !kept });
    if (!kept) return sayLost(item, error);
    recordCapture({ url: item.finalUrl || item.url, filename: baseName(item.filename) || nameFromUrl(item.url), error });
    if (!quiet) notify('the browser kept the download', error);
  };
  try {
    await settingsReady;
    await pausedReady;
    await postsReady;
    await statusSeeded;
    let keep = keepReason(item);
    if (!keep && smallest() && settings.captureMode !== 'key' && !(item.totalBytes > 0) && (await provesSmall(item))) keep = tooSmall();
    if (keep) {
      release();
      console.debug(`reIDM: leaving download ${item.id} to the browser: ${keep.why}`);
      if (!keep.silent) await recordCapture({ url: item.finalUrl || item.url, filename: baseName(item.filename) || nameFromUrl(item.url), kept: keep.why, setting: keep.setting });
      return;
    }

    // In Firefox a pause is a cancel, and a link that works only once can't be started again. So reIDM
    // looks at it first, with the browser's download still under way, and what it can't have stays there.
    if (!chrome.downloads.onDeterminingFilename) {
      const seen = await lookAt(item);
      if (!seen.ok) return await leave(seen.error || 'reIDM could not get it', { quiet: !!seen.quit });
    }

    // The reversible half first: stop the transfer while reIDM is asked.
    paused = await callback((done) => chrome.downloads.pause(item.id, done));
    // Caught on creation (Firefox), one that can't be paused has already arrived: it is the
    // browser's, and fetching it a second time would help nobody.
    if (!paused && !chrome.downloads.onDeterminingFilename) return release();
    await pendingSet(item.id, { url: item.url, paused, stage: 'asking' });

    const url = isHttp(item.finalUrl) ? item.finalUrl : item.url;
    // Firefox says which container the download is in; its cookies are another account's.
    const store = item.cookieStoreId || (await cookieStoreFor(null, item.incognito));
    // The browser's name for it, which has the server's say in it; else reIDM asks the server itself.
    let chosen = baseName(item.filename) || undefined;
    if (idOnly(chosen)) {
      // The page's title says more, and is what the user was looking at.
      const title = short(((await pageOf(item)) || {}).title);
      const ext = extOf(chosen).toLowerCase();
      if (title) chosen = fileTitle(title) + (ext ? `.${ext}` : '');
    }
    let name = chosen || nameFromUrl(url);
    const details = {
      url,
      // Chrome gives what it sent itself; Firefox the page's whole address, whatever it sent.
      referer: (FIREFOX ? refererFor(item.referrer, url) : item.referrer) || undefined,
      ...(await cookiesFor(url, store, item.referrer)),
      // Where a redirect led may be good for a minute only: from the link itself reIDM gets a new
      // address when it needs one.
      origin:
        item.url !== url && isHttp(item.url)
          ? { url: item.url, cookie: (await cookiesFor(item.url, store, item.referrer)).cookie, referer: (FIREFOX ? refererFor(item.referrer, item.url) : item.referrer) || undefined }
          : undefined,
      user_agent: navigator.userAgent,
      verify: true,
      // reIDM asks for the address a second time, and the answer may be another one: a used
      // one-time link, "please sign in". What the browser already knows about the file tells the
      // two apart, so the real one isn't given up for a web page about it.
      refuse_html: !isHtml(item.mime),
      expect_size: item.totalBytes > 0 ? item.totalBytes : undefined,
    };
    const armed = await refreshArmed(url);
    // The browser's copy stays paused, and its "Save as" unopened, while the user decides.
    const choice = await maybeAsk({
      url,
      from: item.referrer,
      filename: name,
      size: item.totalBytes > 0 ? item.totalBytes : null,
      sizeNote: 'known once it starts',
      probe: false, // the browser is already fetching it; a probe would be one request more
      fallback: 'browser',
      program: isProgram(name),
      refresh: armed,
    });
    if (choice.action === 'cancel') {
      // Cancel: nobody downloads it, neither reIDM nor the browser. Noted first, as below, so
      // that a worker that dies in between doesn't have the next one bring it back.
      unwanted = true;
      await pendingSet(item.id, { url: item.url, paused, stage: 'cancelled' });
      await cancelAndErase(item.id);
      release();
      await pendingDelete(item.id);
      recordCapture({ url, filename: name, outcome: 'cancelled' });
      return;
    }
    // Nobody answered: the browser downloads it, as if reIDM weren't there.
    if (choice.action === 'release') return await leave(choice.reason || 'no answer', { choice, quiet: true });
    details.filename = choice.typed || chosen;
    name = choice.filename || name;
    Object.assign(details, whereTo(choice), refreshFields(choice, armed));
    let r = await send(details);
    // A redirect's target can be bound to the request that produced it; the original address
    // is worth one more try before giving up — after a no, not after silence, which may still
    // turn into a yes.
    if (!r.ok && !r.unreachable && !r.timedOut && item.url !== url && isHttp(item.url)) {
      r = await send({ ...details, url: item.url, origin: undefined, cookie: undefined, site_cookies: undefined, ...(await cookiesFor(item.url, store, item.referrer)) });
    }
    noteOffer(r, armed, choice);
    if (r.ok) {
      unwanted = true;
      choice.report(r);
      // Noted before cancelling, so a worker that dies in between leaves a record saying the
      // browser's copy is redundant rather than one saying it should be resumed.
      await pendingSet(item.id, { url: item.url, paused, stage: 'taken' });
      // reIDM has it, and has already fetched its first byte: the browser's copy is redundant.
      await cancelAndErase(item.id);
      release();
      await pendingDelete(item.id);
      recordCapture({ url, filename: listedName(r, name), outcome: r.outcome, id: r.id });
      flashBadge(r.outcome === 'already_complete' ? '=' : '✓', '#2ea053', 2500);
      announce(r, name);
      return;
    }
    await leave(r.error || 'reIDM refused it', { choice, quiet: !!r.quit });
  } catch (e) {
    console.warn('reIDM: hand-off failed', e);
    if (unwanted) release();
    else await leave(errText(e), { quiet: true });
  }
}

if (chrome.downloads.onDeterminingFilename) {
  chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
    if (item.byExtensionId) return nothingToSay(suggest);
    takeOver(item, suggest);
    return true; // answered asynchronously, by `takeOver`
  });
} else {
  // A browser without `onDeterminingFilename` (not Chromium): pause on creation instead. Small
  // files may finish before the pause lands there; the browser then keeps its copy too.
  chrome.downloads.onCreated.addListener((item) => {
    if (item.state === 'in_progress') takeOver(item, () => {});
  });
}

/**
 * Downloads another worker was holding when it stopped. Chrome releases a dead worker's hold
 * on the file name but leaves the download paused, so it would wait forever. Whatever its age,
 * a record from another worker is an orphan: given back to the browser, or — if reIDM had already
 * taken it, or the user cancelled it — removed there too. The URL check guards against a download
 * id reused after a browser restart.
 */
async function reconcilePending() {
  let all = {};
  try {
    all = await chrome.storage.local.get(null);
  } catch {
    return;
  }
  for (const [key, e] of Object.entries(all)) {
    if (!key.startsWith(PENDING_PREFIX) || !e || e.instance === INSTANCE) continue;
    const id = Number(key.slice(PENDING_PREFIX.length));
    try {
      // Firefox calls a paused download "interrupted", as Chrome does one whose connection broke
      // while it was held; either still has to be given back.
      const [d] = await chrome.downloads.search({ id });
      if (d && d.url === e.url && d.state !== 'complete') {
        if (e.stage !== 'asking') await cancelAndErase(id);
        else if (!(await giveBack(d))) sayLost(d, 'the extension stopped while it held the download');
        console.info(`reIDM: download ${id} was left by a stopped worker while ${e.stage}`);
      }
    } catch (err) {
      // Not settled: the record stays for the next start.
      console.warn('reIDM: could not settle a left-over download', err);
      continue;
    }
    await chrome.storage.local.remove(key).catch(() => {});
  }
}

/** Recent hand-offs, for the popup's "what just happened". */
const CAPTURES_KEY = 'reidm-recent-captures';
async function recordCapture(entry) {
  try {
    const list = (await chrome.storage.session.get(CAPTURES_KEY))[CAPTURES_KEY] || [];
    list.unshift({ ...entry, at: Date.now() });
    await chrome.storage.session.set({ [CAPTURES_KEY]: list.slice(0, 20) });
  } catch (e) {
    console.debug('reIDM: could not record a hand-off', e);
  }
}

/** Record what came of a hand-off that has no browser copy behind it. */
function recordResult(url, filename, r) {
  if (r.cancelled) recordCapture({ url, filename, outcome: 'cancelled' });
  else if (r.outcome === 'browser') recordCapture({ url, filename, error: 'the site gives this file only to the browser' });
  else if (r.ok) recordCapture({ url, filename, outcome: r.outcome, id: r.id });
  else recordCapture({ url, filename, error: r.error || 'refused', nothing: true });
}

function notify(title, message) {
  console.warn(`reIDM: ${title}: ${message}`);
  flashBadge('!', '#c02828', 4000);
  toast(`reIDM: ${title}`, message);
}

/** A desktop notification, unless the user turned them off. Never throws. */
function toast(title, message, id) {
  if (!settings.notifications || !chrome.notifications) return;
  try {
    chrome.notifications.create(
      id || `reidm-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      // Firefox doesn't know `silent` and would refuse the whole notification for it.
      { type: 'basic', iconUrl: 'icons/128.png', title, message: String(message || '').slice(0, 300), priority: 0, ...(FIREFOX ? {} : { silent: true }) },
      () => void chrome.runtime.lastError,
    );
  } catch {
    /* notifications are a courtesy */
  }
}

/** Tell the user reIDM has a download: the browser's own download bubble no longer appears for
 *  what reIDM takes, so this is how they know it started. */
function announce(r, name) {
  if (!r || !r.ok) return;
  // As reIDM lists it, which is the server's name where nobody chose another.
  const what = r.name || name || 'the download';
  const offer = r.offered;
  const target = (offer && offer.name) || 'The download waiting for a new address';
  if (r.outcome === 'browser') toast('Downloading in the browser', `${what}: the site gives this file only to the browser.`);
  else if (r.outcome === 'already_complete') toast('Already downloaded', `${what} is already in reIDM, finished.`, `reidm-${r.id}`);
  else if (r.outcome === 'existing') toast('reIDM carries on', `${what} was already in reIDM; it continues from where it stopped.`, `reidm-${r.id}`);
  else if (r.outcome === 'refreshed') toast('Address refreshed', `${target} continues from this link.`, `reidm-${r.id}`);
  else if (offer && offer.answer === 'yes') {
    // Asked to refresh, but reIDM found this link is another file and added it instead (a
    // reIDM that doesn't know `refresh_id` does that rather than refuse).
    toast('Added as a new download', `This link is not the same file as ${offer.name || 'the waiting download'}, so reIDM added it as ${what}. The waiting download still needs a new address.`, `reidm-${r.id}`);
  } else toast('Downloading in reIDM', what, `reidm-${r.id}`);
}

/** Tell the user what came of something they asked for by hand. */
function tellResult(r, name) {
  if (!r || r.cancelled) return r;
  if (r.ok) {
    flashBadge(r.outcome === 'already_complete' ? '=' : '✓', '#2ea053', 2500);
    announce(r, name);
  } else notify('reIDM could not take it', r.error || 'unknown error');
  return r;
}

/** Note on a hand-off's result what the user was asked about an armed refresh, for `announce`
 *  and *Just now*. */
function noteOffer(r, armed, choice) {
  if (armed && r) r.offered = { ...armed, answer: choice.refresh || null };
  return r;
}

/** The name a hand-off is listed under in *Just now*: the waiting download's, if it took the link. */
const listedName = (r, filename) => (r && r.outcome === 'refreshed' && r.offered && r.offered.name) || (r && r.name) || filename;

// ── the toolbar badge ───────────────────────────────────────────────────
//
// The media count belongs to a tab: Chrome shows a tab's own badge while that tab is selected.
// The ✓, = and ! flashes go on the tab the user is looking at, and the count comes back after.

const BADGE_BLUE = '#0a60c8';

function showCount(tabId) {
  if (tabId == null || tabId < 0) return;
  const n = (mediaByTab.get(tabId) || new Map()).size;
  chrome.action.setBadgeBackgroundColor({ tabId, color: BADGE_BLUE }).catch(() => {});
  chrome.action.setBadgeText({ tabId, text: n ? String(n) : '' }).catch(() => {});
}

async function flashBadge(text, color, ms) {
  const [t] = await chrome.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
  const tabId = t ? t.id : undefined;
  const where = tabId != null ? { tabId } : {};
  chrome.action.setBadgeBackgroundColor({ ...where, color }).catch(() => {});
  chrome.action.setBadgeText({ ...where, text }).catch(() => {});
  setTimeout(() => (tabId != null ? showCount(tabId) : chrome.action.setBadgeText({ text: '' }).catch(() => {})), ms);
}

// ── the "Download file info" dialog ─────────────────────────────────────
//
// One window at a time. Requests queue up in it ("2 more waiting"), so a page that starts
// five downloads gets one dialog, not five windows stacked on top of each other that each take
// the focus. The window talks to this worker over a port named `confirm`.
//
// Every request ends in exactly one answer:
//   start / later — hand it to reIDM; `report(result)` shows the outcome in the dialog;
//   cancel        — the user pressed Cancel, Escape, or closed the window while it showed;
//   release       — nobody answered (the window never showed, or the request waited too long):
//                   the caller lets the browser have the download, as if reIDM weren't there.

const dialog = { windowId: null, creating: false, port: null, current: null, queue: [], seq: 0 };

const FALLBACK_TEXT = {
  browser: 'The browser downloads it instead.',
  none: 'Nothing was downloaded.',
  lost: 'The browser could not go on with it either, so nobody is downloading it. Click its link again.',
};

/** The folder reIDM will save `name` in, as far as the extension knows: its category's folder
 *  when reIDM sorts by category, else the download folder. */
function folderFor(name, url, from) {
  const f = status.folders;
  // reIDM's rules, first to last (from 0.31).
  const at = (address, site) => {
    const h = hostOf(address) || '';
    return h === site || h.endsWith(`.${site}`);
  };
  const rule = ((f && f.rules) || []).find((r) => (!r.site || at(url, r.site) || at(from, r.site)) && (!r.name || nameFits(r.name, String(name || ''))));
  if (rule && rule.dir) return rule.dir;
  if (f && f.sort && f.dirs) {
    const ext = String(name || '').split('.').pop().toLowerCase();
    for (const [cat, exts] of Object.entries(f.types || {})) if (exts.includes(ext) && f.dirs[cat]) return f.dirs[cat];
    if (f.dirs.General) return f.dirs.General;
  }
  return status.dir || null;
}

/** As reIDM reads a rule's name: a pattern with `*` and `?`, or a word anywhere in it. */
function nameFits(pattern, name) {
  const [p, n] = [pattern.toLowerCase(), name.toLowerCase()];
  if (!/[*?]/.test(p)) return n.includes(p);
  let [i, j, star, from] = [0, 0, -1, 0];
  while (j < n.length) {
    if (p[i] === '*') [star, from] = [i++, j];
    else if (i < p.length && (p[i] === '?' || p[i] === n[j])) [i, j] = [i + 1, j + 1];
    else if (star >= 0) [i, j] = [star + 1, ++from];
    else return false;
  }
  return /^\**$/.test(p.slice(i));
}

/** The folders the dialog offers besides that one: each category's, then those used lately. They go to
 *  reIDM by name or number, never as a path; one before 0.31 knows neither, and offers none. */
function folderChoices() {
  if (!Array.isArray(status.recent)) return [];
  const dirs = Object.entries((status.folders && status.folders.dirs) || {});
  return [...dirs.map(([name, dir]) => ({ id: name, name, dir })), ...status.recent.map((r) => ({ id: r.id, name: null, dir: r.dir }))];
}

/** Where and when a download goes, as the dialog was answered: for `/ext/add`. */
const whereTo = (choice) => ({ later: choice.action === 'later' || undefined, queue: choice.queue, folder: choice.folder });

/** `filename*=UTF-8''a%20b.zip` or `filename="a b.zip"` from a Content-Disposition header. */
function dispositionName(cd) {
  const star = /filename\*\s*=\s*"?(?:[\w!#$%&+^`{}~-]+'[^']*')?([^";]+)"?/i.exec(cd || '');
  if (star) {
    try {
      return decodeURIComponent(star[1].trim());
    } catch {
      /* fall through to the plain parameter */
    }
  }
  const plain = /filename\s*=\s*"([^"]*)"|filename\s*=\s*([^;]+)/i.exec(cd || '');
  let name = plain ? (plain[1] ?? plain[2]).trim() : '';
  // As reIDM reads it: UTF-8 written as it is, which a header is given here byte by byte, or encoded as in
  // an address.
  try {
    if (/^[\0-\xff]*[\x80-\xff]/.test(name)) name = new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(name, (c) => c.charCodeAt(0)));
    if (!name.includes(' ')) name = decodeURIComponent(name);
  } catch {
    /* it is what it looks like */
  }
  return name || null;
}

/** The size and the server's file name for a link nobody has requested yet. A HEAD request,
 *  which a one-time link does not count as its one download, with the browser's cookies where
 *  `credentialsFor` allows them. Never for incognito: that would use the normal profile. */
async function probeSize(url, credentials) {
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), 8000);
  try {
    const r = await fetch(url, { method: 'HEAD', credentials, cache: 'no-store', signal: ctl.signal });
    // A web page is the sign-in in the file's place, and its size says nothing about the file's.
    if (isHtml(r.headers.get('content-type'))) return { size: null, filename: null };
    const size = r.ok ? Number(r.headers.get('content-length')) || null : null;
    return { size, filename: r.ok ? dispositionName(r.headers.get('content-disposition')) : null };
  } catch {
    return { size: null, filename: null };
  } finally {
    clearTimeout(t);
  }
}

function dialogPost(m) {
  try {
    if (dialog.port) dialog.port.postMessage(m);
  } catch {
    /* the window is closing; `dialogGone` deals with it */
  }
}

function settle(q, choice) {
  if (q.answered) return;
  q.answered = true;
  clearTimeout(q.timer);
  q.resolve(choice);
}

/** Show the next request, or close the window when none is left. */
function advance() {
  if (dialog.current) clearTimeout(dialog.current.timer);
  dialog.current = null;
  const next = dialog.queue.shift();
  if (!next) {
    // Forget the window before it is gone, so a request arriving meanwhile opens a new one
    // instead of being shown in this one as it closes (and counted as cancelled).
    const id = dialog.windowId;
    Object.assign(dialog, { windowId: null, port: null });
    if (id != null) chrome.windows.remove(id).catch(() => {});
    return;
  }
  dialog.current = next;
  armDialogTimer(next);
  const r = next.req;
  const probing = !(r.size > 0) && r.probe !== false && !r.incognito && isHttp(r.url);
  dialogPost({
    type: 'info',
    id: next.id,
    url: r.url,
    from: hostOf(r.from) || null,
    filename: r.filename,
    size: r.size,
    sizeNote: r.sizeNote,
    dir: folderFor(r.filename || r.like, r.url, r.from),
    named: r.named || null,
    folders: r.torrent ? [] : folderChoices(),
    queues: status.queues || [],
    waiting: dialog.queue.length,
    fallback: FALLBACK_TEXT[r.fallback] || FALLBACK_TEXT.none,
    program: !!r.program,
    probing,
    // "Use this link to refresh …?" first; `ask` says whether *New download* then shows the
    // usual form or starts at once, as it would with the dialog off.
    refresh: r.refresh ? { name: r.refresh.name || `download #${r.refresh.id}` } : null,
    ask: !!settings.askBeforeDownload || !!r.program,
  });
  if (probing) {
    probeSize(r.url, credentialsFor(r.url, r.from, r.store)).then((p) => {
      if (dialog.current !== next) return;
      dialogPost({ type: 'size', id: next.id, size: p.size, note: 'checked when it starts', filename: r.nameFromServer ? p.filename : null, program: isProgram(p.filename) });
    });
  }
}

/** Whether the user is writing something in the page in front. */
async function userIsTyping() {
  try {
    const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
    if (!tab) return false;
    // A page that is busy, or has no content script, says nothing.
    return (await Promise.race([chrome.tabs.sendMessage(tab.id, { type: 'typing' }), new Promise((done) => setTimeout(done, 300))])) === true;
  } catch {
    return false;
  }
}

function openDialog() {
  if (dialog.windowId != null || dialog.creating) return;
  dialog.creating = true;
  const width = 560;
  const height = 400;
  (async () => {
    const opts = { url: chrome.runtime.getURL('confirm.html'), type: 'popup', width, height, focused: !(await userIsTyping()) };
    const w = await chrome.windows.getLastFocused().catch(() => null);
    if (w && w.width && w.left != null) {
      opts.left = Math.max(0, Math.round(w.left + (w.width - width) / 2));
      opts.top = Math.max(0, Math.round(w.top + (w.height - height) / 3));
    }
    try {
      const win = await chrome.windows.create(opts);
      dialog.windowId = win.id;
      if (!opts.focused) chrome.windows.update(win.id, { drawAttention: true }).catch(() => {});
    } catch (e) {
      // No window can be opened (a kiosk, a policy): don't hold the downloads hostage to it.
      console.warn('reIDM: could not open the download dialog', e);
      for (const q of dialog.queue.splice(0)) settle(q, { action: 'start', filename: q.req.filename, report: () => {} });
    } finally {
      dialog.creating = false;
    }
    // Closed before the browser had said which window it was, so `onRemoved` meant nothing then.
    const id = dialog.windowId;
    if (id != null && !(await chrome.windows.get(id).catch(() => null)) && dialog.windowId === id) dialogGone();
  })();
}

/** The name in an answer from the dialog, if the user gave it. */
const typedName = (m) => (m.edited && m.filename) || undefined;

/** The window closed, or its page went away. */
function dialogGone() {
  const shown = !!dialog.port;
  const cur = dialog.current;
  Object.assign(dialog, { windowId: null, port: null, current: null });
  // Closing the window while it shows a download is Cancel. Only a second later, though: when the
  // extension is reloaded or switched off its windows close first, and the user, who cancelled
  // nothing, must not lose the download. This worker is gone by then, and what it held goes back
  // to the browser.
  if (cur && !cur.answered) {
    clearTimeout(cur.timer);
    cur.timer = setTimeout(() => settle(cur, { action: 'cancel', filename: cur.req.filename, report: () => {} }), 1000);
  }
  if (!dialog.queue.length) return;
  if (shown) {
    // The others are still waiting for their answer: show them again.
    openDialog();
  } else {
    // The window closed before it ever showed anything. Nobody saw these, so nobody declined
    // them: the browser has them, as it would without reIDM.
    for (const q of dialog.queue.splice(0)) settle(q, { action: 'release', reason: 'the download dialog closed before it showed', report: () => {} });
  }
}

chrome.windows.onRemoved.addListener((windowId) => {
  if (windowId === dialog.windowId) dialogGone();
});

function onDialogConnect(port) {
  const windowId = port.sender && port.sender.tab ? port.sender.tab.windowId : null;
  if (dialog.port || (windowId !== dialog.windowId && !(dialog.creating && dialog.windowId == null))) {
    // A window left over from a worker that stopped: what it showed is no longer waiting.
    port.postMessage({ type: 'stale' });
    return;
  }
  if (dialog.windowId == null) dialog.windowId = windowId;
  dialog.port = port;
  port.onMessage.addListener((m) => {
    if (dialog.port !== port) return; // a window that is closing
    const cur = dialog.current;
    if (m.type === 'hello') {
      if (!cur) advance();
    } else if (m.type === 'answer' && cur && m.id === cur.id && !cur.answered) {
      if (m.noAsk && m.action !== 'cancel') {
        settings.askBeforeDownload = false;
        chrome.storage.sync.set({ askBeforeDownload: false }).catch(() => {});
      }
      if (m.action === 'cancel') {
        settle(cur, { action: 'cancel', filename: cur.req.filename, report: () => {} });
        advance();
        return;
      }
      const action = m.action === 'later' ? 'later' : 'start';
      // On a request that offered a refresh, anything but *Refresh* is a new download.
      const refresh = cur.req.refresh ? (m.action === 'refresh' ? 'yes' : 'no') : undefined;
      settle(cur, {
        action,
        refresh,
        filename: m.filename || cur.req.filename,
        typed: typedName(m),
        queue: m.queue,
        folder: m.folder,
        report: (r) => {
          if (dialog.current !== cur) return;
          if (r && r.ok) advance();
          else {
            const why = (r && r.error) || 'unknown error';
            dialogPost({ type: 'error', id: cur.id, text: `reIDM couldn't take it: ${why}. ${FALLBACK_TEXT[r && r.lost ? 'lost' : cur.req.fallback] || FALLBACK_TEXT.none}`, waiting: dialog.queue.length });
          }
        },
      });
    } else if (m.type === 'answer-all' && cur && !cur.answered) {
      // "Start all": every waiting download with the name it came with.
      for (const q of [cur, ...dialog.queue.splice(0)]) settle(q, { action: 'start', filename: q === cur ? m.filename || q.req.filename : q.req.filename, typed: q === cur ? typedName(m) : undefined, folder: q === cur ? m.folder : undefined, report: () => {} });
      advance();
    } else if (m.type === 'ack' && cur && cur.answered) {
      advance();
    }
  });
  port.onDisconnect.addListener(() => {
    if (dialog.port === port) dialogGone();
  });
}

chrome.runtime.onConnect.addListener((port) => {
  if (port.name !== 'confirm') return;
  // Content scripts can open a port as well, and must not answer for the user.
  if (((port.sender && port.sender.url) || '').startsWith(chrome.runtime.getURL('confirm.html'))) onDialogConnect(port);
  else port.disconnect();
});

/** How long the request now on screen waits for an answer. Armed when it is shown, not when it
 *  was queued: a deep queue would otherwise have every timer expire together, settling requests
 *  that were never displayed. */
function armDialogTimer(q) {
  clearTimeout(q.timer);
  q.timer = setTimeout(() => {
    // The user is away. A held download goes back to the browser (whose server may drop a
    // connection paused for this long); anything else is simply not downloaded.
    const i = dialog.queue.indexOf(q);
    if (i >= 0) dialog.queue.splice(i, 1);
    const say = (fallback) => dialogPost({ type: 'error', id: q.id, text: `Nobody answered for ${DIALOG_TIMEOUT_MS / 60000} minutes. ${FALLBACK_TEXT[fallback] || FALLBACK_TEXT.none}`, waiting: dialog.queue.length });
    settle(q, { action: 'release', reason: 'nobody answered the download dialog', report: (r) => r && r.lost && dialog.current === q && say('lost') });
    if (dialog.current === q) say(q.req.fallback);
    else if (dialog.current) dialogPost({ type: 'waiting', waiting: dialog.queue.length });
  }, DIALOG_TIMEOUT_MS);
}

/** Queue a request in the dialog. Resolves to `{action, filename, typed?, reason?, report(result)}`:
 *  `filename` as the dialog had it at the end, `typed` only if the user changed it. */
function askUser(req) {
  return new Promise((resolve) => {
    const q = { id: ++dialog.seq, req, resolve, answered: false, timer: null };
    dialog.queue.push(q);
    if (dialog.port && !dialog.current) advance();
    else if (dialog.port) dialogPost({ type: 'waiting', waiting: dialog.queue.length });
    else openDialog();
  });
}

/**
 * Ask when the user wants to be asked — and always for a program a page started by itself, and
 * while reIDM waits for a new address (`refresh`): the user armed that a moment ago in reIDM,
 * and whether this link is the one they meant is theirs to say, not a guess.
 * `req`: { url, filename, from?, size?, sizeNote?, probe?: false, incognito?, store?, nameFromServer?,
 *          named?, like?, torrent?, fallback: 'browser' | 'none', program?, refresh?: {id, name} }.
 * Without a `filename`, `named` says where its name will come from, and `like` is a name of its type,
 * for the folder.
 * Resolves to `{action, filename, typed?, queue?, folder?, refresh?: 'yes' | 'no', reason?, report(result)}`.
 */
async function maybeAsk(req) {
  await settingsReady;
  if (!settings.askBeforeDownload && !req.program && !req.refresh) return { action: 'start', filename: req.filename, report: () => {} };
  return askUser(req);
}

/** Run a hand-off after the dialog said yes; whatever happens, the dialog hears the outcome. */
async function deliver(choice, fn) {
  let r;
  try {
    r = await fn();
  } catch (e) {
    console.warn('reIDM: hand-off failed', e);
    r = { ok: false, error: errText(e) };
  }
  choice.report(r);
  return r;
}

// ── 2. links the content script took on click ───────────────────────────

/** A link the user clicked, which the content script stopped before the browser requested
 *  it. reIDM checks it first; `refuse_html` makes it decline a "file" link that actually
 *  answers with a web page (a login wall, a download page), which the browser should then open.
 *  Anything but `ok` makes the content script give the click back to the browser. */
async function captureLink(msg, sender) {
  await settingsReady;
  await statusSeeded;
  const url = msg.url;
  if (/^magnet:/i.test(url || '')) return captureMagnet(msg, sender);
  await pausedReady;
  if (!settings.capture || !isHttp(url) || isIgnored(url) || hostSkipped(url) || reidmPageOnly(url)) return { ok: false, error: 'not captured' };
  // The frame with the link, and the page around it, which is the one the popup's switches name.
  const pages = [sender.url, sender.tab && sender.tab.url].filter(Boolean);
  if (pages.some(hostSkipped)) return { ok: false, error: 'site is on the never-capture list' };
  if ([url, ...pages].some(sitePaused)) return { ok: false, error: 'paused on this site' };
  const incognito = !!(sender.tab && sender.tab.incognito);
  if (incognito && !settings.captureIncognito) return { ok: false, error: 'incognito' };
  // Asked for by hand, so a video's page is the video; from a plain click it is the browser's to open.
  if (msg.wanted && (reidmVideoPage(url) || isStream(url))) {
    return tellResult(await downloadVideoPage(url, null, null, { ...(await tabContext(sender.tab)), url: sender.url }));
  }
  if (msg.wanted) wantedUntil = Date.now() + WANTED_MS;
  let filename = msg.filename || nameFromUrl(url) || undefined;
  // The frame the click came from, not the top-level page: a Referer-checking host wants
  // the page hosting the link, and in an iframe that is `sender.url`.
  const from = sender.url || (sender.tab && sender.tab.url) || undefined;
  const store = await cookieStoreFor(sender.tab ? sender.tab.id : null, incognito);
  if (smallest() && !msg.wanted && !incognito) {
    const { size } = await probeSize(url, credentialsFor(url, from, store));
    if (size && size < smallest()) return { ok: false, error: tooSmall().why };
  }
  const armed = await refreshArmed(url);
  const choice = await maybeAsk({ url, from, filename, incognito, store, nameFromServer: !msg.filename, fallback: 'browser', program: isProgram(filename), refresh: armed });
  // Cancelled: the click is used up and nothing downloads. `ok` so the page doesn't hand the
  // click back to the browser.
  if (choice.action === 'cancel') {
    recordCapture({ url, filename, outcome: 'cancelled' });
    return { ok: true, cancelled: true };
  }
  if (choice.action === 'release') return { ok: false, error: choice.reason };
  filename = choice.filename || filename;
  const r = await deliver(choice, async () => send({
    url,
    // The page's own name for it (its `download` attribute). One guessed from the address isn't sent:
    // it would keep reIDM from using the server's.
    filename: choice.typed || msg.filename || undefined,
    referer: msg.noreferrer ? undefined : refererFor(from, url),
    ...(await cookiesFor(url, store, from, sender.tab && sender.tab.url)),
    user_agent: navigator.userAgent,
    verify: true,
    refuse_html: true,
    ...whereTo(choice),
    ...refreshFields(choice, armed),
  }).then((res) => noteOffer(res, armed, choice)));
  if (r.ok) {
    recordCapture({ url, filename: listedName(r, filename), outcome: r.outcome, id: r.id });
    flashBadge(r.outcome === 'already_complete' ? '=' : '✓', '#2ea053', 2500);
    announce(r, filename || nameFromUrl(url));
  } else {
    recordCapture({ url, filename, error: r.error || 'refused' });
  }
  return r;
}

/** A magnet link the user clicked: a torrent for reIDM. Its name is the link's `dn`; its size
 *  is known only once peers describe it. */
async function captureMagnet(msg, sender) {
  if (!settings.capture) return { ok: false, error: 'capture is off' };
  if (!settings.captureMagnets) return { ok: false, error: 'magnet links are left to another program' };
  if (torrentsOff()) return { ok: false, error: 'torrents are switched off in reIDM' };
  await pausedReady;
  const page = sender.url || (sender.tab && sender.tab.url);
  if (sitePaused(page)) return { ok: false, error: 'paused on this site' };
  const incognito = !!(sender.tab && sender.tab.incognito);
  if (incognito && !settings.captureIncognito) return { ok: false, error: 'incognito' };
  let dn = null;
  try {
    dn = new URLSearchParams(msg.url.slice(msg.url.indexOf('?') + 1)).get('dn');
  } catch {
    /* no name, then */
  }
  const name = dn || 'torrent';
  const choice = await maybeAsk({ url: msg.url, filename: name, sizeNote: 'known once peers describe the torrent', probe: false, torrent: true, fallback: 'browser' });
  if (choice.action === 'cancel') {
    recordCapture({ url: msg.url, filename: name, outcome: 'cancelled' });
    return { ok: true, cancelled: true };
  }
  if (choice.action === 'release') return { ok: false, error: choice.reason };
  // The name is the torrent's own; an edited one is not sent, as reIDM names it from the torrent.
  const r = await deliver(choice, () => send({ url: msg.url, referer: refererFor(page, page), ...whereTo(choice) }));
  if (r.ok) {
    recordCapture({ url: msg.url, filename: name, outcome: r.outcome, id: r.id });
    flashBadge('✓', '#2ea053', 2500);
    announce(r, dn || 'the torrent');
  } else {
    recordCapture({ url: msg.url, filename: name, error: r.error || 'refused' });
  }
  return r;
}

/**
 * Hand over a link that the browser isn't downloading. Some sites give a file to nobody but the browser
 * (403 to all others), and then it would only fail in reIDM's list: so reIDM looks first, and the browser
 * downloads what only it can have. Anything else that is wrong is reIDM's to say and to try again.
 */
async function sendOrBrowser(details, ctx) {
  // One that waits is asked for when its time comes; and many at once would all be asked for now.
  if (details.later || details.queue || details.refresh_id || ctx.many) return send(details);
  const r = await send({ ...details, check: true, within_ms: CHECK_MS });
  if (r.ok || r.unreachable || r.quit) return r;
  if (r.forbidden && (await browserTakes(details, ctx))) return { ok: true, outcome: 'browser', name: details.filename };
  return send(details);
}

/** Have the browser download `details.url` itself, as a download of this extension's, which `keepReason`
 *  leaves alone. True once it is coming; false, with nothing left behind, if the site refuses the browser too. */
async function browserTakes({ url, filename, referer }, ctx) {
  if (ctx.incognito && !FIREFOX) return false; // Chrome would fetch it with the normal profile
  const what = { url, saveAs: false };
  if (FIREFOX) {
    Object.assign(what, { incognito: !!ctx.incognito, cookieStoreId: ctx.storeId || undefined });
    if (referer) what.headers = [{ name: 'Referer', value: referer }];
  }
  let id = null;
  // Once more without the name, should the browser object to that.
  for (const name of new Set([baseName(filename) || undefined, undefined])) {
    id = id ?? (await chrome.downloads.download({ ...what, filename: name }).catch(() => null));
  }
  if (id == null) return false;
  for (let i = 0; i < 60; i++) {
    const [d] = await chrome.downloads.search({ id }).catch(() => []);
    if (!d || d.error === 'USER_CANCELED') return true; // the user has seen it, and decided
    // A page that says no, saved under the file's name, is no file.
    const page = isHtml(d.mime) && !/\.x?html?$/i.test(nameFromUrl(url) || '');
    if (d.state === 'interrupted' || (page && (d.bytesReceived > 0 || d.state === 'complete'))) {
      if (d.state === 'complete') await callback((done) => chrome.downloads.removeFile(id, done));
      await cancelAndErase(id);
      return false;
    }
    if (d.state === 'complete' || d.bytesReceived > 0) return true;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  return true; // still asking, or the user is being asked where to
}

/** A link the user handed over explicitly — a menu, the popup — so there is no browser copy:
 *  a refusal means nothing was downloaded, and says so. `from` is the page it was on, if any. */
async function addLink(url, ctx, { from, filename } = {}) {
  await settingsReady;
  if (!isHttp(url)) return { ok: false, error: 'that is not an http or https link' };
  // Asked for as it is, a video's page would be saved as a web page, and a stream as its playlist.
  if (reidmVideoPage(url) || isStream(url)) return downloadVideoPage(url, null, null, { ...ctx, url: from });
  if (ctx.incognito && !settings.captureIncognito) return { ok: false, error: INCOGNITO_OFF };
  const proposed = filename || nameFromUrl(url) || undefined;
  const armed = await refreshArmed(url);
  const choice = await maybeAsk({ url, from, filename: proposed, incognito: ctx.incognito, store: ctx.storeId, nameFromServer: !filename, fallback: 'none', refresh: armed });
  if (choice.action === 'cancel' || choice.action === 'release') {
    const r = { ok: false, cancelled: true, error: 'cancelled' };
    recordResult(url, proposed, r);
    return r;
  }
  const name = choice.filename || proposed;
  const r = await deliver(choice, async () => sendOrBrowser({
    url,
    referer: refererFor(from, url),
    filename: choice.typed || filename, // see `captureLink`
    ...(await cookiesFor(url, ctx.storeId, from, from && ctx.url)),
    user_agent: navigator.userAgent,
    ...whereTo(choice),
    ...refreshFields(choice, armed),
  }, ctx).then((res) => noteOffer(res, armed, choice)));
  recordResult(url, listedName(r, name), r);
  return r;
}

// ── 3. media sniffing ───────────────────────────────────────────────────

const MEDIA_EXTS = ['m3u8', 'mpd', 'mp4', 'm4v', 'webm', 'mkv', 'mov', 'flv', 'mp3', 'm4a', 'flac', 'ogg', 'opus', 'wav', 'aac'];
const MEDIA_EXT = new RegExp(`\\.(${MEDIA_EXTS.join('|')})(\\?|#|$)`, 'i');
const MANIFEST_EXT = /\.(m3u8|mpd)(\?|#|$)/i;
/** Pieces of a stream, which are useless on their own and would bury the real entries. */
const SEGMENT = /\.(ts|m4s|cmfv|cmfa)(\?|#|$)|[/_-](seg|segment|chunk|frag|fragment)[-_]?\d+|\/range\/\d+-\d+/i;
const MANIFEST_MIME = /mpegurl|dash\+xml/i;
const MEDIA_MIME = /^(video|audio)\//i;
/** YouTube's own player traffic: its formats come through the quality picker instead. */
const SKIP_MEDIA_HOST = /(^|\.)googlevideo\.com$/i;

/** Counters for DevTools and the browser test: how often the network listeners run. */
const stats = { sniffed: 0, manifestFetches: 0, statusWrites: 0, lastSniffed: [] };
// Counted for the browser test: how often pages make the network listeners run, and the last
// few requests they saw (type, tab and address), so a failing check can say which it was. The
// worker's own requests (tab -1: its pings to reIDM, its manifest fetches) are not a page's cost
// and are counted elsewhere (`manifestFetches`).
function sniffed(d) {
  if (d.tabId < 0) return;
  stats.sniffed++;
  stats.lastSniffed.push(`${d.type} tab ${d.tabId} ${d.url}`);
  if (stats.lastSniffed.length > 8) stats.lastSniffed.shift();
}

/** tabId -> Map(url -> {url, kind, at, mime?, size?, formats?}) */
const mediaByTab = new Map();
/** Addresses that end like a stream's and have answered with something else; the page tells of them too. */
const noStream = new Set();
/** tabId -> Map(manifest address without its query -> when it may be fetched again). A
 *  successful fetch never is; a failed one (an expired token, a network error) is retried after
 *  a pause, instead of being skipped for the tab's whole life. */
const manifestsFetched = new Map();
const MANIFEST_RETRY_MS = 30_000;

// What a page may report, and how much of it. A page — any script on it, an advert included —
// can post messages to the content script, so nothing it says is stored unchecked.
const MAX_URL = 4096;
const MAX_ITEMS_PER_MESSAGE = 100;
const MAX_FORMATS = 64;
const MAX_PER_TAB = 200;
const REPORTED_KINDS = new Set(['media', 'video', 'audio', 'stream', 'link', 'source']);
const okUrl = (u) => typeof u === 'string' && u.length <= MAX_URL && isHttp(u);
const short = (s, n = 200) => (typeof s === 'string' ? s.slice(0, n) : null);
const num = (n) => (Number.isFinite(Number(n)) && n !== null && n !== '' ? Number(n) : null);

function cleanFormat(f) {
  if (!f || typeof f !== 'object') return null;
  const mime = /^(video|audio|application)\/[\w.+-]{1,60}$/i.test(f.mime || '') ? f.mime : null;
  return {
    itag: Number.isInteger(f.itag) ? f.itag : null,
    quality: short(f.quality, 40),
    width: num(f.width),
    height: num(f.height),
    bitrate: num(f.bitrate),
    fps: num(f.fps),
    size: num(f.size),
    mime,
    codecs: short(f.codecs, 100),
    videoCodec: short(f.videoCodec, 20),
    audioCodec: short(f.audioCodec, 20),
    audioOnly: !!f.audioOnly,
    hasAudio: !!f.hasAudio,
    drc: !!f.drc,
    lang: /^[a-z0-9]+(-[a-z0-9]+)*$/i.test(f.lang || '') && f.lang.length <= 20 ? f.lang : null,
    kind: short(f.kind, 40),
    url: okUrl(f.url) ? f.url : null,
    manifest: okUrl(f.manifest) ? f.manifest : null,
  };
}
const cleanFormats = (list) => (Array.isArray(list) ? list.slice(0, MAX_FORMATS).map(cleanFormat).filter(Boolean) : undefined);

// An MV3 service worker is stopped whenever Chrome likes, and module-scope state goes with it.
// Each tab's media is mirrored to session storage under its own key, which lives exactly as
// long as "a page that is still open" can, and only the tabs that changed are written.
const MEDIA_PREFIX = 'reidm-media:';
const dirtyTabs = new Set();
let persistTimer = null;

function persistMedia(tabId) {
  dirtyTabs.add(tabId);
  if (persistTimer) return;
  persistTimer = setTimeout(async () => {
    persistTimer = null;
    // Never write before the stored lists are merged in, or a worker just woken by a request
    // would replace a tab's full list with the one entry it has seen.
    await mediaReady;
    const set = {};
    const gone = [];
    for (const t of dirtyTabs) {
      const map = mediaByTab.get(t);
      if (map && map.size) set[MEDIA_PREFIX + t] = [...map.values()];
      else gone.push(MEDIA_PREFIX + t);
    }
    dirtyTabs.clear();
    try {
      if (Object.keys(set).length) await chrome.storage.session.set(set);
      if (gone.length) await chrome.storage.session.remove(gone);
    } catch (e) {
      console.warn('reIDM: could not store the media list', e);
    }
  }, 250);
}

/** Merge what an earlier worker stored with whatever this one has seen since it woke. */
async function restoreMedia() {
  try {
    const all = await chrome.storage.session.get(null);
    for (const [key, list] of Object.entries(all)) {
      if (!key.startsWith(MEDIA_PREFIX) || !Array.isArray(list)) continue;
      const tabId = Number(key.slice(MEDIA_PREFIX.length));
      if (!mediaByTab.has(tabId)) mediaByTab.set(tabId, new Map());
      const map = mediaByTab.get(tabId);
      for (const e of list) {
        const mine = map.get(e.url);
        if (!mine) map.set(e.url, e);
        else for (const [k, v] of Object.entries(e)) if (mine[k] == null && v != null) mine[k] = v;
      }
    }
  } catch {
    /* nothing to restore */
  }
}

/** Every reader awaits this: a worker that has just been woken would otherwise report an empty
 *  list for a page that is plainly playing video. */
const mediaReady = restoreMedia();

// ── manifest parsing, in the worker ─────────────────────────────────────
//
// The MAIN-world hook also parses manifests, but it can miss one — a player in a worker, a
// frame the hook can't see. `webRequest` sees the answer regardless, so the worker re-fetches
// a manifest itself (it has host permissions) — once per address and tab, and never one it
// fetched itself: its own requests are seen by its own listeners too (tab −1), and re-fetching
// those fed a loop of thousands of requests a second on a live stream.

function codecNames(codecs) {
  const c = String(codecs || '').toLowerCase();
  return {
    video: c.includes('av01') ? 'AV1'
      : c.includes('vp9') || c.includes('vp09') ? 'VP9'
      : c.includes('avc1') || c.includes('h264') ? 'H.264'
      : c.includes('hev1') || c.includes('hvc1') ? 'H.265' : null,
    audio: c.includes('opus') ? 'Opus' : c.includes('mp4a') ? 'AAC' : null,
  };
}

// Both read a page's own text, so both go through it once, forwards, whatever is in it: while the
// worker is busy no held download is answered, in any tab. inject.js has the same two, for what only
// the page can read.
//
// Every quality keeps its manifest's address, and is fetched by it: a quality's own playlist often has
// the picture alone, its sound being in another, and most of DASH's have no address of their own.

function parseHLS(body, baseUrl) {
  const out = [];
  let variant = null; // described, and waiting for the line with its address
  for (const raw of body.split('\n')) {
    const line = raw.trim();
    if (line.startsWith('#EXT-X-STREAM-INF')) {
      const res = /RESOLUTION=(\d+)x(\d+)/i.exec(line);
      // The average first, as yt-dlp does, which is asked for a quality by it.
      const bw = /AVERAGE-BANDWIDTH=(\d+)/i.exec(line) || /BANDWIDTH=(\d+)/i.exec(line);
      const codecs = /CODECS="([^"]+)"/i.exec(line);
      const name = /NAME="([^"]+)"/i.exec(line);
      const n = codecNames(codecs && codecs[1]);
      const audioOnly = !res && !n.video && !!n.audio;
      variant = {
        quality: name ? name[1] : res ? `${res[2]}p` : audioOnly && bw ? `${Math.round(bw[1] / 1000)}k` : null,
        width: res ? Number(res[1]) : null,
        height: res ? Number(res[2]) : null,
        bitrate: bw ? Number(bw[1]) : null,
        videoCodec: n.video,
        audioCodec: n.audio,
        codecs: codecs ? codecs[1] : null,
        audioOnly,
        kind: 'hls-variant',
        manifest: baseUrl,
      };
    } else if (variant && line && !line.startsWith('#')) {
      out.push({ ...variant, url: new URL(line, baseUrl).href });
      variant = null;
      if (out.length >= MAX_FORMATS) break;
    }
  }
  return out;
}

function parseDASH(body, baseUrl) {
  const out = [];
  let set = ''; // the set a quality is in: what stands there counts for each of its qualities
  const tags = /<(AdaptationSet|Representation)\b([^<>]*)>/g;
  for (let m; out.length < MAX_FORMATS && (m = tags.exec(body));) {
    if (m[1] === 'AdaptationSet') {
      set = m[2];
      continue;
    }
    const attr = (n) => (new RegExp(`\\b${n}="([^"]*)"`).exec(m[2]) || new RegExp(`\\b${n}="([^"]*)"`).exec(set) || [])[1] || null;
    const mime = attr('mimeType') || attr('contentType');
    if (mime && !/^(video|audio)/.test(mime)) continue; // subtitles, pictures for the seek bar
    const audioOnly = /^audio/.test(mime || '');
    const height = attr('height');
    const bitrate = Number(attr('bandwidth')) || null;
    const n = codecNames(attr('codecs'));
    out.push({
      quality: height ? `${height}p` : bitrate ? `${Math.round(bitrate / 1000)}k` : attr('id'),
      width: attr('width') ? Number(attr('width')) : null,
      height: height ? Number(height) : null,
      bitrate,
      mime,
      codecs: attr('codecs'),
      videoCodec: n.video,
      audioCodec: n.audio,
      audioOnly,
      kind: 'dash-representation',
      manifest: baseUrl,
    });
  }
  return out;
}

/** How much of a manifest is read, and for how long: one may be endless. */
const MANIFEST_BYTES = 2 * 1024 * 1024;
const MANIFEST_TIME_MS = 10_000;

async function readStart(r, limit) {
  if (!r.body) return '';
  const reader = r.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  for (let n = 0; n < limit;) {
    const { done, value } = await reader.read();
    if (done) return text;
    n += value.length;
    text += decoder.decode(value, { stream: true });
  }
  reader.cancel().catch(() => {});
  return text;
}

/** Re-fetch a manifest and return its variants. Resolves to [] on anything unexpected. */
async function formatsForManifest(url, credentials) {
  stats.manifestFetches++;
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), MANIFEST_TIME_MS);
  try {
    // A rejected promise means the fetch failed (a network error, a 403 from an expired token),
    // which `noteManifest` retries later. An OK answer with nothing to parse — a media playlist,
    // say — is a real answer and must not be retried.
    const r = await fetch(url, { credentials, cache: 'no-store', signal: ctl.signal });
    if (!r.ok) throw new Error(`manifest answered HTTP ${r.status}`);
    const body = await readStart(r, MANIFEST_BYTES);
    if (body.includes('#EXTM3U')) return parseHLS(body, url);
    if (body.includes('<MPD') || body.includes('<Representation')) return parseDASH(body, url);
    return [];
  } finally {
    clearTimeout(t);
  }
}

/** Manifests waiting to be read, two at a time, however many a page asks for at once. */
const manifestQueue = [];
let manifestsReading = 0;
function readNextManifest() {
  while (manifestsReading < 2 && manifestQueue.length) {
    manifestsReading++;
    manifestQueue.shift()().finally(() => {
      manifestsReading--;
      readNextManifest();
    });
  }
}

function record(tabId, url, kind, extra = {}) {
  if (tabId === undefined || tabId < 0 || !okUrl(url) || isIgnored(url) || noStream.has(url)) return;
  if (incognitoTabs.has(tabId) && !settings.captureIncognito) return;
  if (!mediaByTab.has(tabId)) mediaByTab.set(tabId, new Map());
  const tab = mediaByTab.get(tabId);
  const prev = tab.get(url);
  if (prev) {
    // A later sighting may know more (a size, a MIME type, the variants); keep the first
    // sighting's time.
    let changed = false;
    for (const [k, v] of Object.entries(extra)) {
      if (v == null) continue;
      if (k === 'formats' ? v.length && JSON.stringify(v) !== JSON.stringify(prev.formats) : prev[k] == null) {
        prev[k] = v;
        changed = true;
      }
    }
    if (changed) persistMedia(tabId);
    return;
  }
  const entry = { url, kind, at: Date.now() };
  for (const [k, v] of Object.entries(extra)) if (v != null) entry[k] = v;
  tab.set(url, entry);
  // Keep the per-tab list from growing without bound on a long-running player.
  if (tab.size > MAX_PER_TAB) {
    const oldest = [...tab.entries()].sort((a, b) => a[1].at - b[1].at)[0];
    tab.delete(oldest[0]);
  }
  showCount(tabId);
  persistMedia(tabId);
}

function manifestKey(url) {
  try {
    const u = new URL(url);
    return u.origin + u.pathname; // tokens in the query change on every poll of a live stream
  } catch {
    return url;
  }
}

/** A manifest the page has been answered with. `from` is what asked for it (empty when the browser
 *  doesn't say) and `store` its cookie store. */
function noteManifest(tabId, url, extra, { from = '', store } = {}) {
  if (tabId === undefined || tabId < 0) return;
  record(tabId, url, 'stream', extra);
  // This worker's requests are the normal profile's: the site would learn that both are the same
  // person. An incognito page's manifest is listed as it is, without its qualities.
  if (incognitoTabs.has(tabId)) return;
  const key = manifestKey(url);
  if (!manifestsFetched.has(tabId)) manifestsFetched.set(tabId, new Map());
  const done = manifestsFetched.get(tabId);
  const entry = (mediaByTab.get(tabId) || new Map()).get(url);
  if (entry && entry.formats && entry.formats.length) return;
  const retryAt = done.get(key);
  if (retryAt === undefined ? done.size >= MAX_PER_TAB : Date.now() < retryAt) return;
  // Infinity: one successful fetch is enough, even when it held no variants (a media playlist).
  done.set(key, Infinity);
  // Fetch and parse it out-of-band; the picker can then offer real variants even if the page
  // fetched the manifest where the hook could not see it.
  manifestQueue.push(async () => {
    if (manifestsFetched.get(tabId) !== done) return; // the page has gone meanwhile
    try {
      const formats = await formatsForManifest(url, credentialsFor(url, from, store));
      if (!formats.length) return;
      await mediaReady;
      record(tabId, url, 'stream', { formats: cleanFormats(formats) });
    } catch {
      done.set(key, Date.now() + MANIFEST_RETRY_MS);
    }
  });
  readNextManifest();
}

/** What a listener waits for: whose tab it is, and what the user wants of incognito ones. */
const mediaRulesReady = Promise.all([settingsReady, tabsKnown]);

async function onMediaRequest(d) {
  sniffed(d);
  if (d.incognito) incognitoTabs.add(d.tabId); // Firefox says so
  await mediaRulesReady;
  if (d.tabId < 0 || SKIP_MEDIA_HOST.test(hostOf(d.url))) return;
  // Only listed for now. Any page can ask for any address, and an answer worth reading again has
  // to come first: see `onMediaResponse`.
  if (MANIFEST_EXT.test(d.url)) record(d.tabId, d.url, 'stream');
  else if (MEDIA_EXT.test(d.url) && !SEGMENT.test(d.url)) record(d.tabId, d.url, 'media');
}

// Many players fetch media from addresses with no recognisable extension. The response's own
// Content-Type says what it is, and Content-Length/Content-Range how big.
async function onMediaResponse(d) {
  sniffed(d);
  if (d.incognito) incognitoTabs.add(d.tabId);
  await mediaRulesReady;
  if (d.tabId < 0 || SKIP_MEDIA_HOST.test(hostOf(d.url))) return;
  if (d.statusCode >= 300 || SEGMENT.test(d.url)) return;
  let mime = '';
  let size = null;
  for (const h of d.responseHeaders || []) {
    const n = h.name.toLowerCase();
    if (n === 'content-type') mime = String(h.value || '').split(';')[0].trim().toLowerCase();
    else if (n === 'content-range') {
      const m = /\/(\d+)\s*$/.exec(h.value || '');
      if (m) size = Number(m[1]);
    } else if (n === 'content-length' && size == null && d.statusCode === 200) size = Number(h.value) || null;
  }
  // The extension counts in the path only: in the query (`/logout?x=.m3u8`) a page can put anything.
  // Called like a stream and something else: its address was listed before it answered.
  if (/\b(json|html)$/.test(mime) && MANIFEST_EXT.test(d.url)) {
    noStream.add(d.url);
    if (noStream.size > 200) noStream.delete(noStream.values().next().value);
    if ((mediaByTab.get(d.tabId) || new Map()).delete(d.url)) {
      showCount(d.tabId);
      persistMedia(d.tabId);
    }
  }
  if (MANIFEST_MIME.test(mime) || (MANIFEST_EXT.test(manifestKey(d.url)) && !/\b(json|html)$/.test(mime))) noteManifest(d.tabId, d.url, { mime: mime || null }, { from: d.initiator || d.originUrl, store: d.cookieStoreId });
  else if (MEDIA_MIME.test(mime) && mime !== 'video/mp2t') {
    // Tiny responses are a player's probes and preview sprites, not something to download.
    // A sound that is small is one all the same: a voice message, a signal.
    if (size == null || size > (mime.startsWith('audio/') ? 4 : 64) * 1024) record(d.tabId, d.url, mime.startsWith('audio/') ? 'audio' : 'video', { mime, size });
  }
}

// The filters run in the browser process: requests that can't be media — images, scripts,
// fonts, stylesheets, pings — never reach this worker, so it can go idle on a busy page.
const MEDIA_REQUESTS = {
  urls: MEDIA_EXTS.map((e) => `*://*/*.${e}*`),
  types: ['main_frame', 'sub_frame', 'media', 'xmlhttprequest', 'object', 'other'],
};
const MEDIA_RESPONSES = { urls: ['http://*/*', 'https://*/*'], types: ['media', 'xmlhttprequest'] };

/** The network listeners exist only while media detection is on. They don't need to be there
 *  at start-up to wake the worker: nothing depends on them but the media lists. */
function applySniffing() {
  const on = !!settings.sniffMedia;
  const has = chrome.webRequest.onBeforeRequest.hasListener(onMediaRequest);
  if (on && !has) {
    chrome.webRequest.onBeforeRequest.addListener(onMediaRequest, MEDIA_REQUESTS);
    chrome.webRequest.onResponseStarted.addListener(onMediaResponse, MEDIA_RESPONSES, ['responseHeaders']);
  } else if (!on && has) {
    chrome.webRequest.onBeforeRequest.removeListener(onMediaRequest);
    chrome.webRequest.onResponseStarted.removeListener(onMediaResponse);
  }
  syncPageHook();
}

/**
 * The MAIN-world hook (inject.js) is a content script registered here, not a `<script>` the
 * content script adds: registered for `document_start` in the page's world it runs before the
 * page's own scripts, a page's CSP can't block it, and it needs no web-accessible resource
 * that any site could fetch. (A page that looks for it can still tell: its `fetch` is wrapped.) It is registered only while media
 * detection is on, so with it off no page has its `fetch` wrapped.
 */
const HOOK_ID = 'reidm-hook';
let hookSync = Promise.resolve();
function syncPageHook() {
  hookSync = hookSync.then(async () => {
    try {
      const want = !!settings.sniffMedia;
      const have = (await chrome.scripting.getRegisteredContentScripts({ ids: [HOOK_ID] })).length > 0;
      if (want && !have) {
        await chrome.scripting.registerContentScripts([
          { id: HOOK_ID, js: ['inject.js'], matches: ['<all_urls>'], allFrames: true, runAt: 'document_start', world: 'MAIN', persistAcrossSessions: true },
        ]);
      } else if (!want && have) {
        await chrome.scripting.unregisterContentScripts({ ids: [HOOK_ID] });
      }
    } catch (e) {
      console.warn('reIDM: could not register the page hook', e);
    }
  });
  return hookSync;
}

// Registered synchronously, as every listener must be; removed again below if the setting is off.
chrome.webRequest.onBeforeRequest.addListener(onMediaRequest, MEDIA_REQUESTS);
chrome.webRequest.onResponseStarted.addListener(onMediaResponse, MEDIA_RESPONSES, ['responseHeaders']);
settingsReady.then(applySniffing);

function forgetTab(tabId) {
  mediaByTab.delete(tabId);
  manifestsFetched.delete(tabId);
  persistMedia(tabId);
}

chrome.tabs.onRemoved.addListener((tabId) => {
  forgetTab(tabId);
  incognitoTabs.delete(tabId);
});
chrome.tabs.onUpdated.addListener((tabId, info) => {
  if (info.status === 'loading' && info.url) {
    // A new document in the tab: the previous page's media is no longer relevant.
    forgetTab(tabId);
    showCount(tabId);
  }
});

// ── 3b. handing a chosen video format to reIDM ──────────────────────────

/** File extensions a format's name may end in; anything else a page claims becomes .mp4. */
const MEDIA_NAME_EXT = new Set(['mp4', 'm4v', 'webm', 'mkv', 'mov', 'mp3', 'm4a', 'aac', 'ogg', 'oga', 'opus', 'flac', 'wav', 'flv', 'ts']);

/** A title as part of a file name. */
const fileTitle = (title) => title.replace(/[/\\?%*:|"<>]/g, '_').replace(/\s+/g, ' ').trim().slice(0, 120);

/** A safe-ish file name: "Title 1080p.mp4". reIDM sanitises it again on its side. */
function formatFilename(title, format, url) {
  const ext = (() => {
    const m = /^(?:video|audio)\/(?:x-)?([\w]+)/i.exec(format.mime || '');
    if (m && MEDIA_NAME_EXT.has(m[1].toLowerCase())) return m[1].toLowerCase();
    if (m && /^mpeg$/i.test(m[1])) return format.mime.startsWith('audio') ? 'mp3' : 'mp4';
    const u = /\.([a-z0-9]{2,4})(?:\?|#|$)/i.exec(url || '');
    return u && MEDIA_NAME_EXT.has(u[1].toLowerCase()) ? u[1].toLowerCase() : 'mp4';
  })();
  const base = fileTitle(title || 'video');
  const q = format.quality ? ` ${String(format.quality).replace(/[/\\?%*:|"<>]/g, '_')}` : '';
  const a = format.audioOnly ? ' (audio)' : '';
  return `${base}${q}${a}.${ext}`;
}

/**
 * The yt-dlp format selector for a format picked in the list: that exact format when yt-dlp
 * offers it (its list is not always the page's), else the best at the same height — H.264 with
 * AAC first, which plays anywhere. A format without sound gets the best audio in its own
 * container joined to it (WebM with Opus, MP4 with AAC), so the file stays the type the dialog
 * named rather than becoming an MKV. "Stable volume" audio is yt-dlp's `<itag>-drc`, else the
 * plain one. The language of a dub isn't part of it: reIDM puts that into every choice. reIDM names the file after yt-dlp's result, whatever the extension sent.
 */
function ytdlpFormat(f) {
  const id = Number.isInteger(f.itag) ? String(f.itag) : null;
  if (f.audioOnly) return [id && f.drc ? `${id}-drc` : null, id, 'bestaudio[ext=m4a]', 'bestaudio'].filter(Boolean).join('/');
  const h = Number(f.height) || parseInt(f.quality, 10) || 0;
  const cap = h ? `[height<=${h}]` : '';
  const audio = /webm/i.test(f.mime || '') ? 'bestaudio[ext=webm]' : 'bestaudio[ext=m4a]';
  const alts = [];
  if (id) alts.push(...(f.hasAudio ? [id] : [`${id}+${audio}`, `${id}+bestaudio`]));
  alts.push(`bestvideo${cap}[vcodec^=avc1]+bestaudio[ext=m4a]`, `bestvideo${cap}+bestaudio`, `best${cap}`);
  return alts.join('/');
}

/** Whether the reIDM that answers can fetch videos through yt-dlp (0.5 and later); starts it
 *  if it is not running. An older one would save the video's web page instead. */
async function reidmResolves() {
  let info = await ping();
  if (!info && (await launchReidm())) info = await ping();
  if (!info) return { ok: false, error: 'reIDM is not running' };
  if (!info.media) return { ok: false, error: `downloading videos from this site needs reIDM 0.5 or later (this is ${info.version || 'an older one'}); update reIDM` };
  return { ok: true };
}

/** A video that only yt-dlp can resolve — a page on YouTube, a stream elsewhere: hand reIDM the
 *  address and a format, and yt-dlp fetches and joins the pieces. Without a format (`f`) it comes as set in
 *  reIDM's Options; without a `title` it is named after its own, which yt-dlp finds out. */
async function downloadVideoPage(page, title, f, ctx) {
  await settingsReady;
  if (ctx.incognito && !settings.captureIncognito) return { ok: false, error: INCOGNITO_OFF };
  const can = await reidmResolves();
  if (!can.ok) return can;
  const quality = !!f && (f.itag != null || !!f.quality);
  const proposed = title ? (quality ? formatFilename(title, f, page) : `${title.replace(/[/\\?%*:|"<>]/g, '_').slice(0, 120)}.mp4`) : undefined;
  const choice = await maybeAsk({
    url: page,
    from: ctx.url,
    filename: proposed,
    named: 'the video’s title',
    like: f && f.audio ? 'sound.mp3' : 'video.mp4',
    size: f && f.size > 0 ? f.size : null,
    sizeNote: 'known once the download starts',
    probe: false,
    fallback: 'none',
  });
  const name = choice.filename || proposed;
  const label = name || `the video from ${hostOf(page)}`;
  if (choice.action === 'cancel' || choice.action === 'release') {
    const r = { ok: true, cancelled: true };
    recordResult(page, label, r);
    return r;
  }
  const r = await deliver(choice, async () => send({
    url: page,
    // The page's title was only proposed: with a name for videos set in Options, reIDM names it by that.
    filename: choice.typed || (status.videoName ? undefined : name),
    ...whereTo(choice),
    referer: refererFor(ctx.url || page, page),
    // The signed-in user's cookies let yt-dlp fetch what they can watch (age checks, members).
    ...(await cookiesFor(page, ctx.storeId, ctx.url, ctx.tab ? ctx.tab.url : ctx.url)),
    user_agent: navigator.userAgent,
    // Nothing chosen: the quality set in reIDM's Options, which one before 0.31 doesn't have.
    media: f ? { format: f.ytdlp || ytdlpFormat(f), audio: f.audio || undefined, audio_lang: f.lang || undefined } : status.mediaDefault ? true : { format: BEST },
  }));
  recordResult(page, label, r);
  return { ...r, name: label };
}

/** The best picture and sound there is, joined: for a stream nothing more is known of. */
const BEST = 'bestvideo*+bestaudio/best';

/**
 * The yt-dlp selector for one quality of a manifest: what the row said, by its height, codec and
 * bitrate, with the best sound where it has none of its own. Then anything at that height, then the
 * best there is, should yt-dlp know the stream by other numbers.
 */
function manifestFormat(f) {
  const upTo = (what, n) => (n > 0 ? `[${what}<=${Math.ceil(n)}]` : '');
  const rate = upTo('tbr', f.bitrate / 1000);
  if (f.audioOnly) return [...new Set([`ba${rate}`, 'ba', 'b'])].join('/');
  const height = upTo('height', f.height);
  const codec = /\b(avc1|avc3|hvc1|hev1|vp09|vp9|av01)\b/.exec(f.codecs || '');
  const caps = new Set([`${height}${codec ? `[vcodec^=${codec[1]}]` : ''}${rate}`, height, '']);
  return [...caps].map((c) => `bv*${c}+ba/b${c}`).join('/');
}

const isYouTube = (u) => /^https?:\/\/([a-z0-9-]+\.)*(youtube\.com|youtube-nocookie\.com|youtu\.be)\//i.test(u || '');
/** A manifest, by its address or by what the page or its server calls it (a MIME type, a kind): on its
 *  own a list of pieces, not a video. */
const isStream = (url, ...said) => said.includes('stream') || said.some((t) => MANIFEST_MIME.test(t || '')) || MANIFEST_EXT.test(manifestKey(url));

/**
 * The user picked a format in the picker. On YouTube it goes through reIDM's yt-dlp; a quality of a
 * stream elsewhere too; anything else with an address is just a download. What the page told the
 * picker is checked here: a script on the page could have posted a "format" pointing at another site.
 */
async function downloadFormat(msg, sender) {
  const f = cleanFormat(msg.format) || {};
  const frameUrl = sender.url || (sender.tab && sender.tab.url) || '';
  const ctx = await tabContext(sender.tab);
  const title = short(msg.title, 200);
  if (msg.source === 'youtube') {
    // Only a YouTube frame may ask for a YouTube download, and only of a YouTube page.
    if (!isYouTube(frameUrl) || !isYouTube(msg.page)) return { ok: false, error: 'that page is not a YouTube video' };
    const best = f.itag == null && !f.quality && !f.audioOnly;
    return downloadVideoPage(msg.page, title, best ? { ytdlp: BEST, lang: f.lang } : f, ctx);
  }
  if (msg.source === 'page') {
    // The page the button is on. Another address counts only as that of one of its videos: in a feed,
    // the post's own. Named after the video, since the page is often called after its site.
    const here = sender.frameId ? frameUrl : (sender.tab && sender.tab.url) || frameUrl;
    const page = okUrl(msg.page) && reidmVideoPage(msg.page) && sameSite(msg.page, here) ? msg.page : here;
    if (!okUrl(page)) return { ok: false, error: 'there is no address to look for a video at' };
    return downloadVideoPage(page, null, f.audioOnly ? { audioOnly: true, ytdlp: 'bestaudio/best', audio: 'mp3' } : { ytdlp: BEST }, ctx);
  }
  const url = okUrl(msg.url) ? msg.url : null;
  // The frame that plays it is what its site expects to be asked from, not the page around it.
  const frame = { ...ctx, url: frameUrl };
  if (f.manifest) return downloadVideoPage(f.manifest, title, { ...f, ytdlp: manifestFormat(f) }, frame);
  if (!url) return { ok: false, error: 'this format has no address to download from' };
  if (isStream(url, f.mime, f.kind)) return downloadVideoPage(url, title, { ...f, ytdlp: BEST }, frame);
  await settingsReady;
  if (ctx.incognito && !settings.captureIncognito) return { ok: false, error: INCOGNITO_OFF };
  const proposed = formatFilename(title, f, url);
  const armed = await refreshArmed(url);
  const choice = await maybeAsk({ url, from: frameUrl, filename: proposed, size: f.size > 0 ? f.size : null, incognito: ctx.incognito, store: ctx.storeId, fallback: 'none', refresh: armed });
  if (choice.action === 'cancel' || choice.action === 'release') {
    const r = { ok: true, cancelled: true };
    recordResult(url, proposed, r);
    return r;
  }
  const name = choice.filename || proposed;
  const r = await deliver(choice, async () => sendOrBrowser({
    url,
    filename: name,
    referer: refererFor(frameUrl, url),
    ...(await cookiesFor(url, ctx.storeId, frameUrl, ctx.url)),
    user_agent: navigator.userAgent,
    ...whereTo(choice),
    ...refreshFields(choice, armed),
  }, ctx).then((res) => noteOffer(res, armed, choice)));
  recordResult(url, listedName(r, name), r);
  return { ...r, name };
}

/** The popup's "Download selected": handled here rather than in the popup, because the popup
 *  closes as soon as the dialog takes the focus, and its loop would die with it. All the
 *  dialogs queue up in the one window. */
async function queueMedia(items, tabId, incognito = false) {
  const ctx = await tabContext(tabId, incognito);
  const list = (Array.isArray(items) ? items : []).slice(0, MAX_ITEMS_PER_MESSAGE).filter((it) => it && okUrl(it.url));
  ctx.many = list.length > 1;
  await mediaReady;
  const seen = mediaByTab.get(tabId) || new Map();
  const results = await Promise.all(list.map((it) => {
    if (it.video) return downloadVideoPage(it.url, short(it.title), null, ctx);
    const { kind, mime } = seen.get(it.url) || {};
    if (!it.typed && isStream(it.url, kind, mime)) return downloadVideoPage(it.url, short(ctx.tab && ctx.tab.title), null, ctx);
    // An address typed into the popup has nothing to do with the page behind it.
    if (it.typed) return addLink(it.url, ctx);
    const title = /^(video|audio)\//i.test(mime || '') && idOnly(nameFromUrl(it.url)) && short(ctx.tab && ctx.tab.title);
    return addLink(it.url, ctx, { from: ctx.url, filename: title ? formatFilename(title, { mime }, it.url) : undefined });
  }));
  const done = results.filter((r) => r.ok && !r.cancelled).length;
  const failed = results.filter((r) => !r.ok && !r.cancelled);
  if (done) flashBadge('✓', '#2ea053', 2500);
  if (done && results.length > 1) toast('Downloading in reIDM', `${done} download${done === 1 ? '' : 's'} added`);
  else if (done === 1) tellResult(results.find((r) => r.ok && !r.cancelled), list.length === 1 ? nameFromUrl(list[0].url) : null);
  if (failed.length) notify('reIDM could not take it', failed[0].error || 'unknown error');
  return { ok: !failed.length, done, cancelled: results.filter((r) => r.cancelled).length, errors: failed.map((r) => r.error || 'failed'), results };
}

// ── 4. messages ─────────────────────────────────────────────────────────

/** What a content script — and so, in the worst case, a compromised page — may ask for.
 *  Everything else is for the extension's own pages: the popup, the grabber, the options. */
const FROM_PAGES = new Set(['media', 'formats-for-tab', 'capture-link', 'bypass', 'open-tab', 'download-format', 'page-navigated', 'hide-button', 'wanted']);

/** Answer with the handler's result, or with its error: the sender always hears back. */
const answer = (reply, p) => {
  Promise.resolve(p)
    .then(reply, (e) => {
      console.warn('reIDM: message handler failed', e);
      reply({ ok: false, error: errText(e) });
    });
  return true;
};

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  if (!msg || typeof msg !== 'object') return false;
  const fromExtension = sender.id === chrome.runtime.id && (sender.url || '').startsWith(chrome.runtime.getURL(''));
  if (!fromExtension && !FROM_PAGES.has(msg.type)) {
    reply({ ok: false, error: 'not allowed from a web page' });
    return false;
  }
  // A content script speaks for its own tab only.
  const tabId = fromExtension ? msg.tabId : sender.tab ? sender.tab.id : undefined;

  switch (msg.type) {
    case 'media': {
      if (sender.tab && sender.tab.incognito) incognitoTabs.add(sender.tab.id);
      for (const m of (Array.isArray(msg.items) ? msg.items : []).slice(0, MAX_ITEMS_PER_MESSAGE)) {
        // A framed player on a site reIDM knows, by the address the browser has for it.
        if (m && m.kind === 'page' && sender.frameId && reidmVideoPage(sender.url)) record(tabId, sender.url, 'video', { title: short(m.title), ytdlp: true });
        if (!m || !REPORTED_KINDS.has(m.kind)) continue;
        record(tabId, m.url, m.kind, { formats: cleanFormats(m.formats) });
      }
      reply({ ok: true });
      return false;
    }
    case 'formats-for-tab':
      return answer(reply, mediaReady.then(() => ({
        ok: true,
        entries: [...(mediaByTab.get(tabId) || new Map()).values()].filter((i) => i.formats && i.formats.length),
      })));
    case 'media-for-tab':
      return answer(reply, mediaReady.then(() => ({ items: [...(mediaByTab.get(tabId) || new Map()).values()] })));
    case 'clear-tab':
      forgetTab(tabId);
      showCount(tabId);
      reply({ ok: true });
      return false;
    case 'page-navigated':
      // A single-page site moved to another video: the old page's manifests and media are not
      // this page's. The content script reports the new ones from here on.
      if (tabId != null) {
        forgetTab(tabId);
        showCount(tabId);
      }
      reply({ ok: true });
      return false;
    case 'wanted':
      wantedUntil = Date.now() + WANTED_MS;
      reply({ ok: true });
      return false;
    case 'hide-button': {
      // *Not on this site*: the site of the page, though the button may be in a frame of another.
      const host = sender.tab && hostOf(sender.tab.url);
      if (!host) return false;
      return answer(reply, settingsReady.then(async () => {
        await chrome.storage.sync.set({ buttonHideHosts: [...new Set([...(settings.buttonHideHosts || []), host])] });
        return { ok: true };
      }));
    }
    case 'capture-link':
      return answer(reply, captureLink(msg, sender));
    case 'bypass':
      // The content script is about to let the browser have this URL.
      if (okUrl(msg.url)) bypass.set(bare(msg.url), Date.now() + BYPASS_MS);
      if (msg.byHand && sender.tab) bypassTabs.set(sender.tab.id, Date.now() + BYPASS_MS);
      prune(bypass, 60000);
      prune(bypassTabs, 60000);
      reply({ ok: true });
      return false;
    case 'open-tab': {
      // A `target=_blank` link reIDM declined: open it as the click would have. The tab is the
      // worker's to open because the page's user activation may have lapsed by now.
      if (!okUrl(msg.url)) {
        reply({ ok: false });
        return false;
      }
      bypass.set(bare(msg.url), Date.now() + BYPASS_MS);
      const t = sender.tab;
      chrome.tabs.create({ url: msg.url, windowId: t ? t.windowId : undefined, index: t ? t.index + 1 : undefined, openerTabId: t ? t.id : undefined }, () =>
        reply({ ok: !chrome.runtime.lastError }),
      );
      return true;
    }
    case 'queue-media':
      return answer(reply, queueMedia(msg.items, tabId, msg.incognito === true));
    case 'add-batch':
      return answer(reply, (async () => {
        await settingsReady;
        const ctx = await tabContext(tabId, msg.incognito === true);
        if (ctx.incognito && !settings.captureIncognito) return { ok: false, error: INCOGNITO_OFF };
        const items = (Array.isArray(msg.items) ? msg.items : []).filter((it) => it && okUrl(it.url)).map((it) => ({ url: it.url, filename: short(it.filename) || undefined }));
        const r = await sendBatch(items, ctx.url || msg.referer, msg.later, ctx.storeId, Number.isInteger(msg.queue) ? msg.queue : undefined);
        const n = ((r && r.results) || []).filter((x) => x.outcome === 'new').length;
        if (r && r.ok && n) toast(msg.later ? 'Added to reIDM for later' : 'Downloading in reIDM', `${n} download${n === 1 ? '' : 's'} added`);
        return r;
      })());
    case 'download-format':
      return answer(reply, downloadFormat(msg, sender).then((r) => tellResult(r)));
    case 'download-video':
      // The video on a YouTube page, in the best quality.
      return answer(reply, tabContext(tabId).then((ctx) => downloadVideoPage(msg.page, short(msg.title), null, ctx)).then((r) => tellResult(r)));
    case 'ping':
      return answer(reply, ping(msg.port).then((info) => ({ ok: !!info, info })));
    case 'launch':
      return answer(reply, launchReidm(true).then((ok) => ({ ok })));
    case 'recent-captures':
      return answer(reply, chrome.storage.session.get(CAPTURES_KEY).then((o) => ({ items: o[CAPTURES_KEY] || [] }), () => ({ items: [] })));
    case 'open-grabber':
      return answer(reply, tabContext(tabId).then((ctx) => openGrabber(tabId, msg.select, ctx.incognito)));
    case 'wake':
      // A dialog whose worker stopped: starting this one has already settled what it held.
      return answer(reply, reconciled.then(() => ({ ok: true })));
    default:
      return false;
  }
});

// ── 5. context menus ────────────────────────────────────────────────────

const MENU = {
  link: 'reidm-link',
  page: 'reidm-page',
  media: 'reidm-media',
  video: 'reidm-video',
  selection: 'reidm-selection',
  grab: 'reidm-grab',
};

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: MENU.link, title: 'Download with reIDM', contexts: ['link'] });
    chrome.contextMenus.create({ id: MENU.media, title: 'Download this media with reIDM', contexts: ['video', 'audio', 'image'] });
    chrome.contextMenus.create({ id: MENU.video, title: "Download this page's video with reIDM", contexts: ['page', 'frame', 'video'] });
    chrome.contextMenus.create({ id: MENU.page, title: 'Download all links on this page with reIDM…', contexts: ['page'] });
    chrome.contextMenus.create({ id: MENU.grab, title: 'Grab resources from this page with reIDM…', contexts: ['page', 'frame'] });
    chrome.contextMenus.create({ id: MENU.selection, title: 'Download the selected links with reIDM', contexts: ['selection'] });
  });
  ping();
});

/** Runs in the frame the selection is in: its links, and the addresses written out in its text. Keep it
 *  self-contained. */
function linksInSelection(max) {
  const found = new Map();
  const add = (link, text, download) => {
    if (/^https?:/i.test(link) && !found.has(link) && found.size < max) found.set(link, { url: link, text, download });
  };
  const sel = getSelection();
  for (let i = 0; sel && i < sel.rangeCount; i++) {
    const range = sel.getRangeAt(i);
    const at = range.commonAncestorContainer;
    const el = at.nodeType === 1 ? at : at.parentElement;
    if (!el) continue;
    // Part of one link's words is a selection inside that link.
    for (const a of [el.closest('a[href]'), ...el.querySelectorAll('a[href]')]) {
      if (a && range.intersectsNode(a)) add(a.href, a.textContent.trim().slice(0, 200), a.getAttribute('download') || null);
    }
  }
  for (const [m] of String(sel).matchAll(/https?:\/\/[^\s<>"'“”«»]+/gi)) add(m.replace(/[).,;:!?\]]+$/, ''), null, null);
  return [...found.values()];
}
/** The most links taken from one selection. */
const MAX_PICKED = 1000;

/** The grabber, for a tab. `select: 'files'` ticks the links to files, so "all links" is one
 *  look and one press rather than hundreds of pages queued blind. `picked` are links to show instead
 *  of the page's, all of them ticked. */
async function openGrabber(tabId, select, incognito = false, picked = null) {
  if (!Number.isInteger(tabId)) return { ok: false, error: 'there is no page to look at' };
  await settingsReady;
  if (incognito && !settings.captureIncognito) return { ok: false, error: INCOGNITO_OFF };
  const q = new URLSearchParams({ tab: String(tabId) });
  if (select === 'files') q.set('select', 'files');
  // The source tab may be closed before the grabber hands anything over; carry its window's
  // incognito state along so the cookies still come from the right store.
  if (incognito) q.set('inc', '1');
  if (picked) {
    const key = `picked:${crypto.randomUUID()}`;
    await chrome.storage.session.set({ [key]: picked });
    q.set('picked', key);
  }
  await chrome.tabs.create({ url: chrome.runtime.getURL(`grabber.html?${q}`) });
  return { ok: true };
}

async function onMenu(info, tab) {
  const ctx = await tabContext(tab);
  // A player that is fed by a script has no address of its own (`blob:`), but its page has.
  if (info.menuItemId === MENU.video || (info.menuItemId === MENU.media && /^blob:/i.test(info.srcUrl || ''))) {
    const page = reidmVideoPage(info.linkUrl) ? info.linkUrl : info.frameUrl || ctx.url;
    tellResult(okUrl(page) ? await downloadVideoPage(page, null, null, ctx) : { ok: false, error: 'there is no video on this page to look for' });
    return;
  }
  if (info.menuItemId === MENU.selection && !isHttp((info.selectionText || '').trim())) {
    const at = { tabId: tab.id, frameIds: [info.frameId || 0] };
    const [seen] = await chrome.scripting.executeScript({ target: at, func: linksInSelection, args: [MAX_PICKED] }).catch((e) => (console.warn('reIDM: could not read the selection', e), []));
    const links = (seen && seen.result) || [];
    if (!links.length) return notify('no link in the selection', 'Select a part of the page that has links in it.');
    if (links.length === 1) {
      const [{ url, download }] = links;
      tellResult(await addLink(url, ctx, { from: info.frameUrl || ctx.url, filename: download || undefined }), nameFromUrl(url));
      return;
    }
    const r = await openGrabber(tab.id, undefined, ctx.incognito, links);
    if (!r.ok) notify('the grabber did not open', r.error);
    return;
  }
  if (info.menuItemId === MENU.link || info.menuItemId === MENU.media || info.menuItemId === MENU.selection) {
    const url = info.menuItemId === MENU.selection ? info.selectionText.trim() : info.linkUrl || info.srcUrl;
    if (!url) return;
    tellResult(await addLink(url, ctx, { from: ctx.url }), nameFromUrl(url));
    return;
  }

  if (info.menuItemId === MENU.grab || info.menuItemId === MENU.page) {
    if (!tab) return;
    const r = await openGrabber(tab.id, info.menuItemId === MENU.page ? 'files' : undefined, ctx.incognito);
    if (!r.ok) notify('the grabber did not open', r.error);
  }
}
chrome.contextMenus.onClicked.addListener(onMenu);

// ── keeping in touch ────────────────────────────────────────────────────

chrome.alarms.create('reidm-ping', { periodInMinutes: 1 });
chrome.alarms.onAlarm.addListener((a) => {
  if (a.name === 'reidm-ping') ping();
});

chrome.runtime.onStartup.addListener(() => {
  ping().then((info) => {
    chrome.action.setBadgeBackgroundColor({ color: info ? '#2ea053' : '#d98a1f' }).catch(() => {});
    chrome.action.setBadgeText({ text: info ? '' : '?' }).catch(() => {});
    setTimeout(() => chrome.action.setBadgeText({ text: '' }).catch(() => {}), 3000);
  });
});

// Once per worker start — a module service worker is woken by events without `onStartup`: settle
// whatever a stopped worker left held, and see whether reIDM is there.
const reconciled = reconcilePending();
// After the stored status is known, so a failed ping can correct it.
statusSeeded.then(() => ping());

// For DevTools and `tools/capture-test.mjs`: a module worker's functions are not globals.
globalThis.reidm = { ping, launchReidm, send, idOnly, folderFor, status: () => status, stats, ytdlpFormat, cookieStoreFor, incognitoTabs, noteManifest, onMenu, downloadFormat, sendBatch, dispositionName, keepReason, syncPageHook: () => syncPageHook() };
