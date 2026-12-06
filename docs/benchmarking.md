# Benchmarking and profiling

Styx is charon's benchmark suite. It has two parts so far: the host side (the `charon-player` flags and `just bench-*` recipes used to find where frame time goes) and the Styx place in `bench/`, which any client can join. The cross-client harness is added separately.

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
| `--launch-data JSON` | Pass `launchData` with the join (needs `--place`); the place reads it with `Player:GetJoinData().LaunchData`. Charon sends `{"placeId", "launchData"}` to `set_launch_params`, as the page does for `?launchData=` |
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

## The Styx place (`bench/`)

A Rojo project (`bench/default.project.json`, sources in `bench/src/{server,client,shared}`). Everything in it is built by code from a seed (fixed by default): no meshes, images or other uploaded assets, so anyone can read exactly what each scene renders. Looks don't matter; load does. Short floating captions (BillboardGuis with a draw distance) name what each thing is: humanoid, moving object, shadowed point/spot light, particles, unique mesh, union, terrain, the overdraw stack and the physics pit, so a viewer can see what is being exercised. They are part of every client's scene.

While a scene runs, a live overlay under the status line shows what the engine reports right now, twice a second: FPS, draw calls (scene, shadow, UI), triangles, instances, memory, physics step time and moving parts, plus a hint that Ctrl+Shift+F2 opens the engine's own stats. It is one TextLabel, so it costs next to nothing.

### Draw calls and batching

Roblox batches parts that share a mesh and material into few draw calls (instancing and static clustering): before the scenes accounted for this, `town`'s 10.5k parts took 21 draw calls, far below a real map full of distinct imported meshes. So the scenes include **unique meshes**: one growable `EditableMesh` lathe is copied with `CreateEditableMeshAsync(…, {FixedSize = true})`, each copy is reshaped by seeded noise, and `CreateMeshPartAsync` runs for all copies in parallel (it yields about a frame each). Fixed-size copies matter: the device's editable memory budget fits only about 8 growable meshes on a Studio client, but hundreds of fixed-size ones. With 256 unique props, `town` measured 159 draw calls in Studio. Each distinct material is also its own batch, so the scenes use a varied material palette. If `EditableMesh` is unavailable, scenes place fewer unique meshes (`info.unique_meshes` reports how many) and their layout is otherwise unchanged.

### Scenes

Each render scene builds its content on the client (nothing is replicated), then plays a time-based scripted camera path (`CameraType.Scriptable`, Catmull-Rom through key points, parameterised by wall time so every client sees the same view at the same second): 5 s warm-up (not counted) + 30 s measured by default (see launchData for overrides). The character is anchored and hidden, and core UI (chat, player list) is turned off while measuring.

| Scene | Content |
|---|---|
| `town` | 8×8 city blocks: ~260 buildings with window strips in ten wall materials, ~9k parts, 256 unique-mesh props on the kerbs, 144 shadow-casting street lights (a third are SpotLights), trees, 96 walking humanoid NPCs (`Humanoid:MoveTo` round their block), 48 cars driven with `BulkMoveTo`. `ClockTime` 16. Meant to load a client like a busy roleplay server (Brookhaven runs at ~70 FPS in charon) |
| `geometry` | Three variants, each measured separately: 10k, 50k and 200k anchored parts in columns, 30 % with textured materials, 3 % MeshParts cloned round-robin from 200 / 700 / 2300 unique meshes, sized for roughly 300 / 1000 / 3000 scene draw calls, about what busy real games reach (clones of one mesh batch, so the unique count is what adds draw calls; SpecialMesh spheres where `EditableMesh` is unavailable, and `info.mesh_kind` says which), 2 % clones of server-built CSG unions, an overdraw test (48 large half-transparent panes stacked one stud apart at the centre; the camera flies straight through them, so each pixel is shaded up to 48 times, which measures fill rate and transparency sorting rather than part count), and a terrain heightfield. Default lighting |
| `effects` | 160 PointLights + 64 SpotLights, all with shadows, half of them moving; 120 ParticleEmitters; a ScreenGui of 2000 Frames (colour changes every frame) and 1000 TextLabels (text changes every frame). night (`ClockTime` 0) |
| `physics` | Two variants: 1k and 2k unanchored parts (blocks, balls, cylinders in three materials) dropped into a walled pit and thrown around by impulses: 10 kick events per second, each kicking 4 % of the parts with a random velocity change and spin. The whole kick schedule (time, part, impulse) is computed from the seed into a buffer before the scene starts, so nothing random happens while measuring and every run applies the same impulses in the same order. Kicks are applied by elapsed time, not by frame (each frame applies every kick due by then), so a slow client applies the same kicks, batched into fewer frames. The input is identical across runs; the simulation itself isn't bit-identical across clients. `ClockTime` 14, shadows on |
| `luau` | Microbenchmarks. The camera slowly orbits a Luau-logo statue in the lobby, next to a board showing the running benchmark (a few parts and one SurfaceGui updated once per benchmark), so there is something to watch without adding meaningful load. `alloc`: small tables, arrays, closures, string concat/format/builder, buffer read/write. `sched`: coroutine create/resume, yield/resume, wrap, `task.spawn`, `task.defer`, `task.delay(0)`, `task.wait` churn. `bridge`: property get/set, `Instance.new`/`Destroy`, `BindableEvent` fire, CFrame and Vector3 math. `compute`: numeric loop, metatable OOP, recursive calls, `table.sort` |

Microbenchmarks run in batches sized to ~20 ms (one untimed warm-up batch, then 1 s measured) with a `task.wait()` between batches, and report ops/s. `task.delay(0)` and `task.wait` churn use a fixed 2000 threads per batch because they are frame-bound. Scripts run without `--!native`, so the default script mode is what's measured.

`Lighting.Technology` is `RobloxScriptSecurity` (game scripts can neither read nor write it), so the lighting technology is a property of the place, not of a scene: the place uses Future for every scene. Scenes only change `GlobalShadows` and `ClockTime`.

### Metrics

Frame times are `os.clock()` deltas between `RenderStepped` callbacks during the measured window.

| Field | Meaning |
|---|---|
| `fps_avg` | Frames ÷ measured seconds |
| `low1_fps` | 1000 ÷ the mean frame time of the slowest 1 % of frames |
| `p50_ms`, `p99_ms`, `max_ms` | Frame-time percentiles |
| `stats` | `Stats` values sampled at the end of the window, where the client exposes them: `memory_mb`, `instances`, `primitives`, `draw_calls`, `triangles`, `shadow_draw_calls`, `ui_draw_calls`, `render_cpu_ms`, `render_gpu_ms`, `heartbeat_ms`, `physics_step_ms` |
| `info` | What the scene built (part, light, NPC counts and so on) |

Per-scene numbers lead. The overall score is the geometric mean of per-scene FPS over the render scenes that ran, where `geometry`'s FPS is the geometric mean of its three variants. The `luau` scene is reported separately (ops/s per benchmark, and a geometric mean per group on screen).

### Output

The client prints one line per event, `STYX ` followed by JSON (`HttpService:JSONEncode` works with HTTP requests disabled). In the web client a script's `print()` is logged as `… [FLog::CreatorOutput] STYX {…}` (checked in charon), and charon copies these into `--timeline` as `styx` events. Other clients write them to their own log files, with their own line prefix. Every event has `event`, `t` (client `os.clock()`), `suite`, `suite_version`, `run` and `client`:

| `event` | Fields |
|---|---|
| `hello` | `mode`, `scenes`, `seed`, `warmup_s`, `measure_s`, `standard` (default seed and timings), `from_launch_data`, `client_version` (`version()`), `place_id`, `place_version`, `quality` (`UserGameSettings.SavedQualityLevel`), `resolution` `[w, h]`, `touch`, `keyboard`, `ten_foot`, `since_first_frame_s` |
| `run_start` | Same as `hello`, when the scenes start |
| `scene_build`, `scene_start` | `scene`, `variant`; `scene_start` adds `build_ms` |
| `scene_result` | `scene`, `variant`, the metrics above, `build_ms`, `info`, `stats` |
| `luau_result` | `group`, `name`, `ops_per_s`, `ops`, `seconds` |
| `fps_series` | `fps`: frames in each whole second since the first `RenderStepped` the script saw (the cold-start ramp) |
| `summary` | `scene_fps` (per scene), `score` |
| `done` | |

An on-screen results panel shows the same numbers at the end.

### launchData

The server reads `Player:GetJoinData().LaunchData` and hands the raw string to the client in the `StyxLaunch` player attribute. It's JSON:

```json
{"mode": "auto", "run": "20261206-1", "client": "charon", "scenes": ["town", "geometry", "effects", "physics", "luau"], "seed": 20261206, "warmup_s": 5, "measure_s": 30}
```

| Field | Meaning |
|---|---|
| `mode` | `auto`: run the scenes straight away. `manual`: show the Start/Roam menu |
| `run`, `client` | Labels copied into every event |
| `scenes` | Which scenes to run, in order (default: all) |
| `seed` | Seed every scene's generators derive from (default 20261206) |
| `warmup_s`, `measure_s` | Warm-up and measured seconds per render scene (defaults 5 and 30; clamped to 0–120 and 1–600) |

Results from another seed or other timings are only comparable with each other: events carry `standard: false` and the results panel marks the score non-standard. The microbenchmarks keep their own fixed timings and data.

Without launchData the menu shows a 15 s countdown and then runs every scene. The menu has Seed, Warm-up and Measure fields prefilled with the current values; editing a field or pressing Roam cancels the countdown, and Start uses what was typed (invalid entries keep the previous value). Roam builds `town` and lets you walk around it with the normal camera; its Menu button tears it down again. Invalid fields fall back to the defaults.

With charon:

```
just player run --window --cache .cache --cookie-file .secrets/roblosecurity --place <id> \
    --mute --launch-data '{"mode":"auto","client":"charon","scenes":["luau"]}'
```

### Building and publishing

`just bench-place` builds `.cache/styx/styx.rbxl`. Open it in Studio and publish it to its own experience. Rojo sets `Workspace.StreamingEnabled = false`, `HttpService.HttpEnabled = false` and `Lighting.Technology = Future`; check the rest by hand before every publish:

- [ ] Game Settings → Places/Basic Info: **max players 1**
- [ ] Workspace → **StreamingEnabled off**
- [ ] Game Settings → Security: **Allow HTTP Requests off**
- [ ] Game Settings → Security: **Allow Mesh / Image APIs on** (otherwise `geometry` falls back to SpecialMesh spheres; `info.mesh_kind` says which ran)
- [ ] Workspace: only `Lobby` and `SpawnLocation` (delete a template `Baseplate`: it sits where the scenes build)
- [ ] Lighting: **Technology = Future** (set by the project file), other properties default
- [ ] Avatar settings left at defaults (the character is hidden during runs)
- [ ] Bump `SUITE_VERSION` in `bench/src/shared/Config.luau` whenever a scene changes in a way that makes results incomparable

The `just bench-*` recipes default to Brookhaven until the place is published; then they switch to the Styx place. The charon app's own default place stays Brookhaven.
