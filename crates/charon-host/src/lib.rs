//! Native host for the web client engine.
//!
//! Implements the Emscripten and browser imports that `WebClient.js` normally provides,
//! on top of wasmtime, tokio and (for rendering) wgpu/winit. See `docs/overview/architecture.md`.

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
pub mod backend;
pub mod embind;
mod fetch;
mod fiber;
mod fiber_user;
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
mod webcodecs;
mod websocket;
mod webtransport;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use wasmtime::error::Context as _;
use wasmtime::{Linker, MemoryType, SharedMemory};

pub use backend::{BackendKind, EngineBackend, HostCx, HostStore};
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

/// Compile settings for the LLVM backend. The `CHARON_LLVM_*` variables are development knobs
/// (profile-guided hot set, worker count); defaults need no profile and work on any build.
fn llvm_compile_config() -> charon_llvm::CompileConfig {
    let hot_funcs = std::env::var("CHARON_LLVM_HOT_PROFILE").ok().and_then(|p| {
        let max = std::env::var("CHARON_LLVM_HOT")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(5_000);
        charon_llvm::load_hot_profile(std::path::Path::new(&p))
            .ok()
            .map(|all| {
                // `load_hot_profile` is a HashSet; reload ordered lines to take top `max`.
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                let top: std::collections::HashSet<usize> = text
                    .lines()
                    .filter_map(|l| {
                        let l = l.trim();
                        if l.is_empty() || l.starts_with('#') {
                            return None;
                        }
                        l.split_whitespace().next()?.parse::<usize>().ok()
                    })
                    .take(max)
                    .collect();
                if top.is_empty() { all } else { top }
            })
    });
    let mut llvm_cfg = charon_llvm::CompileConfig {
        opt_all: false,
        hot_funcs,
        max_hot_funcs: 4_000,
        contract_f32: std::env::var("CHARON_LLVM_CONTRACT").map_or(true, |v| v != "0"),
        fast_math_f32: false,
        explicit_bounds_checks: false,
        initial_exec_tls: true,
        unchecked_indirect_calls: std::env::var("CHARON_LLVM_CHECKED_CALLS")
            .map_or(true, |v| v == "0"),
        verify_ir: false,
        ..charon_llvm::CompileConfig::default()
    };
    if let Ok(w) = std::env::var("CHARON_LLVM_WORKERS")
        && let Ok(n) = w.parse::<usize>()
        && n > 0
    {
        llvm_cfg.workers = n;
    }
    if let Ok(h) = std::env::var("CHARON_LLVM_HOT")
        && let Ok(n) = h.parse::<usize>()
    {
        llvm_cfg.max_hot_funcs = n;
    }
    llvm_cfg
}

/// Why the LLVM backend can't run on this machine, or `None` when it can.
pub fn llvm_unavailable_reason() -> Option<String> {
    charon_llvm::check_available()
        .err()
        .map(|e| format!("{e:#}"))
}

/// The backend that will actually run: `requested`, unless it is LLVM and this machine can't
/// run it (non-x86-64, no libLLVM, no `ld.lld`), in which case Wasmtime.
pub fn effective_backend(requested: BackendKind) -> BackendKind {
    match requested {
        BackendKind::Llvm => match charon_llvm::check_available() {
            Ok(()) => BackendKind::Llvm,
            Err(e) => {
                tracing::warn!("LLVM backend unavailable ({e:#}); using Wasmtime");
                BackendKind::Wasmtime
            }
        },
        BackendKind::Wasmtime => BackendKind::Wasmtime,
    }
}

/// File name suffix (after `<version>-`) of the compiled engine `backend` caches in
/// `<cache>/compiled/`, after falling back as [`effective_backend`] does.
pub fn compiled_suffix(backend: BackendKind) -> wasmtime::Result<String> {
    match effective_backend(backend) {
        BackendKind::Llvm => {
            let key = charon_llvm::cache_key(&llvm_compile_config())
                .map_err(|e| wasmtime::format_err!("{e:#}"))?;
            Ok(format!("llvm-{key}.so"))
        }
        BackendKind::Wasmtime => {
            let engine = module::engine(prof::WasmProfiler::None)?;
            Ok(format!(
                "{:016x}.cwasm",
                module::compatibility_hash(&engine)
            ))
        }
    }
}

/// Compile (or find cached) the LLVM AOT shared object for `config`.
pub fn compile_llvm_aot(
    config: &HostConfig,
) -> wasmtime::Result<(std::path::PathBuf, charon_llvm::ParsedModule)> {
    let t = Instant::now();
    let wasm_bytes = std::fs::read(&config.wasm_path)
        .with_context(|| format!("reading {}", config.wasm_path.display()))?;
    let parsed =
        charon_llvm::ParsedModule::parse(wasm_bytes).map_err(|e| wasmtime::format_err!("{e:#}"))?;
    let llvm_cfg = llvm_compile_config();
    let key = charon_llvm::cache_key(&llvm_cfg).map_err(|e| wasmtime::format_err!("{e:#}"))?;
    let so_dir = config.cache_dir.join("compiled");
    std::fs::create_dir_all(&so_dir)?;
    let so_path = so_dir.join(format!("{}-llvm-{key}.so", config.version));
    if so_path.exists() {
        crate::status::emit(&crate::status::StatusEvent::WasmReady {
            elapsed_ms: t.elapsed().as_millis() as u64,
            cached: true,
        });
        tracing::info!(
            "loaded cached LLVM AOT {} in {:?}",
            so_path.display(),
            t.elapsed()
        );
    } else {
        let wasm_bytes_len = parsed.wasm_bytes.len() as u64;
        crate::status::emit(&crate::status::StatusEvent::CompilingWasm {
            wasm_bytes: wasm_bytes_len,
            threads: llvm_cfg.workers,
            backend: crate::BackendKind::Llvm,
        });
        let report = charon_llvm::compile_module_to_so(&parsed, &so_path, &llvm_cfg)
            .map_err(|e| wasmtime::format_err!("{e:#}"))?;
        crate::status::emit(&crate::status::StatusEvent::WasmReady {
            elapsed_ms: report.elapsed_ms as u64,
            cached: false,
        });
        tracing::info!(
            "compiled LLVM AOT {} ({} hot, {} cold, {} chunks) in {} ms",
            so_path.display(),
            report.hot_funcs,
            report.cold_funcs,
            report.chunks,
            report.elapsed_ms
        );
        remove_stale_llvm_objects(&so_dir, &so_path);
    }
    Ok((so_path, parsed))
}

/// Shared objects are ~160 MB each; drop ones built by an older compiler, LLVM or CPU.
fn remove_stale_llvm_objects(dir: &std::path::Path, keep: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        let same_build = keep
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split_once("-llvm-"))
            .map(|(version, _)| format!("{version}-llvm-"));
        let is_llvm_so = path
            .file_name()
            .and_then(|n| n.to_str())
            .zip(same_build)
            .is_some_and(|(n, prefix)| {
                n.starts_with(&prefix)
                    && std::path::Path::new(n)
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("so"))
            });
        if is_llvm_so && path != keep {
            match std::fs::remove_file(&path) {
                Ok(()) => tracing::info!("removed stale LLVM AOT {}", path.display()),
                Err(e) => tracing::warn!("couldn't remove {}: {e}", path.display()),
            }
        }
    }
}

/// Compile (or load from cache) and link the engine. Rung 1 of the bring-up.
pub fn load(mut config: HostConfig, net: net::Net) -> wasmtime::Result<&'static Runtime> {
    config.backend = effective_backend(config.backend);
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

    if config.backend == BackendKind::Llvm {
        match load_llvm(&config, pages) {
            Ok((backend, exports, mem, stats)) => {
                log_backend(&config, pages);
                let rt = Box::leak(Box::new(Runtime::new(
                    config,
                    backend,
                    Some(exports),
                    mem,
                    stats,
                    net,
                )));
                sys::init_fast_clock(rt.epoch_ms_at_start, rt.started, rt.mem);
                return Ok(rt);
            }
            Err(e) => {
                tracing::warn!("LLVM backend failed ({e:#}); falling back to Wasmtime");
                config.backend = BackendKind::Wasmtime;
            }
        }
    }

    log_backend(&config, pages);
    let engine = module::engine(config.wasm_profiler)?;
    let module = module::load_or_compile(
        &engine,
        &config.wasm_path,
        &config.version,
        &config.cache_dir.join("compiled"),
    )?;
    let memory = SharedMemory::new(&engine, MemoryType::shared(pages, pages)?)?;
    let mut linker = Linker::new(&engine);
    imports::register_all(&mut linker, &module)?;
    let mem = mem::Mem::new(&memory);
    let stats = stats::ImportStats::new(&module, config.collect_stats, config.import_timing);
    let backend = EngineBackend::Wasmtime {
        engine,
        module,
        memory,
        linker,
    };
    // One Runtime per process (until `exit_process`); leaking avoids contended `Arc<Runtime>`
    // refcount traffic on every hot host import across 20+ engine threads.
    Ok(Box::leak(Box::new(Runtime::new(
        config, backend, None, mem, stats, net,
    ))))
}

fn log_backend(config: &HostConfig, pages: u32) {
    tracing::info!(
        "Wasm Memory Bytes = {} Pages = {pages} Backend = {}",
        u64::from(pages) << 16,
        config.backend
    );
}

/// Compile (or load cached) and map the LLVM AOT engine.
fn load_llvm(
    config: &HostConfig,
    pages: u32,
) -> wasmtime::Result<(
    EngineBackend,
    Arc<runtime::Exports>,
    mem::Mem,
    stats::ImportStats,
)> {
    let (so_path, parsed) = compile_llvm_aot(config)?;
    let import_names: Vec<String> = parsed.func_imports.iter().map(|i| i.name.clone()).collect();
    let stats =
        stats::ImportStats::from_names(import_names, config.collect_stats, config.import_timing);
    let fast_timers = !config.collect_stats && !config.import_timing;
    let import_ptrs = imports::build_llvm_imports(&parsed, fast_timers)?;
    let linear_mem =
        charon_llvm::LinearMemory::new(pages).map_err(|e| wasmtime::format_err!("{e:#}"))?;
    let mem = mem::Mem::from_raw(linear_mem.base_ptr(), linear_mem.len_bytes());
    let loaded = Arc::new(
        charon_llvm::LoadedModule::load(&so_path, &parsed, linear_mem, import_ptrs)
            .map_err(|e| wasmtime::format_err!("{e:#}"))?,
    );
    let exports = Arc::new(runtime::Exports::from_llvm(&loaded)?);
    Ok((EngineBackend::Llvm { module: loaded }, exports, mem, stats))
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
