# Troubleshooting

- [Browser integration](#browser-integration)
- [Downloads](#downloads)
- [The service](#the-service)
- [Installing](#installing)
- [Getting more detail](#getting-more-detail)

Where this page says *Options › Advanced*: tick **Advanced settings** at the bottom left of Options
first, and the tab appears.

## Browser integration

**The status bar says *Browser: extension not connected*.**

1. Is the extension loaded and switched on? Open `chrome://extensions` (or `edge://`,
   `brave://`…). reIDM's card should be there, enabled, with the ID
   `pgeonmdaagbiccimgojpafdjcipcfnlc`. If it isn't, load it: **Help › Browser integration** in
   reIDM shows the folder.
2. Give it a minute. The extension checks in once a minute; opening its popup checks at once.
3. Does the card show **Errors**? Click it — and please report what it says.
4. Was the folder it loaded from moved or deleted? Load it again from the folder reIDM shows;
   that one is kept up to date.

5. On Windows, open a command prompt and type `echo %ComSpec%`. If that says `%ComSpec%` and not the
   path of `cmd.exe`, Chrome, Edge and the like can't start any program's helper, reIDM's included:
   add the variable `ComSpec` with the value `%SystemRoot%\system32\cmd.exe` in Windows' *Edit the
   system environment variables*, and start the browser again.

**Downloads still go to the browser.** Click the reIDM icon in the toolbar. The **Just now** list
says, for each download the browser kept, why:

| Reason | What to do |
|---|---|
| *taking over downloads is off* | turn on **Take over browser downloads** |
| *the site is on your never-take list*, *its address is on your list never to capture* | take it off the list |
| *paused on this site until the browser closes* | untick **Pause here until the browser closes** |
| *its type is not on your list* | turn on **Every download, whatever its type**, or add the type |
| *smaller than … KB* | lower *Leave downloads smaller than* |
| *only what you Alt+click is taken* | change *Which ones* at the top of the options |
| *the browser warns about this file* | by design: the browser's own warning applies |
| *sent with a form, which reIDM cannot repeat* | by design: the server answers a form once |
| *an Alt+click, or a link reIDM could not take* | you left it to the browser, or it was handed back to it |
| an error from reIDM | reIDM tried and couldn't fetch the file — the link needs something the browser has and reIDM doesn't, or it can be used only once. The browser carried on, so nothing is lost |

**your setting** after a reason leads to it in the extension's options.

Not listed: downloads in incognito windows while *Also in incognito windows* is off, files a page made
itself (`blob:`, `data:`), and those another extension started. If another one doesn't appear in *Just now*,
the extension never saw it: check that it is
enabled, and that no other download-manager extension is installed alongside it. Two extensions
that both take over downloads interfere with each other; disable one.

**The popup says *reIDM is not running*, and Start reIDM does nothing.** The extension starts
reIDM through its native-messaging helper, `com.zektopic.reidm`.

- Start reIDM once by hand. The service registers the helper for every Chromium-based browser it
  finds, every time it starts.
- Or run `reidm install-host`, which also reports what it registered.
- Browsers installed as **Snap or Flatpak** packages run in a sandbox that usually can't start
  programs outside it. Capture still works while reIDM is running — start it at login instead
  (on Linux, `systemctl --user enable --now reidm` with the `.deb`).
- Where the registration lives, to check it by hand:

  | | |
  |---|---|
  | Windows | registry `HKCU\Software\<Google\Chrome \| Microsoft\Edge \| BraveSoftware\Brave-Browser \| Vivaldi>\NativeMessagingHosts\com.zektopic.reidm` → a `.json` file (Opera reads Chrome's key) |
  | macOS | `~/Library/Application Support/<Google/Chrome \| Microsoft Edge \| BraveSoftware/Brave-Browser \| Chromium \| Vivaldi \| com.operasoftware.Opera>/NativeMessagingHosts/com.zektopic.reidm.json` |
  | Linux | `~/.config/<google-chrome \| chromium \| microsoft-edge \| BraveSoftware/Brave-Browser \| vivaldi \| opera>/NativeMessagingHosts/com.zektopic.reidm.json` (the `.deb` also installs it system-wide under `/etc/opt/chrome`, `/etc/chromium` and `/etc/opt/edge`) |
  | Beta and developer versions | the same, in their own folders beside these (`google-chrome-beta`, `microsoft-edge-dev`, `Google/Chrome Beta` …) |
  | Firefox, LibreWolf, Waterfox | Linux: `~/<.mozilla \| .librewolf \| .waterfox>/native-messaging-hosts/`; macOS: `~/Library/Application Support/<Mozilla \| LibreWolf \| Waterfox>/NativeMessagingHosts/`; Windows: registry `HKCU\Software\Mozilla\NativeMessagingHosts` |

  The `.json` file's `path` must point at an existing `reidm-host`, and its `allowed_origins`
  must list `chrome-extension://pgeonmdaagbiccimgojpafdjcipcfnlc/`.

**Load unpacked is missing or greyed out.** Turn on **Developer mode** on the extensions page.
On a managed (work) computer, a policy may forbid unpacked extensions; ask the administrator, or
use reIDM without the extension (paste links into *Add URL*).

**After updating reIDM, the extension is still the old version.** reIDM refreshes the folder
when it starts, and the browser reads it again when the browser restarts — or immediately if you
press the reload arrow on the extension's card.

### Prism's, Mister's or Awesome Downloader's extension doesn't reach reIDM

reIDM answers those extensions only where their own app isn't installed (see [Browser
integration](BROWSER_INTEGRATION.md#other-download-managers-extensions)). Check, in order:

1. **Is that app still installed?** Then its extension talks to it, as it should. Uninstall the
   app if you want reIDM to take its place, then restart reIDM.
2. **Is the option on?** Options › Advanced › *Take downloads from other managers' extensions*.
3. **Is the browser one reIDM knows?** Run `reidm install-host`: it prints what it registered. A
   browser with a profile of its own needs `reidm install-host --dir <profile>/NativeMessagingHosts`.
4. **Awesome Downloader loaded unpacked:** its ID follows its folder. reIDM looks for it at every
   start; after loading it, restart reIDM (or run `reidm install-host`).
5. **Restart the browser** after any of these: an extension that found no host waits a while
   before asking again.

The status bar then says *Browser: Chrome 141* once the extension has said hello; rest the pointer on
it to see which extension that was (*Prism 1.3.1*, *MDM 0.6.0*).

### An FTP download or an extraction fails

- *the server refused to sign in*: put the user name and password in the address
  (`ftp://me:password@host/file`); without them reIDM signs in as `anonymous`.
- *the file changed on the server*: it was replaced since the download began; restart it.
- An FTP download that stalls at 0 % behind a router: the server may name an address the data
  connection can't reach; reIDM already uses the server's own address instead, so ask the
  server's administrator, or try `ftps://` / `ftp://` the other way round.
- *7z and RAR archives need 7-Zip*: install it (on Linux the `7zip` or `p7zip` package), then
  choose Extract again. A password-protected archive is left to you.
- *more than the drive has to spare*: free some space; reIDM keeps the space Options keeps free.

### aria2 RPC or Click'n'Load doesn't answer

- `reidm aria2` and `reidm click-n-load` say whether each answers, and why not. *Port 6800 is
  taken* means aria2 itself (or another program) listens there: stop it, or move reIDM's with
  `reidm aria2 on --port 6801` and give programs that address. Port 9666 is fixed by
  Click'n'Load; JDownloader running holds it.
- *Unauthorized*: the program has an old secret. `reidm aria2` prints the current one.
- AriaNg in a browser tab gets nothing: turn on *Let web pages use aria2 RPC*.
- Click'n'Load links don't appear: they wait in *Links from the browser*, which opens in reIDM's
  window — is the window open?

## Downloads

**"The file changed on the server since this download began".** The server now has a different
file at that address (a new version, a different size). reIDM stopped instead of joining the two.
Choose **Restart** (right-click) to fetch the new one from the start. If you know that the file is
the same and only comes from another of the site's servers, **Same file: check and carry on** in that
menu compares pieces of both and goes on from where it was.

**"The link has expired", or "the file is not at this address any more".** Signed links often last
minutes or hours. Use **Refresh download address…** and either paste a fresh
link or click the download link in the browser again; reIDM continues where it stopped.

**The browser can download it, but "the site refuses this link (HTTP 403)".** The site wants
something the browser sends: cookies, a referrer, or a particular user agent. Downloads handed over by the
extension carry all three; a pasted link has only the user agent. From the command line, pass `--cookie` and `--referer` to `reidm get`, or add the link
through the browser (right-click › *Download with reIDM*).

**reIDM can't connect, although the browser can.** The message says what it met; the service's log has
the rest.

| It says | What to do |
|---|---|
| *… could not be found* | the name in the address is wrong, or the computer is offline |
| *this computer does not let reIDM connect* | a firewall or security program blocks it: allow `reidm` (`reidm.exe`) there. That is the service, not the window |
| *the proxy … does not answer* | the proxy set in Options › Network isn't running |
| *the certificate of … was issued by somebody this computer doesn't know* | something between you and the site opens the connection: a security program or a company's network. reIDM trusts what the system trusts, so its certificate has to be installed there, not only in a browser; quit reIDM completely and start it again afterwards. If you know of no such thing, don't download from there |
| *the certificate of … has expired*, *… is another site's* | the site's own mistake, or a sign-in page of the network you are on: open the site in the browser |
| *… does not take the connection*, *… does not answer* | the site is down, or a VPN, a proxy or a security program is in the way |

**A YouTube download fails.** Its error is yt-dlp's own, in the list's tooltip and in
Properties:

| It says | What to do |
|---|---|
| *Requested format is not available* | that format isn't offered any more; pick another quality. The list's choices fall back to the nearest quality by themselves, so this comes from a hand-written `reidm add --video` format |
| *CERTIFICATE_VERIFY_FAILED* (a video) | the same as the certificate above, met by yt-dlp. reIDM has already tried again with the certificates of this computer |
| *Sign in to confirm you're not a bot* | open the video in the browser while signed in to YouTube and start it from there: your cookies go with it |
| *…need ffmpeg to be joined* | install ffmpeg (`sudo apt install ffmpeg`, `brew install ffmpeg`), or pick a format with sound (360p and below usually have it). On Windows reIDM fetches ffmpeg itself |
| *could not get yt-dlp* | reIDM couldn't reach GitHub to fetch it. Check the connection, or install yt-dlp yourself and put it on the `PATH`. After a failure reIDM waits two minutes before trying again, so a queue of videos doesn't each wait on the same failed connection |
| *Video unavailable*, *Private video* | the video can't be watched from your account or country, so it can't be downloaded either |

When YouTube changes something, yt-dlp usually follows within days. reIDM checks for a newer
yt-dlp once a day (an hour after a check that failed). To have it look now: Options › Downloads › *Videos* › **Update now**,
or `reidm tools --update`. Both show the versions, and why a fetch failed. If the newest release doesn't know
the change yet, the nightly build often does: turn on Options › Advanced › *Use yt-dlp's nightly builds* (or
`reidm options ytdlp_nightly on`) and update again. Turned off, the release comes back.

A long video download can outlive the addresses YouTube gave for it (they expire after about six
hours), or lose its connection partway. reIDM then runs yt-dlp again by itself: it reads the
video's page afresh for new addresses and carries on from the pieces it has. It keeps doing so as
long as each run gets further than the last; a video refused from the start fails at once with
yt-dlp's reason.

**A torrent fails with *a file this torrent would create already exists*.** reIDM never writes
over a file it didn't create. That happens only if something else put a file there in the moment
between reIDM choosing the place and the torrent starting: move it away and resume.

**A torrent fails with *this torrent is already in the list*.** The same torrent was added twice
under different addresses (a magnet link and a `.torrent` from another site, say). Keep one; two
would share one set of files, and removing either with its files would delete the other's.

**A magnet link says *Asking peers for the torrent…* and then fails after 30 minutes.** A magnet
carries only the torrent's ID: another peer has to describe it (its files and sizes) before reIDM
can download it, and a quiet swarm can take minutes to answer. If none does, nobody may be sharing
that torrent any more — no client can download it then — or torrent traffic is being blocked (a
firewall, a VPN, or a "public" Wi-Fi network). *Resume* starts looking again; check that DHT is on
(Options › Advanced) and that reIDM is allowed through the firewall. A `.torrent` file, or an
address that serves one, needs no peer for this step.

**A torrent stays at *Looking for peers*.** No one is sharing it right now, or none can be
reached: a magnet link needs the DHT (Options › Advanced), and a firewall may be blocking
reIDM — allow it when Windows asks. An old torrent may simply have no seeders left.

**A torrent downloads, but uploads little.** Others can't connect to you: allow reIDM through the
firewall, and check that the listening port (Options › Advanced) is forwarded by your router —
reIDM asks routers that support it (UPnP).

**A download says *Waiting for disk space* ("not enough space on …").** Carrying on would have left
that drive with less free space than reIDM keeps (200 MiB; Options › Advanced › *Pause downloads when
the disk has less free than*). Nothing
it downloaded is lost. Free some space — or choose another download or temporary folder — and it
carries on by itself within half a minute; *Resume* checks at once. Pausing it means it waits for
you instead. When you chose a temporary folder on another drive than the download folder, the
download folder's drive needs room for the whole file too, which is copied there at the end.

**"checksum mismatch: expected …, got …".** The file downloaded is not the one the checksum
describes. It is kept where it was saved. Check that the expected value is the right one (the
page's checksum for *this* file, and the right kind — SHA-256 is not MD5): *Resume* checks the
file again. If the value is right, the file was damaged or replaced on the way: *Restart*
downloads it again.

**Downloads fail since a proxy was set.** Options › Network: check the server, port and kind
(an HTTP proxy is not a SOCKS5 one), and the user name and password. Hosts in the bypass list are
reached directly. Videos use the same proxy unless *Videos use the proxy* (Options › Advanced) is off;
torrents only through a SOCKS5 proxy, and only when asked (from the next start of the torrent engine).
*Use the computer's proxy settings* follows the setting of Windows, and without one the `HTTPS_PROXY`, `HTTP_PROXY`
and `ALL_PROXY` environment variables; on macOS and Linux those variables come first. Either as it was when reIDM's
service started. *The proxy … of the HTTPS_PROXY environment variable does not answer* means that some program set that
variable and its proxy isn't running: start it, remove the variable and restart reIDM, or choose *No proxy*. With *Only for*
filled in, just those sites go through the proxy: a site's files may come from a server of another
name, which then has to be in the list too.

**The browser reaches a site through a proxy script (PAC), and reIDM doesn't.** A proxy script is a
small program (`http://…/proxy.pac`, *Use setup script*, *Automatic proxy configuration*) that names a proxy
for each site.

- **Windows:** a script set in *Settings › Network & Internet › Proxy* is followed, by videos too (from 0.34), but not by torrents. One the computer finds by itself (*Automatically detect settings*) is not: enter its
  address there under *Use setup script*, or do as below. The service's log says which script it follows.
- **macOS** (from 0.34): one set in *System Settings › Network › … › Proxies › Automatic proxy configuration* is
  followed in the same way. *Auto proxy discovery* is not.
- **Linux:** nothing on the system runs the script for reIDM, and reIDM doesn't run it itself. The desktop's proxy settings aren't read at all, only the environment variables above.

What to do: open the script's address in the browser, look for `PROXY name:port` (or `SOCKS name:port`) in
it, and enter that in Options › Network › *Use this proxy*. If the script uses it for some sites only,
list them under *Only for*. Where it is a company's, its help desk knows the proxy's name.

**The computer still goes to sleep during a download.** *Keep the computer awake while downloading*
(Options › General) is on by default. On Linux it needs `systemd-inhibit` (systemd's logind); without it the
service's log says *cannot keep the computer awake*. A laptop told to sleep (its lid closed, the
power button) still sleeps: only automatic sleep is held off. While only seeding, reIDM lets the
computer sleep unless *Keep the computer awake while sharing too* (Options › Advanced) is on.

**The computer slept or shut down after downloading.** Someone chose it under *When done*, in the
Downloads menu or the icon's (or with `reidm when-done`). It waits a minute after the last download, cancellable from the
window or with `reidm when-done none`, and is forgotten when reIDM stops. If it did *not* happen,
the status banner says why the system refused (on Linux, logind's permission for the session).

**Resume capability: No.** The server doesn't serve byte ranges. The download uses one connection,
and stopping it means starting again. Nothing in reIDM can change that. Some servers promise ranges
and then don't give them: reIDM notices and fetches the file over one connection. If a server stops
giving them part way (*the server now sends this file only whole*), what is here is kept: try again
later, or restart the download.

**It's slower than expected.**

- Is a speed limit on? The status bar shows it; so does the download's Properties (its own limit).
- Some servers allow only one or two connections per client; reIDM detects refusals and
  carries on with fewer — *Downloading (2)* in the status column says how many are working.
- More connections (Options) help on servers that limit each connection's speed, not on a slow
  line.

**Downloads stay *Queued*.** No more than *Downloads at the same time* (Options) run at once; the
rest wait. Raise it, or stop something.

**Files ending in `.reidm` in the download folder.** Downloads begun before reIDM 0.6, which
carry on where they started; newer ones wait in the temporary folder (Options › Advanced) and
appear in the download folder only when complete. One that belongs to no download in the list is safe
to delete.

**A hidden folder `.reidm-parts` in the download folder.** Unfinished downloads for a drive other
than the system's wait there, on the drive they are for. It goes with the last of them. If a
download says that its data *isn't there: connect the drive it is on*, do that and press *Resume*;
if the folder was deleted, *Restart from the beginning* fetches the file again.

**The status says *File missing*.** The finished file was moved, renamed or deleted; *Download again*, in its
right-click menu, fetches it once more. If it went within a minute of finishing and you didn't touch it, a
security program probably removed it: look in *Windows Security › Protection history*, or in your antivirus,
first. A file whose folder is gone too is not reported: its drive may only be unplugged.

**"reIDM may not write there".** On Windows, *Controlled folder access* stops programs it doesn't know from
writing to Documents, Pictures and the like. Allow `reidm.exe` in *Windows Security › Virus & threat
protection › Ransomware protection › Allow an app through Controlled folder access*, or choose another
folder. Then press *Resume*: what was downloaded is kept.

**A finished file isn't where I expected.** reIDM files downloads by type — `Video`,
`Compressed`, `Programs`… under the download folder. Right-click › *Open containing folder* shows where one
went; Options › Folders sets each type's folder, or turns sorting off.

**A finished download reports *already downloaded* when added again.** reIDM recognises the
address. Delete the file (or remove the download with *delete the file*) to download it again,
or use **Restart**.

## The service

**Commands say "cannot reach the daemon".** The service isn't running. Start the window, or
`reidm daemon`.

**The service exits at once.** It says why:

- *reIDM's service is already running for …*: use that one, or stop it first.
- *cannot serve reIDM's API on 127.0.0.1:61002: another program is using that port*: find it
  (`ss -ltnp | grep 61002`, `lsof -i :61002`, or on Windows `netstat -ano | findstr 61002`) and close
  it.

**After updating, the window says "the service answered 405", or that an older reIDM service is
running.** A background service from the previous reIDM is still running (closing the window does
not stop it): the new window cannot use its API. Quit it — Activity Monitor › `reidm` › Quit, or
`pkill -x reidm` — and open reIDM again; its downloads carry on from the list on disk. Version
0.7.1-rc2 and later replace it by themselves.

**The list came back older, or empty, with a warning about `downloads.json`.** reIDM keeps the
previous copy of the list as `downloads.json.bak`. If the list is damaged when the service starts
(a disk error, an edit by hand), the damaged file is kept as `downloads.json.corrupt-<time>` and
the backup is used; with no usable backup, the service starts with an empty list and says so. The
files already downloaded are untouched either way. `settings.json` is handled the same way.

**The service won't start: "cannot read downloads.json".** The file is there but can't be read —
usually because it belongs to another user, after reIDM was run with `sudo`. reIDM won't start
with an empty list and save it over yours. Give the file back to your user (`sudo chown "$USER"
<data folder>/downloads.json`) and start again.

**A download failed with "the disk is full".** Free some space and resume it: what it had
downloaded is kept. On Linux, reIDM reserves a download's full size when it starts, so a disk
that is too small says so straight away rather than part way through.

**A finished download is called `name (1).ext`.** Something else was saved under its name while
it downloaded — often the browser's own copy. reIDM doesn't replace a file it did not create
unless you [tell it to](USER_GUIDE.md#a-file-of-that-name-is-there-already), so both are kept.

**The window says it can't reach the service, but it's running.** The window authenticates with
the token in the data folder's `api-token`, written when the service starts. If the service runs
as a different user, or with a different data folder (`REIDM_DATA_DIR`, or `XDG_DATA_HOME` on Linux), the window can't
read it. Run both as the same user, with the same environment.

## Installing

**Windows: "Windows protected your PC".** The installer isn't code-signed yet. Choose *More info*
› *Run anyway*. See [PACKAGING.md](PACKAGING.md).

**Windows: "DeleteFile failed; code 5" while installing, or "reIDM is still running, and
Setup can't stop it".** Setup couldn't replace a reIDM program that was running. Setup stops
reIDM itself (from 0.4.1), but not one started as administrator (for example from an elevated
terminal or a remote session): end `reidm.exe` and `reidm-gui.exe` in Task Manager's *Details*
tab, or restart Windows, and run Setup again.

**macOS: "reIDM is damaged and can't be opened" or "can't be opened because Apple cannot check
it".** Builds are not notarized unless the project's Developer ID is configured. Try to open reIDM
once, then go to *System Settings › Privacy & Security*, scroll down to the line about reIDM and
choose **Open Anyway**. On macOS 14 and earlier, right-click the app › **Open** › **Open** does too.
If macOS still refuses:

```sh
xattr -dr com.apple.quarantine /Applications/reIDM.app
```

**Windows or macOS: the window freezes, stays black or closes by itself.** Usually the graphics driver.
reIDM draws with OpenGL; when that fails, or the window ended within ten seconds of opening, the next start
draws with Direct3D (on a Mac Metal), and on Windows after that with the processor alone. If yours only draws wrong,
choose another under Options › Advanced › *Draw the window with*, or start it once with
`reidm-gui --renderer direct3d` (`metal`, `software`). Updating the graphics driver helps too. Downloads go on in
any case: the service has no window.

**Linux: the window doesn't start.** Run `reidm-gui` from a terminal to see why — usually a
missing graphics library (`libxkbcommon0`, `libgl1`, `libwayland-client0`); the `.deb`
installs them.

## Getting more detail

- **The service's log.** The service keeps one in its data folder as `reidm.log` (next to
  `downloads.json`; [where](USER_GUIDE.md#where-reidm-keeps-things)), also when it was started by
  the window and has no terminal. When it reaches 5 MB it becomes `reidm.log.1` and a new one
  starts, so it never takes more than about 10 MB. Attach it to a hang or a failed-download
  report. For more detail, stop reIDM and run it in a terminal:

  ```sh
  RUST_LOG=reidm=debug,reidm_core=debug reidm daemon
  ```

  (PowerShell: `$env:RUST_LOG="reidm=debug,reidm_core=debug"; reidm daemon`.)
- **The extension's log.** On the extensions page, click *service worker* on reIDM's card. The
  console shows each decision, and `reidm.status()` and `await reidm.ping()` report the
  connection.
- **The list itself.** `downloads.json` in the data folder ([where](USER_GUIDE.md#where-reidm-keeps-things)).
  Stop reIDM before editing it.

When reporting a problem, include your system, browser and version, reIDM's version
(`reidm --version`), what you did, and the relevant log lines — with any addresses or cookies
removed.
