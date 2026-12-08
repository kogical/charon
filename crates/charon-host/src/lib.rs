//! Native host for the web client engine.
//!
//! Implements the Emscripten and browser imports that `WebClient.js` normally provides,
//! on top of wasmtime, tokio and (for rendering) wgpu/winit. See `docs/architecture.md`.

// Raw access to shared wasm memory and loading precompiled modules need `unsafe`; every use is
// confined to `mem.rs` and `module.rs` and carries a SAFETY comment.
#![allow(unsafe_code)]
// Wasm values are 32-bit; casts between i32/u32/usize are the ABI, not accidents.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless,
    clippy::missing_panics_doc,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::needless_pass_by_value,
    clippy::similar_names,
    clippy::unnecessary_wraps,
    clippy::unreadable_literal,
    clippy::used_underscore_binding,
    clippy::wildcard_imports,
    clippy::doc_markdown,
    clippy::struct_field_names,
    missing_debug_implementations,
    unreachable_pub,
    clippy::must_use_candidate,
    clippy::missing_errors_doc
)]

pub mod abi;
mod asmconst;
pub mod audio;
pub mod embind;
mod fetch;
mod fiber;
pub mod gpu;
mod imports;
pub mod input;
pub mod mem;
pub mod module;
pub mod net;
mod opfs;
pub mod platform;
pub mod player;
pub mod prof;
pub mod runtime;
pub mod session;
pub mod stats;
pub mod status;
mod sys;
pub mod text_input;
mod threads;
pub mod timeline;
mod websocket;
mod webtransport;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use wasmtime::error::Context as _;
use wasmtime::{Linker, MemoryType, SharedMemory};

pub use player::{HostConfig, LaunchOptions, prepare};
pub use runtime::Runtime;
pub use session::{EngineResult, Session, SessionHandle};
pub use wasmtime::Error;

/// Memory pages `WasmPlayer.js` uses (`FIntWasmMemoryPages`, default 32768 = 2 GiB).
pub const DEFAULT_MEMORY_PAGES: u32 = 32768;
/// Maximum safe wasm32 memory pages (65,535 pages = 4 GiB - 64 KiB, avoiding `u32` wrap at 4 GiB).
pub const MAX_WASM32_MEMORY_PAGES: u32 = 65535;
/// Minimum wasm linear memory pages (512 MiB).
pub const MIN_WASM32_MEMORY_PAGES: u32 = 8192;

/// Convert a memory cap in MiB to wasm 64 KiB pages, clamped to `[512 MiB, 4 GiB - 64 KiB]`.
#[must_use]
pub fn memory_pages_from_mb(mb: u32) -> u32 {
    mb.saturating_mul(16)
        .clamp(MIN_WASM32_MEMORY_PAGES, MAX_WASM32_MEMORY_PAGES)
}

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

/// Compile (or load from cache) and link the engine. Rung 1 of the bring-up.
pub fn load(config: HostConfig, net: net::Net) -> wasmtime::Result<&'static Runtime> {
    let engine = module::engine(config.wasm_profiler)?;
    let module = module::load_or_compile(
        &engine,
        &config.wasm_path,
        &config.version,
        &config.cache_dir.join("compiled"),
    )?;
    let pages = config
        .memory_mb
        .map(memory_pages_from_mb)
        .or_else(|| {
            config.flags["applicationSettings"]["FIntWasmMemoryPages"]
                .as_str()
                .and_then(|s| s.parse().ok())
        })
        .unwrap_or(DEFAULT_MEMORY_PAGES)
        .min(MAX_WASM32_MEMORY_PAGES);
    tracing::info!(
        "Wasm Memory Bytes = {} Pages = {pages}",
        u64::from(pages) << 16
    );
    let memory = SharedMemory::new(&engine, MemoryType::shared(pages, pages)?)?;
    let mut linker = Linker::new(&engine);
    imports::register_all(&mut linker, &module)?;
    // One Runtime per process (until `exit_process`); leaking avoids contended `Arc<Runtime>`
    // refcount traffic on every hot host import across 20+ engine threads.
    Ok(Box::leak(Box::new(Runtime::new(
        config, engine, module, memory, linker, net,
    ))))
}

/// Instantiate the main thread and run it the way the glue + `WasmPlayer.js` do: constructors,
/// `onRuntimeInitialized` setup, `main`, then the event/main loop. Returns when the engine exits
/// or `config.run_for` elapses.
pub fn run_main_thread(rt: &'static Runtime) -> wasmtime::Result<()> {
    let t = Instant::now();
    let mut store = runtime::instantiate(
        rt,
        rt.main_queue.clone(),
        true,
        Arc::default(),
        "main".into(),
    )?;
    tracing::info!("instantiated main thread in {:?}", t.elapsed());
    timeline::mark("instantiated", serde_json::Value::Null);
    let ex = store.data().ex()?;
    let r = ex.call_ctors.call(&mut store, ());
    runtime::handle_call(&mut store, "__wasm_call_ctors", r)?;
    timeline::mark("ctors_done", serde_json::Value::Null);
    tracing::info!(
        "constructors done (main pthread {:#x})",
        rt.main_ptr.load(Ordering::Relaxed)
    );
    player::on_runtime_initialized(&mut store).context("onRuntimeInitialized")?;
    match player::call_main(&mut store)? {
        Some(code) if store.data().keepalive() == 0 => {
            tracing::info!("main() returned {code}");
            return Ok(());
        }
        Some(code) => tracing::info!("main() returned {code}, runtime kept alive"),
        None => tracing::info!("main() unwound to the event loop"),
    }
    timeline::mark("main_loop", serde_json::Value::Null);
    let deadline = rt.config.run_for.map(|d| Instant::now() + d);
    match runtime::event_loop(&mut store, deadline) {
        Err(e) if e.downcast_ref::<runtime::Unwind>() == Some(&runtime::Unwind::Exit(0)) => Ok(()),
        other => other,
    }
}

/// Terminate the process immediately without running C `atexit` destructors.
///
/// Engine pthreads stay blocked inside wasm and the window is kept alive so the Vulkan surface
/// doesn't segfault; `std::process::exit` can deadlock in Vulkan/PipeWire `atexit` handlers and
/// leave the window hanging on screen.
pub fn exit_process(code: i32) -> ! {
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn _exit(status: i32) -> !;
        }
        // SAFETY: immediate process termination after flushing stdio buffers.
        unsafe { _exit(code) }
    }
    #[cfg(not(unix))]
    {
        std::process::exit(code)
    }
}

/// Import hit table (see `stats.rs`).
pub fn import_report(rt: &Runtime) -> String {
    rt.stats.report()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_mb_clamps_to_wasm32_bounds() {
        assert_eq!(memory_pages_from_mb(0), MIN_WASM32_MEMORY_PAGES);
        assert_eq!(memory_pages_from_mb(2048), 32768);
        assert_eq!(memory_pages_from_mb(4096), MAX_WASM32_MEMORY_PAGES);
        assert_eq!(memory_pages_from_mb(8192), MAX_WASM32_MEMORY_PAGES);
    }
}
