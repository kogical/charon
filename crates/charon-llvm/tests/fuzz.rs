//! Differential fuzzing: random scalar wasm functions, compiled by `charon-llvm` at `-O0` and
//! `-O3`, must return the same bits and trap on the same inputs as Wasmtime.
//!
//! Each proptest case decodes a list of random numbers (a "choice tape") into a few expression
//! trees over `i32`/`i64`/`f32`/`f64`. On a mismatch, proptest shrinks the tape, which shrinks the
//! program, and the failure prints the minimal WAT. `PROPTEST_CASES=2000` runs a longer soak.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]
#![allow(
    unsafe_code,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use charon_llvm::{
    CompileConfig, LinearMemory, LoadedModule, ParsedModule, catch_wasm, compile_module_to_so,
};
use proptest::prelude::*;

/// Every generated function has this signature; floats come back as canonicalised bits.
type Native = unsafe extern "C-unwind" fn(i32, i64, f32, f64) -> i64;

const FUNCS: usize = 6;
const MAX_DEPTH: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ty {
    I32,
    I64,
    F32,
    F64,
}

impl Ty {
    const ALL: [Self; 4] = [Self::I32, Self::I64, Self::F32, Self::F64];

    fn name(self) -> &'static str {
        match self {
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    fn is_int(self) -> bool {
        matches!(self, Self::I32 | Self::I64)
    }
}

/// Reads choices off the tape; an exhausted tape picks 0, which always means "a leaf".
struct Tape<'a>(std::slice::Iter<'a, u16>);

impl Tape<'_> {
    fn pick(&mut self, n: usize) -> usize {
        self.0.next().map_or(0, |&c| usize::from(c) % n)
    }
}

const INT_OPS: &[&str] = &[
    "add", "sub", "mul", "div_s", "div_u", "rem_s", "rem_u", "and", "or", "xor", "shl", "shr_s",
    "shr_u", "rotl", "rotr",
];
const INT_UN: &[&str] = &["clz", "ctz", "popcnt"];
const INT_CMP: &[&str] = &[
    "eq", "ne", "lt_s", "lt_u", "gt_s", "gt_u", "le_s", "le_u", "ge_s", "ge_u",
];
const FLOAT_OPS: &[&str] = &["add", "sub", "mul", "div", "min", "max"];
// No `copysign`: an arithmetic NaN's sign is nondeterministic in wasm, and copysign exposes it.
const FLOAT_UN: &[&str] = &["abs", "neg", "sqrt", "ceil", "floor", "trunc", "nearest"];
const FLOAT_CMP: &[&str] = &["eq", "ne", "lt", "gt", "le", "ge"];

/// Interesting constants, as raw bits so the WAT never depends on float formatting.
const I64_CONSTS: &[i64] = &[
    0,
    1,
    -1,
    7,
    31,
    32,
    63,
    64,
    0x80,
    i32::MIN as i64,
    i32::MAX as i64,
    u32::MAX as i64,
    i64::MIN,
    i64::MAX,
];
const F64_CONSTS: &[f64] = &[
    0.0,
    -0.0,
    0.5,
    -1.5,
    2.5,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
    1e30,
    2_147_483_648.0,
    -2_147_483_649.0,
    4_294_967_296.0,
    9.3e18,
    1.8e19,
    f64::MIN_POSITIVE,
    5e-324,
];

fn constant(ty: Ty, t: &mut Tape<'_>) -> String {
    match ty {
        Ty::I32 => format!(
            "(i32.const {})",
            I64_CONSTS[t.pick(I64_CONSTS.len())] as i32
        ),
        Ty::I64 => format!("(i64.const {})", I64_CONSTS[t.pick(I64_CONSTS.len())]),
        Ty::F32 => format!(
            "(f32.reinterpret_i32 (i32.const {}))",
            (F64_CONSTS[t.pick(F64_CONSTS.len())] as f32).to_bits() as i32
        ),
        Ty::F64 => format!(
            "(f64.reinterpret_i64 (i64.const {}))",
            F64_CONSTS[t.pick(F64_CONSTS.len())].to_bits() as i64
        ),
    }
}

fn leaf(ty: Ty, t: &mut Tape<'_>) -> String {
    if t.pick(2) == 0 {
        // Parameters 0..4 are i32, i64, f32, f64.
        format!(
            "(local.get {})",
            Ty::ALL.iter().position(|&x| x == ty).unwrap_or(0)
        )
    } else {
        constant(ty, t)
    }
}

/// An expression of type `ty`.
fn expr(ty: Ty, depth: u32, t: &mut Tape<'_>) -> String {
    if depth == 0 {
        return leaf(ty, t);
    }
    let d = depth - 1;
    let n = ty.name();
    let other = |t: &mut Tape<'_>| Ty::ALL[t.pick(4)];
    match t.pick(9) {
        0 => leaf(ty, t),
        1 if ty.is_int() => {
            let op = INT_OPS[t.pick(INT_OPS.len())];
            format!("({n}.{op} {} {})", expr(ty, d, t), expr(ty, d, t))
        }
        1 => {
            let op = FLOAT_OPS[t.pick(FLOAT_OPS.len())];
            format!("({n}.{op} {} {})", expr(ty, d, t), expr(ty, d, t))
        }
        2 if ty.is_int() => {
            let op = INT_UN[t.pick(INT_UN.len())];
            format!("({n}.{op} {})", expr(ty, d, t))
        }
        2 => {
            let op = FLOAT_UN[t.pick(FLOAT_UN.len())];
            format!("({n}.{op} {})", expr(ty, d, t))
        }
        // Comparisons and eqz produce an i32 from any type.
        3 if ty == Ty::I32 => {
            let from = other(t);
            let fname = from.name();
            if from.is_int() {
                match t.pick(INT_CMP.len() + 1) {
                    0 => format!("({fname}.eqz {})", expr(from, d, t)),
                    i => format!(
                        "({fname}.{} {} {})",
                        INT_CMP[i - 1],
                        expr(from, d, t),
                        expr(from, d, t)
                    ),
                }
            } else {
                let op = FLOAT_CMP[t.pick(FLOAT_CMP.len())];
                format!("({fname}.{op} {} {})", expr(from, d, t), expr(from, d, t))
            }
        }
        4 => convert(ty, d, t),
        5 => format!(
            "(select (result {n}) {} {} {})",
            expr(ty, d, t),
            expr(ty, d, t),
            expr(Ty::I32, d, t)
        ),
        6 => format!(
            "(if (result {n}) {} (then {}) (else {}))",
            expr(Ty::I32, d, t),
            expr(ty, d, t),
            expr(ty, d, t)
        ),
        7 if ty.is_int() => {
            let ext = match (ty, t.pick(3)) {
                (_, 0) => "extend8_s",
                (Ty::I32, _) | (_, 1) => "extend16_s",
                _ => "extend32_s",
            };
            format!("({n}.{ext} {})", expr(ty, d, t))
        }
        _ => expr(ty, d, t),
    }
}

/// A conversion into `ty` from another type, including the trapping float→int truncations.
fn convert(ty: Ty, d: u32, t: &mut Tape<'_>) -> String {
    let float = |t: &mut Tape<'_>| if t.pick(2) == 0 { Ty::F32 } else { Ty::F64 };
    let int = |t: &mut Tape<'_>| if t.pick(2) == 0 { Ty::I32 } else { Ty::I64 };
    let sign = |t: &mut Tape<'_>| if t.pick(2) == 0 { "s" } else { "u" };
    match ty {
        Ty::I32 | Ty::I64 => match t.pick(3) {
            0 if ty == Ty::I32 => format!("(i32.wrap_i64 {})", expr(Ty::I64, d, t)),
            0 => format!("(i64.extend_i32_{} {})", sign(t), expr(Ty::I32, d, t)),
            1 => {
                let f = float(t);
                let s = sign(t);
                format!("({}.trunc_{}_{s} {})", ty.name(), f.name(), expr(f, d, t))
            }
            _ => {
                let f = float(t);
                let s = sign(t);
                format!(
                    "({}.trunc_sat_{}_{s} {})",
                    ty.name(),
                    f.name(),
                    expr(f, d, t)
                )
            }
        },
        Ty::F32 | Ty::F64 => match t.pick(3) {
            0 => {
                let i = int(t);
                let s = sign(t);
                format!("({}.convert_{}_{s} {})", ty.name(), i.name(), expr(i, d, t))
            }
            1 if ty == Ty::F32 => format!("(f32.demote_f64 {})", expr(Ty::F64, d, t)),
            1 => format!("(f64.promote_f32 {})", expr(Ty::F32, d, t)),
            // Int bits into a float are deterministic (unlike the reverse with NaNs).
            _ if ty == Ty::F32 => format!("(f32.reinterpret_i32 {})", expr(Ty::I32, d, t)),
            _ => format!("(f64.reinterpret_i64 {})", expr(Ty::I64, d, t)),
        },
    }
}

/// A function body returning `i64`; float results are canonicalised so any NaN compares equal.
fn function(i: usize, t: &mut Tape<'_>) -> String {
    let ty = Ty::ALL[t.pick(4)];
    let body = expr(ty, MAX_DEPTH, t);
    let result = match ty {
        Ty::I32 => "(i64.extend_i32_u (local.get 4))".to_owned(),
        Ty::I64 => "(local.get 5)".to_owned(),
        Ty::F32 => "(if (result i64) (f32.ne (local.get 6) (local.get 6)) \
                    (then (i64.const 0x7fc00000)) \
                    (else (i64.extend_i32_u (i32.reinterpret_f32 (local.get 6)))))"
            .to_owned(),
        Ty::F64 => "(if (result i64) (f64.ne (local.get 7) (local.get 7)) \
                    (then (i64.const 0x7ff8000000000000)) \
                    (else (i64.reinterpret_f64 (local.get 7))))"
            .to_owned(),
    };
    let slot = 4 + Ty::ALL.iter().position(|&x| x == ty).unwrap_or(0);
    format!(
        "(func (export \"f{i}\") (param i32 i64 f32 f64) (result i64)\n  \
         (local i32 i64 f32 f64)\n  (local.set {slot} {body})\n  {result})"
    )
}

fn module(tape: &[u16]) -> String {
    let mut t = Tape(tape.iter());
    let funcs: Vec<String> = (0..FUNCS).map(|i| function(i, &mut t)).collect();
    format!("(module\n{}\n)", funcs.join("\n"))
}

fn llvm_ready() -> bool {
    match charon_llvm::check_available() {
        Ok(()) => true,
        Err(e) if std::env::var_os("CHARON_REQUIRE_LLVM").is_none() => {
            eprintln!("skipping: LLVM backend unavailable: {e:#}");
            false
        }
        Err(e) => panic!("LLVM backend unavailable: {e:#}"),
    }
}

fn compile(wasm: &[u8], opt_all: bool) -> (LoadedModule, PathBuf) {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let so = std::env::temp_dir().join(format!(
        "charon_llvm_fuzz_{}_{}.so",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let parsed = ParsedModule::parse(wasm.to_vec()).expect("parse module");
    let cfg = CompileConfig {
        opt_all,
        // Bit-exact IEEE: no FMA contraction or fast-math (the shipped config allows contraction).
        contract_f32: false,
        fast_math_f32: false,
        verify_ir: true,
        explicit_bounds_checks: true,
        workers: 1,
        ..CompileConfig::default()
    };
    compile_module_to_so(&parsed, &so, &cfg).expect("compile_module_to_so");
    let mem = LinearMemory::new(1).expect("LinearMemory::new");
    let loaded = LoadedModule::load(&so, &parsed, mem, vec![]).expect("LoadedModule::load");
    loaded.init_thread().expect("init_thread");
    (loaded, so)
}

/// `None` means the call trapped.
type Outcome = Option<i64>;

fn arg() -> impl Strategy<Value = (i32, i64, f32, f64)> {
    let i = prop_oneof![proptest::sample::select(I64_CONSTS.to_vec()), any::<i64>()];
    let f = prop_oneof![proptest::sample::select(F64_CONSTS.to_vec()), any::<f64>()];
    (i.clone(), i, f.clone(), f).prop_map(|(a, b, c, d)| (a as i32, b, c as f32, d))
}

proptest! {
    #![proptest_config(ProptestConfig {
        // Each case is three compiles; the default 256 would take minutes.
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(24),
        max_shrink_iters: 2_000,
        ..ProptestConfig::default()
    })]

    #[test]
    fn llvm_matches_wasmtime_on_random_scalar_code(
        tape in proptest::collection::vec(any::<u16>(), 0..400),
        args in proptest::collection::vec(arg(), 1..8),
    ) {
        if !llvm_ready() {
            return Ok(());
        }
        let wat = module(&tape);
        let wasm = wat::parse_str(&wat).map_err(|e| TestCaseError::fail(format!("{e}\n{wat}")))?;

        let engine = wasmtime::Engine::default();
        let wt_module = wasmtime::Module::new(&engine, &wasm).expect("wasmtime compile");
        let mut store = wasmtime::Store::new(&engine, ());
        let inst = wasmtime::Instance::new(&mut store, &wt_module, &[]).expect("instantiate");

        let mut expected: Vec<Vec<Outcome>> = Vec::new();
        for f in 0..FUNCS {
            let func = inst
                .get_typed_func::<(i32, i64, f32, f64), i64>(&mut store, &format!("f{f}"))
                .expect("export");
            expected.push(args.iter().map(|&a| func.call(&mut store, a).ok()).collect());
        }

        for opt in [false, true] {
            let (loaded, so) = compile(&wasm, opt);
            for (f, want) in expected.iter().enumerate() {
                let ptr = loaded.export_ptr(&format!("f{f}")).expect("export");
                // SAFETY: every export has exactly the `Native` signature.
                let native: Native = unsafe { std::mem::transmute(ptr) };
                for (&(a, b, c, d), want) in args.iter().zip(want) {
                    // SAFETY: the module has no imports or memory accesses to go wrong.
                    let got = catch_wasm(|| unsafe { native(a, b, c, d) }).ok();
                    prop_assert_eq!(
                        got, *want,
                        "f{} at -O{} with args ({}, {}, {:?}, {:?})\n{}",
                        f, if opt { 3 } else { 0 }, a, b, c, d, wat
                    );
                }
            }
            drop(loaded);
            let _ = std::fs::remove_file(so);
        }
    }
}
