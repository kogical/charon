# Engine API (host → engine)

Verified: 2026-12-11 · Covers: `crates/charon-host/src/player.rs`, `crates/charon-host/src/embind.rs`, `compat/baseline.json`

What the page calls on the engine, which charon mirrors in `crates/charon-host/src/player.rs`. Most calls are embind functions (`embind.rs`). Verified against `version-aef21dbbee1e453e` (0.749).

## Start-up, in order (after `onRuntimeInitialized`)

1. VFS: `rbx_fs_set_base_url`, `rbx_fs_load_index` (raw fsindex bytes), `rbx_fs_add_file` (writes `/appData/LocalStorage/appStorage.json`).
2. Config: `set_roblox_base_url`, `set_channel` (`""` = production), `set_pretend_platform`, `set_preloaded_flags` (fast flags JSON), `set_cached_ixp_settings`, `set_account_locales`.
3. Join: `set_place_id`, `set_launch_params` (JSON with `placeId`, optional `launchData`, `gameInstanceId`, `accessCode`, …), `set_authenticated_user_id`.
4. Telemetry consent and tracking ids.

Then `main()` runs and the engine drives `main_loop_iteration` through `schedule_main_loop`.

## Runtime calls

`update_pixel_ratio`, `notify_fullscreen_change`, `resume_audio`, `on_virtual_text_changed` / `on_return_pressed` (text input), microprofile capture.

## Engine → page

Window callbacks: `__resolveGameExit({reason})` (game ended: `leave`, `native_exit`, `join_failed`, …), `__onDefaultLoadingScreenRemoved()` (first frame).

## Launch URL

`play.roblox.com/games/start` takes `placeId`, `userId` (follow), `launchData`, `gameInstanceId`, `accessCode`, `linkCode`. charon's `--launch-data` sets `launchData` the same way; games read it with `Player:GetJoinData().LaunchData`.

## Graphics overrides

The web client defaults to a mobile rendering profile. charon's desktop overrides (fast flags) are listed in `crates/charon-webclient/src/graphics.rs`, shared by the host and the app's Graphics settings.
