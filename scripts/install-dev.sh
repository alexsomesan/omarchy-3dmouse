#!/usr/bin/env bash
# Developer install (spec §7.2): build the helper in a container, copy the
# plugin (a real copy, not a symlink) with the helper in its bin/, validate,
# put it on the bar and restart the shell.
set -euo pipefail
cd "$(dirname "$0")/.."
ID=alex.spacemouse
DEST="$HOME/.config/omarchy/plugins/$ID"

scripts/build.sh

rm -rf "$DEST"
mkdir -p "$DEST"
cp -r plugin/. "$DEST/"
mkdir -p "$DEST/bin"
install -m 0755 helper/target/release/omarchy-3dmouse "$DEST/bin/omarchy-3dmouse"

omarchy plugin validate "$DEST/"
omarchy-shell shell rescanPlugins || true
omarchy bar put "$ID" --section right
omarchy restart shell
echo "Installed $ID into $DEST"
