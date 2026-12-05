#!/usr/bin/env bash
# Prompt for the .ROBLOSECURITY cookie (hidden input) and store it with mode 0600.
set -euo pipefail
OUT="$1"
umask 077
mkdir -p "$(dirname "$OUT")"
read -rsp "Paste .ROBLOSECURITY value (input hidden): " v; echo
[[ -n "$v" ]] || { echo "empty, nothing saved" >&2; exit 1; }
printf '%s' "$v" > "$OUT"; chmod 600 "$OUT"
echo "saved (${#v} chars) to $OUT"
