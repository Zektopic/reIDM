# Publishing the browser extension in the stores

reIDM's extension is ready to publish; publishing needs **your own developer accounts**, which
only you can open and sign into. Everything else is prepared here: the packages, the listing text,
the permission justifications and the privacy answers.

## What you upload

Every release builds them (`.github/workflows/release.yml`):

| Store | File | Notes |
|---|---|---|
| Chrome Web Store, Microsoft Edge Add-ons, Opera Add-ons | `reidm-extension-<version>.zip` | the extension folder; for Chrome and Edge, take out `"key"` first (below) |
| Firefox Add-ons (AMO) | `reidm-extension-firefox-<version>.zip` | made by `tools/build-firefox-extension.mjs`: background scripts instead of a service worker, the gecko ID `reidm@zektopic.in` reIDM's host admits, `data_collection_permissions` declared |

Before uploading to the **Chrome Web Store** or **Edge**, delete the `"key"` line from the zip's
`manifest.json`. That key pins the ID an unpacked copy gets (`pgeonmdaagbiccimgojpafdjcipcfnlc`)
so reIDM's native host recognises it; a store gives the extension an ID of its own instead.

## After the first upload: let reIDM's host admit the store's ID

The store shows the extension's ID once it is uploaded (32 letters a–p). reIDM's native host only
answers the extensions it knows, so add that ID in two places and release reIDM again:

- `crates/reidm/src/install.rs` — the host manifest's `allowed_origins` (next to
  `REIDM_EXTENSION_ID`): `chrome-extension://<store id>/`.
- `crates/reidm-host/src/compat/mod.rs` — `caller()`: the store ID is reIDM's own extension too.

Firefox needs nothing more: AMO keeps the gecko ID `reidm@zektopic.in`.

## Listing text

**Name:** reIDM Integration

**Summary** (132 characters at most):
> Hands your browser's downloads to reIDM — many connections, resume, queues — and finds video, audio and files on any page.

**Description:**
> reIDM Integration connects your browser to reIDM, a free, open-source download manager for
> Windows, macOS and Linux (https://github.com/Zektopic/reIDM). It needs the reIDM app installed.
>
> • Downloads you start go to reIDM, which fetches them over many connections, resumes them after
>   a drop or a restart, and files them by type. If reIDM can't take one, the browser keeps it.
> • A button over videos offers every quality to download; audio and streams are found too.
> • The grabber lists every file, image and video a page links to — pick the ones to download.
> • Right-click a link: Download with reIDM. The dialog that opens can also put it off until later.
> • Choose which sites' downloads reIDM takes, and which it leaves to the browser.
>
> The extension gives what it reads only to the reIDM app on this machine. It sends nothing to us.

**Category:** Productivity (Chrome, Edge) · Download Management (Firefox).
**Languages:** English.
**Screenshots** (1280×800): the popup; the quality button over a video; the grabber window;
reIDM's window with downloads. (`docs/images/` has the window; the others are taken from a
browser with the extension loaded.)

## Privacy answers

**Single purpose:** sending the browser's downloads, and media and links found on pages, to the
reIDM download manager on the same computer.

**Why each permission:**

| Permission | Why |
|---|---|
| `downloads` | to see a download the browser starts and hand it to reIDM (or let the browser keep it) |
| `nativeMessaging` | to start the reIDM app on this computer when it isn't running |
| `cookies` | to give reIDM the signed-in session a download needs: only the cookies for the address being handed over |
| `webRequest` | to find the video, audio and stream addresses a page loads |
| `scripting`, content scripts on `<all_urls>` | the quality button over videos, and the grabber's list of a page's links |
| `contextMenus` | *Download with reIDM* on links |
| `tabs` | the page a download came from (its address, sent as the referrer) |
| `storage` | the extension's options |
| `alarms` | to keep checking that reIDM is running, so downloads never go nowhere |
| `notifications` | to say when reIDM couldn't take a download and the browser kept it |
| host permissions `<all_urls>` | downloads and videos can come from any site |

**Remote code:** none — every script is in the package.
**Data collection:** the extension collects nothing for the developer. What it reads (download
addresses, the cookies a download needs, a page's links and media) goes only to the reIDM app on the
same computer, over a local connection (`127.0.0.1`). It also asks the site a file or stream is on
for the stream's qualities and the file's size. Privacy policy: [PRIVACY.md](PRIVACY.md) (publish it
at a public address, such as the repository's GitHub page for this file).

## Steps per store

**Chrome Web Store** — register at https://chrome.google.com/webstore/devconsole (a one-time fee),
*New item*, upload the zip (without `"key"`), fill in the listing, the privacy tab (answers above)
and distribution, then *Submit for review*. Reviews take from hours to weeks; `<all_urls>` and
`cookies` draw a closer look, which the justifications above answer.

**Microsoft Edge Add-ons** — https://partner.microsoft.com/dashboard/microsoftedge (free), *Create
new extension*, the same zip and text.

**Firefox Add-ons** — https://addons.mozilla.org/developers/ (free, a Firefox account), *Submit a
New Add-on*, *On this site*, upload the Firefox zip. The code isn't minified or generated, so no
source package is needed. From a terminal, with API keys from the developer hub:
`npx web-ext sign --channel=listed --source-dir dist/firefox-extension --api-key … --api-secret …`.
A self-hosted, signed `.xpi` (`--channel=unlisted`) is the alternative to a listing.
