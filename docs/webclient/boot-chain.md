# Boot chain

How `https://play.roblox.com/games/start?placeId=<id>` goes from a URL to a running game.

```
play.roblox.com (Next.js page)
  └─ auth check ─────────────── users.roblox.com/v1/users/authenticated  (401 → redirect to www.roblox.com/login)
  └─ sets window.robloxWasmHostConfig = { server: "prod", useCdnBinary: true, workerStubUrl }
  └─ <script> /<build>/assets/webclient/WasmLoader.js
        └─ clientsettings.roblox.com/v2/user-channel?binaryType=WebClientApp     → channel + token
        └─ clientsettings.roblox.com/v2/client-version/WebClientApp[/channel/X] → clientVersionUpload
        └─ engineBase = https://setup.rbxcdn.com/webclient/<clientVersionUpload>-RobloxWebClient
        └─ <script> {engineBase}/WasmPlayer.js
              └─ tab mutex (navigator.locks "roblox-webclient-active", localStorage fallback)
              └─ start fetching {engineBase}/WebClient.wasm.br (23.9 MB brotli → 104 MB)
              └─ <script> {engineBase}/WebClient.js           (Emscripten glue, defines createWebClient)
              └─ in parallel: fast flags, WebClient.fsindex.txt, account locales
              └─ pick renderer: WebGPU (FFlagWasmPreferWebGPU) else WebGL2
              └─ new WebAssembly.Memory({initial = maximum = FIntWasmMemoryPages (default 32768 = 2 GiB), shared: true})
              └─ createWebClient(Module) → instantiate wasm, spin up pthread workers via stub.js
              └─ onRuntimeInitialized: load fsindex into VFS, push config via embind setters (see engine-api.md)
              └─ main() runs; engine joins the place; window.__resolveGameExit resolves on leave
```

## Layers

| Layer | Served from | Role |
|---|---|---|
| Next.js page | `play.roblox.com` | Auth gate, rollout gate, telemetry, writes `robloxWasmHostConfig`, injects `WasmLoader.js` |
| `WasmLoader.js` | `play.roblox.com/<build>/assets/webclient/` | Resolves channel + engine version, injects `WasmPlayer.js` from the CDN |
| `WasmPlayer.js` | engine base (CDN) | The real host: loading UI, flags, memory, WebGPU device, input elements, embind config, exit handling |
| `WebClient.js` | engine base (CDN) | Emscripten-generated glue: implements all 349 wasm imports in JS, pthread workers, JSPI wrappers |
| `stub.js` | `play.roblox.com/<build>/assets/webclient/stub.js?src=<WebClient.js>` | Worker entry: `importScripts` the glue after checking the URL is on an allowed CDN prefix |
| `audio-processor-fast.js` | engine base | AudioWorklet that copies from a double-buffered region of wasm memory, synced by `Atomics.notify` |
| `WebClient.wasm` | engine base | The engine (C++ → Emscripten). See [wasm-module.md](wasm-module.md) |

## Auth

- In production (page on `*.roblox.com`) the engine never sees the `.ROBLOSECURITY` cookie: every engine request uses `fetch`/XHR with `credentials: "include"`, and the browser attaches cookies.
- `WasmPlayer.js` also contains a dev-harness path (off `roblox.com`, driven by `window.__wasmDevSettings`) with an explicit `authCookie`, an `apiProxy` that rewrites URLs and adds auth headers, and a "cookie pool". A native host is in the same position as that harness: it must attach the cookie itself.
- The authenticated user id comes from `/v1/users/authenticated` and is passed in with `set_authenticated_user_id`.

## Gates

- Signed out → redirect to `www.roblox.com/login?returnUrl=...&wasmRedirect=1`.
- There is also a rollout/eligibility check keyed on user id; ineligible users are redirected back to `www.roblox.com` (counter `WasmPlay_Redirect`). There is a "playtester bypass" path (`WasmPlay_PlaytesterBypass`).
- Only one tab may run the engine (`roblox-webclient-active` lock).
