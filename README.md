<p align="center">
  <img src="docs/brand/charon-banner.svg" alt="Charon: carrying the Roblox client from Chromium to native Rust" width="100%">
</p>

<br>

---

<br>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/charon-logotype-on-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/brand/charon-logotype-on-light.svg">
    <img src="docs/brand/charon-logotype-on-light.svg" alt="Charon" width="320">
  </picture>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="License: Apache-2.0"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/rust-edition%202024-orange.svg" alt="Rust Edition 2024"></a>
  <a href="docs/development.md"><img src="https://img.shields.io/badge/platform-Linux%20(Wayland%20%2B%20PipeWire)-brightgreen.svg" alt="Platform: Linux (Wayland + PipeWire)"></a>
  <a href="#what-works"><img src="https://img.shields.io/badge/status-experimental-yellow.svg" alt="Status: experimental"></a>
</p>

<p align="center">
  <strong>Run Roblox's official web client natively, without a browser.</strong>
</p>

> [!CAUTION]
> ## Not affiliated with Roblox
>
> charon is an independent, unofficial project. Roblox Corporation did not make it, is not involved with it, does not support it, and has not approved it in any way.
>
> - Not connected to Roblox Corporation: not partners, not employees, not sponsored.
> - Contains no Roblox code, files, or assets. At runtime it downloads the official web client directly from Roblox's servers, just as a web browser does.
> - "Roblox" is a trademark of Roblox Corporation, used here only to describe compatibility. Third-party marks in the banner belong to their respective owners (see [brand notes](docs/brand/README.md)).
> - Please do not contact Roblox for help with charon; report issues here instead.
> - You are responsible for following [Roblox's Terms of Use](https://www.roblox.com/info/terms).

---

## Why charon?

charon is built primarily for Linux, targeting **Wayland** and **PipeWire** first (with X11 and other audio backends best-effort). Nothing prevents compiling it on other operating systems, though Windows, macOS, Android, and iOS already have official native clients.

On Linux, existing community compatibility layers run the official x86-64 Android build by providing an Android/Bionic compatibility layer and shimming the JNI/Java OS interface onto native Linux APIs. charon explores a different path: hosting the unmodified official WebAssembly client directly in a native Rust runtime (`wasmtime`), replacing the browser's JavaScript glue with native graphics (`wgpu`), windowing (`winit`), audio (`cpal`), and networking (`wtransport` / `tokio-tungstenite`).

## What works

charon can join live experiences and render them natively:

- **Graphics** — native WebGPU rendering via `wgpu` (Vulkan) in a `winit` window, with borderless fullscreen (`F11`)
- **Networking** — live game-server transport over native WebTransport (HTTP/3) and WebSocket
- **Input** — keyboard, mouse, scroll wheel, window focus, and Wayland pointer lock
- **Text** — in-game text input, IME, and focused text-box rendering
- **Audio** — native playback via `cpal` (PipeWire first on Linux)
- **Caching** — local caching of compiled Wasm modules and downloaded assets

Not yet implemented:

- Gamepad and touch input
- Built-in login flow (currently reads `.ROBLOSECURITY` from `.secrets/roblosecurity`)

## Quick start

Prerequisites: Rust (toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml)) and [`just`](https://github.com/casey/just). See [`docs/development.md`](docs/development.md) for full setup details.

```sh
just secret-set          # save your login cookie locally (never committed)
just icons-install       # optional: install Wayland desktop entry & hicolor icons
just play 2551991523     # join a place in a native window
```

For release performance:

```sh
cargo build --release -p charon
target/release/charon run --window --place 2551991523
```

Other common commands:

```sh
just                     # list all recipes
just ci                  # format check, clippy, and tests
just icons               # generate hicolor PNG/SVG icons & .desktop into .cache/icons/
```

## Documentation

All technical details live in [`docs/`](docs/README.md):

- [Architecture](docs/architecture.md) — browser-to-native mapping, crate layout, and open problems
- [Engine host](docs/host.md) — runtime, threading, rendering, audio, input, and networking
- [Version drift](docs/version-drift.md) — ABI fingerprinting, preflight checks, and client updates
- [Development](docs/development.md) — toolchain, `just` recipes, Wayland/PipeWire policy, and scripted testing
- [Brand assets](docs/brand/README.md) — SVG sources, colour palette, and third-party mark attributions

## License

Licensed under the [Apache-2.0](LICENSE) license.
