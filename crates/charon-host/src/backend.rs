//! Dual execution backend abstraction (`wasmtime` Cranelift JIT/AOT vs `charon-llvm` native AOT).
//!
//! All ~210 host imports and event-loop tasks operate on [`HostCx`] / [`HostStore`] so both
//! backends share 100% of host logic while enabling direct 1:1 A/B benchmarking and fallback.

use std::cell::Cell;
use std::ffi::c_void;
use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;
use std::sync::Arc;

use wasmtime::error::Context as _;
use wasmtime::{
    AsContextMut, Engine, Linker, Module, SharedMemory, Store, StoreContextMut, TypedFunc, Val,
    ValType,
};

use crate::runtime::Ctx;

/// Execution backend selected at startup (`--backend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendKind {
    /// Wasmtime (Cranelift): compiles quickly, runs anywhere Wasmtime does.
    Wasmtime,
    /// Direct LLVM AOT: about twice as fast, needs x86-64, libLLVM and `ld.lld`.
    #[default]
    Llvm,
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wasmtime => f.write_str("wasmtime"),
            Self::Llvm => f.write_str("llvm"),
        }
    }
}

impl FromStr for BackendKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "wasmtime" | "cranelift" => Ok(Self::Wasmtime),
            "llvm" | "aot" => Ok(Self::Llvm),
            _ => Err(format!("expected `wasmtime` or `llvm`, got {s:?}")),
        }
    }
}

/// Backend-specific compiled engine & shared memory owned by [`crate::Runtime`].
pub enum EngineBackend {
    Wasmtime {
        engine: Engine,
        module: Module,
        memory: SharedMemory,
        linker: Linker<Ctx>,
    },
    Llvm {
        module: Arc<charon_llvm::LoadedModule>,
    },
}

impl fmt::Debug for EngineBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wasmtime { .. } => f.write_str("EngineBackend::Wasmtime"),
            Self::Llvm { .. } => f.write_str("EngineBackend::Llvm"),
        }
    }
}

/// Per-thread Wasm execution store (replaces `wasmtime::Store<Ctx>`).
pub enum HostStore {
    Wasmtime(Store<Ctx>),
    Llvm(Box<Ctx>),
}

impl HostStore {
    #[inline]
    pub fn data(&self) -> &Ctx {
        match self {
            Self::Wasmtime(s) => s.data(),
            Self::Llvm(c) => c,
        }
    }

    #[inline]
    pub fn data_mut(&mut self) -> &mut Ctx {
        match self {
            Self::Wasmtime(s) => s.data_mut(),
            Self::Llvm(c) => c,
        }
    }

    #[inline]
    pub fn as_cx(&mut self) -> HostCx<'_> {
        match self {
            Self::Wasmtime(s) => HostCx::Wasmtime(s.as_context_mut()),
            Self::Llvm(c) => HostCx::Llvm(c),
        }
    }
}

/// Borrowed execution context passed to host imports and host-to-Wasm helpers
/// (replaces `wasmtime::Caller<'_, Ctx>` and `&mut impl AsContextMut<Data = Ctx>`).
pub enum HostCx<'a> {
    Wasmtime(StoreContextMut<'a, Ctx>),
    Llvm(&'a mut Ctx),
}

impl HostCx<'_> {
    #[inline]
    pub fn data(&self) -> &Ctx {
        match self {
            Self::Wasmtime(s) => s.data(),
            Self::Llvm(c) => c,
        }
    }

    #[inline]
    pub fn data_mut(&mut self) -> &mut Ctx {
        match self {
            Self::Wasmtime(s) => s.data_mut(),
            Self::Llvm(c) => c,
        }
    }

    #[inline]
    pub fn reborrow(&mut self) -> HostCx<'_> {
        match self {
            Self::Wasmtime(s) => HostCx::Wasmtime(s.as_context_mut()),
            Self::Llvm(c) => HostCx::Llvm(c),
        }
    }

    /// Read a Wasm global as `u32` (used by `input.rs` and `runtime::thread_gone`).
    pub fn get_global_i32(&mut self, idx: usize) -> Option<i32> {
        match self {
            Self::Wasmtime(s) => {
                let ex = s.data().ex.clone()?;
                match ex.globals.get(idx)?.get(s.as_context_mut()) {
                    Val::I32(v) => Some(v),
                    _ => None,
                }
            }
            Self::Llvm(c) => match &c.rt.backend {
                EngineBackend::Llvm { module } => Some(module.get_global_u64(idx) as u32 as i32),
                EngineBackend::Wasmtime { .. } => None,
            },
        }
    }

    /// Write a Wasm `i32` global.
    pub fn set_global_i32(&mut self, idx: usize, val: i32) -> wasmtime::Result<()> {
        match self {
            Self::Wasmtime(s) => {
                let ex = s.data().ex()?;
                if let Some(g) = ex.globals.get(idx) {
                    g.set(s.as_context_mut(), Val::I32(val))?;
                }
                Ok(())
            }
            Self::Llvm(c) => {
                if let EngineBackend::Llvm { module } = &c.rt.backend {
                    module.set_global_u64(idx, u64::from(val as u32));
                }
                Ok(())
            }
        }
    }
}

/// Convenience trait so helpers accept either `&mut HostStore` or `&mut HostCx<'_>`.
pub trait AsHostCx {
    fn as_host_cx(&mut self) -> HostCx<'_>;
}

impl AsHostCx for HostStore {
    #[inline]
    fn as_host_cx(&mut self) -> HostCx<'_> {
        self.as_cx()
    }
}

impl AsHostCx for HostCx<'_> {
    #[inline]
    fn as_host_cx(&mut self) -> HostCx<'_> {
        self.reborrow()
    }
}

impl<T: AsHostCx + ?Sized> AsHostCx for &mut T {
    #[inline]
    fn as_host_cx(&mut self) -> HostCx<'_> {
        (**self).as_host_cx()
    }
}

// ---- Thread-local Ctx pointer for zero-overhead LLVM host imports --------------------------

thread_local! {
    static TLS_CTX: Cell<*mut Ctx> = const { Cell::new(std::ptr::null_mut()) };
    /// Nesting depth of `call_llvm_guarded` on this OS thread (used by `fiber_user` to detect
    /// whether any Rust host frames live on a suspended fiber's coroutine stack).
    static REENTRANT_DEPTH: Cell<u32> = const { Cell::new(0) };
}

#[inline]
pub(crate) fn reentrant_depth() -> u32 {
    REENTRANT_DEPTH.with(Cell::get)
}

#[inline]
pub(crate) fn set_reentrant_depth(depth: u32) {
    REENTRANT_DEPTH.with(|d| d.set(depth));
}

struct TlsCtxGuard {
    prev: *mut Ctx,
}

impl TlsCtxGuard {
    #[inline]
    fn enter(ctx: &mut Ctx) -> Self {
        let ptr = std::ptr::from_mut(ctx);
        let prev = TLS_CTX.with(|c| c.replace(ptr));
        REENTRANT_DEPTH.with(|d| d.set(d.get() + 1));
        Self { prev }
    }
}

impl Drop for TlsCtxGuard {
    #[inline]
    fn drop(&mut self) {
        REENTRANT_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        TLS_CTX.with(|c| c.set(self.prev));
    }
}

/// Run an LLVM-compiled Wasm function with `TLS_CTX` bound to `ctx`, converting any trap, uncaught
/// Wasm exception, or host error (`Unwind`, `FiberKilled`, etc.) cleanly back into
/// `wasmtime::Result<T>`.
#[inline]
pub fn call_llvm_guarded<T>(ctx: &mut Ctx, f: impl FnOnce() -> T) -> wasmtime::Result<T> {
    let _guard = TlsCtxGuard::enter(ctx);
    match charon_llvm::catch_wasm_any::<wasmtime::Error, _, _>(f) {
        Ok(v) => Ok(v),
        Err(Ok(wt_err)) => Err(wt_err),
        Err(Err(anyhow_err)) => Err(wasmtime::format_err!("{anyhow_err:#}")),
    }
}

/// Execute a host import body called from LLVM-compiled Wasm.
///
/// On `Err(e)`, unwinds cleanly through LLVM Wasm frames back to the enclosing
/// [`call_llvm_guarded`] preserving the exact `wasmtime::Error` (including `Unwind` / `FiberKilled`).
#[inline]
pub fn invoke_llvm_import<R>(f: impl FnOnce(HostCx<'_>) -> wasmtime::Result<R>) -> R {
    let ptr = TLS_CTX.with(Cell::get);
    assert!(
        !ptr.is_null(),
        "LLVM host import called without active TLS_CTX"
    );
    // SAFETY: `TLS_CTX` points to the active thread's `&mut Ctx` installed by `call_llvm_guarded`.
    let ctx = unsafe { &mut *ptr };
    match f(HostCx::Llvm(ctx)) {
        Ok(v) => v,
        Err(e) => charon_llvm::raise_host_any(e),
    }
}

// ---- Typed Wasm function handle (`WasmFunc<P, R>`) -----------------------------------------

/// Typed handle to a Wasm export or indirect function, supporting both Wasmtime and LLVM AOT.
pub enum WasmFunc<P, R> {
    Wasmtime(TypedFunc<P, R>),
    Llvm(*const c_void, PhantomData<fn(P) -> R>),
}

// SAFETY: compiled function pointers inside `LoadedModule` live for the process lifetime.
unsafe impl<P, R> Send for WasmFunc<P, R> {}
unsafe impl<P, R> Sync for WasmFunc<P, R> {}

impl<P, R> Clone for WasmFunc<P, R> {
    fn clone(&self) -> Self {
        match self {
            Self::Wasmtime(f) => Self::Wasmtime(f.clone()),
            Self::Llvm(p, _) => Self::Llvm(*p, PhantomData),
        }
    }
}

impl<P, R> WasmFunc<P, R> {
    pub fn from_llvm(ptr: *const c_void) -> Self {
        Self::Llvm(ptr, PhantomData)
    }
}

/// Trait enabling zero-overhead typed calls into both Wasmtime and LLVM AOT functions.
pub trait LlvmInvoke<P, R> {
    /// # Safety
    /// `ptr` must point to a compiled Wasm function whose signature matches `P -> R`.
    unsafe fn invoke_ptr(ptr: *const c_void, params: P) -> R;
}

impl<P, R> WasmFunc<P, R>
where
    Self: LlvmInvoke<P, R>,
    P: wasmtime::WasmParams,
    R: wasmtime::WasmResults,
{
    #[inline]
    pub fn call(&self, cx: &mut impl AsHostCx, params: P) -> wasmtime::Result<R> {
        match (self, cx.as_host_cx()) {
            (Self::Wasmtime(tf), HostCx::Wasmtime(mut s)) => tf.call(&mut s, params),
            (Self::Llvm(ptr, _), HostCx::Llvm(ctx)) => {
                let p = *ptr;
                call_llvm_guarded(ctx, || unsafe { Self::invoke_ptr(p, params) })
            }
            _ => wasmtime::bail!("mismatched backend between WasmFunc and HostCx"),
        }
    }
}

impl LlvmInvoke<(), ()> for WasmFunc<(), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (): ()) {
        let f: unsafe extern "C-unwind" fn() = unsafe { std::mem::transmute(ptr) };
        unsafe { f() }
    }
}

impl LlvmInvoke<(), u32> for WasmFunc<(), u32> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (): ()) -> u32 {
        let f: unsafe extern "C-unwind" fn() -> u32 = unsafe { std::mem::transmute(ptr) };
        unsafe { f() }
    }
}

impl LlvmInvoke<u32, ()> for WasmFunc<u32, ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, a0: u32) {
        let f: unsafe extern "C-unwind" fn(u32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0) }
    }
}

impl LlvmInvoke<i32, ()> for WasmFunc<i32, ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, a0: i32) {
        let f: unsafe extern "C-unwind" fn(i32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0) }
    }
}

impl LlvmInvoke<u32, u32> for WasmFunc<u32, u32> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, a0: u32) -> u32 {
        let f: unsafe extern "C-unwind" fn(u32) -> u32 = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0) }
    }
}

impl LlvmInvoke<(u32, u32), ()> for WasmFunc<(u32, u32), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1): (u32, u32)) {
        let f: unsafe extern "C-unwind" fn(u32, u32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1) }
    }
}

impl LlvmInvoke<(u32, u32), u32> for WasmFunc<(u32, u32), u32> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1): (u32, u32)) -> u32 {
        let f: unsafe extern "C-unwind" fn(u32, u32) -> u32 = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1) }
    }
}

impl LlvmInvoke<(u32, u32), i32> for WasmFunc<(u32, u32), i32> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1): (u32, u32)) -> i32 {
        let f: unsafe extern "C-unwind" fn(u32, u32) -> i32 = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1) }
    }
}

impl LlvmInvoke<(i32, i32), ()> for WasmFunc<(i32, i32), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1): (i32, i32)) {
        let f: unsafe extern "C-unwind" fn(i32, i32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1) }
    }
}

impl LlvmInvoke<(i32, i32, i32), ()> for WasmFunc<(i32, i32, i32), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1, a2): (i32, i32, i32)) {
        let f: unsafe extern "C-unwind" fn(i32, i32, i32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1, a2) }
    }
}

impl LlvmInvoke<(i32, i32, i32, i32), ()> for WasmFunc<(i32, i32, i32, i32), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1, a2, a3): (i32, i32, i32, i32)) {
        let f: unsafe extern "C-unwind" fn(i32, i32, i32, i32) =
            unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1, a2, a3) }
    }
}

impl LlvmInvoke<(u32, u32, u32), ()> for WasmFunc<(u32, u32, u32), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1, a2): (u32, u32, u32)) {
        let f: unsafe extern "C-unwind" fn(u32, u32, u32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1, a2) }
    }
}

impl LlvmInvoke<(u32, u32, u32), i32> for WasmFunc<(u32, u32, u32), i32> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1, a2): (u32, u32, u32)) -> i32 {
        let f: unsafe extern "C-unwind" fn(u32, u32, u32) -> i32 =
            unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1, a2) }
    }
}

impl LlvmInvoke<(f64, u32, u32), ()> for WasmFunc<(f64, u32, u32), ()> {
    #[inline]
    unsafe fn invoke_ptr(ptr: *const c_void, (a0, a1, a2): (f64, u32, u32)) {
        let f: unsafe extern "C-unwind" fn(f64, u32, u32) = unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1, a2) }
    }
}

impl LlvmInvoke<(u32, i32, i32, i32, i32, i32), ()>
    for WasmFunc<(u32, i32, i32, i32, i32, i32), ()>
{
    #[inline]
    unsafe fn invoke_ptr(
        ptr: *const c_void,
        (a0, a1, a2, a3, a4, a5): (u32, i32, i32, i32, i32, i32),
    ) {
        let f: unsafe extern "C-unwind" fn(u32, i32, i32, i32, i32, i32) =
            unsafe { std::mem::transmute(ptr) };
        unsafe { f(a0, a1, a2, a3, a4, a5) }
    }
}

// ---- Dynamic Wasm function handle (`DynWasmFunc`) ------------------------------------------

/// Dynamically typed Wasm function handle (used for embind, fsindex, text input, and proxied input).
#[derive(Clone)]
pub enum DynWasmFunc {
    Wasmtime(wasmtime::Func),
    Llvm {
        ptr: *const c_void,
        sig: charon_llvm::FuncSig,
    },
}

// SAFETY: compiled function pointers live for the process lifetime.
unsafe impl Send for DynWasmFunc {}
unsafe impl Sync for DynWasmFunc {}

fn wval_to_wt(t: charon_llvm::WValType) -> ValType {
    match t {
        charon_llvm::WValType::I32 => ValType::I32,
        charon_llvm::WValType::I64 => ValType::I64,
        charon_llvm::WValType::F32 => ValType::F32,
        charon_llvm::WValType::F64 => ValType::F64,
        charon_llvm::WValType::V128 => ValType::V128,
        charon_llvm::WValType::Ref => ValType::EXTERNREF,
    }
}

impl DynWasmFunc {
    pub fn param_types(&self, cx: &HostCx<'_>) -> Vec<ValType> {
        match (self, cx) {
            (Self::Wasmtime(f), HostCx::Wasmtime(s)) => f.ty(s).params().collect(),
            (Self::Llvm { sig, .. }, _) => sig.params.iter().copied().map(wval_to_wt).collect(),
            _ => Vec::new(),
        }
    }

    pub fn result_count(&self, cx: &HostCx<'_>) -> usize {
        match (self, cx) {
            (Self::Wasmtime(f), HostCx::Wasmtime(s)) => f.ty(s).results().len(),
            (Self::Llvm { sig, .. }, _) => sig.results.len(),
            _ => 0,
        }
    }

    pub fn call_vals(
        &self,
        cx: &mut impl AsHostCx,
        args: &[Val],
        results: &mut [Val],
    ) -> wasmtime::Result<()> {
        match (self, cx.as_host_cx()) {
            (Self::Wasmtime(f), HostCx::Wasmtime(mut s)) => f.call(&mut s, args, results),
            (Self::Llvm { ptr, sig }, HostCx::Llvm(ctx)) => {
                let ptr = *ptr;
                call_llvm_guarded(ctx, || call_llvm_dyn(ptr, sig, args, results))?
            }
            _ => wasmtime::bail!("mismatched backend in DynWasmFunc::call_vals"),
        }
    }
}

/// Dispatch a dynamically typed call into an LLVM-compiled C-ABI Wasm function.
///
/// Covers all signatures used by `embind`, `player.rs`, `text_input.rs`, and `input.rs`
/// (up to 6 integer/i64/f64/f32 args, 0 or 1 result).
fn call_llvm_dyn(
    ptr: *const c_void,
    sig: &charon_llvm::FuncSig,
    args: &[Val],
    results: &mut [Val],
) -> wasmtime::Result<()> {
    use charon_llvm::WValType as T;
    if args.len() != sig.params.len() {
        wasmtime::bail!(
            "dynamic call arity mismatch: expected {}, got {}",
            sig.params.len(),
            args.len()
        );
    }
    let as_i32 = |v: &Val| v.i32().context("expected i32");
    let as_i64 = |v: &Val| v.i64().context("expected i64");
    let as_f64 = |v: &Val| v.f64().context("expected f64");
    let as_f32 = |v: &Val| v.f32().context("expected f32");

    // Fast dispatch for all-integer (i32/i64) signatures up to 6 args (handles 98%+ of embind &
    // host calls). On x86_64 SysV ABI, `u64` / `i32` occupy integer registers `rdi..r9` in order.
    let all_int = sig.params.iter().all(|t| matches!(t, T::I32 | T::I64));
    if all_int && sig.params.len() <= 6 {
        let mut a = [0u64; 6];
        for (i, (v, ty)) in args.iter().zip(&sig.params).enumerate() {
            a[i] = match ty {
                T::I32 => u64::from(as_i32(v)? as u32),
                T::I64 => as_i64(v)? as u64,
                _ => unreachable!(),
            };
        }
        unsafe {
            match sig.results.as_slice() {
                [] => {
                    let f: unsafe extern "C-unwind" fn(u64, u64, u64, u64, u64, u64) =
                        std::mem::transmute(ptr);
                    f(a[0], a[1], a[2], a[3], a[4], a[5]);
                    return Ok(());
                }
                [T::I32] => {
                    let f: unsafe extern "C-unwind" fn(u64, u64, u64, u64, u64, u64) -> i32 =
                        std::mem::transmute(ptr);
                    let r = f(a[0], a[1], a[2], a[3], a[4], a[5]);
                    if let Some(out) = results.first_mut() {
                        *out = Val::I32(r);
                    }
                    return Ok(());
                }
                [T::I64] => {
                    let f: unsafe extern "C-unwind" fn(u64, u64, u64, u64, u64, u64) -> i64 =
                        std::mem::transmute(ptr);
                    let r = f(a[0], a[1], a[2], a[3], a[4], a[5]);
                    if let Some(out) = results.first_mut() {
                        *out = Val::I64(r);
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    // Special case: `rbx_wasm_rna_on_connection_stats` takes `(i32, i32, f64 * 16) -> ()`.
    if sig.results.is_empty()
        && sig.params.len() == 18
        && sig.params[0] == T::I32
        && sig.params[1] == T::I32
        && sig.params[2..].iter().all(|t| *t == T::F64)
    {
        let i0 = as_i32(&args[0])?;
        let i1 = as_i32(&args[1])?;
        let mut f = [0f64; 16];
        for (dst, v) in f.iter_mut().zip(&args[2..]) {
            *dst = as_f64(v)?;
        }
        unsafe {
            let func: unsafe extern "C-unwind" fn(
                i32,
                i32,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
            ) = std::mem::transmute(ptr);
            func(
                i0, i1, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8], f[9], f[10], f[11],
                f[12], f[13], f[14], f[15],
            );
        }
        return Ok(());
    }

    // Mixed int + float signatures (embind callbacks taking f32/f64).
    // On x86_64 SysV ABI, integer args go in rdi..r9 (up to 6) and FP args go in xmm0..xmm7 (up to 8)
    // independently! Passing all integer slots + all FP slots in their respective registers matches
    // the exact SysV calling convention for ANY mix of up to 6 int + 4 f64/f32 args!
    let mut iargs = [0u64; 6];
    let mut ni = 0usize;
    let mut fargs = [0f64; 4];
    let mut nf = 0usize;
    let mut has_f32 = false;
    for (v, ty) in args.iter().zip(&sig.params) {
        match ty {
            T::I32 if ni < 6 => {
                iargs[ni] = u64::from(as_i32(v)? as u32);
                ni += 1;
            }
            T::I64 if ni < 6 => {
                iargs[ni] = as_i64(v)? as u64;
                ni += 1;
            }
            T::F64 if nf < 4 => {
                fargs[nf] = as_f64(v)?;
                nf += 1;
            }
            T::F32 if nf < 4 => {
                has_f32 = true;
                fargs[nf] = f64::from_bits(u64::from(as_f32(v)?.to_bits()));
                nf += 1;
            }
            _ => wasmtime::bail!("unsupported dynamic LLVM signature: {sig:?}"),
        }
    }
    let _ = has_f32;
    unsafe {
        match sig.results.as_slice() {
            [] => {
                let f: unsafe extern "C-unwind" fn(
                    u64,
                    u64,
                    u64,
                    u64,
                    u64,
                    u64,
                    f64,
                    f64,
                    f64,
                    f64,
                ) = std::mem::transmute(ptr);
                f(
                    iargs[0], iargs[1], iargs[2], iargs[3], iargs[4], iargs[5], fargs[0], fargs[1],
                    fargs[2], fargs[3],
                );
            }
            [T::I32] => {
                let f: unsafe extern "C-unwind" fn(
                    u64,
                    u64,
                    u64,
                    u64,
                    u64,
                    u64,
                    f64,
                    f64,
                    f64,
                    f64,
                ) -> i32 = std::mem::transmute(ptr);
                let r = f(
                    iargs[0], iargs[1], iargs[2], iargs[3], iargs[4], iargs[5], fargs[0], fargs[1],
                    fargs[2], fargs[3],
                );
                if let Some(out) = results.first_mut() {
                    *out = Val::I32(r);
                }
            }
            [T::F64] => {
                let f: unsafe extern "C-unwind" fn(
                    u64,
                    u64,
                    u64,
                    u64,
                    u64,
                    u64,
                    f64,
                    f64,
                    f64,
                    f64,
                ) -> f64 = std::mem::transmute(ptr);
                let r = f(
                    iargs[0], iargs[1], iargs[2], iargs[3], iargs[4], iargs[5], fargs[0], fargs[1],
                    fargs[2], fargs[3],
                );
                if let Some(out) = results.first_mut() {
                    *out = Val::F64(r.to_bits());
                }
            }
            _ => wasmtime::bail!("unsupported dynamic LLVM return type: {sig:?}"),
        }
    }
    Ok(())
}

/// Look up an exported function dynamically on either backend.
pub fn get_export_dyn(cx: &mut impl AsHostCx, name: &str) -> wasmtime::Result<Option<DynWasmFunc>> {
    match cx.as_host_cx() {
        HostCx::Wasmtime(mut s) => {
            let inst = s.data().instance.context("no instance")?;
            Ok(inst.get_func(&mut s, name).map(DynWasmFunc::Wasmtime))
        }
        HostCx::Llvm(c) => match &c.rt.backend {
            EngineBackend::Llvm { module } => {
                Ok(module
                    .export_entry(name)
                    .map(|(ptr, sig)| DynWasmFunc::Llvm {
                        ptr,
                        sig: sig.clone(),
                    }))
            }
            EngineBackend::Wasmtime { .. } => Ok(None),
        },
    }
}

/// Look up an exported typed function on either backend.
pub fn get_export_typed<P, R>(
    cx: &mut impl AsHostCx,
    name: &str,
) -> wasmtime::Result<WasmFunc<P, R>>
where
    P: wasmtime::WasmParams,
    R: wasmtime::WasmResults,
{
    match cx.as_host_cx() {
        HostCx::Wasmtime(mut s) => {
            let inst = s.data().instance.context("no instance")?;
            let f = inst
                .get_typed_func::<P, R>(&mut s, name)
                .with_context(|| format!("export {name}"))?;
            Ok(WasmFunc::Wasmtime(f))
        }
        HostCx::Llvm(c) => match &c.rt.backend {
            EngineBackend::Llvm { module } => {
                let ptr = module
                    .export_ptr(name)
                    .with_context(|| format!("export {name}"))?;
                Ok(WasmFunc::from_llvm(ptr))
            }
            EngineBackend::Wasmtime { .. } => wasmtime::bail!("backend mismatch"),
        },
    }
}
