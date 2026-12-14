#!/usr/bin/env bash
# Re-render the menu bar wolf (assets/menubar/*.svg → 36 px PNGs, i.e. 18 pt @2x template images:
# only their alpha counts, macOS tints them for a light or dark menu bar) and the floating icon's
# bigger copies (assets/floating/*.png, 144 px — `floating.rs` tints them).
# Needs `resvg` (cargo install resvg).
set -euo pipefail
cd "$(dirname "$0")/.."
RESVG=${RESVG:-resvg}
for f in assets/menubar/*.svg; do
  "$RESVG" -w 36 "$f" "${f%.svg}.png"
  "$RESVG" -w 144 "$f" "assets/floating/$(basename "${f%.svg}").png"
done
echo "menu bar icons written to assets/menubar and assets/floating"
