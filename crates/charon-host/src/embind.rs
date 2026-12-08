//! Minimal embind: records what `_embind_register_*` registers so the host can call the engine's
//! embind functions (`set_preloaded_flags`, `set_place_id`, ...) the way the glue's `Module.<name>`
//! wrappers do. Only free functions with primitive and `std::string` arguments are supported.

use std::collections::HashMap;

use wasmtime::bail;
use wasmtime::error::Context as _;
use wasmtime::{AsContextMut, Caller, Func, Linker, TypedFunc, Val, ValType};

use crate::imports::Reg;
use crate::runtime::{Ctx, Runtime, host_free, host_malloc};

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
    I32_2(TypedFunc<(i32, i32), ()>),
    I32_3(TypedFunc<(i32, i32, i32), ()>),
    I32_4(TypedFunc<(i32, i32, i32, i32), ()>),
    Generic(Func),
}

/// Per-store cached resolution of an embind function (`1.7`): avoids locking `rt.embind`,
/// cloning `FuncInfo`/`TypeInfo`/`String`s, and re-fetching the invoker from the indirect table.
#[derive(Clone)]
pub(crate) struct PreparedEmbind {
    fptr: i32,
    invoker: FastInvoker,
    arg_kinds: Vec<TypeKind>,
    param_types: Vec<ValType>,
    result_count: usize,
}

fn prepare(
    store: &mut impl AsContextMut<Data = Ctx>,
    name: &str,
) -> wasmtime::Result<PreparedEmbind> {
    let (info, arg_kinds) = {
        let ctx = store.as_context_mut();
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
    let ex = store.as_context_mut().data().ex()?;
    let invoker_func = ex
        .table
        .get(&mut *store, u64::from(info.invoker))
        .and_then(|r| r.as_func().flatten().copied())
        .with_context(|| format!("{name}: bad invoker"))?;
    let fty = invoker_func.ty(&*store);
    let param_types: Vec<ValType> = fty.params().collect();
    let result_count = fty.results().len();
    let invoker = if result_count == 0 && param_types.iter().all(|t| matches!(t, ValType::I32)) {
        match param_types.len() {
            2 => invoker_func
                .typed::<(i32, i32), ()>(&*store)
                .map_or(FastInvoker::Generic(invoker_func), FastInvoker::I32_2),
            3 => invoker_func
                .typed::<(i32, i32, i32), ()>(&*store)
                .map_or(FastInvoker::Generic(invoker_func), FastInvoker::I32_3),
            4 => invoker_func
                .typed::<(i32, i32, i32, i32), ()>(&*store)
                .map_or(FastInvoker::Generic(invoker_func), FastInvoker::I32_4),
            _ => FastInvoker::Generic(invoker_func),
        }
    } else {
        FastInvoker::Generic(invoker_func)
    };
    Ok(PreparedEmbind {
        fptr: info.fptr as i32,
        invoker,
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
pub fn call(
    store: &mut impl AsContextMut<Data = Ctx>,
    name: &str,
    args: &[Arg],
) -> wasmtime::Result<()> {
    let prep = if let Some(p) = store.as_context_mut().data().embind_cache.get(name) {
        p.clone()
    } else {
        let p = prepare(store, name)?;
        store
            .as_context_mut()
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
                let mem = store.as_context_mut().data().rt.mem;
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
    let invoker_func = match &prep.invoker {
        FastInvoker::Generic(f) => *f,
        FastInvoker::I32_2(tf) => *tf.func(),
        FastInvoker::I32_3(tf) => *tf.func(),
        FastInvoker::I32_4(tf) => *tf.func(),
    };
    let r = invoker_func.call(&mut *store, &vals, &mut results);
    for p in to_free {
        host_free(store, p)?;
    }
    r.with_context(|| format!("calling embind {name}"))
}

fn read_name(c: &mut Caller<'_, Ctx>, p: u32) -> wasmtime::Result<String> {
    c.data().rt.mem.cstr(p)
}

fn add_type(c: &mut Caller<'_, Ctx>, id: u32, name: String, kind: TypeKind) {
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
    let l: &mut Linker<Ctx> = r.linker;
    l.func_wrap(
        "env",
        "_embind_register_void",
        |mut c: Caller<'_, Ctx>, id: u32, name: u32| {
            let n = read_name(&mut c, name)?;
            add_type(&mut c, id, n, TypeKind::Void);
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_bool",
        |mut c: Caller<'_, Ctx>, id: u32, name: u32, t: i32, f: i32| {
            let n = read_name(&mut c, name)?;
            add_type(
                &mut c,
                id,
                n,
                TypeKind::Bool {
                    true_value: t,
                    false_value: f,
                },
            );
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_integer",
        |mut c: Caller<'_, Ctx>, id: u32, name: u32, size: u32, min: i32, _max: i32| {
            let n = read_name(&mut c, name)?;
            add_type(
                &mut c,
                id,
                n,
                TypeKind::Integer {
                    size,
                    signed: min != 0,
                },
            );
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_bigint",
        |mut c: Caller<'_, Ctx>, id: u32, name: u32, _size: u32, _min: i64, _max: i64| {
            let n = read_name(&mut c, name)?;
            add_type(&mut c, id, n, TypeKind::BigInt);
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_float",
        |mut c: Caller<'_, Ctx>, id: u32, name: u32, size: u32| {
            let n = read_name(&mut c, name)?;
            add_type(&mut c, id, n, TypeKind::Float { size });
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_std_string",
        |mut c: Caller<'_, Ctx>, id: u32, name: u32| {
            let n = read_name(&mut c, name)?;
            add_type(&mut c, id, n, TypeKind::StdString);
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_std_wstring",
        |mut c: Caller<'_, Ctx>, id: u32, size: u32, name: u32| {
            let n = read_name(&mut c, name)?;
            add_type(&mut c, id, n, TypeKind::StdWString { char_size: size });
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_emval",
        |mut c: Caller<'_, Ctx>, id: u32| {
            add_type(&mut c, id, "emscripten::val".into(), TypeKind::Emval);
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_memory_view",
        |mut c: Caller<'_, Ctx>, id: u32, _kind: u32, name: u32| {
            let n = read_name(&mut c, name)?;
            add_type(&mut c, id, n, TypeKind::MemoryView);
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    l.func_wrap(
        "env",
        "_embind_register_function",
        |c: Caller<'_, Ctx>,
         name: u32,
         argc: u32,
         types: u32,
         sig: u32,
         invoker: u32,
         fptr: u32,
         is_async: i32,
         _nonnull: i32| {
            if !c.data().is_main {
                return Ok::<_, wasmtime::Error>(());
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
            Ok::<_, wasmtime::Error>(())
        },
    )?;
    for n in [
        "_embind_register_void",
        "_embind_register_bool",
        "_embind_register_integer",
        "_embind_register_bigint",
        "_embind_register_float",
        "_embind_register_std_string",
        "_embind_register_std_wstring",
        "_embind_register_emval",
        "_embind_register_memory_view",
        "_embind_register_function",
    ] {
        r.done(n);
    }
    Ok(())
}
