#!/usr/bin/env bash
# Generate Wayland/Freedesktop icons and desktop entry from assets/brand/ SVGs into .cache/icons/,
# and optionally install them into $XDG_DATA_HOME (~/.local/share) so Wayland compositors match
# the window's app_id (`com.kogical.charon`) to the Charon icon.
#
# Usage: icons.sh [build|install|uninstall]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_ID="com.kogical.charon"
PLAYER_APP_ID="com.kogical.charon.player"
LEGACY_MANAGER_APP_ID="com.kogical.charon.manager"
SRC_SVG="$ROOT/assets/brand/charon-app-icon-squircle.svg"
OUT="$ROOT/.cache/icons"
SIZES=(16 24 32 48 64 96 128 256 512)
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"

render_png() {
  local size="$1" dst="$2"
  if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w "$size" -h "$size" "$SRC_SVG" -o "$dst"
  elif command -v inkscape >/dev/null 2>&1; then
    inkscape --export-type=png --export-width="$size" --export-height="$size" \
      --export-filename="$dst" "$SRC_SVG" >/dev/null 2>&1
  elif command -v magick >/dev/null 2>&1; then
    magick -background none -density 384 "$SRC_SVG" -resize "${size}x${size}" "$dst"
  else
    echo "error: need rsvg-convert (librsvg), inkscape, or magick (ImageMagick) to render PNG icons" >&2
    exit 1
  fi
}

refresh_caches() {
  local hicolor="$DATA_DIR/icons/hicolor"
  local apps="$DATA_DIR/applications"
  if command -v gtk-update-icon-cache >/dev/null 2>&1 && [[ -d "$hicolor" ]]; then
    if [[ -f "$hicolor/index.theme" ]]; then
      gtk-update-icon-cache -f -t "$hicolor" >/dev/null 2>&1 || true
    else
      gtk-update-icon-cache -f -t --ignore-theme-index "$hicolor" >/dev/null 2>&1 || true
    fi
  fi
  if command -v update-desktop-database >/dev/null 2>&1 && [[ -d "$apps" ]]; then
    update-desktop-database "$apps" >/dev/null 2>&1 || true
  fi
  if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
  fi
}

do_build() {
  [[ -f "$SRC_SVG" ]] || { echo "error: missing $SRC_SVG" >&2; exit 1; }

  mkdir -p "$OUT/hicolor/scalable/apps" "$OUT/applications"
  cp "$SRC_SVG" "$OUT/hicolor/scalable/apps/${APP_ID}.svg"

  for sz in "${SIZES[@]}"; do
    local dir="$OUT/hicolor/${sz}x${sz}/apps"
    mkdir -p "$dir"
    render_png "$sz" "$dir/${APP_ID}.png"
  done

  local desktop="$OUT/applications/${APP_ID}.desktop"
  cat >"$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Charon
Comment=Run Roblox's official web client natively
Exec=${CHARON_EXEC:-charon} %u
Icon=${APP_ID}
Terminal=false
Categories=Game;
StartupNotify=false
StartupWMClass=${APP_ID}
MimeType=x-scheme-handler/roblox-player;x-scheme-handler/roblox;
EOF

  local player_desktop="$OUT/applications/${PLAYER_APP_ID}.desktop"
  cat >"$player_desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Charon Player
Comment=Charon game window
Exec=${CHARON_PLAYER_EXEC:-charon-player}
Icon=${APP_ID}
NoDisplay=true
Terminal=false
Categories=Game;
StartupNotify=false
StartupWMClass=${PLAYER_APP_ID}
EOF

  if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "$desktop"
    desktop-file-validate "$player_desktop"
  fi

  echo "Built icons and desktop entries in $OUT"
}

do_install() {
  do_build

  install -Dm644 "$OUT/hicolor/scalable/apps/${APP_ID}.svg" \
    "$DATA_DIR/icons/hicolor/scalable/apps/${APP_ID}.svg"
  for sz in "${SIZES[@]}"; do
    install -Dm644 "$OUT/hicolor/${sz}x${sz}/apps/${APP_ID}.png" \
      "$DATA_DIR/icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png"
  done
  install -Dm644 "$OUT/applications/${APP_ID}.desktop" \
    "$DATA_DIR/applications/${APP_ID}.desktop"
  install -Dm644 "$OUT/applications/${PLAYER_APP_ID}.desktop" \
    "$DATA_DIR/applications/${PLAYER_APP_ID}.desktop"
  rm -f "$DATA_DIR/applications/${LEGACY_MANAGER_APP_ID}.desktop"

  if command -v xdg-mime >/dev/null 2>&1; then
    xdg-mime default "${APP_ID}.desktop" x-scheme-handler/roblox-player || true
    xdg-mime default "${APP_ID}.desktop" x-scheme-handler/roblox || true
  fi

  refresh_caches
  echo "Installed ${APP_ID} icons and desktop entries to $DATA_DIR"
}

do_uninstall() {
  rm -f "$DATA_DIR/icons/hicolor/scalable/apps/${APP_ID}.svg"
  for sz in "${SIZES[@]}"; do
    rm -f "$DATA_DIR/icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png"
  done
  rm -f "$DATA_DIR/applications/${APP_ID}.desktop"
  rm -f "$DATA_DIR/applications/${PLAYER_APP_ID}.desktop"
  rm -f "$DATA_DIR/applications/${LEGACY_MANAGER_APP_ID}.desktop"

  refresh_caches
  echo "Removed ${APP_ID} icons and desktop entries from $DATA_DIR"
}

case "${1:-build}" in
  build) do_build ;;
  install) do_install ;;
  uninstall) do_uninstall ;;
  *)
    echo "Usage: $0 [build|install|uninstall]" >&2
    exit 2
    ;;
esac
