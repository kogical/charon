# Profiling charon

Verified: 2026-12-11 · Covers: `scripts/just/bench.just`, `scripts/bash/bench.sh`, `crates/charon-host/src/timeline.rs`, `crates/charon-host/src/prof.rs`

How to find where charon's frame time goes. Cross-client comparisons are in [bench/methodology.md](../bench/methodology.md).

## Recipes

`just bench-tools` checks for samply, perf and Tracy. Then:

| Recipe | Gives you |
|---|---|
| `just bench-run [place] [seconds]` | 1920×1080 uncapped run with a timeline and per-import timing |
| `just bench-profile …` | The same under `samply record` (open with `samply load`) |
| `just bench-tracy …` | The same streaming spans to the Tracy GUI (build feature `tracy`) |
| `just bench-coldstart …` | A cold run (no CDN assets, no OPFS) then a warm one |

They build the `profiling` cargo profile (release + line tables), pass `--mute`, default to the Styx place, and write to `$XDG_STATE_HOME/charon/bench/<timestamp>-<kind>/`. Styx needs a 16+ age-verified account; pass another place id if joins fail.

## Useful `charon-player run` flags

Run `charon-player run --help` for all of them. The ones profiling uses:

- `--present-mode vsync|mailbox|immediate`. Vsync (default) snaps FPS to refresh / n, so measure uncapped.
- `--max-fps N`: the in-game Maximum Frame Rate (the engine stops at 240). A fresh cache only picks it up from the second launch.
- `--import-timing`: per-import calls and inclusive wall time at exit. Blocking imports (futex waits, fiber handoffs, synchronous file reads) are charged for the wait.
- `--timeline PATH`: JSON lines, one `tick` per second (FPS, frame-time percentiles, shader and pipeline compiles, VFS and HTTP counters, RSS), plus start-up milestones and `styx` events. `node scripts/js/timeline-summary.mjs <file>` summarises one.
- `--wasm-profiler perfmap` names Wasmtime's JIT code for perf and samply. It does nothing under LLVM (the default), where samply reads the `.so` symbols directly.
- `--tracy` enables `charon::prof` spans (`prof.rs`): main-loop iterations, queued tasks, queue submit, present, VFS reads.
- `--window-size WxH` is only a request; tiling compositors can clamp it. The timeline's `surface` event records the real size.

## Reading profiles

- Wasm frames show as `__cw_f<N>` (LLVM `.so` symbols) or `wasm[0]::function[N]` (Wasmtime). Compare indices only within one client build.
- `--import-timing` costs time itself; don't report FPS from runs that use it.
- For the LLVM backend, `CHARON_LLVM_PROFILE_OUT=<file>` samples hot wasm functions without perf ([backends](../host/backends.md)).
