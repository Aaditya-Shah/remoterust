#!/bin/sh
# Installs RemoteRust for this user: the app in ~/.local/bin, its icon and a menu entry.
# Nothing needs root. Run again to update; run with --remove to take it out.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
BIN="$HOME/.local/bin"
APPS="$HOME/.local/share/applications"
ICONS="$HOME/.local/share/icons/hicolor/256x256/apps"
if [ "$1" = "--remove" ]; then
  rm -f "$BIN/remoterust" "$APPS/remoterust.desktop" "$ICONS/remoterust.png"
  echo "RemoteRust removed. Your saved devices stay in ~/.local/share/remoterust (delete that folder to remove them too)."
  exit 0
fi
mkdir -p "$BIN" "$APPS" "$ICONS"
install -m 755 "$HERE/remoterust" "$BIN/remoterust"
install -m 644 "$HERE/remoterust.png" "$ICONS/remoterust.png"
sed "s|^Exec=.*|Exec=$BIN/remoterust|" "$HERE/remoterust.desktop" > "$APPS/remoterust.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APPS" >/dev/null 2>&1 || true
echo "RemoteRust is installed. Open it from your app menu, or run: $BIN/remoterust"
