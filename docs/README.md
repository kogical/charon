# charon docs

Verified: 2026-12-11

Start here. Each file is short and covers one topic; the code is the full reference. Before editing anything in `docs/`, read [WRITING.md](WRITING.md).

## Where to look

| I want to… | Read |
|---|---|
| Understand how charon works at all | [overview/architecture.md](overview/architecture.md) |
| Build, run, lint, set up the machine | [dev/setup.md](dev/setup.md) |
| Add, change or run a script or `just` recipe | [dev/scripts.md](dev/scripts.md) |
| Run the player by hand, script input, get a login cookie | [dev/running.md](dev/running.md) |
| Write or run tests (property, model-based, fuzzing, smoke) | [dev/testing.md](dev/testing.md) |
| Edit the user-facing `README.md` | [dev/readme.md](dev/readme.md) |
| Change how wasm is compiled (LLVM / Wasmtime) | [host/backends.md](host/backends.md) |
| Touch threads, fibers or wasm globals | [host/threads-and-fibers.md](host/threads-and-fibers.md) |
| Touch WebGPU, the window or host overlays | [host/rendering.md](host/rendering.md) |
| Touch fetch, WebSocket, WebTransport, audio or input | [host/io.md](host/io.md) |
| Know what the browser page does to start the engine | [webclient/boot-chain.md](webclient/boot-chain.md) |
| Know which files and endpoints the web client uses | [webclient/files-and-endpoints.md](webclient/files-and-endpoints.md) |
| Know the shape of `WebClient.wasm` | [webclient/wasm-module.md](webclient/wasm-module.md) |
| Know what the host calls on the engine | [webclient/engine-api.md](webclient/engine-api.md) |
| Handle a new client build / ABI change | [webclient/version-drift.md](webclient/version-drift.md) |
| Work on the desktop app (`crates/charon`) | [app/overview.md](app/overview.md) |
| Profile charon or read a timeline | [perf/profiling.md](perf/profiling.md) |
| Claim a speed-up without breaking things | [perf/guardrails.md](perf/guardrails.md) |
| Work on the Styx benchmark place | [bench/styx-place.md](bench/styx-place.md) |
| Compare charon with other clients | [bench/methodology.md](bench/methodology.md) |

## All files

- [WRITING.md](WRITING.md): rules for writing and keeping these docs
- overview/: [architecture.md](overview/architecture.md)
- dev/: [setup.md](dev/setup.md), [scripts.md](dev/scripts.md), [running.md](dev/running.md), [testing.md](dev/testing.md), [readme.md](dev/readme.md)
- host/: [backends.md](host/backends.md), [threads-and-fibers.md](host/threads-and-fibers.md), [rendering.md](host/rendering.md), [io.md](host/io.md)
- webclient/: [boot-chain.md](webclient/boot-chain.md), [files-and-endpoints.md](webclient/files-and-endpoints.md), [wasm-module.md](webclient/wasm-module.md), [engine-api.md](webclient/engine-api.md), [version-drift.md](webclient/version-drift.md)
- app/: [overview.md](app/overview.md)
- perf/: [profiling.md](perf/profiling.md), [guardrails.md](perf/guardrails.md)
- bench/: [styx-place.md](bench/styx-place.md), [methodology.md](bench/methodology.md)

Brand assets and their notes live in `assets/brand/`, not here.
