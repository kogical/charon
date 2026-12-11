//! Dump per-function features of a Wasm module for tuning the static `-O3` selector offline.
//!
//! `cargo run --release -p charon-llvm --example hot-features -- WebClient.wasm > features.csv`
//!
//! One CSV row per defined function: the [`FuncStats`](charon_llvm::wasm_mod::FuncStats) the
//! selector uses today, extra candidate features (memory traffic, loop nesting, calls and
//! call-graph fan-in), and `sel`, whether today's selector puts it in `.text.hot`. Score a
//! selector by how much of a measured `CHARON_LLVM_PROFILE_OUT` profile its picks cover.

// A CSV dump tool: printing is its output, and the opcode lists read best unqualified.
#![allow(clippy::print_stdout, clippy::enum_glob_use)]

use std::collections::HashSet;

use anyhow::{Context as _, Result};
use charon_llvm::{CompileConfig, ParsedModule, compiler::select_hot_funcs};
use rayon::prelude::*;
use wasmparser::Operator;

#[derive(Default, Clone)]
struct Extra {
    loads: u32,
    stores: u32,
    loads_in_loop: u32,
    max_loop_depth: u32,
    calls: u32,
    calls_in_loop: u32,
    call_indirect: u32,
    import_calls: u32,
    /// Direct callees (defined-function indices), with whether the call site is inside a loop.
    callees: Vec<(usize, bool)>,
}

fn is_load(op: &Operator<'_>) -> bool {
    use Operator::*;
    matches!(
        op,
        I32Load { .. }
            | I64Load { .. }
            | F32Load { .. }
            | F64Load { .. }
            | I32Load8S { .. }
            | I32Load8U { .. }
            | I32Load16S { .. }
            | I32Load16U { .. }
            | I64Load8S { .. }
            | I64Load8U { .. }
            | I64Load16S { .. }
            | I64Load16U { .. }
            | I64Load32S { .. }
            | I64Load32U { .. }
            | V128Load { .. }
            | V128Load8x8S { .. }
            | V128Load8x8U { .. }
            | V128Load16x4S { .. }
            | V128Load16x4U { .. }
            | V128Load32x2S { .. }
            | V128Load32x2U { .. }
            | V128Load8Splat { .. }
            | V128Load16Splat { .. }
            | V128Load32Splat { .. }
            | V128Load64Splat { .. }
            | V128Load32Zero { .. }
            | V128Load64Zero { .. }
    )
}

fn is_store(op: &Operator<'_>) -> bool {
    use Operator::*;
    matches!(
        op,
        I32Store { .. }
            | I64Store { .. }
            | F32Store { .. }
            | F64Store { .. }
            | I32Store8 { .. }
            | I32Store16 { .. }
            | I64Store8 { .. }
            | I64Store16 { .. }
            | I64Store32 { .. }
            | V128Store { .. }
    )
}

fn scan_extra(m: &ParsedModule, def_idx: usize) -> Result<Extra> {
    let num_imports = m.num_imports();
    let body = m.body(def_idx)?;
    let mut reader = body.get_operators_reader()?;
    let mut e = Extra::default();
    // Control stack: true for a `loop` frame.
    let mut frames: Vec<bool> = Vec::new();
    let mut loop_depth = 0u32;
    while !reader.eof() {
        let op = reader.read()?;
        let in_loop = loop_depth > 0;
        match &op {
            Operator::Loop { .. } => {
                frames.push(true);
                loop_depth += 1;
                e.max_loop_depth = e.max_loop_depth.max(loop_depth);
            }
            Operator::Block { .. } | Operator::If { .. } | Operator::TryTable { .. } => {
                frames.push(false);
            }
            Operator::End => {
                if frames.pop() == Some(true) {
                    loop_depth -= 1;
                }
            }
            Operator::Call { function_index } => {
                let f = *function_index as usize;
                if f < num_imports {
                    e.import_calls += 1;
                } else {
                    e.calls += 1;
                    if in_loop {
                        e.calls_in_loop += 1;
                    }
                    e.callees.push((f - num_imports, in_loop));
                }
            }
            Operator::CallIndirect { .. } => e.call_indirect += 1,
            op if is_load(op) => {
                e.loads += 1;
                if in_loop {
                    e.loads_in_loop += 1;
                }
            }
            op if is_store(op) => e.stores += 1,
            _ => {}
        }
    }
    Ok(e)
}

fn main() -> Result<()> {
    let path = std::env::args()
        .nth(1)
        .context("usage: hot-features WebClient.wasm")?;
    let max_hot: usize = std::env::var("CHARON_LLVM_HOT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4_000);
    let m = ParsedModule::parse(std::fs::read(&path).with_context(|| format!("reading {path}"))?)?;
    let n = m.num_defined();
    let stats = (0..n)
        .into_par_iter()
        .map(|i| m.scan_func_stats(i))
        .collect::<Result<Vec<_>>>()?;
    let extra = (0..n)
        .into_par_iter()
        .map(|i| scan_extra(&m, i))
        .collect::<Result<Vec<_>>>()?;
    let config = CompileConfig {
        max_hot_funcs: max_hot,
        ..CompileConfig::default()
    };
    let selected: HashSet<usize> = select_hot_funcs(&stats, &config);

    // Call-graph fan-in: distinct callers, and call sites inside a caller's loop.
    let mut callers: Vec<HashSet<usize>> = vec![HashSet::new(); n];
    let mut sites_in_loop = vec![0u32; n];
    for (caller, e) in extra.iter().enumerate() {
        for &(callee, in_loop) in &e.callees {
            if callee < n {
                callers[callee].insert(caller);
                if in_loop {
                    sites_in_loop[callee] += 1;
                }
            }
        }
    }

    println!(
        "def,op,simd,fp,loops,brt,eh,loads,stores,loads_in_loop,max_depth,calls,calls_in_loop,call_ind,import_calls,in_deg,in_loop_sites,sel"
    );
    for i in 0..n {
        let (s, e) = (&stats[i], &extra[i]);
        println!(
            "{i},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            s.op_count,
            s.simd_ops,
            s.fp_ops,
            s.loop_count,
            s.max_br_table,
            u8::from(s.has_eh),
            e.loads,
            e.stores,
            e.loads_in_loop,
            e.max_loop_depth,
            e.calls,
            e.calls_in_loop,
            e.call_indirect,
            e.import_calls,
            callers[i].len(),
            sites_in_loop[i],
            u8::from(selected.contains(&i)),
        );
    }
    Ok(())
}
