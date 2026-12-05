# Engine API (host → engine)

What `WasmPlayer.js` calls on the engine after `onRuntimeInitialized`, in order. These are embind functions on `Module` unless noted.

| Call | Value |
|---|---|
| `rbx_fs_set_base_url(engineBase)` (cwrap) | CDN base for VFS assets |
| `rbx_fs_load_index(ptr, len)` (cwrap) | Raw `WebClient.fsindex.txt` bytes; returns asset count |
| `rbx_fs_preload_asset(path, ptr, len)` (cwrap) | Only if prefetching |
| `rbx_fs_add_file(path, bytes, len)` (cwrap) | Writes `/appData/LocalStorage/appStorage.json` (+ sitetest variants) |
| `set_roblox_base_url("https://www.roblox.com/")` | |
| `set_channel(name)` | `""` = production |
| `set_pretend_platform("desktop" \| "mobile")` | |
| `set_preloaded_flags(json)` | Full `/v2/settings/application/WebClientApp` response with `BaseUrl` added |
| `set_cached_ixp_settings(json)` | From `localStorage["rbxIxpSettings.v1"]` |
| `set_account_locales(roblox, game)` | e.g. `en_us` |
| `set_place_id(id)` | From `?placeId=` |
| `set_launch_params(json)` | `{placeId, userId?, launchData?, gameInstanceId?, accessCode?, linkCode?}` |
| `set_authenticated_user_id(id)` | |
| `set_browser_tracker_id(id)` | From cookie `RBXEventTrackerV2` → `browserid` |
| `set_can_store_telemetry(bool)`, `set_session_tracking(id, json)` | Telemetry consent |

`appStorage.json` contents (the `V` object) include `WebLogin: "2"`, `RobloxLocaleId`, `GameLocaleId`.

## Runtime calls

| Call | When |
|---|---|
| `update_pixel_ratio(dpr)` | resize / DPR change |
| `notify_fullscreen_change(bool)` | fullscreenchange |
| `resume_audio()` | first user gesture |
| `on_virtual_text_changed(len, selStart, selEnd)`, `on_return_pressed()`, `update_virtual_keyboard_bounds(...)` | Text input overlay (`#input-textarea`, `#input-input`) |
| `start/stop_microprofile_capture()`, `dump_microprofile_html(n)` | Profiling, exposed as `window.startMicroProfile` etc. |
| `_web_client_record_browser_event(id)` | JS errors / unhandled rejections |
| `_main_loop_iteration` (export) | Driven by `schedule_main_loop` (requestAnimationFrame) |

## Callbacks engine → host (window globals)

- `window.__resolveGameExit({reason, ...})`: game ended; reasons include `leave`, `native_exit`, `join_failed`.
- `window.__onDefaultLoadingScreenRemoved()`: first frame rendered.
- `window.__downloadMicroProfile(bytes, name, mime)`.

## Launch URL params (`play.roblox.com/games/start`)

`placeId` (required for a game), `userId` (follow a user), `launchData`, `gameInstanceId`, `accessCode`, `linkCode`/`privateServerLinkCode`, `renderer=webgpu|webgl` (only if `FFlagWebClientRenderQueryParams`).
