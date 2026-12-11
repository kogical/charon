# Threads, fibers and wasm globals

Verified: 2026-12-11 · Covers: `crates/charon-host/src/runtime.rs`, `crates/charon-host/src/threads.rs`, `crates/charon-host/src/fiber.rs`, `crates/charon-host/src/fiber_user.rs`

How engine threads and JSPI fibers map onto native threads. Code: `runtime.rs`, `threads.rs`, `fiber.rs`, `fiber_user.rs` in `crates/charon-host/src/`.

## Threads

- One linear memory (shared, `initial == maximum`) is shared by every thread. Each engine thread (main and every pthread) is an OS thread with its own store and instance.
- pthread start-up follows the glue's worker messages (`cmd: 1/2` in `WebClient.js`): set stack limits, init the thread and TLS, initialise embind, run the start routine.
- Each thread has a queue (tasks + timers). Cross-thread mailbox posts, fetch completions and other async results are posted to the owning thread's queue. **Wasm never runs on tokio threads**; tokio only posts results.
- The main thread's queue loop runs `main_loop_iteration` once the engine has called `schedule_main_loop`, draining queued tasks between iterations.
- Logs from engine output use target `engine` with a `thread` field (`main`, `t<pthread>`, `t<pthread>/f<fiber>`).

## Wasm globals

The engine exports no globals. Indices 0–7 have fixed meanings that the host relies on (stack pointer, TLS base, thread pointer, is-main/is-runtime, stack end/base): named in `runtime.rs` (`mod globals`); the ABI check treats all of 0–7 as fixed (`HOST_FIXED_GLOBALS`). Higher indices are TLS-relative addresses that fibers copy without reading; their count grows across builds. A change to 0–7 is a breaking ABI change ([version drift](../webclient/version-drift.md)). Never call `__wasm_init_tls` to clone TLS: it re-runs `memory.init`.

## Fibers

Every task-scheduler worker runs its jobs on fibers, created and switched very often (on the order of a thousand creates per second in game). The glue implements them with JSPI: `__asyncjs__create_suspended_fiber_js`, `__asyncjs__fiber_transfer_js`, `fiber_destroy_js`, and the exported `fiber_entry`. The protocol (who parks under which id, how destroy works) is explained at the top of `fiber.rs`.

Two implementations, picked by backend:

- **LLVM: user-space fibers** (`fiber_user.rs`, `corosensei`). Stack switches on the owning OS thread with pooled guard-paged stacks. Globals are snapshotted into `MAX_GLOBALS` slots; a module with more globals is rejected instead of truncated.
- **Wasmtime: pooled OS threads** (`fiber.rs`). Each fiber runs on a worker thread with its own instance; exactly one context per engine thread runs at a time, handed over through a lock-free slot. Finished workers return to an idle pool, because a fresh instance per fiber cost about half the process's CPU.

Both copy the creating thread's mutable globals except the stack ones, then set the fiber's own stack. A destroy resumes the parked fiber with a `FiberKilled` error, which unwinds it without running more wasm (the browser traps and swallows it instead).

Ruled out: raw stack switching under synchronous Wasmtime. Wasmtime keeps a thread-local chain of call states and panics when stacks interleave.
