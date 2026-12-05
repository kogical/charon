#!/usr/bin/env bash
# Launch Chrome with remote debugging (port 9222) using the project-local profile copy.
# Refresh the profile from your real one with: ./scripts/launch-chrome.sh --refresh
set -euo pipefail
DIR="$(cd "$(dirname "$0")/../.." && pwd)/.chrome-debug/profile"
if [[ "${1:-}" == "--refresh" ]]; then
  rm -rf "$DIR"; mkdir -p "$(dirname "$DIR")"; cp -a ~/.config/google-chrome "$DIR"; shift
fi
rm -f "$DIR"/Singleton*
exec google-chrome-stable --remote-debugging-port=9222 --user-data-dir="$DIR" --no-first-run "${@:-about:blank}"
