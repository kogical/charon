# Testing

Verified: 2026-12-11 · Covers: `crates/charon-llvm/tests`, `crates/charon-abi/tests`, `scripts/ts/src/engine/smoke.ts`, `scripts/just/rust.just`

Which kinds of tests charon has, where each lives, and when to write which.

## Kinds

| Kind | Where | Runs in |
|---|---|---|
| Unit tests | `#[cfg(test)] mod tests` beside the code; `*.test.ts` beside each script | `just test`, CI |
| Property tests ([proptest](https://docs.rs/proptest)) | the same test modules, inside `proptest::proptest!` | `just test`, CI |
| Model-based tests | `text_input.rs` (a naive editor) and `fiber.rs` (the glue's fiber table) | `just test`, CI |
| Differential tests | `crates/charon-llvm/tests/differential.rs`: hand-written wasm on both backends | `just test`, CI (needs LLVM) |
| Differential fuzzing | `crates/charon-llvm/tests/fuzz.rs`: random scalar wasm, LLVM `-O0`/`-O3` vs Wasmtime | `just test`, CI (needs LLVM) |
| Integration tests | `crates/charon-abi/tests/cli.rs`: the binary as the `abi-watch` workflow runs it | `just test`, CI |
| End-to-end smoke | `just smoke`: instantiate the engine, then join Styx headless until it renders a scene | by hand only |

## Which to write

- A pure function with a rule that holds for every input (parsers, maths, clamping, formatting round trips): a property test. State the rule, not examples. Unit tests are for the one case a regression came from.
- Something stateful driven by a sequence of events: a model-based test. Generate random action sequences, apply them to the real code and to a model too simple to be wrong, and compare after each step.
- A compiler change in `charon-llvm`: the differential tests plus the fuzzer, then a parity check (see [guardrails](../perf/guardrails.md)).
- Anything that needs a login, a GPU, Roblox servers or a window stays out of CI. Extend `just smoke` instead, and keep it to "does it boot and draw".

## Property tests

- A failing case is shrunk to a minimal input and printed. proptest saves it under `proptest-regressions/` next to the crate; commit that file so the case is replayed on every run.
- `PROPTEST_CASES` sets the case count (default 256; the fuzzer defaults to 24, since each case compiles three times).
- `just test-soak [cases]` runs everything in release with many more cases (2000 by default). Use it after touching a parser, the compiler or the fibers.

## The LLVM fuzzer

- `fuzz.rs` reads a list of random numbers (a choice tape) and decodes it into six functions over `i32`/`i64`/`f32`/`f64`: arithmetic, bit ops, comparisons, conversions (trapping and saturating), `select` and `if`.
- Results must match bit for bit, and so must which calls trap. Float results are canonicalised, so all NaNs compare equal.
- It compiles with `contract_f32: false`. The shipped config allows FMA contraction, which is not bit-exact; see [guardrails](../perf/guardrails.md).
- No `copysign` and no float-to-int `reinterpret`: both expose a NaN's sign or payload, which wasm leaves nondeterministic.
- On failure it prints the shrunk WAT module and the failing arguments; paste the module into a `differential.rs` test to keep it.

## Concurrency

- The fiber model test (`fiber::tests::random_handoffs_match_the_glue_model`) runs random transfer and destroy scripts across four real OS-thread fibers (the Wasmtime backend's). Only one fiber runs at a time, so each script's outcome is deterministic and checked against the glue's model.
- Nothing yet explores real thread interleavings. The next step is [loom](https://docs.rs/loom) on the lock-free `Slot` in `fiber.rs` and the futex waiter protocol in `crates/charon-llvm/src/runtime.rs`.
- Ruled out (2026-12-11): [tear](https://github.com/anomalyco/tear). Its scheduler only reorders code that yields to it, so it can't reach OS threads or inline wasm atomics, and it is git-only. Its property tests add nothing over proptest.

## Removed on purpose

Tests that only restated a constant table (flag counts, `FromStr` of two names) or that needed a stale local file were deleted. A test should be able to fail for a reason someone cares about.
