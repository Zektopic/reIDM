# Common questions

Short answers, with a link to the full one. If something isn't working, start with
[Troubleshooting](TROUBLESHOOTING.md).

- [Before you install](#before-you-install)
- [The browser](#the-browser)
- [Downloads](#downloads)
- [Videos](#videos)
- [Torrents](#torrents)
- [Privacy and safety](#privacy-and-safety)
- [Looking after reIDM](#looking-after-reidm)

## Before you install

### Does it cost anything?

No. reIDM is free and open source under the MIT license. There is no paid version, no trial, no
account and no advertising.

### Why does Windows or macOS warn me about it?

Because the programs aren't signed. Signing needs a certificate that is paid for each year. The warning says
that the maker is unknown, not that something was found.

- **Windows:** *More info* › *Run anyway*.
- **macOS:** *System Settings › Privacy & Security* › **Open Anyway**, after trying to open it once.

Get reIDM only from its [Releases page](https://github.com/Zektopic/reIDM/releases). If you would rather
not trust a ready-made program, [build it yourself](BUILDING.md).

### Which systems does it run on?

Windows 10 and 11 (x64), macOS 11 and later (Intel and Apple silicon), and Linux on x64: a `.deb` for Debian and
Ubuntu, an `.rpm` for Fedora and openSUSE, and a plain archive for the rest (glibc 2.35 or newer). On Linux on ARM you
build it yourself or [use Docker](SERVER.md#in-docker). There is no window for Windows 7 and 8; see
[Building](BUILDING.md#windows-7-and-8-experimental).

### Is there an app for phones?

No. You can [control reIDM from a phone](SERVER.md#remote-control) on the same network, from its browser.
The files are saved on the computer, not on the phone.

## The browser

### Why do I have to load the extension by hand?

It isn't in the browsers' stores yet. Loading it from a folder is the browsers' own way of using an
extension from outside a store. You do it once per browser; after that, reIDM keeps the folder up to date.

### I can't find the extension's folder

It is in a hidden folder on every system. In reIDM, open **Help › Browser integration** and choose
**Copy the path**. In the browser's folder window, paste it:

- **Windows:** into the *Folder* box, then *Select Folder*;
- **macOS:** press Cmd+Shift+G first;
- **Linux:** press Ctrl+L first.

### My browser on Ubuntu can't open that folder

Browsers installed as Snap packages can't read hidden folders. Unzip `reidm-extension-<version>.zip` from
the [Releases page](https://github.com/Zektopic/reIDM/releases/latest) into an ordinary folder, such as
`~/reidm-extension`, and load that one. reIDM doesn't update that copy: unzip the new one after an update.
Such a browser usually can't start reIDM either, so turn on *Start reIDM when you sign in* in
Options › General.

### Firefox forgets the extension every time

Firefox keeps an extension only when Mozilla has signed it. Load it again after each start, or see
[how to keep it](BROWSER_INTEGRATION.md#install).

### How do I let the browser keep a download?

- One link: hold **Alt** while you click it.
- One site: click reIDM's icon in the browser › **Never on** *the site*, or **Pause here until the browser
  closes**.
- Everything: turn off **Take over browser downloads** there.

### Can reIDM take only some file types?

Yes. In the extension's Options › Advanced, turn off *Every download, whatever its type* and edit the list
of file types.

### Can it stop asking before each download?

Yes. Tick *Don't ask again* in the dialog, or turn off *Ask before each download* in the extension's
Options. Programs that a page starts by itself always ask.

### Does it work in private windows?

Only if you allow it twice: *Allow in incognito* on the browser's page about the extension, and *Also in
incognito windows* in the extension's Options. reIDM keeps a list of what it downloaded, private
window or not.

### A download stayed in the browser. Why?

Click reIDM's icon in the browser. *Just now* gives the reason for each one.
[What each reason means](TROUBLESHOOTING.md#browser-integration).

## Downloads

### Can I close the window?

Yes. A service in the background does the downloading. To stop everything, choose **File › Quit reIDM
completely**.

### What happens when the computer restarts?

Downloads carry on by themselves from where they were, a few seconds after you sign in; at most the last
few seconds are fetched again. What you paused stays paused, and a queue with its own hours keeps to them.
*Carry on with downloads when reIDM starts*, in Options › Advanced, turns this off; they are then listed as
paused, for **Downloads › Resume all**.

### What do I lose when I remove a download?

A finished file stays where it is, unless you choose *Remove and delete the file*; then it goes to the
Trash. What an unfinished download has so far is deleted in either case, and reIDM asks first. To keep it
for later, press **Pause** instead.

### Why isn't it faster?

More connections help when a server limits the speed of each one. They can't make your line faster, and
some servers allow only one or two. *Downloading (2)* in the list says how many are working. Check that
the speed limiter is off: the bottom of the window shows it.

### The link expired. Do I have to start again?

No. Right-click the download › **Refresh download address…**, then paste the new link, or click the link
in the browser again. [More](USER_GUIDE.md#expired-links-refreshing-the-address).

### How do I download at night?

Add downloads with **Download later**. Then choose **Scheduler**, and tick *Start and stop it on a
schedule*. The computer has to be awake at that time.
[Queues and schedules](USER_GUIDE.md#the-queue-and-the-scheduler).

### Where did my file go?

Into a folder for its type, inside your Downloads folder: `Video`, `Music`, `Documents` and so on.
Right-click it › **Open containing folder**. Options › Folders changes the folders or turns this off.

### Why is the file called `name (1).zip`?

There was already a `name.zip` that reIDM didn't make. It doesn't replace such a file unless you say so:
see [a file of that name is there already](USER_GUIDE.md#a-file-of-that-name-is-there-already).

### The site needs a name and password

If you sign in on a web page, sign in with the browser and start the download there: reIDM gets your
sign-in for that site. If the browser itself asks for a name and password (a NAS, a course's server), save
them once in **Options › Network › Site logins**, or with [`reidm sign-in`](CLI.md#sign-in). They go to that
site only, and are never shown again.

### Can I check that the file is right?

Yes. Before: *Add URL › More options › Expected checksum*. After: right-click › **Properties…** ›
**Verify**.

## Videos

### I pasted a video's address and got a small web page

reIDM knows a video's page on the big sites by its address (YouTube, Vimeo, TikTok, Instagram, Facebook, X
and a few more) and downloads the video. Any other address is saved as it is, which may be a page. Use the
**Download with reIDM** button over the video in the browser, or in a terminal `reidm add --video ADDRESS`.

### Which sites work?

YouTube, and the [sites yt-dlp supports](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md).
On other sites, the button over a video lists the video and audio its page loads, and *Best* asks yt-dlp to
look at the page. Netflix, Spotify and others that
protect their video against copying don't work, in reIDM or any other tool.

### Why does the first video take so long?

reIDM first fetches yt-dlp, the program that reads YouTube, and what that needs: 60 to 80 MB, and on
Windows 90 MB more for ffmpeg. It does this once.

### It says ffmpeg is needed

YouTube keeps picture and sound apart above 360p, and ffmpeg joins them. On Windows, reIDM fetches it. On
macOS: `brew install ffmpeg`. On Debian and Ubuntu: `sudo apt install ffmpeg`.

### Videos worked yesterday and now fail

YouTube changes often, and yt-dlp follows, usually within days. reIDM looks for a new yt-dlp once a day; to
have it look now: Options › Downloads › *Videos* › **Update now**, where the versions are too. If that doesn't
help, Options › Advanced › *Use yt-dlp's nightly builds* gets the fix sooner.
[What the errors mean](TROUBLESHOOTING.md#downloads).

## Torrents

### Does reIDM keep sharing after the download?

Yes, until it has sent as much as the file's own size. Options › Torrents changes that, down to not at
all. Right-click › **Stop seeding** stops one.

### Can other people see that I download a torrent?

Yes. Everyone who shares it can see your IP address. That is how torrents work, in any program. reIDM can
send torrents through a SOCKS5 proxy: Options › Network, then *Torrents use the proxy* in Advanced.

## Privacy and safety

### What does reIDM send about me?

Nothing to its makers. It asks GitHub for a new version when you open it, and otherwise contacts only
what your downloads need. [The full list](PRIVACY.md).

### Why does the extension need access to all sites?

A download can come from any site, and most need your sign-in for it. It reads the cookies of one address,
when you download from it, and gives them to reIDM on your computer.
[Every permission explained](BROWSER_INTEGRATION.md#privacy-and-permissions).

### Does it check downloads for viruses?

No. It marks each file as coming from the internet, as browsers do, so Windows and macOS warn you before
a program runs. Your antivirus sees the files as usual.
To have a scanner of your own look at each file, set it as
[the program run after each download](USER_GUIDE.md#a-program-after-each-download).

## Looking after reIDM

### How do I update?

When there is a new version, a bar at the top of reIDM's window says so. **Download** there fetches the
installer and checks it, and a second button opens it; nothing is installed before you press that one. Or get it from the
[releases page](https://github.com/Zektopic/reIDM/releases) yourself and install it over the old one. Your list, settings
and unfinished downloads stay.

- **Windows:** run the new setup.
- **macOS:** choose *File › Quit reIDM completely*, then drag the new app onto Applications and replace
  the old one.
- **Debian, Ubuntu:** `sudo apt install ./reidm_<new version>.deb`.
- **Fedora, openSUSE:** `sudo dnf install` or `sudo zypper install` with the new `.rpm`.
- **The plain Linux archive:** unpack the new one and run its `./install.sh`.
- **Portable:** quit reIDM, then copy the new programs and the `extension` folder over the old ones. Keep
  `portable`, `data` and `Downloads`.

Restart the browser afterwards, to use the new extension.

### How do I move to another computer?

**Tasks › Back up…** on the old one, **Tasks › Restore a backup…** on the new one. Tick *What unfinished
downloads have so far* to carry on with them there. Copy your finished files to the same folders first: a
download whose file is where the list says comes back as finished, the others paused. Then enter your
passwords, tokens and the proxy again; those are never in the file. [What is in it](USER_GUIDE.md#options)
is in the user guide, just above *Options*.

### How do I remove reIDM?

1. Remove the extension in each browser.
2. In reIDM, turn off *Start reIDM when you sign in* (Options › General), then choose *File › Quit reIDM
   completely* and tick *Not until I open it* if it asks.
3. Remove what reIDM registered with your browsers. In a terminal:
   - Windows: `& "$env:LOCALAPPDATA\Programs\reIDM\reidm.exe" uninstall-host` (in PowerShell)
   - macOS: `/Applications/reIDM.app/Contents/MacOS/reidm uninstall-host`
   - Linux: `reidm uninstall-host`
4. Remove the program: *Settings › Apps* on Windows, the app to the Trash on macOS, `sudo apt remove
   reidm` on Debian and Ubuntu.
5. To remove the list, the settings and unfinished downloads too, delete the
   [data folder](USER_GUIDE.md#where-reidm-keeps-things). The files you downloaded are elsewhere, and stay.

### Something is broken. What do I send you?

Open an [issue](https://github.com/Zektopic/reIDM/issues/new/choose). `reidm.log` in the
[data folder](USER_GUIDE.md#where-reidm-keeps-things) helps most; take out addresses you don't want to
share. **Never send** `downloads.json`, `settings.json` or `api-token`: they hold cookies, passwords and
keys.
