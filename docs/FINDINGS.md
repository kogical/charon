# Runtime Performance Findings (`perf/improve-runtime-performance`)

Working notes and verified benchmark/profiling findings for the direct LLVM-23 AOT backend (`crates/charon-llvm`) and native host optimizations (`crates/charon-host`). Every optimization described here is **version-independent** (no hardcoded `WebClient.wasm` function IDs in shipped code).

---

## 1. Verified Styx Benchmark Summary (100% Workload Parity)

Hardware / settings: Ryzen 7 7700, RTX 5060 Ti, `1920x1080`, `--present-mode immediate`, `--mute`, `QualityLevel10`, Styx place `88977160148247`, `warmup_s=3, measure_s=12` (uncapped, `--max-fps 240`), `version-aef21dbbee1e453e`.

| Client / Build | `town` FPS (1% low) | `geometry 200k` FPS (1% low) | `effects` FPS (1% low) | `physics 2k` FPS (1% low) | Styx Score | Workload Parity vs Wasmtime |
|---|---:|---:|---:|---:|---:|:---:|
| **Charon Wasmtime** (baseline) | 59.79 | 68.58 | 51.07 | 37.56 | **53.02** | 100% (reference) |
| **Charon LLVM `bisect-o1`** (0 `-O3`, all `WarmO1`, strict IEEE) | 106.57 (76.42) | — | — | **80.05** (56.54) | — | 100% exact |
| **Charon LLVM `v5-strict`** (`-O3` hot, strict IEEE, `memcmp`, interleaved table, fast timers) | **123.04** (75.99) | **115.50** (60.67) | **100.12** (84.84) *(126.97 solo!)* | **78.24** (59.48) | **102.72** (**1.94×**) | **100% exact** |
| **Charon LLVM `v6`** (`contract_f32` FMA3 + `nuw/nsw/inbounds` + CPU-staged `UploadRing` on `wgpu-submit`) | **124.34** (77.40) | 114.52 (61.96) | 90.98 (77.66) | 75.14 (51.05) | ~99.2 | **100% exact** |
| **Charon LLVM `v6.1`** (`v6.so` + persistently-mapped coalescing `UploadRing` on render thread) | 118.36 (73.69) | 112.21 (59.26) *(`render_cpu 10.45 ms`!)* | 99.54 (82.74) | 74.13 (47.27) | ~99.6 | **100% exact** |
| **Charon LLVM `v7`** (`indirectbr` threaded `br_table` [371 indirect jmps in Luau VM], `contract_f32`, lean `24k` inlining, `v6.1` `UploadRing`) | 116.49 (63.36) *(`max 32.1 ms`)* | 111.73 (59.11) | **100.89** (84.62) *(`p50 9.856 ms`, `ren 6.46`)* | 73.84 (38.73) *(`phys 11.31 ms`!, `max 34.6 ms`)* | ~99.2 | **100% exact** |
| **Charon LLVM `v0.2.0` release** (zero profile: static hot-function heuristic, 4,000 hot, `--release`, cold compile 152 s) | 114.06 (73.66) | 115.65 (61.60) | 97.52 (86.42) | 69.17 (54.46) *(`phys 12.73 ms`)* | **97.12** (**1.83×**) | **100% exact** |
| **Sober `1.8.0`** (native reference) | 175.25 (110.89) | 130.19 (65.43) | 136.67 (106.29) | 79.83 (56.07) | **125.61** | native |

### Mandatory Workload Parity Guardrails

Never accept or report a benchmark win unless **all** scene workload counters match Wasmtime 1:1:

- **`town`**: `moving_primitives = 8,296`, `primitives = 21,138`, `instances = 79,729`, `triangles ≈ 76.5k–80.5k`
- **`geometry 200k`**: `primitives = 202,460`, `instances = 249,643`, `triangles ≈ 3.95M`
- **`effects`**: `primitives = 3,156`, `instances = 53,972`, `triangles ≈ 113.5k`
- **`physics 2k`**: `moving_primitives ≈ 2,009–2,016`, `primitives ≈ 4,411–4,417`, `instances ≈ 50,853–50,859`, `triangles ≈ 204k–211k`

### Engine Breakdown (`v5-strict` vs Sober)

- **`physics 2k`**: Charon already **beats/ties native Sober** on `physics_step_ms` (`11.56` vs `11.72 ms`), 1% low (`59.48` vs `56.07`), `max_ms` (`17.87` vs `~20 ms`), and `heartbeat_ms` (`0.15` vs `0.17 ms`).
- **`geometry 200k`**: `v6.1` brought `render_cpu_ms` down from `12.12 ms` to **`10.45 ms`** (vs Sober's `9.68 ms`) and already beats Sober on `render_gpu_ms` (`2.39` vs `2.80 ms`) and `heartbeat_ms` (`0.13` vs `0.16 ms`).
- **`effects`**: Runs at **`126.97 FPS`** solo (`hb 1.80 ms`, `render_cpu 5.26 ms`, `gpu 0.73 ms`, `mem 485 MB` — even with `--import-timing` + `SIGPROF` enabled!), matching Sober's `heartbeat_ms 1.80 ms`, but drops to **`100.12 FPS`** (`hb 2.80 ms`, `render_cpu 7.22 ms`, `build_ms 308 vs 128 ms`, `mem 1076 MB`) when run immediately after `geometry 200k`.
- **`town`**: `render_cpu_ms 6.33` vs Sober `4.38 ms`, `physics_step_ms 3.68` vs `2.67 ms`, `heartbeat_ms 1.22` vs `1.46 ms` (Charon beats Sober on `heartbeat_ms`).

---

## 2. Critical Bugs & Root Causes Discovered

### 2.1 `fast_math_f32` (`reassoc`/`arcp`/`nsz`/`nnan`) Broke Physics & Town Parity
- **Symptom**: Earlier `llvm-v1..v4` runs appeared to hit `171–178 FPS` on `town` and `104 FPS` on `physics 2k`, but dropped ~4,970 moving primitives in `town` (`3,320` vs `8,296`) and ~612 spheres/cylinders in `physics 2k` (`53.6k` vs `204k` triangles) because physics parts exploded out of bounds and were destroyed.
- **Bisect proof**:
  1. `bisect-o1` (`CHARON_LLVM_HOT=0`, `WarmO1`, strict IEEE) restored 100% exact parity (`town mov 8,296`, `physics tris 204,504`).
  2. `v5-strict` (`-O3` ON, `fast_math_f32 = false`) kept **100% exact parity** with `-O3` enabled, isolating `fast_math_f32` as the sole culprit.
  3. `v6` (`contract_f32 = true` = **`LLVMFastMathAllowContract` ONLY** on `f32`/`f32x4` `add`/`sub`/`mul`, matching C/C++ `-ffp-contract=fast`, with zero `arcp`/`reassoc`/`nsz`/`nnan`/`afn`) emitted `vfmadd231ps` across all hot kernels (`120955`: 46, `12492`: 68, `13579`: 53, `108310`: 34, `111579`: 30, `12392`: 27, `12410`: 21) while preserving **100% exact 1:1 workload parity**.
- **Rule**: Keep `fast_math_f32 = false` permanently; only `contract_f32 = true` is safe by default.

### 2.2 Luau VM `br_table` Defeated `-tail-dup-indirect-size=100` (FIXED in worktree, ready for `v7`!)
- **Discovery**: Inspecting `v5-strict.so` disassembly of the #1 hottest function in `town` / #2 in `effects` / #8 in `geometry` (the 22,907-insn Luau bytecode interpreter, `def_idx=138064` in `version-aef21dbbee1e453e`) revealed **only 10 indirect jumps in the entire function** — **85+ opcode handlers** jumped back to a single shared `jmp *%rax` (`25bcdf5`) and **46+** jumped to `25c8360`!
- **Root cause**: `Operator::BrTable` lowered to LLVM `switch`, which SelectionDAG splits into `BB1: cmp + ja default` (conditional branch, 85 predecessors) followed by `BB2: jmp *table[idx]` (indirect branch, only 1 predecessor). LLVM's `TailDuplicator` only applies `-tail-dup-indirect-size=100` to blocks that *directly* end in an indirect branch, so it **never fired** on any Wasm `br_table`!
- **Fix (already implemented & unit-tested in worktree)**: In `crates/charon-llvm/src/translate.rs`, large multi-way `BrTable`s (`>= 24` entries, `>= 16` unique targets) in hot `-O3` non-`available_externally` functions now lower to a branchless `icmp ult` + `select` clamp into a private constant `[N+1 x ptr]` `blockaddress` table + `!invariant.load` + **`LLVMBuildIndirectBr`**. This allows `-tail-dup-indirect-size=100` to duplicate the ~5-instruction dispatch directly into every opcode handler for true threaded computed-goto ITTAGE branch prediction across any Wasm VM/interpreter.
- **Verification**:
  - `diff_large_br_table_indirectbr` added in `crates/charon-llvm/tests/differential.rs` (`verify_ir: true`, 28 opcodes + negative/out-of-range clamping) — **8/8 differential tests pass in `0.05s`**.
  - Verified in `v7.so` (`145.9s`, `1,636.8 MiB` peak RSS, `159.4 MB`): `objdump -d --disassemble=__cw_f138412` confirmed `indirect_jmps` jumped **`10 -> 371`** (`insns 22,907 -> 25,655`, +12%).
  - In `v7`, `effects` hit a new strict-parity high (**`100.89 FPS`**, `p50 9.856 ms`, `p99 10.980 ms`, `render_cpu 6.46 ms` vs `7.22 ms`), and `physics 2k` hit a new best **`physics_step_ms = 11.31 ms`** (beating Sober's `11.72 ms` by 3.5%) and `render_cpu 1.83 ms` (vs `2.05 ms`).
  - **Regression isolated to `v6.1` `UploadRing` frame spikes**: Notice that BOTH `v6.1` and `v7` (which share the persistently-mapped 4 MiB `UploadRing`) show **`29–34.6 ms` `max_ms` spikes** on `town` and `physics` (dragging `physics` 1% low `59.48 -> 38.73` and `town` `123.04 -> 116.49`), whereas `v5-strict` had clean `max_ms = 14.55 / 17.87 ms` even with slower `physics_step_ms` (`11.56`) and `render_cpu_ms` (`2.05`). Likely causes: `buf.slice(..).get_mapped_range_mut()` mapping/flushing all **4 MiB** per `unmap()`, or `take_pending(&gpu.device)` encoding copies + `enc.finish()` while holding `rt.gpu.lock()`. First test next session: A/B `v7.so` against the pre-`v6` `UploadRing` (or sub-range map / release `rt.gpu.lock()` before `enc.finish()`).

### 2.3 `UploadRing` Lock Contention Diagnosis (`v6` vs `v6.1`)
- In `v5-strict` (`town-v5-prof.log`), `wgpuQueueWriteBuffer` was called **1,567,900 times in 34s** (`1,204.5 ms` total, `0.77 µs` avg) because every call locked `wgpu-core` via `get_mapped_range_mut()`.
- Moving staging + `copy_buffer_to_buffer` encoding onto `wgpu-submit` in `v6` cut `wgpuQueueWriteBuffer` **4.7× (`1,204.5 -> 256.8 ms`)**, *but* caused **3× `wgpu-core` lock contention** on `wgpuDeviceCreateBindGroup` (`197.6 -> 604.1 ms`, `2.91 -> 8.74 µs` avg) and stalled `present_throttle`, regressing `effects` (`100 -> 91 FPS`) and `physics` (`78 -> 75 FPS`).
- Fixed in `v6.1` (`crates/charon-host/src/gpu/mod.rs`): `UploadRing` now keeps each 4 MiB chunk **persistently mapped once** (`BufferViewMut` held on `UploadChunk`), writes directly from Wasm linear memory (`mem.read_into_buffer_view_at`), coalesces contiguous destination spans, and encodes copies on the render thread before handing the finished `CommandBuffer` to `wgpu-submit`.
- Note: `v6.so` also bumped `available_externally` inlining from `[(250, 256), (80, 384)]` to `[(400, 384), (120, 512)]` (bloating hot code size, e.g. `108310` grew `375 -> 547 insns`, +46%), which slightly hurt `town`/`physics` i-cache; reverted to `[(250, 256), (80, 384)]` and `24_000` chunk ops in `crates/charon-llvm/src/compiler.rs`.

### 2.4 Other Already-Landed Improvements in Worktree
- **Native `libc::memcmp` lowering** (`crates/charon-llvm/src/translate.rs`): matches canonical musl `memcmp` bytecode, emits direct `@memcmp` tail call (LLVM lowers constant-length calls to `bcmp`/AVX-512 and dynamic calls to glibc `__memcmp_evex_movbe`). Tested via `diff_musl_memcmp_lowering`.
- **Interleaved single-cache-line indirect call table** (`__cw_table: [tlen x { ptr, i64 }]`) + `!invariant.load` + `constant` runtime globals + `cold noreturn` trap/throw helpers.
- **`nuw`/`nsw`/`inbounds`** on Wasm 32-bit linear memory address GEPs (mathematically exact inside the 8 GiB `PROT_NONE` guard-paged `mmap` with `MADV_HUGEPAGE`).
- **Direct C-ABI fast timers** (`fast_emscripten_get_now`, `fast_clock_time_get` in `crates/charon-host/src/sys.rs`) bypassing closure/dispatch overhead when `!collect_stats && !import_timing`.
- **Fixed `stdout.lock()` clean-exit deadlock** in `crates/charon-player/src/main.rs` (`--seconds` exits in 0 ms) and `--compile-only --backend llvm` dispatch via `charon_host::compile_llvm_aot`.
- **8 GiB RAM compatibility**: `CompileConfig::default()` reads `/proc/meminfo` and caps parallel LLVM workers (`<= 9 GiB` -> 2 workers, `<= 18 GiB` -> 4, `> 18 GiB` -> 6). `v5-strict.so` compiled in `137.5s`, `1,663 MiB` peak RSS, `159 MB` `.so` (vs `381 MB` `.cwasm`).

---

## 3. Exact Next Steps to Pick Up Next Session

1. **Fix `UploadRing` 30 ms Spike Regression & Re-Benchmark `v7.so` (ZERO `.so` recompile!)**:
   - `v7.so` is already compiled (`version-aef21dbbee1e453e-llvm-v7.so`) with 371 threaded `indirectbr` dispatches in the Luau VM, `physics_step_ms = 11.31 ms`, and `effects = 100.89 FPS`.
   - First, A/B `v7.so` with `v5-strict`'s `UploadRing` (or fix `v6.1` `UploadRing` to avoid mapping/flushing the full 4 MiB chunk and drop `rt.gpu.lock()` before `enc.finish()`) — eliminating the 32–34 ms spikes should immediately jump `v7` past `v5-strict`'s `102.72` across all 4 scenes!
   - Also check whether `371` indirect jumps in `138064` over-duplicated cold paths (try tuning `-tail-dup-indirect-size=40` vs `100` if `town` i-cache still lags after fixing `UploadRing`).
2. **Investigate the `effects` `127 FPS -> 100 FPS` post-`geometry 200k` Drop**:
   - Profile `["geometry", "effects"]` with `--import-timing` + `CHARON_LLVM_PROFILE_OUT` and compare against solo `effects` (`126.97 FPS`, `hb 1.80`, `ren 5.26`, `build 128 ms`) to find why `build_ms` doubles (`128 -> 308 ms`) and `hb`/`ren`/`gpu` all rise after `geometry 200k` (check `dlmalloc` heap fragmentation, lingering `geometry` resources/textures/buffers in `wgpu`, or background thread activity).
3. **Evaluate Remaining Compiler / Host Wins**:
   - Test `f32x4.min`/`max` (`vcmpunordps` chains: 68 in `12492`, 16 in `12410`, 13 in `13579`, 8 in `12392`) **in isolation** — ONLY keep if 100% `town`+`physics` parity holds (remember `nnan` can poison NaN inputs; test `vcmpltps` / `vminps` carefully!).
   - Check if `wgpuRenderPassEncoder*` or `wgpuDeviceCreateBindGroup` (`68k` calls in `town`, `200 ms`) can be further reduced (e.g. avoid redundant `Objects` lock acquisitions or label `String` allocations).
4. **Make Hot-Function Selection 100% Version-Independent (Zero Profile File)**:
   - Compile & benchmark **cold static compilation** (NO `CHARON_LLVM_HOT_PROFILE`) on Styx and compare against the PGO ceiling.
   - Tune `select_hot_funcs` (e.g., bytecode traits: `br_table`, SIMD density, FP/int loops, call-graph fan-in/in-degree) and consider upgrading `WarmO1` (`function(sroa,early-cse,instcombine<no-verify-fixpoint>,simplifycfg)` + `contract_f32` on `WarmO1` too) so any future `WebClient.wasm` version hits near-ceiling performance automatically out of the box.
   - Verify on real heavy Roblox experiences (not just Styx).
5. **Productionization: shipped in v0.2.0** (what landed, and what's still open):
   - Done: libLLVM is `dlopen`ed at runtime (`llvm_sys.rs` `llvm_api!` macro, `MIN_LLVM_MAJOR = 20`, `CHARON_LIBLLVM` override), so no build-time LLVM is needed and binaries start without LLVM installed.
   - Done: `--backend llvm` is the default. `effective_backend()` falls back to Wasmtime when the machine isn't x86-64 Linux, libLLVM >= 20 or `ld.lld` is missing, and `load()` also falls back if the LLVM compile/load fails.
   - Done: the cache key is `charon_llvm::cache_key()` (hash of the crate's sources via `build.rs`, LLVM version, host triple/CPU/features, compile settings). `CHARON_LLVM_TAG` is gone. Stale `.so` files for the same client build are deleted after a fresh compile.
   - Done: desktop app Settings → Engine (LLVM / Wasmtime), passed to `run` and to the install-time `--compile-only`; `compat-hash --backend` prints the full cache-file suffix, so readiness looks for the right artifact; `charon-llvm` sources count for engine staleness.
   - Done: CI installs LLVM 21 + lld (apt.llvm.org) and runs the differential tests with `CHARON_REQUIRE_LLVM=1`; `.deb`/`.rpm` recommend lld/LLVM.
   - Not done: Cargo feature flags. Wasmtime can't be compiled out (host imports use `wasmtime::Result`/`Caller` throughout, and it is the fallback). `charon-llvm` no longer needs LLVM to build and has only small pure-Rust deps, so gating it saves little.
   - Not done: a low-RAM modal. The Settings text recommends Wasmtime at <= 8 GB RAM; compile workers already drop to 2 there.
   - Flatpak/AppImage: host libLLVM isn't visible inside the Flatpak sandbox, so Flatpak always runs Wasmtime. Bundling libLLVM (~120 MB) and `ld.lld` would fix that.
   - The `v6.1`/`v7` `UploadRing` 30 ms `max_ms` spikes (section 2.2) shipped as-is.

---

## 4. ARM64 (aarch64) Support: Feasible, Not Started

Today the LLVM backend reports "unavailable" on aarch64 and Charon runs Wasmtime there. Nothing in the design is x86-only. The concrete work:

1. **Target init** (`compiler.rs` `init_llvm`): call `LLVMInitializeAArch64{TargetInfo,Target,TargetMC,AsmPrinter}` per `cfg!(target_arch)` (add them to `llvm_api!`; resolve lazily so an x86-only libLLVM still loads). `LLVMGetHostCPUName`/`Features` already handle `-mcpu=native` on ARM.
2. **Exception handling** (`eh.rs`): the personality routine sets landing-pad registers 0/1 (RAX/RDX). On AArch64 the DWARF EH data registers are also 0/1 (X0/X1), so the numbers carry over, but verify `_Unwind_SetGR` and the `uwtable`/`.eh_frame` path with the `diff_zero_cost_dwarf_eh_*` test on ARM.
3. **Profiler** (`profile.rs` `sampled_pc`): read `uc_mcontext.pc` instead of `gregs[REG_RIP]`.
4. **Host ABI shims** (`charon-host/src/backend.rs` `LlvmInvoke`, `imports.rs` stub trampolines): they rely on SysV x86-64 argument-register rules ("extra args ignored"). AAPCS64 has the same property for integer/FP registers (x0–x7, v0–v7), but every transmuted signature needs checking.
5. **Memory model**: x86 TSO hides missing fences. Wasm atomics lowered to LLVM `seq_cst` are fine on ARM, but check any plain load/store the translator relies on for cross-thread visibility (futex wait/notify paths in `runtime.rs`).
6. **Tuning**: `-tail-dup-indirect-size`, FMA contraction (`contract_f32`, native on ARM) and the 8 GiB guard region work unchanged. Re-run the parity guardrails (section 1) on ARM hardware before enabling it.
7. **CI**: the `ubuntu-24.04-arm` runner already builds release bundles; add the LLVM install + differential tests there.

---

## 5. Useful Reference Paths & Commands

- **Build command** (always prefix `AWS_LC_SYS_STATIC=1`):
  ```bash
  AWS_LC_SYS_STATIC=1 cargo build --profile profiling -p charon-player
  AWS_LC_SYS_STATIC=1 cargo test -p charon-llvm --test differential
  ```
- **Compile `.so` (`--compile-only`)** (`CHARON_LLVM_TAG` no longer exists; the cache key is automatic):
  ```bash
  ./target/profiling/charon-player run \
    --compile-only --backend llvm \
    --cache .cache \
    --client-version version-aef21dbbee1e453e
  ```
- **4-scene Styx run**:
  ```bash
  ./target/profiling/charon-player run \
    --window --backend llvm \
    --cache .cache \
    --client-version version-aef21dbbee1e453e \
    --cookie-file .secrets/roblosecurity \
    --place 88977160148247 \
    --launch-data '{"mode":"auto","warmup_s":3,"measure_s":12}' \
    --window-size 1920x1080 --present-mode immediate --mute --max-fps 240 --seconds 90
  ```
- **Cached `.so` artifacts**: `.cache/compiled/version-aef21dbbee1e453e-llvm-{v1..v4,bisect-o1,v5-strict,v6,v7}.so`
- **Session scratch logs & strict-IEEE profiles**: `<appDataDir>/brain/d972c70d-bc69-49c4-98b3-f10839a796dd/scratch/bench/`
