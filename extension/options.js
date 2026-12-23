// reIDM Integration — options page.
//
// The defaults come from defaults.js, which the service worker and content scripts share.

const DEFAULTS = globalThis.REIDM_DEFAULTS;

const $ = (id) => document.getElementById(id);
const lines = (id) =>
  $(id)
    .value.split('\n')
    .map((l) => l.trim())
    .filter(Boolean);

/** Sites, one a line, as a pasted address or by name. */
const hosts = (id) => lines(id).map((h) => h.toLowerCase().replace(/^https?:\/\//, '').replace(/\/.*$/, '').replace(/:\d+$/, '')).filter(Boolean);

function setStatus(text, cls = '') {
  $('status').textContent = text;
  $('status').className = cls;
}

function show(s) {
  for (const k of ['capture', 'interceptClicks', 'captureAll', 'captureIncognito', 'captureMagnets', 'launchReidm', 'notifications', 'askBeforeDownload', 'sniffMedia']) $(k).checked = !!s[k];
  $('captureMode').value = s.captureMode;
  $('port').value = s.port;
  $('minSizeKB').value = s.minSizeKB;
  $('fileTypes').value = s.fileTypes;
  $('skipHosts').value = (s.skipHosts || []).join('\n');
  $('videoButton').value = s.videoButton;
  $('buttonHideHosts').value = (s.buttonHideHosts || []).join('\n');
  $('ignore').value = (s.ignore || []).join('\n');
  syncEnabled();
}

/** Sub-options of "take over" mean nothing while it is off. */
function syncEnabled() {
  const on = $('capture').checked;
  const byKey = $('captureMode').value === 'key';
  $('captureMode').disabled = !on;
  for (const id of ['captureAll', 'fileTypes', 'interceptClicks']) $(id).disabled = !on || byKey;
  for (const id of ['minSizeKB', 'skipHosts', 'captureIncognito', 'captureMagnets']) $(id).disabled = !on;
}

/** Whether the user has edited something not yet saved. Until then, a change made elsewhere
 *  (the popup's switches) is shown here, so Save cannot quietly undo it. */
let dirty = false;
const load = async () => show({ ...DEFAULTS, ...(await chrome.storage.sync.get(DEFAULTS)) });
load().then(() => {
  // From the popup, which says that this setting kept a download in the browser.
  const wanted = location.hash.length > 1 && $(location.hash.slice(1));
  if (!wanted) return;
  const fold = wanted.closest('details');
  if (fold) fold.open = true;
  wanted.scrollIntoView({ block: 'center' });
  wanted.focus();
});
document.addEventListener('input', () => (dirty = true));
chrome.storage.onChanged.addListener((changes, area) => {
  if (area === 'sync' && !dirty) load();
});

const clampPort = (v) => {
  const n = Math.round(Number(v));
  return n >= 1 && n <= 65535 ? n : null;
};

$('capture').addEventListener('change', syncEnabled);
$('captureMode').addEventListener('change', syncEnabled);

$('test').addEventListener('click', async () => {
  const port = clampPort($('port').value);
  if (!port) return setStatus('a port is a number from 1 to 65535', 'err');
  setStatus('checking…');
  // Through the service worker: a fetch here carries this page's origin, which reIDM would
  // rightly refuse. The port is tried, not saved: Save does that.
  const r = await new Promise((resolve) =>
    chrome.runtime.sendMessage({ type: 'ping', port }, (x) => {
      void chrome.runtime.lastError;
      resolve(x);
    }),
  );
  if (r && r.ok) setStatus(`connected — reIDM ${r.info.version}`, 'ok');
  else setStatus(`no answer on port ${port}`, 'err');
});

$('save').addEventListener('click', async () => {
  const fileTypes = $('fileTypes')
    .value.toUpperCase()
    .split(/[\s,;|]+/)
    .map((t) => t.replace(/^\./, ''))
    .filter(Boolean)
    .join(' ');
  const port = clampPort($('port').value);
  if (!port) return setStatus('a port is a number from 1 to 65535', 'err');
  await chrome.storage.sync.set({
    port,
    capture: $('capture').checked,
    captureMode: $('captureMode').value,
    interceptClicks: $('interceptClicks').checked,
    captureAll: $('captureAll').checked,
    fileTypes,
    minSizeKB: Math.max(0, Number($('minSizeKB').value) || 0),
    skipHosts: hosts('skipHosts'),
    videoButton: $('videoButton').value,
    buttonHideHosts: hosts('buttonHideHosts'),
    captureIncognito: $('captureIncognito').checked,
    captureMagnets: $('captureMagnets').checked,
    launchReidm: $('launchReidm').checked,
    notifications: $('notifications').checked,
    askBeforeDownload: $('askBeforeDownload').checked,
    sniffMedia: $('sniffMedia').checked,
    ignore: lines('ignore'),
  });
  dirty = false;
  load();
  $('saved').textContent = 'saved';
  setTimeout(() => ($('saved').textContent = ''), 2000);
});

$('reset').addEventListener('click', async () => {
  if (!confirm('Put every setting back to its default? Your lists of sites are kept.')) return;
  const { skipHosts, buttonHideHosts, ...rest } = DEFAULTS;
  await chrome.storage.sync.set(rest);
  dirty = false;
  await load();
  $('saved').textContent = 'defaults restored';
  setTimeout(() => ($('saved').textContent = ''), 2000);
});
