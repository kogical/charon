#!/usr/bin/env bash
# Download the Roblox web client build (engine + glue + loaders) for analysis.
# Usage: fetch-webclient.sh [version-<hash>]   (defaults to current production upload)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
VER="${1:-$(curl -fsS https://clientsettings.roblox.com/v2/client-version/WebClientApp | sed -E 's/.*"clientVersionUpload":"([^"]+)".*/\1/')}"
OUT="$ROOT/.cache/webclient/$VER"
BASE="https://setup.rbxcdn.com/webclient/$VER-RobloxWebClient"
mkdir -p "$OUT"
for f in WebClient.js WebClient.wasm WebClient.fsindex.txt WasmPlayer.js audio-processor-fast.js; do
  [[ -s "$OUT/$f" ]] && { echo "have $f"; continue; }
  curl -fsS --compressed -o "$OUT/$f" "$BASE/$f" && echo "got  $f ($(stat -c %s "$OUT/$f") bytes)"
done
echo "$OUT"
