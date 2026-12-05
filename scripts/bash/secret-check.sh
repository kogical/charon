#!/usr/bin/env bash
# Verify the stored cookie against users.roblox.com without exposing it in argv or output.
set -euo pipefail
F="$1"
[[ -s "$F" ]] || { echo "missing $F — run: just secret-from-chrome  (or just secret-set)" >&2; exit 1; }
perm=$(stat -c %a "$F"); [[ "$perm" == 600 ]] || echo "warning: $F has mode $perm, expected 600" >&2
# Cookie goes through a curl config on stdin, so it never appears in the process list.
resp=$(printf 'cookie = ".ROBLOSECURITY=%s"\n' "$(<"$F")" | curl -sS -K - -w '\n%{http_code}' https://users.roblox.com/v1/users/authenticated)
code=${resp##*$'\n'}; body=${resp%$'\n'*}
if [[ "$code" == 200 ]]; then echo "valid: $(printf '%s' "$body" | sed -E 's/.*"id":([0-9]+).*"name":"([^"]+)".*/user \2 (id \1)/')"; else echo "invalid (HTTP $code)" >&2; exit 1; fi
