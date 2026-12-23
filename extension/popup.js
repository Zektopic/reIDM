// reIDM Integration — popup.
//
// Everything here goes through the service worker, which is the only context that may talk to
// 127.0.0.1 (see the note at the top of service-worker.js).

const $ = (id) => document.getElementById(id);
let media = [];
let tab = null;

const ask = (msg) =>
  new Promise((resolve) =>
    chrome.runtime.sendMessage(msg, (r) => {
      void chrome.runtime.lastError;
      resolve(r);
    }),
  );

function say(text, cls = '') {
  $('msg').textContent = text;
  $('msg').className = `msg ${cls}`;
}

function baseName(url) {
  try {
    const u = new URL(url);
    return decodeURIComponent(u.pathname.split('/').filter(Boolean).pop() || '') || u.hostname;
  } catch {
    return url;
  }
}

const humanBytes = (n) => {
  if (!n || n <= 0) return '';
  const u = ['B', 'KB', 'MB', 'GB'];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 && i ? v.toFixed(1) : Math.round(v)} ${u[i]}`;
};

const ago = (t) => {
  const s = Math.max(0, Math.round((Date.now() - t) / 1000));
  return s < 60 ? `${s}s ago` : s < 3600 ? `${Math.round(s / 60)} min ago` : `${Math.round(s / 3600)} h ago`;
};

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

// ── status ───────────────────────────────────────────────────────────────

async function refreshStatus() {
  const r = await ask({ type: 'ping' });
  const up = !!(r && r.ok);
  $('dot').style.background = up ? 'var(--ok)' : 'var(--err)';
  $('statusText').textContent = up ? `running · ${r.info.version}` : 'not running';
  $('start').hidden = up;
  older = up ? olderOne(r.info, chrome.runtime.getManifest().version) : null;
  $('older').hidden = !older;
  if (older) $('olderText').textContent = older.text;
  $('update').textContent = older && older.extension ? 'Reload the extension' : 'Get the new reIDM';
  return up;
}

let older = null;

/** Which of the two is older than the other expects, and what to do: `null` when they fit. reIDM says
 *  since 0.31 which extension it comes with. */
function olderOne(info, mine) {
  const parts = (v) => String(v || '0').split('.').map((n) => parseInt(n, 10) || 0);
  const [a, b] = [parts(mine), parts(info.extension)];
  const i = a.findIndex((n, k) => n !== (b[k] || 0));
  if (i < 0) return null;
  if (a[i] < (b[i] || 0)) return { extension: true, text: `This extension (${mine}) is older than the one reIDM ${info.version} comes with (${info.extension}).` };
  return { extension: false, text: `reIDM ${info.version} is older than this extension (${mine}): some of it won't work.` };
}

// reIDM keeps the folder of an unpacked extension up to date, so loading it again is all it takes; a
// store's extension is looked for in the store.
$('update').addEventListener('click', () => {
  if (!older.extension) chrome.tabs.create({ url: 'https://github.com/Zektopic/reIDM/releases/latest' });
  else if (chrome.runtime.getManifest().update_url) chrome.runtime.requestUpdateCheck(() => void chrome.runtime.lastError);
  else chrome.runtime.reload();
});

$('start').addEventListener('click', async () => {
  $('start').disabled = true;
  say('Starting reIDM…');
  const r = await ask({ type: 'launch' });
  $('start').disabled = false;
  if (r && r.ok) {
    say('reIDM is running.', 'ok');
    refreshStatus();
  } else {
    say('Could not start reIDM from here. Open reIDM yourself, or reinstall it so the browser can start it.', 'err');
  }
});

// ── capture switches ─────────────────────────────────────────────────────

function hostOf(url) {
  try {
    return new URL(url).hostname.toLowerCase();
  } catch {
    return '';
  }
}

/** The same rule as the service worker's: an entry `example.com` covers `a.example.com`. */
const entryCovers = (entry, host) => {
  const e = String(entry).trim().toLowerCase().replace(/^\*\./, '');
  return !!e && (host === e || host.endsWith(`.${e}`));
};

async function loadToggles() {
  const s = await chrome.storage.sync.get({ capture: true, skipHosts: [] });
  $('capture').checked = s.capture;
  const host = tab ? hostOf(tab.url) : '';
  $('host').textContent = host || 'this site';
  $('siteSkip').checked = !!host && (s.skipHosts || []).some((e) => entryCovers(e, host));
  const paused = (await chrome.storage.session.get({ pausedSites: [] }).catch(() => ({}))).pausedSites || [];
  $('sitePause').checked = !!host && paused.some((e) => entryCovers(e, host));
  syncSiteToggle();
}

/** "Never on this site" means nothing while taking over is off. */
function syncSiteToggle() {
  const host = tab ? hostOf(tab.url) : '';
  $('siteSkip').disabled = !host || !$('capture').checked;
  $('sitePause').disabled = !host || !$('capture').checked;
}

$('capture').addEventListener('change', (e) => {
  chrome.storage.sync.set({ capture: e.target.checked });
  syncSiteToggle();
});
$('siteSkip').addEventListener('change', async (e) => {
  const host = tab ? hostOf(tab.url) : '';
  if (!host) return;
  const s = await chrome.storage.sync.get({ skipHosts: [] });
  // Unticking removes every entry that covers this site, a parent domain's included.
  const list = (s.skipHosts || []).filter((x) => !entryCovers(x, host));
  if (e.target.checked) list.push(host);
  await chrome.storage.sync.set({ skipHosts: list });
  say(e.target.checked ? `Downloads from ${host} stay with the browser.` : `reIDM takes downloads from ${host} again.`);
});

// For a while only: the browser forgets it when it closes (session storage), so the site is taken
// over again next time without anyone having to remember to switch it back.
$('sitePause').addEventListener('change', async (e) => {
  const host = tab ? hostOf(tab.url) : '';
  if (!host) return;
  const o = await chrome.storage.session.get({ pausedSites: [] });
  const list = (o.pausedSites || []).filter((x) => !entryCovers(x, host));
  if (e.target.checked) list.push(host);
  await chrome.storage.session.set({ pausedSites: list });
  say(e.target.checked ? `Paused on ${host} until the browser closes.` : `reIDM takes downloads from ${host} again.`);
});

/** The button over a video was closed with *Not on this site*: the way back. */
async function loadButton() {
  const host = tab ? hostOf(tab.url) : '';
  const s = await chrome.storage.sync.get({ buttonHideHosts: [] });
  $('noButton').hidden = !host || !s.buttonHideHosts.some((e) => entryCovers(e, host));
}
$('showButton').addEventListener('click', async () => {
  const s = await chrome.storage.sync.get({ buttonHideHosts: [] });
  await chrome.storage.sync.set({ buttonHideHosts: s.buttonHideHosts.filter((e) => !entryCovers(e, hostOf(tab.url))) });
  loadButton();
});

// ── recent hand-offs ─────────────────────────────────────────────────────

async function renderRecent() {
  const r = await ask({ type: 'recent-captures' });
  const list = ((r && r.items) || []).slice(0, 4);
  const box = $('recent');
  box.textContent = '';
  if (!list.length) {
    box.appendChild(el('div', 'empty', 'Downloads you start in the browser will appear here as reIDM takes them.'));
    return;
  }
  for (const c of list) {
    const row = el('div', 'row');
    const meta = el('span', 'meta');
    const why = c.kept || c.error;
    const sub = el('div', 'sub', `${ago(c.at)} · ${why || c.url}`);
    meta.append(el('div', 'fn', c.filename || baseName(c.url)), sub);
    if (why) meta.title = `${why}\n${c.url}`;
    // Kept by a setting: straight to it.
    if (c.setting) {
      const change = el('button', 'link', 'your setting');
      change.addEventListener('click', () => chrome.tabs.create({ url: chrome.runtime.getURL(`options.html#${c.setting}`) }));
      sub.append(' (', change, ')');
    }
    const res = c.outcome === 'cancelled'
      ? el('span', 'res', 'cancelled')
      : why
        ? el('span', c.error ? 'res err' : 'res', c.nothing ? 'not downloaded' : 'browser kept it')
        : el('span', 'res ok', c.outcome === 'already_complete' ? 'already have it' : c.outcome === 'existing' ? 'resumed' : c.outcome === 'refreshed' ? 'address refreshed' : 'in reIDM');
    row.append(meta, res);
    box.appendChild(row);
  }
}

// ── media on this page ───────────────────────────────────────────────────

function renderMedia() {
  const box = $('mediaList');
  box.textContent = '';
  $('downloadSelected').disabled = !media.length;
  if (!media.length) {
    box.appendChild(el('div', 'empty', 'No video or audio found yet. Play something, or grab every resource on the page.'));
    return;
  }
  media.forEach((it, i) => {
    const row = el('label', 'row');
    const cb = el('input');
    cb.type = 'checkbox';
    cb.dataset.i = String(i);
    // Nothing is ticked for the user unless there is only one thing, or it is surely the video.
    cb.checked = it.guess ? false : media.length === 1 || !!it.ytdlp;
    const kind = (it.kind || 'media').toLowerCase();
    const meta = el('span', 'meta');
    const bits = [it.mime, humanBytes(it.size), it.formats && it.formats.length ? `${it.formats.length} qualities` : null].filter(Boolean);
    if (it.ytdlp) bits.push(it.guess ? 'if yt-dlp knows this site' : 'through yt-dlp');
    meta.append(el('div', 'fn', it.title || baseName(it.url)), el('div', 'sub', [hostOf(it.url), ...bits].join(' · ')));
    meta.title = it.url;
    row.append(cb, el('span', `kind ${kind}`, kind), meta);
    box.appendChild(row);
  });
}

/** The service worker does the work, so it carries on when this popup closes — which it does
 *  as soon as the download dialog takes the focus. */
async function queue(urls, typed = false) {
  const items = urls.map((url) => {
    const video = media.find((m) => m.url === url && m.ytdlp);
    return video ? { url, video: true, title: video.name } : { url, typed };
  });
  say('Handing over to reIDM…');
  const r = await ask({ type: 'queue-media', tabId: tab ? tab.id : undefined, incognito: !!(tab && tab.incognito), items });
  if (!r) return say('No answer from the extension.', 'err');
  const n = r.done || 0;
  const errors = r.errors || [];
  if (n && !errors.length) say(`Queued ${n} download${n === 1 ? '' : 's'}.`, 'ok');
  else if (n) say(`Queued ${n}; ${errors.length} failed — ${errors[0]}`);
  else if (errors.length) say(errors[0], 'err');
  else say('Nothing was queued.');
}

$('downloadSelected').addEventListener('click', () => {
  const urls = [...document.querySelectorAll('#mediaList input:checked')].map((c) => media[Number(c.dataset.i)].url);
  if (!urls.length) return say('Select at least one item.', 'err');
  queue(urls);
});

$('grab').addEventListener('click', async () => {
  if (!tab) return;
  const r = await ask({ type: 'open-grabber', tabId: tab.id });
  if (r && !r.ok) return say(r.error, 'err');
  window.close();
});

$('clear').addEventListener('click', async () => {
  if (tab) await ask({ type: 'clear-tab', tabId: tab.id });
  media = [];
  renderMedia();
  say('Cleared the list for this page.');
});

$('openOptions').addEventListener('click', () => chrome.runtime.openOptionsPage());

$('addUrl').addEventListener('click', addTyped);
$('url').addEventListener('keydown', (e) => {
  if (e.key === 'Enter') addTyped();
});

function addTyped() {
  const v = $('url').value.trim();
  if (!/^https?:\/\//i.test(v)) return say('Enter an http or https link.', 'err');
  $('url').value = '';
  queue([v], true);
}

const isYouTubeVideo = (u) => /^https?:\/\/(www\.|m\.|music\.)?youtube\.com\/(watch\?|shorts\/|live\/)|^https?:\/\/youtu\.be\//i.test(u || '');

// ── startup ──────────────────────────────────────────────────────────────

(async () => {
  [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  loadToggles();
  loadButton();
  renderRecent();
  const up = await refreshStatus();
  if (!up) say('reIDM is not running: downloads go to the browser meanwhile. Press Start reIDM to start it.');
  if (tab) {
    const r = await ask({ type: 'media-for-tab', tabId: tab.id });
    media = ((r && r.items) || []).filter((m) => m.kind !== 'link' && m.url !== tab.url);
    // Streams first (they carry the qualities), then newest first.
    media.sort((a, b) => (b.kind === 'stream') - (a.kind === 'stream') || (b.at || 0) - (a.at || 0));
    // On a YouTube video what the page loads is the player's own traffic, not files: offer the
    // video itself instead, which reIDM fetches through yt-dlp.
    if (isYouTubeVideo(tab.url)) {
      media = media.filter((m) => !['media', 'stream'].includes(m.kind));
      const title = (tab.title || '').replace(/ - YouTube$/, '') || null;
      media.unshift({ url: tab.url, kind: 'video', title, name: title, ytdlp: true, at: Date.now() });
    } else if (/^https?:/i.test(tab.url || '') && (media.length || reidmVideoPage(tab.url))) {
      // Any other page with a video on it: yt-dlp may find it there, and surely on a site known for them.
      // The video gives the file its name, as such a page is often called after its site.
      const known = reidmVideoPage(tab.url);
      media[known ? 'unshift' : 'push']({ url: tab.url, kind: 'video', title: "This page's video", ytdlp: true, guess: !known, at: Date.now() });
    }
  }
  renderMedia();
})();
