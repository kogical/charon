//! Loading, patching, compiling and caching `WebClient.wasm`.
//!
//! The module is patched in memory before compilation: every wasm global gets an extra export
//! named `__charon_global_<index>`. The host needs them to clone a thread's TLS and thread
//! state into fiber instances (see `docs/host/threads-and-fibers.md`). Nothing else changes.

use std::path::{Path, PathBuf};
use std::time::Instant;

use wasmtime::bail;
use wasmtime::error::Context as _;
use wasmtime::{Config, Engine, Module, OptLevel};

/// Prefix of the global exports added by [`patch_global_exports`].
pub const GLOBAL_EXPORT_PREFIX: &str = "__charon_global_";

/// Native stack each wasm thread may use, in bytes. The engine recurses deeply (Luau, UI).
pub const MAX_WASM_STACK: usize = 16 << 20;

/// Build the wasmtime engine with every feature the web client needs. `profiler` only changes
/// what is reported to external profilers, not the generated code, so the `.cwasm` cache is
/// shared.
pub fn engine(profiler: crate::prof::WasmProfiler) -> wasmtime::Result<Engine> {
    let mut config = Config::new();
    config.profiler(profiler.strategy());
    config
        .wasm_threads(true)
        .shared_memory(true)
        .wasm_simd(true)
        .wasm_bulk_memory(true)
        .wasm_reference_types(true)
        .wasm_multi_value(true)
        .wasm_exceptions(true)
        .wasm_function_references(true)
        .wasm_gc(true)
        .async_stack_size(MAX_WASM_STACK + (1 << 20))
        .max_wasm_stack(MAX_WASM_STACK)
        .memory_reservation(1 << 32)
        .memory_guard_size(1 << 31)
        .cranelift_opt_level(OptLevel::Speed)
        .parallel_compilation(true);
    Engine::new(&config)
}

/// Number of globals a module defines (imported globals not counted; the engine has none).
fn count_globals(wasm: &[u8]) -> wasmtime::Result<u32> {
    for section in sections(wasm)? {
        if section.id == 6 {
            let mut r = Reader {
                data: section.body,
                pos: 0,
            };
            return r.leb_u32();
        }
    }
    Ok(0)
}

/// Return a copy of `wasm` whose export section also exports every global.
pub fn patch_global_exports(wasm: &[u8]) -> wasmtime::Result<Vec<u8>> {
    let globals = count_globals(wasm)?;
    let mut out = Vec::with_capacity(wasm.len() + 1024);
    out.extend_from_slice(&wasm[..8]);
    let mut patched = false;
    for section in sections(wasm)? {
        if section.id != 7 {
            out.extend_from_slice(section.raw);
            continue;
        }
        let mut r = Reader {
            data: section.body,
            pos: 0,
        };
        let count = r.leb_u32()?;
        let mut body = Vec::with_capacity(section.body.len() + 32 * globals as usize);
        write_leb(&mut body, count + globals);
        body.extend_from_slice(&section.body[r.pos..]);
        for g in 0..globals {
            let name = format!("{GLOBAL_EXPORT_PREFIX}{g}");
            write_leb(&mut body, u32::try_from(name.len())?);
            body.extend_from_slice(name.as_bytes());
            body.push(0x03); // global
            write_leb(&mut body, g);
        }
        out.push(7);
        write_leb(&mut out, u32::try_from(body.len())?);
        out.extend_from_slice(&body);
        patched = true;
    }
    if !patched {
        bail!("module has no export section");
    }
    Ok(out)
}

struct Section<'a> {
    id: u8,
    body: &'a [u8],
    raw: &'a [u8],
}

fn sections(wasm: &[u8]) -> wasmtime::Result<Vec<Section<'_>>> {
    if wasm.len() < 8 || &wasm[..4] != b"\0asm" {
        bail!("not a wasm module");
    }
    let mut r = Reader { data: wasm, pos: 8 };
    let mut out = Vec::new();
    while r.pos < wasm.len() {
        let start = r.pos;
        let id = r.byte()?;
        let len = r.leb_u32()? as usize;
        let body_start = r.pos;
        let end = body_start.checked_add(len).filter(|&e| e <= wasm.len());
        let end = end.context("truncated wasm section")?;
        out.push(Section {
            id,
            body: &wasm[body_start..end],
            raw: &wasm[start..end],
        });
        r.pos = end;
    }
    Ok(out)
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> wasmtime::Result<u8> {
        let b = *self.data.get(self.pos).context("unexpected end of wasm")?;
        self.pos += 1;
        Ok(b)
    }

    fn leb_u32(&mut self) -> wasmtime::Result<u32> {
        let mut result = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            result |= u32::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
        }
        bail!("bad LEB128")
    }
}

fn write_leb(out: &mut Vec<u8>, mut v: u32) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Compatibility hash combining wasmtime's precompile hash with [`GLOBAL_EXPORT_PREFIX`].
#[must_use]
pub fn compatibility_hash(engine: &Engine) -> u64 {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut h = DefaultHasher::new();
    engine.precompile_compatibility_hash().hash(&mut h);
    GLOBAL_EXPORT_PREFIX.hash(&mut h);
    h.finish()
}

/// Path to the cached `.cwasm` artifact for `version` under `cache_dir`.
#[must_use]
pub fn cwasm_path(engine: &Engine, version: &str, cache_dir: &Path) -> PathBuf {
    cache_dir.join(format!(
        "{version}-{:016x}.cwasm",
        compatibility_hash(engine)
    ))
}

/// Load the compiled module from `cache_dir`, or compile `wasm_path` and store it there.
///
/// The cache key combines `version` (the client version) with wasmtime's compatibility hash,
/// so a wasmtime upgrade recompiles instead of loading an incompatible artifact.
pub fn load_or_compile(
    engine: &Engine,
    wasm_path: &Path,
    version: &str,
    cache_dir: &Path,
) -> wasmtime::Result<Module> {
    let path = cwasm_path(engine, version, cache_dir);

    if path.exists() {
        let t = Instant::now();
        // SAFETY: the file was written by `Module::serialize` below with the same engine
        // configuration (the compatibility hash is part of the name) and nothing else writes
        // into this directory.
        #[allow(unsafe_code)]
        let module = unsafe { Module::deserialize_file(engine, &path) };
        match module {
            Ok(m) => {
                let elapsed = t.elapsed();
                tracing::info!("loaded compiled module {} in {elapsed:?}", path.display());
                crate::status::emit(&crate::status::StatusEvent::WasmReady {
                    elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
                    cached: true,
                });
                return Ok(m);
            }
            Err(e) => tracing::warn!("ignoring stale compiled module {}: {e:#}", path.display()),
        }
    }

    crate::status::emit(&crate::status::StatusEvent::PatchingWasm);
    let wasm =
        std::fs::read(wasm_path).with_context(|| format!("reading {}", wasm_path.display()))?;
    let wasm = patch_global_exports(&wasm)?;
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    crate::status::emit(&crate::status::StatusEvent::CompilingWasm {
        wasm_bytes: wasm.len() as u64,
        threads,
        backend: crate::BackendKind::Wasmtime,
    });
    tracing::info!(
        "compiling {} ({} MB); this takes a while the first time",
        wasm_path.display(),
        wasm.len() >> 20
    );
    let t = Instant::now();
    let module = Module::new(engine, &wasm).context("compiling WebClient.wasm")?;
    let elapsed = t.elapsed();
    tracing::info!("compiled in {elapsed:?}");
    std::fs::create_dir_all(cache_dir)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, module.serialize()?)?;
    std::fs::rename(&tmp, &path)?;
    crate::status::emit(&crate::status::StatusEvent::WasmReady {
        elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        cached: false,
    });
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_exports() {
        let wasm = wat::parse_str(
            r#"(module (global (mut i32) (i32.const 1)) (global i32 (i32.const 2))
                 (func (export "f")))"#,
        )
        .unwrap();
        let patched = patch_global_exports(&wasm).unwrap();
        let engine = Engine::default();
        let m = Module::new(&engine, &patched).unwrap();
        let names: Vec<_> = m.exports().map(|e| e.name().to_owned()).collect();
        assert_eq!(names, ["f", "__charon_global_0", "__charon_global_1"]);
    }
}
