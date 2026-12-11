# Files and endpoints

Verified: 2026-12-11 · Covers: `crates/charon-webclient/src`, `compat/baseline.json`

What the web client downloads and which hosts it talks to. Download code: `crates/charon-webclient/`. Verified against `version-aef21dbbee1e453e` (0.749).

## Engine files

Base URL: `https://setup.rbxcdn.com/webclient/<clientVersionUpload>-RobloxWebClient/`. `just webclient-fetch [version]` downloads a build into `.cache/webclient/<version>/`.

| File | Notes |
|---|---|
| `WasmPlayer.js` | Page-side host script |
| `WebClient.js` | Emscripten glue, minified. The reference for every import, and the source of `EM_ASM` blocks |
| `WebClient.wasm` (`.wasm.br`) | The engine. The browser fetches the brotli copy |
| `WebClient.fsindex.txt` | Index of the engine's virtual file system |
| `audio-processor-fast.js` | AudioWorklet |
| paths from the fsindex | Assets fetched on demand through `js_fetch_file` (shaders, fonts, core scripts) |

Current version: `GET clientsettings.roblox.com/v2/client-version/WebClientApp` returns `version` and `clientVersionUpload`. `charon-player latest-version` prints it.

**fsindex** (`fsindex.rs`): `rbxfsindex 1` header, then front-coded lines `<shared-prefix-len>\t<suffix>\t<size>`. Paths are relative to the base URL. `charon-player fsindex <file>` summarises one.

## Endpoints the page and host use

| Endpoint | Purpose |
|---|---|
| `users.roblox.com/v1/users/authenticated` | Signed-in check and user id |
| `clientsettings.roblox.com/v2/user-channel`, `/v2/client-version/WebClientApp` | Channel and engine version |
| `clientsettingscdn.roblox.com/v2/settings/application/WebClientApp` | Fast flags, passed to `set_preloaded_flags` |
| `locale.roblox.com/v1/locales/...` | Account locales |
| `games.roblox.com/v1/games...` | Loading-screen title and thumbnails |

The engine itself talks to many `*.roblox.com` and `*.rbxcdn.com` hosts over HTTP, to `realtime-signalr.roblox.com` over WebSocket, and to game servers (`*.qdmux.roblox.com`) over WebTransport.
