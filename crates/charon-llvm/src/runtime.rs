//! Native runtime support for LLVM AOT-compiled WebAssembly modules:
//! - Guard-paged 8 GiB virtual linear memory (zero explicit bounds checks in generated code)
//! - Direct Linux `futex` for `memory.atomic.wait32` / `memory.atomic.notify`
//! - Passive data segments for `memory.init` / `data.drop`
//! - `dlopen` loader and per-thread global accessors

use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use anyhow::{Context as _, Result, bail};
use libloading::Library;

use crate::eh::{
    TRAP_OUT_OF_BOUNDS_MEMORY, TRAP_UNALIGNED_ATOMIC, charon_eh_personality, charon_trap,
    charon_wasm_throw, charon_wasm_throw_ref,
};
use crate::wasm_mod::ParsedModule;

/// Guard-mapped virtual reservation size: 8 GiB covers any `zext(u32) + u32_offset` address
/// (max `0x1_FFFF_FFFE`) without ever escaping into unrelated allocations.
const VIRTUAL_RESERVE_BYTES: usize = 8 * 1024 * 1024 * 1024;
const WASM_PAGE_BYTES: usize = 65_536;

/// Guard-paged shared linear memory backed by an anonymous `mmap` with `MADV_HUGEPAGE`.
pub struct LinearMemory {
    base: *mut u8,
    bytes: usize,
    pages: u32,
}

// SAFETY: Shared linear memory lives for the lifetime of `LinearMemory` and never moves.
unsafe impl Send for LinearMemory {}
// SAFETY: Concurrent access matches WebAssembly shared memory semantics.
unsafe impl Sync for LinearMemory {}

impl std::fmt::Debug for LinearMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinearMemory")
            .field("base", &self.base)
            .field("pages", &self.pages)
            .finish()
    }
}

impl LinearMemory {
    /// Allocate a fixed-size `pages * 64 KiB` linear memory inside an 8 GiB guard region.
    pub fn new(pages: u32) -> Result<Self> {
        let bytes = (pages as usize)
            .checked_mul(WASM_PAGE_BYTES)
            .context("memory size overflow")?;
        if bytes > 4usize * 1024 * 1024 * 1024 {
            bail!("wasm32 linear memory cannot exceed 4 GiB ({pages} pages)");
        }
        // SAFETY: anonymous PROT_NONE reservation with MAP_NORESERVE consumes no physical RAM.
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                VIRTUAL_RESERVE_BYTES,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if base == libc::MAP_FAILED {
            bail!(
                "mmap(8 GiB guard region) failed: {}",
                std::io::Error::last_os_error()
            );
        }
        if bytes > 0 {
            // SAFETY: `bytes <= 4 GiB < VIRTUAL_RESERVE_BYTES`, page-aligned.
            let rc = unsafe { libc::mprotect(base, bytes, libc::PROT_READ | libc::PROT_WRITE) };
            if rc != 0 {
                let err = std::io::Error::last_os_error();
                unsafe { libc::munmap(base, VIRTUAL_RESERVE_BYTES) };
                bail!("mprotect({bytes}) failed: {err}");
            }
            // Hint transparent 2 MiB huge pages for lower dTLB miss rates.
            // SAFETY: advisory madvise on our owned mapping.
            unsafe {
                libc::madvise(base, bytes, libc::MADV_HUGEPAGE);
            }
        }
        Ok(Self {
            base: base.cast::<u8>(),
            bytes,
            pages,
        })
    }

    #[must_use]
    pub fn base_ptr(&self) -> *mut u8 {
        self.base
    }

    #[must_use]
    pub fn len_bytes(&self) -> usize {
        self.bytes
    }

    #[must_use]
    pub fn pages(&self) -> u32 {
        self.pages
    }

    /// Direct Linux `FUTEX_WAKE_PRIVATE` on `addr`.
    #[must_use]
    pub fn atomic_notify(&self, addr: u32, count: u32) -> u32 {
        if !addr.is_multiple_of(4) || count == 0 {
            return 0;
        }
        let a = addr as usize;
        if a.checked_add(4).is_none_or(|e| e > self.bytes) || !may_have_waiters(addr) {
            return 0;
        }
        let ptr = unsafe { self.base.add(a).cast::<u32>() };
        let rc = unsafe {
            libc::syscall(
                libc::SYS_futex,
                ptr,
                libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG,
                count.min(i32::MAX as u32) as i32,
                std::ptr::null::<libc::timespec>(),
                std::ptr::null::<u32>(),
                0u32,
            )
        };
        if rc < 0 { 0 } else { rc as u32 }
    }

    /// Direct Linux `FUTEX_WAIT_PRIVATE` on `addr` (`0` = woken, `1` = mismatch, `2` = timed out).
    pub fn atomic_wait32(
        &self,
        addr: u32,
        expected: u32,
        timeout: Option<std::time::Duration>,
    ) -> Result<i32> {
        if !addr.is_multiple_of(4) {
            bail!("unaligned atomic wait at {addr:#x}");
        }
        let a = addr as usize;
        if a.checked_add(4).is_none_or(|e| e > self.bytes) {
            bail!("out-of-bounds atomic wait at {addr:#x}");
        }
        // SAFETY: aligned and in bounds of shared linear memory.
        let ptr = unsafe { self.base.add(a).cast::<AtomicU32>() };
        let _waiter = WaiterGuard::new(addr);
        if unsafe { (*ptr).load(Ordering::SeqCst) } != expected {
            return Ok(1);
        }
        let ts_val;
        let ts_ptr = match timeout {
            None => std::ptr::null::<libc::timespec>(),
            Some(d) => {
                ts_val = libc::timespec {
                    tv_sec: d.as_secs() as libc::time_t,
                    tv_nsec: d.subsec_nanos() as libc::c_long,
                };
                &raw const ts_val
            }
        };
        loop {
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_futex,
                    ptr.cast::<u32>(),
                    libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG,
                    expected,
                    ts_ptr,
                    std::ptr::null::<u32>(),
                    0u32,
                )
            };
            if rc == 0 {
                return Ok(0);
            }
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            match err {
                libc::EAGAIN => return Ok(1),
                libc::ETIMEDOUT => return Ok(2),
                libc::EINTR => continue,
                _ => return Ok(0),
            }
        }
    }
}

impl Drop for LinearMemory {
    fn drop(&mut self) {
        // SAFETY: `self.base` was returned by `mmap(VIRTUAL_RESERVE_BYTES)`.
        unsafe {
            libc::munmap(self.base.cast::<c_void>(), VIRTUAL_RESERVE_BYTES);
        }
    }
}

/// Runtime context owned by a loaded `.so` module and passed into helper callbacks.
pub struct RuntimeContext {
    mem_base: *mut u8,
    mem_bytes: usize,
    /// Passive data segments (copied out of `.wasm`, dropped on `data.drop`).
    passive_segs: Vec<Mutex<Option<Vec<u8>>>>,
    /// Active fallback futex wait queue for 64-bit waits (not used by WebClient, supported for tests).
    wait64_lock: Mutex<()>,
}

// SAFETY: `mem_base` points into `LinearMemory` kept alive by `LoadedModule`.
unsafe impl Send for RuntimeContext {}
// SAFETY: All fields are internally synchronized or immutable.
unsafe impl Sync for RuntimeContext {}

impl RuntimeContext {
    fn new(mem: &LinearMemory, parsed: &ParsedModule) -> Self {
        let passive_segs = parsed
            .data_segs
            .iter()
            .map(|seg| {
                if seg.active_offset.is_some() {
                    Mutex::new(None)
                } else {
                    Mutex::new(Some(parsed.wasm_bytes[seg.data_range.clone()].to_vec()))
                }
            })
            .collect();
        Self {
            mem_base: mem.base_ptr(),
            mem_bytes: mem.len_bytes(),
            passive_segs,
            wait64_lock: Mutex::new(()),
        }
    }
}

/// Struct passed to `__cw_init_runtime` inside the compiled `.so`.
/// Field order MUST match `compiler::emit_meta_object`.
#[repr(C)]
pub struct RuntimeInit {
    pub rt_ctx: *const c_void,
    pub mem_base: *mut u8,
    pub mem_bytes: u64,
    pub mem_pages: u32,
    pub _pad: u32,
    pub imports_ptr: *const *const c_void,
    pub imports_len: u64,
    pub fn_trap: *const c_void,
    pub fn_throw: *const c_void,
    pub fn_throw_ref: *const c_void,
    pub fn_eh_personality: *const c_void,
    pub fn_memory_init: *const c_void,
    pub fn_data_drop: *const c_void,
    pub fn_atomic_wait32: *const c_void,
    pub fn_atomic_wait64: *const c_void,
    pub fn_atomic_notify: *const c_void,
}

unsafe extern "C-unwind" fn rt_memory_init(
    ctx_ptr: *const c_void,
    seg_idx: u32,
    dst: u32,
    src: u32,
    len: u32,
) {
    // SAFETY: `ctx_ptr` is the `&RuntimeContext` registered at load time.
    let ctx = unsafe { &*ctx_ptr.cast::<RuntimeContext>() };
    let Some(slot) = ctx.passive_segs.get(seg_idx as usize) else {
        unsafe { charon_trap(TRAP_OUT_OF_BOUNDS_MEMORY) };
    };
    let guard = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let data: &[u8] = guard.as_deref().unwrap_or(&[]);
    let src_u = src as usize;
    let dst_u = dst as usize;
    let len_u = len as usize;
    if src_u.checked_add(len_u).is_none_or(|e| e > data.len())
        || dst_u.checked_add(len_u).is_none_or(|e| e > ctx.mem_bytes)
    {
        drop(guard);
        unsafe { charon_trap(TRAP_OUT_OF_BOUNDS_MEMORY) };
    }
    if len_u > 0 {
        // SAFETY: bounds checked above.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr().add(src_u), ctx.mem_base.add(dst_u), len_u);
        }
    }
}

unsafe extern "C-unwind" fn rt_data_drop(ctx_ptr: *const c_void, seg_idx: u32) {
    // SAFETY: `ctx_ptr` is `&RuntimeContext`.
    let ctx = unsafe { &*ctx_ptr.cast::<RuntimeContext>() };
    if let Some(slot) = ctx.passive_segs.get(seg_idx as usize) {
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

/// Threads currently blocked in a futex wait, bucketed by address, so `notify` can skip the
/// `FUTEX_WAKE` syscall when nobody waits. Waiters bump their bucket before the kernel re-checks
/// the value, and notifiers read it after a `SeqCst` fence, so a wake is never lost; colliding
/// addresses only cost a spare syscall.
static FUTEX_WAITERS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];

fn waiter_bucket(addr: u32) -> &'static AtomicU32 {
    &FUTEX_WAITERS[(addr as usize >> 2) & 255]
}

/// Registers a waiter on `addr` for as long as it lives.
struct WaiterGuard(&'static AtomicU32);

impl WaiterGuard {
    fn new(addr: u32) -> Self {
        let b = waiter_bucket(addr);
        b.fetch_add(1, Ordering::SeqCst);
        Self(b)
    }
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a thread may be waiting on `addr` (false means a wake would be a no-op).
fn may_have_waiters(addr: u32) -> bool {
    std::sync::atomic::fence(Ordering::SeqCst);
    waiter_bucket(addr).load(Ordering::SeqCst) != 0
}

/// Direct Linux `FUTEX_WAIT_PRIVATE` for `memory.atomic.wait32`.
/// Returns 0 (`ok`), 1 (`not-equal`), or 2 (`timed-out`).
unsafe extern "C-unwind" fn rt_atomic_wait32(
    ctx_ptr: *const c_void,
    addr: u32,
    expected: i32,
    timeout_ns: i64,
) -> i32 {
    // SAFETY: `ctx_ptr` is `&RuntimeContext`.
    let ctx = unsafe { &*ctx_ptr.cast::<RuntimeContext>() };
    if (addr & 3) != 0 {
        unsafe { charon_trap(TRAP_UNALIGNED_ATOMIC) };
    }
    let a = addr as usize;
    if a.checked_add(4).is_none_or(|e| e > ctx.mem_bytes) {
        unsafe { charon_trap(TRAP_OUT_OF_BOUNDS_MEMORY) };
    }
    // SAFETY: aligned and in bounds.
    let ptr = unsafe { ctx.mem_base.add(a).cast::<AtomicU32>() };
    let _waiter = WaiterGuard::new(addr);
    if unsafe { (*ptr).load(Ordering::SeqCst) } != expected as u32 {
        return 1; // not-equal
    }
    let ts_val;
    let ts_ptr = if timeout_ns < 0 {
        std::ptr::null::<libc::timespec>()
    } else {
        ts_val = libc::timespec {
            tv_sec: (timeout_ns / 1_000_000_000) as libc::time_t,
            tv_nsec: (timeout_ns % 1_000_000_000) as libc::c_long,
        };
        &raw const ts_val
    };
    loop {
        // SAFETY: valid aligned `u32` address in private anonymous linear memory.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_futex,
                ptr.cast::<u32>(),
                libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG,
                expected as u32,
                ts_ptr,
                std::ptr::null::<u32>(),
                0u32,
            )
        };
        if rc == 0 {
            return 0; // woken
        }
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        match err {
            libc::EAGAIN => return 1,
            libc::ETIMEDOUT => return 2,
            libc::EINTR => continue,
            _ => return 0,
        }
    }
}

/// Fallback `memory.atomic.wait64` (only used in tests; WebClient has 0 wait64 ops).
unsafe extern "C-unwind" fn rt_atomic_wait64(
    ctx_ptr: *const c_void,
    addr: u32,
    expected: i64,
    timeout_ns: i64,
) -> i32 {
    let ctx = unsafe { &*ctx_ptr.cast::<RuntimeContext>() };
    if (addr & 7) != 0 {
        unsafe { charon_trap(TRAP_UNALIGNED_ATOMIC) };
    }
    let a = addr as usize;
    if a.checked_add(8).is_none_or(|e| e > ctx.mem_bytes) {
        unsafe { charon_trap(TRAP_OUT_OF_BOUNDS_MEMORY) };
    }
    let _g = ctx
        .wait64_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let ptr = unsafe { ctx.mem_base.add(a).cast::<std::sync::atomic::AtomicU64>() };
    if unsafe { (*ptr).load(Ordering::SeqCst) } != expected as u64 {
        return 1;
    }
    if timeout_ns == 0 {
        return 2;
    }
    0
}

/// Direct Linux `FUTEX_WAKE_PRIVATE` for `memory.atomic.notify`.
unsafe extern "C-unwind" fn rt_atomic_notify(ctx_ptr: *const c_void, addr: u32, count: u32) -> u32 {
    // SAFETY: `ctx_ptr` is `&RuntimeContext`.
    let ctx = unsafe { &*ctx_ptr.cast::<RuntimeContext>() };
    if (addr & 3) != 0 {
        unsafe { charon_trap(TRAP_UNALIGNED_ATOMIC) };
    }
    let a = addr as usize;
    if a.checked_add(4).is_none_or(|e| e > ctx.mem_bytes) {
        unsafe { charon_trap(TRAP_OUT_OF_BOUNDS_MEMORY) };
    }
    if count == 0 || !may_have_waiters(addr) {
        return 0;
    }
    // SAFETY: valid aligned `u32` address in private anonymous linear memory.
    let ptr = unsafe { ctx.mem_base.add(a).cast::<u32>() };
    let wake_n = count.min(i32::MAX as u32) as i32;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_futex,
            ptr,
            libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG,
            wake_n,
            std::ptr::null::<libc::timespec>(),
            std::ptr::null::<u32>(),
            0u32,
        )
    };
    if rc < 0 { 0 } else { rc as u32 }
}

/// Interleaved indirect-table slot emitted by `meta.o` (`{ ptr, u64 }`), keeping both the
/// signature id and function pointer on the same 16-byte cache-line slot.
#[repr(C)]
struct TableEntry {
    ptr: *const c_void,
    sig: u64,
}

/// Loaded AOT `.so` module bound to a [`LinearMemory`] and host import table.
pub struct LoadedModule {
    _lib: Library,
    memory: LinearMemory,
    _rt_ctx: Box<RuntimeContext>,
    _imports: Vec<*const c_void>,
    exports: HashMap<String, (*const c_void, crate::wasm_mod::FuncSig)>,
    canon_sigs: Vec<crate::wasm_mod::FuncSig>,
    globals_init: Vec<u64>,
    globals_ptr_fn: unsafe extern "C" fn() -> *mut u64,
    catch_boundary_fn: crate::eh::CatchBoundaryFn,
    table: *const TableEntry,
    table_len: u32,
    start_fn: Option<unsafe extern "C-unwind" fn()>,
    started: AtomicBool,
}

// SAFETY: Compiled `.so` code, immutable export/table pointers, and shared linear memory are safe
// to share across threads; per-thread globals live in OS thread-local storage.
unsafe impl Send for LoadedModule {}
unsafe impl Sync for LoadedModule {}

impl std::fmt::Debug for LoadedModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedModule")
            .field("exports", &self.exports.len())
            .field("table_len", &self.table_len)
            .field("memory", &self.memory)
            .finish()
    }
}

impl LoadedModule {
    /// Load a compiled `.so`, bind linear memory + host imports, apply active data segments, and
    /// prepare exports.
    pub fn load(
        so_path: &Path,
        parsed: &ParsedModule,
        memory: LinearMemory,
        imports: Vec<*const c_void>,
    ) -> Result<Self> {
        if imports.len() != parsed.num_imports() {
            bail!(
                "import count mismatch: expected {}, got {}",
                parsed.num_imports(),
                imports.len()
            );
        }

        // Initialize active data segments into linear memory before any code runs.
        for seg in &parsed.data_segs {
            if let Some(off) = seg.active_offset {
                let slice = &parsed.wasm_bytes[seg.data_range.clone()];
                let end = (off as usize)
                    .checked_add(slice.len())
                    .context("active data segment overflow")?;
                if end > memory.len_bytes() {
                    bail!(
                        "active data segment at {off:#x}+{} exceeds memory ({})",
                        slice.len(),
                        memory.len_bytes()
                    );
                }
                if !slice.is_empty() {
                    // SAFETY: bounds checked above.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            slice.as_ptr(),
                            memory.base_ptr().add(off as usize),
                            slice.len(),
                        );
                    }
                }
            }
        }

        // SAFETY: loading our freshly compiled or cached AOT shared library.
        let lib = unsafe { Library::new(so_path) }
            .with_context(|| format!("dlopen {}", so_path.display()))?;
        if std::env::var("CHARON_LLVM_HUGETEXT").map_or(true, |v| v != "0") {
            // SAFETY: freshly loaded; no thread runs its code yet.
            let res = unsafe {
                let anchor = *lib
                    .get::<unsafe extern "C" fn() -> *mut u64>(b"__cw_globals_ptr\0")
                    .context("__cw_globals_ptr")?;
                crate::hugetext::remap_hot_text(so_path, anchor as *const c_void)
            };
            match res {
                Ok(n) => tracing::info!("hot text on huge pages: {} MiB", n >> 20),
                Err(e) => tracing::warn!("hot text stays on 4 KiB pages: {e:#}"),
            }
        }
        crate::profile::maybe_start_profiler(so_path, parsed.num_imports(), parsed.num_defined());

        let rt_ctx = Box::new(RuntimeContext::new(&memory, parsed));

        let init = RuntimeInit {
            rt_ctx: std::ptr::from_ref(rt_ctx.as_ref()).cast::<c_void>(),
            mem_base: memory.base_ptr(),
            mem_bytes: memory.len_bytes() as u64,
            mem_pages: memory.pages(),
            _pad: 0,
            imports_ptr: imports.as_ptr(),
            imports_len: imports.len() as u64,
            fn_trap: charon_trap as *const c_void,
            fn_throw: charon_wasm_throw as *const c_void,
            fn_throw_ref: charon_wasm_throw_ref as *const c_void,
            fn_eh_personality: charon_eh_personality as *const c_void,
            fn_memory_init: rt_memory_init as *const c_void,
            fn_data_drop: rt_data_drop as *const c_void,
            fn_atomic_wait32: rt_atomic_wait32 as *const c_void,
            fn_atomic_wait64: rt_atomic_wait64 as *const c_void,
            fn_atomic_notify: rt_atomic_notify as *const c_void,
        };

        // SAFETY: `__cw_init_runtime` is emitted in `meta.o` with matching `RuntimeInit` ABI.
        unsafe {
            let init_fn: libloading::Symbol<'_, unsafe extern "C" fn(*const RuntimeInit)> = lib
                .get(b"__cw_init_runtime\0")
                .context("__cw_init_runtime")?;
            init_fn(&raw const init);
        }

        // SAFETY: `__cw_globals_ptr` is emitted in `meta.o`.
        let globals_ptr_fn: unsafe extern "C" fn() -> *mut u64 = unsafe {
            *lib.get::<unsafe extern "C" fn() -> *mut u64>(b"__cw_globals_ptr\0")
                .context("__cw_globals_ptr")?
        };
        // SAFETY: `__cw_catch_boundary` is emitted in `meta.o`.
        let catch_boundary_fn: crate::eh::CatchBoundaryFn = unsafe {
            *lib.get::<crate::eh::CatchBoundaryFn>(b"__cw_catch_boundary\0")
                .context("__cw_catch_boundary")?
        };

        // SAFETY: interleaved indirect table emitted in `meta.o`.
        let table = if parsed.table_len > 0 {
            unsafe {
                let get_table: libloading::Symbol<'_, unsafe extern "C" fn() -> *const TableEntry> =
                    lib.get(b"__cw_get_table\0").context("__cw_get_table")?;
                get_table()
            }
        } else {
            std::ptr::null()
        };

        let mut exports = HashMap::with_capacity(parsed.exported_funcs.len());
        for (name, func_idx) in &parsed.exported_funcs {
            let sym_name = CString::new(format!("__cw_f{func_idx}"))?;
            // SAFETY: every defined function has symbol `__cw_f{func_idx}`, every import has
            // `__cw_imp_thunk_{func_idx}` or direct import ptr.
            let ptr = if (*func_idx as usize) < parsed.num_imports() {
                imports[*func_idx as usize]
            } else {
                unsafe {
                    let sym: libloading::Symbol<'_, unsafe extern "C" fn()> =
                        lib.get(sym_name.as_bytes_with_nul()).with_context(|| {
                            format!("missing export symbol {name} (__cw_f{func_idx})")
                        })?;
                    (*sym) as *const c_void
                }
            };
            exports.insert(name.clone(), (ptr, parsed.func_sig(*func_idx).clone()));
        }

        let max_canon = parsed
            .canon_type_ids
            .iter()
            .copied()
            .max()
            .map_or(0, |m| m as usize + 1);
        let mut canon_sigs = vec![
            crate::wasm_mod::FuncSig {
                params: Vec::new(),
                results: Vec::new(),
            };
            max_canon
        ];
        for (tid, &cid) in parsed.canon_type_ids.iter().enumerate() {
            canon_sigs[cid as usize] = parsed.types[tid].clone();
        }

        let start_fn = if let Some(sidx) = parsed.start_func {
            let sym_name = CString::new(format!("__cw_f{sidx}"))?;
            // SAFETY: start function has signature `() -> ()`.
            let f = unsafe {
                *lib.get::<unsafe extern "C-unwind" fn()>(sym_name.as_bytes_with_nul())
                    .with_context(|| format!("missing start symbol __cw_f{sidx}"))?
            };
            Some(f)
        } else {
            None
        };

        let globals_init = parsed.globals.iter().map(|g| g.init_bits).collect();

        Ok(Self {
            _lib: lib,
            memory,
            _rt_ctx: rt_ctx,
            _imports: imports,
            exports,
            canon_sigs,
            globals_init,
            globals_ptr_fn,
            catch_boundary_fn,
            table,
            table_len: parsed.table_len,
            start_fn,
            started: AtomicBool::new(false),
        })
    }

    /// Initialize Wasm globals on the **current OS thread** to their module initializers, and run
    /// the module's `start` function if present. Must be called once per engine thread before
    /// invoking any Wasm export on that thread.
    pub fn init_thread(&self) -> Result<()> {
        crate::eh::set_thread_catch_boundary(Some(self.catch_boundary_fn));
        // SAFETY: `__cw_globals_ptr` returns a valid pointer to `[globals_init.len()]` in TLS.
        let ptr = unsafe { (self.globals_ptr_fn)() };
        for (i, &bits) in self.globals_init.iter().enumerate() {
            // SAFETY: `i < globals_init.len()`.
            unsafe { ptr.add(i).write(bits) };
        }
        if let Some(start) = self.start_fn {
            // In Emscripten shared-memory modules, start (`__wasm_init_memory`) runs on every
            // thread instantiation (it has its own atomic CAS so only the first thread copies
            // passive data segments), OR for non-shared modules only once.
            if self.memory.pages() > 0 || !self.started.swap(true, Ordering::AcqRel) {
                crate::eh::catch_wasm(|| unsafe { start() })?;
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn memory(&self) -> &LinearMemory {
        &self.memory
    }

    #[must_use]
    pub fn export_ptr(&self, name: &str) -> Option<*const c_void> {
        self.exports.get(name).map(|(p, _)| *p)
    }

    #[must_use]
    pub fn export_entry(&self, name: &str) -> Option<(*const c_void, &crate::wasm_mod::FuncSig)> {
        self.exports.get(name).map(|(p, s)| (*p, s))
    }

    /// Look up a function pointer and canonical signature from the indirect table.
    #[must_use]
    pub fn table_entry_sig(&self, idx: u32) -> Option<(*const c_void, &crate::wasm_mod::FuncSig)> {
        let (ptr, cid) = self.table_entry(idx)?;
        self.canon_sigs.get(cid as usize).map(|s| (ptr, s))
    }

    /// Pointer to the current thread's Wasm global slots (`u64` per global).
    #[must_use]
    pub fn thread_globals_ptr(&self) -> *mut u64 {
        // SAFETY: returns current thread's TLS globals array.
        unsafe { (self.globals_ptr_fn)() }
    }

    #[must_use]
    pub fn num_globals(&self) -> usize {
        self.globals_init.len()
    }

    #[must_use]
    pub fn get_global_u64(&self, idx: usize) -> u64 {
        debug_assert!(idx < self.globals_init.len());
        // SAFETY: `idx < num_globals`.
        unsafe { *self.thread_globals_ptr().add(idx) }
    }

    pub fn set_global_u64(&self, idx: usize, val: u64) {
        debug_assert!(idx < self.globals_init.len());
        // SAFETY: `idx < num_globals`.
        unsafe { self.thread_globals_ptr().add(idx).write(val) };
    }

    /// Look up a function pointer and canonical type ID from the indirect table.
    #[must_use]
    pub fn table_entry(&self, idx: u32) -> Option<(*const c_void, u32)> {
        if idx >= self.table_len || self.table.is_null() {
            return None;
        }
        // SAFETY: `idx < self.table_len`.
        let entry = unsafe { &*self.table.add(idx as usize) };
        if entry.ptr.is_null() {
            return None;
        }
        Some((entry.ptr, entry.sig as u32))
    }
}
