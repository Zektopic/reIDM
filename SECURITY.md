# Security Policy

## Supported Versions

| Version | Supported |
|---|---|
| 0.8.x | Yes |
| < 0.8 | No |

## Reporting a Vulnerability

If you discover a security vulnerability in **reIDM**, please report it privately rather than opening a public issue:

1. **GitHub Security Advisories (preferred):** [Open a private advisory](https://github.com/Zektopic/reIDM/security/advisories/new) on `Zektopic/reIDM`.
2. Include as much detail as possible: affected component (`reidm`, `reidm-core`, `reidm-host`, `reidm-gui`, or `extension/`), reproduction steps, proof of concept, and potential impact.

We will acknowledge reports promptly, investigate, and coordinate a fix before public disclosure.

## Security Architecture

reIDM's local threat model and trust boundaries are documented in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#security-model). Key principles:

- The local HTTP API listens on `127.0.0.1` only and enforces `Host` and `Origin` checks against DNS rebinding and cross-origin web requests.
- `/api/*` endpoints require a per-run random `X-Reidm-Token` written with owner-only (`0600`) permissions and verified in constant time.
- Server-supplied filenames and torrent file paths are sanitized to prevent path traversal and BiDi filename spoofing.
- Helper binaries fetched on demand (`yt-dlp`, `Deno`, `ffmpeg`) are verified against their published SHA-256 checksums before use.
