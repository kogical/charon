# Downloads and endpoints

## Engine files

Base: `https://setup.rbxcdn.com/webclient/<clientVersionUpload>-RobloxWebClient/`

| File | Size (0.749) | Notes |
|---|---|---|
| `WasmPlayer.js` | 44 KB | Host script (see boot-chain.md) |
| `WebClient.js` | 171 KB | Emscripten glue, minified |
| `WebClient.wasm` / `WebClient.wasm.br` | 104 MB / 23.9 MB | Same module. `.br` is served with `Content-Encoding: br` and is what `WasmPlayer.js` requests; `just webclient-fetch` grabs the plain one |
| `WebClient.fsindex.txt` | 56 KB, 2913 entries | Asset index for the engine's virtual FS |
| `audio-processor-fast.js` | 2 KB | AudioWorklet processor |
| `<path from fsindex>` | varies | Assets fetched on demand (or all prefetched if `FFlagWasmPrefetchAllAssets`). 130 MB total. Largest: `/shaders/shaders_webgpu.pack` (32 MB), `NotoSansCJKjp-Regular.otf` (16 MB), `InExperience.rbxm` (16 MB) |

Current version: `GET https://clientsettings.roblox.com/v2/client-version/WebClientApp` → `{"version","clientVersionUpload","bootstrapperVersion"}`. Non-production channels: `/v2/client-version/WebClientApp/channel/<name>` with header `Roblox-Channel-Token`.

### fsindex format

```
rbxfsindex 1\n
<shared-prefix-len>\t<suffix>\t<size>\n   (repeated)
```

Front-coded: each path = first `shared-prefix-len` bytes of the previous path + `suffix`. Paths are relative to the engine base. The page hands the raw bytes to the engine (`rbx_fs_load_index`) along with the base URL (`rbx_fs_set_base_url`); the engine fetches assets itself through `js_fetch_file`.

## HTTP endpoints used by the page/host scripts

| Endpoint | Used by | Purpose |
|---|---|---|
| `users.roblox.com/v1/users/authenticated` | page, WasmPlayer | Signed-in check + user id |
| `clientsettings.roblox.com/v2/user-channel?binaryType=WebClientApp` | WasmLoader | Channel enrollment (cookies) |
| `clientsettings.roblox.com/v2/client-version/WebClientApp` | WasmLoader | Engine version |
| `clientsettingscdn.roblox.com/v2/settings/application/WebClientApp[/bucket/<channel>]` | WasmPlayer | Fast flags (~25k), passed to `set_preloaded_flags` |
| `locale.roblox.com/v1/locales/user-localization-locus-supported-locales` | WasmPlayer | Account locales |
| `apis.roblox.com/universes/v1/places/<placeId>/universe` | page | Title only |
| `games.roblox.com/v1/games?universeIds=`, `/v1/games/icons`, `/v1/games/multiget/thumbnails` | page, WasmPlayer | Loading screen |
| `sentry-relay.rbxinfra.com/api/26/envelope/` | page, glue | Crash/error reports |
| `apis.roblox.com/...` (event stream) | page | Telemetry counters |

## Hosts referenced inside the engine binary

From strings in `WebClient.wasm`: `www`, `apis`, `assetdelivery`, `assetgame`, `contentdelivery`, `client-telemetry`, `ecsv2`, `tracing`, `tracing-grpc` `.roblox.com`; `apis`, `tr`, `trs`, `fts`, `c0ak`, `c0cfly`, `c0hw`, `c0ll` `.rbxcdn.com`; `*.qdmux.roblox.com`. Game-server traffic goes over WebTransport (the `rbx_wasm_rna_*` imports) with WebSocket also present.

## Not downloaded

There's no separate data/preload bundle; everything outside the wasm comes through the fsindex VFS or the engine's own HTTP. The OPFS cache (`navigator.storage.getDirectory()`) persists assets between sessions.
