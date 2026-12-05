#!/usr/bin/env bash
# Fingerprint a web client build and compare it with compat/baseline.json, or make it the baseline.
# Usage: abi.sh check|baseline [version-<hash>]   (defaults to the current production upload)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
MODE="${1:?usage: abi.sh check|baseline [version-<hash>]}"
VER="${2:-}"
CLIENT_VERSION=()
if [[ -z "$VER" ]]; then
  JSON="$(curl -fsS https://clientsettings.roblox.com/v2/client-version/WebClientApp)"
  VER="$(sed -E 's/.*"clientVersionUpload":"([^"]+)".*/\1/' <<<"$JSON")"
  CLIENT_VERSION=(--client-version "$(sed -E 's/.*"version":"([^"]+)".*/\1/' <<<"$JSON")")
fi
scripts/bash/fetch-webclient.sh "$VER" >/dev/null
DIR=".cache/webclient/$VER"
BUILD=(--wasm "$DIR/WebClient.wasm" --js "$DIR/WebClient.js" --version "$VER" "${CLIENT_VERSION[@]}")
case "$MODE" in
  check)
    cargo run -q --release -p charon-abi -- check "${BUILD[@]}" --report "$DIR/abi-report.md"
    echo "report: $DIR/abi-report.md"
    ;;
  baseline)
    cargo run -q --release -p charon-abi -- baseline "${BUILD[@]}" --date "$(date -u +%F)"
    echo "updated compat/baseline.json and compat/versions.json; commit them with the host changes"
    ;;
  *) echo "unknown mode $MODE" >&2; exit 2 ;;
esac
