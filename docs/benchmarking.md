# Benchmarking and profiling

Styx is charon's benchmark suite. It has three parts: the host side (the `charon-player` flags and `just bench-*` recipes used to find where frame time goes), the Styx place in `bench/`, which any client can join, and the cross-client harness (`just bench-compare`), described with its methodology in [benchmark-methodology.md](benchmark-methodology.md).

## Recipes

| Recipe | Does |
|---|---|
| `just bench-tools` | Check samply, perf and tracy; print install hints. Installs nothing |
| `just bench-run [place] [seconds]` | 1920×1080, uncapped (`--present-mode immediate`), with `--timeline` and `--import-timing` |
| `just bench-coldstart [place] [seconds]` | The same run twice on a fresh cache: first with no CDN assets or OPFS (cold), then again (warm) |
| `just bench-profile [place] [seconds]` | `bench-run` under `samply record`, with `--wasm-profiler perfmap` |
| `just bench-tracy [place] [seconds]` | `bench-run` built with `--features tracy`, streaming spans to the Tracy profiler |
| `just bench-setup <client>` | Opens a client in the Styx place in manual mode to set its in-game Maximum Frame Rate (240) and graphics once |
| `just bench-compare [options]` | Styx in several clients, each window forced to the run's size by a KWin rule, median of 3 passes; see [benchmark-methodology.md](benchmark-methodology.md) |
| `just bench-report RUN_DIR` | Rebuild a `bench-compare` summary and offer to save it to `bench/results/` |
| `just bench-env` | Print the machine metadata recorded with cross-client runs |
| `just bench-weblox-fetch` | Download the latest published Weblox bundle for `bench-compare` |
| `just bench-game [options]` | charon vs Sober in a real game (default Brookhaven RP), frame times from MangoHud, median of 3 alternating passes; see [Real-game comparisons](#real-game-comparisons) |

The `bench-run`, `bench-coldstart`, `bench-profile` and `bench-tracy` recipes build the `profiling` cargo profile (release + line tables) and write to `${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-<kind>/`: `timeline.jsonl`, `player.log` and, for `bench-profile`, `profile.json.gz` (`samply load` it). The default place is Styx (`88977160148247`). Because Styx is rated 16+ under Roblox's age-verification requirement, joins can fail on unverified accounts; pass another place ID (such as `4924922222` for Brookhaven) to override it.

`node scripts/js/timeline-summary.mjs [--skip S] [--imports N] timeline.jsonl...` prints start-up milestones, the ramp from first frame to 90 % of steady FPS, steady-state frame statistics (ticks after first frame + S seconds, default 10) and the imports with the most total time.

`--window-size` is a request: a tiling or maximizing compositor (KWin did) may still clamp it, and the timeline's `surface` event records the real size. Cross-client runs pin it with a KWin window rule.

`bench-coldstart` builds a temporary cache that links the compiled module and client files from `.cache` but has no `assets/` and no `opfs/`, so the cold run downloads every CDN asset like a first launch. The warm run reuses that cache.

## `charon-player run` flags

| Flag | Effect |
|---|---|
| `--max-fps default\|N` | Sets the in-game Maximum Frame Rate in the engine's saved settings (`FramerateCap` under `<cache>/opfs/`) before launch. `default` leaves the saved setting alone (60 unless changed in-game). The engine stops at 240, and ignores `DFIntTaskSchedulerTargetFps` from local overrides. A fresh cache has no saved settings yet, so it applies from the second launch. Styx comparisons use `--max-fps 240` |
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

Roblox batches parts that share a mesh and material into few draw calls (instancing and static clustering): before the scenes accounted for this, `town`'s 10.5k parts took 21 draw calls, far below a real map full of distinct imported meshes. So the server builds a seeded pool of 2,400 **unique CSG unions** in parallel (`ReplicatedStorage.StyxTemplates`, from `Config.SEED`, taking ~5 s on server start), and scenes clone distinct meshes from that pool. Server-built unions draw 1:1 and keep the count identical on every client, unlike `EditableMesh`, which is capped by a per-device memory budget. Each distinct material is also its own batch, so the scenes use a varied material palette. In Studio, `town` measured 876 total draw calls (63 scene + 807 shadow), and `geometry` measured 351 / 1,216 / 4,768 across its three tiers.

### Scenes

Each render scene except `replication` builds its content on the client (nothing is replicated), then plays a time-based scripted camera path (`CameraType.Scriptable`, Catmull-Rom through key points, parameterised by wall time so every client sees the same view at the same second): 5 s warm-up (not counted) + 30 s measured by default (see launchData for overrides). The character is anchored and hidden, and core UI (chat, player list) is turned off while measuring.

| Scene | Content |
|---|---|
| `town` | 8×8 city blocks: ~260 buildings with window strips in ten wall materials, ~9k parts, 256 unique-mesh props on the kerbs, 144 shadow-casting street lights (a third are SpotLights), trees, 1,000 walking humanoid NPCs (`Humanoid:MoveTo` round their block), 160 cars driven with `BulkMoveTo`. `ClockTime` 16. The load comes from the crowd: more street lights don't add cost, because the engine draws shadows for a capped number of lights (an 11×11 town with 264 lights still ran at 240 in Sober, with the same ~800 shadow draws), and a bigger city pushes the camera further out. `BLOCKS` stays even so a street runs under the camera's street-level pass |
| `geometry` | 200k anchored parts by default (10k and 50k are profiling-only, see [Variants](#variants)), each variant measured separately in columns, 30 % with textured materials, 5 % clones drawn round-robin from 200 / 700 / 2300 unique meshes in the server-built CSG union pool (clones of one mesh batch, so the unique count is what adds draw calls), an overdraw test (48 large half-transparent panes stacked one stud apart at the centre; the camera flies straight through them, so each pixel is shaded up to 48 times, which measures fill rate and transparency sorting rather than part count), and a terrain heightfield. Default lighting |
| `effects` | 160 PointLights + 64 SpotLights, all with shadows, half of them moving; 120 ParticleEmitters; a ScreenGui of 2000 Frames (colour changes every frame) and 1000 TextLabels (text changes every frame). night (`ClockTime` 0) |
| `physics` | 2k unanchored parts by default (1.5k is profiling-only) (blocks, balls, cylinders in three materials) dropped into a walled pit and thrown around by impulses: 10 kick events per second, each kicking 4 % of the parts with a random velocity change and spin. The whole kick schedule (time, part, impulse) is computed from the seed into a buffer before the scene starts, so nothing random happens while measuring and every run applies the same impulses in the same order. Kicks are applied by elapsed time, not by frame (each frame applies every kick due by then), so a slow client applies the same kicks, batched into fewer frames. The input is identical across runs; the simulation itself isn't bit-identical across clients. `ClockTime` 14, shadows on |
| `replication` | Two variants by default (`stream` is profiling-only). `parts` and `events` are bursts: a few thousand parts parented in one step, or a volley of reliable events, a few times per run; each burst's stall (frame time above the client's quiet baseline) is the result. `stream` is a busy game's steady traffic (40–50 KB/s). **It measures the client-side cost of replication, not ping or network latency**, which depend on the server region and the ISP. See below |
| `luau` | Microbenchmarks. The camera slowly orbits a Luau-logo statue in the lobby, next to a board showing the running benchmark (a few parts and one SurfaceGui updated once per benchmark), so there is something to watch without adding meaningful load. `alloc`: small tables, arrays, closures, string concat/format/builder, buffer read/write. `sched`: coroutine create/resume, yield/resume, wrap, `task.spawn`, `task.defer`, `task.delay(0)`, `task.wait` churn. `bridge`: property get/set, `Instance.new`/`Destroy`, `BindableEvent` fire, CFrame and Vector3 math. `compute`: numeric loop, metatable OOP, recursive calls, `table.sort` |

Microbenchmarks run in batches sized to ~20 ms (one untimed warm-up batch, then 1 s measured) with a `task.wait()` between batches, and report ops/s. `task.delay(0)` and `task.wait` churn use a fixed 2000 threads per batch because they are frame-bound. Scripts run without `--!native`, so the default script mode is what's measured.

`Lighting.Technology` is `RobloxScriptSecurity` (game scripts can neither read nor write it), so the lighting technology is a property of the place, not of a scene: the place uses Future for every scene. Scenes only change `GlobalShadows` and `ClockTime`.

### The `replication` scene

This scene doesn't benchmark ping or raw network latency. Those depend on the server region and the connection, not the client. It measures what replication costs the client: deserializing packets, building instances, applying DataModel changes, and dispatching signals and remote events.

A steady stream doesn't show that cost. The server keeps each player's stream to about 50 KB/s, which every client applies within a sliver of a frame, so a steady-traffic scene sat at the frame-rate ceiling on every client. The cost shows when a lot arrives at once, as when a map chunk loads or a round starts. So comparisons run only the bursts; the steady stream is kept for profiling.

It is the only scene with server-built content (`bench/src/server/Replication.luau`, with the shared contract in `bench/src/shared/Replication.luau`). The server makes three remotes at start-up, in `ReplicatedStorage.StyxReplication`: `Control` (RemoteEvent), `Stream` (RemoteEvent) and `Fast` (UnreliableRemoteEvent). It sends nothing until the client fires `Control("start", variant, seed, durationS)`, and stops on `Control("stop")`, destroying everything and replying `stopped`. The client waits for that reply before the next scene, so no other scene sees any of this traffic. The server also stops on its own 30 s after the requested duration, and when the player leaves.

Everything replicated sits 9,000 studs behind the lobby camera, so it is never drawn. The camera orbits the Luau statue as in `luau`, and the board beside it shows the live numbers. GPU load stays near zero, so frame time reflects the replication work.

#### Bursts: `parts` and `events`

On `start`, the server builds the burst from the run seed. `Control("burst", variant, n)` sends it at once, labelled with the client's burst number `n`. The client numbers its bursts, the server ignores a request for another variant's session, and the client cancels its burst loop when the scene ends: a stray request from the `parts` scene once landed in the `events` session and shifted every later `events` burst by one, so none of them ever matched. The server's `sent` acknowledgement must carry the exact burst number:

| Variant | One burst |
|---|---|
| `parts` | A clone of a prebuilt model of 3,000 anchored parts (seeded sizes, colours, materials and rotations), parented into `Workspace.StyxReplicationWorld` in one step. Every 4th part carries three attributes (number, string, Vector3) and every 8th a tag. `Control("clear")` destroys it again |
| `events` | 1,000 reliable `Stream` events fired in one server frame, each with its burst number, index, the burst's event count, and 8 table records (so it loads both per-event dispatch and decoding). Reliable events queue behind the per-player bandwidth; 500 × 4 records arrived in about 0.13 s on a live server. Sized so a fast client's stall stands clear of the metric's noise floor (positive frame-time jitter summed over the arrival window, about 1–3 ms): at 500 × 4 charon's stall was 0.9 ms. Guardrails: no timeouts on any client and at least 10 bursts per measured window |

Both sizes are provisional until calibrated on a live server.

Each cycle, the client:

1. Records frame times for 1 s while nothing is arriving. Their median is the **baseline**, the client's own quiet frame time.
2. Asks for a burst and records every frame until all of it has arrived (`DescendantAdded` count for `parts`, event count for `events`), plus 0.5 s. A burst that hasn't fully arrived after 10 s is counted as timed out.
3. For `parts`, asks the server to clear the model and waits until it's gone, so its removal doesn't land in the next baseline.

The handlers do what a game's would: read every part's attributes and tags as it arrives, decode every event's records. Bursts requested during warm-up aren't counted. The result's `metrics` has the medians over the measured bursts:

| Field | Meaning |
|---|---|
| `excess_ms` | **Stall**: the sum, over the burst's frames, of frame time above the baseline. The main number; lower is better. Median over bursts that fully arrived (so is `hitch_ms`); nil if none did |
| `hitch_ms` | The longest single frame during the burst |
| `apply_ms` | First part or event to last. Also depends on bandwidth, so it is context |
| `total_ms` | Request to last, including the round trip. Context |
| `baseline_ms` | The quiet frame time the stall is measured against |
| `bursts`, `timed_out` | Bursts measured, and how many didn't fully arrive in time |
| `arrived_pct` | Median share of a burst that had arrived when it finished or timed out: below 100 means late or lost traffic, not a slow client |
| `server_acked`, `stray_events` | Bursts whose server acknowledgement (`sent`, fired on `Control` right after the burst) arrived, and burst events that arrived for an earlier burst. A timed-out burst with its acknowledgement but no events means the client didn't receive them |
| `latest_event_ms` | Latest any burst event arrived after its burst was requested, late ones included: shows the real delivery time when bursts time out |

`info` has the burst sizes from the server, and `server.bursts`, the number of bursts it sent.

#### Steady stream: `stream`

About a busy game's traffic, roughly 40–50 KB/s received. Every write comes from one `Random` seeded with the run seed, in a fixed order per tick. Ticks run at 20 Hz on the server's Heartbeat, catching up at most 3 ticks after a slow frame. That is about the rate Roblox replicates property changes at, so faster writes would only be coalesced. Per tick:

| Path | `stream` |
|---|---|
| Anchored pool parts | 200 |
| `CFrame` / `Color` / `Size` / `Transparency` writes | 40 / 8 / 4 / 8 |
| Parts created (each destroyed 20 ticks later) | 2 |
| Attribute writes (number, string, boolean, Vector3, Color3) over 40 `Configuration` holders | 16 |
| Tags added on pool parts (oldest removed at the same rate) | 4 |
| Reliable `Stream` messages (small mixed table) | 1 |
| Reliable burst every 20 ticks (32-record table, 1 KiB string or 1 KiB buffer, cycling) | 4 |
| `Fast` unreliable buffers, paced by elapsed time, at most two per server frame (u32 sequence, f64 server clock, seeded bytes) | 30 Hz × 512 B |
| Server-owned unanchored balls in a walled box (`SetNetworkOwner(nil)`), impulses | 12, 1 |

Unreliable payloads stay under Roblox's 1,000-byte limit, and seeded bytes don't compress, so the size on the wire is close to the payload size. The client listens the way a game would: `Changed` on every replicated part, `AttributeChanged` on the holders, `CollectionService` added/removed signals for the tags, and handlers that decode every remote payload. Its `metrics` cover the measured window:

| Field | Meaning |
|---|---|
| `data_recv_kbps`, `data_send_kbps`, `physics_recv_kbps`, `physics_send_kbps` | Means of `Stats.DataReceiveKbps` etc., sampled twice a second (the engine reports kilobytes per second) |
| `payload_kbps` | Remote payload decoded per second in KB (1,000 bytes): `reliable_bytes_per_s` + `unreliable_bytes_per_s`. The scene's own count, so it works where `Stats` reads 0 |
| `network_ping_ms` | Mean `GetNetworkPing()`, as context only. Not scored |
| `reliable_events_per_s`, `reliable_bytes_per_s` | `Stream` events handled, and their approximate decoded payload size (exact for strings and buffers; estimated per field for tables) |
| `unreliable_per_s`, `unreliable_bytes_per_s` | `Fast` packets received |
| `unreliable_loss_pct`, `unreliable_out_of_order_pct` | From the sequence numbers: packets missing from the received range, and packets that arrived after a later one |
| `instances_added_per_s`, `instances_removed_per_s` | Descendants added to and removed from the replicated world |
| `property_changes_per_s`, `attribute_changes_per_s`, `tag_changes_per_s` | `Changed`, `AttributeChanged` and tag signals fired on the client |

`info` has the pool sizes from the server, and `server`: what the server sent over the whole scene (`ticks`, `reliable_sent`, `unreliable_sent`, `property_writes`, `attribute_writes`, `tag_changes`, `spawned`). It has `error` when the server didn't start or didn't confirm the stop.

In a Studio playtest (server and client in one process), `Stats.DataReceiveKbps` and `PhysicsReceiveKbps` read 0 on both sides, and the client's `DataSendKbps` tracks the incoming traffic instead. charon on a live server also reads 0 for `DataReceiveKbps`, so `payload_kbps` is the rate to compare; the `Stats` fields are context. On 2026-12-07 the scene's own counts in Studio matched the server's send counts: 30 unreliable packets/s, 0 % loss, about 20 KB/s of remote payload before property replication.

### Metrics

Frame times are `os.clock()` deltas between `RenderStepped` callbacks during the measured window.

| Field | Meaning |
|---|---|
| `fps_avg` | Frames ÷ measured seconds |
| `low1_fps` | 1000 ÷ the mean frame time of the slowest 1 % of frames |
| `p50_ms`, `p99_ms`, `max_ms` | Frame-time percentiles |
| `stats` | `Stats` values sampled at the end of the window, where the client exposes them: `memory_mb`, `instances`, `primitives`, `draw_calls` (total: scene + shadow + UI, what the engine's Ctrl+Shift+F2 stats count; shadow passes, one per shadow-casting light, often outnumber the scene pass), `scene_draw_calls`, `triangles`, `shadow_draw_calls`, `ui_draw_calls`, `render_cpu_ms`, `render_gpu_ms`, `heartbeat_ms`, `physics_step_ms` |
| `info` | What the scene built (part, light, NPC counts and so on) |
| `metrics` | `replication` only: burst stalls, or the steady stream's traffic; see above |

Per-scene numbers lead. The overall score is the geometric mean of per-scene FPS over the render scenes that ran, where a scene with several variants counts the geometric mean of the variants that ran. `replication` is left out of the score and reported on its own (its frame rate also depends on how steadily the server sends), and so is `luau` (ops/s per benchmark, and a geometric mean per group on screen).

### Output

The client prints one line per event, `STYX ` followed by JSON (`HttpService:JSONEncode` works with HTTP requests disabled). In the web client a script's `print()` is logged as `… [FLog::CreatorOutput] STYX {…}` (checked in charon), and charon copies these into `--timeline` as `styx` events. Other clients write them to their own log files, with their own line prefix. Every event has `event`, `t` (client `os.clock()`), `suite`, `suite_version`, `run` and `client`:

| `event` | Fields |
|---|---|
| `hello` | `mode`, `scenes`, `seed`, `warmup_s`, `measure_s`, `all_variants`, `standard` (default seed, timings and variants), `from_launch_data`, `client_version` (`version()`), `place_id`, `place_version`, `quality` (`UserGameSettings.SavedQualityLevel`), `resolution` `[w, h]`, `touch`, `keyboard`, `ten_foot`, `since_first_frame_s` |
| `run_start` | Same as `hello`, when the scenes start |
| `scene_build`, `scene_start` | `scene`, `variant`; `scene_start` adds `build_ms` |
| `scene_result` | `scene`, `variant`, the metrics above, `build_ms`, `info`, `stats`, and `metrics` for `replication` |
| `luau_result` | `group`, `name`, `ops_per_s`, `ops`, `seconds` |
| `fps_series` | `fps`: frames in each whole second since the first `RenderStepped` the script saw (the cold-start ramp) |
| `summary` | `scene_fps` (per scene), `score` |
| `done` | |
| `part` | `id`, `i`, `n`, `chunk`: one piece of an event too long for one log line (over 700 characters of JSON; the web client cuts lines at about 970). Join the `chunk`s of one `id` in order of `i` and decode the result as the original event. Parts carry no `suite` or `run` fields |

An on-screen results panel shows the same numbers at the end.

### launchData

The server reads `Player:GetJoinData().LaunchData` and hands the raw string to the client in the `StyxLaunch` player attribute. It's JSON. Some clients pass a deep link's launchData on still percent-encoded (Sober does), so the client decodes it once more when it doesn't parse as JSON; a value that still doesn't parse is logged (first 120 characters) and the defaults run:

```json
{"mode": "auto", "run": "20261206-1", "client": "charon", "scenes": ["town", "geometry", "effects", "physics", "replication", "luau"], "seed": 20261206, "warmup_s": 5, "measure_s": 30}
```

| Field | Meaning |
|---|---|
| `mode` | `auto`: run the scenes straight away. `manual`: show the Start/Roam menu |
| `run`, `client` | Labels copied into every event |
| `scenes` | Which scenes to run, in order (default: all) |
| `seed` | Seed every scene's generators derive from (default 20261206) |
| `warmup_s`, `measure_s` | Warm-up and measured seconds per render scene (defaults 5 and 30; clamped to 0–120 and 1–600) |
| `variants` | `"all"` runs every variant of each scene (profiling); omitted, only the comparison variants run |

Results from another seed, other timings or `"variants": "all"` are only comparable with each other: events carry `standard: false` and the results panel marks the score non-standard. The microbenchmarks keep their own fixed timings and data.

Without launchData the menu shows a 15 s countdown and then runs every scene. The menu has Seed, Warm-up and Measure fields prefilled with the current values; editing a field or pressing Roam cancels the countdown, and Start uses what was typed (invalid entries keep the previous value). Roam builds `town` and lets you walk around it with the normal camera; its Menu button tears it down again. Invalid fields fall back to the defaults.

With charon:

```
just player run --window --cache .cache --cookie-file .secrets/roblosecurity --place 88977160148247 \
    --mute --launch-data '{"mode":"auto","client":"charon","scenes":["luau"]}'
```

### Variants

Some scenes come in sizes. By default, and in every cross-client comparison, only the heaviest runs: `geometry 200k`, `physics 2k` and the `replication` bursts (`parts`, `events`). The lighter sizes (`geometry 10k` and `50k`, `physics 1.5k`, `replication stream`) are **for profiling charon, not for comparing clients**: the light sizes sit at or near the 240 FPS cap on fast clients, so they can't tell clients apart, but next to the heavy size they show how charon's frame time scales with load (a fixed cost per frame versus a cost per part or message). Run them with `"variants": "all"`; such runs are marked non-standard. Don't put their numbers in a comparison table.

```
just bench-run 88977160148247 900 --launch-data '{"mode":"auto","client":"charon","variants":"all"}'
```

### Building and publishing

For live editing, `just bench-rojo start` runs `rojo serve` for `bench/` in a supervised tmux session (restarted on crash; `status`, `watch`, `logs`, `events`, `stop`), then press Connect in Studio's Rojo plugin. Reconnect after any restart.

`just bench-place` builds `.cache/styx/styx.rbxl`. Open it in Studio and publish it to its own experience. Rojo sets `Workspace.StreamingEnabled = false`, `HttpService.HttpEnabled = false` and `Lighting.Technology = Future`; check the rest by hand before every publish:

- [ ] Game Settings → Places/Basic Info: **max players 1**
- [ ] Workspace → **StreamingEnabled off**
- [ ] Game Settings → Security: **Allow HTTP Requests off**
- [ ] Workspace: only `Lobby` and `SpawnLocation` (delete a template `Baseplate`: it sits where the scenes build)
- [ ] Lighting: **Technology = Future** (set by the project file), other properties default
- [ ] Avatar settings left at defaults (the character is hidden during runs)
- [ ] Bump `SUITE_VERSION` in `bench/src/shared/Config.luau` whenever a scene changes in a way that makes results incomparable

The `just bench-*` and dev recipes (`just engine`, `just play`) default to Styx (`88977160148247`). The charon app's own default place stays Brookhaven.

## Real-game comparisons

Styx needs a place that prints `STYX` lines, so a real game is measured from outside instead: `just bench-game` (`scripts/js/bench-game.mjs`) launches charon and Sober alternately in a place (default Brookhaven RP, `4924922222`) with the avatar idle at spawn, and logs every presented frame with MangoHud's Vulkan layer in both. Sober gets it through the `org.freedesktop.Platform.VulkanLayer.MangoHud` Flatpak extension (install the branch matching Sober's runtime with `flatpak install --user flathub org.freedesktop.Platform.VulkanLayer.MangoHud//<branch>`); charon loads that extension's library on the host. Average FPS and 1 % low are taken over `--measure` seconds (default 60) ending 10 s before the client is stopped, and the median of `--passes` (default 3) is reported. Options: `--place`, `--clients charon,sober`, `--seconds`, `--measure`, `--size`, `--position X,Y` (put the windows on another monitor, at its origin in the desktop layout), `--charon-env K=V` (for example `CHARON_LLVM_HOT_PROFILE=…`), `--charon-arg`.

- MangoHud stops logging with `no_display`, so a small FPS-only HUD stays on screen. Shift+F2 toggles logging: don't press it during a pass (a cut-short log is rejected).
- A new Sober launch while the previous instance is still exiting quits at once, so a pass waits for Sober to be gone before the next starts.
- Sober warns that a third-party Vulkan layer makes it recreate its Vulkan device at some performance cost, so its numbers can read low.
- Each pass joins a different live server: treat differences under ~5 % as noise.

