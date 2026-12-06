//! Import registration.
//!
//! Every function import of the module gets a host function. The ones we implement are registered
//! with [`imp!`] (which also counts hits); everything left over becomes a generated stub that logs
//! its first call, counts hits and returns zeros. `charon run` prints the hit table at the end.

use std::collections::HashSet;

use wasmtime::error::Context as _;
use wasmtime::{Caller, ExternType, Linker, Module, Val, ValType};

use crate::runtime::Ctx;

/// Registration context.
pub struct Reg<'a> {
    pub linker: &'a mut Linker<Ctx>,
    module: &'a Module,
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
    fn new(linker: &'a mut Linker<Ctx>, module: &'a Module) -> Self {
        let names = module
            .imports()
            .filter(|i| matches!(i.ty(), ExternType::Func(_)))
            .map(|i| i.name().to_owned())
            .collect();
        Self {
            linker,
            module,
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
        match self
            .module
            .imports()
            .find(|i| i.name() == name)
            .map(|i| i.module())
        {
            Some("wasi_snapshot_preview1") => "wasi_snapshot_preview1",
            _ => "env",
        }
    }

    /// Mark `name` as implemented.
    pub fn done(&mut self, name: &str) {
        self.done.insert(name.to_owned());
    }

    /// Whether this module imports `name` at all.
    #[must_use]
    pub fn wants(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }
}

/// Register an implemented import. The body evaluates to `wasmtime::Result<T>`. With
/// `--import-timing` each call is timed by a drop guard (see [`crate::stats::CallTimer`]).
#[macro_export]
macro_rules! imp {
    ($r:expr, $name:literal, |$c:ident $(, $a:ident : $t:ty)* $(,)?| $(-> $ret:ty)? $body:block) => {{
        let idx = $r.idx($name);
        if idx.is_some() {
            let module = $r.module_of($name);
            $r.linker.func_wrap(
                module,
                $name,
                move |#[allow(unused_mut)] mut $c: ::wasmtime::Caller<'_, $crate::runtime::Ctx> $(, $a: $t)*|
                      -> ::wasmtime::Result<$crate::imp!(@ret $($ret)?)> {
                    let _timer = match idx {
                        Some(i) => {
                            let rt = &$c.data().rt;
                            rt.stats.hit(i);
                            rt.stats.timer(rt, i)
                        }
                        None => None,
                    };
                    $body
                },
            )?;
            $r.done($name);
        }
    }};
    (@ret) => { () };
    (@ret $t:ty) => { $t };
}

/// Register every import of `module` on `linker`.
pub fn register_all(linker: &mut Linker<Ctx>, module: &Module) -> wasmtime::Result<()> {
    let mut r = Reg::new(linker, module);
    crate::sys::register(&mut r)?;
    crate::threads::register(&mut r)?;
    crate::embind::register(&mut r)?;
    crate::asmconst::register(&mut r)?;
    crate::fetch::register(&mut r)?;
    crate::opfs::register(&mut r)?;
    crate::fiber::register(&mut r)?;
    crate::gpu::register(&mut r)?;
    crate::input::register(&mut r)?;
    crate::text_input::register(&mut r)?;
    crate::platform::register(&mut r)?;
    crate::websocket::register(&mut r)?;
    crate::webtransport::register(&mut r)?;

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
        r.linker.func_new(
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
