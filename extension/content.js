// reIDM Integration — page-side scanner and picker.
//
// Runs in every frame at document_start, so it has to cost next to nothing on pages with no
// video. It does three things:
//   * takes download links on click, before the browser requests them (always, unless off);
//   * while "Look for video and audio" is on: reports media elements and media links it sees in
//     the DOM, and relays what the MAIN-world hook (inject.js, which the service worker
//     registers) finds in the page's own requests;
//   * shows a "Download with reIDM" button on a playing video, which opens a picker listing the
//     codecs and resolutions the player actually offers.
//
// It never talks to reIDM itself. A content script's fetch carries the *page's* origin, so it
// would be treated as a cross-origin page request; the service worker does the talking.
//
// The button and the panel live in a closed shadow root. On a site like YouTube the page's own
// CSS is aggressive and a plain element inherits enough of it to render wrong.

(() => {
  if (window.__reidmContentLoaded) return;
  window.__reidmContentLoaded = true;

  const D = globalThis.REIDM_DEFAULTS;
  const MEDIA_SEL = 'video, audio, source';
  const LINK_EXT = /\.(m3u8|mpd|mp4|m4v|webm|mkv|mov|flv|mp3|m4a|flac|ogg|opus|wav|aac|zip|rar|7z|iso|dmg|exe|msi|deb|pdf|apk|img|bin|tar\.gz|tgz)(\?|#|$)/i;

  /** Whether this script's extension is still there. When it is updated, reloaded or switched off,
   *  Chrome leaves the old script running in every open tab, listeners and all. */
  const alive = () => {
    try {
      return !!chrome.runtime?.id;
    } catch {
      return false;
    }
  };
  /** Tell the service worker something. In a left-over script `sendMessage` throws instead of
   *  returning a promise, which would skip the `catch` meant to give the click back. */
  const tell = (msg) => {
    try {
      return chrome.runtime.sendMessage(msg);
    } catch (e) {
      return Promise.reject(e);
    }
  };

  const FIREFOX = chrome.runtime.getURL('').startsWith('moz-extension:');
  const isHttp = (u) => /^https?:/i.test(u || '');
  const absolute = (u) => {
    try {
      return new URL(u, document.baseURI).href;
    } catch {
      return null;
    }
  };

  // ── download links, taken before the browser asks for them ────────────
  //
  // A plain click on a link whose address names a file type on the capture list (or whose
  // `download` attribute does) is stopped here and handed to reIDM, so the browser never even
  // requests the file. Everything else — and anything reIDM declines — goes on to the browser,
  // where the service worker's download hook still has its say.
  //
  // The listener sits on `window` in the bubbling phase, so the page's own handlers run first:
  // a link the page handles itself (an SPA route, a script that builds the real URL) arrives
  // here with `defaultPrevented` set and is left alone.

  const KEYS = ['capture', 'captureMode', 'interceptClicks', 'fileTypes', 'skipHosts', 'captureIncognito', 'sniffMedia', 'captureMagnets', 'videoButton', 'buttonHideHosts'];
  const cap = Object.fromEntries(KEYS.map((k) => [k, D[k]]));
  let reidmUp = false;
  /** Torrents are switched off in reIDM: they are the browser's, and the click is not touched. */
  let torrentsOff = false;
  const heard = (s) => {
    reidmUp = !!(s && s.up);
    torrentsOff = !!s && s.torrents === false;
  };
  chrome.storage.sync
    .get(Object.fromEntries(KEYS.map((k) => [k, D[k]])))
    .then((s) => {
      Object.assign(cap, s);
      if (cap.sniffMedia) startMedia();
    })
    .catch(() => {});
  chrome.storage.local
    .get('reidm-status')
    .then((o) => heard(o['reidm-status']))
    .catch(() => {});
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'sync') {
      for (const [k, v] of Object.entries(changes)) if (KEYS.includes(k)) cap[k] = v.newValue ?? D[k];
      if ('sniffMedia' in changes) (cap.sniffMedia ? startMedia : stopMedia)();
      if ('videoButton' in changes || 'buttonHideHosts' in changes) {
        if (videoEl) ensureUi();
        position();
      }
    } else if (area === 'local' && changes['reidm-status']) {
      heard(changes['reidm-status'].newValue);
    }
  });

  const extOf = (s) => {
    const m = /\.([a-z0-9]{1,16})$/i.exec(String(s || '').split(/[?#]/)[0]);
    return m ? m[1].toUpperCase() : '';
  };
  const listed = (s) => {
    const ext = extOf(s);
    if (!ext) return false;
    return String(cap.fileTypes || D.fileTypes).toUpperCase().split(/[\s,;|]+/).some((t) => t && (t.endsWith('*') ? ext.startsWith(t.slice(0, -1)) : t === ext));
  };
  const hostOf = (href) => {
    try {
      return new URL(href).hostname.toLowerCase();
    } catch {
      return '';
    }
  };
  /** An entry `example.com` covers `a.example.com`. */
  const covered = (h, list) => (list || []).some((s) => {
    const e = String(s).trim().toLowerCase().replace(/^\*\./, '');
    return e && (h === e || h.endsWith(`.${e}`));
  });
  const skippedHost = (href) => {
    const h = hostOf(href);
    return !h || covered(h, cap.skipHosts);
  };
  const linkOf = (ev) => {
    for (const el of ev.composedPath ? ev.composedPath() : [ev.target]) {
      if (el && (el.tagName === 'A' || el.tagName === 'AREA') && el.href) return el;
    }
    return null;
  };
  /** The file name a link promises: its `download` attribute, else the last path segment. */
  const promisedName = (a) => {
    const d = a.getAttribute('download');
    if (d) return d;
    try {
      return decodeURIComponent(new URL(a.href).pathname.split('/').filter(Boolean).pop() || '');
    } catch {
      return '';
    }
  };
  const noReferrer = (a) => a.relList.contains('noreferrer') || a.referrerPolicy === 'no-referrer';
  /** Whether reIDM may act in this window at all. */
  const allowedHere = () => cap.capture && (!chrome.extension.inIncognitoContext || cap.captureIncognito);

  /** reIDM declined, could not be reached, or isn't wanted: do what the click would have done. The click is
   *  replayed on the link rather than the address opened from the worker, because the replay
   *  carries the page as referrer, which download sites often check. Our own replay is
   *  untrusted, so the listener below lets it through. */
  function handBack(a, href, byHand = false) {
    // An extension just being unloaded may take the message and never answer it.
    const moment = new Promise((resolve) => setTimeout(resolve, 2000));
    Promise.race([tell({ type: 'bypass', url: href, byHand }), moment])
      .catch(() => {})
      .finally(() => {
        const target = (a.getAttribute('target') || '').toLowerCase();
        if (target === '_blank' && !a.hasAttribute('download')) {
          // The click's user activation may have lapsed while reIDM was asked, and a script
          // `window.open` would then be blocked as a pop-up; the worker can open the tab. If it
          // can't (the extension is gone), the replay is still better than nothing.
          tell({ type: 'open-tab', url: href })
            .then((r) => {
              if (!r || !r.ok) a.click();
            })
            .catch(() => a.click());
        } else {
          a.click();
        }
      });
  }

  // Whether the user is writing something in this page right now: the download dialog then comes up
  // without taking the keyboard, or the next letters, and an Enter, would land in it.
  let typedAt = 0;
  const typed = (ev) => {
    const t = ev.composedPath()[0];
    const writes = ev.type === 'keydown' && ev.key !== 'Enter' && t && (t.isContentEditable || /^(input|textarea)$/i.test(t.tagName || ''));
    typedAt = writes ? Date.now() : 0;
  };
  window.addEventListener('keydown', typed, { capture: true, passive: true });
  window.addEventListener('pointerdown', typed, { capture: true, passive: true });
  // Only a yes is an answer: every frame of the page is asked, and the first answer counts.
  chrome.runtime.onMessage.addListener((m, _from, reply) => {
    if (m && m.type === 'typing' && Date.now() - typedAt < 3000) reply(true);
  });

  /** Offer reIDM a click that was taken from the browser. Without a yes the browser gets it back;
   *  an extension that is reloaded or switched off while the user looks at the dialog never
   *  answers at all, so that is watched for. */
  function offer(msg, a) {
    let open = true;
    const done = (r) => {
      if (!open) return;
      open = false;
      clearInterval(watch);
      if (!r || !r.ok) handBack(a, msg.url);
    };
    const watch = setInterval(() => alive() || done(null), 1000);
    tell(msg).then(done, () => done(null));
  }

  window.addEventListener(
    'click',
    (ev) => {
      // Nobody would answer a left-over script: the click is the browser's, and the extension that
      // replaced this one meets the download there.
      if (!ev.isTrusted || ev.button !== 0 || !alive()) return;
      const a = linkOf(ev);
      const plain = !ev.defaultPrevented && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey;
      if (cap.captureMode === 'key') {
        // Only what is Alt+clicked, and then any link, whatever its type. A button that starts a
        // download by script can't be told from any other: what follows the click is taken.
        if (!ev.altKey || !allowedHere()) return;
        const link = a && plain && (isHttp(a.href) || (cap.captureMagnets && !torrentsOff && /^magnet:/i.test(a.href)));
        if (!link) return void tell({ type: 'wanted' }).catch(() => {});
        ev.preventDefault();
        offer({ type: 'capture-link', url: a.href, filename: a.getAttribute('download') || null, noreferrer: noReferrer(a), wanted: true }, a);
        return;
      }
      if (!a) return;
      const href = a.href;
      // A magnet link is a torrent for reIDM — the browser has nothing to do with one but hand
      // it to some other program. Alt+click, or the switch in Options, leaves it to that program.
      if (/^magnet:/i.test(href)) {
        if (!cap.captureMagnets || torrentsOff || !plain || !allowedHere()) return;
        ev.preventDefault();
        if (ev.altKey) return handBack(a, href, true);
        offer({ type: 'capture-link', url: href }, a);
        return;
      }
      if (!isHttp(href)) return;
      const file = listed(href) || listed(promisedName(a));
      // Alt+click means "let the browser have this one": as a plain click on the link would. Its own idea
      // of Alt+click is another: Firefox does nothing, and Chrome saves whatever the address answers, which
      // behind a check of the browser or a "your download starts soon" page is that page. What isn't known
      // to be a file (a picture, a page) stays Chrome's to save.
      if (ev.altKey) {
        if (!plain || !allowedHere() || !(file || FIREFOX)) return void tell({ type: 'bypass', url: href, byHand: true }).catch(() => {});
        ev.preventDefault();
        return handBack(a, href, true);
      }
      if (!plain || (torrentsOff && [href, promisedName(a)].some((n) => extOf(n) === 'TORRENT'))) return;
      // The page is to be left alone, and so are its links to other sites, one that hides where it comes
      // from included.
      if (skippedHost(location.href) && noReferrer(a)) tell({ type: 'bypass', url: href }).catch(() => {});
      if (!allowedHere() || !cap.interceptClicks || !reidmUp || skippedHost(href) || skippedHost(location.href)) return;
      if (!file) return;

      ev.preventDefault();
      offer({ type: 'capture-link', url: href, filename: a.getAttribute('download') || null, noreferrer: noReferrer(a) }, a);
    },
    false,
  );

  // ── media, only while "Look for video and audio" is on ────────────────

  // Two independent sources feed the picker, and neither may clobber the other:
  //   * the page hook (inject.js) sees player responses and manifests the page fetched itself;
  //   * the worker parses manifests it saw through webRequest, which catches one the hook
  //     could not see (a player in a worker, a frame the hook does not run in).
  // They are kept apart and rendered as a union, because the hook's answer for a page is
  // often just the one <video> source, and letting it assign over the worker's list silently
  // downgrades a four-variant stream to a single progressive file.
  let hookFormats = [];
  let workerFormats = [];
  let pageMeta = { source: null, title: null, page: null };
  let mediaOn = false;
  let observer = null;
  /** Addresses already reported, so a busy page doesn't send the same ones over and over. */
  const sent = new Set();

  const humanBytes = (n) => {
    if (!n || n <= 0) return null;
    const u = ['B', 'KB', 'MB', 'GB'];
    let v = n, i = 0;
    while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
    return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${u[i]}`;
  };

  /** Messages from the MAIN-world hook. */
  function onHookMessage(e) {
    if (e.source !== window || !e.data || e.data.__reidm !== true) return;

    // The answer to a direct query for the current page's formats.
    if (e.data.kind === 'formats-answer') {
      applyHook(e.data.payload || {});
      return;
    }

    const items = (Array.isArray(e.data.items) ? e.data.items : []).filter((i) => i && isHttp(i.url));
    for (const it of items) if (it.kind === 'formats') applyHook(it);
    report(items.filter((i) => i.kind !== 'formats').map((i) => ({ url: i.url, kind: i.kind })));
  }

  function report(items) {
    const fresh = items.filter((i) => !sent.has(i.url));
    if (!fresh.length) return;
    for (const i of fresh) sent.add(i.url);
    if (sent.size > 2000) sent.clear();
    tell({ type: 'media', items: fresh }).catch(() => {});
  }

  /** The page hook's view of this page. Replaces the previous hook view, not the worker's. On
   *  YouTube an empty list still counts: it means "this video, best quality". */
  function applyHook(p) {
    if (!p || !(p.source === 'youtube' || (p.formats && p.formats.length))) return;
    hookFormats = Array.isArray(p.formats) ? p.formats : [];
    pageMeta = {
      source: p.source || pageMeta.source,
      title: p.title || pageMeta.title || document.title || null,
      page: p.page || pageMeta.page || location.href,
    };
    refresh();
  }

  /** Ask the hook for the authoritative list for whatever is playing right now. */
  const queryFormats = () => {
    try {
      window.postMessage({ __reidmQuery: true, id: Date.now() }, '*');
    } catch {
      /* ignore */
    }
  };

  /** What tells two formats apart: the qualities of a DASH video have no address of their own. */
  const formatKey = (f) => f.url || [f.manifest, f.itag, f.lang, f.quality, f.bitrate, f.codecs].map((x) => x ?? '').join('|');

  /** The worker's view: every manifest it could re-fetch and parse for this tab. */
  function applyWorker(entries) {
    const seen = new Set();
    const list = [];
    for (const e of entries || []) {
      for (const f of e.formats || []) {
        const k = formatKey(f);
        if (seen.has(k)) continue;
        seen.add(k);
        list.push(f);
      }
    }
    workerFormats = list;
    refresh();
  }

  const refreshFromWorker = () => {
    tell({ type: 'formats-for-tab' })
      .then((r) => {
        if (r && r.ok) applyWorker(r.entries);
      })
      .catch(() => {});
  };

  /** Hook formats first (they carry the friendlier labels), then any the worker alone has. On
   *  YouTube only the hook's: the worker's would be the player's own traffic. */
  function combined() {
    const out = [];
    const seen = new Set();
    for (const f of pageMeta.source === 'youtube' ? hookFormats : [...hookFormats, ...workerFormats]) {
      const k = formatKey(f);
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(f);
    }
    return out;
  }

  let lastSig = '';

  /** Publish the union. The signature guard keeps the DOM from being rebuilt on every report. */
  function refresh() {
    const fs = combined();
    if (!fs.length && pageMeta.source !== 'youtube') return;
    const sig = `${pageMeta.source}|${pageMeta.page}|${fs.length}|${fs.map((f) => f.url || f.itag || f.quality).join(',')}`;
    if (sig === lastSig) return;
    lastSig = sig;
    ensureUi();
    render(fs);
  }

  // ── DOM scan: only what changed ───────────────────────────────────────
  //
  // A player in a web component keeps its <video> inside a shadow root, which the document's
  // querySelectorAll does not see — and media events from it do not reach the document. Open
  // shadow roots are walked too, to a sane depth. Closed ones are the component's own business
  // and cannot be reached at all.

  const SHADOW_DEPTH = 8;
  const WATCH = { childList: true, subtree: true, attributes: true, attributeFilter: ['src', 'href'] };

  /** Collect what `root` holds into `items`. In steps, a few hundred elements each: a page can
   *  have a hundred thousand, and must not stand still for them. */
  function* scanRoot(root, items, depth = 0) {
    let n = 0;
    const pause = () => ++n % 300 === 0;
    const push = (url, kind) => {
      const u = absolute(url);
      if (u && isHttp(u)) items.push({ url: u, kind });
    };
    const media = (el) => {
      const tag = el.tagName.toLowerCase();
      // A blob: URL means MSE; there is nothing useful in it and the hook has the real ones.
      if (el.src && !/^blob:/i.test(el.src)) push(el.src, tag === 'source' ? mediaKind(el) : tag);
      if (tag === 'video') noteVideo(el);
    };
    const link = (a) => {
      const href = a.getAttribute('href') || '';
      if (LINK_EXT.test(href)) push(href, 'link');
    };
    if (root.nodeType !== 1 && root.nodeType !== 11 && root !== document) return;
    if (root.matches && root.matches(MEDIA_SEL)) media(root);
    else if (root.matches && root.matches('a[href]')) link(root);
    // The node itself may be a web component whose player lives in its shadow root.
    if (root.shadowRoot && depth < SHADOW_DEPTH) {
      if (observer) observer.observe(root.shadowRoot, WATCH);
      yield* scanRoot(root.shadowRoot, items, depth + 1);
    }
    for (const el of root.querySelectorAll(MEDIA_SEL)) media(el);
    yield;
    for (const a of root.querySelectorAll('a[href]')) {
      link(a);
      if (pause()) yield;
    }
    if (depth >= SHADOW_DEPTH) return;
    yield;
    for (const el of root.querySelectorAll('*')) {
      if (pause()) yield;
      if (!el.shadowRoot) continue;
      // Its own changes are invisible from out here: watch it as well as scan it.
      if (observer) observer.observe(el.shadowRoot, WATCH);
      yield* scanRoot(el.shadowRoot, items, depth + 1);
    }
  }

  /** Nodes added or changed since the last scan; `document` means everything. */
  let dirty = new Set();
  let scheduled = false;
  const idle = window.requestIdleCallback || ((fn) => setTimeout(fn, 200));
  function schedule(root) {
    dirty.add(root);
    if (dirty.size > 500) dirty = new Set([document]);
    if (scheduled) return;
    scheduled = true;
    // A busy page (a feed, a chat) mutates all the time: look at most every two seconds, and
    // only when the browser is otherwise idle.
    setTimeout(() => idle((d) => scanOn(scanDirty(), d), { timeout: 4000 }), 2000);
  }

  function* scanDirty() {
    const roots = dirty.has(document) ? new Set([document]) : dirty;
    dirty = new Set();
    const items = [];
    for (const r of roots) {
      if (r !== document) {
        if (!r.isConnected) continue;
        // Inside another that changed: scanned with that one.
        let up = r.parentNode;
        while (up && !roots.has(up)) up = up.parentNode;
        if (up) continue;
      }
      yield* scanRoot(r, items);
    }
    report(items);
  }

  /** Go on with a scan for as long as the browser is idle, and with the rest the next time. */
  function scanOn(scan, deadline) {
    // Some headway even on a page that never rests.
    const until = performance.now() + Math.max(6, deadline ? deadline.timeRemaining() - 3 : 0);
    while (mediaOn) {
      if (scan.next().done) break;
      if (performance.now() >= until) return void idle((d) => scanOn(scan, d), { timeout: 1000 });
    }
    scheduled = false;
    // What changed meanwhile has its turn.
    if (mediaOn && dirty.size) schedule(dirty.values().next().value);
  }

  function onMutations(records) {
    for (const r of records) {
      if (r.type === 'attributes') {
        if (r.target.matches && r.target.matches('video, audio, source, a[href]')) schedule(r.target);
        continue;
      }
      for (const n of r.addedNodes) if (n.nodeType === 1) schedule(n);
    }
  }

  function mediaKind(sourceEl) {
    const t = (sourceEl.getAttribute('type') || '').toLowerCase();
    if (t.includes('mpegurl') || t.includes('dash')) return 'stream';
    if (t.startsWith('video/')) return 'video';
    if (t.startsWith('audio/')) return 'audio';
    return 'media';
  }

  function startMedia() {
    if (mediaOn) return;
    mediaOn = true;
    window.addEventListener('message', onHookMessage);
    document.addEventListener('playing', onPlaying, true);
    document.addEventListener('fullscreenchange', position);
    const begin = () => {
      if (!mediaOn) return;
      // A player framed by another page: the popup there can offer its video.
      if (window !== window.top && reidmVideoPage(location.href)) tell({ type: 'media', items: [{ kind: 'page', title: document.title }] }).catch(() => {});
      schedule(document);
      observer = new MutationObserver(onMutations);
      observer.observe(document.documentElement || document, { childList: true, subtree: true, attributes: true, attributeFilter: ['src', 'href'] });
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', begin, { once: true });
    else begin();
    if (window.navigation && typeof window.navigation.addEventListener === 'function') window.navigation.addEventListener('navigatesuccess', onNavigate);
    else navPoll = setInterval(onNavigate, 1500);
  }

  function stopMedia() {
    if (!mediaOn) return;
    mediaOn = false;
    window.removeEventListener('message', onHookMessage);
    document.removeEventListener('playing', onPlaying, true);
    document.removeEventListener('fullscreenchange', position);
    if (observer) observer.disconnect();
    observer = null;
    if (window.navigation && typeof window.navigation.removeEventListener === 'function') window.navigation.removeEventListener('navigatesuccess', onNavigate);
    clearInterval(navPoll);
    removeUi();
  }

  // SPA navigation: a new video means a new list, and the old panel is stale.
  let navHref = location.href;
  let navPoll = null;
  function onNavigate() {
    if (location.href === navHref) return;
    navHref = location.href;
    hookFormats = [];
    workerFormats = [];
    pageMeta = { source: null, title: null, page: null };
    lastSig = '';
    sent.clear();
    closedOn = new WeakSet();
    position();
    if (panel) { panel.textContent = ''; panel.hidden = true; }
    // The worker's per-tab media and manifest cache belong to the old page too.
    tell({ type: 'page-navigated' }).catch(() => {});
    schedule(document);
  }

  // ── the button and the picker ─────────────────────────────────────────
  //
  // Anchored to the video's own box rather than to a fixed corner, so it sits where the user
  // is already looking. Re-positioned when something says the box may have moved — a scroll, a
  // resize, the video starting, the pointer arriving on it — never on a timer: reading a box
  // forces layout, and a timer would do that every second in every frame with a video.

  let host = null, root = null, btn = null, panel = null, parting = null, videoEl = null, sizeWatch = null;
  /** The videos whose button was closed, until the page moves to another address. */
  let closedOn = new WeakSet();
  let partingTimer = 0;

  /** The site the user is on: the page's, in a frame of another site too. */
  const siteHost = (() => {
    if (window === window.top) return location.hostname.toLowerCase();
    const around = location.ancestorOrigins; // not in every Firefox
    return hostOf(around && around.length ? around[around.length - 1] : document.referrer);
  })();
  const buttonWanted = () => cap.videoButton !== 'off' && !covered(siteHost, cap.buttonHideHosts);

  const MIN_BOX = { w: 120, h: 80 };
  /** Over a video narrower than this the button is only its icon, whatever the setting. */
  const SMALL_BELOW = 400;
  /** Small frames are adverts and previews; they get no button. */
  const frameTooSmall = () => window !== window.top && (window.innerWidth < 200 || window.innerHeight < 150);

  const bigEnough = (v) => {
    const r = v.getBoundingClientRect();
    return r.width >= MIN_BOX.w && r.height >= MIN_BOX.h;
  };

  /** A video on the page. The button goes to the one that plays; until one does, to the first. */
  function noteVideo(v, plays) {
    if (frameTooSmall() || v === videoEl || !bigEnough(v)) return;
    if (!plays && videoEl && videoEl.isConnected && bigEnough(videoEl)) return;
    watchVideo(v);
    ensureUi();
  }

  /**
   * The page of the video `v` itself, on a site reIDM knows, or null. In a feed the address bar has the
   * feed's, but the post around the player links to its own; and under an opened post there are more.
   * The way up stops where another video joins in: a link out there is as likely that one's.
   */
  function pageOf(v) {
    const linkIn = (el) => ([...el.querySelectorAll('a[href]')].find((a) => reidmVideoPage(a.href)) || {}).href;
    const post = v && v.closest('article, [role="article"]');
    const own = post && linkIn(post);
    if (own) return own;
    if (reidmVideoPage(location.href)) return location.href;
    for (let el = v; el && el !== document.body; el = el.parentElement || (el.getRootNode() || {}).host) {
      if (el.querySelectorAll('video').length > 1) break;
      const link = linkIn(el);
      if (link) return link;
    }
    return null;
  }

  function onPlaying(e) {
    if (e.target && e.target.tagName === 'VIDEO') {
      noteVideo(e.target, true);
      position();
    }
  }

  function watchVideo(v) {
    if (videoEl) videoEl.removeEventListener('mouseenter', position);
    videoEl = v;
    v.addEventListener('mouseenter', position, { passive: true });
    if (sizeWatch) {
      sizeWatch.disconnect();
      sizeWatch.observe(v);
    }
  }

  const CSS = `
    :host { all: initial; }
    .wrap { position: fixed; z-index: 2147483600; font: 12px/1.35 system-ui, "Segoe UI", Roboto, sans-serif; }
    [hidden] { display: none !important; }
    .btn, .parting {
      display: flex; align-items: center; gap: 6px; user-select: none; width: max-content; margin-left: auto;
      background: rgba(18,18,20,.86); color: #fff; border: 1px solid rgba(255,255,255,.18);
      border-radius: 14px; padding: 5px 9px; box-shadow: 0 2px 10px rgba(0,0,0,.35);
    }
    .btn { cursor: pointer; }
    .btn:hover { background: rgba(28,28,32,.95); }
    .btn b { font-weight: 600; }
    .btn svg { width: 14px; height: 14px; flex: none; color: #3ea6ff; }
    .btn.sent svg { color: #4cc38a; }
    .btn.small { padding: 5px; }
    .btn.small:not(:hover):not(:focus-visible) b, .btn:not(:hover):not(:focus-within) .x { display: none; }
    .x { width: 16px; height: 16px; border-radius: 50%; text-align: center; line-height: 15px; color: #c8c8cf; }
    .x::before { content: '×'; font-size: 15px; }
    .x:hover, .x:focus-visible { background: rgba(255,255,255,.2); color: #fff; }
    .parting span { cursor: pointer; font-weight: 600; color: #7cc4ff; }
    .panel {
      margin-top: 6px; min-width: 320px; max-width: 400px; max-height: 340px; overflow: auto;
      background: #1b1b1f; color: #eaeaea; border: 1px solid rgba(255,255,255,.16);
      border-radius: 8px; box-shadow: 0 8px 28px rgba(0,0,0,.5); padding: 6px;
    }
    .hd { padding: 6px 8px 2px; color: #9a9aa5; font-size: 11px; text-transform: uppercase; letter-spacing: .04em; }
    .row {
      display: flex; align-items: center; gap: 8px; padding: 7px 8px; border-radius: 6px; cursor: pointer;
    }
    .row:hover, .row:focus-visible { background: rgba(62,166,255,.16); }
    :focus-visible { outline: 2px solid #3ea6ff; outline-offset: -1px; }
    .row .q { font-weight: 600; min-width: 56px; }
    .row .meta { color: #9a9aa5; flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .row .sz { color: #c8c8cf; white-space: nowrap; }
    .row.no { opacity: .55; cursor: not-allowed; }
    .row.no:hover { background: transparent; }
    .sound { display: flex; align-items: center; gap: 8px; padding: 5px 8px; color: #9a9aa5; }
    .sound select { flex: 1; min-width: 0; font: inherit; color: #eaeaea; background: #2a2a30; border: 1px solid rgba(255,255,255,.18); border-radius: 5px; padding: 3px 5px; }
    .note { padding: 6px 8px; color: #9a9aa5; font-size: 11px; border-top: 1px solid rgba(255,255,255,.1); margin-top: 4px; }
    .tag { font-size: 10px; padding: 1px 5px; border-radius: 3px; background: rgba(255,255,255,.12); color: #cfcfd6; }
    .empty { padding: 10px; color: #9a9aa5; }
  `;

  const BUTTON_TEXT = 'Download with reIDM';
  const ARROW = 'M8 1v8M4.5 6 8 9.5 11.5 6M2 11v2.5h12V11';
  const TICK = 'M2.5 8.5 6.5 12.5 13.5 4';

  /** A drawing of one line. Built up, as some sites (YouTube) allow no markup from a string. */
  function drawing(d) {
    const NS = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('viewBox', '0 0 16 16');
    const path = document.createElementNS(NS, 'path');
    for (const [k, v] of Object.entries({ d, fill: 'none', stroke: 'currentColor', 'stroke-width': '2', 'stroke-linecap': 'round', 'stroke-linejoin': 'round' })) path.setAttribute(k, v);
    svg.append(path);
    return svg;
  }

  /** Make `el` a control by the pointer and by the keyboard. The page's own scripts can't use it. */
  function control(el, role, label, act) {
    el.setAttribute('role', role);
    el.setAttribute('tabindex', '0');
    if (label) el.setAttribute('aria-label', label);
    const on = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      act(ev);
    };
    el.addEventListener('click', on);
    el.addEventListener('keydown', (ev) => {
      if (ev.target === el && (ev.key === 'Enter' || ev.key === ' ')) on(ev);
    });
  }

  function togglePanel() {
    panel.hidden = !panel.hidden;
    btn.setAttribute('aria-expanded', String(!panel.hidden));
    if (panel.hidden) return;
    // The lists can change while the page plays; ask afresh when the user looks. The page's own
    // video is there in any case.
    render(combined());
    queryFormats();
    refreshFromWorker();
  }

  /** The cross: no button on this video any more, and for a moment the offer of none on this site. */
  function closeButton(ev) {
    if (!ev.isTrusted || !videoEl) return;
    closedOn.add(videoEl);
    panel.hidden = true;
    clearTimeout(partingTimer);
    partingTimer = setTimeout(() => {
      partingTimer = 0;
      position();
    }, 6000);
    position();
  }

  /** In the list: the arrows move, Escape folds it. */
  function panelKeys(ev) {
    // The list of languages has arrows of its own.
    if (ev.key !== 'Escape' && ev.target.tagName === 'SELECT') return ev.stopPropagation();
    if (ev.key === 'Escape') {
      if (!panel.hidden) togglePanel();
      btn.focus();
    } else if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
      const rows = [...panel.querySelectorAll('.row:not(.no)')];
      const at = rows.indexOf(root.activeElement);
      if (panel.hidden || !rows.length) return;
      rows[(at + (ev.key === 'ArrowDown' ? 1 : at < 0 ? 0 : -1) + rows.length) % rows.length].focus();
    } else return;
    ev.preventDefault();
    ev.stopPropagation();
  }

  function ensureUi() {
    if (host || !document.documentElement || frameTooSmall() || !buttonWanted()) return;
    try {
      host = document.createElement('div');
      host.style.cssText = 'all:initial;position:static';
      root = host.attachShadow({ mode: 'closed' });
      const style = document.createElement('style');
      style.textContent = CSS;
      const wrap = document.createElement('div');
      wrap.className = 'wrap';
      wrap.style.display = 'none';

      btn = document.createElement('div');
      btn.className = 'btn';
      btn.title = BUTTON_TEXT;
      const caption = document.createElement('b');
      caption.textContent = BUTTON_TEXT;
      const cross = document.createElement('span');
      cross.className = 'x';
      cross.title = 'Hide this button';
      btn.append(drawing(ARROW), caption, cross);
      control(btn, 'button', BUTTON_TEXT, togglePanel);
      btn.setAttribute('aria-haspopup', 'menu');
      control(cross, 'button', 'Hide this button', closeButton);

      panel = document.createElement('div');
      panel.className = 'panel';
      panel.setAttribute('role', 'menu');
      panel.hidden = true;

      parting = document.createElement('div');
      parting.className = 'parting';
      parting.hidden = true;
      const never = document.createElement('span');
      never.textContent = 'Not on this site';
      control(never, 'button', null, (ev) => {
        if (ev.isTrusted) tell({ type: 'hide-button' }).catch(() => {});
      });
      parting.append('Hidden on this video.', never);

      wrap.append(btn, parting, panel);
      wrap.addEventListener('keydown', panelKeys);
      root.append(style, wrap);
      document.documentElement.appendChild(host);

      host.__wrap = wrap;
      window.addEventListener('scroll', position, { passive: true, capture: true });
      window.addEventListener('resize', position, { passive: true });
      sizeWatch = new ResizeObserver(() => position());
      if (videoEl) sizeWatch.observe(videoEl);
      if (document.body) sizeWatch.observe(document.body);
      position();
    } catch {
      /* a page that forbids decoration should still work without us */
    }
  }

  function removeUi() {
    if (!host) return;
    window.removeEventListener('scroll', position, { capture: true });
    window.removeEventListener('resize', position);
    if (sizeWatch) sizeWatch.disconnect();
    if (videoEl) videoEl.removeEventListener('mouseenter', position);
    if (host.parentNode) host.parentNode.removeChild(host);
    host = root = btn = panel = parting = sizeWatch = videoEl = null;
    lastSig = '';
  }

  /** Keep the button in the video's top-right corner. */
  let positionQueued = false;
  function position() {
    if (positionQueued || !host) return;
    positionQueued = true;
    requestAnimationFrame(() => {
      positionQueued = false;
      if (!host || !host.__wrap) return;
      if (!videoEl || !videoEl.isConnected) {
        const v = document.querySelector('video');
        if (v) watchVideo(v);
      }
      if (!videoEl || !videoEl.isConnected) {
        host.__wrap.style.display = 'none';
        return;
      }
      const r = videoEl.getBoundingClientRect();
      const closed = closedOn.has(videoEl);
      if (r.width < MIN_BOX.w || r.height < MIN_BOX.h || r.bottom < 0 || r.top > window.innerHeight
        || document.fullscreenElement || !buttonWanted() || (closed && !partingTimer)) {
        host.__wrap.style.display = 'none';
        return;
      }
      host.__wrap.style.display = '';
      btn.hidden = closed;
      parting.hidden = !closed;
      btn.classList.toggle('small', cap.videoButton === 'icon' || r.width < SMALL_BELOW);
      // Right-aligned inside the video box; clamped so it cannot leave the viewport.
      const right = Math.max(8, window.innerWidth - r.right + 8);
      const top = Math.min(Math.max(8, r.top + 8), window.innerHeight - 40);
      host.__wrap.style.right = `${right}px`;
      host.__wrap.style.top = `${top}px`;
      host.__wrap.style.left = 'auto';
    });
  }

  /** After a download is handed over: fold the panel and say so on the button for a moment.
   *  The button stays, ready for another quality. */
  function confirmSent(text) {
    if (!panel || !btn) return;
    panel.hidden = true;
    const say = (words, line, done) => {
      if (!btn) return;
      btn.querySelector('b').textContent = words;
      btn.querySelector('svg').replaceWith(drawing(line));
      btn.classList.toggle('sent', done);
    };
    say(text, TICK, true);
    setTimeout(() => say(BUTTON_TEXT, ARROW, false), 2500);
  }

  /** Put the formats in a sensible order: best picture first, audio-only last. */
  function sortFormats(fs) {
    return [...fs].sort((a, b) => {
      const ha = a.height || parseInt(a.quality, 10) || 0;
      const hb = b.height || parseInt(b.quality, 10) || 0;
      if (!!a.audioOnly !== !!b.audioOnly) return a.audioOnly ? 1 : -1;
      if (hb !== ha) return hb - ha;
      return (b.bitrate || 0) - (a.bitrate || 0);
    });
  }

  /** The language picked for a dubbed video's sound, on the page `soundPage`. */
  let sound = null;
  let soundPage = null;

  /** The languages a video's sound comes in, the original first; empty when there is only one. */
  function soundsOf(fs) {
    const by = new Map();
    for (const f of fs) if (f.lang && !by.has(f.lang)) by.set(f.lang, f);
    return by.size > 1 ? [...by.values()].sort((a, b) => b.langFirst - a.langFirst || a.langName.localeCompare(b.langName)) : [];
  }

  /** "Sound: [English original]" above the qualities, for all of them. */
  function soundRow(sounds, fs) {
    const row = document.createElement('label');
    row.className = 'sound';
    const pick = document.createElement('select');
    for (const f of sounds) {
      const o = document.createElement('option');
      o.value = f.lang;
      o.textContent = f.langName;
      o.selected = f.lang === sound;
      pick.append(o);
    }
    pick.addEventListener('change', () => {
      sound = pick.value;
      render(fs);
      panel.querySelector('select').focus();
    });
    row.append('Sound', pick);
    return row;
  }

  /** `page`: not a format, but the video of this page, or of that one, found by yt-dlp. */
  function choose(row, f, page) {
    row.style.opacity = '.5';
    tell({
      type: 'download-format',
      // The page URL is what a manager needs to resolve a ciphered/protected format;
      // the direct URL is a hint for the ones that are already usable.
      page: page || pageMeta.page || location.href,
      title: pageMeta.title || document.title || null,
      source: page ? 'page' : pageMeta.source || null,
      url: (f && f.url) || null,
      format: f
        ? {
          itag: f.itag ?? null, quality: f.quality ?? null, kind: f.kind ?? null,
          manifest: f.manifest ?? null, codecs: f.codecs ?? null,
          videoCodec: f.videoCodec ?? null, audioCodec: f.audioCodec ?? null,
          mime: f.mime ?? null, bitrate: f.bitrate ?? null,
          height: f.height ?? null, audioOnly: !!f.audioOnly, hasAudio: !!f.hasAudio, drc: !!f.drc, lang: f.lang ?? null,
          // The whole file's size only when the format already has its sound.
          size: f.audioOnly || f.hasAudio ? f.size ?? null : null,
        }
        : null,
    })
      .then((r) => {
        row.style.opacity = '';
        if (r && r.cancelled) return;
        if (!r || !r.ok) {
          const n = document.createElement('div');
          n.className = 'note';
          n.textContent = `reIDM could not take it: ${(r && r.error) || 'unknown error'}`;
          panel.appendChild(n);
        } else {
          confirmSent('Sent to reIDM');
        }
      })
      .catch(() => { row.style.opacity = ''; });
  }

  function render(fs) {
    if (!panel) return;

    panel.textContent = '';
    const hd = document.createElement('div');
    hd.className = 'hd';
    hd.textContent = pageMeta.title
      ? `${pageMeta.source || 'video'} — ${pageMeta.title}`
      : pageMeta.source || 'video';
    panel.appendChild(hd);

    // On YouTube every format goes through reIDM's yt-dlp, which finds its own address: the
    // page's are scrambled (`signatureCipher`) or missing. Elsewhere a format needs an address.
    const viaReidm = pageMeta.source === 'youtube';
    const unusable = (f) => !viaReidm && !f.url && !f.manifest;
    const anyUnusable = fs.some(unusable);

    const rowFor = (label, metaText, sizeText, f, off, page) => {
      const row = document.createElement('div');
      row.className = off ? 'row no' : 'row';
      const q = document.createElement('span');
      q.className = 'q';
      q.textContent = label;
      const meta = document.createElement('span');
      meta.className = 'meta';
      meta.textContent = metaText;
      const sz = document.createElement('span');
      sz.className = 'sz';
      sz.textContent = sizeText || '';
      row.append(q, meta, sz);
      if (f && f.audioOnly) {
        const t = document.createElement('span');
        t.className = 'tag';
        t.textContent = 'audio';
        row.appendChild(t);
      }
      if (!off) control(row, 'menuitem', null, () => choose(row, f, page));
      panel.appendChild(row);
    };

    // yt-dlp's own choice of the best, which needs no format list at all — and is all there is
    // when the page has not yet shown the player response for this video.
    // A dubbed video's sound comes in one language at a time, picked above the qualities.
    const sounds = viaReidm ? soundsOf(fs) : [];
    if (soundPage !== pageMeta.page || !sounds.some((f) => f.lang === sound)) {
      soundPage = pageMeta.page;
      sound = sounds.length ? sounds[0].lang : null;
    }
    if (sounds.length) panel.appendChild(soundRow(sounds, fs));
    const inSound = (f) => (sounds.length ? { ...f, lang: sound } : f);
    if (viaReidm) rowFor('Best', 'best picture and sound, joined by reIDM', '', sounds.length ? { lang: sound } : null, false);

    // Elsewhere too yt-dlp may find the video by its page. On a site known for it that comes first: what
    // such a site's player loads is often picture and sound apart. On any other it is worth a try.
    const known = viaReidm ? null : pageOf(videoEl);
    const thisPage = () => {
      const from = known || location.href;
      rowFor('Best', known ? 'this video, picture and sound' : 'the video on this page, if yt-dlp knows the site', '', null, false, from);
      rowFor('MP3', 'its sound alone', '', { audioOnly: true }, false, from);
    };
    if (known) thisPage();

    for (const f of sortFormats(sounds.length ? fs.filter((x) => !x.audioOnly || x.lang === sound) : fs)) {
      const bits = [];
      if (f.videoCodec) bits.push(f.videoCodec);
      if (f.audioCodec) bits.push(f.audioCodec);
      if (!bits.length && f.codecs) bits.push(f.codecs);
      if (f.drc) bits.push('stable volume');
      if (f.fps) bits.push(`${f.fps}fps`);
      if (f.bitrate) bits.push(`${Math.round(f.bitrate / 1000)} kbps`);
      if (f.mime) bits.push(f.mime.replace(/^video\/|^audio\//, ''));
      else if (f.kind) bits.push(String(f.kind).replace(/-/g, ' '));
      rowFor(f.quality || (f.audioOnly ? 'audio' : '?'), bits.join(' · ') || '—', humanBytes(f.size), inSound(f), unusable(f));
    }

    if (!viaReidm && !known) thisPage();

    if (anyUnusable) {
      const n = document.createElement('div');
      n.className = 'note';
      n.textContent = 'Greyed-out formats have no address the page gives away.';
      panel.appendChild(n);
    }
    if (viaReidm) {
      const n = document.createElement('div');
      n.className = 'note';
      n.textContent = 'reIDM fetches YouTube videos with yt-dlp; the first one takes a moment while it gets it.';
      panel.appendChild(n);
    }
  }
})();
