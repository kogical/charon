//! Differential test suite: compiles WAT modules with both `charon-llvm` (at `-O0` and `-O3`)
//! and `wasmtime 51` and verifies bit-exact equivalence across scalar ops, control flow, memory,
//! globals, calls, indirect calls, SIMD128, atomics/futex, traps, and zero-cost DWARF `try_table` EH.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::similar_names,
    clippy::unreadable_literal,
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless,
    clippy::cast_precision_loss,
    clippy::items_after_statements,
    clippy::format_push_string
)]

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use charon_llvm::{
    CompileConfig, LinearMemory, LoadedModule, ParsedModule, catch_wasm, compile_module_to_so,
    raise_host_error,
};

/// Whether libLLVM and `ld.lld` are usable. Tests skip without them unless
/// `CHARON_REQUIRE_LLVM` is set (CI sets it so a broken toolchain fails loudly).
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

fn tmp_so(name: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "charon_llvm_test_{}_{}_{}.so",
        std::process::id(),
        n,
        name
    ))
}

fn compile_wat(
    wat_src: &str,
    name: &str,
    opt_all: bool,
    imports: Vec<*const c_void>,
) -> (LoadedModule, PathBuf) {
    let wasm = wat::parse_str(wat_src).expect("parse wat");
    let parsed = ParsedModule::parse(wasm).expect("parse module");
    let so = tmp_so(name);
    let cfg = CompileConfig {
        opt_all,
        fast_math_f32: false, // bit-exact IEEE comparisons in differential tests
        verify_ir: true,
        explicit_bounds_checks: true,
        workers: 1,
        ..CompileConfig::default()
    };
    compile_module_to_so(&parsed, &so, &cfg).expect("compile_module_to_so");
    let pages = parsed.mem_initial_pages.max(1);
    let mem = LinearMemory::new(pages).expect("LinearMemory::new");
    let loaded = LoadedModule::load(&so, &parsed, mem, imports).expect("LoadedModule::load");
    loaded.init_thread().expect("init_thread");
    (loaded, so)
}

fn wt_engine() -> wasmtime::Engine {
    let mut cfg = wasmtime::Config::new();
    cfg.wasm_exceptions(true);
    cfg.wasm_threads(true);
    cfg.wasm_simd(true);
    cfg.wasm_multi_value(true);
    wasmtime::Engine::new(&cfg).unwrap()
}

#[test]
fn diff_scalar_integers_and_floats() {
    if !llvm_ready() {
        return;
    }
    let wat = r#"
    (module
      (func (export "i32_ops") (param $a i32) (param $b i32) (result i32)
        (local $r i32)
        (local.set $r (i32.add (local.get $a) (local.get $b)))
        (local.set $r (i32.xor (local.get $r) (i32.mul (local.get $a) (i32.sub (local.get $b) (i32.const 7)))))
        (local.set $r (i32.add (local.get $r) (i32.rotl (local.get $a) (local.get $b))))
        (local.set $r (i32.add (local.get $r) (i32.rotr (local.get $b) (local.get $a))))
        (local.set $r (i32.add (local.get $r) (i32.clz (local.get $a))))
        (local.set $r (i32.add (local.get $r) (i32.ctz (local.get $b))))
        (local.set $r (i32.add (local.get $r) (i32.popcnt (local.get $r))))
        (local.set $r (i32.add (local.get $r) (i32.shl (local.get $a) (i32.const 35))))
        (local.set $r (i32.add (local.get $r) (i32.shr_s (local.get $a) (i32.const 33))))
        (local.set $r (i32.add (local.get $r) (i32.shr_u (local.get $b) (i32.const 34))))
        (local.set $r (i32.add (local.get $r) (i32.extend8_s (local.get $a))))
        (local.set $r (i32.add (local.get $r) (i32.extend16_s (local.get $b))))
        (local.get $r))

      (func (export "i32_rem_min") (result i32)
        (i32.rem_s (i32.const -2147483648) (i32.const -1)))

      (func (export "i64_ops") (param $a i64) (param $b i64) (result i64)
        (i64.add
          (i64.xor (i64.rotl (local.get $a) (local.get $b)) (i64.rotr (local.get $b) (local.get $a)))
          (i64.add (i64.clz (local.get $a)) (i64.popcnt (local.get $b)))))

      (func (export "f32_ops") (param $a f32) (param $b f32) (result i32)
        (i32.reinterpret_f32
          (f32.add
            (f32.nearest (f32.mul (local.get $a) (local.get $b)))
            (f32.copysign (f32.sqrt (f32.abs (local.get $a))) (local.get $b)))))

      (func (export "trunc_sat") (param $x f32) (result i32)
        (i32.trunc_sat_f32_s (local.get $x)))
    )"#;

    let engine = wt_engine();
    let wasm = wat::parse_str(wat).unwrap();
    let module = wasmtime::Module::new(&engine, &wasm).unwrap();
    let mut store = wasmtime::Store::new(&engine, ());
    let inst = wasmtime::Instance::new(&mut store, &module, &[]).unwrap();

    for opt in [false, true] {
        let (loaded, so) = compile_wat(
            wat,
            if opt { "scalar_o3" } else { "scalar_o0" },
            opt,
            vec![],
        );

        let f_i32: unsafe extern "C" fn(i32, i32) -> i32 =
            unsafe { std::mem::transmute(loaded.export_ptr("i32_ops").unwrap()) };
        let wt_i32 = inst
            .get_typed_func::<(i32, i32), i32>(&mut store, "i32_ops")
            .unwrap();
        for &(a, b) in &[(0, 0), (1, -1), (0x7fff_ffff, -123456), (-987654321, 42)] {
            assert_eq!(
                unsafe { f_i32(a, b) },
                wt_i32.call(&mut store, (a, b)).unwrap()
            );
        }

        let f_rem: unsafe extern "C" fn() -> i32 =
            unsafe { std::mem::transmute(loaded.export_ptr("i32_rem_min").unwrap()) };
        assert_eq!(unsafe { f_rem() }, 0);

        let f_i64: unsafe extern "C" fn(i64, i64) -> i64 =
            unsafe { std::mem::transmute(loaded.export_ptr("i64_ops").unwrap()) };
        let wt_i64 = inst
            .get_typed_func::<(i64, i64), i64>(&mut store, "i64_ops")
            .unwrap();
        for &(a, b) in &[(0x1234_5678_9abc_def0, 17), (-1, 65), (i64::MIN, 3)] {
            assert_eq!(
                unsafe { f_i64(a, b) },
                wt_i64.call(&mut store, (a, b)).unwrap()
            );
        }

        let f_f32: unsafe extern "C" fn(f32, f32) -> i32 =
            unsafe { std::mem::transmute(loaded.export_ptr("f32_ops").unwrap()) };
        let wt_f32 = inst
            .get_typed_func::<(f32, f32), i32>(&mut store, "f32_ops")
            .unwrap();
        for &(a, b) in &[(2.5f32, -1.5f32), (-9.0, 0.5), (0.0, -0.0), (123.45, 67.89)] {
            assert_eq!(
                unsafe { f_f32(a, b) },
                wt_f32.call(&mut store, (a, b)).unwrap()
            );
        }

        let f_sat: unsafe extern "C" fn(f32) -> i32 =
            unsafe { std::mem::transmute(loaded.export_ptr("trunc_sat").unwrap()) };
        let wt_sat = inst
            .get_typed_func::<f32, i32>(&mut store, "trunc_sat")
            .unwrap();
        for &x in &[
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e20,
            -1e20,
            42.9,
            -42.9,
        ] {
            assert_eq!(unsafe { f_sat(x) }, wt_sat.call(&mut store, x).unwrap());
        }

        drop(loaded);
        let _ = std::fs::remove_file(so);
    }
}

#[test]
fn diff_control_flow_br_table_and_memory() {
    if !llvm_ready() {
        return;
    }
    let wat = r#"
    (module
      (memory 2)
      (data (i32.const 16) "\01\02\03\04\05\06\07\08")
      (data "\aa\bb\cc\dd\ee\ff")

      (func (export "vm_loop") (param $n i32) (result i32)
        (local $acc i32)
        (local $i i32)
        (loop $L
          (block $b3
            (block $b2
              (block $b1
                (block $b0
                  (br_table $b0 $b1 $b2 $b3 (i32.and (local.get $i) (i32.const 3))))
                (local.set $acc (i32.add (local.get $acc) (local.get $i)))
                (br $b3))
              (local.set $acc (i32.xor (local.get $acc) (i32.mul (local.get $i) (i32.const 3))))
              (br $b3))
            (local.set $acc (i32.sub (local.get $acc) (i32.const 5))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $L (i32.lt_u (local.get $i) (local.get $n))))
        (local.get $acc))

      (func (export "bulk_mem") (result i32)
        (memory.init 1 (i32.const 100) (i32.const 1) (i32.const 4))
        (data.drop 1)
        (memory.copy (i32.const 102) (i32.const 100) (i32.const 4))
        (memory.fill (i32.const 200) (i32.const 0x55) (i32.const 4))
        (i32.add
          (i32.add (i32.load (i32.const 16)) (i32.load (i32.const 102)))
          (i32.add (i32.load (i32.const 200)) (memory.size))))
    )"#;

    let engine = wt_engine();
    let wasm = wat::parse_str(wat).unwrap();
    let module = wasmtime::Module::new(&engine, &wasm).unwrap();
    let mut store = wasmtime::Store::new(&engine, ());
    let inst = wasmtime::Instance::new(&mut store, &module, &[]).unwrap();

    let (loaded, so) = compile_wat(wat, "cfg_mem", true, vec![]);
    let f_vm: unsafe extern "C" fn(i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("vm_loop").unwrap()) };
    let wt_vm = inst
        .get_typed_func::<i32, i32>(&mut store, "vm_loop")
        .unwrap();
    assert_eq!(unsafe { f_vm(1000) }, wt_vm.call(&mut store, 1000).unwrap());

    let f_bm: unsafe extern "C" fn() -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("bulk_mem").unwrap()) };
    let wt_bm = inst
        .get_typed_func::<(), i32>(&mut store, "bulk_mem")
        .unwrap();
    assert_eq!(unsafe { f_bm() }, wt_bm.call(&mut store, ()).unwrap());

    drop(loaded);
    let _ = std::fs::remove_file(so);
}

#[test]
fn diff_simd128_comprehensive() {
    if !llvm_ready() {
        return;
    }
    let wat = r#"
    (module
      (memory 1)
      (func (export "simd_test") (param $a f32) (param $b f32) (result i32)
        (local $v1 v128)
        (local $v2 v128)
        (local $v3 v128)
        (local.set $v1 (f32x4.splat (local.get $a)))
        (local.set $v2 (f32x4.replace_lane 1 (f32x4.splat (local.get $b)) (f32.const -3.25)))
        (local.set $v3 (f32x4.add (f32x4.mul (local.get $v1) (local.get $v2)) (f32x4.pmin (local.get $v1) (local.get $v2))))
        (local.set $v3 (f32x4.sqrt (f32x4.abs (local.get $v3))))
        (v128.store (i32.const 3) (local.get $v3)) ;; intentionally unaligned store!
        (local.set $v1 (v128.load (i32.const 3)))   ;; intentionally unaligned load!
        (local.set $v2 (i32x4.trunc_sat_f32x4_s (local.get $v1)))
        (local.set $v2 (i32x4.add (local.get $v2) (i32x4.splat (i32.const 7))))
        (local.set $v2 (i8x16.shuffle 0 1 2 3 16 17 18 19 8 9 10 11 28 29 30 31 (local.get $v2) (v128.const i32x4 10 20 30 40)))
        (i32.add
          (i32.add (i32x4.extract_lane 0 (local.get $v2)) (i32x4.extract_lane 1 (local.get $v2)))
          (i32.add (i8x16.bitmask (i8x16.narrow_i16x8_s (local.get $v2) (i16x8.splat (i32.const -5))))
                   (i16x8.extract_lane_u 0 (i16x8.avgr_u (i16x8.splat (i32.const 100)) (i16x8.splat (i32.const 201)))))))
    )"#;

    let engine = wt_engine();
    let wasm = wat::parse_str(wat).unwrap();
    let module = wasmtime::Module::new(&engine, &wasm).unwrap();
    let mut store = wasmtime::Store::new(&engine, ());
    let inst = wasmtime::Instance::new(&mut store, &module, &[]).unwrap();

    for opt in [false, true] {
        let (loaded, so) = compile_wat(wat, if opt { "simd_o3" } else { "simd_o0" }, opt, vec![]);
        let f: unsafe extern "C" fn(f32, f32) -> i32 =
            unsafe { std::mem::transmute(loaded.export_ptr("simd_test").unwrap()) };
        let wt = inst
            .get_typed_func::<(f32, f32), i32>(&mut store, "simd_test")
            .unwrap();
        for &(a, b) in &[(1.5f32, 2.25f32), (-4.0, 8.5), (0.0, 0.0)] {
            assert_eq!(unsafe { f(a, b) }, wt.call(&mut store, (a, b)).unwrap());
        }
        drop(loaded);
        let _ = std::fs::remove_file(so);
    }
}

#[test]
fn diff_zero_cost_dwarf_eh_try_table_and_host_unwind() {
    if !llvm_ready() {
        return;
    }
    extern "C-unwind" fn host_boom(flag: i32) -> i32 {
        if flag != 0 {
            raise_host_error(anyhow::anyhow!("host_exit_unwind"));
        }
        77
    }

    let wat = r#"
    (module
      (import "env" "host_boom" (func $host_boom (param i32) (result i32)))
      (tag $t0 (param i32))
      (tag $t1 (param i32))
      (global $cleanup_hits (mut i32) (i32.const 0))

      (func $thrower (param $which i32) (param $val i32)
        (if (i32.eqz (local.get $which))
          (then (throw $t0 (local.get $val)))
          (else (throw $t1 (local.get $val)))))

      ;; Emscripten-style C++ destructor: catch_all_ref, run cleanup, rethrow with throw_ref!
      (func $mid_with_destructor (param $which i32) (param $val i32)
        (local $exn exnref)
        (block $cleanup (result exnref)
          (try_table (catch_all_ref $cleanup)
            (call $thrower (local.get $which) (local.get $val)))
          (return))
        (local.set $exn)
        (global.set $cleanup_hits (i32.add (global.get $cleanup_hits) (i32.const 1)))
        (throw_ref (local.get $exn)))

      (func (export "catch_tags") (param $which i32) (param $val i32) (result i32)
        (local $payload i32)
        (global.set $cleanup_hits (i32.const 0))
        (block $got_t1 (result i32)
          (block $got_t0 (result i32)
            (try_table (catch $t0 $got_t0) (catch $t1 $got_t1)
              (call $mid_with_destructor (local.get $which) (local.get $val)))
            (return (i32.const -1)))
          ;; caught $t0: payload is on stack
          (local.set $payload)
          (return (i32.add (i32.mul (global.get $cleanup_hits) (i32.const 1000)) (local.get $payload))))
        ;; caught $t1: payload is on stack
        (local.set $payload)
        (i32.add (i32.mul (global.get $cleanup_hits) (i32.const 2000)) (local.get $payload)))

      (func (export "uncaught") (result i32)
        (throw $t0 (i32.const 999)))

      ;; Host error MUST NOT be caught by Wasm catch_all!
      (func (export "host_error_bypasses_catch_all") (param $flag i32) (result i32)
        (block $caught
          (try_table (catch_all $caught)
            (return (call $host_boom (local.get $flag))))
          (unreachable))
        (i32.const -999))
    )"#;

    let (loaded, so) = compile_wat(wat, "dwarf_eh", true, vec![host_boom as *const c_void]);

    let f_catch: unsafe extern "C-unwind" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("catch_tags").unwrap()) };
    assert_eq!(catch_wasm(|| unsafe { f_catch(0, 42) }).unwrap(), 1042);
    assert_eq!(catch_wasm(|| unsafe { f_catch(1, 55) }).unwrap(), 2055);

    let f_uncaught: unsafe extern "C-unwind" fn() -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("uncaught").unwrap()) };
    let err = catch_wasm(|| unsafe { f_uncaught() }).unwrap_err();
    assert!(
        err.to_string().contains("uncaught wasm exception"),
        "got: {err}"
    );

    let f_host: unsafe extern "C-unwind" fn(i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("host_error_bypasses_catch_all").unwrap()) };
    assert_eq!(catch_wasm(|| unsafe { f_host(0) }).unwrap(), 77);
    let herr = catch_wasm(|| unsafe { f_host(1) }).unwrap_err();
    assert!(herr.to_string().contains("host_exit_unwind"), "got: {herr}");

    drop(loaded);
    let _ = std::fs::remove_file(so);
}

#[test]
fn diff_call_indirect_and_traps() {
    if !llvm_ready() {
        return;
    }
    let wat = r#"
    (module
      (type $t_ii (func (param i32) (result i32)))
      (type $t_v (func))
      (table 4 funcref)
      (elem (i32.const 1) $inc $dbl)
      (func $inc (type $t_ii) (i32.add (local.get 0) (i32.const 1)))
      (func $dbl (type $t_ii) (i32.mul (local.get 0) (i32.const 2)))

      (func (export "dispatch") (param $idx i32) (param $x i32) (result i32)
        (call_indirect (type $t_ii) (local.get $x) (local.get $idx)))

      (func (export "bad_sig") (param $idx i32)
        (call_indirect (type $t_v) (local.get $idx)))

      (func (export "div_s") (param $a i32) (param $b i32) (result i32)
        (i32.div_s (local.get $a) (local.get $b)))
    )"#;

    let (loaded, so) = compile_wat(wat, "indirect_traps", true, vec![]);
    assert!(loaded.table_entry(0).is_none());
    assert!(loaded.table_entry(4).is_none());
    let (inc, sig) = loaded.table_entry_sig(1).unwrap();
    assert_eq!(sig.params, [charon_llvm::WValType::I32]);
    assert_eq!(sig.results, [charon_llvm::WValType::I32]);
    let inc: unsafe extern "C-unwind" fn(i32) -> i32 = unsafe { std::mem::transmute(inc) };
    assert_eq!(unsafe { inc(41) }, 42);
    let f_disp: unsafe extern "C-unwind" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("dispatch").unwrap()) };
    let f_bad: unsafe extern "C-unwind" fn(i32) =
        unsafe { std::mem::transmute(loaded.export_ptr("bad_sig").unwrap()) };
    let f_div: unsafe extern "C-unwind" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("div_s").unwrap()) };

    assert_eq!(catch_wasm(|| unsafe { f_disp(1, 10) }).unwrap(), 11);
    assert_eq!(catch_wasm(|| unsafe { f_disp(2, 10) }).unwrap(), 20);
    assert!(catch_wasm(|| unsafe { f_disp(0, 10) }).is_err()); // null slot
    assert!(catch_wasm(|| unsafe { f_disp(9, 10) }).is_err()); // OOB slot
    assert!(catch_wasm(|| unsafe { f_bad(1) }).is_err()); // signature mismatch
    assert!(catch_wasm(|| unsafe { f_div(10, 0) }).is_err()); // div by zero
    assert!(catch_wasm(|| unsafe { f_div(i32::MIN, -1) }).is_err()); // int overflow

    drop(loaded);
    let _ = std::fs::remove_file(so);
}

#[test]
fn diff_atomics_and_futex_wait_notify() {
    if !llvm_ready() {
        return;
    }
    let wat = r#"
    (module
      (memory 1 1 shared)
      (func (export "rmw") (param $addr i32) (param $v i32) (result i32)
        (i32.atomic.rmw.add (local.get $addr) (local.get $v)))
      (func (export "wait") (param $addr i32) (param $exp i32) (param $ns i64) (result i32)
        (memory.atomic.wait32 (local.get $addr) (local.get $exp) (local.get $ns)))
      (func (export "notify") (param $addr i32) (param $n i32) (result i32)
        (memory.atomic.notify (local.get $addr) (local.get $n)))
    )"#;

    let (loaded, so) = compile_wat(wat, "atomics_futex", true, vec![]);
    let loaded = Arc::new(loaded);

    let f_rmw: unsafe extern "C" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("rmw").unwrap()) };
    assert_eq!(unsafe { f_rmw(0, 5) }, 0);
    assert_eq!(unsafe { f_rmw(0, 7) }, 5);

    // Mismatch returns 1 immediately
    let f_wait: unsafe extern "C" fn(i32, i32, i64) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("wait").unwrap()) };
    assert_eq!(unsafe { f_wait(0, 999, -1) }, 1);

    // Timeout returns 2
    assert_eq!(unsafe { f_wait(0, 12, 1_000_000) }, 2);

    // Cross-thread wait + notify
    let l2 = Arc::clone(&loaded);
    let t = std::thread::spawn(move || {
        l2.init_thread().unwrap();
        let f_w: unsafe extern "C" fn(i32, i32, i64) -> i32 =
            unsafe { std::mem::transmute(l2.export_ptr("wait").unwrap()) };
        unsafe { f_w(64, 0, -1) }
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    let f_notify: unsafe extern "C" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("notify").unwrap()) };
    let woken = unsafe { f_notify(64, 1) };
    assert_eq!(woken, 1);
    assert_eq!(t.join().unwrap(), 0);

    drop(loaded);
    let _ = std::fs::remove_file(so);
}

#[test]
fn diff_musl_memcmp_lowering() {
    if !llvm_ready() {
        return;
    }
    // Exact canonical musl/Emscripten `memcmp` WAT (produces the exact 129-byte body recognized
    // by `is_musl_memcmp` and lowered to native `libc::memcmp`).
    let wat = r#"
    (module
      (memory (export "memory") 1)
      (func $memcmp (export "memcmp") (param i32 i32 i32) (result i32)
        (local i32 i32)
        (block $ret0
          (block $bytes
            (if (i32.ge_u (local.get 2) (i32.const 4))
              (then
                (br_if $bytes (i32.and (i32.or (local.get 0) (local.get 1)) (i32.const 3)))
                (loop $words
                  (br_if $bytes
                    (i32.ne (i32.load (local.get 0)) (i32.load (local.get 1))))
                  (local.set 1 (i32.add (local.get 1) (i32.const 4)))
                  (local.set 0 (i32.add (local.get 0) (i32.const 4)))
                  (br_if $words
                    (i32.gt_u (local.tee 2 (i32.sub (local.get 2) (i32.const 4))) (i32.const 3)))
                )
              )
            )
            (br_if $ret0 (i32.eqz (local.get 2)))
          )
          (loop $byte_loop
            (if
              (i32.eq
                (local.tee 3 (i32.load8_u (local.get 0)))
                (local.tee 4 (i32.load8_u (local.get 1))))
              (then
                (local.set 1 (i32.add (local.get 1) (i32.const 1)))
                (local.set 0 (i32.add (local.get 0) (i32.const 1)))
                (br_if $byte_loop (local.tee 2 (i32.sub (local.get 2) (i32.const 1))))
                (br $ret0)
              )
            )
          )
          (return (i32.sub (local.get 3) (local.get 4)))
        )
        (i32.const 0)
      )
      (func (export "cmp512_eq") (param i32 i32) (result i32)
        (i32.eqz (call $memcmp (local.get 0) (local.get 1) (i32.const 512)))
      )
    )
    "#;
    let wasm = wat::parse_str(wat).expect("wat");
    let parsed = ParsedModule::parse(wasm.clone()).expect("parse");
    let so = std::env::temp_dir().join("charon_diff_memcmp.so");
    let cfg = CompileConfig {
        opt_all: true,
        fast_math_f32: false,
        verify_ir: true,
        workers: 1,
        ..CompileConfig::default()
    };
    compile_module_to_so(&parsed, &so, &cfg).expect("compile");
    let mem = LinearMemory::new(1).expect("mem");
    let loaded = LoadedModule::load(&so, &parsed, mem, vec![]).expect("load");
    loaded.init_thread().expect("init_thread");

    let wt_engine = wasmtime::Engine::default();
    let wt_mod = wasmtime::Module::new(&wt_engine, &wasm).expect("wt_mod");
    let mut wt_store = wasmtime::Store::new(&wt_engine, ());
    let wt_inst = wasmtime::Instance::new(&mut wt_store, &wt_mod, &[]).expect("wt_inst");
    let wt_mem = wt_inst.get_memory(&mut wt_store, "memory").unwrap();
    let wt_memcmp = wt_inst
        .get_typed_func::<(i32, i32, i32), i32>(&mut wt_store, "memcmp")
        .unwrap();
    let wt_cmp512 = wt_inst
        .get_typed_func::<(i32, i32), i32>(&mut wt_store, "cmp512_eq")
        .unwrap();

    // Populate identical 512-byte pattern at 0x1000 and 0x2000 in both memories.
    let mut pat = vec![0u8; 512];
    for (i, b) in pat.iter_mut().enumerate() {
        *b = ((i * 73 + 19) & 0xff) as u8;
    }
    let write_both = |off: usize, bytes: &[u8], wt_s: &mut wasmtime::Store<()>| {
        wt_mem.write(wt_s, off, bytes).unwrap();
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                loaded.memory().base_ptr().add(off),
                bytes.len(),
            );
        }
    };
    write_both(0x1000, &pat, &mut wt_store);
    write_both(0x2000, &pat, &mut wt_store);

    let f_memcmp: unsafe extern "C" fn(i32, i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("memcmp").unwrap()) };
    let f_cmp512: unsafe extern "C" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("cmp512_eq").unwrap()) };

    // Equal 512-byte blocks, zero-length, unaligned slices
    for (a, b, n) in [
        (0x1000, 0x2000, 512),
        (0x1001, 0x2001, 511),
        (0x1000, 0x2000, 0),
        (0x1003, 0x2003, 17),
    ] {
        let wt_r = wt_memcmp.call(&mut wt_store, (a, b, n)).unwrap();
        let ll_r = unsafe { f_memcmp(a, b, n) };
        assert_eq!(wt_r.signum(), ll_r.signum(), "memcmp({a:#x}, {b:#x}, {n})");
    }
    assert_eq!(
        wt_cmp512.call(&mut wt_store, (0x1000, 0x2000)).unwrap(),
        unsafe { f_cmp512(0x1000, 0x2000) }
    );

    // Differ at last byte, middle byte, and first byte (both < and >)
    for (idx, delta) in [(511usize, 1u8), (257, 250), (0, 1)] {
        let mut pat2 = pat.clone();
        pat2[idx] = pat2[idx].wrapping_add(delta);
        write_both(0x2000, &pat2, &mut wt_store);
        let wt_r = wt_memcmp
            .call(&mut wt_store, (0x1000, 0x2000, 512))
            .unwrap();
        let ll_r = unsafe { f_memcmp(0x1000, 0x2000, 512) };
        assert_eq!(wt_r.signum(), ll_r.signum(), "diff at idx={idx}");
        assert_eq!(
            wt_cmp512.call(&mut wt_store, (0x1000, 0x2000)).unwrap(),
            unsafe { f_cmp512(0x1000, 0x2000) }
        );
    }

    drop(loaded);
    let _ = std::fs::remove_file(so);
}

#[test]
fn diff_large_br_table_indirectbr() {
    if !llvm_ready() {
        return;
    }
    // 28-opcode VM dispatch loop exercising the `indirectbr` lowering (>= 24 entries, >= 16 unique)
    // including out-of-range and negative i32 indices clamping to the default target.
    let mut blocks_open = String::new();
    let mut blocks_close = String::new();
    let mut table_targets = String::new();
    for i in 0..28 {
        blocks_open.push_str(&format!("(block $op{i} "));
        table_targets.push_str(&format!("$op{i} "));
        blocks_close.push_str(&format!(
            ") (local.set $acc (i32.add (i32.mul (local.get $acc) (i32.const 31)) (i32.const {}))) (br $next)\n",
            i * 7 + 3
        ));
    }
    let wat = format!(
        r#"(module
            (memory (export "memory") 1)
            (func (export "vm") (param $ptr i32) (param $len i32) (result i32)
                (local $acc i32)
                (local $i i32)
                (local $op i32)
                (loop $loop
                    (if (i32.ge_u (local.get $i) (local.get $len))
                        (then (return (local.get $acc)))
                    )
                    (local.set $op (i32.load (i32.add (local.get $ptr) (i32.shl (local.get $i) (i32.const 2)))))
                    (local.set $i (i32.add (local.get $i) (i32.const 1)))
                    (block $next
                        (block $def
                            {blocks_open}
                            (br_table {table_targets} $def (local.get $op))
                            {blocks_close}
                        )
                        ;; default case: out-of-range opcode
                        (local.set $acc (i32.xor (local.get $acc) (i32.const 0x5a5a5a5a)))
                    )
                    (br $loop)
                )
                (local.get $acc)
            )
        )"#
    );
    let wasm = wat::parse_str(&wat).expect("parse wat");
    let parsed = ParsedModule::parse(wasm.clone()).expect("parse");
    let so = std::env::temp_dir().join(format!(
        "charon_diff_br_table_indirectbr_{}.so",
        std::process::id()
    ));
    let cfg = CompileConfig {
        opt_all: true,
        fast_math_f32: false,
        verify_ir: true,
        workers: 1,
        ..CompileConfig::default()
    };
    compile_module_to_so(&parsed, &so, &cfg).expect("compile");
    let mem = LinearMemory::new(1).expect("mem");
    let loaded = LoadedModule::load(&so, &parsed, mem, vec![]).expect("load");
    loaded.init_thread().expect("init_thread");

    let wt_engine = wasmtime::Engine::default();
    let wt_mod = wasmtime::Module::new(&wt_engine, &wasm).expect("wt_mod");
    let mut wt_store = wasmtime::Store::new(&wt_engine, ());
    let wt_inst = wasmtime::Instance::new(&mut wt_store, &wt_mod, &[]).expect("wt_inst");
    let wt_mem = wt_inst.get_memory(&mut wt_store, "memory").unwrap();
    let wt_vm = wt_inst
        .get_typed_func::<(i32, i32), i32>(&mut wt_store, "vm")
        .unwrap();

    let f_vm: unsafe extern "C" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(loaded.export_ptr("vm").unwrap()) };

    let ops: Vec<i32> = (0..36)
        .chain([-1, -100, 28, 29, 1000, i32::MIN, i32::MAX, 0, 27, 13, 5])
        .collect();
    for (idx, &op) in ops.iter().enumerate() {
        let off = 0x100 + idx * 4;
        let b = op.to_le_bytes();
        wt_mem.write(&mut wt_store, off, &b).unwrap();
        unsafe {
            std::ptr::copy_nonoverlapping(b.as_ptr(), loaded.memory().base_ptr().add(off), 4);
        }
    }
    let wt_r = wt_vm
        .call(&mut wt_store, (0x100, ops.len() as i32))
        .unwrap();
    let ll_r = unsafe { f_vm(0x100, ops.len() as i32) };
    assert_eq!(wt_r, ll_r, "indirectbr br_table mismatch");

    drop(loaded);
    let _ = std::fs::remove_file(so);
}

#[test]
fn loop_calls_respect_nested_blocks_and_imports() {
    let wasm = wat::parse_str(
        r#"(module
        (import "env" "host" (func $host))
        (func $helper)
        (func
            call $helper
            loop
                call $host
                block call $helper end
                loop call $helper end
                call $helper
            end
            call $helper))"#,
    )
    .unwrap();
    let module = ParsedModule::parse(wasm).unwrap();
    let stats = module.scan_module_stats().unwrap();
    assert_eq!(stats[0].loop_call_sites, 3);
    assert_eq!(stats[1].loop_call_sites, 0);
    assert_eq!(stats[1].loop_count, 2);
}

#[test]
fn opcode_profile_ignores_relocations_and_distinguishes_simd_operations() {
    // The constants use different LEB lengths. The two SIMD instructions
    // have the same prefix but different subopcodes.
    let wasm = wat::parse_str(
        r"(module
        (func (result i32) i32.const 1)
        (func (result i32) i32.const 1234567)
        (func (param v128 v128) (result v128) local.get 0 local.get 1 i32x4.add)
        (func (param v128 v128) (result v128) local.get 0 local.get 1 i32x4.sub))",
    )
    .unwrap();
    let module = ParsedModule::parse(wasm).unwrap();
    let stats = module.scan_module_stats().unwrap();
    assert_eq!(stats[0].opcode_hash, stats[1].opcode_hash);
    assert_ne!(stats[2].opcode_hash, stats[3].opcode_hash);
}

#[test]
fn opcode_profile_is_advisory_and_respects_the_hot_budget() {
    use charon_llvm::compiler::select_hot_funcs;
    use charon_llvm::wasm_mod::FuncStats;
    let hashes: Vec<_> = include_str!("../src/hot-opcodes.txt")
        .split_whitespace()
        .map(|h| u64::from_str_radix(h, 16).unwrap())
        .collect();
    assert_eq!(
        hashes
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        hashes.len()
    );
    let stats = [
        FuncStats {
            op_count: 100,
            simd_ops: 90,
            ..FuncStats::default()
        },
        FuncStats {
            op_count: 50,
            opcode_hash: hashes[1],
            ..FuncStats::default()
        },
        FuncStats {
            op_count: 100_001,
            opcode_hash: hashes[0],
            ..FuncStats::default()
        },
    ];
    let mut config = CompileConfig {
        max_hot_funcs: 1,
        ..CompileConfig::default()
    };
    assert_eq!(select_hot_funcs(&stats, &config), [1].into());
    config.max_hot_funcs = 2;
    assert_eq!(select_hot_funcs(&stats, &config), [0, 1].into());
    config.hot_funcs = Some([0].into());
    assert_eq!(select_hot_funcs(&stats, &config), [0].into());
}
