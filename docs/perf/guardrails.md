# Performance guardrails

Verified: 2026-12-11 · Covers: `crates/charon-llvm/src/compiler.rs`

Rules for claiming a speed-up, and approaches already tried and dropped. Read this before optimising the compiler or host.

## A win only counts if the workload is the same

A faster run that simulates or draws less is a bug, not a win. Before reporting a gain, compare the Styx `stats` counters (`primitives`, `instances`, `triangles`, and `moving_primitives` for `town`/`physics`) (in each `scene_result` of the run's timeline) against a Wasmtime run (`--backend wasmtime`) on the same client build. They must match (physics counts within a few parts; it isn't bit-identical).

How it went wrong once: aggressive float fast-math in the LLVM backend made `town` and `physics` look much faster, because exploding physics parts fell out of the world and were destroyed.

## Compiler rules (`crates/charon-llvm`)

- Floats: FMA contraction (`contract`) only. Never `reassoc`, `arcp`, `nsz`, `nnan` or `afn`: they change physics results. `CompileConfig` keeps fast-math off by default.
- Keep shipped code version-independent: no hard-coded `WebClient.wasm` function indices. Hot-function selection must work on a build nobody has profiled.
- Prove codegen changes with `cargo test -p charon-llvm --test differential --test fuzz` and a parity check, not FPS alone.

## Benchmark hygiene

- Use a quiet machine: no other build or benchmark running.
- Release or `profiling` builds only; never compare debug builds.
- Compare runs on the same client build, place version, resolution and present mode.
- Use medians of several runs; a single run is noise.

## Ruled out, and why

| Idea | Why not |
|---|---|
| Raw stack switching under synchronous Wasmtime | Wasmtime keeps a thread-local chain of call states and panics when stacks interleave |
| Wasmtime `Collector::Null` for exceptions | Never frees exception objects: leaks until out of memory |
| `wasm-opt -O3` on the engine | Emscripten already ran it; a second pass takes very long and can renumber globals the host relies on |
| Fixing `env.memory` `min == max` in the binary | Bounds checks are already elided; breaks `--memory-mb` |
| Widening the LLVM `-O3` hot set a lot | Tested on Brookhaven (2026-12-11): ~50 % slower compile and lower FPS than a profiled hot set. Look at per-call overheads and the main-thread work split instead |
| Host-side filtering of redundant render state | wgpu-core already skips redundant pipeline and bind-group sets |
