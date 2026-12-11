# Brookhaven RP: charon vs Sober — 2026-12-10

A real game instead of Styx: Brookhaven RP (`4924922222`), avatar idle at spawn, 1920×1080, uncapped, graphics quality 10 and Maximum Frame Rate 240 in both clients. Median of 3 passes per client. Passes alternate clients and each lands on a different live server, so other players differ between passes. Produced with `just bench-game` (`scripts/js/bench-game.mjs`); raw numbers in [summary.json](summary.json).

| Client | Average FPS | 1 % low | Frame time |
|---|---:|---:|---:|
| **Sober 1.8.0** | **200.09** | **108.21** | 5.00 ms |
| **charon v0.2.2**, default LLVM build | **126.30** | **75.65** | 7.92 ms |
| charon v0.2.2, Brookhaven-profiled LLVM build | 141.06 | 77.22 | 7.09 ms |

Per pass (average FPS / 1 % low):

| Client | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| Sober | 195.26 / 108.21 | 200.09 / 94.78 | 212.92 / 119.52 |
| charon, default | 126.30 / 74.38 | 126.09 / 75.65 | 133.94 / 78.62 |
| charon, profiled | 143.54 / 75.92 | 141.06 / 78.52 | 128.0 / –¹ |

¹ MangoHud's log was stopped by Shift+F2 after 5.9 s; the average comes from charon's own timeline (`tick` events over the same window), which agreed with MangoHud within 0.2 FPS on every other pass. The profiled build's 1 % low is the median of passes 1 and 2.

## Sober's graphics optimization mode

Sober's `graphics_optimization_mode` defaults to `"balanced"`, which its documentation describes as between high and low graphics quality; only `"quality"` is "desktop-like". Re-run on 2026-12-11 with `"quality"` (same machine, windows on the second monitor):

| Sober mode | Passes (average FPS / 1 % low) | Median FPS | Median 1 % low |
|---|---|---:|---:|
| balanced (above) | 195.26 / 108.21, 200.09 / 94.78, 212.92 / 119.52 | 200.09 | 108.21 |
| quality | 214.83 / 103.53, 211.32 / 106.48, 188.00 / 75.40 | 211.32 | 103.53 |

The same within server-to-server noise (the 188 FPS pass had a 154 ms hitch), so `"balanced"` did not make Sober's work lighter at spawn and the comparison above is fair.

## Culling off the main thread (preliminary)

The web client's settings set `FFlagRenderFrustumQueriesOnMainThreadLowCore` and `FFlagRenderShadowCullJobInlineLowCore` to `True` with a "low core" threshold of 256 logical cores, so frustum and shadow culling run on the main thread on every machine. With both overridden to `False` (`--fflag`) on the profiled build, rendering looked correct while panning the city:

| Pass | Average FPS | 1 % low | Max frame |
|---|---:|---:|---:|
| 1 | 121.23 | 72.95 | 34.98 ms |
| 2 | 157.30 | 95.62 | 16.96 ms |
| 3 | 139.74 | 87.91 | 17.54 ms |
| **Median** | **139.74** | **87.91** | |

The average is unchanged against the profiled build (141.06), and the 1 % low may be better (77.22), but the passes spread too widely to conclude. Pass 2's frame rate also swung between ~110 and ~200 FPS about every 12 s. More passes are needed.

## How it was measured

- **Frame times**: MangoHud's Vulkan layer logs every presented frame in both clients: Sober through the `org.freedesktop.Platform.VulkanLayer.MangoHud` Flatpak extension, charon by loading that extension's library on the host. A small FPS-only HUD stays on screen (MangoHud stops logging with `no_display`). Average FPS and 1 % low follow [the Styx methodology](../../../docs/benchmark-methodology.md) over 60 s ending 10 s before the client is stopped, 150 s after launch.
- **charon**: `charon-player` built with the `profiling` cargo profile (release plus line tables), LLVM backend, web client `version-caf746c043ce4ed8`. The default build picks its 4,000 `-O3` functions with the static heuristic. The profiled build used `CHARON_LLVM_HOT_PROFILE` from a SIGPROF profile of a Brookhaven session on the same client version (3,754 functions).
- **Sober**: launched with a `roblox://` link, window forced to 1920×1080 by a KWin rule (charon gets the same rule).

## Caveats

- Sober warns that a third-party Vulkan layer such as MangoHud makes it recreate its Vulkan device, which it says costs performance. Its numbers here may be lower than without MangoHud, so the gap may be wider than shown. charon logs no such warning.
- Idle at spawn is not the worst case: zooming out over the city widens the gap.
- One machine, three live servers per client: treat differences under ~5 % as noise.
