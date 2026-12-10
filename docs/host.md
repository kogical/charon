# Engine host (`charon-host`)

How `charon-player run` hosts `WebClient.wasm`. Facts were checked against client `version-aef21dbbee1e453e`.

## Running it

```
just engine-instantiate          # compile (30 s first time, cached after) + instantiate, then exit
just engine 2551991523 10        # boot the engine for place 2551991523, run 10 s headless, print import hits
just play 2551991523             # same, in a window rendered with wgpu (until the window closes)
just play 2551991523 15 --screenshot frame.png   # save the presented frame every ~2 s
just play 2551991523 0 --show-debug              # draw the FPS / frame-time / memory stats HUD
```

`charon-player` is the stateless player binary invoked by the core `charon` app, `just` recipes, or CI (not meant for manual end-user invocation). Every path and credential source is passed explicitly:

`charon-player run --cache <PATH> --place <id> [--window] [--screenshot PATH] [--show-debug] [--seconds N] [--client-version version-...] [--allow-abi-drift] [--cookie-stdin | --cookie-file PATH]`. Benchmarking flags (`--present-mode`, `--window-size`, `--import-timing`, `--timeline`, `--wasm-profiler`, `--tracy`) are in [benchmarking.md](benchmarking.md).
Before compiling, the build is checked against `compat/baseline.json` ([version-drift.md](version-drift.md)). Logging is `tracing`; `RUST_LOG=charon_host=debug` shows fiber/thread/fetch detail. `charon-player run` writes the same lines (without ANSI colour) to a per-run file in `$XDG_STATE_HOME/com.kogical.charon/logs/` ([app.md](app.md#on-disk-storage-credentials-and-migrations)), so app-launched games leave a log too. Logs must never carry the login cookie: `Net`'s `Debug` hides it, request logs list header names only, and logged URLs and reqwest errors drop the query string (`redact_url`, `reqwest::Error::without_url`). Engine output is target `engine` with a `thread` field (`main`, `t<pthread>`, `t<pthread>/f<fiber>`).

## Status

| Rung | State |
|---|---|
| 1. Instantiate | Done. `--backend llvm` (default): compile ~140 s / ~1.6 GiB peak RSS, cached at `.cache/compiled/<version>-llvm-<key>.so` (~160 MB), load ~1 ms; needs x86-64, libLLVM >= 20 and `ld.lld`, otherwise falls back to Wasmtime. Each `-O3` chunk is verified after LLVM's IR passes. A chunk LLVM's optimizer left invalid (LLVM 23.1.5's SLP vectorizer does this to one function in 0.750) is rebuilt at `-O1` with a warning, so the compile doesn't segfault. A crash inside LLVM codegen on valid IR still aborts the process. `--backend wasmtime`: compile ~30 s, cached at `.cache/compiled/<version>-<hash>.cwasm` (403 MB), load 7 ms, instantiate 2 ms |
| 2. Survive | Done. Constructors, `WasmPlayer.js` setup, `main()`; `main_loop_iteration` runs ~950/s with no traps. The engine fetches the place, gets a server and connects over WebTransport |
| 3. Pixel | Done (`just play`). wgpu (Vulkan) device in a winit window; ~55 presented frames/s, no validation errors |
| 4. Loading screen | Done: the engine's own loading screen for the place (thumbnail, art, status text) |
| 5. In game | Done: WebTransport to the game server (`webtransport.rs`); the replicator joins and the world, the place's UI and the live player list render |
| 6. Input | Done: keyboard, mouse, wheel, focus, pointer lock (`input.rs`) and text-input overlay + IME (`text_input.rs`, `gpu/overlay.rs`). Clicking PLAY spawns the avatar; typing into in-game text boxes works. No touch or gamepad yet |
| 7. Audio | Done: FMOD AudioWorklet fastpath on `cpal` (`audio.rs`), reading the shared planar double buffer with the `atomic_notify` futex handshake |
| 8. WebSocket | Done: `emscripten_websocket_*` on `tokio-tungstenite` over rustls (`websocket.rs`); SignalR (`realtime-signalr.roblox.com/userhub`) connects and stays up |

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
| 8 and up | TLS-relative addresses set by `__wasm_init_tls`: 8–14 up to 0.749, 8–21 from 0.750. It re-runs `memory.init`, so never call it to clone TLS. Nothing indexes these; fibers copy them all, so new ones need no port |

## Fibers

The engine uses them heavily: every task-scheduler worker runs its jobs on fibers (about 1200 created, 11000 transfers in 10 s). In the glue:

- `resumptions[id]` holds the continuation of whichever context last parked under `id`.
- `__asyncjs__create_suspended_fiber_js(id, sp, limit, fn, arg)` parks the caller under `id`, sets the stack limits and pointer, and starts `fiber_entry(id, fn, arg)` on a new JSPI stack.
- `fiber_entry` (func 963) immediately does `transfer(&local, id)`, so the new fiber's id is an address on its own stack, and `create` returns that id. If the transfer returns 0 it hits `unreachable`. Otherwise it runs `fn(arg)`.
- `__asyncjs__fiber_transfer_js(from, to)` parks the caller under `from` (unless 0) and resumes `to` with the value `from`.
- `fiber_destroy_js(id)` resumes `id` with 0. The fiber traps and the glue swallows it (`_pendingFiberDestroys`).

Natively (`fiber.rs`), each fiber runs on a pooled worker, an OS thread with its own store and instance:

- It copies every mutable global from the creating thread except 0, 6 and 7, then calls `set_stack_limits(sp, limit)` and `set_stack_ptr(sp)`, then `fiber_entry`.
- A parked context blocks on a channel. Exactly one context of an engine thread runs at a time.
- A destroy, or a transfer with `from == 0`, makes the parked side return a `FiberKilled` error. That unwinds the fiber without running more wasm, which matches the browser's trap.
- The LLVM backend's user-space fibers (`fiber_user.rs`) snapshot globals into a fixed array of `MAX_GLOBALS` (64) slots. Loading a module with more fails with an error instead of truncating the snapshot.
- When a fiber ends (returns, or unwinds with `FiberKilled`), its worker joins an idle list (at most 512) and waits for the next `create`. A fiber's whole state is its globals and its stack in linear memory, and the next job overwrites both, so a used store is as good as a fresh one.
- Why pool: in game the engine creates ~1000 fibers/s. A fresh instantiation is ~200 µs, plus a thread spawn. Without the pool that was about half the process's CPU: a 45 s in-game run (release) took 22.5 s CPU unpooled and 11.6 s pooled, with 66 instantiations instead of one per fiber. Transfers (~5k/s) are futex handoffs costing a few µs each, so they don't show up.
- Rejected alternative: wasmtime async (user-space stack switching). Every host→wasm re-entry (malloc, embind, GPU and fetch callbacks) would have to become `call_async`, for switch costs that don't show up today.

## EM_ASM

Release builds keep `EM_ASM` source only in `WebClient.js`'s `ASM_CONSTS` (`Gr={9165958:()=>...}` minified, 59 blocks). `charon-webclient::parse_asm_consts` extracts it at startup (`WebClient.js` is downloaded next to the wasm). `asmconst.rs` matches blocks by source text, because addresses change every build. Unknown blocks log their source once and return 0.

## Fetch

`emscripten_fetch_t` layout and the readystate/progress/success sequence are documented at the top of `fetch.rs`. The cookie is attached only to `credentials` requests for `*.roblox.com` hosts. Request logs print the method, the URL without its query, and header names only. `js_fetch_file` (CDN assets from the fsindex) is cached under `.cache/webclient/<version>/assets/`.

## Rendering

`--window` makes `main` (the process main thread) run a winit event loop. Before the engine starts it creates a wgpu device for the window's surface. This mirrors `WasmPlayer.js`: a high-performance adapter, `requiredFeatures` = the adapter's subset of BC, BC-sliced-3D, ETC2, ASTC, rg11b10ufloat-renderable, float32-filterable and timestamp-query, and default limits. The engine runs on `wasm-main` and renders from there; wgpu objects are `Send + Sync`.

`gpu/imports.rs` ports the 58 WebGPU imports from the glue, with the glue's struct offsets:

- The engine allocates every WebGPU object in wasm (`emwgpuCreate<Kind>(0)`). `Objects` maps that address to the wgpu object, like the glue's `WebGPU.Internals.jsObjects`. `emwgpuDelete` drops it.
- `emscripten_webgpu_get_device` wraps the pre-made device with `emwgpuCreateQueue` and `emwgpuCreateDevice`, like `importJsDevice`.
- Enum tables are in `gpu/enums.rs`. They are 1-based (0 = undefined), except the binding-type enums, which start at 2.
- Render and compute passes are stored as `RenderPass<'static>` (`forget_lifetime`). Objects are cloned out of the table (wgpu handles are reference-counted) to avoid borrowing two entries at once.
- `presentBrowserFrame(device, texture, commandBuffer)` submits the frame, copies `texture` into the surface's current texture and calls `Queue::present`. The engine configures the surface itself (`wgpuSurfaceConfigure`, preferred format bgra8unorm). We add `COPY_DST` to the usage and pick the present mode from `--present-mode` (vsync by default; see [benchmarking.md](benchmarking.md)).
- Frame pacing (0.750+, `FFlagWebClientRafFramePacing`, in `platform.rs`): in the browser `presentBrowserFrame` parks the frame and a `requestAnimationFrame` loop presents it after `mark_raf_frame_ready`. We already present in `presentBrowserFrame`, so `mark_raf_frame_ready` and `swap_raf_frame_now` only bump the count `raf_swap_count` returns. `raf_interval_ms` reports the host's rAF interval (16.67 ms when uncapped).
- `wgpuDeviceGetAdapterInfo` (0.750+, used while `FFlagRenderWebGpuAdapterInfo` is on) fills `WGPUAdapterInfo` like the glue's `fillAdapterInfoStruct`: one `malloc` block holds the strings, `vendor` is the browser-style lowercase name, `description` the wgpu adapter name, backend type WebGPU, vendor and device IDs 0, plus wgpu's subgroup sizes. A chained subgroup-matrix struct gets zero configs.
- WebCodecs video decoding (`rbxWebCodecs*`, 0.750+, `webcodecs.rs`) isn't ported. We answer like a browser that rejects every decoder config: `rbxWebCodecsCheckConfigSupport` stores -1 into the status word the engine polls, and `rbxWebCodecsCreate` returns 0.
- `mapAsync` and `getCompilationInfo` complete through `emwgpuOn*Completed`, posted to the calling thread's queue. A `wgpu-poll` thread calls `Device::poll`.
- WebGPU reports errors through the device, so a failing import logs (rate-limited) and returns 0 instead of trapping, and wgpu panics are caught. Uncaptured device errors are logged.
- The EM_ASM blocks `rbxDeviceLost?1:0` / `.lost.then` must answer "not lost". If they answer "lost", the engine recreates its renderer every frame and never draws.

Shutdown stops the poll thread and keeps the window alive until `process::exit`. Dropping the window while the surface lives segfaults in the Vulkan driver.

## WebTransport

The game-server connection (`DFLog::RbxTransportWasmRna`, "RNA") is WebTransport over HTTP/3. `webtransport.rs` ports the glue's `rbx_wasm_rna_*` imports onto [`wtransport`](https://docs.rs/wtransport) (quinn + rustls, `aws-lc-rs` provider). The module doc comment has the details; in short:

- `connect_js(id, url, hashes, nhashes, ring data/head/tail, slot size, slot count, l, f, compat, h, stats_ms)`. The engine passes one base64 SHA-256 `serverCertificateHashes` entry for its `*.qdmux.roblox.com:<port>/wt` URL, so we pin it like the browser (`with_server_certificate_hashes`). Without hashes we use the OS roots. The CONNECT request carries `origin: https://play.roblox.com`.
- Only **unidirectional** streams and datagrams are used. Incoming uni streams get ids 3, 7, 11, ... and start paused. Outgoing ids come from the engine.
- Received bytes go through a ring of `slot_count` × `slot_size` slots (32 × 64 KiB today) with atomic u32 `head`/`tail` counters. We write a slot only when `head - tail < slot_count`, then report `on_receive_ring_slot`. A stream waits for `receive_ring_consumed_js` after each slot. A datagram that does not fit is dropped and counted.
- The callbacks (`rbx_wasm_rna_on_*`) are **embind functions**, not wasm exports. They are called with `embind::call`. The glue defers every callback through one FIFO, so all of them are posted to the owner thread's queue in order, never called inline from an import.
- A connection belongs to the engine thread that called `connect`. Network I/O runs on tokio tasks: one session task that owns the `wtransport::Connection` and takes commands over an mpsc, plus one task per stream, the datagram reader, the accept loop and the stats poll. Results are posted to the owner queue, and wasm memory is written there.
- Flags: `l` reports WebTransport stream error codes and ignores session-level stream errors. HTTP/3 reset codes are mapped back to WT codes. `f` (`fixConnOwnership`) silences a connection once another one replaced its id. `h` asks for one `on_handshake` report. `stats_ms` polls quinn's stats into `on_connection_stats`, with -1 for values quinn doesn't have.
- A peer session close (`CLOSE_WEBTRANSPORT_SESSION`) becomes `on_connection_closed(code, reason class)`. The reason class is parsed like the glue's `mr()` (`RBX1:xxxxxxxx` or the first 4 bytes big-endian). Any other connection loss becomes `on_connect_error`, like a rejected `closed` promise.
- `js_web_client_start_webtransport_probe` does a real connect with a timeout and reports `succeeded` / `failed` / `timed_out` / `invalid_url`.

## Input

`input.rs`, plus the window side in `crates/charon-player/src/window.rs`. Linux targets Wayland and X11 is best-effort (see [development.md](development.md#platform-policy-wayland-first)).

- `emscripten_set_{keydown,keyup,mousedown,mouseup,mousemove,wheel,mouseenter,mouseleave,blur,focus}_callback_on_thread` record handlers. Passing callback 0 removes them. In the browser these calls are proxied to the page thread, and the engine registers them all on its main thread: mouse and wheel on `#canvas`, mouseup and keys on `document`, blur and focus on `window`. Each handler resolves its target thread like the glue's `getTargetThreadForEventCallback` (1 = main, 2 = caller).
- The window posts `input::Event`s to the **engine main thread's queue**. There, one reusable struct per kind is filled with the glue's layouts (see the module doc), and the callback `cb(eventType, struct, userData)` is called directly. If a handler targets another thread, it goes through the `_emscripten_run_callback_on_thread` export, as the glue does.
- Coordinates: the canvas is the window's physical size at device pixel ratio 1, so physical cursor positions are canvas pixels. Keys follow Chrome. `key` comes from winit's logical key, `code` from the physical key (winit's `KeyCode` names are the W3C codes, except `Super*` → `Meta*`), and `keyCode`/`which` are the legacy US-layout numbers. Wheel line steps are reported as 100 px with `deltaMode` 0.
- Pointer lock: `emscripten_request_pointerlock` succeeds. The window then grabs the cursor (`CursorGrabMode::Locked`, which is pointer-constraints on Wayland). While locked, `movementX/Y` come from raw `DeviceEvent::MouseMotion` (relative-pointer). The grab is released while the window is unfocused and restored on focus. The OS cursor is kept hidden over the window so only the engine's own cursor is shown.
- Text input (`text_input.rs`, `gpu/overlay.rs`): ports `choose_current_text_input`, `focus_text_input`, `blur_text_input`, `reset_current_text_input`, `sync_text_and_pos`, `copy_pending_text`, `update_text_box_rect`, `set_text_box_overlay`, `set_text_color`, `set_text_box_{horiz,vert}_alignment` and `setup_font`. From 0.750, behind `FFlagWASMWebKeyboardRefactor`, the engine can use `html_text_input_*` instead. These share the same handlers: `show`/`hide`/`focus`/`blur`/`set_rect`/`set_font`/`set_overlay`/`set_text_color`/`set_{x,y}_alignment` map onto the calls above. `set_text` (caret to end) and `set_selection(anchor, focus)` replace `sync_text_and_pos`. `copy_pending_text(dst, len)` copies at most `len` bytes. `set_read_only` makes edits from keys and IME no-ops. `set_line_height` sets the overlay's line height. `set_clip_insets` and `shift_canvas` only move DOM elements, so they are ignored. Edits from `KeyEvent::text` and winit `WindowEvent::Ime` (`Commit`/`Preedit`) store UTF-8 bytes in `pending_bytes` and call `on_virtual_text_changed(len, start, end)` (or `on_return_pressed` on single-line Enter). While focused with `set_text_box_overlay(1)`, the engine hides its own text and `gpu/overlay.rs` composites the text, selection and caret onto the presented frame (see [Host overlays](#host-overlays)). `setup_font(name, path, weight, size, italic, fromBuf)` is the glue's `FontFace` load: the host downloads `path` (relative paths resolve against the engine CDN base and are cached under the version's `assets/`) and registers it with Parley as family `rbx-<name>` with that weight and style, so the overlay uses the font the game set on the `TextBox`. Until the download lands, or if it fails, system sans-serif is used.

## Host overlays

`gpu/overlay.rs` draws everything the host adds on top of the engine's frame, in `presentBrowserFrame` after the copy to the surface texture. Text is laid out with [Parley](https://docs.rs/parley) and rasterized with [`vello_cpu`](https://docs.rs/vello_cpu). Each overlay is its own layer: it is rasterized into a pixmap the size of its own rect (not the whole window), uploaded to a texture and blended with a viewport-sized quad (premultiplied alpha). The GPU `vello` crate is not used because it pins its own `wgpu` major version, and the engine's `wgpu` must stay on the version whose API it is ported to.

- Focused `TextBox`: the text, selection and caret, clipped to the box. Single-line text that is wider than the box scrolls so the caret stays visible.
- `--show-debug` HUD (top left, under the engine's top bar): FPS, average and p99 frame time over the last 120 presents (the numbers refresh every 250 ms), a frame-time graph with a 60 FPS line, resolution and backend, adapter, wasm linear memory and process RSS, engine thread and GPU object counts, the overlay's own CPU time, uptime and frame number.

## Audio

`audio.rs` ports FMOD's `audio-processor-fast.js` AudioWorklet path onto [`cpal`](https://docs.rs/cpal), wired through the audio `EM_ASM` blocks in `asmconst.rs`. On Linux it selects `HostId::PipeWire` first, falling back to `cpal::default_host()` (best-effort):

- FMOD allocates a planar `f32` double buffer (`2 × channels × buffer_size` floats) and a 32-bit futex word in shared wasm memory, then passes their offsets in `mFastpathPayload`.
- Because there is no browser autoplay gate natively, we call the `resume_audio()` embind function once FMOD registers its fastpath buffer.
- A small `audio-ctl` thread owns the `cpal::Stream`. On the realtime audio callback, each time a half-buffer starts (`frame_pos == 0`) it writes `(buffer_flag ^ 1) + 1` (`1` = fill half 0, `2` = fill half 1) to `sync_offset` and wakes FMOD's mixer thread with `SharedMemory::atomic_notify`, then interleaves samples from `buffer_flag` into the output buffer. No allocations, locks or wasm calls happen on the audio thread.

## WebSocket

`websocket.rs` implements the `emscripten_websocket_*` imports on [`tokio-tungstenite`](https://docs.rs/tokio-tungstenite) over rustls (`rustls-tls-native-roots`). Each socket runs on a tokio task and posts `onopen`, `onmessage`, `onerror` and `onclose` callbacks to `rt.main_queue`, using one reusable 520-byte `EmscriptenWebSocket*Event` struct. The `.ROBLOSECURITY` cookie is attached only to `*.roblox.com` URLs (via `Net::cookie_header_for`) and query strings are stripped from logs.

## Not implemented (no-ops by design)

Touch, gamepad, WebGL, telemetry, crash reporting.
