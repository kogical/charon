# Engine host (`charon-host`)

How `charon run` hosts `WebClient.wasm`. Facts were checked against client `version-aef21dbbee1e453e`.

## Running it

```
just engine-instantiate          # compile (30 s first time, cached after) + instantiate, then exit
just engine 2551991523 10        # boot the engine for place 2551991523, run 10 s headless, print import hits
```

`charon run --place <id> [--seconds N] [--client-version version-...] [--cache .cache] [--cookie-file .secrets/roblosecurity]`.
Logging is `tracing`; `RUST_LOG=charon_host=debug` shows fiber/thread/fetch detail. Engine output is target `engine` with a `thread` field (`main`, `t<pthread>`, `t<pthread>/f<fiber>`).

## Status

| Rung | State |
|---|---|
| 1. Instantiate | Done. Compile ~30 s, cached at `.cache/compiled/<version>-<hash>.cwasm` (403 MB), load 7 ms, instantiate 2 ms |
| 2. Survive | Done. Constructors, `WasmPlayer.js` setup, `main()`; `main_loop_iteration` runs ~950/s with no traps. The engine fetches the place, gets a server and fails at the transport (WebTransport unsupported) |
| 3. Pixel | Not started: no WebGPU device is offered, so the engine logs `Mode 4 failed: WebGPU browser device was not initialized` and runs without a `RenderView` |

## Threads

- `rt.module` and one `SharedMemory` (`initial == maximum`, from `FIntWasmMemoryPages`, 32767 pages) are shared. Every engine thread is an OS thread (64 MiB native stack) with its own `Store<Ctx>` and `Instance`. wasm never runs on tokio workers.
- Main thread: `__wasm_call_ctors` → `_emscripten_init_main_thread_js(tb)` → `_emscripten_thread_init(tb, 1, 1, 0, 262144, 0)` + `_emscripten_tls_init`.
- pthreads (`__pthread_create_js`) follow the glue's worker `cmd: 2`: `emscripten_stack_set_limits(top, top - size)` (`pthread+48` top, `+52` size), `_emscripten_stack_restore(top)`, `_emscripten_thread_init(ptr, 0, 0, 1, 0, 0)`, `_emscripten_tls_init`, `_embind_initialize_bindings`, then `start_routine(arg)` through the table; then `_emscripten_thread_exit` unless kept alive.
- Each thread has a `Queue` (mutex + condvar + timer heap). Mailbox notifications (`_emscripten_notify_mailbox_postmessage`) post `_emscripten_check_mailbox` to the target's queue. We never set `waiting_async` (`pthread+112`), so senders always notify that way.
- Async I/O completions (fetch) are posted to the owning thread's queue by tokio; tokio never calls wasm.
- `main_loop_iteration` runs from the main thread's queue loop once `schedule_main_loop` was called, at most once per ms, draining queued tasks between iterations.
- `keepalive` and the main-loop flag live in `ThreadShared`, shared by a thread and its fibers.

## Module globals

The engine exports none; `module.rs` patches the binary before compiling to export every global as `__charon_global_<n>`.

| Global | Meaning |
|---|---|
| 0 | `__stack_pointer` |
| 1 | `__tls_base` |
| 2 | TLS-initialised flag |
| 3 | thread pointer (`pthread_self`) |
| 4 / 5 | `is_main` / `is_runtime` |
| 6 / 7 | stack end (limit) / stack base |
| 8–14 | TLS-relative addresses set by `__wasm_init_tls` (func 349). It re-runs `memory.init`, so never call it to clone TLS |

## Fibers

The engine uses them heavily: every task-scheduler worker runs its jobs on fibers (about 1200 created, 11000 transfers in 10 s). In the glue:

- `resumptions[id]` holds the continuation of whichever context last parked under `id`.
- `__asyncjs__create_suspended_fiber_js(id, sp, limit, fn, arg)` parks the caller under `id`, sets the stack limits and pointer, and starts `fiber_entry(id, fn, arg)` on a new JSPI stack.
- `fiber_entry` (func 963) immediately does `transfer(&local, id)`, so the new fiber's id is an address on its own stack, and `create` returns that id. If the transfer returns 0 it hits `unreachable`. Otherwise it runs `fn(arg)`.
- `__asyncjs__fiber_transfer_js(from, to)` parks the caller under `from` (unless 0) and resumes `to` with the value `from`.
- `fiber_destroy_js(id)` resumes `id` with 0. The fiber traps and the glue swallows it (`_pendingFiberDestroys`).

Natively (`fiber.rs`), each fiber is an OS thread with its own store and instance:

- It copies every mutable global from the creating thread except 0, 6 and 7, then calls `set_stack_limits(sp, limit)` and `set_stack_ptr(sp)`, then `fiber_entry`.
- A parked context blocks on a channel. Exactly one context of an engine thread runs at a time.
- A destroy, or a transfer with `from == 0`, makes the parked side return a `FiberKilled` error. That unwinds the fiber without running more wasm, which matches the browser's trap.
- Cost: one instantiation (~2 ms) and one OS thread per fiber. Pooling fiber threads/instances is the obvious optimisation if this shows up in profiles.

## EM_ASM

Release builds keep `EM_ASM` source only in `WebClient.js`'s `ASM_CONSTS` (`Gr={9165958:()=>...}` minified, 59 blocks). `charon-webclient::parse_asm_consts` extracts it at startup (`WebClient.js` is downloaded next to the wasm). `asmconst.rs` matches blocks by source text, because addresses change every build. Unknown blocks log their source once and return 0.

## Fetch

`emscripten_fetch_t` layout and the readystate/progress/success sequence are documented at the top of `fetch.rs`. The cookie is attached only to `credentials` requests for `*.roblox.com` hosts. Request logs print the method, the URL without its query, and header names only. `js_fetch_file` (CDN assets from the fsindex) is cached under `.cache/webclient/<version>/assets/`.

## Not implemented (no-ops by design)

Audio, input, text input, gamepad, WebGL, telemetry, crash reporting. WebSocket (`emscripten_websocket_new` → -1, so SignalR retries) and WebTransport (`rbx_wasm_rna_is_supported_js` → unsupported) are also unimplemented.
