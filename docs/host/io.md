# Host I/O: network, audio, input, glue

Verified: 2026-12-11 · Covers: `crates/charon-host/src/fetch.rs`, `crates/charon-host/src/net.rs`, `crates/charon-host/src/websocket.rs`, `crates/charon-host/src/webtransport.rs`, `crates/charon-host/src/opfs.rs`, `crates/charon-host/src/audio.rs`, `crates/charon-host/src/input.rs`, `crates/charon-host/src/text_input.rs`, `crates/charon-host/src/asmconst.rs`

Where each browser I/O API lives in `crates/charon-host/src/`. Every module's doc comment has the details (struct layouts, call order); this is the map.

| Imports | File | Native side |
|---|---|---|
| `emscripten_start_fetch`, `js_fetch_file` | `fetch.rs`, `net.rs` | reqwest on tokio. CDN assets cached under `<cache>/webclient/<version>/assets/` |
| `emscripten_websocket_*` | `websocket.rs` | tokio-tungstenite over rustls |
| `rbx_wasm_rna_*` (game server, WebTransport) | `webtransport.rs` | wtransport (quinn + rustls) |
| `rbx_opfs_*` (asset cache) | `opfs.rs` | plain files under `<cache>/opfs/` |
| FMOD AudioWorklet fast path | `audio.rs` | cpal (PipeWire first) |
| `emscripten_set_*_callback_on_thread` | `input.rs` | winit events from the window |
| text input overlay, `html_text_input_*` | `text_input.rs` | winit text and IME, drawn by `gpu/overlay.rs` |
| `emscripten_asm_const_*` (`EM_ASM`) | `asmconst.rs` | hand-ported blocks |
| `_embind_register_*` | `embind.rs` | minimal registry for calling engine functions |
| anything unimplemented | `imports.rs` | stub that returns 0 |

To add an import, write it with the `imp!` macro (`imports.rs`) in the module that owns the API, in that module's `register` function.

## Rules that hold everywhere

- **Wasm never runs on tokio.** Network tasks post results to the owning engine thread's queue; wasm memory is written there.
- **The cookie** is attached only to `*.roblox.com` requests (`Net::cookie_header_for`). Logs show method, URL without query, and header names only.
- **Callbacks keep the glue's order.** For WebTransport, the engine's callbacks are embind functions (not exports), and the glue defers them through one FIFO, so charon posts them in order rather than calling them inline from an import.
- **EM_ASM matches by source text.** Release builds keep `EM_ASM` source only in `WebClient.js`'s `ASM_CONSTS`, extracted at start-up (`charon_webclient::parse_asm_consts`). Addresses change every build. Unknown blocks log their source once and return 0.

## Input notes

- The window posts input events to the engine main thread's queue, which fills the glue's event structs and calls the registered callback (or forwards to another thread the way the glue does).
- The canvas is the window's physical size at device pixel ratio 1. Keys follow Chrome (`key`, `code`, legacy `keyCode`).
- Pointer lock uses `CursorGrabMode::Locked` (pointer constraints on Wayland) with raw mouse motion; the grab is released while unfocused. The OS cursor stays hidden so only the engine's cursor shows.
- In-game text boxes: the engine hides its own text while focused, and the host draws it with the font the game set (`setup_font`), falling back to system sans-serif.

## Audio notes

FMOD mixes inside wasm into a shared double buffer; the cpal callback flips a futex word and wakes the mixer, like `audio-processor-fast.js`. Keep the audio callback free of locks and wasm calls, and of allocation after the first callback. There is no autoplay gate, so the host calls `resume_audio()` once FMOD registers its buffer. `--mute` still consumes audio, so timing stays the same.
