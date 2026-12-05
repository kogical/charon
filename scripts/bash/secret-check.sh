#!/usr/bin/env bash
# Check that .secrets/roblosecurity holds a valid login cookie. Never prints the cookie.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
FILE="$ROOT/.secrets/roblosecurity"
[[ -s "$FILE" ]] || { echo "missing $FILE" >&2; exit 1; }
# The cookie goes in via a process-substitution header file, so it never appears in argv.
body="$(curl -fsS -H @<(printf 'Cookie: .ROBLOSECURITY=%s\n' "$(tr -d '\r\n' < "$FILE")") \
  https://users.roblox.com/v1/users/authenticated)" || { echo "cookie rejected (not signed in)" >&2; exit 1; }
id="$(sed -nE 's/.*"id":([0-9]+).*/\1/p' <<<"$body")"
name="$(sed -nE 's/.*"name":"([^"]*)".*/\1/p' <<<"$body")"
echo "valid: user id $id ($name)"
