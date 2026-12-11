# Rendering

Verified: 2026-12-11 · Covers: `crates/charon-host/src/gpu`, `crates/charon-host/src/platform.rs`, `crates/charon-player/src/window.rs`

How the engine's WebGPU calls reach the screen. Code: `crates/charon-host/src/gpu/` and the window in `crates/charon-player/src/window.rs`.

## Shape

- `charon-player run --window` runs a winit event loop on the process main thread. The engine runs on its own `wasm-main` thread and renders from there.
- Before the engine starts, the host creates the wgpu device for the window, the way `WasmPlayer.js` pre-creates one: high-performance adapter, the adapter's subset of the texture-compression and float features the page asks for, default limits.
- `gpu/imports.rs` ports the emdawnwebgpu imports from the glue, with the glue's struct offsets. The engine allocates each WebGPU object in wasm memory (`emwgpuCreate*`); `Objects` maps that address to the wgpu object.
- Enum tables are in `gpu/enums.rs`: 1-based (0 = undefined), except binding types, where 0 = not used, 1 = undefined and real values start at 2.
- `presentBrowserFrame` submits, copies the engine's texture into the surface texture and presents. The present mode comes from `--present-mode` (vsync by default).
- `queue.writeBuffer`/`writeTexture` go through `UploadRing` (`gpu/mod.rs`); command buffers are finished on a `wgpu-submit` thread, and a `wgpu-poll` thread polls the device for `mapAsync` and similar completions, which are posted back to the calling engine thread.

## Host overlays

`gpu/overlay.rs` draws on top of the engine's frame: the focused `TextBox` (text, selection, caret, in the font the game asked for) and the `--show-debug` HUD. Text is laid out with Parley and rasterised on the CPU with `vello_cpu`. The GPU `vello` crate is avoided because it pins its own wgpu version.

## Gotchas

- WebGPU reports errors through the device, so a failing import logs (rate-limited) and returns 0 instead of trapping; wgpu panics are caught.
- The `EM_ASM` blocks that check `rbxDeviceLost` / `.lost.then` must answer "not lost" (they return 0, `asmconst.rs`), or the engine recreates its renderer every frame and never draws.
- On shutdown, keep the window alive until `process::exit`: dropping it while the surface lives segfaults in the Vulkan driver.
- Frame pacing: the browser presents from `requestAnimationFrame`; charon presents directly in `presentBrowserFrame`, so the rAF-pacing imports in `platform.rs` only keep counters. rAF callbacks fire once per monitor refresh with vsync and every 1 ms uncapped (16 ms headless).
- WebCodecs video decoding (`webcodecs.rs`) is not ported: charon answers like a browser that supports no decoder config.
