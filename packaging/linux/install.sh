#!/usr/bin/env sh
# Install FoxLayers for the current user (no root needed): ~/.local/bin + app menu entry.
set -e
cd "$(dirname "$0")"
BIN="$HOME/.local/bin"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICONS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/512x512/apps"
mkdir -p "$BIN" "$APPS" "$ICONS"
install -m 755 foxlayers "$BIN/foxlayers"
install -m 644 foxlayers.png "$ICONS/foxlayers.png"
sed "s|^Exec=foxlayers|Exec=$BIN/foxlayers|" foxlayers.desktop > "$APPS/foxlayers.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" || true
echo "FoxLayers installed. Start it from your app menu or run: $BIN/foxlayers"
case ":$PATH:" in *":$BIN:"*) ;; *) echo "(add $BIN to your PATH to run 'foxlayers' from a terminal)";; esac
