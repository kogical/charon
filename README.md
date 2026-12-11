<p align="center">
  <img src="assets/brand/charon-banner.svg" alt="Charon: carrying the Roblox client from Chromium to native Rust" width="100%">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/charon-logotype-on-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/charon-logotype-on-light.svg">
    <img src="assets/brand/charon-logotype-on-light.svg" alt="Charon" width="240">
  </picture>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="License: Apache-2.0"></a>
  <a href="docs/dev/setup.md"><img src="https://img.shields.io/badge/platform-Linux-brightgreen.svg" alt="Platform: Linux"></a>
  <a href="#what-works"><img src="https://img.shields.io/badge/status-alpha-orange.svg" alt="Status: alpha"></a>
</p>

<p align="center">
  <strong>Run Roblox's official web client natively on Linux, without a browser.</strong>
</p>

> [!CAUTION]
> ## Not affiliated with Roblox
>
> charon is an independent, unofficial project. Roblox Corporation did not make it, is not involved with it, does not support it, and has not approved it in any way.
>
> - Not connected to Roblox Corporation: not partners, not employees, not sponsored.
> - Contains no Roblox code, files, or assets. At runtime it downloads the official web client directly from Roblox's servers, just as a web browser does.
> - "Roblox" is a trademark of Roblox Corporation, used here only to describe compatibility. Third-party marks in the banner belong to their respective owners (see [brand notes](assets/brand/README.md)).
> - Please do not contact Roblox for help with charon; report issues here instead.
> - You are responsible for following [Roblox's Terms of Use](https://www.roblox.com/info/terms).

> [!WARNING]
> ## Alpha software
>
> charon is in alpha. We're still adding core features and haven't done extensive testing yet, so expect crashes, rendering glitches, and experiences that don't load. Please [report what breaks](https://github.com/kogical/charon/issues/new/choose).

## Why charon?

Roblox ships official native apps for Windows, macOS, Android, and iOS, leaving Linux players without one. Existing community tools bridge that gap by running the Android mobile build through a compatibility layer.

charon takes a different route. It runs Roblox's unmodified WebAssembly web client directly in a native Linux desktop app, translating its WebGPU graphics, audio, input, and networking straight to your system instead of running inside a web browser.

## What works

You can join live experiences and play them in a native window:

- **Native graphics** with WebGPU rendering and borderless fullscreen (`F11`)
- **Live multiplayer** with direct game-server networking
- **Desktop controls** including keyboard, mouse, scroll wheel, and pointer lock
- **In-game text** with chat, text boxes, and IME input
- **Native audio** playback
- **Faster repeat launches** via local caching of the client and downloaded assets

Not yet supported:

- Gamepad and touch input
- Built-in login flow (currently uses a locally saved session cookie)

## Quick start

Requires Rust and [`just`](https://github.com/casey/just). See [development setup](docs/dev/setup.md) for full instructions, release builds, and desktop integration.

```sh
just secret-set          # save your login cookie locally (never committed)
just play 2551991523     # join an experience in a native window
just run                 # open the Charon app (builds the player too)
```

## Documentation

All technical and contributor documentation lives in [`docs/`](docs/README.md):

- [Architecture](docs/overview/architecture.md) — browser-to-native mapping and crate layout
- [Engine host](docs/README.md#where-to-look) — compilers, threading, rendering, audio, input, and networking
- [Core app](docs/app/overview.md) — accounts, XDG storage, settings, and launching the player
- [Version drift](docs/webclient/version-drift.md) — client update checks and compatibility tracking
- [Development](docs/dev/setup.md) — toolchain, `just` recipes, Wayland/PipeWire policy, and testing
- [Brand assets](assets/brand/README.md) — SVG sources, colour palette, and third-party mark attributions

## License

Licensed under the [Apache-2.0](LICENSE) license.
