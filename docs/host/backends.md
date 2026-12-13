# Execution backends

Verified: 2026-12-11 · Covers: `crates/charon-llvm/src`, `crates/charon-host/src/backend.rs`, `crates/charon-host/src/module.rs`, `crates/charon-host/src/lib.rs`

How `WebClient.wasm` becomes machine code: the LLVM AOT backend (default) and the Wasmtime fallback.

## Choosing

`charon-player run --backend llvm|wasmtime` (the app has a Settings → Engine switch). `charon_host::effective_backend` falls back to Wasmtime when LLVM can't run here: not x86-64 Linux, no libLLVM ≥ 20, or no `ld.lld`. `charon-player llvm-check` says why. The app shows `app/llvm_notice.rs` when that happens. Flatpak always runs Wasmtime (no host libLLVM in the sandbox).

Both backends share all host code through `crates/charon-host/src/backend.rs` (`HostCx`, `HostStore`, typed export handles), so imports are written once.

## LLVM (`crates/charon-llvm`)

- `translate.rs` turns wasm bytecode into LLVM IR; `simd.rs` covers SIMD; `eh.rs` maps wasm exceptions (`try_table`/`throw_ref`) onto zero-cost DWARF unwinding.
- `compiler.rs` compiles in parallel chunks (hot functions at `-O3 -mcpu=native`, the rest cheaply) and links a `.so` with `ld.lld`. The worker limit follows available memory. Large hot chunks start first, but the linker keeps the original chunk order.
- `llvm_sys.rs` `dlopen`s libLLVM at run time, so nothing needs LLVM to build. `CHARON_LIBLLVM=<path>` picks a specific library.
- `runtime.rs` is the native runtime: guard-paged linear memory, futex atomics, traps. Indirect calls index a packed pointer array. Checked calls and host lookups also read a separate signature array.
- `hugetext.rs` remaps the loaded `.so`'s hot code onto 2 MiB pages to cut iTLB misses.
- Cache: `<cache>/compiled/<version>-llvm-<key>.so`. `cache_key()` hashes the crate's sources, LLVM version, CPU and settings, so a compiler, LLVM, CPU or settings change never loads a stale `.so` (the wasm itself is keyed by its version string); older ones for the same build are deleted.
- The default selector prioritizes known opcode sequences, then ranks unfamiliar functions by computation density, dispatch loops and calls from loops. Development knobs (read in `charon-host/src/lib.rs`): `CHARON_LLVM_PROFILE_OUT` writes a sampled profile (`profile.rs`), `CHARON_LLVM_HOT_PROFILE` / `CHARON_LLVM_HOT` use one, `CHARON_LLVM_WORKERS`, `CHARON_LLVM_CONTRACT=0`.
- Tests: `cargo test -p charon-llvm --test differential` runs small wasm modules on both backends and compares; `--test fuzz` does the same with random scalar code (see [testing](../dev/testing.md)). Both skip without LLVM unless `CHARON_REQUIRE_LLVM=1` (as in CI).

Float rules (see [perf guardrails](../perf/guardrails.md)): FMA contraction is allowed; other fast-math flags are not.

### Cross-build profile

`src/hot-opcodes.txt` ranks function bodies by sampled CPU time. Each key hashes only the Wasm opcode stream, including subopcodes. Addresses, constants, call targets and function indices are excluded. A match only changes optimization priority. An explicit hot profile takes precedence.

To refresh the list, join the `hot-features` example’s CSV to each sampled profile by defined-function index within the same build. Divide each sample count by the profile’s total Wasm samples and sum those shares by opcode hash across workloads. Keep bodies with 12 to 100,000 operations and a unique match in both the sampled build and a second build. Write the top 1,024 hashes in descending score order, breaking ties by ascending hash.

## Wasmtime (Cranelift)

- `crates/charon-host/src/module.rs` builds the engine config and patches the binary to export every wasm global (`__charon_global_<n>`), which the host and fibers need.
- Cache: `<cache>/compiled/<version>-<hash>.cwasm`. Compiles much faster than LLVM, runs slower. `--wasm-profiler perfmap|jitdump` exposes JIT code to perf and samply.
- Shared memory needs Wasmtime's threads support; the pooling allocator can't be used.

`charon-player compat-hash --backend <b>` prints the cache-file suffix the app uses to decide whether a build is ready.
