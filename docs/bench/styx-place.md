# The Styx place (`bench/`)

Verified: 2026-12-11 · Covers: `bench/src`, `bench/default.project.json`

How the Styx benchmark place is built, configured and published. What each scene contains is in [bench/README.md](../../bench/README.md); the code is the full spec.

## Layout

A Rojo project (`bench/default.project.json`), strict Luau with the new type solver.

| Path | What |
|---|---|
| `src/shared/Config.luau` | Seed, timings, scene list, `SUITE_VERSION`, launchData parsing |
| `src/client/init.client.luau` | Menu, run loop, reporting |
| `src/client/Scenes/*.luau` | One module per scene; `Types.luau` is the scene contract |
| `src/client/FrameRecorder.luau`, `EngineStats.luau`, `Report.luau` | Frame times, `Stats` sampling, `STYX` output |
| `src/server/init.server.luau` | Builds the shared CSG-union mesh pool at start-up |
| `src/server/Replication.luau`, `src/shared/Replication.luau` | The only server-driven scene, and its remote contract |

Everything is generated from a seed in code: no uploaded meshes or images, so anyone can read what is drawn. Unique meshes are server-built CSG unions, because Roblox batches identical meshes into few draw calls and that would hide draw-call cost.

## Running it

Place id `88977160148247` (rated 16+; unverified accounts can't join). The `just engine`, `just play` and `just bench-*` recipes default to it.

charon passes it with `--launch-data '<json>'`. `launchData` (JSON; see `Config.luau`) sets `mode` (`auto` or `manual`), `run` and `client` labels, `scenes`, `seed`, `warmup_s`, `measure_s`, and `variants`. Without it the menu counts down 15 s and runs everything. Any non-default seed, timing or `"variants": "all"` marks results `standard: false`; never mix those with standard ones.

```
just bench-run 88977160148247 900 --launch-data '{"mode":"auto","client":"charon","scenes":["luau"]}'
```

**Variants:** `geometry`, `physics` and `replication` have lighter sizes for profiling how charon scales with load. Comparisons use only the heaviest size; light sizes sit at the 240 FPS cap on fast clients and can't tell clients apart.

## Output

The client prints `STYX {json}` lines (`hello`, `scene_result`, `luau_result`, `summary`, `done`, …); long events are split into `part` chunks. Field definitions live in `Report.luau`. charon copies these into `--timeline` as `styx` events.

Score: geometric mean of per-scene FPS over the render scenes; `replication` (burst stall vs. the client's own quiet baseline) and `luau` (ops/s) are reported separately. Replication measures client-side cost, not ping.

## Editing and publishing

- `just bench-rojo start` serves the project for live sync (then Connect in Studio).
- `just luau-lint` / `just luau-fmt` check and format. Load the `modern-roblox-luau`, `rojo-studio-workflow` and `rblxui-guidelines` skills before editing Luau.
- `just bench-place` builds `.cache/styx/styx.rbxl` to open in Studio and publish.
- Before publishing, check: max players 1, StreamingEnabled off, Allow HTTP Requests off, Workspace holds only `Lobby` and `SpawnLocation`, Lighting Technology Future.
- New scene: add a module in `Scenes/`, its id to `SceneId` and `ALL_SCENES` in `Config.luau`, and (if it renders) to `RENDER_SCENES` in `init.client.luau`.
- Bump `SUITE_VERSION` in `Config.luau` whenever a change makes results incomparable.
