# Benchmarking and profiling

Styx is charon's benchmark suite. This page covers the host side: the `charon-player` flags and `just bench-*` recipes used to find where frame time goes. The benchmark place (`bench/`) and the cross-client harness are added separately.

## Recipes

| Recipe | Does |
|---|---|
| `just bench-tools` | Check samply, perf, tracy and gamescope; print install hints. Installs nothing |
| `just bench-run [place] [seconds]` | 1920×1080, uncapped (`--present-mode immediate`), with `--timeline` and `--import-timing` |
| `just bench-coldstart [place] [seconds]` | The same run twice on a fresh cache: first with no CDN assets or OPFS (cold), then again (warm) |
| `just bench-profile [place] [seconds]` | `bench-run` under `samply record`, with `--wasm-profiler perfmap` |
| `just bench-tracy [place] [seconds]` | `bench-run` built with `--features tracy`, streaming spans to the Tracy profiler |

All build the `profiling` cargo profile (release + line tables) and write to `${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-<kind>/`: `timeline.jsonl`, `player.log` and, for `bench-profile`, `profile.json.gz` (`samply load` it). The default place is Brookhaven until the benchmark place is published.

`node scripts/js/timeline-summary.mjs [--skip S] [--imports N] timeline.jsonl...` prints start-up milestones, the ramp from first frame to 90 % of steady FPS, steady-state frame statistics (ticks after first frame + S seconds, default 10) and the imports with the most total time.

`--window-size` is a request: a tiling or maximizing compositor (KWin did) may still clamp it, and the timeline's `surface` event records the real size. Cross-client runs use gamescope to pin it.

`bench-coldstart` builds a temporary cache that links the compiled module and client files from `.cache` but has no `assets/` and no `opfs/`, so the cold run downloads every CDN asset like a first launch. The warm run reuses that cache.

## `charon-player run` flags

| Flag | Effect |
|---|---|
| `--present-mode vsync\|mailbox\|immediate` | Surface present mode. `vsync` (default, FIFO) snaps frame rates to refresh / n: on a 180 Hz monitor a frame that takes 11.2 ms shows as 60 FPS. `mailbox`/`immediate` are uncapped and fall back to wgpu's `AutoNoVsync` when the surface lacks them. The chosen and supported modes are logged and written to the timeline |
| `--window-size WxH` | Fixed, non-resizable window in physical pixels |
| `--import-timing` | Time every implemented import (implies `--stats`). Prints calls, total, average, p50, p99 and max at exit. Times are inclusive wall time: an import that blocks (futex waits, fiber handoffs, synchronous VFS reads) or calls back into wasm is charged for all of it. Percentiles come from a log-linear histogram (±19 %) |
| `--timeline PATH` | JSON-lines timeline, see below |
| `--wasm-profiler perfmap\|jitdump` | Register JIT code with a wasmtime profiling agent. `perfmap` writes `/tmp/perf-<pid>.map`, which perf and samply read. `jitdump` needs a build with `--features jitdump` |
| `--mute` | Output silence. The engine's audio is still produced and consumed, so audio-thread timing is unchanged. All `bench-*` recipes pass it |
| `--tracy` | Add a `tracing-tracy` layer and enable `charon::prof` spans. Needs a build with `--features tracy` |

`WebClient.wasm` ships without a name section, so JIT frames show as `wasm[0]::function[N]`. Indices are stable for one client version; compare them across runs of the same build only.

### Pacing

`requestAnimationFrame` (`emscripten_async_call` with a negative delay) used to be a fixed 16 ms timer. In a window it now fires once per refresh of the window's monitor (on Wayland, where that is unknown at start-up, the primary or fastest connected monitor) with `--present-mode vsync`, and every 1 ms when uncapped. Headless runs keep 16 ms. The interval is logged and written to the timeline as `display`.

## Timeline format

One JSON object per line, each with `t_ms` (ms since the timeline started, near process start) and `event`:

| Event | Fields |
|---|---|
| `start` | `pid`, `unix_ms`, `host_version` |
| `client_version`, `patching_wasm`, `compiling_wasm`, `wasm_ready`, `first_frame` | As in `--status-json` |
| `frame_rate_flags` | Every effective flag whose name contains `FRM`, `FrameRate` or `Fps`, so an engine-side limiter is recorded with the numbers |
| `instantiated`, `ctors_done`, `main_loop` | Main-thread start-up steps |
| `display` | Monitor refresh (`refresh_mhz`) and `raf_interval_us` |
| `surface` | Size, configured and requested present mode, supported modes |
| `tick` | Once a second: `frames`, `fps`, `avg_ms`/`p50_ms`/`p99_ms`/`max_ms` frame time, `shaders` and `pipelines` compiled, `vfs_reads`/`vfs_misses`/`vfs_bytes`/`vfs_blocked_ms` (synchronous `js_fetch_file` reads; the calling engine thread is blocked for `vfs_blocked_ms`), `http_started`/`http_done`/`http_bytes` (`emscripten_fetch`), `rss_mib` |
| `styx` | A `STYX {json}` line printed by the benchmark place, parsed into `data` |
| `end` | `uptime_ms`, and `imports` (the timing table) with `--import-timing` |

Ticks are flushed as they are written, so a killed run keeps everything except `end`.

## Tracy spans

With `--tracy`, spans on target `charon::prof` cover `main_loop_iteration`, `event_task` (each queued task on an engine thread), `queue_submit`, `present`, `vfs_read` and `sync_fetch`, and every present adds a Tracy frame mark. Without a subscriber that enables the target they cost one cached callsite check. The Tracy GUI must speak the protocol of `tracy-client` 0.19 (Tracy 0.12).
