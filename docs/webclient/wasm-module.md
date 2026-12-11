# WebClient.wasm

Verified: 2026-12-11 · Covers: `compat/baseline.json`

The shape of the engine binary and what it needs from a runtime. Verified against `version-aef21dbbee1e453e` (0.749) unless noted.

For the current import and export list, run `just webclient-fetch` (saves to `.cache/webclient/<version>/`), then `just wasm-info .cache/webclient/<version>/WebClient.wasm`. `compat/baseline.json` holds the signatures of the last verified build.

## Shape

- About 104 MB, ~156k functions, a few hundred imports (388 in 0.750), under 100 exports.
- No name section, no DWARF: profilers show `wasm[0]::function[N]`.
- Built with Emscripten: pthreads, embind, JSPI, emdawnwebgpu.

## Features it needs

simd128, threads (shared memory + atomics), exception handling with `exnref` (the new proposal, not legacy `try`/`catch`), bulk memory, reference types, multi-value, saturating float-to-int, sign extension. Found by validating with each feature disabled (`wasm-tools validate --features=all,-<f>`). The host's list is in `crates/charon-host/src/lib.rs`.

## Memory

Imported `env.memory`, shared, `initial == maximum`, sized by the `FIntWasmMemoryPages` flag (2 GiB by default; the app and `--memory-mb` can raise it to just under 4 GiB). It never grows.

## Threads and JSPI

Every pthread is a Web Worker running the same module and memory; the engine starts 16+ of them. Cross-thread calls use Emscripten's mailbox and proxying.

Imports named `__asyncjs__*` are JSPI: the wasm stack suspends while JS awaits. They cover OPFS I/O, the main-thread futex wait, and the engine's **fibers** (`__asyncjs__create_suspended_fiber_js`, `__asyncjs__fiber_transfer_js`, with `fiber_entry` exported). The engine's coroutines are JSPI stack switching, not wasm stack-switching instructions.

## Import groups

WebGPU (emdawnwebgpu), WebGL2 (unused by charon), input and window, text-input overlay, networking (fetch, WebSocket, WebTransport `rbx_wasm_rna_*`), OPFS storage, threads and runtime, embind, `EM_ASM`, crash reporting, platform probes, WASI basics. [host/io.md](../host/io.md) maps each group to its host file.
