#!/usr/bin/env bash
# Styx benchmark helpers for charon-player (see docs/benchmarking.md).
#
#   bench.sh tools                         check profiling tools, print install hints
#   bench.sh run       PLACE SECONDS [ARGS]  uncapped 1920x1080 run with timeline + import timing
#   bench.sh coldstart PLACE SECONDS [ARGS]  cold (empty asset cache) then warm run, one timeline each
#   bench.sh profile   PLACE SECONDS [ARGS]  `run` under samply with wasm perf maps
#   bench.sh tracy     PLACE SECONDS [ARGS]  `run` streaming spans to Tracy
#
# Raw output goes to ${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-<kind>/.
# The login cookie is read from .secrets/roblosecurity by charon-player itself; it never
# appears in argv or output here.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
CACHE=${CHARON_BENCH_CACHE:-$ROOT/.cache}
COOKIE=$ROOT/.secrets/roblosecurity
OUT_ROOT=${XDG_STATE_HOME:-$HOME/.local/state}/charon/bench
BIN=$ROOT/target/profiling/charon-player

have() { command -v "$1" >/dev/null 2>&1; }

tools() {
  local missing=0
  check() { # name, install hint
    if have "$1"; then printf '  %-10s ok (%s)\n' "$1" "$(command -v "$1")"
    else printf '  %-10s missing — %s\n' "$1" "$2"; missing=1; fi
  }
  echo "profiling tools:"
  check samply "cargo install --locked samply"
  check perf "sudo pacman -S perf   (apt: linux-tools-common, dnf: perf)"
  check tracy "sudo pacman -S tracy (or build the profiler GUI matching tracy-client 0.19 / Tracy 0.12)"
  check gamescope "sudo pacman -S gamescope (cross-client runs only)"
  if [[ -r /proc/sys/kernel/perf_event_paranoid ]]; then
    local p; p=$(cat /proc/sys/kernel/perf_event_paranoid)
    if (( p > 1 )); then
      echo "  note: kernel.perf_event_paranoid=$p; samply/perf need <= 1:"
      echo "        echo 1 | sudo tee /proc/sys/kernel/perf_event_paranoid"
    fi
  fi
  return "$missing"
}

build() { # extra cargo args
  cargo build --profile profiling -p charon-player "$@" >&2
}

outdir() { # kind
  local d; d=$OUT_ROOT/$(date +%Y%m%d-%H%M%S)-$1
  mkdir -p "$d"
  echo "$d"
}

# Common charon-player run arguments: fixed size, uncapped, timeline, import timing.
player_args() { # out place seconds
  printf '%s\n' run --window --cache "$CACHE" --cookie-file "$COOKIE" \
    --place "$2" --seconds "$3" \
    --window-size 1920x1080 --present-mode immediate \
    --import-timing --mute --timeline "$1/timeline.jsonl"
}

run_player() { # out place seconds [extra...]
  local out=$1 place=$2 secs=$3; shift 3
  mapfile -t args < <(player_args "$out" "$place" "$secs")
  "$BIN" "${args[@]}" "$@" 2>&1 | tee "$out/player.log"
}

# A cache that shares the compiled module and client files but starts with no CDN assets and
# no OPFS, so the engine downloads everything as on a first launch.
cold_cache() { # dir
  local dir=$1 v
  mkdir -p "$dir/webclient"
  [[ -d $CACHE/compiled ]] && ln -s "$CACHE/compiled" "$dir/compiled"
  [[ -f $CACHE/ixp-settings.json ]] && cp "$CACHE/ixp-settings.json" "$dir/"
  for v in "$CACHE"/webclient/*/; do
    v=${v%/}
    mkdir -p "$dir/webclient/${v##*/}"
    find "$v" -mindepth 1 -maxdepth 1 ! -name assets -exec ln -s {} "$dir/webclient/${v##*/}/" \;
  done
}

cmd=${1:-}; shift || true
case $cmd in
  tools) tools ;;
  run)
    [[ $# -ge 2 ]] || { echo "usage: bench.sh run PLACE SECONDS [ARGS...]" >&2; exit 2; }
    build
    out=$(outdir run); run_player "$out" "$@"
    echo "results: $out" ;;
  coldstart)
    [[ $# -ge 2 ]] || { echo "usage: bench.sh coldstart PLACE SECONDS [ARGS...]" >&2; exit 2; }
    build
    out=$(outdir coldstart)
    tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
    cold_cache "$tmp"
    mkdir -p "$out/cold" "$out/warm"
    CACHE=$tmp run_player "$out/cold" "$@"
    CACHE=$tmp run_player "$out/warm" "$@"
    echo "results: $out/{cold,warm}" ;;
  profile)
    [[ $# -ge 2 ]] || { echo "usage: bench.sh profile PLACE SECONDS [ARGS...]" >&2; exit 2; }
    have samply || { tools || true; exit 1; }
    build
    out=$(outdir profile)
    place=$1 secs=$2; shift 2
    mapfile -t args < <(player_args "$out" "$place" "$secs")
    samply record --save-only -o "$out/profile.json.gz" -- \
      "$BIN" "${args[@]}" --wasm-profiler perfmap "$@" 2>&1 | tee "$out/player.log"
    echo "results: $out (open with: samply load $out/profile.json.gz)" ;;
  tracy)
    [[ $# -ge 2 ]] || { echo "usage: bench.sh tracy PLACE SECONDS [ARGS...]" >&2; exit 2; }
    build --features tracy
    out=$(outdir tracy)
    echo "open the Tracy profiler and connect to 127.0.0.1; events are buffered from start-up" >&2
    run_player "$out" "$@" --tracy
    echo "results: $out" ;;
  *) sed -n '2,12p' "$0" >&2; exit 2 ;;
esac
