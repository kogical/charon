# Styx cross-client results — 2026-12-08

1920×1080, uncapped, each client window forced to that size by a KWin rule, median of 3 passes (after one discarded warm-up launch). Suite version 3. See [the methodology](../../../docs/benchmark-methodology.md).

## Frame rate

Average FPS (1 % low). The score is the geometric mean over `town`, `geometry`, `effects` and `physics`.

| Scene | charon | chromium | weblox | sober | cordial |
|---|---|---|---|---|---|
| **Score** | **53.02** | **–** | **31.47** | **125.61** | **115.09** |
| town | 72.42 (45.92) | 84.51 (44.97) | 31.65 (19.18) | 175.25 (110.89) | 144.55 (8.72) |
| geometry 200k | 77.41 (46.89) | 64.52 (38.27) | 26.26 (17.15) | 130.19 (65.43) | 129.02 (64.08) |
| effects | 52.77 (46.75) | 60.38 (34.05) | 31.62 (25.83) | 136.67 (106.29) | 123 (74.15) |
| physics 2k | 26.72 (21.2) | – | 37.32 (25.59) | 79.83 (56.07) | 76.49 (52.98) |

## Frame time (p99 / max, ms)

| Scene | charon | chromium | weblox | sober | cordial |
|---|---|---|---|---|---|
| town | 18.053 / 52.604 | 16.85 / 56.735 | 50.42 / 57.254 | 7.6 / 37.986 | 19.048 / 2710.244 |
| geometry 200k | 20.671 / 23.257 | 24.835 / 36.585 | 57.305 / 59.557 | 13.675 / 31.775 | 13.068 / 32.953 |
| effects | 20.876 / 23.171 | 18.48 / 206.535 | 38.009 / 39.891 | 8.491 / 25.041 | 9.906 / 28.69 |
| physics 2k | 42.846 / 60.833 | – | 35.075 / 47.416 | 15.851 / 21.226 | 17.064 / 30.744 |

## Replication

Client-side cost of replication, not network latency. A burst is a few thousand parts parented in one step (`parts`) or a volley of reliable events (`events`). **Stall** is frame time above the client's own quiet baseline, summed over the burst (lower is better); the worst frame is the longest single frame. Arrival time (first to last) also depends on bandwidth, so it is context. Medians over the measured bursts; stall and worst frame count only bursts that fully arrived within 10 s (a timed-out burst trickles in, so its stall measures the server's delivery). Arrived % is how much of a burst had arrived when it finished or timed out.

| Burst | Client | Stall ms | Worst frame ms | Arrived in ms (context) | Baseline frame ms | Bursts (timed out) | Arrived % |
|---|---|---|---|---|---|---|---|
| parts | charon | **2** | 4.63 | 199.83 | 4.17 | 14 (0) | 100 |
| parts | chromium | **4.96** | 5.38 | 193.58 | 4.17 | 14 (0) | 100 |
| parts | weblox | **–** | – | – | – | 0 (0) | – |
| parts | sober | **23.85** | 6.5 | 230.95 | 4.17 | 14 (0) | 100 |
| parts | cordial | **24.87** | 6.51 | 231 | 4.17 | 14 (0) | 100 |
| events | charon | **1.51** | 4.23 | 387.55 | 4.17 | 14 (0) | 100 |
| events | chromium | **2.27** | 4.36 | 383.82 | 4.17 | 14 (0) | 100 |
| events | weblox | **–** | – | – | – | 0 (0) | – |
| events | sober | **6.81** | 4.53 | 333.3 | 4.17 | 14 (0) | 100 |
| events | cordial | **7.05** | 4.55 | 329.06 | 4.17 | 14 (0) | 100 |


## Luau (geometric mean ops/s per group)

| Group | charon | chromium | weblox | sober | cordial |
|---|---|---|---|---|---|
| alloc | 6,388,337 | 7,030,669 | 4,510,244 | 10,164,084 | 9,921,389 |
| sched | 1,239,444 | 1,283,960 | 744,769 | 1,970,036 | 1,979,591 |
| bridge | 2,819,583 | 3,574,775 | 1,716,888 | 6,471,613 | 5,953,327 |
| compute | 316,567 | 332,597 | 186,253 | 596,354 | 573,576 |

## Clients

| Client | Version | Engine version | Passes | Warm start (launch → hello, s) | Quality | Notes |
|---|---|---|---|---|---|---|
| charon | v0.1.1-26-gecb98de63854-dirty | 0.749.0.7491426 | 3/3 | 6 | QualityLevel10 |  |
| chromium | Google Chrome 158.0.8127.88 | 0.749.0.7491426 | 2/3 | 8.6 | QualityLevel10 | physics 2k skipped (panics ~22 s in with FatalRuntimeError RSL - panic: 4472ae0-Manager,23); other full-suite attempts disconnected with Error 277 around the ~3 min mark; pass-2 ran replication,luau only |
| weblox | 5e7788b3af06 | 0.749.0.7491426 | 3/6 | 7.4 | QualityLevel10 | no launchData: runs the full default suite after the menu countdown; 3/6 attempts hung mid-run (render thread froze on town, geometry 200k, physics 2k); all 3 completed passes timed out waiting for server on replication |
| sober | 1.8.0 | 2.748.1527 | 3/3 | 6 | QualityLevel10 |  |
| cordial | 0.34.2 | 2.742.0.1059 | 3/3 | 35.1 | QualityLevel10 | no launchData: runs the full default suite after the menu countdown; warm start includes manual click on STYX (not comparable); run after the unattended batch |

## Machine

- CPU: AMD Ryzen 7 7700 8-Core Processor (16 threads), 31 GiB
- GPU: NVIDIA GeForce RTX 5060 Ti — NVIDIA 620.73.04
- Kernel 7.3.5-2-cachyos-eac, CachyOS, KDE (wayland)
- kwin 6.8.3; charon commit ecb98de63854
