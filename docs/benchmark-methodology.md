# Cross-client benchmark methodology

How Styx results from different Roblox clients are produced and compared, so anyone can reproduce or challenge them. The place itself (scenes, metrics, `STYX {json}` events) is described in [benchmarking.md](benchmarking.md). The harness is `scripts/js/bench-harness.mjs`, run through `just bench-compare`.

## Rules

1. **Same place, same parameters.** Every client joins the published Styx place (`88977160148247`) with the default seed, timings and variants (`standard: true`). A run with other parameters is marked non-standard and isn't mixed into standard tables.

   **Only the heaviest size of each scene is compared:** `geometry 200k`, `physics 2k`, and the `replication` bursts (`parts`, `events`). The lighter sizes (`geometry 10k` and `50k`, `physics 1.5k`, `replication stream`) stay in the place **for profiling charon** (how its frame time scales with load) and are never run against other clients: on fast clients they sit at or near the 240 FPS cap and can't tell clients apart. See [Variants](benchmarking.md#variants).
2. **Same window size.** Every client runs on the desktop (KDE Plasma) with its window forced to the run's resolution (1920×1080 by default) by a temporary KWin window rule: borderless, at the top left, above other windows, matched by the client's window class (charon `com.kogical.charon.player`; Chromium gets its own class, `charon-bench-chromium`, so the user's browser windows are never touched; the Flatpak clients by app ID; Weblox by `weblox`). The harness writes the rule to `~/.config/kwinrulesrc` for each pass and restores the file exactly afterwards (or removes it if it didn't exist), also on Ctrl+C. Outside KDE Plasma window sizes aren't enforced and the run is marked non-standard. Nested compositors were tried and dropped: in gamescope, Sober aborts on its Xwayland and keeps an 800×600 window as a Wayland client, and it glitched.
3. **Uncapped by default.** The main table is uncapped: charon with `--present-mode immediate`, Chromium with `--disable-frame-rate-limit --disable-gpu-vsync`, Weblox with `WEBLOX_PRESENT_MODE=immediate`. `--vsync` runs a separate vsync table; the two are never mixed.

   The engine has its own frame-rate cap too: the in-game Maximum Frame Rate, 60 FPS by default and at most 240. Since Roblox's FFlag allowlist (September 2025), clients ignore `DFIntTaskSchedulerTargetFps` from local overrides, and nothing lifts the 240 limit, so every client runs with Maximum Frame Rate at 240, the same ceiling for all. charon sets it itself (`--max-fps 240` writes it to its saved settings). Every other client keeps it in its own storage: set it once in-game with `just bench-setup <client>`, which opens the client in the place without starting anything. Set Graphics Quality to the top level at the same time. The harness reads the saved value before a run:

   | Client | Where the saved setting is read |
   |---|---|
   | charon | Set by `--max-fps` (a fresh cache takes it from its second launch, so the warm-up launch covers it) |
   | Chromium | The bench profile in `~/.cache/charon/bench/chromium-profile` |
   | Weblox | Its `data/opfs/` directory (the harness pre-creates category subdirs `10`, `11`, `38` because Weblox's `opfs.c` only creates `data/opfs/` before `fopen`) |
   | Cordial | Passed per run via `--set frame_rate_limit=cap240` and `--set present_mode=immediate` (or `fifo` for `--vsync`); the Android client has no in-game FPS row |
   | Sober, Mocktail | `GlobalBasicSettings_13.xml` in the app's Flatpak data |

   A client without the shared setting still runs. It is marked † in every table, with the reason in the Clients table. A scene where every client sits at 240 can't tell them apart, so the scenes are sized to stay below it.

4. **Each client on its best settings.** No client is handicapped to make another look good. Weblox runs unmodified upstream source at the run's resolution in its immediate present mode: because the published `weblox-linux-x64.tar.zst` (`2026-12-07T01:46:09Z`) was built without `ngtcp2 + nghttp3` (failing to join with Error 256: `no available transport`), the host is built unmodified from `github.com/kingdudely/Weblox` `main` (`cmake -G Ninja -DCMAKE_BUILD_TYPE=Release`, linking its prebuilt `engine-linux-x64-static-o3.tar.zst`) with `ngtcp2 + nghttp3` enabled.

   **Desktop rendering.** The web client defaults to a mobile rendering profile: capped quality levels, dynamic resolution, the mobile frame-rate profile. charon turns these off with its desktop-graphics overrides (`crates/charon-webclient/src/graphics.rs`). The other web-client builds get the same overrides, read from that file: Chromium through its settings response, rewritten over CDP (logged per pass in `flags.log`), and Weblox through a `WC_SETTINGS` file containing the live `WebClientApp` settings JSON merged with those overrides (Weblox's `docs/JOIN.md` notes the full ~1.45 MB settings blob is required to select `RbxTransport`). Sober, Mocktail and Cordial run the Android build, where those flags don't exist; Graphics Quality at the top level is their equivalent.
5. **Muted.** Audio is produced but not played: charon `--mute`, Chromium `--mute-audio`, Weblox SDL's `dummy` audio driver (which still consumes audio in real time). Sober, Mocktail and Cordial play audio as configured; mute them in their own settings.
6. **Same account.** Every client is signed in to the same 16+ age-verified account (Styx needs it). charon and Weblox read the cookie from `.secrets/roblosecurity`. Chromium gets it from that file over CDP for each pass, and it is cleared from the bench profile when the pass ends. Sober, Mocktail and Cordial use their own sign-in.

## Passes

Each client gets one **warm-up launch** that is thrown away, then **3 measured launches** (`--passes N`). Every pass is a fresh launch and join. The reported number is the **median** of the passes.

- **Why fresh launches, not 3 loops in one session:** a median is only meaningful over independent samples. In one session, later loops inherit the first one's heap growth, GC pressure, leaked instances and GPU memory, and the same server instance, and clients degrade at different rates. Separate joins also capture variance between joins (server instance, join timing, asset streaming) that users actually see.
- **Why a warm-up launch:** it downloads Styx's assets and saves each client's settings, so no client loses pass 1 to a cold cache the others didn't have. It only joins: it stays in the place for 30 s after `hello` and quits (about a minute instead of a full pass). Shaders a scene still has to compile fall into that scene's own 5 s warm-up, which isn't measured.
- **Interleaving:** the warm-up round runs every client first. The measured passes then run in rounds, one launch per client per round, and the starting client rotates each round. Slow drift (thermals, server load, time of day) is spread over every client instead of hitting whichever runs last.

## Calibration and official runs

Not every run is a result. A run is **official**, and the only kind saved to `bench/results/` as a comparison, when:

- the scene sizes are final for the current `SUITE_VERSION` (bumped whenever a scene changes in a way that makes results incomparable);
- every client in it is measured in one session, on the same place version, machine, drivers and window setup, with the default warm-up and 3 passes;
- charon is a release build (no development build in a published comparison);
- every client has its in-game settings set once (`just bench-setup <client>`) and none is marked †.

Everything else is a **calibration run** (`--no-save`), kept only in the raw output. Calibration sizes the scenes against the fastest client: if the fastest client stays below 240 FPS on a scene, every slower one does too, so a full calibration run isn't needed per client. Each newly installed client gets a **quick check** instead, right after `just bench-setup`: one pass with no warm-up (`--clients <client> --passes 1 --no-warmup --no-save`, about 7 minutes). It confirms the client launches, joins, gets its window size and logs STYX lines, and shows whether any scene still reaches 240 on it; if one does, the scene is resized before the official run.

A full run takes about 15 minutes per client (a 1-minute warm-up plus 3 passes of about 4.5 minutes), one client after another.

## Start-up

Steady-state frame rate and start-up are different measurements, so they are reported separately:

- **Warm start**, every pass: wall time from launching the client to the place's `hello` event, plus the per-second `fps_series` ramp the place records.
- **Cold start**, opt-in (`--cold`): each pass starts from empty caches, for clients where those can be cleared safely. That means charon (a temporary cache with no CDN assets or OPFS, as `just bench-coldstart` does) and Chromium (a new throwaway profile per pass). The harness doesn't wipe Sober, Mocktail, Cordial or Weblox data; those runs are labelled warm.

## Replication scene

`replication` measures the client-side cost of replication. **It does not measure ping or network latency**, which depend on the server region and the connection, not the client. A steady stream costs every client too little to tell them apart (the server keeps each player's stream to about 50 KB/s), so comparisons run only the bursts: a few thousand parts parented at once (`parts`) and a volley of reliable events (`events`). Each burst's **stall** is the frame time above the client's own quiet baseline, summed over the burst. Only bursts that fully arrive within 10 s count towards it: a burst that times out trickles in, and its stall then measures how the server delivered it. Timed-out bursts are counted, with how much of them had arrived, so lost or late traffic shows. It is measured against the client's own baseline, so a client that is slower in general isn't charged for it twice. How long a burst takes to arrive also depends on bandwidth, so it is shown as context. Ping is recorded and never scored. The scene is reported in its own table and left out of the overall score.

## Clients

| Client | Launch | launchData | Where STYX lines come from |
|---|---|---|---|
| charon | `charon-player run --window --launch-data … --timeline … --mute` (release build) | yes | `styx` events in its `--timeline` |
| Chromium | a Chromium-based browser (`--chromium-bin`, else `chromium`/`google-chrome-stable` on `PATH`, else the `org.chromium.Chromium` Flatpak), as a chromeless app window (`--app=data:text/html, --test-type --ozone-platform=x11`) with the bench profile in `~/.cache/charon/bench/chromium-profile` (a throwaway one per pass with `--cold`), navigated over CDP to `play.roblox.com/games/start?placeId=…&launchData=…` | yes | console messages of every target (page, iframes, workers) over CDP |
| Sober, Mocktail | `flatpak run <app> roblox://experiences/start?placeId=…&launchData=…` | yes | every log file the client writes after launch (Sober: `sober_logs/`; Mocktail: anything under `~/.var/app/<app>/`), plus the process output |
| Cordial | `flatpak run io.github.luohoa97.Cordial --place-id … --set present_mode=immediate --set frame_rate_limit=cap240 --set title_bar=hidden` | **no** (`--place-id` only) | every log file under `~/.var/app/io.github.luohoa97.Cordial/data/cordial/profiles/`, plus the process output |
| Weblox | `weblox --place-id …` with `WC_COOKIE_FILE`, `WC_WINDOW_SIZE`, `WEBLOX_PRESENT_MODE`, `WC_SETTINGS` (file path to live `WebClientApp` JSON + desktop-graphics overrides) | **no** (it never calls `set_launch_params`) | its stderr (`[log ] … STYX {…}`) |

Without launchData, Styx waits out its 15 s menu countdown and then runs the full default suite. So Weblox and Cordial always run every scene (with the comparison variants, the default), and their events carry no run or client label; the harness labels them from its own records. Lines scraped twice (from the process output and a log file) are deduplicated.

A pass fails when no `hello` arrives within `--hello-timeout` (300 s: not signed in, join failed, or the log wasn't found), when the client exits early, or when `done` doesn't arrive within `--run-timeout`. Failed passes are kept in the raw data and left out of the medians. The summary shows `passes_ok / passes_total`.

### Known client notes (2026-12-08)

- **Mocktail** (Flatpak `1.0.4`): excluded from the 2026-12-08 results because it disconnects with Error 280 (outdated engine `2.736`). The adapter remains in the harness.
- **Chromium** (Google Chrome `158.0.8127.88`): reproducibly panics ~22 s into `physics 2k` (`FatalRuntimeError (RSL - panic: 4472ae0-Manager,23)`), even on a fresh heap. Measured with `--scenes town,geometry,effects,replication,luau`; overall `Score` is left as `–` when any scored scene is missing.
- **Cordial** (Flatpak `0.34.2`, engine `2.742.0.1059`): `--place-id` can fire before login completes, landing on the home screen and requiring a manual click to join — so its warm-start time is not comparable to unattended clients.
- **Weblox** (unmodified upstream `main` `5e7788b3af06`, `CMAKE_BUILD_TYPE=Release` with prebuilt static `-O3` engine and `ngtcp2`/`nghttp3`): when `replication` bursts complete, check `Worst frame ms` alongside `Stall ms` because bimodal idle frame pacing lowers its quiet median baseline relative to its average idle frame time. In the 2026-12-08 run, 3/6 attempts hung mid-run and completed passes timed out waiting for the server on `replication`.

## Output

Raw data stays local, in `${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-compare/`. It is never committed:

- `run.json`: options, client versions and notes, and machine metadata.
- `<client>/<warmup|pass-N>/`: `styx.jsonl` (every event), `pass.json` (status, warm-start time), `client.log` (process output), plus `timeline.jsonl` (charon), `console.log` (Chromium) or `engine-N.log` (copies of the client's own logs, listed in `client-logs.txt`).
- `summary.json` and `summary.md`: medians per client and scene, and the report.

Machine metadata recorded with each run: CPU model and threads, memory, GPUs with driver and driver version (from `vulkaninfo --summary`, else `lspci`), kernel, distribution, desktop session, KWin version, Node version and charon commit. The place adds client version, graphics quality, resolution, `suite_version` and `standard` to every event. Hostnames and user names are not recorded.

At the end of a run, the harness asks whether to save the curated summary to `bench/results/<date>-<cpu>_<gpu>-<WxH>-<uncapped|vsync>/` (`summary.json` and a `README.md` report). `--save` and `--no-save` answer in advance. With `--json` or no terminal, it doesn't save unless `--save` is given. `just bench-report <run dir>` rebuilds the summary from the raw data and offers the same save.

`--json` prints one JSON object per line on stdout (`run_start`, `client_ready`, `client_skipped`, `pass_start`, `hello`, `scene_result`, `pass_done`, `pass_failed`, `summary`, `saved`, `save_skipped`, `error`) and nothing else, for agents and scripts. The exit status is non-zero on errors.

## Reading the tables

- Compare only tables with the same suite version, resolution, cap mode and `standard` flag.
- The score is the geometric mean of per-scene FPS over `town`, `geometry 200k`, `effects` and `physics 2k`, computed from the per-scene medians. `replication` and `luau` are reported on their own.
- Average FPS hides stutter: read the 1 % low and p99/max frame-time columns too.
- A client's own scheduler or compositor can cap it below the refresh rate even when uncapped. If a column sits exactly at a common refresh rate (60, 120, 144, 165, 180, 240 Hz), check the client's settings before drawing conclusions.
