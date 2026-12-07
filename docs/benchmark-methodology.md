# Cross-client benchmark methodology

How Styx results from different Roblox clients are produced and compared, so anyone can reproduce or challenge them. The place itself (scenes, metrics, `STYX {json}` events) is described in [benchmarking.md](benchmarking.md). The harness is `scripts/js/bench-harness.mjs`, run through `just bench-compare`.

## Rules

1. **Same place, same parameters.** Every client joins the published Styx place (`88977160148247`) with the default seed and timings (`standard: true`). A run with other parameters is marked non-standard and isn't mixed into standard tables.
2. **Same display.** Every client runs inside a nested `gamescope` at the run's resolution (1920×1080 by default), so compositor scaling, window decorations and window-size clamping (KWin, for one, clamps requested sizes) are the same for all. Without gamescope (`--no-gamescope`) the run is marked non-standard.
3. **Uncapped by default.** The main table is uncapped: charon with `--present-mode immediate`, Chromium with `--disable-frame-rate-limit --disable-gpu-vsync`, Weblox with `WEBLOX_PRESENT_MODE=immediate`, and gamescope with `--immediate-flips` at a 1000 Hz nested refresh. `--vsync` runs a separate vsync table; the two are never mixed.

   The engine has its own frame-rate target too: 60 FPS by default, and the web client (charon, Chromium, Weblox) stops at 240 whatever the target; neither `FFlagTaskSchedulerLimitTargetFpsTo2402` nor the in-game Maximum Frame Rate setting lifts it. So every client runs with `DFIntTaskSchedulerTargetFps=240`, the same ceiling for all:

   | Client | How the target gets in |
   |---|---|
   | charon | `--max-fps 240` |
   | Chromium | The harness rewrites the web client's settings response (`clientsettingscdn…/WebClientApp`) over CDP (logged per pass in `uncap.log`) |
   | Weblox | `WC_SETTINGS`: Weblox's own default settings plus the flag |
   | Sober, Mocktail, Cordial | Only from the client's own flag file (Sober's `config.json` `fflags`, Mocktail's `fflags.json`, each Cordial profile's `flags.json`). The harness reads these but never edits them. A higher target counts as long as `FFlagTaskSchedulerLimitTargetFpsTo2402` stays on, which clamps it to 240 |

   A client without the shared target still runs. It is marked † in every table, with the reason in the Clients table. A scene where every client sits at 240 can't tell them apart, so the scenes are sized to stay below it.
4. **Each client on its best settings.** No client is handicapped to make another look good. Weblox, for example, runs its latest published bundle, unmodified (`just bench-weblox-fetch`), at the run's resolution, in its immediate present mode.
5. **Muted.** Audio is produced but not played: charon `--mute`, Chromium `--mute-audio`, Weblox SDL's `dummy` audio driver (which still consumes audio in real time). Sober, Mocktail and Cordial play audio as configured; mute them in their own settings.
6. **Same account.** Every client is signed in to the same 16+ age-verified account (Styx needs it). charon and Weblox read the cookie from `.secrets/roblosecurity`. Chromium gets it from that file over CDP, into a throwaway profile. Sober, Mocktail and Cordial use their own sign-in.

## Passes

Each client gets one **warm-up launch** that is thrown away, then **3 measured launches** (`--passes N`). Every pass is a fresh launch and join. The reported number is the **median** of the passes.

- **Why fresh launches, not 3 loops in one session:** a median is only meaningful over independent samples. In one session, later loops inherit the first one's heap growth, GC pressure, leaked instances and GPU memory, and the same server instance, and clients degrade at different rates. Separate joins also capture variance between joins (server instance, join timing, asset streaming) that users actually see.
- **Why a warm-up launch:** it downloads Styx's assets and compiles most shaders for every client, so no client loses pass 1 to a cold cache the others didn't have.
- **Interleaving:** the warm-up round runs every client first. The measured passes then run in rounds, one launch per client per round, and the starting client rotates each round. Slow drift (thermals, server load, time of day) is spread over every client instead of hitting whichever runs last.

## Start-up

Steady-state frame rate and start-up are different measurements, so they are reported separately:

- **Warm start**, every pass: wall time from launching the client to the place's `hello` event, plus the per-second `fps_series` ramp the place records.
- **Cold start**, opt-in (`--cold`): each pass starts from empty caches, for clients where those can be cleared safely. That means charon (a temporary cache with no CDN assets or OPFS, as `just bench-coldstart` does) and Chromium (a new throwaway profile per pass). The harness doesn't wipe Sober, Mocktail, Cordial or Weblox data; those runs are labelled warm.

## Replication scene

`replication` measures the client-side cost of replication. **It does not measure ping or network latency**, which depend on the server region and the connection, not the client. A steady stream costs every client too little to tell them apart (the server keeps each player's stream to about 50 KB/s), so the variants that count are bursts: a few thousand parts parented at once (`parts`) and a volley of reliable events (`events`). Each burst's **stall** is the frame time above the client's own quiet baseline, summed over the burst. It is measured against the client's own baseline, so a client that is slower in general isn't charged for it twice. How long a burst takes to arrive also depends on bandwidth, so it is shown as context. `stream` (a busy game's steady traffic) is context too: payload rate, unreliable loss and frame times, so a throttled or lossy client can be spotted. Ping is recorded and never scored. The scene is reported in its own table and left out of the overall score.

## Clients

| Client | Launch | launchData | Where STYX lines come from |
|---|---|---|---|
| charon | `charon-player run --window --launch-data … --timeline … --mute` (profiling build) | yes | `styx` events in its `--timeline` |
| Chromium | a Chromium-based browser (`--chromium-bin`, else `chromium`/`google-chrome-stable` on `PATH`, else the `org.chromium.Chromium` Flatpak), throwaway profile, `--kiosk`, opened over CDP at `play.roblox.com/games/start?placeId=…&launchData=…` | yes | console messages of every target (page, iframes, workers) over CDP |
| Sober, Mocktail, Cordial | `flatpak run <app> roblox://experiences/start?placeId=…&launchData=…` | yes | every log file the client writes after launch (Sober: `sober_logs/`; others: anything under `~/.var/app/<app>/`), plus the process output |
| Weblox | `weblox --place-id …` with `WC_COOKIE_FILE`, `WC_WINDOW_SIZE`, `WEBLOX_PRESENT_MODE` | **no** (it never calls `set_launch_params`) | its stderr (`[log ] … STYX {…}`) |

Without launchData, Styx waits out its 15 s menu countdown and then runs the full default suite. So Weblox always runs every scene, and its events carry no run or client label; the harness labels them from its own records. Lines scraped twice (from the process output and a log file) are deduplicated.

A pass fails when no `hello` arrives within `--hello-timeout` (300 s: not signed in, join failed, or the log wasn't found), when the client exits early, or when `done` doesn't arrive within `--run-timeout`. Failed passes are kept in the raw data and left out of the medians. The summary shows `passes_ok / passes_total`.

## Output

Raw data stays local, in `${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-compare/`. It is never committed:

- `run.json`: options, client versions and notes, and machine metadata.
- `<client>/<warmup|pass-N>/`: `styx.jsonl` (every event), `pass.json` (status, warm-start time), `client.log` (process output), plus `timeline.jsonl` (charon), `console.log` (Chromium) or `engine-N.log` (copies of the client's own logs, listed in `client-logs.txt`).
- `summary.json` and `summary.md`: medians per client and scene, and the report.

Machine metadata recorded with each run: CPU model and threads, memory, GPUs with driver and driver version (from `vulkaninfo --summary`, else `lspci`), kernel, distribution, desktop session, gamescope version, Node version and charon commit. The place adds client version, graphics quality, resolution, `suite_version` and `standard` to every event. Hostnames and user names are not recorded.

At the end of a run, the harness asks whether to save the curated summary to `bench/results/<date>-<cpu>_<gpu>-<WxH>-<uncapped|vsync>/` (`summary.json` and a `README.md` report). `--save` and `--no-save` answer in advance. With `--json` or no terminal, it doesn't save unless `--save` is given. `just bench-report <run dir>` rebuilds the summary from the raw data and offers the same save.

`--json` prints one JSON object per line on stdout (`run_start`, `client_ready`, `client_skipped`, `pass_start`, `hello`, `scene_result`, `pass_done`, `pass_failed`, `summary`, `saved`, `save_skipped`, `error`) and nothing else, for agents and scripts. The exit status is non-zero on errors.

## Reading the tables

- Compare only tables with the same suite version, resolution, cap mode and `standard` flag.
- The score is the geometric mean of per-scene FPS over `town`, `geometry` (the geometric mean of its three tiers), `effects` and `physics`, computed from the per-scene medians. `replication` and `luau` are reported on their own.
- Average FPS hides stutter: read the 1 % low and p99/max frame-time columns too.
- A client's own scheduler or compositor can cap it below the refresh rate even when uncapped. If a column sits exactly at a common refresh rate (60, 120, 144, 165, 180, 240 Hz), check the client's settings before drawing conclusions.
