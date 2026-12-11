# Cross-client benchmark methodology

Verified: 2026-12-11 · Covers: `scripts/ts/src/bench/compare.ts`, `scripts/ts/src/bench/harness`, `scripts/ts/src/bench/game.ts`

How Styx results from different Roblox clients are produced and compared. The harness is `scripts/ts/src/bench/compare.ts` (client adapters in `scripts/ts/src/bench/harness/`), run with `just bench-compare` (`--help` lists options).

## Rules

1. **Same place, standard parameters.** Every client joins Styx with the default seed, timings and variants. Only the heaviest size of each scene is compared.
2. **Same window size.** On KDE Plasma the harness forces every client's window to the run's size (1920×1080 by default) with a temporary KWin window rule, written to `~/.config/kwinrulesrc` and restored afterwards, even on Ctrl+C. Elsewhere the run is marked non-standard. Runs stay visible on the desktop.
3. **Uncapped by default**; `--vsync` makes a separate table. Every client's in-game Maximum Frame Rate is set to 240 (the engine's ceiling): charon via `--max-fps`, other clients once by hand with `just bench-setup <client>` (also set top graphics quality there). A client without it is marked † in every table.
4. **Each client on its best settings.** The web-client builds (charon, Chromium, Weblox) get charon's desktop-graphics overrides from `crates/charon-webclient/src/graphics.rs`; the Android-based clients (Sober, Mocktail, Cordial) use top graphics quality instead.
5. **Muted, same account.** Audio is produced but not played. Every client uses the same 16+ age-verified account.

## Passes

One discarded warm-up launch per client (downloads assets, saves settings), then 3 measured launches; the result is the median. Each pass is a fresh launch and join, because loops inside one session aren't independent samples. Clients rotate each round so slow drift (heat, server load) is spread across all of them.

## Official vs. calibration runs

Save only official runs to `bench/results/` (the harness asks; it doesn't enforce this): final scene sizes for the current `SUITE_VERSION`, every client in one session on the same machine and place version, release builds, no † clients. Everything else is `--no-save` calibration. A newly installed client gets one quick pass (`--clients <c> --passes 1 --no-warmup --no-save`) to confirm it joins, sizes its window and logs STYX lines.

## Output

Raw data stays local in `$XDG_STATE_HOME/charon/bench/<timestamp>-compare/` (never committed): run metadata, per-pass STYX events and client logs, and a summary. At the end the harness offers to save the curated summary to `bench/results/`; `just bench-report <run dir>` rebuilds it. `--json` prints machine-readable events for agents. Host names and user names are never recorded.

## Reading the tables

- Compare only tables with the same suite version, resolution, cap mode and `standard` flag.
- Read 1 % lows and p99/max frame times, not just average FPS.
- A column sitting exactly at a refresh rate (60, 120, 144, 165, 180, 240) usually means a cap in that client, not its real speed.
- Client quirks found during runs are recorded with each saved result, not here.

## Real-game comparisons

Styx can't run inside a real game, so `just bench-game` (`scripts/ts/src/bench/game.ts`, `--help` for options) measures charon against Sober from outside: both launch alternately into a place (default Brookhaven RP) with the avatar idle at spawn, and MangoHud's Vulkan layer logs every frame. Average FPS and 1 % low over the measured window, median of 3 passes.

- Sober needs the `org.freedesktop.Platform.VulkanLayer.MangoHud` Flatpak extension on the branch matching its runtime; charon loads that extension's library on the host.
- Don't press Shift+F2 during a pass: it toggles MangoHud logging, and a cut-short log is rejected.
- Sober recreates its Vulkan device when a third-party layer is present, so its numbers can read slightly low.
- Every pass joins a different live server: treat differences under about 5 % as noise.
