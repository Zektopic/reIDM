# Notice

reIDM is an independent project, made by **Zektopic**.

It is licensed under the MIT license (see [LICENSE](LICENSE)). Use it only for content you are
entitled to download.

reIDM can answer the browser extensions of Prism, Mister Download Manager and Awesome Downloader
in place of their apps. It does so by implementing the messages those extensions send — Prism's
documented protocol, and the formats the other two use — in its own code; it contains and ships
no code of those projects, and none of their extensions. Their names belong to their authors and
are used only to say which extension is meant.

reIDM can also answer aria2's JSON-RPC and Click'n'Load, written from aria2's manual and the
Click'n'Load form posts; it contains no code of aria2, JDownloader or Mister Download Manager.

For videos and image galleries reIDM runs yt-dlp, Deno, ffmpeg and gallery-dl as separate programs,
which it fetches when first needed (ffmpeg on Windows only); it contains none of their code. For 7z
and RAR archives it runs 7-Zip, where that is installed.
