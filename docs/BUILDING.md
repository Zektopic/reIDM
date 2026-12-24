# Building and testing

## Prerequisites

- **Rust**, stable (`rustup` recommended). The workspace uses the 2021 edition and builds with
  the current stable toolchain, which is what CI uses.
- **Linux:** the windowing and GL headers the desktop app links against:

  ```sh
  sudo apt install libxkbcommon-dev libwayland-dev libxcb1-dev libx11-dev libgl1-mesa-dev libfontconfig1-dev pkg-config
  ```

- **macOS:** Xcode's command-line tools (`xcode-select --install`).
- **Windows:** the MSVC toolchain (Visual Studio Build Tools with *Desktop development with C++*).

## Build

```sh
git clone https://github.com/Zektopic/reIDM && cd reIDM
cargo build --release
```

| Binary | |
|---|---|
| `target/release/reidm` | the service and command line |
| `target/release/reidm-gui` | the desktop window |
| `target/release/reidm-host` | the native-messaging helper; must sit next to `reidm` |

To try it from the build tree: start `target/release/reidm-gui` (it starts the service), then
load `extension/` in the browser as described in
[BROWSER_INTEGRATION.md](BROWSER_INTEGRATION.md). The service registers the native-messaging
helper from wherever `reidm-host` is, so the extension can start the build you're running. (The
window's *Browser integration* shows no folder for a release build that isn't installed.)

## Tests

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

CI runs both on Linux, Windows and macOS for every pull request and every push to `main`, and on
Linux also the end-to-end suites below that need no other program: the browser extension in a real
Chromium, the API and command line, aria2 and Click'n'Load, remote control, and MCP.

| Suite | Where | What |
|---|---|---|
| unit tests | `src/` of each crate | segment claiming and splitting, the limiter, schedules, batch patterns, URL keys, file names, host manifests, rate parsing |
| `resume` | `crates/reidm-core/tests/resume.rs` | against a local HTTP server: resuming with and without range support, after the part file is lost, zero-byte files, duplicate names and addresses, removal and purge, the concurrency limit, batch adds, the site grabber |
| `engine` | `crates/reidm-core/tests/engine.rs` | a slow connection's range taken over, servers that refuse extra connections, the global and per-download limits, a file that changes on the server (with and without an `ETag`), refreshing an address, the scheduled queue, checked adds and web pages posing as files |
| `media`, `torrent`, `ftp`, `feeds`, `gallery`, `debrid`, `hf` | the same folder | each feature against a stand-in on this computer: a yt-dlp or gallery-dl made of a few lines, a seeder, an FTP server, web answers |
| `listfile`, `compat`, `scale` | the same folder | exporting and importing the whole list; a list saved by an earlier reIDM, carried on; adding thousands of links at once |

Four more need Node and nothing else, or a built service: `tools/check-scripts.mjs` (does every script
parse?) and `tools/check-docs.mjs` (do the guides' links lead somewhere, and do they name every command
and API route?), which CI runs too; `tools/api-test.mjs` (the API and the command line, live) and
`tools/stress-test.mjs` (a large download, long lists, a silent server). `tools/profile-test.mjs`
measures reIDM on imitated slow machines (Linux).

### The programs on Windows and macOS

```sh
cargo build --locked -p reidm -p reidm-host -p reidm-gui
node tools/desktop-test.mjs                  # on Linux: xvfb-run -a node tools/desktop-test.mjs
```

starts the three programs on the system it is run on, with a data folder, home and ports of their own: a
download over several connections, paused, the service killed, resumed; one moved to another folder, a ZIP
extracted, a file replaced, one put into the Trash, a program run after a download, names Windows forbids,
the browsers' helper registered, spoken to as a browser does and taken away again, the window opened for 20
seconds and closed in every way it can be drawn, and a portable copy. `--video` adds a video from a
local page with the real yt-dlp, which it fetches. Every check is made whatever the others say, and a failure
says what was expected and what was found. CI runs it on Windows and macOS; its log, the service's and the
pictures of the window are the run's artifacts `desktop-test-…`. On your own Windows computer it needs
`--this-computer`: there is one registry, so it unregisters an installed reIDM's helper (start that reIDM
again afterwards).

### What the window is drawn with

With OpenGL (`glow`). On Windows and macOS the program also carries `wgpu`, for Direct3D 12 and Metal, which
take over when OpenGL fails (`crates/reidm-gui/src/drawing.rs`). To work on that on Linux, build the window with
`--features vulkan`, which gives it Vulkan as the other way: `reidm-gui --renderer vulkan`, or `software`
(needs Mesa's Vulkan drivers).

### The real-browser tests

Unit tests can't show that Chrome hands a download to the extension, or that the browser keeps
nothing afterwards. `tools/capture-test.mjs` does: it drives a real Chromium over the DevTools
protocol, against a local test site and a real reIDM service in a throw-away data folder, using
trusted mouse events (the extension ignores synthetic clicks).

```sh
cargo build -p reidm -p reidm-host
xvfb-run -a node tools/capture-test.mjs --chrome /path/to/chrome     # or with a display: node tools/…
```

It runs on Linux and Windows (macOS untested). The service it starts uses a throw-away data folder
(`REIDM_DATA_DIR`) but the usual ports, so stop any running reIDM first. On Windows the service
registers its native host in the registry as it starts; the test notes what was there before
and puts it back.

It needs Node 22 or newer (for its built-in `WebSocket`) and nothing else — no npm packages. Any Chromium works; Chrome for
Testing or Playwright's build (`npx playwright install chromium`) is the easy way to get one
whose path is stable. It checks, among other things, that:

- a file link is taken on click and the browser never requests it;
- a download only recognisable from its response headers is taken before the browser saves
  anything — even a 2 KB file, and with *Ask where to save each file* on (`REIDM_PROMPT=1`);
- cookies reach reIDM; form POSTs, Alt+click and links that turn out to be web pages stay with
  the browser;
- with the service stopped, the extension starts it through the native host and still takes the
  download — and without the host, the browser simply downloads it;
- the resource grabber finds links, images, media and script-built addresses, and sends them.

| Option | |
|---|---|
| `--chrome PATH` or `CHROME_PATH` | the browser to drive |
| `--bin DIR` | where the reIDM binaries are (default `target/debug`) |
| `--extension DIR` | the extension to load (default `extension/`) |
| `--site-port`, `--cdp-port` | ports for the test site (18871) and DevTools (9333) |
| `--host-key KEY` | Windows: where checks 7–8 register the test's native host, under `HKCU\Software\KEY\NativeMessagingHosts` (default `Google\Chrome`, which Chrome for Testing also reads) |
| `REIDM_PROMPT=1` | turn on the browser's *Ask where to save each file* |
| `REIDM_ONLY_GRABBER=1` | run only the resource-grabber checks |
| `REIDM_ONLY_SAFETY=1` | run only the checks that somebody always has the file and that other sites don't get the user's cookies or addresses |
| `REIDM_SHOT_CMD`, `REIDM_SHOT_DIR` | a command that takes a screenshot, run at key moments, and where to keep them |
| `KEEP=1` | keep the temporary folder (profile, logs, downloads) for inspection |

It exits non-zero if any check fails.

`tools/browser-extension-test.py` is an earlier Playwright smoke test of reIDM's extension.


### Other download managers' extensions

`tools/other-extensions-test.mjs` loads Prism's, Mister Download Manager's and Awesome
Downloader's real extensions, one browser profile each, registers reIDM's hosts into the profile
with `reidm install-host --dir`, and checks that their downloads reach a throw-away reIDM service
(on port 61702) with their cookies, that a page's links wait to be picked from, and that the
service is started on demand, and Mister's quality menu through a stand-in yt-dlp (29 checks):

```sh
cargo build -p reidm -p reidm-host
xvfb-run -a node tools/other-extensions-test.mjs \
  --prism <folder of prism-chromium.zip from a Prism release> \
  --mister <misterdownloadmanager checkout>/extension \
  --awesome <awesome-downloader checkout>/extension
```

An extension left out is skipped. Use the published Prism build rather than building it: its
build runs that project's own npm scripts. Linux and macOS only.

### aria2 RPC and Click'n'Load

`tools/aria2-cnl-test.mjs` runs a throw-away service (API 61802, aria2 16800, Click'n'Load
19666), drives aria2's JSON-RPC as AriaNg does (WebSocket and HTTP: add with a cookie, the
notifications, pause/unpause/remove/purge, multicall, the GET form), and posts Click'n'Load from a
real page in Chromium (encrypted and plain); 21 checks. `--ariang <folder>` also opens AriaNg's
single-file build (its release's `AllInOne.zip`) against reIDM:

```sh
cargo build -p reidm
xvfb-run -a node tools/aria2-cnl-test.mjs [--ariang <folder with AriaNg's index.html>]
```

### Remote control

`tools/remote-test.mjs` runs a service set up from `REIDM_REMOTE*` (API 61952, remote control
61980) and drives the phone page in Chromium (8 checks): sign-in, a wrong password, a pasted link
downloaded byte for byte, another site's form and `fetch` refused, sign-out.

```sh
cargo build -p reidm
xvfb-run -a node tools/remote-test.mjs
```

The image: `docker build -f packaging/docker/Dockerfile --build-arg CARGO_BUILD_JOBS=2 -t reidm .`

### AI agents (MCP)

`tools/mcp-test.mjs` runs `reidm mcp` as an agent does (14 checks): the handshake and the twelve
tools, the service started by the first call, files added and waited for (byte for byte), lists,
pause and resume of a slow download, the speed limit, the status, remove keeping the file, and
nothing but protocol on stdout. `--sdk <dir>` also connects with the official MCP client from a
folder where `@modelcontextprotocol/sdk` is installed:

```sh
cargo build -p reidm
node tools/mcp-test.mjs [--sdk <dir>]
```
## Cross-compiling for Windows from Linux

Useful for checking that Windows-only code compiles:

```sh
sudo apt install gcc-mingw-w64-x86-64
rustup target add x86_64-pc-windows-gnu
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo build --release --target x86_64-pc-windows-gnu
```

Release builds for Windows are made with MSVC on Windows (below).


## Windows 7 and 8 (experimental)

Rust's standard target needs Windows 10; Windows 7 and 8 are reached through the tier-3 target
`x86_64-win7-windows-msvc`, with nightly Rust and a rebuilt standard library — on Windows, with
the MSVC build tools:

```sh
rustup toolchain install nightly --profile minimal -c rust-src
cargo +nightly build --release -p reidm -Zbuild-std=std,panic_abort --target x86_64-win7-windows-msvc
```

`RUSTFLAGS="--cfg windows_raw_dylib -C target-feature=+crt-static"` is needed too: the `windows` crates
ship import libraries only for the standard target names, and the variable replaces
`.cargo/config.toml`, which puts Microsoft's C runtime into the programs (a fresh Windows has none). `.github/workflows/win7.yml` does this on GitHub's Windows runners
(run it from the Actions tab) and keeps the programs as an artifact. **What builds:** the service
and command line (`reidm.exe`) — on Windows 7, use them with the web view (`reidm ui`) or the
phone page. **What doesn't yet:** the window — `glutin`, its OpenGL layer, doesn't compile for the
target. It is not part of a release: nobody tests the result on
Windows 7, which also lacks the TLS versions and root certificates many sites now need — a
Windows 7 machine should have its updates through 2020 at least.

## Packaging

Each installer is built by one command; [PACKAGING.md](PACKAGING.md) covers what's inside them
and code signing.

| | Command | Needs |
|---|---|---|
| Windows `reIDM-setup-<v>.exe` | `iscc /DAppVersion=<v> packaging\windows\reidm.iss` | [Inno Setup 6](https://jrsoftware.org/isinfo.php); a release build |
| macOS `reIDM-<v>-universal.dmg` | `packaging/macos/make-dmg.sh <v> reidm reidm-host reidm-gui out.dmg` | universal binaries (`lipo` of the x86_64 and arm64 builds) |
| Debian `reidm_<v>-1_amd64.deb` | `cargo deb -p reidm --no-build` | `cargo install cargo-deb`; a release build |
| Fedora, openSUSE `reidm-<v>-1.x86_64.rpm` | `cargo generate-rpm -p crates/reidm --auto-req builtin` | `cargo install cargo-generate-rpm`; a release build |
| `reidm-<v>-linux-x64.tar.gz` | `packaging/linux/make-archive.sh <v> target/release dist` | a release build |
| `reidm-extension-<v>.zip` | `cd extension && zip -r -X ../reidm-extension-<v>.zip .` | |

The icon set — `packaging/icon/*` and `extension/icons/*` — is generated, not drawn by hand:

```sh
python3 -I tools/make_icon.py
```

It uses only the Python standard library.

## Releases

Pushing a tag `v<version>` runs `.github/workflows/release.yml`: it tests and builds on all three
systems, makes the files listed in [PACKAGING.md](PACKAGING.md#what-a-release-contains), and publishes
a GitHub release with them. Before tagging:

1. set the version in the workspace `Cargo.toml` and run `cargo update --workspace` so
   `Cargo.lock` follows;
2. bump `version` in `extension/manifest.json` if the extension changed;
3. add the release to `CHANGELOG.md`, and a `<release>` to
   `packaging/linux/in.zektopic.reidm.metainfo.xml`.

