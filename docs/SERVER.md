# reIDM on a server, and remote control

reIDM's service runs without its window: on a home server, a NAS, a Raspberry Pi, or in Docker.
Its **remote control** lets a phone or another computer on the same network add downloads and
watch, pause, resume or remove them from a browser — and the same works on a desktop, for
sending a link from the sofa to the PC.

## Remote control

**Off by default.** Turn it on in reIDM's window — Help › Browser integration sets the password,
Options › Advanced › *Remote control from the local network* turns it on — or from a terminal:

```sh
reidm remote password      # asks for it (or reads REIDM_REMOTE_PASSWORD)
reidm remote on            # port 61080; --port to choose another
reidm remote               # the addresses to open on a phone
```

Then open the address it shows (`http://192.168.1.20:61080/`) on the phone, sign in, and use the
page: paste a link (web, FTP or magnet) to download it now or later, and pause, resume or remove
downloads. Add it to the phone's home screen to keep it at hand.

**What it is safe for.**

- It answers **devices on the local network only**: private addresses (`192.168.x.x`, `10.x.x.x`,
  `172.16–31.x.x`), link-local ones, and Tailscale's (`100.64–127.x.x`). A request from anywhere
  else is refused, whatever port forwarding a router does. Don't forward the port to the internet
  anyway: it is plain HTTP.
- The check sees only the last hop. Behind a reverse proxy or a tunnel on the same machine, every
  visitor looks local; in Docker Desktop and rootless Docker that is usually so too. The password is
  then the only thing in the way, so don't put remote control behind anything the internet can reach.
- Signing in needs the **password**, which reIDM keeps only as a salted PBKDF2-SHA256 hash. After
  five wrong passwords from one address in a minute, that address waits.
- A signed-in device gets a cookie that other sites can't use (`SameSite=Strict`, and every change
  needs a header another site can't send).
- From a phone you can add, pause, resume and remove downloads (finished files are kept). You can't
  open or delete files on the computer, change reIDM's settings or stop it.
- Setting a new password signs every device out.

## In Docker

From the repository's root:

```sh
docker build -f packaging/docker/Dockerfile -t reidm .
docker run -d --name reidm --restart unless-stopped \
  -p 61080:61080 \
  -v reidm-data:/data -v /srv/downloads:/downloads \
  -e REIDM_REMOTE_PASSWORD='a long password' \
  reidm
```

The image holds the service only (no window), runs as an unprivileged user (uid 1000: make the
downloads folder writable by it), keeps its list and settings in `/data` and downloads into
`/downloads`. Remote control is on (`REIDM_REMOTE=on`) on port 61080. Videos work too: the image
has ffmpeg, and reIDM fetches yt-dlp into `/data` the first time.

| Variable | |
|---|---|
| `REIDM_REMOTE` | `on` or `off`: remote control, applied at each start |
| `REIDM_REMOTE_PORT` | its port (61080) |
| `REIDM_REMOTE_PASSWORD` | its password (at least 8 characters); set at each start when it changed |
| `REIDM_DATA_DIR` | where the list and settings are (`/data` in the image) |

The other settings are kept in `/data` too. Set them with the command line inside the container:
`docker exec reidm reidm limit 5M`, `docker exec reidm reidm queue new Night --start 01:00`, and so on
(see [the command line](CLI.md)). aria2 RPC, Click'n'Load and the [API](API.md) listen on the
container's own `127.0.0.1`: programs outside it can't reach them, even through a published port.

## Without Docker

The `.deb` has a systemd user unit (`systemctl --user enable --now reidm`); anything else can run
`reidm daemon --dir <downloads folder>` at start-up. Set the same variables, or use
`reidm remote password` and `reidm remote on` once: the settings are kept.

A user unit stops when its user signs out. On a machine nobody stays signed in to, also run
`loginctl enable-linger`, once.

The releases have no package for Linux on ARM (a Raspberry Pi): build the Docker image, or the
`reidm` program ([Building](BUILDING.md)), on the machine itself.
