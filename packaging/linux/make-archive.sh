#!/bin/sh
# make-archive.sh <version> <folder of the built programs> <folder to put it in>
# The plain archive for Linux: the programs, the extension, and an install.sh that needs no rights.
set -eu
version=$1 programs=$2 out=$3
root=$(cd "$(dirname "$0")/../.." && pwd)
name=reidm-$version-linux-$(uname -m | sed 's/x86_64/x64/; s/aarch64/arm64/')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
dir=$work/$name
mkdir -p "$dir/icons" "$dir/docs" "$out"
for p in reidm reidm-host reidm-gui; do install -m 755 "$programs/$p" "$dir/$p"; done
cp -R "$root/extension" "$dir/extension"
cp "$root/packaging/icon/reidm-256.png" "$root/packaging/icon/reidm-512.png" "$dir/icons/"
cp "$root/packaging/linux/reidm.desktop" "$root/packaging/linux/reidm.service" "$dir/"
install -m 755 "$root/packaging/linux/install.sh" "$dir/install.sh"
cp "$root/README.md" "$root/LICENSE" "$root/CHANGELOG.md" "$dir/"
cp "$root"/docs/*.md "$dir/docs/"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"
echo "$out/$name.tar.gz"
