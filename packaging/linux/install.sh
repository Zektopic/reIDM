#!/bin/sh
# Installs reIDM from this folder for you alone, without administrator rights, into ~/.local (or the folder
# in PREFIX). Run a newer one's to update; `./install.sh --uninstall` takes it away again. Your downloads,
# list and settings are touched by neither.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
prefix=${PREFIX:-$HOME/.local}
bin=$prefix/bin
share=$prefix/share
programs="reidm reidm-host reidm-gui"
unit=$share/systemd/user/reidm.service

case "${1:-}" in
  --uninstall)
    [ -e "$share/reidm/INSTALLED-FROM-ARCHIVE" ] || { echo "reIDM isn't installed from an archive in $prefix" >&2; exit 1; }
    "$bin/reidm" uninstall-host || true
    if command -v systemctl > /dev/null; then systemctl --user disable --now reidm.service 2> /dev/null || true; fi
    for p in $programs; do rm -f "$bin/$p"; done
    rm -f "$share/applications/reidm.desktop" "$share/icons/hicolor/256x256/apps/reidm.png" "$share/icons/hicolor/512x512/apps/reidm.png" "$unit"
    # Only what this script put there: share/reidm is also where the list, the settings and the unfinished
    # downloads are.
    rm -rf "$share/reidm/extension"
    rm -f "$share/reidm/INSTALLED-FROM-ARCHIVE"
    rmdir "$share/reidm" 2> /dev/null || true
    echo "reIDM is removed. Its list and settings are still in ${XDG_DATA_HOME:-$HOME/.local/share}/reidm."
    exit 0 ;;
  "") ;;
  *) echo "usage: ./install.sh [--uninstall]" >&2; exit 2 ;;
esac

mkdir -p "$bin" "$share/applications" "$share/reidm" "$share/systemd/user"
# `install` puts a new file in the old one's place, so a reIDM that is running goes on until it is closed.
for p in $programs; do install -m 755 "$here/$p" "$bin/$p"; done
for s in 256 512; do install -D -m 644 "$here/icons/reidm-$s.png" "$share/icons/hicolor/${s}x$s/apps/reidm.png"; done
rm -rf "$share/reidm/extension"
cp -R "$here/extension" "$share/reidm/extension"
# With their full paths: ~/.local/bin is not on every system's PATH.
sed "s|^Exec=reidm-gui|Exec=\"$bin/reidm-gui\"|" "$here/reidm.desktop" > "$share/applications/reidm.desktop"
sed "s|^ExecStart=/usr/bin/reidm |ExecStart=\"$bin/reidm\" |" "$here/reidm.service" > "$unit"
# How reIDM knows what to say when there is a newer version.
echo "Installed by install.sh of the plain archive." > "$share/reidm/INSTALLED-FROM-ARCHIVE"

echo "reIDM is installed in $prefix: open it from the menu, or run $bin/reidm-gui"
echo "If reIDM was running, close it (File > Quit reIDM completely) and open it again."
