#!/usr/bin/env bash
# Format, lint and type-check the Styx benchmark place in bench/ (see docs/bench/styx-place.md).
#
#   luau.sh fmt      stylua, writes changes
#   luau.sh check    stylua --check, selene, luau-lsp analyze (--!strict, new solver), rojo build
#   luau.sh build    rojo build to .cache/styx/styx.rbxl (for publishing)
#
# Tools are pinned in rokit.toml (`rokit install`). The Roblox type definitions for luau-lsp
# are downloaded once per luau-lsp version into .cache/luau/.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
BENCH=$ROOT/bench
CACHE=$ROOT/.cache/luau

need() {
  local t
  for t in "$@"; do
    if ! command -v "$t" >/dev/null 2>&1; then
      echo "luau.sh: $t not found; install rokit (https://github.com/rojo-rbx/rokit) and run \`rokit install\`" >&2
      exit 1
    fi
  done
}

# Roblox global type definitions matching the pinned luau-lsp release.
defs() {
  local version file
  version=$(sed -n 's/^luau-lsp *= *"[^@]*@\([^"]*\)".*/\1/p' "$ROOT/rokit.toml")
  [[ -n $version ]] || { echo "luau.sh: no luau-lsp version in rokit.toml" >&2; exit 1; }
  file=$CACHE/globalTypes-$version.d.luau
  if [[ ! -s $file ]]; then
    mkdir -p "$CACHE"
    curl -fsSL --retry 3 -o "$file.tmp" \
      "https://raw.githubusercontent.com/JohnnyMorganz/luau-lsp/$version/scripts/globalTypes.d.luau"
    mv "$file.tmp" "$file"
  fi
  echo "$file"
}

fmt() {
  need stylua
  cd "$BENCH"
  stylua src
}

check() {
  need stylua selene luau-lsp rojo
  local types out status=0
  types=$(defs)
  cd "$BENCH"
  echo "==> stylua --check"
  stylua --check src
  echo "==> selene"
  selene --display-style quiet src
  echo "==> luau-lsp analyze"
  mkdir -p "$CACHE"
  rojo sourcemap default.project.json -o "$CACHE/sourcemap.json" >/dev/null
  # analyze exits non-zero on type errors but not on lint warnings, so any reported problem fails.
  out=$(luau-lsp analyze --flag:LuauSolverV2=true --sourcemap="$CACHE/sourcemap.json" \
    --defs="$types" src 2>&1 | grep -v '^\[\(INFO\|WARN\)\]' || true)
  if [[ -n $out ]]; then
    echo "$out"
    status=1
  fi
  echo "==> rojo build"
  rojo build default.project.json -o "$CACHE/styx-check.rbxl" >/dev/null
  return "$status"
}

build() {
  need rojo
  mkdir -p "$ROOT/.cache/styx"
  cd "$BENCH"
  rojo build default.project.json -o "$ROOT/.cache/styx/styx.rbxl"
}

case ${1:-} in
  fmt) fmt ;;
  check) check ;;
  build) build ;;
  *) echo "usage: $0 fmt|check|build" >&2; exit 2 ;;
esac
