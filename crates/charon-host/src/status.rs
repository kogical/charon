//! Structured JSON-lines status events emitted on stderr when `--status-json` is enabled.
//!
//! Used by `charon` to drive the live compilation and shader-warmup visualizers without
//! scraping human-readable logs. When disabled (the default), [`emit`] is a single relaxed atomic
//! load.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static JSON_ENABLED: AtomicBool = AtomicBool::new(false);
static SHADERS_COMPILED: AtomicU64 = AtomicU64::new(0);
static PIPELINES_COMPILED: AtomicU64 = AtomicU64::new(0);

/// Enable emitting structured [`StatusEvent`] JSON lines to stderr.
pub fn enable_json() {
    JSON_ENABLED.store(true, Ordering::Relaxed);
}

/// Whether structured JSON status output is enabled.
#[must_use]
pub fn is_json_enabled() -> bool {
    JSON_ENABLED.load(Ordering::Relaxed)
}

/// Lifecycle and build events emitted by `charon` when `--status-json` is active.
#[derive(Debug, Clone)]
pub enum StatusEvent {
    /// Resolved client build version.
    ClientVersion { version: String },
    /// Progress while downloading `WebClient.wasm`.
    Downloading {
        bytes: u64,
        total_bytes: Option<u64>,
    },
    /// Patching `WebClient.wasm` global exports before compilation.
    PatchingWasm,
    /// Compiling `WebClient.wasm` ahead of time with `backend` (after any LLVM fallback).
    CompilingWasm {
        wasm_bytes: u64,
        threads: usize,
        backend: crate::BackendKind,
    },
    /// `WebClient.wasm` is compiled or loaded from `.cwasm` cache.
    WasmReady { elapsed_ms: u64, cached: bool },
    /// A WebGPU shader module was compiled.
    ShaderCompiled { shaders: u64, pipelines: u64 },
    /// A WebGPU render or compute pipeline was compiled.
    PipelineCompiled {
        kind: &'static str,
        shaders: u64,
        pipelines: u64,
    },
    /// The first frame was presented to the window.
    FirstFrame {
        width: u32,
        height: u32,
        shaders: u64,
        pipelines: u64,
    },
}

impl StatusEvent {
    fn to_json(&self) -> serde_json::Value {
        match self {
            Self::ClientVersion { version } => serde_json::json!({
                "event": "client_version",
                "version": version,
            }),
            Self::Downloading { bytes, total_bytes } => serde_json::json!({
                "event": "downloading",
                "bytes": bytes,
                "total_bytes": total_bytes,
            }),
            Self::PatchingWasm => serde_json::json!({
                "event": "patching_wasm",
            }),
            Self::CompilingWasm {
                wasm_bytes,
                threads,
                backend,
            } => serde_json::json!({
                "event": "compiling_wasm",
                "wasm_bytes": wasm_bytes,
                "threads": threads,
                "backend": backend.to_string(),
            }),
            Self::WasmReady { elapsed_ms, cached } => serde_json::json!({
                "event": "wasm_ready",
                "elapsed_ms": elapsed_ms,
                "cached": cached,
            }),
            Self::ShaderCompiled { shaders, pipelines } => serde_json::json!({
                "event": "shader_compiled",
                "shaders": shaders,
                "pipelines": pipelines,
            }),
            Self::PipelineCompiled {
                kind,
                shaders,
                pipelines,
            } => serde_json::json!({
                "event": "pipeline_compiled",
                "kind": kind,
                "shaders": shaders,
                "pipelines": pipelines,
            }),
            Self::FirstFrame {
                width,
                height,
                shaders,
                pipelines,
            } => serde_json::json!({
                "event": "first_frame",
                "width": width,
                "height": height,
                "shaders": shaders,
                "pipelines": pipelines,
            }),
        }
    }
}

/// Write a single JSON line to stderr if `--status-json` is enabled (and to the `--timeline`).
pub fn emit(event: &StatusEvent) {
    let json = is_json_enabled();
    if !json && !crate::timeline::enabled() {
        return;
    }
    let value = event.to_json();
    crate::timeline::status(&value);
    if !json {
        return;
    }
    if let Ok(line) = serde_json::to_string(&value) {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{line}");
        let _ = err.flush();
    }
}

/// Record a compiled WebGPU shader module and emit [`StatusEvent::ShaderCompiled`].
pub fn record_shader_compiled() {
    let shaders = SHADERS_COMPILED.fetch_add(1, Ordering::Relaxed) + 1;
    let pipelines = PIPELINES_COMPILED.load(Ordering::Relaxed);
    emit(&StatusEvent::ShaderCompiled { shaders, pipelines });
}

/// Record a compiled WebGPU pipeline (`"render"` or `"compute"`) and emit
/// [`StatusEvent::PipelineCompiled`].
pub fn record_pipeline_compiled(kind: &'static str) {
    let pipelines = PIPELINES_COMPILED.fetch_add(1, Ordering::Relaxed) + 1;
    let shaders = SHADERS_COMPILED.load(Ordering::Relaxed);
    emit(&StatusEvent::PipelineCompiled {
        kind,
        shaders,
        pipelines,
    });
}

/// Emit [`StatusEvent::FirstFrame`] with current shader/pipeline totals.
pub fn record_first_frame(width: u32, height: u32) {
    let shaders = SHADERS_COMPILED.load(Ordering::Relaxed);
    let pipelines = PIPELINES_COMPILED.load(Ordering::Relaxed);
    emit(&StatusEvent::FirstFrame {
        width,
        height,
        shaders,
        pipelines,
    });
}

/// Shader modules and pipelines compiled so far.
pub(crate) fn compiled_totals() -> (u64, u64) {
    (
        SHADERS_COMPILED.load(Ordering::Relaxed),
        PIPELINES_COMPILED.load(Ordering::Relaxed),
    )
}
