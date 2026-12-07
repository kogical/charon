<p align="center">
  <img src="../docs/brand/styx/styx-banner-links.svg" alt="Styx: open-source performance benchmark for Roblox" width="100%">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../docs/brand/styx/styx-logotype-on-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="../docs/brand/styx/styx-logotype-on-light.svg">
    <img src="../docs/brand/styx/styx-logotype-on-light.svg" alt="Styx" width="220">
  </picture>
</p>

<p align="center">
  <strong>An open-source, deterministic performance benchmark for Roblox clients.</strong>
</p>

Styx measures frame rate, frame pacing, draw-call throughput, physics, replication load, and Luau execution across any Roblox client. Every scene is generated from Luau code with a fixed seed, using zero uploaded meshes, images, or hidden assets, so anyone can read the source and verify what is being rendered.

## What it tests

Each render scene runs a 5-second warm-up followed by a 30-second measured camera pass, timed by wall clock so every client sees the same frame at the same second.

- **Town** — An 8×8 city grid with ~260 buildings, 144 shadow-casting streetlights, 256 unique-mesh kerb props, 1,000 walking humanoid NPCs, and 160 driving cars. Models a busy roleplay map under Future lighting.
- **Geometry** — 200k anchored parts mixing plain materials, textured materials, and clones of 2,300 unique meshes to drive draw calls, plus a 48-layer transparent overdraw stack and voxel terrain.
- **Effects** — 224 shadow-casting PointLights and SpotLights (half moving), 120 particle emitters, and 3,000 UI elements updating every frame.
- **Physics** — 2k unanchored parts in a walled pit driven by a precomputed, seeded impulse schedule applied by elapsed time.
- **Replication** — How long a client stalls when a lot arrives at once: thousands of parts parented in one step, or a volley of remote events. This measures what replication costs the client, not ping or network latency, which depend on your region and connection. It is reported on its own, outside the overall score.
- **Luau** — Microbenchmarks covering allocation and GC, coroutines and task scheduling, engine API calls, and pure compute, reported in operations per second.

Geometry, physics and replication also have lighter sizes, used for profiling charon rather than comparing clients; see the [benchmarking guide](../docs/benchmarking.md#variants).

## Running Styx

Join place `88977160148247` in any Roblox client (currently rated 16+ under Roblox's age-verification requirement, so unverified accounts may be unable to join). By default, a 15-second menu countdown starts the full suite automatically. From the menu you can also change the seed or durations, or switch to **Roam** to walk the town freely.

When a run finishes, Styx shows a results panel on screen and prints structured `STYX {json}` lines to the client output log with average FPS, 1% low, p50/p99 frame times, engine stats, and per-second cold-start FPS.

To automate runs with custom options, pass JSON via `launchData`:

```json
{"mode": "auto", "run": "local-1", "client": "charon", "scenes": ["town", "geometry", "effects", "physics", "replication", "luau"]}
```

From this repository, build the place file or run it with charon:

```sh
just bench-place    # build .cache/styx/styx.rbxl
just bench-run      # run Styx (88977160148247) in charon with timeline and import timing
```

## Documentation

- [Benchmarking guide](../docs/benchmarking.md) — full scene details, `launchData` schema, metrics, host flags, and publishing checklist
- [Brand assets](../docs/brand/styx/README.md) — Styx SVGs, colour palette, and usage notes

## License

Licensed under the [Apache-2.0](../LICENSE) license. Styx is an independent project and is not affiliated with or endorsed by Roblox Corporation.
