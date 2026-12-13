//! Streaming chunked parallel Wasm → LLVM-23 AOT compiler and `ld.lld` shared-object linker.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_int, c_uint};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use rayon::prelude::*;

use crate::llvm_sys::{
    EMPTY, LLVMAddClause, LLVMAddFunction, LLVMAddGlobal, LLVMAppendBasicBlockInContext,
    LLVMArrayType2, LLVMBuildCall2, LLVMBuildExtractValue, LLVMBuildGEP2, LLVMBuildInvoke2,
    LLVMBuildLandingPad, LLVMBuildLoad2, LLVMBuildMemMove, LLVMBuildRet, LLVMBuildRetVoid,
    LLVMBuildStore, LLVMCodeGenLevelAggressive, LLVMCodeGenLevelDefault, LLVMCodeGenLevelLess,
    LLVMCodeGenLevelNone, LLVMCodeModelDefault, LLVMConstArray2, LLVMConstInt, LLVMConstNull,
    LLVMConstPointerNull, LLVMContextCreate, LLVMContextDispose, LLVMCreateBuilderInContext,
    LLVMCreatePassBuilderOptions, LLVMCreateTargetMachine, LLVMDisposeBuilder, LLVMDisposeModule,
    LLVMDisposePassBuilderOptions, LLVMDisposeTargetMachine, LLVMFunctionType,
    LLVMGetDefaultTargetTriple, LLVMGetErrorMessage, LLVMGetHostCPUFeatures, LLVMGetHostCPUName,
    LLVMGetNamedFunction, LLVMGetParam, LLVMGetTargetFromTriple, LLVMHiddenVisibility,
    LLVMInitialExecTLSModel, LLVMInitializeX86AsmPrinter, LLVMInitializeX86Target,
    LLVMInitializeX86TargetInfo, LLVMInitializeX86TargetMC, LLVMInt32TypeInContext,
    LLVMInt64TypeInContext, LLVMLocalDynamicTLSModel, LLVMModuleCreateWithNameInContext,
    LLVMObjectFile, LLVMParseCommandLineOptions, LLVMPointerTypeInContext,
    LLVMPositionBuilderAtEnd, LLVMPrintModuleToString, LLVMRelocPIC, LLVMReturnStatusAction,
    LLVMRunPasses, LLVMSetGlobalConstant, LLVMSetInitializer, LLVMSetPersonalityFn,
    LLVMSetTailCallKind, LLVMSetTarget, LLVMSetThreadLocalMode, LLVMSetVisibility,
    LLVMStructTypeInContext, LLVMTailCallKindMustTail, LLVMTargetMachineEmitToFile,
    LLVMTargetMachineRef, LLVMTargetRef, LLVMTypeRef, LLVMValueRef, LLVMVerifyModule,
    LLVMVoidTypeInContext, add_uwtable_attr, cstr, take_llvm_message,
};
use crate::translate::{ChunkBuilder, llvm_func_type_in_ctx};
use crate::wasm_mod::{FuncStats, ParsedModule};

static LLVM_INIT: Once = Once::new();

fn init_llvm() -> Result<()> {
    crate::llvm_sys::load().map_err(|e| anyhow::anyhow!(e))?;
    LLVM_INIT.call_once(|| unsafe {
        LLVMInitializeX86TargetInfo();
        LLVMInitializeX86Target();
        LLVMInitializeX86TargetMC();
        LLVMInitializeX86AsmPrinter();

        // Duplicate indirect branches into every case of large `br_table` VM dispatch loops
        // (e.g. Luau bytecode interpreters) for hardware ITTAGE branch prediction.
        let arg0 = c"charon-llvm";
        let arg1 = c"-tail-dup-indirect-size=100";
        let argv: [*const c_char; 2] = [arg0.as_ptr(), arg1.as_ptr()];
        LLVMParseCommandLineOptions(2, argv.as_ptr(), std::ptr::null());
    });
    Ok(())
}

/// Checks that this machine can run the LLVM backend: x86-64 Linux, a loadable libLLVM
/// (>= [`MIN_LLVM_MAJOR`](crate::llvm_sys::MIN_LLVM_MAJOR)) and the `ld.lld` linker.
pub fn check_available() -> Result<()> {
    if !cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        bail!("the LLVM backend supports x86-64 Linux only");
    }
    crate::llvm_sys::load().map_err(|e| anyhow::anyhow!(e))?;
    if find_linker().is_none() {
        bail!("`ld.lld` not found (install lld)");
    }
    Ok(())
}

/// Identifies everything that changes the generated machine code: this crate's sources,
/// the libLLVM version, the host CPU and the compile settings. Use it in the cache file name
/// so a changed compiler or CPU never loads a stale shared object.
pub fn cache_key(config: &CompileConfig) -> Result<String> {
    use std::hash::{Hash, Hasher};
    init_llvm()?;
    let target = TargetInfo::host();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    env!("CHARON_LLVM_SRC_HASH").hash(&mut h);
    crate::llvm_sys::version().hash(&mut h);
    (&target.triple, &target.cpu, &target.features).hash(&mut h);
    (
        config.opt_all,
        config.max_hot_funcs,
        config.contract_f32,
        config.fast_math_f32,
        config.explicit_bounds_checks,
        config.initial_exec_tls,
        config.unchecked_indirect_calls,
    )
        .hash(&mut h);
    if let Some(hot) = &config.hot_funcs {
        let mut v: Vec<_> = hot.iter().copied().collect();
        v.sort_unstable();
        v.hash(&mut h);
    }
    Ok(format!("{:016x}", h.finish()))
}

/// Configuration for AOT compilation.
#[derive(Debug, Clone)]
pub struct CompileConfig {
    /// Optimize every function at `-O3` (good for small test modules; avoid on 156k-func modules).
    pub opt_all: bool,
    /// Explicit set of defined function indices (`0..num_defined`) to compile at `-O3` in `.text.hot`.
    /// When `None` and `!opt_all`, uses the automatic static hot-function selector.
    pub hot_funcs: Option<HashSet<usize>>,
    /// Maximum number of functions automatically selected for `-O3` when `hot_funcs` is `None`.
    pub max_hot_funcs: usize,
    /// Allow FMA contraction (`contract` ONLY, i.e., `-ffp-contract=fast`) on `f32`/`f32x4`
    /// `add`/`sub`/`mul` in hot `-O3` functions. Strictly preserves NaN/Inf/signed-zero/order
    /// (`reassoc`, `arcp`, `nsz`, `nnan` remain disabled).
    pub contract_f32: bool,
    /// Enable aggressive fast-math (`contract`, `reassoc`, `nsz`, `arcp`) on `f32`/`f32x4`
    /// arithmetic in hot `-O3` functions. Disabled by default (can diverge physics/geometry).
    pub fast_math_f32: bool,
    /// Emit explicit memory bounds checks instead of relying purely on 8 GiB guard pages.
    pub explicit_bounds_checks: bool,
    /// Use `initial-exec` TLS for Wasm globals (single-instruction `fs:` access; recommended for
    /// long-lived main modules like `WebClient.wasm`; keep `false` for many short-lived tests).
    pub initial_exec_tls: bool,
    /// Skip the table bounds and signature checks on `call_indirect`. Only for a trusted
    /// module that never traps there: a bad index or signature becomes undefined behaviour
    /// (a null slot faults) instead of a Wasm trap.
    pub unchecked_indirect_calls: bool,
    /// Run `LLVMVerifyModule` on every generated chunk (useful in tests/debug).
    pub verify_ir: bool,
    /// Maximum parallel LLVM worker threads.
    pub workers: usize,
}

/// Leave space for the desktop and filesystem cache when several large O3 chunks overlap.
/// MemAvailable includes reclaimable cache and excludes memory already in use by other apps.
fn worker_limit(meminfo: &str) -> usize {
    let available_kib = meminfo.lines().find_map(|line| {
        line.strip_prefix("MemAvailable:")?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    });
    match available_kib {
        Some(kib) => (kib / (768 * 1024)).clamp(1, 8) as usize,
        None => 4,
    }
}

impl Default for CompileConfig {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
        let max_workers =
            worker_limit(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
        Self {
            opt_all: false,
            hot_funcs: None,
            max_hot_funcs: 5_000,
            contract_f32: true,
            fast_math_f32: false,
            explicit_bounds_checks: false,
            initial_exec_tls: false,
            unchecked_indirect_calls: false,
            verify_ir: false,
            workers: cpus.clamp(1, max_workers),
        }
    }
}

/// Compilation summary returned by [`compile_module_to_so`].
#[derive(Debug, Clone)]
pub struct CompileReport {
    pub total_funcs: usize,
    pub hot_funcs: usize,
    pub cold_funcs: usize,
    pub chunks: usize,
    pub elapsed_ms: u128,
}

struct TargetInfo {
    triple: String,
    cpu: String,
    features: String,
}

impl TargetInfo {
    fn host() -> Self {
        unsafe {
            let triple_p = LLVMGetDefaultTargetTriple();
            let cpu_p = LLVMGetHostCPUName();
            let feat_p = LLVMGetHostCPUFeatures();
            let triple = take_llvm_message(triple_p);
            let cpu = take_llvm_message(cpu_p);
            let features = take_llvm_message(feat_p);
            Self {
                triple,
                cpu,
                features,
            }
        }
    }

    unsafe fn create_target_machine(&self, opt_level: c_int) -> Result<LLVMTargetMachineRef> {
        unsafe {
            let triple_c = cstr(&self.triple);
            let cpu_c = cstr(&self.cpu);
            let feat_c = cstr(&self.features);
            let mut target: LLVMTargetRef = std::ptr::null_mut();
            let mut err: *mut c_char = std::ptr::null_mut();
            if LLVMGetTargetFromTriple(triple_c.as_ptr(), &raw mut target, &raw mut err) != 0 {
                bail!("LLVMGetTargetFromTriple failed: {}", take_llvm_message(err));
            }
            let tm = LLVMCreateTargetMachine(
                target,
                triple_c.as_ptr(),
                cpu_c.as_ptr(),
                feat_c.as_ptr(),
                opt_level,
                LLVMRelocPIC,
                LLVMCodeModelDefault,
            );
            if tm.is_null() {
                bail!("LLVMCreateTargetMachine returned null");
            }
            Ok(tm)
        }
    }
}

struct ChunkSpec {
    id: usize,
    tier: OptTier,
    def_indices: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptTier {
    /// Full `-O3 -mcpu=native` + safe f32 fast-math + `.text.hot`.
    HotO3,
    /// Fast register-allocated SSA (`function(mem2reg,early-cse,simplifycfg)` + `CodeGenLevelLess`).
    /// Eliminates all `-O0` stack-spilled local allocas with minimal compile time/RAM.
    WarmO1,
    /// FastISel `-O0` for giant one-shot init functions (>15k ops without big br_tables).
    GiantO0,
}

/// Compile a parsed Wasm module into a native shared library `.so` using streaming chunks.
pub fn compile_module_to_so(
    parsed: &ParsedModule,
    out_so: &Path,
    config: &CompileConfig,
) -> Result<CompileReport> {
    init_llvm()?;
    let t0 = Instant::now();
    let target = TargetInfo::host();
    let num_defined = parsed.num_defined();

    // 1. Scan function complexity stats in parallel (~150 ms for 156k funcs).
    let stats = parsed.scan_module_stats()?;

    // 2. Partition functions into HotO3 (.text.hot), WarmO1 (register-allocated SSA), and GiantO0.
    let hot_set: HashSet<usize> = select_hot_funcs(&stats, config);
    let hot_count = hot_set.len();
    let cold_count = num_defined - hot_count;

    let mut chunks: Vec<ChunkSpec> = Vec::new();
    // Larger hot chunks (up to 128 funcs / 24k ops) keep adjacent C++ functions from the same
    // translation unit in one LLVM module so `-O3` inlines hot helpers across function boundaries.
    build_chunks(&stats, &hot_set, OptTier::HotO3, 128, 24_000, &mut chunks);
    build_chunks(&stats, &hot_set, OptTier::WarmO1, 128, 20_000, &mut chunks);
    build_chunks(&stats, &hot_set, OptTier::GiantO0, 1, u32::MAX, &mut chunks);

    tracing::info!(
        "charon-llvm: compiling {num_defined} funcs ({hot_count} hot -O3, {cold_count} warm -O1/giant) \
         in {} chunks ({} workers, cpu={})",
        chunks.len(),
        config.workers,
        target.cpu
    );

    // 3. Create temp directory for intermediate `.o` files next to `out_so`.
    let tmp_dir = temp_obj_dir(out_so);
    std::fs::create_dir_all(&tmp_dir)
        .with_context(|| format!("create temp dir {}", tmp_dir.display()))?;

    let result = compile_and_link(parsed, &stats, &target, &chunks, &tmp_dir, out_so, config);
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result?;

    Ok(CompileReport {
        total_funcs: num_defined,
        hot_funcs: hot_count,
        cold_funcs: cold_count,
        chunks: chunks.len(),
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

/// Defined-function indices compiled at `-O3` (`.text.hot`): every function with `opt_all`, the
/// profile's set when `hot_funcs` is given, otherwise the static heuristic's top `max_hot_funcs`.
#[must_use]
pub fn select_hot_funcs(stats: &[FuncStats], config: &CompileConfig) -> HashSet<usize> {
    if config.opt_all {
        return (0..stats.len()).collect();
    }
    if let Some(explicit) = &config.hot_funcs {
        return explicit
            .iter()
            .copied()
            .filter(|&i| i < stats.len() && stats[i].op_count <= 100_000)
            .collect();
    }
    // Cross-build profile, in descending sample order. Matching only affects
    // the tier, never the translated instructions or the function's ABI.
    let ranks: HashMap<u64, usize> = include_str!("hot-opcodes.txt")
        .split_whitespace()
        .enumerate()
        .map(|(rank, hash)| {
            (
                u64::from_str_radix(hash, 16).expect("valid opcode hash"),
                rank,
            )
        })
        .collect();
    // Fill the remaining budget using static features:
    // - Big `br_table` dispatchers (Luau VM interpreters, up to 100k ops)
    // - SIMD-dense compute functions (physics PGS, math, skinning, rendering)
    // - FP loops and tight multi-loop compute kernels (particles, lighting, UI layout)
    // Excludes gigantic one-shot static constructors (>100k ops, e.g. `__wasm_call_ctors`).
    let mut scored: Vec<(u64, usize)> = Vec::new();
    for (i, s) in stats.iter().enumerate() {
        if s.op_count > 100_000 {
            continue;
        }
        if let Some(&rank) = ranks.get(&s.opcode_hash) {
            scored.push((u64::MAX - rank as u64, i));
            continue;
        }
        let big_br = s.max_br_table >= 25;
        let simd_hot = s.simd_ops >= 8 && s.op_count <= 15_000;
        let fp_loop = s.loop_count >= 1 && s.fp_ops >= 8 && s.op_count <= 10_000;
        let int_loop = s.loop_count >= 2 && s.op_count <= 4_000;
        // The old raw counts favored huge unrolled bodies. Rank by work per
        // compilation cost, with a fixed allowance for medium-sized kernels.
        // Include shared helpers that have no loop of their own.
        let shared = s.loop_call_sites >= 4 && (16..=4_000).contains(&s.op_count);
        if big_br || simd_hot || fp_loop || int_loop || shared {
            let score = u64::from(s.max_br_table.min(256)) * 100
                + u64::from(s.simd_ops) * 50
                + u64::from(s.fp_ops) * 10
                + u64::from(s.loop_count) * 40
                + u64::from(s.loop_call_sites.min(64)) * 100;
            let score = score * 1024 / (512 + u64::from(s.op_count));
            // Preserve large interpreter dispatch loops irrespective of body size.
            let score = if big_br && s.loop_count > 0 {
                score.max(10_000)
            } else {
                score
            };
            scored.push((score, i));
        }
    }
    scored.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
    scored
        .into_iter()
        .take(config.max_hot_funcs)
        .map(|(_, i)| i)
        .collect()
}

fn tier_of(def_idx: usize, st: &FuncStats, hot_set: &HashSet<usize>) -> OptTier {
    if hot_set.contains(&def_idx) {
        OptTier::HotO3
    } else if st.op_count > 120_000 {
        OptTier::GiantO0
    } else {
        OptTier::WarmO1
    }
}

fn build_chunks(
    stats: &[FuncStats],
    hot_set: &HashSet<usize>,
    tier: OptTier,
    max_funcs: usize,
    max_ops: u32,
    out: &mut Vec<ChunkSpec>,
) {
    let mut cur: Vec<usize> = Vec::new();
    let mut cur_ops: u32 = 0;
    for (def_idx, st) in stats.iter().enumerate() {
        if tier_of(def_idx, st, hot_set) != tier {
            continue;
        }
        if !cur.is_empty()
            && (cur.len() >= max_funcs || cur_ops.saturating_add(st.op_count) > max_ops)
        {
            let id = out.len();
            out.push(ChunkSpec {
                id,
                tier,
                def_indices: std::mem::take(&mut cur),
            });
            cur_ops = 0;
        }
        cur.push(def_idx);
        cur_ops = cur_ops.saturating_add(st.op_count);
    }
    if !cur.is_empty() {
        let id = out.len();
        out.push(ChunkSpec {
            id,
            tier,
            def_indices: cur,
        });
    }
}

fn temp_obj_dir(out_so: &Path) -> PathBuf {
    let pid = std::process::id();
    let stem = out_so
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("module");
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let parent = out_so.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(".{stem}.{pid}.{seq}.objs"))
}

fn compile_and_link(
    parsed: &ParsedModule,
    stats: &[FuncStats],
    target: &TargetInfo,
    chunks: &[ChunkSpec],
    tmp_dir: &Path,
    out_so: &Path,
    config: &CompileConfig,
) -> Result<()> {
    let meta_obj = tmp_dir.join("meta.o");

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(config.workers.max(1))
        .build()
        .context("create llvm compiler thread pool")?;

    let done = AtomicUsize::new(0);
    let total = chunks.len();
    // Start the largest optimizations first. Keep link order independent of scheduling.
    let mut work: Vec<_> = chunks.iter().collect();
    work.sort_by_cached_key(|chunk| {
        let ops: u64 = chunk
            .def_indices
            .iter()
            .map(|&i| u64::from(stats[i].op_count))
            .sum();
        std::cmp::Reverse((chunk.tier == OptTier::HotO3, ops))
    });
    let (meta, objects) = pool.install(|| {
        rayon::join(
            || unsafe { emit_meta_object(parsed, target, &meta_obj, config) },
            || {
                work.par_iter().with_max_len(1).try_for_each(|chunk| {
                    let obj = tmp_dir.join(format!("chunk_{:05}.o", chunk.id));
                    unsafe { compile_chunk(parsed, stats, target, chunk, &obj, config)? };
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if total >= 50 && (n.is_multiple_of(100) || n == total) {
                        tracing::info!("charon-llvm: compiled {n}/{total} chunks");
                    }
                    Ok::<_, anyhow::Error>(())
                })
            },
        )
    });
    meta?;
    objects?;

    // Write response file so linking hundreds of `.o` files never hits ARG_MAX.
    let rsp_path = tmp_dir.join("objects.rsp");
    let mut rsp = String::new();
    rsp.push_str(&meta_obj.to_string_lossy());
    rsp.push('\n');
    for chunk in chunks {
        let p = tmp_dir.join(format!("chunk_{:05}.o", chunk.id));
        rsp.push_str(&p.to_string_lossy());
        rsp.push('\n');
    }
    std::fs::write(&rsp_path, rsp).context("write linker response file")?;

    if let Some(parent) = out_so.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Write to a sibling temp path then atomically rename so cache reads never see a partial `.so`.
    let tmp_so = out_so.with_extension(format!("so.tmp.{}", std::process::id()));
    let linker = find_linker().context("`ld.lld` not found (install lld)")?;
    let mut cmd = Command::new(&linker);
    if linker.ends_with("clang") || linker.ends_with("cc") {
        cmd.arg("-shared")
            .arg("-fuse-ld=lld")
            .arg("-Wl,-Bsymbolic")
            .arg("-Wl,-z,keep-text-section-prefix")
            .arg("-o")
            .arg(&tmp_so)
            .arg(format!("@{}", rsp_path.display()));
    } else {
        cmd.arg("-shared")
            .arg("-Bsymbolic")
            .arg("-z")
            .arg("keep-text-section-prefix")
            .arg("--eh-frame-hdr")
            .arg("-o")
            .arg(&tmp_so)
            .arg(format!("@{}", rsp_path.display()));
    }

    let out = cmd
        .output()
        .with_context(|| format!("failed to invoke linker `{linker}`"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp_so);
        bail!(
            "{linker} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::rename(&tmp_so, out_so)
        .with_context(|| format!("rename {} -> {}", tmp_so.display(), out_so.display()))?;
    Ok(())
}

fn find_linker() -> Option<String> {
    let versioned = (crate::llvm_sys::MIN_LLVM_MAJOR..=30)
        .rev()
        .map(|v| format!("ld.lld-{v}"));
    std::iter::once("ld.lld".to_owned())
        .chain(versioned)
        .find(|cand| {
            Command::new(cand)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        })
}

/// Compile one chunk of functions into an ELF `.o` file, disposing the `LLVMContext` immediately.
///
/// `-O3` chunks are verified after the IR passes. LLVM has shipped optimizer bugs that leave
/// invalid IR behind (23.1.5's `SLPVectorizerPass` puts a load before the `getelementptr` it
/// uses in one 0.750 engine function), and codegen then segfaults instead of reporting an
/// error. A chunk that fails the check is rebuilt with the `WarmO1` pipeline. (The C API's
/// `LLVMPassBuilderOptionsSetSLPVectorization` doesn't keep SLP out of `default<O3>`.)
unsafe fn compile_chunk(
    parsed: &ParsedModule,
    stats: &[FuncStats],
    target: &TargetInfo,
    chunk: &ChunkSpec,
    out_obj: &Path,
    config: &CompileConfig,
) -> Result<()> {
    // SAFETY: forwarded from the caller.
    let outcome = unsafe { compile_chunk_once(parsed, stats, target, chunk, out_obj, config)? };
    let ChunkOutcome::BrokenAfterPasses(msg) = outcome else {
        return Ok(());
    };
    tracing::warn!(
        "charon-llvm: LLVM's -O3 passes left invalid IR in chunk {} ({msg}); rebuilding its {} functions at -O1",
        chunk.id,
        chunk.def_indices.len()
    );
    let fallback = ChunkSpec {
        id: chunk.id,
        tier: OptTier::WarmO1,
        def_indices: chunk.def_indices.clone(),
    };
    // SAFETY: as above.
    match unsafe { compile_chunk_once(parsed, stats, target, &fallback, out_obj, config)? } {
        ChunkOutcome::Written => Ok(()),
        ChunkOutcome::BrokenAfterPasses(msg) => {
            bail!("chunk {} has invalid IR even at -O1: {msg}", chunk.id)
        }
    }
}

/// Result of one [`compile_chunk_once`] attempt.
enum ChunkOutcome {
    /// The object file was written.
    Written,
    /// LLVM's optimizer produced IR that fails verification; nothing was written.
    BrokenAfterPasses(String),
}

unsafe fn compile_chunk_once(
    parsed: &ParsedModule,
    stats: &[FuncStats],
    target: &TargetInfo,
    chunk: &ChunkSpec,
    out_obj: &Path,
    config: &CompileConfig,
) -> Result<ChunkOutcome> {
    unsafe {
        let ctx = LLVMContextCreate();
        let mod_name = cstr(&format!("cw_chunk_{}", chunk.id));
        let module = LLVMModuleCreateWithNameInContext(mod_name.as_ptr(), ctx);
        let triple_c = cstr(&target.triple);
        LLVMSetTarget(module, triple_c.as_ptr());
        let builder = LLVMCreateBuilderInContext(ctx);

        let is_hot = chunk.tier == OptTier::HotO3;
        let compile_res = (|| -> Result<ChunkOutcome> {
            let mut cb = ChunkBuilder::new(
                parsed,
                ctx,
                module,
                builder,
                is_hot,
                config.contract_f32,
                is_hot && config.fast_math_f32,
                config.explicit_bounds_checks,
                config.initial_exec_tls,
                config.unchecked_indirect_calls,
            );
            for &def_idx in &chunk.def_indices {
                cb.translate_function(def_idx)?;
            }

            // ThinLTO-style cross-chunk inlining for `HotO3` chunks: import bodies of small
            // direct callees (<= 250 ops, plus 2nd-hop <= 80 ops) as `available_externally` so
            // LLVM `-O3` can inline cross-TU helpers without emitting duplicate symbols.
            if is_hot {
                let mut defined: HashSet<usize> = chunk.def_indices.iter().copied().collect();
                let mut imported = 0usize;
                for (max_ops, limit) in [(250u32, 256usize), (80u32, 384usize)] {
                    let candidates = cb.external_callee_defs(&defined);
                    for callee in candidates {
                        if imported >= limit {
                            break;
                        }
                        if stats.get(callee).is_some_and(|s| s.op_count <= max_ops) {
                            cb.translate_available_externally(callee)?;
                            defined.insert(callee);
                            imported += 1;
                        }
                    }
                }
            }

            if config.verify_ir {
                let mut err: *mut c_char = std::ptr::null_mut();
                if LLVMVerifyModule(module, LLVMReturnStatusAction, &raw mut err) != 0 {
                    let msg = take_llvm_message(err);
                    let ir = take_llvm_message(LLVMPrintModuleToString(module));
                    let snippet: String = ir.chars().take(4000).collect();
                    bail!(
                        "LLVMVerifyModule failed in chunk {}: {msg}\nIR:\n{snippet}",
                        chunk.id
                    );
                }
            }

            let opt_level = match chunk.tier {
                OptTier::HotO3 => LLVMCodeGenLevelAggressive,
                OptTier::WarmO1 => LLVMCodeGenLevelLess,
                OptTier::GiantO0 => LLVMCodeGenLevelNone,
            };
            let tm = target.create_target_machine(opt_level)?;

            let passes = match chunk.tier {
                OptTier::HotO3 => Some(c"default<O3>".as_ptr()),
                OptTier::WarmO1 => Some(c"function(mem2reg,early-cse,simplifycfg)".as_ptr()),
                OptTier::GiantO0 => None,
            };
            if let Some(pass_str) = passes {
                let opts = LLVMCreatePassBuilderOptions();
                let err = LLVMRunPasses(module, pass_str, tm, opts);
                LLVMDisposePassBuilderOptions(opts);
                if !err.is_null() {
                    let msg = CStr::from_ptr(LLVMGetErrorMessage(err))
                        .to_string_lossy()
                        .into_owned();
                    LLVMDisposeTargetMachine(tm);
                    bail!("LLVMRunPasses failed in chunk {}: {msg}", chunk.id);
                }
            }
            if is_hot {
                let mut err: *mut c_char = std::ptr::null_mut();
                if LLVMVerifyModule(module, LLVMReturnStatusAction, &raw mut err) != 0 {
                    let msg = take_llvm_message(err);
                    let first = msg.lines().next().unwrap_or_default().to_owned();
                    LLVMDisposeTargetMachine(tm);
                    return Ok(ChunkOutcome::BrokenAfterPasses(first));
                }
            }

            let obj_c = cstr(&out_obj.to_string_lossy());
            let mut err: *mut c_char = std::ptr::null_mut();
            let rc = LLVMTargetMachineEmitToFile(
                tm,
                module,
                obj_c.as_ptr(),
                LLVMObjectFile,
                &raw mut err,
            );
            LLVMDisposeTargetMachine(tm);
            if rc != 0 {
                bail!(
                    "LLVMTargetMachineEmitToFile failed in chunk {}: {}",
                    chunk.id,
                    take_llvm_message(err)
                );
            }
            Ok(ChunkOutcome::Written)
        })();

        LLVMDisposeBuilder(builder);
        LLVMDisposeModule(module);
        LLVMContextDispose(ctx);
        compile_res
    }
}

/// Emit `meta.o` containing:
/// - Hidden runtime globals (`__cw_mem_base`, `__cw_mem_bytes`, `__cw_mem_pages`, `__cw_globals`,
///   `__cw_imports`, `__cw_table`, `__cw_table_sigs`, `__cw_rt_*`)
/// - Hidden helper trampolines (`__cw_trap`, `__cw_throw`, `__cw_throw_ref`, `__cw_eh_personality`,
///   `__cw_memory_init`, `__cw_data_drop`, `__cw_atomic_wait32/64`, `__cw_atomic_notify`)
/// - Import thunks for any import referenced in the indirect table
/// - Exported C ABI hooks: `__cw_init_runtime`, `__cw_globals_ptr`, `__cw_get_table_ptrs`,
///   `__cw_get_table_sigs`
unsafe fn emit_meta_object(
    parsed: &ParsedModule,
    target: &TargetInfo,
    out_obj: &Path,
    config: &CompileConfig,
) -> Result<()> {
    unsafe {
        let ctx = LLVMContextCreate();
        let module = LLVMModuleCreateWithNameInContext(c"cw_meta".as_ptr(), ctx);
        let triple_c = cstr(&target.triple);
        LLVMSetTarget(module, triple_c.as_ptr());
        let builder = LLVMCreateBuilderInContext(ctx);

        let res = (|| -> Result<()> {
            let ty_void = LLVMVoidTypeInContext(ctx);
            let ty_i32 = LLVMInt32TypeInContext(ctx);
            let ty_i64 = LLVMInt64TypeInContext(ctx);
            let ty_ptr = LLVMPointerTypeInContext(ctx, 0);

            let def_gv = |name: &str, ty: LLVMTypeRef, init: LLVMValueRef| {
                let g = LLVMAddGlobal(module, ty, cstr(name).as_ptr());
                LLVMSetVisibility(g, LLVMHiddenVisibility);
                LLVMSetInitializer(g, init);
                g
            };

            let gv_rt_ctx = def_gv("__cw_rt_ctx", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_mem_base = def_gv("__cw_mem_base", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_mem_bytes = def_gv("__cw_mem_bytes", ty_i64, LLVMConstInt(ty_i64, 0, 0));
            let gv_mem_pages = def_gv("__cw_mem_pages", ty_i32, LLVMConstInt(ty_i32, 0, 0));

            let n_globals = parsed.globals.len().max(1) as u64;
            let ty_globals = LLVMArrayType2(ty_i64, n_globals);
            let gv_globals = def_gv("__cw_globals", ty_globals, LLVMConstNull(ty_globals));
            LLVMSetThreadLocalMode(
                gv_globals,
                if config.initial_exec_tls {
                    LLVMInitialExecTLSModel
                } else {
                    LLVMLocalDynamicTLSModel
                },
            );

            let n_imports = parsed.num_imports().max(1) as u64;
            let ty_imports = LLVMArrayType2(ty_ptr, n_imports);
            let gv_imports = def_gv("__cw_imports", ty_imports, LLVMConstNull(ty_imports));

            let gv_rt_trap = def_gv("__cw_rt_trap", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_rt_throw = def_gv("__cw_rt_throw", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_rt_throw_ref = def_gv("__cw_rt_throw_ref", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_rt_pers = def_gv(
                "__cw_rt_eh_personality",
                ty_ptr,
                LLVMConstPointerNull(ty_ptr),
            );
            let gv_rt_mem_init =
                def_gv("__cw_rt_memory_init", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_rt_data_drop = def_gv("__cw_rt_data_drop", ty_ptr, LLVMConstPointerNull(ty_ptr));
            let gv_rt_wait32 = def_gv(
                "__cw_rt_atomic_wait32",
                ty_ptr,
                LLVMConstPointerNull(ty_ptr),
            );
            let gv_rt_wait64 = def_gv(
                "__cw_rt_atomic_wait64",
                ty_ptr,
                LLVMConstPointerNull(ty_ptr),
            );
            let gv_rt_notify = def_gv(
                "__cw_rt_atomic_notify",
                ty_ptr,
                LLVMConstPointerNull(ty_ptr),
            );

            // Helper: emit a hidden trampoline function that forwards args to a stored fn ptr.
            let emit_forwarder = |name: &str,
                                  gv_fn: LLVMValueRef,
                                  ret: LLVMTypeRef,
                                  params: &[LLVMTypeRef],
                                  prepend_ctx: bool,
                                  must_tail: bool| {
                let mut ext_params = params.to_vec();
                let fty =
                    LLVMFunctionType(ret, ext_params.as_mut_ptr(), ext_params.len() as c_uint, 0);
                let f = LLVMAddFunction(module, cstr(name).as_ptr(), fty);
                add_uwtable_attr(ctx, f);
                LLVMSetVisibility(f, LLVMHiddenVisibility);
                let bb = LLVMAppendBasicBlockInContext(ctx, f, c"entry".as_ptr());
                LLVMPositionBuilderAtEnd(builder, bb);

                let fp = LLVMBuildLoad2(builder, ty_ptr, gv_fn, EMPTY);
                let mut callee_params = Vec::with_capacity(params.len() + usize::from(prepend_ctx));
                let mut call_args = Vec::with_capacity(params.len() + usize::from(prepend_ctx));
                if prepend_ctx {
                    callee_params.push(ty_ptr);
                    call_args.push(LLVMBuildLoad2(builder, ty_ptr, gv_rt_ctx, EMPTY));
                }
                for (i, &pt) in params.iter().enumerate() {
                    callee_params.push(pt);
                    call_args.push(LLVMGetParam(f, i as c_uint));
                }
                let callee_ty = LLVMFunctionType(
                    ret,
                    callee_params.as_mut_ptr(),
                    callee_params.len() as c_uint,
                    0,
                );
                let call = LLVMBuildCall2(
                    builder,
                    callee_ty,
                    fp,
                    call_args.as_mut_ptr(),
                    call_args.len() as c_uint,
                    EMPTY,
                );
                if must_tail {
                    LLVMSetTailCallKind(call, LLVMTailCallKindMustTail);
                }
                if ret == ty_void {
                    LLVMBuildRetVoid(builder);
                } else {
                    LLVMBuildRet(builder, call);
                }
            };

            emit_forwarder("__cw_trap", gv_rt_trap, ty_void, &[ty_i32], false, false);
            emit_forwarder(
                "__cw_throw",
                gv_rt_throw,
                ty_void,
                &[ty_i32, ty_i32],
                false,
                false,
            );
            emit_forwarder(
                "__cw_throw_ref",
                gv_rt_throw_ref,
                ty_void,
                &[ty_ptr],
                false,
                false,
            );
            emit_forwarder(
                "__cw_eh_personality",
                gv_rt_pers,
                ty_i32,
                &[ty_i32, ty_i32, ty_i64, ty_ptr, ty_ptr],
                false,
                true,
            );
            emit_forwarder(
                "__cw_memory_init",
                gv_rt_mem_init,
                ty_void,
                &[ty_i32, ty_i32, ty_i32, ty_i32],
                true,
                false,
            );
            emit_forwarder(
                "__cw_data_drop",
                gv_rt_data_drop,
                ty_void,
                &[ty_i32],
                true,
                false,
            );
            emit_forwarder(
                "__cw_atomic_wait32",
                gv_rt_wait32,
                ty_i32,
                &[ty_i32, ty_i32, ty_i64],
                true,
                false,
            );
            emit_forwarder(
                "__cw_atomic_wait64",
                gv_rt_wait64,
                ty_i32,
                &[ty_i32, ty_i64, ty_i64],
                true,
                false,
            );
            emit_forwarder(
                "__cw_atomic_notify",
                gv_rt_notify,
                ty_i32,
                &[ty_i32, ty_i32],
                true,
                false,
            );

            // x86 can index a pointer array directly with scale 8. Keep signature IDs
            // separate so unchecked calls never fetch them or need a scale-16 shift.
            let mut declared_table_funcs: std::collections::HashMap<u32, LLVMValueRef> =
                std::collections::HashMap::new();
            let tlen = parsed.table_len.max(1) as usize;
            let mut pointers = vec![LLVMConstPointerNull(ty_ptr); tlen];
            let mut signatures = vec![LLVMConstInt(ty_i32, u64::from(u32::MAX), 0); tlen];
            for (index, &slot) in parsed.table_entries.iter().enumerate() {
                let Some(fidx) = slot else { continue };
                let sym = if let Some(&f) = declared_table_funcs.get(&fidx) {
                    f
                } else if (fidx as usize) < parsed.num_imports() {
                    // Emit a local thunk for an import referenced in the indirect table.
                    let sig = parsed.func_sig(fidx);
                    let fty = llvm_func_type_in_ctx(ctx, sig);
                    let thunk = LLVMAddFunction(
                        module,
                        cstr(&format!("__cw_imp_thunk_{fidx}")).as_ptr(),
                        fty,
                    );
                    add_uwtable_attr(ctx, thunk);
                    LLVMSetVisibility(thunk, LLVMHiddenVisibility);
                    let bb = LLVMAppendBasicBlockInContext(ctx, thunk, EMPTY);
                    LLVMPositionBuilderAtEnd(builder, bb);
                    let mut idxs = [
                        LLVMConstInt(ty_i64, 0, 0),
                        LLVMConstInt(ty_i64, u64::from(fidx), 0),
                    ];
                    let slot_p =
                        LLVMBuildGEP2(builder, ty_imports, gv_imports, idxs.as_mut_ptr(), 2, EMPTY);
                    let fp = LLVMBuildLoad2(builder, ty_ptr, slot_p, EMPTY);
                    let mut args: Vec<LLVMValueRef> = (0..sig.params.len())
                        .map(|i| LLVMGetParam(thunk, i as c_uint))
                        .collect();
                    let call = LLVMBuildCall2(
                        builder,
                        fty,
                        fp,
                        args.as_mut_ptr(),
                        args.len() as c_uint,
                        EMPTY,
                    );
                    LLVMSetTailCallKind(call, LLVMTailCallKindMustTail);
                    if sig.results.is_empty() {
                        LLVMBuildRetVoid(builder);
                    } else {
                        LLVMBuildRet(builder, call);
                    }
                    declared_table_funcs.insert(fidx, thunk);
                    thunk
                } else {
                    let sig = parsed.func_sig(fidx);
                    let fty = llvm_func_type_in_ctx(ctx, sig);
                    let f = LLVMAddFunction(module, cstr(&format!("__cw_f{fidx}")).as_ptr(), fty);
                    declared_table_funcs.insert(fidx, f);
                    f
                };
                pointers[index] = sym;
                signatures[index] =
                    LLVMConstInt(ty_i32, u64::from(parsed.func_canon_type(fidx)), 0);
            }
            let table_array = |name, ty, entries: &mut [LLVMValueRef]| {
                let len = entries.len() as u64;
                let gv = def_gv(
                    name,
                    LLVMArrayType2(ty, len),
                    LLVMConstArray2(ty, entries.as_mut_ptr(), len),
                );
                LLVMSetGlobalConstant(gv, 1);
                gv
            };
            let gv_table = table_array("__cw_table", ty_ptr, &mut pointers);
            let gv_sigs = table_array("__cw_table_sigs", ty_i32, &mut signatures);

            // Exported `__cw_init_runtime(init: *const RuntimeInit)`
            // Must match `crate::runtime::RuntimeInit` exact layout!
            let mut rt_init_fields = [
                ty_ptr, // 0: rt_ctx
                ty_ptr, // 1: mem_base
                ty_i64, // 2: mem_bytes
                ty_i32, // 3: mem_pages
                ty_i32, // 4: _pad
                ty_ptr, // 5: imports_ptr
                ty_i64, // 6: imports_len
                ty_ptr, // 7: fn_trap
                ty_ptr, // 8: fn_throw
                ty_ptr, // 9: fn_throw_ref
                ty_ptr, // 10: fn_eh_personality
                ty_ptr, // 11: fn_memory_init
                ty_ptr, // 12: fn_data_drop
                ty_ptr, // 13: fn_atomic_wait32
                ty_ptr, // 14: fn_atomic_wait64
                ty_ptr, // 15: fn_atomic_notify
            ];
            let ty_rt_init = LLVMStructTypeInContext(
                ctx,
                rt_init_fields.as_mut_ptr(),
                rt_init_fields.len() as c_uint,
                0,
            );

            let mut init_params = [ty_ptr];
            let fty_init = LLVMFunctionType(ty_void, init_params.as_mut_ptr(), 1, 0);
            let fn_init = LLVMAddFunction(module, c"__cw_init_runtime".as_ptr(), fty_init);
            let init_bb = LLVMAppendBasicBlockInContext(ctx, fn_init, c"entry".as_ptr());
            LLVMPositionBuilderAtEnd(builder, init_bb);
            let arg_init = LLVMGetParam(fn_init, 0);

            let copy_field = |field_idx: u64, fty: LLVMTypeRef, dst_gv: LLVMValueRef| {
                let mut idxs = [
                    LLVMConstInt(ty_i32, 0, 0),
                    LLVMConstInt(ty_i32, field_idx, 0),
                ];
                let fp = LLVMBuildGEP2(builder, ty_rt_init, arg_init, idxs.as_mut_ptr(), 2, EMPTY);
                let val = LLVMBuildLoad2(builder, fty, fp, EMPTY);
                LLVMBuildStore(builder, val, dst_gv);
            };
            copy_field(0, ty_ptr, gv_rt_ctx);
            copy_field(1, ty_ptr, gv_mem_base);
            copy_field(2, ty_i64, gv_mem_bytes);
            copy_field(3, ty_i32, gv_mem_pages);
            copy_field(7, ty_ptr, gv_rt_trap);
            copy_field(8, ty_ptr, gv_rt_throw);
            copy_field(9, ty_ptr, gv_rt_throw_ref);
            copy_field(10, ty_ptr, gv_rt_pers);
            copy_field(11, ty_ptr, gv_rt_mem_init);
            copy_field(12, ty_ptr, gv_rt_data_drop);
            copy_field(13, ty_ptr, gv_rt_wait32);
            copy_field(14, ty_ptr, gv_rt_wait64);
            copy_field(15, ty_ptr, gv_rt_notify);

            // Copy `imports_ptr[0..imports_len]` into `__cw_imports` via memmove.
            if parsed.num_imports() > 0 {
                let mut f5 = [LLVMConstInt(ty_i32, 0, 0), LLVMConstInt(ty_i32, 5, 0)];
                let imp_src_p = LLVMBuildLoad2(
                    builder,
                    ty_ptr,
                    LLVMBuildGEP2(builder, ty_rt_init, arg_init, f5.as_mut_ptr(), 2, EMPTY),
                    EMPTY,
                );
                let bytes = LLVMConstInt(
                    ty_i64,
                    (parsed.num_imports() * size_of::<usize>()) as u64,
                    0,
                );
                LLVMBuildMemMove(builder, gv_imports, 8, imp_src_p, 8, bytes);
            }
            LLVMBuildRetVoid(builder);

            // Exported `__cw_globals_ptr() -> *mut u64`
            let fty_ptr_ret = LLVMFunctionType(ty_ptr, std::ptr::null_mut(), 0, 0);
            let fn_gptr = LLVMAddFunction(module, c"__cw_globals_ptr".as_ptr(), fty_ptr_ret);
            let bb = LLVMAppendBasicBlockInContext(ctx, fn_gptr, c"entry".as_ptr());
            LLVMPositionBuilderAtEnd(builder, bb);
            LLVMBuildRet(builder, gv_globals);

            for (name, array) in [
                (c"__cw_get_table_ptrs", gv_table),
                (c"__cw_get_table_sigs", gv_sigs),
            ] {
                let getter = LLVMAddFunction(module, name.as_ptr(), fty_ptr_ret);
                let bb = LLVMAppendBasicBlockInContext(ctx, getter, c"entry".as_ptr());
                LLVMPositionBuilderAtEnd(builder, bb);
                LLVMBuildRet(builder, array);
            }

            // Exported `__cw_catch_boundary(cb: fn(*mut c_void), arg: *mut c_void) -> *mut WasmExn`
            // Catches any uncaught Wasm exception (`CHARON_WASM_EXN_CLASS`) before it reaches
            // Rust's `std::panic::catch_unwind`, while letting Rust host-error unwinds pass straight
            // through to `catch_unwind`.
            let mut cb_params = [ty_ptr];
            let fty_cb = LLVMFunctionType(ty_void, cb_params.as_mut_ptr(), 1, 0);
            let mut bound_params = [ty_ptr, ty_ptr];
            let fty_bound = LLVMFunctionType(ty_ptr, bound_params.as_mut_ptr(), 2, 0);
            let fn_bound = LLVMAddFunction(module, c"__cw_catch_boundary".as_ptr(), fty_bound);
            add_uwtable_attr(ctx, fn_bound);
            let fn_pers = LLVMGetNamedFunction(module, c"__cw_eh_personality".as_ptr());
            LLVMSetPersonalityFn(fn_bound, fn_pers);
            let b_entry = LLVMAppendBasicBlockInContext(ctx, fn_bound, c"entry".as_ptr());
            let b_ok = LLVMAppendBasicBlockInContext(ctx, fn_bound, c"ok".as_ptr());
            let b_lpad = LLVMAppendBasicBlockInContext(ctx, fn_bound, c"lpad".as_ptr());
            LLVMPositionBuilderAtEnd(builder, b_entry);
            let p_cb = LLVMGetParam(fn_bound, 0);
            let mut p_arg = [LLVMGetParam(fn_bound, 1)];
            LLVMBuildInvoke2(
                builder,
                fty_cb,
                p_cb,
                p_arg.as_mut_ptr(),
                1,
                b_ok,
                b_lpad,
                EMPTY,
            );
            LLVMPositionBuilderAtEnd(builder, b_ok);
            LLVMBuildRet(builder, LLVMConstPointerNull(ty_ptr));
            LLVMPositionBuilderAtEnd(builder, b_lpad);
            let mut lpad_fields = [ty_ptr, ty_i32];
            let ty_lpad = LLVMStructTypeInContext(ctx, lpad_fields.as_mut_ptr(), 2, 0);
            let lp = LLVMBuildLandingPad(builder, ty_lpad, std::ptr::null_mut(), 1, EMPTY);
            LLVMAddClause(lp, LLVMConstPointerNull(ty_ptr));
            let exn = LLVMBuildExtractValue(builder, lp, 0, EMPTY);
            LLVMBuildRet(builder, exn);

            if config.verify_ir {
                let mut err: *mut c_char = std::ptr::null_mut();
                if LLVMVerifyModule(module, LLVMReturnStatusAction, &raw mut err) != 0 {
                    bail!(
                        "LLVMVerifyModule failed in meta.o: {}",
                        take_llvm_message(err)
                    );
                }
            }

            let tm = target.create_target_machine(LLVMCodeGenLevelDefault)?;
            let obj_c = cstr(&out_obj.to_string_lossy());
            let mut err: *mut c_char = std::ptr::null_mut();
            let rc = LLVMTargetMachineEmitToFile(
                tm,
                module,
                obj_c.as_ptr(),
                LLVMObjectFile,
                &raw mut err,
            );
            LLVMDisposeTargetMachine(tm);
            if rc != 0 {
                bail!("emit meta.o failed: {}", take_llvm_message(err));
            }
            Ok(())
        })();

        LLVMDisposeBuilder(builder);
        LLVMDisposeModule(module);
        LLVMContextDispose(ctx);
        res
    }
}
