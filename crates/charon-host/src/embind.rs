//! Minimal embind: records what `_embind_register_*` registers so the host can call the engine's
//! embind functions (`set_preloaded_flags`, `set_place_id`, ...) the way the glue's `Module.<name>`
//! wrappers do. Only free functions with primitive and `std::string` arguments are supported.

use std::collections::HashMap;

use wasmtime::bail;
use wasmtime::error::Context as _;
use wasmtime::{Val, ValType};

use crate::backend::{AsHostCx, DynWasmFunc, EngineBackend, HostCx, WasmFunc};
use crate::imp;
use crate::imports::Reg;
use crate::runtime::{Runtime, host_free, host_malloc};

/// What a registered type id is.
#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    Void,
    Bool { true_value: i32, false_value: i32 },
    Integer { size: u32, signed: bool },
    BigInt,
    Float { size: u32 },
    StdString,
    StdWString { char_size: u32 },
    Emval,
    MemoryView,
}

/// A registered type.
#[derive(Debug, Clone)]
pub struct TypeInfo {
    pub name: String,
    pub kind: TypeKind,
}

/// A registered free function.
#[derive(Debug, Clone)]
pub struct FuncInfo {
    /// `[return, args...]` type ids.
    pub types: Vec<u32>,
    pub invoker: u32,
    pub fptr: u32,
    pub signature: String,
    pub is_async: bool,
}

/// The registry.
#[derive(Debug, Default)]
pub struct Embind {
    pub types: HashMap<u32, TypeInfo>,
    pub funcs: HashMap<String, FuncInfo>,
}

/// A host-side argument for [`call`].
#[derive(Debug, Clone)]
pub enum Arg {
    Str(String),
    Bool(bool),
    Int(i64),
    F64(f64),
}

impl From<&str> for Arg {
    fn from(s: &str) -> Self {
        Self::Str(s.to_owned())
    }
}

/// Fast-path typed invoker for common all-i32 embind callbacks (e.g. WebTransport RNA).
#[derive(Clone)]
enum FastInvoker {
    I32_2(WasmFunc<(i32, i32), ()>),
    I32_3(WasmFunc<(i32, i32, i32), ()>),
    I32_4(WasmFunc<(i32, i32, i32, i32), ()>),
    Generic,
}

/// Per-store cached resolution of an embind function (`1.7`): avoids locking `rt.embind`,
/// cloning `FuncInfo`/`TypeInfo`/`String`s, and re-fetching the invoker from the indirect table.
#[derive(Clone)]
pub(crate) struct PreparedEmbind {
    fptr: i32,
    invoker: FastInvoker,
    dyn_invoker: DynWasmFunc,
    arg_kinds: Vec<TypeKind>,
    param_types: Vec<ValType>,
    result_count: usize,
}

fn prepare(store: &mut impl AsHostCx, name: &str) -> wasmtime::Result<PreparedEmbind> {
    let (info, arg_kinds) = {
        let ctx = store.as_host_cx();
        let rt = ctx.data().rt;
        let reg = Runtime::lock(&rt.embind);
        let info = reg
            .funcs
            .get(name)
            .cloned()
            .with_context(|| format!("embind function {name} not registered"))?;
        let arg_kinds: Vec<TypeKind> = info.types[1..]
            .iter()
            .map(|t| {
                reg.types
                    .get(t)
                    .map(|ti| ti.kind.clone())
                    .with_context(|| format!("{name}: unbound type {t}"))
            })
            .collect::<wasmtime::Result<_>>()?;
        (info, arg_kinds)
    };
    let (dyn_invoker, invoker, param_types, result_count) = match store.as_host_cx() {
        HostCx::Wasmtime(mut s) => {
            let ex = s.data().ex()?;
            let tbl = ex.table.context("no table")?;
            let invoker_func = tbl
                .get(&mut s, u64::from(info.invoker))
                .and_then(|r| r.as_func().flatten().copied())
                .with_context(|| format!("{name}: bad invoker"))?;
            let fty = invoker_func.ty(&s);
            let param_types: Vec<ValType> = fty.params().collect();
            let result_count = fty.results().len();
            let dyn_f = DynWasmFunc::Wasmtime(invoker_func);
            let fast = if result_count == 0 && param_types.iter().all(|t| matches!(t, ValType::I32))
            {
                match param_types.len() {
                    2 => invoker_func
                        .typed::<(i32, i32), ()>(&s)
                        .map_or(FastInvoker::Generic, |f| {
                            FastInvoker::I32_2(WasmFunc::Wasmtime(f))
                        }),
                    3 => invoker_func
                        .typed::<(i32, i32, i32), ()>(&s)
                        .map_or(FastInvoker::Generic, |f| {
                            FastInvoker::I32_3(WasmFunc::Wasmtime(f))
                        }),
                    4 => invoker_func
                        .typed::<(i32, i32, i32, i32), ()>(&s)
                        .map_or(FastInvoker::Generic, |f| {
                            FastInvoker::I32_4(WasmFunc::Wasmtime(f))
                        }),
                    _ => FastInvoker::Generic,
                }
            } else {
                FastInvoker::Generic
            };
            (dyn_f, fast, param_types, result_count)
        }
        HostCx::Llvm(c) => {
            let EngineBackend::Llvm { module } = &c.rt.backend else {
                bail!("backend mismatch");
            };
            let (ptr, sig) = module
                .table_entry_sig(info.invoker)
                .with_context(|| format!("{name}: bad invoker"))?;
            let dyn_f = DynWasmFunc::Llvm {
                ptr,
                sig: sig.clone(),
            };
            let param_types: Vec<ValType> = sig
                .params
                .iter()
                .map(|t| match t {
                    charon_llvm::WValType::I32 => ValType::I32,
                    charon_llvm::WValType::I64 => ValType::I64,
                    charon_llvm::WValType::F32 => ValType::F32,
                    charon_llvm::WValType::F64 => ValType::F64,
                    charon_llvm::WValType::V128 => ValType::V128,
                    charon_llvm::WValType::Ref => ValType::EXTERNREF,
                })
                .collect();
            let result_count = sig.results.len();
            let fast = if result_count == 0 && param_types.iter().all(|t| matches!(t, ValType::I32))
            {
                match param_types.len() {
                    2 => FastInvoker::I32_2(WasmFunc::from_llvm(ptr)),
                    3 => FastInvoker::I32_3(WasmFunc::from_llvm(ptr)),
                    4 => FastInvoker::I32_4(WasmFunc::from_llvm(ptr)),
                    _ => FastInvoker::Generic,
                }
            } else {
                FastInvoker::Generic
            };
            (dyn_f, fast, param_types, result_count)
        }
    };
    Ok(PreparedEmbind {
        fptr: info.fptr as i32,
        invoker,
        dyn_invoker,
        arg_kinds,
        param_types,
        result_count,
    })
}

fn convert_i32(kind: &TypeKind, arg: &Arg) -> Option<i32> {
    match (kind, arg) {
        (
            TypeKind::Bool {
                true_value,
                false_value,
            },
            Arg::Bool(b),
        ) => Some(if *b { *true_value } else { *false_value }),
        (
            TypeKind::Bool {
                true_value,
                false_value,
            },
            Arg::Int(n),
        ) => Some(if *n != 0 { *true_value } else { *false_value }),
        (TypeKind::Integer { .. }, Arg::Bool(b)) => Some(i32::from(*b)),
        (TypeKind::Integer { .. } | TypeKind::BigInt, Arg::Int(n)) => Some(*n as i32),
        _ => None,
    }
}

/// Call embind function `name` with `args`, converting each to its wire type.
pub fn call(store: &mut impl AsHostCx, name: &str, args: &[Arg]) -> wasmtime::Result<()> {
    let prep = if let Some(p) = store.as_host_cx().data().embind_cache.get(name) {
        p.clone()
    } else {
        let p = prepare(store, name)?;
        store
            .as_host_cx()
            .data_mut()
            .embind_cache
            .insert(name.to_owned(), p.clone());
        p
    };
    if prep.arg_kinds.len() != args.len() {
        bail!(
            "{name} takes {} arguments, got {}",
            prep.arg_kinds.len(),
            args.len()
        );
    }
    // Zero-allocation fast path for all-i32 callbacks (WebTransport RNA ring callbacks, etc.).
    match &prep.invoker {
        FastInvoker::I32_2(tf) if args.len() == 1 => {
            if let Some(a0) = convert_i32(&prep.arg_kinds[0], &args[0]) {
                return tf
                    .call(store, (prep.fptr, a0))
                    .with_context(|| format!("calling embind {name}"));
            }
        }
        FastInvoker::I32_3(tf) if args.len() == 2 => {
            if let (Some(a0), Some(a1)) = (
                convert_i32(&prep.arg_kinds[0], &args[0]),
                convert_i32(&prep.arg_kinds[1], &args[1]),
            ) {
                return tf
                    .call(store, (prep.fptr, a0, a1))
                    .with_context(|| format!("calling embind {name}"));
            }
        }
        FastInvoker::I32_4(tf) if args.len() == 3 => {
            if let (Some(a0), Some(a1), Some(a2)) = (
                convert_i32(&prep.arg_kinds[0], &args[0]),
                convert_i32(&prep.arg_kinds[1], &args[1]),
                convert_i32(&prep.arg_kinds[2], &args[2]),
            ) {
                return tf
                    .call(store, (prep.fptr, a0, a1, a2))
                    .with_context(|| format!("calling embind {name}"));
            }
        }
        _ => {}
    }

    let mut vals = Vec::with_capacity(1 + args.len());
    vals.push(Val::I32(prep.fptr));
    let mut to_free = Vec::new();
    for (i, (arg, kind)) in args.iter().zip(&prep.arg_kinds).enumerate() {
        let want = prep
            .param_types
            .get(i + 1)
            .with_context(|| format!("{name}: invoker arity"))?;
        let v = match (kind, arg) {
            (TypeKind::StdString, Arg::Str(s)) => {
                let len = u32::try_from(s.len())?;
                let p = host_malloc(store, 4 + len + 1)?;
                let mem = store.as_host_cx().data().rt.mem;
                mem.set_u32(p, len)?;
                mem.write_bytes(p + 4, s.as_bytes())?;
                mem.set_u8(p + 4 + len, 0)?;
                to_free.push(p);
                Val::I32(p as i32)
            }
            (
                TypeKind::Bool {
                    true_value,
                    false_value,
                },
                Arg::Bool(b),
            ) => Val::I32(if *b { *true_value } else { *false_value }),
            (
                TypeKind::Bool {
                    true_value,
                    false_value,
                },
                Arg::Int(n),
            ) => Val::I32(if *n != 0 { *true_value } else { *false_value }),
            (TypeKind::Integer { .. }, Arg::Bool(b)) => Val::I32(i32::from(*b)),
            (TypeKind::Integer { .. } | TypeKind::BigInt, Arg::Int(n)) => match want {
                ValType::I64 => Val::I64(*n),
                _ => Val::I32(*n as i32),
            },
            (TypeKind::Float { .. }, Arg::F64(f)) => match want {
                ValType::F32 => Val::F32((*f as f32).to_bits()),
                _ => Val::F64(f.to_bits()),
            },
            (TypeKind::Float { .. }, Arg::Int(n)) => match want {
                ValType::F32 => Val::F32((*n as f32).to_bits()),
                _ => Val::F64((*n as f64).to_bits()),
            },
            (k, a) => bail!("{name}: cannot pass {a:?} as {k:?}"),
        };
        vals.push(v);
    }
    let mut results: Vec<Val> = vec![Val::I32(0); prep.result_count];
    let r = prep.dyn_invoker.call_vals(store, &vals, &mut results);
    for p in to_free {
        host_free(store, p)?;
    }
    r.with_context(|| format!("calling embind {name}"))
}

fn read_name(c: &HostCx<'_>, p: u32) -> wasmtime::Result<String> {
    c.data().rt.mem.cstr(p)
}

fn add_type(c: &HostCx<'_>, id: u32, name: String, kind: TypeKind) {
    if !c.data().is_main {
        return; // worker re-registrations (`_embind_initialize_bindings`) repeat the main thread's
    }
    let rt = c.data().rt;
    Runtime::lock(&rt.embind)
        .types
        .insert(id, TypeInfo { name, kind });
}

/// Register the `_embind_register_*` imports.
pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "_embind_register_void", |c, id: u32, name: u32| {
        let n = read_name(&c, name)?;
        add_type(&c, id, n, TypeKind::Void);
        Ok(())
    });
    imp!(
        r,
        "_embind_register_bool",
        |c, id: u32, name: u32, t: i32, f: i32| {
            let n = read_name(&c, name)?;
            add_type(
                &c,
                id,
                n,
                TypeKind::Bool {
                    true_value: t,
                    false_value: f,
                },
            );
            Ok(())
        }
    );
    imp!(
        r,
        "_embind_register_integer",
        |c, id: u32, name: u32, size: u32, min: i32, _max: i32| {
            let n = read_name(&c, name)?;
            add_type(
                &c,
                id,
                n,
                TypeKind::Integer {
                    size,
                    signed: min != 0,
                },
            );
            Ok(())
        }
    );
    imp!(
        r,
        "_embind_register_bigint",
        |c, id: u32, name: u32, _size: u32, _min: i64, _max: i64| {
            let n = read_name(&c, name)?;
            add_type(&c, id, n, TypeKind::BigInt);
            Ok(())
        }
    );
    imp!(
        r,
        "_embind_register_float",
        |c, id: u32, name: u32, size: u32| {
            let n = read_name(&c, name)?;
            add_type(&c, id, n, TypeKind::Float { size });
            Ok(())
        }
    );
    imp!(r, "_embind_register_std_string", |c, id: u32, name: u32| {
        let n = read_name(&c, name)?;
        add_type(&c, id, n, TypeKind::StdString);
        Ok(())
    });
    imp!(
        r,
        "_embind_register_std_wstring",
        |c, id: u32, size: u32, name: u32| {
            let n = read_name(&c, name)?;
            add_type(&c, id, n, TypeKind::StdWString { char_size: size });
            Ok(())
        }
    );
    imp!(r, "_embind_register_emval", |c, id: u32| {
        add_type(&c, id, "emscripten::val".into(), TypeKind::Emval);
        Ok(())
    });
    imp!(
        r,
        "_embind_register_memory_view",
        |c, id: u32, _kind: u32, name: u32| {
            let n = read_name(&c, name)?;
            add_type(&c, id, n, TypeKind::MemoryView);
            Ok(())
        }
    );
    imp!(
        r,
        "_embind_register_function",
        |c,
         name: u32,
         argc: u32,
         types: u32,
         sig: u32,
         invoker: u32,
         fptr: u32,
         is_async: i32,
         _nonnull: i32| {
            if !c.data().is_main {
                return Ok(());
            }
            let mem = c.data().rt.mem;
            let mut name = mem.cstr(name)?;
            if let Some(i) = name.find('(') {
                name.truncate(i);
            }
            let name = name.trim().to_owned();
            let types = (0..argc)
                .map(|i| mem.u32(types + 4 * i))
                .collect::<wasmtime::Result<Vec<_>>>()?;
            let signature = mem.cstr(sig)?;
            tracing::debug!("embind: {name}{signature}");
            let rt = c.data().rt;
            Runtime::lock(&rt.embind).funcs.insert(
                name,
                FuncInfo {
                    types,
                    invoker,
                    fptr,
                    signature,
                    is_async: is_async != 0,
                },
            );
            Ok(())
        }
    );
    Ok(())
}
