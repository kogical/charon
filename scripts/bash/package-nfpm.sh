#!/usr/bin/env bash
# Package prebuilt `charon` and `charon-manager` binaries into .deb or .rpm using nfpm.
#
# Usage: scripts/bash/package-nfpm.sh <deb|rpm>
# Env overrides:
#   CHARON_VERSION   (default: [workspace.package].version from Cargo.toml)
#   CHARON_ARCH      (default: host arch mapped to amd64/arm64)
#   CHARON_BIN_DIR   (default: target/release)
#   CHARON_ICONS_DIR (default: .cache/icons; generated via icons.sh if missing)
#   CHARON_DIST_DIR  (default: dist)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

FORMAT="${1:-}"
if [[ "$FORMAT" != "deb" && "$FORMAT" != "rpm" ]]; then
    echo "Usage: $0 <deb|rpm>" >&2
    exit 2
fi

if ! command -v nfpm >/dev/null 2>&1; then
    echo "error: nfpm not found on PATH (https://nfpm.goreleaser.com)" >&2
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

detect_nfpm_arch() {
    case "$(uname -m)" in
        x86_64 | amd64) echo "amd64" ;;
        aarch64 | arm64) echo "arm64" ;;
        *) echo "error: unsupported arch '$(uname -m)'" >&2; exit 1 ;;
    esac
}

export CHARON_VERSION="${CHARON_VERSION:-$(read_version)}"
export NFPM_ARCH="${CHARON_ARCH:-$(detect_nfpm_arch)}"
export CHARON_BIN_DIR="${CHARON_BIN_DIR:-target/release}"
export CHARON_ICONS_DIR="${CHARON_ICONS_DIR:-.cache/icons}"
DIST_DIR="${CHARON_DIST_DIR:-dist}"

for bin in charon charon-manager; do
    if [[ ! -x "${CHARON_BIN_DIR}/${bin}" ]]; then
        echo "error: missing executable ${CHARON_BIN_DIR}/${bin} (build with 'cargo build --release -p charon -p charon-manager')" >&2
        exit 1
    fi
done

if [[ ! -f "${CHARON_ICONS_DIR}/applications/com.kogical.charon.manager.desktop" ]]; then
    scripts/bash/icons.sh build
fi

mkdir -p "$DIST_DIR"
TMP_CFG="$(mktemp)"
trap 'rm -f "$TMP_CFG"' EXIT
sed \
    -e "s|\${NFPM_ARCH}|${NFPM_ARCH}|g" \
    -e "s|\${CHARON_VERSION}|${CHARON_VERSION}|g" \
    -e "s|\${CHARON_BIN_DIR}|${CHARON_BIN_DIR}|g" \
    -e "s|\${CHARON_ICONS_DIR}|${CHARON_ICONS_DIR}|g" \
    packaging/nfpm.yaml >"$TMP_CFG"

nfpm package --config "$TMP_CFG" --packager "$FORMAT" --target "$DIST_DIR"
ls -lh "$DIST_DIR"/*."$FORMAT"
