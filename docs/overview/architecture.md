# Architecture

Verified: 2026-12-11 · Covers: `Cargo.toml`

How charon runs Roblox's web client natively, and which crate does what.

## The idea

In a browser, `play.roblox.com` loads `WebClient.wasm` (the engine, built with Emscripten) plus `WebClient.js` (generated glue that implements the engine's few hundred imports with browser APIs). charon downloads the same unmodified files from Roblox's CDN and implements those imports in Rust, with native libraries in place of the browser. `WebClient.js` is the reference for what each import must do: Roblox patches the glue, so check it over the Emscripten docs.

| Browser piece | charon |
|---|---|
| V8 WebAssembly | `charon-llvm` (LLVM AOT, default) or Wasmtime (fallback), see [backends](../host/backends.md) |
| Web Workers (pthreads) | OS threads sharing one memory, see [threads and fibers](../host/threads-and-fibers.md) |
| JSPI fibers | user-space fibers (LLVM) or pooled OS threads (Wasmtime) |
| WebGPU (emdawnwebgpu ABI) | wgpu, see [rendering](../host/rendering.md) |
| Canvas and DOM events | winit window (Wayland first) |
| fetch, WebSocket, WebTransport, AudioWorklet | reqwest, tokio-tungstenite, wtransport, cpal, see [I/O](../host/io.md) |
| `EM_ASM` JavaScript blocks | hand-ported in `asmconst.rs`, matched by source text |
| `WasmPlayer.js` (page setup) | `crates/charon-host/src/player.rs`, see [engine API](../webclient/engine-api.md) |
| OPFS, `localStorage`, cookies | files under the XDG cache and data dirs |

WebGL, touch, gamepad, telemetry and crash reporting are not implemented (stubbed).

## Crates

| Crate | Role |
|---|---|
| `charon` | Desktop app (gpui): accounts, settings, client builds, launches the player. See [app](../app/overview.md) |
| `charon-player` | Stateless CLI that runs one game (`charon-player run`). Started by the app, `just` recipes and CI |
| `charon-host` | The engine host: every import, threads, fibers, GPU, network, audio, input |
| `charon-llvm` | Wasm → LLVM AOT compiler and its native runtime |
| `charon-webclient` | Find, download and cache client builds; parse the fsindex, `EM_ASM` table and ABI fingerprint |
| `charon-abi` | Small ABI-fingerprint CLI for CI, kept free of heavy deps so CI builds fast |

## One run, end to end

1. `charon-player run` resolves the client version and downloads it into the cache (`charon-webclient`).
2. The build's ABI is checked against `compat/baseline.json` ([version drift](../webclient/version-drift.md)).
3. The wasm is compiled (or loaded from `<cache>/compiled/`) by the selected backend.
4. `player.rs` fetches what the page would (flags, fsindex, locales, user id), runs constructors, configures the engine through embind, then calls `main()`.
5. The main thread's queue loop drives `main_loop_iteration`; the window thread presents frames and feeds input.

## Things that surprise people

- The engine never sees a cookie in the browser; charon attaches `.ROBLOSECURITY` itself, only to `*.roblox.com` requests. Logs must never contain it.
- Most browser async APIs become plain blocking calls, because native threads can block.
- The client updates often, and its struct layouts can change without the ABI fingerprint noticing. Only a real join verifies a build.
