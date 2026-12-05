# WebClient.wasm

Snapshot: `version-aef21dbbee1e453e` (0.749.0.7491426).

## Shape

| | |
|---|---|
| Size | 104 MB (code section 94.6 MB, data 8.9 MB) |
| Functions | 156,294 defined, 349 imported |
| Exports | 86 |
| Tags | 2 (exceptions) |
| Start function | yes |
| Custom sections | only `build_id` (no `name`, no DWARF, no `producers`) |
| Toolchain | Emscripten (pthreads, embind, JSPI, emdawnwebgpu) |

## Required wasm features

Found by validating with each feature disabled (`wasm-tools validate --features=all,-<f>`).

| Needed | Not needed |
|---|---|
| simd128, threads (shared memory + atomics), exception-handling with `exnref` (new EH, not legacy), bulk-memory, reference-types, multi-value, saturating float→int, sign-extension | relaxed-simd, legacy exceptions, tail-call, multi-memory, memory64, GC, function-references, extended-const, stack-switching |

## Memory

Imported `env.memory`, created by the host as shared with `initial == maximum`. `WasmPlayer.js` uses `FIntWasmMemoryPages` (default 32768 pages = 2 GiB); the glue's own default is 4 GiB. It can't grow (`emscripten_resize_heap` is imported but bounded).

## Threads

Emscripten pthreads: every thread is a Web Worker named `em-pthread` running `stub.js` → `WebClient.js`, sharing the module and memory. In practice it starts 16+ threads. Cross-thread calls go through Emscripten's mailbox/proxying (`_emscripten_thread_mailbox_await`, `_emscripten_notify_mailbox_postmessage`, `*_on_main_thread*`). Many browser APIs are only reachable from the main thread, so the glue proxies them there.

## JSPI (async imports)

Imports prefixed `__asyncjs__` are wrapped with `WebAssembly.Suspending`, and some exports with `WebAssembly.promising`: the wasm stack is suspended while JS awaits a promise. Used for:

- OPFS cache I/O (`__asyncjs__rbx_opfs_*`)
- main-thread futex wait (`__asyncjs__rbxFutexWaitMainJspi`)
- **fibers / coroutines**: `__asyncjs__create_suspended_fiber_js`, `__asyncjs__fiber_transfer_js`, `fiber_destroy_js`, with `fiber_entry` exported. The engine's coroutines are implemented as JSPI stack switching, not wasm stack-switching instructions.

## Import groups (349 total)

Full list: [imports-exports.md](imports-exports.md).

| Group | Examples | Count |
|---|---|---|
| WebGPU (emdawnwebgpu) | `wgpuDevice*`, `wgpuQueue*`, `wgpuRenderPassEncoder*`, `emwgpu*`, `presentBrowserFrame` | 61 |
| WebGL2 / GLES3 fallback | `gl*`, `emscripten_webgl_*` | 108 |
| Input & window | `emscripten_set_{mouse,key,touch,wheel,focus,blur,...}_callback_on_thread`, pointer lock, gamepad, canvas size, DPR, visibility | 36 |
| Text input overlay | `set_text_*`, `focus_text_input`, `sync_text_and_pos`, `setup_font`, keyboard layout | 21 |
| Networking | `rbx_wasm_rna_*` (WebTransport: streams + datagrams), `emscripten_websocket_*`, `emscripten_start_fetch`, `js_fetch_file`, WebTransport probe | 29 |
| Storage | `rbx_opfs_*` (OPFS asset cache) | 19 |
| Threads/runtime | pthread create/cleanup, mailbox, futex, `emscripten_get_now`, keepalive, `exit` | rest |
| embind | `_embind_register_*` (+ `_embind_initialize_bindings` export) | 10 |
| Inline JS | `emscripten_asm_const_*` (EM_ASM blocks living in `WebClient.js`) | 4 |
| Crash/diagnostics | `report_crash`, `set_crash_attribute`, stack snapshot/unwind | few |
| Platform probes | `is_mobile_browser`, `has_keyboard`, `has_mouse`, `read_host_info_*`, `get_hardware_concurrency` | few |
| Linking/sharing | `js_linking_open_url`, `js_external_content_sharing_deliver` | 2 |
| WASI | `proc_exit`, `environ_*`, `clock_time_get`, `random_get`, `fd_pread` | 6 |

## Audio

FMOD mixes inside wasm (`FMOD_JS_Mix*` exports). Output goes through an AudioWorklet (`audio-processor-fast.js`) that reads a double buffer straight from shared wasm memory; the mixer thread waits on a futex that the worklet flips with `Atomics.store` + `Atomics.notify`.

## Rendering

WebGPU is preferred. The device is created by `WasmPlayer.js` before instantiation (`preinitializedWebGPUDevice`) with a high-performance adapter and features `texture-compression-bc` (required, else fall back to WebGL), `bc-sliced-3d`, `texture-formats-tier1`, `rg11b10ufloat-renderable`, `float32-filterable`, `timestamp-query`, `texture-compression-unaligned`. Shaders ship as `/shaders/shaders_webgpu.pack` in the VFS. The WebGPU calls use the emdawnwebgpu ABI: objects are integer handles into JS-side tables, and `emwgpuCreate*` exports let JS register new objects with the wasm side.
