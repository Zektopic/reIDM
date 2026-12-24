// reIDM Integration — the settings' defaults, in one place.
//
// Loaded by the service worker (as a module import), by every content script (first in the
// manifest's list) and by the options page, so that the three can never disagree about what an
// unset setting means. A plain script rather than a module, because content scripts cannot be
// modules.

globalThis.REIDM_DEFAULTS = Object.freeze({
  port: 61002,
  capture: true,
  // 'all': every download, and Alt+click leaves one to the browser. 'key': the other way round, only
  // what is Alt+clicked.
  captureMode: 'all',
  // Take download links on click, before the browser requests them. Only for links whose
  // address ends in one of `fileTypes`, or that carry a `download` attribute.
  interceptClicks: true,
  // Take every download the browser starts. Off: only those whose name matches `fileTypes`.
  captureAll: true,
  // The stock list.
  fileTypes:
    '3GP 7Z AAC ACE AIF APK ARJ ASF AVI BIN BZ2 DEB DMG EXE FLAC GZ GZIP IMG ISO LZH M4A M4V MKV MOV MP3 MP4 ' +
    'MPA MPE MPEG MPG MSI MSU OGG OGV PDF PKG PLJ PPS PPT QT RA RAR RM RMVB RPM SEA SIT SITX TAR TGZ TIF TIFF ' +
    'WAV WEBM WMA WMV XZ Z ZIP ZST',
  // Leave downloads smaller than this (KB) to the browser. 0 = take everything.
  minSizeKB: 0,
  // Never take downloads from these hosts (and their subdomains).
  skipHosts: [],
  captureIncognito: false,
  // Take magnet links on click (a torrent for reIDM). Off: they go to whichever program the
  // system has for them, as without the extension.
  captureMagnets: true,
  // Start reIDM through the native host when it is not running.
  launchReidm: true,
  // A desktop notification when reIDM takes a download, or can't.
  notifications: true,
  // The "Download file info" dialog before each download: Start, Download later, Cancel.
  askBeforeDownload: true,
  // Watch for video and audio: the network listeners, the page hook and the video button.
  sniffMedia: true,
  // The button over a video: 'full', 'icon' (its words only under the pointer), or 'off'. The popup and
  // the menu still offer what was found.
  videoButton: 'full',
  // Sites without it (and their subdomains): its *Not on this site*.
  buttonHideHosts: [],
  ignore: ['blob:', 'data:', 'chrome:', 'chrome-extension://', 'about:', 'file://', 'filesystem:'],
});

// What a video's address looks like on the sites people download videos from: the same list as reIDM's
// own (crates/reidm-core/src/pages.rs, which explains it; a test there compares the two).
globalThis.REIDM_VIDEO_PAGES = Object.freeze([
  'youtube.com/watch?v=',
  'youtube.com/shorts/*',
  'youtube.com/live/*',
  'youtube.com/embed/*',
  'youtube-nocookie.com/embed/*',
  'youtu.be/*',
  'vimeo.com/#',
  'vimeo.com/#/*',
  'vimeo.com/video/#',
  'vimeo.com/channels/*/#',
  'vimeo.com/groups/*/videos/#',
  'dailymotion.com/video/*',
  'dai.ly/*',
  'twitch.tv/videos/#',
  'twitch.tv/*/clip/*',
  'clips.twitch.tv/*',
  'tiktok.com/@*/video/#',
  'tiktok.com/t/*',
  'vm.tiktok.com/*',
  'vt.tiktok.com/*',
  'x.com/*/status/#',
  'x.com/*/status/#/video/#',
  'twitter.com/*/status/#',
  'twitter.com/*/status/#/video/#',
  'instagram.com/reel/*',
  'instagram.com/reels/*',
  'instagram.com/p/*',
  'instagram.com/tv/*',
  'instagram.com/*/reel/*',
  'instagram.com/*/p/*',
  'facebook.com/watch?v=',
  'facebook.com/video.php?v=',
  'facebook.com/reel/*',
  'facebook.com/*/videos/*',
  'facebook.com/*/videos/*/*',
  'facebook.com/share/v/*',
  'facebook.com/share/r/*',
  'fb.watch/*',
  'reddit.com/r/*/comments/*',
  'reddit.com/r/*/comments/*/*',
  'v.redd.it/*',
  'bsky.app/profile/*/post/*',
  'bilibili.com/video/*',
  'streamable.com/*',
  'ted.com/talks/*',
  'soundcloud.com/*/*',
  'on.soundcloud.com/*',
  '!soundcloud.com/you/*',
  '!soundcloud.com/search/*',
  '!soundcloud.com/charts/*',
  '!soundcloud.com/discover/*',
  '!soundcloud.com/*/tracks',
  '!soundcloud.com/*/popular-tracks',
  '!soundcloud.com/*/albums',
  '!soundcloud.com/*/sets',
  '!soundcloud.com/*/reposts',
  '!soundcloud.com/*/likes',
]);

/** Addresses that only the page itself can fetch: its own service worker answers them, and the server knows
 *  nothing of them. Telegram's files, WeTransfer's packed ones. */
globalThis.reidmPageOnly = (link) => /^https:\/\/(web\.telegram\.org\/(.*\/)?(d|stream|progressive|download)\/|([\w-]+\.)*wetransfer\.com\/[^?#]*local-bartender)/.test(link || '');

/** Whether `link` is the page of one video on one of those sites. */
globalThis.reidmVideoPage = (link) => {
  let u;
  try {
    u = new URL(link);
  } catch {
    return false;
  }
  if (!/^https?:$/.test(u.protocol)) return false;
  const got = u.pathname.split('/').filter(Boolean);
  const fits = (pattern) => {
    const [path, param] = pattern.replace(/^!|=$/g, '').split('?');
    const [site, ...want] = path.split('/');
    return `.${u.hostname}`.endsWith(`.${site}`) && want.length === got.length
      && want.every((w, i) => w === '*' || (w === '#' ? /^\d+$/.test(got[i]) : w === '@*' ? /^(@|%40)/.test(got[i]) : w === got[i].toLowerCase()))
      && (!param || !!u.searchParams.get(param));
  };
  const listed = REIDM_VIDEO_PAGES.filter(fits);
  return listed.length > 0 && !listed.some((p) => p.startsWith('!'));
};
