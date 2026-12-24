# Security Policy

## Supported Versions

| Version | Supported |
|---|---|
| The latest release | Yes |
| Older releases | No: update to the latest |

## Reporting a Vulnerability

If you discover a security vulnerability in **reIDM**, please report it privately rather than opening a public issue:

1. **GitHub Security Advisories (preferred):** [Open a private advisory](https://github.com/Zektopic/reIDM/security/advisories/new) on `Zektopic/reIDM`.
2. Include as much detail as possible: affected component (`reidm`, `reidm-core`, `reidm-host`, `reidm-gui`, or `extension/`), reproduction steps, proof of concept, and potential impact.

We will acknowledge reports promptly, investigate, and coordinate a fix before public disclosure.

## Security Architecture

reIDM's local threat model and trust boundaries are documented in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#security-model). Key principles:

- The local HTTP API listens on `127.0.0.1` only and enforces `Host` and `Origin` checks against DNS rebinding and cross-origin web requests.
- Remote control, aria2 RPC and Click'n'Load are off by default. Remote control, when turned on, answers only devices on the local network, behind a password stored as a salted PBKDF2 hash.
- `/api/*` endpoints require a per-run random `X-Reidm-Token` written with owner-only (`0600`) permissions and verified in constant time. The web view gets it with a code from `reidm ui` that works once, for two minutes.
- Server-supplied filenames and torrent file paths are sanitized to prevent path traversal and BiDi filename spoofing.
- The program run after each download is off by default, named by its full path and started without a shell, with the file as one argument. It is set in the window or with the API's token only: not through remote control, an extension, aria2 RPC or a restored backup.
- Helper binaries fetched on demand (`yt-dlp`, `Deno`, `ffmpeg`, `gallery-dl`) are verified against their published SHA-256 checksums before use.
- yt-dlp is always started with `--ignore-config`, so that it reads no settings but reIDM's own.
- A new version of reIDM is fetched only when the user asks, over HTTPS from this repository's releases, checked against the SHA-256 GitHub gives for the file, and opened only when they ask again. The installers aren't signed: the digest guards against a file changed on its way, not against somebody who can publish releases here.
