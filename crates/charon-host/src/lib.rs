//! Native host for the web client engine.
//!
//! Implements the Emscripten and browser imports that `WebClient.js` normally provides,
//! on top of wasmtime, wgpu, winit and friends. See `docs/architecture.md`.

/// Wasm features the engine needs from the runtime (see `docs/webclient/wasm-module.md`).
pub const REQUIRED_WASM_FEATURES: &[&str] = &[
    "simd",
    "threads",
    "exceptions",
    "bulk-memory",
    "reference-types",
    "multi-value",
    "saturating-float-to-int",
    "sign-extension",
];
