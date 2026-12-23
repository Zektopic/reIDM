# reIDM for AI agents (MCP)

AI agents — Claude, Cursor, VS Code, Windsurf and others that speak the **Model Context Protocol**
(MCP) — can use reIDM: download a file, a video or a magnet link for you, follow it, wait until it
is done and tell you where the file is. It goes through `reidm mcp`, a small server the agent
starts itself and talks to over its standard input and output.

`reidm mcp` uses reIDM's local API exactly as the `reidm` command line does, with the token any
program you run can read. It starts reIDM's service if it isn't running. **Nothing an agent does
deletes a finished file**: *remove* takes downloads off the list, and deletes only what an unfinished
one has so far.

## Add reIDM to your agent

The command is `reidm mcp`; give its full path where `reidm` isn't on the `PATH` (on Windows,
`C:\Users\<you>\AppData\Local\Programs\reIDM\reidm.exe`; on macOS,
`/Applications/reIDM.app/Contents/MacOS/reidm`; the `.deb` puts it in `/usr/bin`).

Claude Code:

```sh
claude mcp add reidm -- reidm mcp
```

Claude Desktop, Cursor, VS Code and others, in their MCP settings file:

```json
{
  "mcpServers": {
    "reidm": { "command": "reidm", "args": ["mcp"] }
  }
}
```

Then ask, for example: *"Download the latest Debian netinst ISO with reIDM and tell me when it's
done"*, or *"What is reIDM downloading right now?"*

## Tools

| Tool | What it does |
|---|---|
| `add_download` | Downloads links: files (over many connections), video pages (YouTube, Vimeo and the sites yt-dlp knows) and magnet or `.torrent` links. Optional `folder`, `filename` (one link), `later` (Download Later), `queue` (one of the user's queues, by name), `quality` (`best`, `audio` for MP3, or a height such as `720`; without it, a link to a video's page still gives the video, in the quality set in Options), `referer`. Answers each link's download number |
| `add_gallery` | Downloads every image of a gallery, album or profile page through gallery-dl into `Images/<site>/<gallery>/`; `list` only lists the files (numbered from 0), `indices` picks some, `later` |
| `add_model` | Downloads an AI model from Hugging Face by name or link: one GGUF quantization or the weights in one format, every file checked against its SHA-256; `include` for other files, `lm_studio` for LM Studio's folder. Gated models use the `HF_TOKEN` in the agent's environment for `reidm mcp` |
| `list_downloads` | The list, newest first: `status` (`all`, `active`, `unfinished`, `finished`, `failed`, `paused`, `queued`), `search`, `limit` (20) |
| `get_download` | One download: state, progress, speed, time left, file path |
| `wait_for_download` | Waits until one finishes, fails or is paused — up to `timeout_seconds` (600, at most 1800) |
| `pause_downloads`, `resume_downloads` | By `ids`, or `all` |
| `remove_downloads` | Takes `ids` off the list; finished files are kept, what an unfinished one has so far is deleted |
| `set_speed_limit` | `"2M"`, `"500K"` per second, or `"off"` |
| `get_status` | Version, counts, total speed, the speed limit, free space |
| `show_reidm` | Brings reIDM's window to the front, opening it if needed |

To let `add_model` fetch gated models, give the server the token in its environment:
`claude mcp add reidm -e HF_TOKEN=hf_… -- reidm mcp`.

Each answer is a short line an agent can repeat to you, with the same facts as structured data
(`structuredContent`). A link reIDM can't download comes back as a tool error saying why.

## Notes

- The protocol versions answered are 2025-06-18, 2025-03-26 and 2024-11-05.
- Speeds are worked out from progress between two looks, so the first look at a download has
  none yet.
- Logging goes to standard error; standard output carries only the protocol.
