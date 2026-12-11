# Charon CPU Performance Audit & Optimization Roadmap

> **Status**:
> - **Completed (Waves 1–3, non-Wasm/LLVM host track)**: `0.1`, `0.2`, `1.1`, `1.2`, `1.4`, `1.5`, `1.6`, `1.7`, `1.8`, `1.9`, `1.10` (Tokio worker cap), `2.1`, and `2.2` have been implemented and removed from the backlog below (Styx 1920×1080 uncapped score: `53.02 → 55.62`, +4.9%).
> - **Remaining findings**: Read-only audit, 100% consensus reached after independent audits and two rounds of cross-checking between Claude Opus 5.5 (Medium) and Gemini 4 Neon (Medium). Claims were verified directly against the codebase and `wasmtime 51.0.1` / `wgpu-core 31.0.1` crate sources rather than `docs/`.
> - **Target Direction (Bold Rewrite)**: User-chosen conceptual strategy (reviewed with caveats by Opus 5.5); not yet validated against Styx. Finer implementation details will be resolved during implementation.

## Executive Summary

Charon's losses on CPU-bound workloads split into **three distinct buckets** (see **Target Direction** below for the planned architectural response rather than incremental Cranelift tuning):

1. **Pure Wasm CPU codegen, TLB pressure & futex contention** (`luau`, `physics`, simulation): Cranelift defaults (`Inlining::No`, Spectre table guards, lazy table init), 403 MB `.cwasm` iTLB misses, Wasmtime's single global futex lock (`ParkingSpot`), and ultimately Cranelift vs. V8 TurboFan / LLVM `-O3`.
2. **Host-side rendering & GPU encoding overhead** (`town`, `geometry`, `effects`): per-call Vulkan staging buffer allocations in `wgpu-core`, synchronous inline `wgpu` validation on the Wasm render thread, and per-draw-call `Arc` / `Vec` / hash-table overhead.
3. **Host scheduling, pacing & synchronization**: `requestAnimationFrame` drift + 1 ms uncapped clamp, `Arc<Runtime>` refcount cache-line bouncing, fiber OS-thread handoffs, and `--import-timing` skewing benchmark runs.

---

## Target Direction: Bold "Third-Eye" Rewrite (Validated via Styx)

Rather than incrementally micro-tuning Cranelift/Wasmtime, the intended direction is to **be bold and opt for the big architectural ("third-eye") rewrites upfront**, validating every milestone against the Styx benchmark suite, and then sweeping up whatever host/GPU/pacing bottlenecks remain.

### Why going straight to LLVM AOT (`wasm2c` → Clang `-O3 -march=native` + PGO/BOLT → `.so`) changes the plan

Dropping Wasmtime/Cranelift as the primary execution backend **supersedes every Cranelift/Wasmtime-specific workaround** and unlocks cleaner versions of several Tier 2/3 items automatically:

- **User-space fibers (`corosensei`, est. ~10–50 ns switch) become viable without Wasmtime `call_async`.** The Wasmtime `CallThreadState` blocker goes away, though `wasm2c`'s own per-thread runtime state (trap `jmp_buf`, exception state, call-depth counter) must be made per-fiber or saved/restored on switch, per-fiber instance vs. global save/restore must be chosen (today `fiber.rs:13-15` gives each fiber its own instance + stack pointer/limits), and trap/unwind semantics across mixed C/Rust frames must be defined (see Risk #3).
- **Native Linux `futex` replaces Wasmtime's global `ParkingSpot` lock.** Replace `wasm2c`'s built-in wait/notify with `futex(FUTEX_WAIT_PRIVATE / FUTEX_WAKE_PRIVATE)` on shared linear memory, fronted by a zero-waiters fast-path counter so uncontended `notify` skips the syscall. Note that Linux `futex` is 32-bit only, so `wait64` still needs a fallback.
- **Zero-trampoline Wasm↔Host calls.** Every import becomes a direct `extern "C"` call into Rust (no `Caller`, no `TypedFunc`, no `ValRaw`).
- **Standard ELF PGO, `llvm-bolt`, and 2 MiB huge pages.** Standard toolchain passes apply to the compiled `.so` instead of working around `.cwasm`. Note that `dlopen`'d `.so` code gets **no THP by default** on Linux either — just like `.cwasm` in 2.4, huge-paging `.so` code still requires `CONFIG_READ_ONLY_THP_FOR_FS` + `MADV_COLLAPSE` or remapping the code segment into anonymous memory.

### Superseded vs. Still Applicable Under the Bold Plan

| Dropped / Superseded (Wasmtime-only) | Replaced By | Still Remaining (Host / GPU) |
|---|---|---|
| **1.3** Cranelift inlining / Spectre / `table_lazy_init` | LLVM `-O3 -march=native` + PGO + BOLT (**3.3**) | **1.10** Optional `mimalloc`/`jemalloc` A/B test & high-Hz mouse coalescing |
| **2.3** Wasmtime `ParkingSpot` fork | Native Linux `futex` + waiter-count fast path (`wait64` fallback) | **3.1 or 3.4** Async GPU wire thread **or** Google Dawn (`skip_validation`) — pick one |
| **2.4** `.cwasm` `Module::deserialize` huge pages | `.so` `MADV_COLLAPSE` / anon-remap + `MADV_HUGEPAGE` on linear memory | |
| **2.5, 3.2** Fiber OS-thread tuning / Wasmtime `call_async` | Direct `corosensei` user-space fibers (with per-fiber runtime state) | |
| **2.6** Wasmtime `exnref`/`gc-drc` diagnostic | LLVM/`wasm2c` EH implementation | |
| **3.3.1** Wasmtime function reordering | Standard ELF/BOLT layout on `.so` | |
| **3.5** Wasm binary patching (and its Cranelift-inlining rationale) | Direct `extern "C"` calls (and LTO/inlining) | |

### Key Risks to Spike Upfront

1. **`try_table` / `exnref` + `threads` + `simd128` support**: `WebClient.wasm` uses the newer `exnref` Wasm EH proposal (not legacy `try`/`catch`). `wasm2c`'s exception support centers on legacy EH and `w2c2` lacks threads and EH. Spike `try_table`/`exnref` + atomics + SIMD128 first on a minimal slice — if neither supports `exnref`, a custom Wasm→Wasm EH-lowering pass is a project in itself.
2. **Backend-agnostic import layer (not actually "thin")**: Today the host is tightly coupled to Wasmtime (~210 `imp!` imports, 19 `Caller<` sites, 15 `func_wrap` sites, 26 files importing `wasmtime::`). Keeping Wasmtime/Cranelift as an instant-boot fallback and 1:1 A/B oracle requires decoupling imports upfront into a backend-agnostic layer (passing `&mut Ctx`, raw memory base, and an export table instead of `Caller`).
3. **`longjmp` / panic unwinding across mixed C and Rust frames**: Today `fiber.rs:10-11` destroys a fiber by resuming it into `unreachable` and swallowing the trap. Under `wasm2c`, a trap is a C `longjmp`, while `corosensei`'s forced unwind is a Rust panic — neither can safely cross mixed `wasm2c` C frames and Rust import frames. The same hazard applies to any trap or exception raised inside a re-entrant import (`host_malloc`, `embind`, etc.).
4. **Local compile cost & PGO/BOLT profile staleness per client version *(needs further review & direction — find a practical middle ground)***: 104 MB of Wasm expands to gigabytes of C (~156k functions). Because the compiled `.so` is derived from engine code and cannot be distributed, it must compile on the user's machine — making Clang a runtime dependency, with full `-O3` + ThinLTO potentially taking a very long time and tens of GB of RAM on every Roblox update, and PGO/BOLT profiles going stale across updates. **This area needs dedicated design/direction before committing to a full-module `-O3` ThinLTO pipeline** to find a practical middle ground (e.g., compiling only hot functions/modules or using faster optimization settings without full ThinLTO, background compilation with Cranelift fallback, or alternative AOT approaches that keep user-side compile time, RAM, and toolchain dependencies reasonable).
5. **Don't neglect the GPU/host side**: LLVM solves pure CPU (`luau`, `physics`, simulation), while draw-call-heavy scenes (`town`, `geometry`, `effects`) may still benefit from **3.1 or 3.4** so `wgpu-core` validation doesn't become the new wall. This has zero dependency on LLVM and can run in parallel or ahead of the LLVM spike.

---

## Tier 1: Remaining Quick Wins

### 1.3 Enable Cranelift Inlining, Disable Table Spectre Guard & A/B-Test `table_lazy_init(false)`
- **Where**: `crates/charon-host/src/module.rs:23-43` (`engine`), `:164-179` (`compatibility_hash`, `cwasm_path`)
- **Bottleneck**:
  - Wasmtime 51 defaults to `Inlining::No` (`wasmtime-environ-51.0.1/src/tunables.rs:284`), leaving small direct calls un-inlined.
  - `enable_table_access_spectre_mitigation` defaults to `true`, adding extra bounds-clamping/conditional-select instructions on every `call_indirect` (C++ vtables, Luau/engine callbacks).
  - `table_lazy_init` defaults to `true`, emitting an init-bit branch on every `call_indirect`.
- **Proposed Solution**:
  - Enable `.compiler_inlining(wasmtime::Inlining::Yes)`.
  - Sweep `"wasmtime_inlining_small_callee_size"` (default 50) and `"wasmtime_inlining_sum_size_threshold"` (default 2000) directly via `unsafe { config.cranelift_flag_set(...) }` — verified supported in `wasmtime-internal-cranelift-51.0.1/src/builder.rs:89-94` with no `[patch.crates-io]` required. **Caveat**: verify `cwasm_path` changes between threshold values during sweeps so you don't accidentally benchmark a stale `.cwasm`.
  - Disable table Spectre guards: `unsafe { config.cranelift_flag_set("enable_table_access_spectre_mitigation", "false") }`. (Heap Spectre mitigation is already irrelevant due to the 4 GiB reservation + 2 GiB guard.)
  - A/B test `.table_lazy_init(false)` (eager init runs once per pooled worker, removing the sentinel branch from every `call_indirect`).
- **Expected Impact & Risk**: Medium-high (est. 5–15% on pure Wasm CPU-bound `luau` and `physics`). Tradeoffs: longer first-time compile, larger `.cwasm` (watch iTLB — pair with 2.4), reduced Spectre sandboxing (acceptable for a single-engine desktop client).

### 1.10 Optional low-priority cleanups
- **A/B test `mimalloc` / `jemalloc`** as `#[global_allocator]` in `charon-player` (affects host `wgpu-core`/Tokio allocs only, not Wasm `malloc`; cheap to test, expect small gain).
- **Coalesce `CursorMoved` / `MouseMotion`** per frame/rAF (`crates/charon-host/src/input.rs:176-199`) for real-world 1–8 kHz mouse play (does not affect scripted Styx scenes).

---

## Tier 2: Remaining Medium / Structural Improvements

### 2.3 Shard or replace Wasmtime's global `ParkingSpot` futex lock (`[patch.crates-io]`)
- **Where**: `wasmtime-51.0.1/src/runtime/vm/parking_spot.rs:26-28, 114, 222`
- **Bottleneck**: Wasmtime implements **every `memory.atomic.wait32/64` and `memory.atomic.notify`** across all 16+ threads (pthread mutexes, condvars, job scheduler, FMOD audio) with a **single global `Mutex<BTreeMap<u64, Spot>>` per `SharedMemory`**, and `notify` takes the lock even when 0 threads are waiting. Because these are Wasm instructions, this contention is invisible to `--import-timing`.
- **Proposed Solution** (via `[patch.crates-io]` on `wasmtime`):
  - **Option A**: Shard `ParkingSpot` into 64–256 buckets hashed by address, with a per-bucket `AtomicU32` waiter count so `notify` with 0 waiters skips the lock entirely.
  - **Option B (best on Linux)**: Implement `wait32` / `notify` using native Linux `futex(FUTEX_WAIT_PRIVATE / FUTEX_WAKE_PRIVATE)` on the `SharedMemory` host address, fronted by a sharded `AtomicU32` waiter count so 0-waiter `notify` skips the syscall too (`wait64` keeps the sharded fallback).
- **Expected Impact & Risk**: Medium-to-high under lock-heavy multithreaded loads (`physics`, `town`, job scheduler) — can beat Chrome's global `FutexEmulation` mutex. Medium risk (maintaining a small Wasmtime patch).

### 2.4 Huge pages (`MADV_HUGEPAGE` + `MADV_COLLAPSE`) for `.cwasm` & linear memory
- **Where**:
  - `crates/charon-host/src/module.rs:199` (`Module::deserialize_file`)
  - `crates/charon-host/src/lib.rs:121` (`SharedMemory::new`)
- **Bottleneck**: `Module::deserialize_file` maps the 403 MB `.cwasm` (~103,000 4 KiB pages) as file-backed pages, which get **zero THP** on Linux today — causing heavy iTLB misses across 156k functions. Linear memory (2–4 GiB) only gets automatic THP when the host kernel has THP set to `always` (not on `madvise`-default distros).
- **Proposed Solution**:
  - Load `.cwasm` with `Module::deserialize(&bytes)` (anonymous mmap), align `module.image_range()` inward to 2 MiB boundaries, and call `madvise(MADV_HUGEPAGE)` + best-effort `madvise(MADV_COLLAPSE)` (Linux 6.1+, ignoring `EINVAL`/`ENOMEM`). Verify with `perf stat -e iTLB-load-misses`.
  - Also call `madvise(MADV_HUGEPAGE)` on `SharedMemory`'s base/len right after `SharedMemory::new`.
- **Expected Impact & Risk**: Medium-high (est. 3–10% across *all* CPU-bound scenes from iTLB relief). Low risk (~100–200 ms added to startup vs. 7 ms `deserialize_file`).

### 2.5 Incremental `fiber.rs` locality & contention tuning
- **Where**: `crates/charon-host/src/fiber.rs:44-384`
- **Bottleneck**: Every `fiber_transfer_js` (~5k/s + 2 per create) contends on one global `Mutex<FastMap>` (`Fibers::parked`), spins only 64 iterations (`SPIN_LIMIT = 64`), and parks/unparks a *different* OS thread (futex + cross-core migration + cold L1/L2). Every `create` allocates `Vec<(usize, Val)>` + `format!` `String` name + locks a global `idle` pool and `IdleSlot` mutex.
- **Proposed Solution**:
  1. Move `parked` and `idle` pools per-engine-thread into `ThreadShared` (with a global fallback only if a fiber ever migrates across pthreads).
  2. Use adaptive spinning (~20–50 µs) before `thread::park()`, plus optional `sched_setaffinity` pinning a pthread and its active fiber worker to the same core (since only one runs at a time).
  3. Replace `Vec<(usize, Val)>` in `thread_globals` with a stack `[i32; 16]`, drop the per-create `format!` name, and replace `IdleSlot`'s `Mutex + Condvar` with a lock-free `Slot`.
- **Expected Impact & Risk**: Medium on scheduler-heavy workloads (`luau sched`, `town` NPCs, `physics`). Low-to-medium risk.

### 2.6 Profile-check `exnref` / `gc-drc` throw cost (diagnostic)
- **Where**: `Cargo.toml:68-69`
- **Action**: In `bench-profile` on a Luau-error-heavy case, check whether `wasmtime_gc_drc_*` / throw / unwind symbols appear hot. Only optimize/patch Wasmtime's throw path if profiles prove it's significant. (**Do NOT use `Collector::Null`** — it leaks GC heap until OOM.)

---

## Tier 3: Deep / Architectural / "Third-Eye" Swings

### 3.1 Asynchronous GPU Wire Thread (Chrome Dawn-wire architecture)
- **Where**: `crates/charon-host/src/gpu/imports.rs`
- **Bottleneck**: Chrome serializes WebGPU calls to a separate GPU process so Dawn's validation, state tracking, barriers, and Vulkan recording run in parallel with the Wasm render thread. Charon pays all of `wgpu-core` synchronously inline on the Wasm render thread under `Mutex<Objects>`.
- **Proposed Solution**: Since the engine allocates every object ID in Wasm (`emwgpuCreate*`), serialize GPU imports into a compact SPSC command ring (`opcode` + POD args + copied descriptors) and return immediately; replay on a dedicated `wgpu-worker` thread. Answer metadata queries (`GetSize`/`GetUsage`/`GetLimits`) from a host-side cache populated at create time; only synchronize on `getConstMappedRange` / `mapAsync` / `present_browser_frame` fencing. Combines naturally with 1.5 and 2.1.
- **Expected Impact & Risk**: High on draw-call-heavy scenes (`town`, `geometry`, `effects` — can shave multiple ms off render-thread frame time). High effort; careful ordering & async error handling required.

### 3.2 Same-Thread User-Space Fibers via Wasmtime `call_async`
- **Where**: `crates/charon-host/src/fiber.rs` + ~25–35 re-entrant imports (`host_malloc`/`free`, `new_id`, `embind`, `getMappedRange`, `sighandler`, `thread_init`)
- **Bottleneck**: Even tuned OS-thread handoffs (2.5) can't match an est. ~50–200 ns same-core user-space fiber switch. Note that `docs/architecture.md`'s reason for rejecting Wasmtime async ("multiple suspended calls on one store") is **outdated** — Charon already gives each fiber its own pooled `Store<Ctx>`.
- **Proposed Solution**: Keep one pooled `Store<Ctx>` per fiber, run a tiny single-threaded executor per engine pthread, run each fiber as `call_async(fiber_entry)`, and convert the ~25–35 imports that re-enter Wasm to `func_wrap_async` + `call_async(..).await`. Wasmtime's internal fiber runtime safely saves/restores `CallThreadState` TLS chains while keeping `Inlining::Yes` and `Send` stores.
  *(Wasm native `stack_switching` (`cont.new`/`switch`) is an alternative research spike, but currently requires `Inlining::No` and store-bound continuations.)*
- **Expected Impact & Risk**: High on fiber/scheduler-heavy workloads if `samply` shows fiber switching remains hot after 2.5. High effort.

### 3.3 Replace Cranelift with an LLVM AOT Pipeline (`wasm2c` + Clang `-O3 -march=native` + PGO + BOLT)
- **Where**: `crates/charon-host/src/module.rs`, `Cargo.toml:61-74`
- **Bottleneck**: **The fundamental ceiling on pure CPU-bound workloads (`luau`, `physics`, simulation).** `luau` runs Roblox's Luau bytecode interpreter (`switch`/jump-table dispatch with tight register pressure) inside Wasm. Cranelift prioritizes compile speed over peak codegen — lacking LLVM's aggressive jump-threading/tail-duplication, full LICM/SROA, register allocation quality, and PGO — putting it ~1.2×–1.8× behind V8 TurboFan and ~1.3×–2.5× behind LLVM `-O3`.
- **Proposed Solutions**:
  1. **Profile-Guided Function Reordering (BOLT-style, stays on Wasmtime)**: Collect hot `wasm[0]::function[N]` from `bench-profile` and patch Wasmtime to emit hot functions contiguously into the first few 2 MiB huge pages (cuts i-cache + iTLB misses on the 403 MB code image).
  2. **Highest Upside — `wasm2c` → `clang -O2/-O3 -march=native -flto=thin` + PGO (+ BOLT) → cached `.so`**:
     - Full LLVM codegen, zero-trampoline C ABI host calls, and PGO/BOLT. Keep Wasmtime/Cranelift as the instant-boot fallback while the `.so` compiles (or serve cached `.so` per client version).
     - **Spike first**: verify `exnref` + `threads` + `simd128` + native fiber stack switching (`ucontext`/asm) on a minimal Luau slice before committing.
  3. **Alternative**: Evaluate `wamr` AOT / `wasmer-llvm` if they support `exnref` + `threads` + `simd128`.
- **Expected Impact & Risk**: **Transformative (est. 30%–100%+ on `luau` & `physics`)** — the only path that can convincingly beat V8 TurboFan and approach native Roblox CPU speed. High effort & long compile times per client version.

### 3.4 Replace `wgpu` with Google Dawn (`webgpu_dawn` + `skip_validation`)
- **Where**: `crates/charon-host/src/gpu/`
- **Bottleneck**: Even after 1.5 + 2.1 + 3.1, `wgpu-core` performs full WebGPU validation and tracking on every draw call for a trusted engine.
- **Proposed Solution**: Bind directly to Google Dawn (`webgpu.h`, matching `emdawnwebgpu`'s ABI) with `skip_validation` enabled and Dawn's built-in ring uploader. Try 2.1 + 3.1 first — they capture most of the CPU benefit without a heavy C++ build dependency.
- **Expected Impact & Risk**: Very high on draw-call-bound scenes (`town`, `geometry`, `effects`). High build/integration effort (still far more practical than building a raw `ash`+`naga` WebGPU engine from scratch).

### 3.5 Wasm Binary Patching to Eliminate Ultra-Hot Trivial Imports
- **Where**: `crates/charon-host/src/module.rs:60-94` (`patch_global_exports`)
- **Bottleneck**: Only relevant if `--import-timing` shows trivial/constant imports (e.g., `emscripten_get_canvas_element_size`, `is_mobile_browser`, `*_PushDebugGroup`, `emscripten_get_now`) running >10⁵ calls/s.
- **Proposed Solution**: Extend `module.rs`'s patcher to replace constant/no-op imports with tiny internal Wasm functions (which Cranelift inlines away under 1.3), or read host-updated values (like canvas size) from a reserved linear memory slot.
- **Expected Impact & Risk**: Low-to-medium (measure import frequencies first). Moderate complexity.

---

## Explicitly Ruled Out / Deprioritized (Cross-Check Verdicts)

Save the benchmarking agent from dead ends:

- **Raw `corosensei` under synchronous Wasmtime**: **UNSOUND / CRASHES.** Wasmtime 51 maintains a thread-local linked list of stack-allocated `CallThreadState` activations (`traphandlers.rs:753-757`, release `assert!(core::ptr::eq(head, self))`). Switching stacks without Wasmtime's crate-internal `AsyncWasmCallState::push/restore` panics on the first interleaved return and breaks trap attribution. Use **3.2 (`call_async`)** instead (under the Wasmtime fallback only).
- **`Linker::func_new_unchecked`**: **No gain.** `func_wrap` is already Wasmtime's typed fast path; `func_new_unchecked` is only the dynamic `ValRaw`-slice form of `func_new`.
- **Removing `catch_unwind` in `gpu/imports.rs` `soft()`**: Table-driven unwinding is essentially zero-cost on the happy path; not a bottleneck.
- **Patching `env.memory` `min == max` in `module.rs`**: Bounds checks are already elided by the 4 GiB reservation and base pointer is already read-only for shared memory (`memory_may_move == false`). Only constant-folds rare `memory.size` calls while breaking dynamic `--memory-mb`.
- **Host-side redundant render-pass state filtering**: `wgpu-core` already skips redundant pipeline/bind-group sets (`wgpu-core-31*/src/command/render.rs:3628, 3668`); splitting `Objects` (1.5) already eliminates the `Arc` clone.
- **`wasm-opt -O3` pre-pass before Cranelift**: Deprioritized — `emcc` already ran `wasm-opt`, a second pass on 104 MB takes tens of minutes + huge RAM, and global-rewriting passes break Charon's hardcoded global indices (`globals::0..14` in `crates/charon-host/src/runtime.rs:264-274`). Use Cranelift `Inlining::Yes` + threshold sweep (1.3) first.
- **`Collector::Null` for `exnref`**: Never frees GC-allocated exception objects → OOM leak in long sessions.
- **Widening the LLVM `-O3` hot set** (tested 2026-12-11, Brookhaven): compiling all 48,824 functions that loop or are called in a loop at `-O3` covers ~91% of measured engine time, against ~42% for the static heuristic, yet gave 135.2 FPS vs 141.1 for the Brookhaven-profiled build. Compile time rose from 150 s to 228 s (Ryzen 7 7700), with 1.8 GB peak RSS. More `-O3` coverage costs compile time and isn't the bottleneck. Look at per-function overheads and the main-thread work split instead.
- **`-C target-cpu=native` / `audio.rs` per-sample bounds checks**: Cranelift already targets host CPU features for JIT code; `audio.rs` is ~100k cheap checks/s (<1 ms/s) on the audio thread.

---

## Recommended Iteration Order for the Benchmarking Agent

### Primary Path: Remaining Work (Validate Every Milestone on Styx)

1. **GPU CPU decision gate (3.1 vs. 3.4)**: Measure how much render-thread time is still spent in `wgpu-core` validation/recording now that `1.5`, `2.1`, and `2.2` are landed. Pick **either** **3.1** (async GPU wire thread) **or** **3.4** (Google Dawn `webgpu_dawn` + `skip_validation`) — not both.
2. **LLVM AOT backend spike & rollout (3.3)**:
   - **2a. Backend-agnostic import layer**: Decouple host imports from `wasmtime::Caller` so imports take `&mut Ctx`, a raw memory base, and an export table (keeping Wasmtime/Cranelift as an instant-boot fallback and 1:1 A/B oracle).
   - **2b. `try_table`/`exnref` + `threads` + `simd128` spike**: Validate the transpiler/LLVM path on a minimal slice and benchmark local compile time/RAM before committing.
   - **2c. Rollout**: Wire native Linux `futex` (with zero-waiters fast path + `wait64` fallback), direct `extern "C"` host imports, and **`corosensei` same-thread user-space fibers** (with per-fiber runtime state and safe destroy/trap semantics across C/Rust frames).
   - Validate against Styx (`luau`, `physics`), then evaluate `.so` huge pages (`MADV_COLLAPSE` / anon-remap) + linear memory `MADV_HUGEPAGE`. Revisit the compile-cost / PGO / BOLT tradeoff (Risk #4) to settle on a practical middle ground for per-update user-machine builds.
3. **Optional polish**: **1.10** (`mimalloc`/`jemalloc` A/B test, high-polling-rate mouse coalescing).

### Fallback Path (Only If the LLVM Spike Is Blocked)

If `try_table`/`exnref` or local compile-time constraints block the LLVM backend, run the Wasmtime-specific items in order: **1.3** (`Inlining::Yes` + `cranelift_flag_set` threshold sweep + table Spectre off + `table_lazy_init(false)`) → **2.4** (`.cwasm` + linear memory huge pages) → **2.3** (`ParkingSpot` sharding / Linux `futex`) → **2.5** / **3.2** (fiber tuning → Wasmtime `call_async`), alongside step 1 above.
