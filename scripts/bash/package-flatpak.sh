#!/usr/bin/env bash
# Package prebuilt `charon` and `charon-manager` binaries into a single-file `.flatpak` bundle.
#
# Usage: scripts/bash/package-flatpak.sh
# Env overrides:
#   CHARON_VERSION   (default: [workspace.package].version from Cargo.toml)
#   CHARON_ARCH      (default: uname -m -> x86_64 or aarch64)
#   CHARON_BIN_DIR   (default: target/release)
#   CHARON_ICONS_DIR (default: .cache/icons; generated via icons.sh if missing)
#   CHARON_DIST_DIR  (default: dist)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

for tool in flatpak flatpak-builder; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: $tool not found on PATH" >&2
        exit 1
    fi
done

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

cp packaging/flatpak/com.kogical.charon.yml "$WORK/com.kogical.charon.yml"
STAGE="$WORK/stage"
mkdir -p \
    "$STAGE/bin" \
    "$STAGE/share/applications" \
    "$STAGE/share/metainfo" \
    "$STAGE/share/icons/hicolor/scalable/apps"

install -Dm755 "${BIN_DIR}/charon" "$STAGE/bin/charon"
install -Dm755 "${BIN_DIR}/charon-manager" "$STAGE/bin/charon-manager"
install -Dm644 "${ICONS_DIR}/applications/com.kogical.charon.desktop" \
    "$STAGE/share/applications/com.kogical.charon.desktop"
install -Dm644 "${ICONS_DIR}/applications/com.kogical.charon.manager.desktop" \
    "$STAGE/share/applications/com.kogical.charon.manager.desktop"
install -Dm644 "packaging/com.kogical.charon.manager.metainfo.xml" \
    "$STAGE/share/metainfo/com.kogical.charon.manager.metainfo.xml"
install -Dm644 "${ICONS_DIR}/hicolor/scalable/apps/com.kogical.charon.svg" \
    "$STAGE/share/icons/hicolor/scalable/apps/com.kogical.charon.svg"
for sz in 16 24 32 48 64 96 128 256 512; do
    install -Dm644 "${ICONS_DIR}/hicolor/${sz}x${sz}/apps/com.kogical.charon.png" \
        "$STAGE/share/icons/hicolor/${sz}x${sz}/apps/com.kogical.charon.png"
done
install -Dm644 LICENSE "$STAGE/LICENSE"

flatpak-builder \
    --user \
    --arch="$ARCH" \
    --force-clean \
    --disable-rofiles-fuse \
    --repo="$WORK/repo" \
    "$WORK/build-dir" \
    "$WORK/com.kogical.charon.yml"

mkdir -p "$DIST_DIR"
OUT="${DIST_DIR}/Charon-${VERSION}-${ARCH}.flatpak"
flatpak build-bundle \
    --arch="$ARCH" \
    "$WORK/repo" \
    "$OUT" \
    com.kogical.charon

ls -lh "$OUT"
