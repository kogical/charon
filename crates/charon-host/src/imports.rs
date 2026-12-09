//! Import registration for both Wasmtime and LLVM AOT backends.
//!
//! Every function import of the module gets a host function. Implemented imports are registered
//! via [`imp!`] (emitting both a Wasmtime closure and a stateless `extern "C-unwind"` LLVM
//! trampoline); unimplemented imports become stubs that log on first hit and return zero.

use std::collections::HashSet;
use std::ffi::c_void;

use wasmtime::error::Context as _;
use wasmtime::{Caller, ExternType, Linker, Module, Val, ValType};

use crate::runtime::Ctx;

/// Backend target for [`Reg`].
enum RegTarget<'a> {
    Wasmtime {
        linker: &'a mut Linker<Ctx>,
        module: &'a Module,
    },
    Llvm {
        parsed: &'a charon_llvm::ParsedModule,
        slots: &'a mut [*const c_void],
    },
}

/// Registration context shared by all host import modules.
pub struct Reg<'a> {
    target: RegTarget<'a>,
    done: HashSet<String>,
    names: Vec<String>,
}

impl std::fmt::Debug for Reg<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reg")
            .field("done", &self.done.len())
            .finish_non_exhaustive()
    }
}

impl<'a> Reg<'a> {
    fn new_wasmtime(linker: &'a mut Linker<Ctx>, module: &'a Module) -> Self {
        let names = module
            .imports()
            .filter(|i| matches!(i.ty(), ExternType::Func(_)))
            .map(|i| i.name().to_owned())
            .collect();
        Self {
            target: RegTarget::Wasmtime { linker, module },
            done: HashSet::new(),
            names,
        }
    }

    fn new_llvm(parsed: &'a charon_llvm::ParsedModule, slots: &'a mut [*const c_void]) -> Self {
        let names = parsed.func_imports.iter().map(|i| i.name.clone()).collect();
        Self {
            target: RegTarget::Llvm { parsed, slots },
            done: HashSet::new(),
            names,
        }
    }

    /// Stats index of import `name` (None if this client version doesn't import it).
    #[must_use]
    pub fn idx(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    /// Import module (`env` or `wasi_snapshot_preview1`) of `name`.
    #[must_use]
    pub fn module_of(&self, name: &str) -> &'static str {
        let m = match &self.target {
            RegTarget::Wasmtime { module, .. } => module
                .imports()
                .find(|i| i.name() == name)
                .map(|i| i.module()),
            RegTarget::Llvm { parsed, .. } => parsed
                .func_imports
                .iter()
                .find(|i| i.name == name)
                .map(|i| i.module.as_str()),
        };
        match m {
            Some("wasi_snapshot_preview1") => "wasi_snapshot_preview1",
            _ => "env",
        }
    }

    /// Mark `name` as implemented.
    pub fn done(&mut self, name: &str) {
        self.done.insert(name.to_owned());
    }

    /// Register an import on whichever backend is active.
    pub fn register_dual(
        &mut self,
        name: &str,
        idx: usize,
        llvm_fn: *const c_void,
        wt_reg: impl FnOnce(&mut Linker<Ctx>, &'static str) -> wasmtime::Result<()>,
    ) -> wasmtime::Result<()> {
        let module = self.module_of(name);
        match &mut self.target {
            RegTarget::Wasmtime { linker, .. } => wt_reg(linker, module),
            RegTarget::Llvm { slots, .. } => {
                slots[idx] = llvm_fn;
                Ok(())
            }
        }
    }
}

/// Register an implemented import on both Wasmtime and LLVM AOT backends.
///
/// The body receives `c: HostCx<'_>` and evaluates to `wasmtime::Result<T>`.
#[macro_export]
macro_rules! imp {
    ($r:expr, $name:literal, |$c:ident $(, $a:ident : $t:ty)* $(,)?| $(-> $ret:ty)? $body:block) => {{
        #[allow(clippy::items_after_statements, clippy::similar_names)]
        if let Some(idx) = $r.idx($name) {
            static IMPORT_IDX: ::std::sync::atomic::AtomicUsize =
                ::std::sync::atomic::AtomicUsize::new(usize::MAX);
            IMPORT_IDX.store(idx, ::std::sync::atomic::Ordering::Relaxed);
            fn __imp_body(
                #[allow(unused_mut)] mut $c: $crate::backend::HostCx<'_>,
                $($a: $t,)*
            ) -> ::wasmtime::Result<$crate::imp!(@ret $($ret)?)> {
                let idx = IMPORT_IDX.load(::std::sync::atomic::Ordering::Relaxed);
                let rt = $c.data().rt;
                rt.stats.hit(idx);
                let _timer = rt.stats.timer(rt, idx);
                $body
            }
            unsafe extern "C-unwind" fn __llvm_trampoline(
                $($a: $t,)*
            ) -> $crate::imp!(@ret $($ret)?) {
                $crate::backend::invoke_llvm_import(|c| __imp_body(c, $($a,)*))
            }
            $r.register_dual(
                $name,
                idx,
                __llvm_trampoline as *const ::std::ffi::c_void,
                |linker, module| {
                    linker
                        .func_wrap(
                            module,
                            $name,
                            move |mut wt_caller: ::wasmtime::Caller<'_, $crate::runtime::Ctx> $(, $a: $t)*|
                                  -> ::wasmtime::Result<$crate::imp!(@ret $($ret)?)> {
                                __imp_body(
                                    $crate::backend::HostCx::Wasmtime(
                                        ::wasmtime::AsContextMut::as_context_mut(&mut wt_caller),
                                    ),
                                    $($a,)*
                                )
                            },
                        )
                        .map(|_| ())
                },
            )?;
            $r.done($name);
        }
    }};
    (@ret) => { () };
    (@ret $t:ty) => { $t };
}

fn register_modules(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    crate::sys::register(r)?;
    crate::threads::register(r)?;
    crate::embind::register(r)?;
    crate::asmconst::register(r)?;
    crate::fetch::register(r)?;
    crate::opfs::register(r)?;
    crate::fiber::register(r)?;
    crate::gpu::register(r)?;
    crate::input::register(r)?;
    crate::text_input::register(r)?;
    crate::platform::register(r)?;
    crate::webcodecs::register(r)?;
    crate::websocket::register(r)?;
    crate::webtransport::register(r)?;
    Ok(())
}

/// Register every import of `module` on a Wasmtime `linker`.
pub fn register_all(linker: &mut Linker<Ctx>, module: &Module) -> wasmtime::Result<()> {
    let mut r = Reg::new_wasmtime(linker, module);
    register_modules(&mut r)?;

    let mut stubs = 0;
    for imp in module.imports() {
        let ExternType::Func(fty) = imp.ty() else {
            continue;
        };
        if r.done.contains(imp.name()) {
            continue;
        }
        let name = imp.name().to_owned();
        let idx = r.idx(&name).context("import index")?;
        let results: Vec<ValType> = fty.results().collect();
        let RegTarget::Wasmtime { linker, .. } = &mut r.target else {
            unreachable!();
        };
        linker.func_new(
            imp.module(),
            imp.name(),
            fty.clone(),
            move |c: Caller<'_, Ctx>, params, out| {
                let rt = &c.data().rt;
                if rt.stats.hit_stub(idx) {
                    tracing::warn!("[{}] stub import called: {name}{params:?}", c.data().name);
                }
                for (o, t) in out.iter_mut().zip(&results) {
                    *o = Val::default_for_ty(t).unwrap_or(Val::I32(0));
                }
                Ok(())
            },
        )?;
        stubs += 1;
    }
    tracing::info!("imports: {} implemented, {stubs} stubbed", r.done.len());
    Ok(())
}

// Generic zero-returning C-ABI stubs for unimplemented imports on the LLVM backend.
// On x86_64 SysV ABI, callers own argument cleanup and ignore extra registers; matching the
// return register class (`void` / `rax` / `xmm0`) guarantees ABI-safe zero returns.
unsafe extern "C-unwind" fn llvm_stub_void() {}
unsafe extern "C-unwind" fn llvm_stub_i64() -> i64 {
    0
}
unsafe extern "C-unwind" fn llvm_stub_f32() -> f32 {
    0.0
}
unsafe extern "C-unwind" fn llvm_stub_f64() -> f64 {
    0.0
}

/// Build the flat function-pointer import table for an LLVM-compiled [`charon_llvm::ParsedModule`].
pub fn build_llvm_imports(
    parsed: &charon_llvm::ParsedModule,
    fast_timers: bool,
) -> wasmtime::Result<Vec<*const c_void>> {
    let mut slots = vec![std::ptr::null(); parsed.num_imports()];
    let mut r = Reg::new_llvm(parsed, &mut slots);
    register_modules(&mut r)?;

    if fast_timers {
        if let Some(idx) = r.idx("emscripten_get_now")
            && let RegTarget::Llvm { slots, .. } = &mut r.target
        {
            slots[idx] = crate::sys::fast_emscripten_get_now as *const c_void;
        }
        if let Some(idx) = r.idx("clock_time_get")
            && let RegTarget::Llvm { slots, .. } = &mut r.target
        {
            slots[idx] = crate::sys::fast_clock_time_get as *const c_void;
        }
    }

    let mut stubs = 0usize;
    let mut stub_names = Vec::new();
    for (idx, imp) in parsed.func_imports.iter().enumerate() {
        if r.done.contains(&imp.name) {
            continue;
        }
        let sig = &parsed.types[imp.type_idx as usize];
        let stub_ptr = match sig.results.as_slice() {
            [] => llvm_stub_void as *const c_void,
            [charon_llvm::WValType::F32] => llvm_stub_f32 as *const c_void,
            [charon_llvm::WValType::F64] => llvm_stub_f64 as *const c_void,
            _ => llvm_stub_i64 as *const c_void,
        };
        if let RegTarget::Llvm { slots, .. } = &mut r.target {
            slots[idx] = stub_ptr;
        }
        stubs += 1;
        if stub_names.len() < 10 {
            stub_names.push(imp.name.clone());
        }
    }
    tracing::info!(
        "llvm imports: {} implemented, {stubs} stubbed (sample: {stub_names:?})",
        r.done.len()
    );
    Ok(slots)
}
