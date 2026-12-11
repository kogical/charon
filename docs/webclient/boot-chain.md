# Boot chain

Verified: 2026-12-11 · Covers: `crates/charon-host/src/player.rs`, `compat/baseline.json`

How the browser goes from `play.roblox.com/games/start?placeId=<id>` to a running game. charon reproduces the `WasmPlayer.js` part in `crates/charon-host/src/player.rs`. Verified against `version-aef21dbbee1e453e` (0.749); re-check with `just webclient-fetch`.

```
play.roblox.com (Next.js page)
  ├─ users.roblox.com/v1/users/authenticated     (401 → redirect to login)
  ├─ sets window.robloxWasmHostConfig, loads /<build>/assets/webclient/WasmLoader.js
  └─ WasmLoader.js
       ├─ clientsettings: user channel, then client version → clientVersionUpload
       └─ loads {engineBase}/WasmPlayer.js    engineBase = setup.rbxcdn.com/webclient/<upload>-RobloxWebClient
            ├─ one-tab lock ("roblox-webclient-active")
            ├─ fetches WebClient.wasm.br, WebClient.js, fast flags, fsindex, locales
            ├─ picks WebGPU (else WebGL2), creates shared memory (FIntWasmMemoryPages)
            ├─ createWebClient(Module): instantiate, start pthread workers (stub.js)
            ├─ onRuntimeInitialized: load fsindex, configure through embind (engine-api.md)
            └─ main(); the engine joins the place
```

| Layer | Role |
|---|---|
| Next.js page | Auth and rollout gates, telemetry, injects `WasmLoader.js` |
| `WasmLoader.js` | Resolves channel and engine version, injects `WasmPlayer.js` |
| `WasmPlayer.js` | The real host: flags, memory, WebGPU device, input elements, embind setup, exit |
| `WebClient.js` | Emscripten glue: implements every wasm import in JS, workers, JSPI wrappers |
| `stub.js` | Worker entry; loads the glue after checking the CDN prefix |
| `audio-processor-fast.js` | AudioWorklet reading FMOD's buffer from shared memory |

## Auth

In the browser the engine never sees `.ROBLOSECURITY`: requests use `credentials: "include"` and the browser adds cookies. `WasmPlayer.js` also has a dev-harness path (off `roblox.com`) with an explicit cookie and an API proxy. A native host is in the harness's position: it must attach the cookie itself.

The page redirects signed-out users to the login page and ineligible users back to `www.roblox.com` (rollout gate keyed on user id).
