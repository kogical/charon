# Styx benchmarking and profiling (see docs/perf/profiling.md). Raw results go to
# ${XDG_STATE_HOME:-~/.local/state}/charon/bench/.
# Default place is Styx (88977160148247); note it requires a 16+ age-verified account.

# Check samply / perf / tracy and print install hints
[group('bench')]
bench-tools:
    scripts/bash/bench.sh tools

# Uncapped 1920x1080 run with a per-second timeline and per-import timing
[group('bench')]
bench-run place='88977160148247' seconds='60' *args='':
    scripts/bash/bench.sh run {{place}} {{seconds}} {{args}}

# Cold start (no cached assets) then warm start, one timeline each
[group('bench')]
bench-coldstart place='88977160148247' seconds='60' *args='':
    scripts/bash/bench.sh coldstart {{place}} {{seconds}} {{args}}

# `bench-run` under samply, with wasm JIT symbols from wasmtime's perf map
[group('bench')]
bench-profile place='88977160148247' seconds='60' *args='':
    scripts/bash/bench.sh profile {{place}} {{seconds}} {{args}}

# `bench-run` streaming host spans and frame marks to the Tracy profiler
[group('bench')]
bench-tracy place='88977160148247' seconds='60' *args='':
    scripts/bash/bench.sh tracy {{place}} {{seconds}} {{args}}

# Run Styx in several clients (windows sized by a KWin rule), median of 3 passes (`--help` for options)
[group('bench')]
bench-compare *args='':
    node scripts/js/bench-harness.mjs run {{args}}

# Rebuild the summary of an earlier `bench-compare` run (and offer to save it to bench/results/)
[group('bench')]
bench-report run_dir *args='':
    node scripts/js/bench-harness.mjs report {{run_dir}} {{args}}

# Print the machine metadata recorded with cross-client runs
[group('bench')]
bench-env *args='':
    node scripts/js/bench-harness.mjs env {{args}}

# Open a client in the Styx place to set its in-game Maximum Frame Rate (240) and graphics once
[group('bench')]
bench-setup client *args='':
    node scripts/js/bench-harness.mjs setup {{client}} {{args}}

# Download the latest published Weblox bundle for `bench-compare`
[group('bench')]
bench-weblox-fetch:
    scripts/bash/weblox-fetch.sh

# charon vs Sober in a real game (default Brookhaven RP), frame times from MangoHud, median of 3 passes
[group('bench')]
bench-game *args='':
    cargo build --profile profiling -p charon-player
    node scripts/js/bench-game.mjs {{args}}
