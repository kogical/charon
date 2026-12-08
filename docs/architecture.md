# Architecture

charon runs Roblox's official web client (`WebClient.wasm`) outside the browser. It's an Emscripten host written in Rust: we implement the 349 imports that `WebClient.js` normally provides, using native libraries instead of browser APIs. We don't modify or redistribute the engine; charon downloads it from Roblox's CDN at runtime, like the browser does.

## Mapping browser → native

| Browser piece | Native replacement | Notes |
|---|---|---|
| `WebAssembly` (V8) | `charon-llvm` (direct Wasm → LLVM AOT, default; see [FINDINGS.md](FINDINGS.md)) or [wasmtime](https://docs.wasmtime.dev) (Cranelift, fallback) | Needs simd, threads, exception-handling (exnref), bulk-memory, reference-types, multi-value: all Tier 1 except threads (Tier 2, shared memory not supported by the pooling allocator) |
| Web Workers (pthreads) | OS threads, one `Store` + `Instance` each, sharing one `Module` and `SharedMemory` | Same pattern as wasi-threads. TLS/stack setup follows the glue's `cmd: 1/2` worker messages |
| JSPI (`__asyncjs__*`) | Plain blocking calls for I/O and futex | Native threads can block, so most async imports become sync |
| JSPI fibers (`*_fiber_*`) | Pooled OS threads + instances, handing off a baton | Every scheduler worker uses them. See [host.md](host.md#fibers) |
| WebGPU (emdawnwebgpu ABI) | [wgpu](https://wgpu.rs) | Implemented: wasm object address → wgpu object table, like the glue's `jsObjects`. See [host.md](host.md#rendering) |
| WebGL2 fallback | not planned | WebGPU path only |
| Canvas, DOM events, pointer lock, gamepad | [winit](https://github.com/rust-windowing/winit) (+ gilrs for gamepads, not yet) | Keyboard, mouse, wheel, focus and pointer lock are done: they are translated into the glue's event structs (see [host.md](host.md#input)). Linux targets Wayland; X11 is best-effort |
| Text input overlay (`#input-textarea`) | winit IME + our own text state | Engine draws the text box; we only own the editing state |
| AudioWorklet | [cpal](https://github.com/RustAudio/cpal) callback reading the shared double buffer | Same futex handshake as `audio-processor-fast.js` |
| `fetch` / XHR (`emscripten_start_fetch`, `js_fetch_file`) | HTTP client with a cookie jar holding `.ROBLOSECURITY` | Browser normally attaches cookies; we do it ourselves |
| WebSocket | tungstenite | |
| WebTransport (`rbx_wasm_rna_*`) | [wtransport](https://docs.rs/wtransport) (quinn + rustls) on tokio | Game-server traffic: unidirectional streams + datagrams, cert-hash pinning. See [host.md](host.md#webtransport) |
| OPFS asset cache | Directory under the XDG cache dir | |
| `localStorage`, cookies | Files under the XDG data dir | |
| `EM_ASM` blocks (`emscripten_asm_const_*`) | Hand-ported per block, matched by source text | 59 blocks; source is parsed from `WebClient.js`'s `ASM_CONSTS` at startup |
| `WasmPlayer.js` setup (flags, locales, launch params, embind setters) | Rust, in the host crate | See [webclient/engine-api.md](webclient/engine-api.md) |

## Crates

| Crate | Kind | Role |
|---|---|---|
| `crates/charon` | bin | Core desktop app (`com.kogical.charon`) built on gpui: accounts, XDG state/secrets/cache, settings, protocol handler; spawns `charon-player`. See [app.md](app.md) |
| `crates/charon-player` | bin | Stateless player (`com.kogical.charon.player`) invoked by `charon`, `just` recipes, or CI |
| `crates/charon-webclient` | lib | Find, download and cache the web client build; parse `WebClient.fsindex.txt` and the `EM_ASM` table |
| `crates/charon-abi` | bin | ABI fingerprints for CI (see [version-drift.md](version-drift.md)); kept out of `charon-player` so CI builds fast |
| `crates/charon-host` | lib | wasmtime embedding, the Emscripten/browser imports, threads and fibers, HTTP (reqwest on tokio), WebTransport (wtransport on tokio). See [host.md](host.md) |

Add a crate when a subsystem (renderer, net, audio) grows big enough to justify its own compile unit.

## Open problems

1. **Fibers.** Solved with pooled OS threads; see [host.md](host.md#fibers). wasmtime async would need several suspended calls on one store at once, which it cannot do. A fiber is a thread with its own instance, so it shares memory and TLS but not wasm globals; this is fine as long as the engine only changes the stack globals per fiber.
2. **embind.** `_embind_register_*` builds a JS-side type registry at startup. The host has to mirror enough of it to call the setters in engine-api.md and to handle anything the engine calls through `emval`.
3. **Emscripten glue behaviour.** Many imports assume details of the generated JS (memory layout of event structs, proxying queues). `WebClient.js` is the reference; check against it, not against Emscripten docs, because Roblox patches it.
4. **Version drift.** The client updates often and its ABI can change. `charon-player run` checks each build against a verified baseline before compiling, and a CI job watches for new builds. See [version-drift.md](version-drift.md).
5. **Login.** We need a way to get `.ROBLOSECURITY`: a login webview, or importing it from a browser.
