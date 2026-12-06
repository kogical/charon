#!/usr/bin/env bash
# Package prebuilt `charon` and `charon-manager` binaries into an AppImage.
#
# Usage: scripts/bash/package-appimage.sh
# Env overrides:
#   CHARON_VERSION   (default: [workspace.package].version from Cargo.toml)
#   CHARON_ARCH      (default: uname -m -> x86_64 or aarch64)
#   CHARON_BIN_DIR   (default: target/release)
#   CHARON_ICONS_DIR (default: .cache/icons; generated via icons.sh if missing)
#   CHARON_DIST_DIR  (default: dist)
#   APPIMAGETOOL     (default: appimagetool on PATH)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

APPIMAGETOOL="${APPIMAGETOOL:-appimagetool}"
if ! command -v "$APPIMAGETOOL" >/dev/null 2>&1 && [[ ! -x "$APPIMAGETOOL" ]]; then
    echo "error: appimagetool not found (set APPIMAGETOOL or add appimagetool to PATH)" >&2
    exit 1
fi

read_version() {
    awk '
        /^\[workspace\.package\]/ { in_sec = 1; next }
        /^\[/ { in_sec = 0 }
        in_sec && /^version[[:space:]]*=/ {
            gsub(/.*=[[:space:]]*"|".*/, "")
            print
            exit
        }
    ' Cargo.toml
}

normalize_arch() {
    case "$1" in
        x86_64 | amd64) echo "x86_64" ;;
        aarch64 | arm64) echo "aarch64" ;;
        *) echo "error: unsupported arch '$1'" >&2; exit 1 ;;
    esac
}

VERSION="${CHARON_VERSION:-$(read_version)}"
ARCH="$(normalize_arch "${CHARON_ARCH:-$(uname -m)}")"
BIN_DIR="${CHARON_BIN_DIR:-target/release}"
ICONS_DIR="${CHARON_ICONS_DIR:-.cache/icons}"
DIST_DIR="${CHARON_DIST_DIR:-dist}"

for bin in charon charon-manager; do
    if [[ ! -x "${BIN_DIR}/${bin}" ]]; then
        echo "error: missing executable ${BIN_DIR}/${bin}" >&2
        exit 1
    fi
done

if [[ ! -f "${ICONS_DIR}/applications/com.kogical.charon.manager.desktop" ]]; then
    scripts/bash/icons.sh build
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

APPDIR="$WORK/Charon.AppDir"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/metainfo" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps"

install -Dm755 "${BIN_DIR}/charon" "$APPDIR/usr/bin/charon"
install -Dm755 "${BIN_DIR}/charon-manager" "$APPDIR/usr/bin/charon-manager"

install -Dm644 "${ICONS_DIR}/applications/com.kogical.charon.desktop" \
    "$APPDIR/usr/share/applications/com.kogical.charon.desktop"
install -Dm644 "${ICONS_DIR}/applications/com.kogical.charon.manager.desktop" \
    "$APPDIR/usr/share/applications/com.kogical.charon.manager.desktop"
install -Dm644 "${ICONS_DIR}/applications/com.kogical.charon.manager.desktop" \
    "$APPDIR/com.kogical.charon.manager.desktop"
install -Dm644 "packaging/com.kogical.charon.manager.metainfo.xml" \
    "$APPDIR/usr/share/metainfo/com.kogical.charon.manager.metainfo.xml"

install -Dm644 "${ICONS_DIR}/hicolor/scalable/apps/com.kogical.charon.svg" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps/com.kogical.charon.svg"
for sz in 16 24 32 48 64 96 128 256 512; do
    install -Dm644 "${ICONS_DIR}/hicolor/${sz}x${sz}/apps/com.kogical.charon.png" \
        "$APPDIR/usr/share/icons/hicolor/${sz}x${sz}/apps/com.kogical.charon.png"
done
install -Dm644 "${ICONS_DIR}/hicolor/256x256/apps/com.kogical.charon.png" \
    "$APPDIR/com.kogical.charon.png"
ln -sf com.kogical.charon.png "$APPDIR/.DirIcon"

cat >"$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:${PATH:-}"
if [[ "${1:-}" == "--engine" ]]; then
    shift
    exec "$HERE/usr/bin/charon" "$@"
fi
exec "$HERE/usr/bin/charon-manager" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

mkdir -p "$DIST_DIR"
OUT="${DIST_DIR}/Charon-${VERSION}-${ARCH}.AppImage"
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream "$APPDIR" "$OUT"
chmod 0755 "$OUT"
ls -lh "$OUT"
