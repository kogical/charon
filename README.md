# charon

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange.svg)](rust-toolchain.toml)
[![Platform](https://img.shields.io/badge/platform-Linux%20(Wayland%20%2B%20PipeWire)-brightgreen.svg)](docs/development.md)
[![Status](https://img.shields.io/badge/status-experimental-yellow.svg)](#what-works)

Run Roblox's official web client natively, without a browser.

> [!CAUTION]
> ## Not affiliated with Roblox
>
> charon is an independent, unofficial project. Roblox Corporation did not make it, is not involved with it, does not support it and has not approved it in any way.
>
> - Not connected to Roblox Corporation: not partners, not employees, not sponsored.
> - Contains no Roblox code, files or assets. At runtime it downloads the official web client directly from Roblox's servers, just as a web browser does.
> - "Roblox" is a trademark of Roblox Corporation, used here only to describe compatibility.
> - Please do not contact Roblox for help with charon; report issues here instead.
> - You are responsible for following [Roblox's Terms of Use](https://www.roblox.com/info/terms).

---

## Why charon?

charon is built primarily for Linux, targeting Wayland and PipeWire first (with X11 and other audio backends best-effort). Nothing prevents compiling it on other operating systems, though Windows, macOS, Android and iOS already have official native clients.

On Linux, existing community compatibility layers run the official x86-64 Android build by providing a lightweight Android/Bionic compatibility layer and shimming the JNI/Java OS interface onto native Linux APIs. charon explores a different approach: hosting the unmodified official WebAssembly client directly in a native Rust runtime, replacing the browser's JavaScript glue with native graphics, windowing, audio and networking.

## What works

charon can join live experiences and render them natively:

- Native WebGPU rendering via wgpu (Vulkan) in a winit window
- Live game-server networking over native WebTransport (HTTP/3) and WebSocket
- Keyboard, mouse, scroll wheel, focus and Wayland pointer lock
- In-game text input, IME and focused text-box rendering
- Native audio playback via cpal (PipeWire first on Linux)
- Local asset caching

Not yet implemented:

- Gamepad and touch input
- Built-in login flow (currently reads `.ROBLOSECURITY` from `.secrets/roblosecurity`)

## Quick start

```sh
just secret-set          # save your login cookie locally (never committed)
just play 2551991523     # join a place in a native window
```

Other common commands:

```sh
just                     # list all recipes
just ci                  # format check, clippy and tests
```

For release performance:

```sh
cargo build --release -p charon
target/release/charon run --window --place 2551991523
```

## Documentation

All technical details live in [`docs/`](docs/README.md):

- [Architecture](docs/architecture.md) — browser-to-native mapping and crate layout
- [Engine host](docs/host.md) — runtime, threading, rendering, audio, input and networking
- [Development](docs/development.md) — toolchain, recipes, platform policy and scripted testing

## License

Licensed under the [Apache-2.0](LICENSE) license.
