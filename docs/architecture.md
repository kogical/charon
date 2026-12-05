# Architecture

charon runs Roblox's official web client (`WebClient.wasm`) outside the browser. It's an Emscripten host written in Rust: we implement the 349 imports that `WebClient.js` normally provides, using native libraries instead of browser APIs. We don't modify or redistribute the engine; charon downloads it from Roblox's CDN at runtime, like the browser does.

## Mapping browser → native

| Browser piece | Native replacement | Notes |
|---|---|---|
| `WebAssembly` (V8) | [wasmtime](https://docs.wasmtime.dev) (Cranelift) | Needs simd, threads, exception-handling (exnref), bulk-memory, reference-types, multi-value: all Tier 1 except threads (Tier 2, shared memory not supported by the pooling allocator) |
| Web Workers (pthreads) | OS threads, one `Store` + `Instance` each, sharing one `Module` and `SharedMemory` | Same pattern as wasi-threads. TLS/stack setup follows the glue's `cmd: 1/2` worker messages |
| JSPI (`__asyncjs__*`) | Plain blocking calls for I/O and futex | Native threads can block, so most async imports become sync |
| JSPI fibers (`*_fiber_*`) | **Open problem.** Candidates: wasmtime async (`call_async`) with one future per fiber and a custom executor, or one OS thread per fiber handing off a baton | See below |
| WebGPU (emdawnwebgpu ABI) | [wgpu](https://wgpu.rs) | Imports pass integer handles; keep handle tables like the glue does and call back into `emwgpuCreate*` exports |
| WebGL2 fallback | not planned | WebGPU path only |
| Canvas, DOM events, pointer lock, gamepad | [winit](https://github.com/rust-windowing/winit) (+ gilrs for gamepads) | Translate to the HTML event structs Emscripten writes into wasm memory |
| Text input overlay (`#input-textarea`) | winit IME + our own text state | Engine draws the text box; we only own the editing state |
| AudioWorklet | [cpal](https://github.com/RustAudio/cpal) callback reading the shared double buffer | Same futex handshake as `audio-processor-fast.js` |
| `fetch` / XHR (`emscripten_start_fetch`, `js_fetch_file`) | HTTP client with a cookie jar holding `.ROBLOSECURITY` | Browser normally attaches cookies; we do it ourselves |
| WebSocket | tungstenite | |
| WebTransport (`rbx_wasm_rna_*`) | QUIC/HTTP3 WebTransport client (e.g. `wtransport`) | Game-server traffic: bidirectional streams + datagrams |
| OPFS asset cache | Directory under the XDG cache dir | |
| `localStorage`, cookies | Files under the XDG data dir | |
| `EM_ASM` blocks (`emscripten_asm_const_*`) | Hand-ported per block | Only 4 call sites; bodies are in `WebClient.js`'s `ASM_CONSTS` |
| `WasmPlayer.js` setup (flags, locales, launch params, embind setters) | Rust, in the host crate | See [webclient/engine-api.md](webclient/engine-api.md) |

## Crates

| Crate | Kind | Role |
|---|---|---|
| `crates/charon` | bin | CLI and app entry point |
| `crates/charon-webclient` | lib | Find, download and cache the web client build; parse `WebClient.fsindex.txt` |
| `crates/charon-host` | lib | wasmtime embedding and the Emscripten/browser import implementations |

Add a crate when a subsystem (renderer, net, audio) grows big enough to justify its own compile unit.

## Open problems

1. **Fibers.** The engine's coroutines switch stacks through JSPI. We need to suspend one wasm call stack and resume another inside the same instance. Prototype with wasmtime async first.
2. **embind.** `_embind_register_*` builds a JS-side type registry at startup. The host has to mirror enough of it to call the setters in engine-api.md and to handle anything the engine calls through `emval`.
3. **Emscripten glue behaviour.** Many imports assume details of the generated JS (memory layout of event structs, proxying queues). `WebClient.js` is the reference; check against it, not against Emscripten docs, because Roblox patches it.
4. **Version drift.** The client updates often and imports can change. The host should check the import list at load time and fail clearly on anything unknown.
5. **Login.** We need a way to get `.ROBLOSECURITY`: a login webview, or importing it from a browser.
