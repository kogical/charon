# charon (core app)

`crates/charon` is the core desktop app (`com.kogical.charon`) for managing Roblox accounts, settings, client builds, and launching the player (`charon-player`). Run it with `just run` (or `just run-release`, passing `--settings`, `--settings=graphics`, `--settings=client`, or `--settings=launch` to open directly to a settings section).

## UI stack

[gpui](https://gpui.rs), Zed's GPU UI framework. The standalone `zed-industries/gpui` repo is still a placeholder, so the workspace pulls `gpui` and `gpui_platform` from the zed monorepo at a pinned `rev` (root `Cargo.toml`). Bump both together. The first build compiles a lot (wgpu, font stack, Wayland/X11); later builds are incremental.

Agent skills for gpui and UI design are vendored in `.agents/skills/` (`.claude/skills` symlinks to it) (installed with `npx skills add`, pinned in `skills-lock.json`; `npx skills update -p` refreshes them).

## Views

The window opens on **Home**: a readiness pill showing the active client build, an editorial headline, a unified launch console (place ID input with `Ctrl+V` link parsing, `Ctrl+A`/`Ctrl+C`, plus the cobalt Play button and `Ctrl+Enter` shortcut), and a three-column configuration strip. Each column opens **Settings** (`Ctrl+,` toggles, `Esc` closes) directly at its section:

| Section | What it sets | Becomes |
|---|---|---|
| Graphics | One switch per desktop-graphics override group, all on by default; Max frame rate (Default, 60, 120, 144, 240; the in-game Maximum Frame Rate, written to the saved settings before launch) | Nothing when all are on; otherwise `--no-desktop-graphics` plus `--fflag K=V` for each group still on. `--max-fps N` unless Default |
| Client build | Latest (follow production) or Previous | `--client-version <previous>` for Previous |
| Launch | Experience, wasm memory, stats overlay; shows and copies the full command | `--place`, `--memory-mb`, `--show-debug` |

The override groups live in `charon_webclient::graphics::GRAPHICS_OVERRIDES`; `charon-host` applies the same list, so both stay in sync.

## Look

Brand tokens live in `theme.rs`. The palette is dark only (`#000000` canvas, `#0b0e12` raised surfaces, `#050709` inset wells). Text and hover states stay in the ink greys; cobalt (`#5b9cf6`) and the teal detent (`#2dd4bf`) belong to the mechanism (Play, switches, selection marks, focus, readiness, copy confirmation). Display type is Fraunces, body is IBM Plex Sans, and ids, flags and the command use JetBrains Mono. All three are bundled under `assets/fonts/` with their OFL licences and registered at start-up. Home sits over a fading 32px crosshair drafting field, and Settings uses grouped surface containers with hairline dividers and a custom thin scrollbar.

Code layout: `app.rs` (state, actions, shared chrome and place input), `app/home.rs`, `app/settings_view.rs`, `app/sidebar.rs`, `app/quick_login.rs`, `auth.rs`, `db.rs`, `paths.rs`, `pipeline.rs`, `protocol.rs`, `readiness.rs`, `scroll.rs`, `widgets.rs`, `theme.rs`, `settings.rs`, `versions.rs`.

Settings scrolls smoothly (`scroll.rs`): mouse-wheel notches and sidebar jumps approach their target via frame-rate-independent exponential decay so consecutive wheel ticks blend seamlessly, touchpad deltas are followed 1:1, and scrolling updates the active sidebar section automatically.

## Builds kept

The app tracks two builds (`versions.rs`): the current one and the one it replaced. When a newer build shows up, current becomes previous and the old previous is dropped (and its download is deleted). The build before that is never offered. It syncs on start (`VersionStore::sync_with_cache`), after any launched `charon-player` process exits, and on demand via **Refresh build cache** in Settings.

## On-disk storage, credentials, and migrations

`charon` always uses standard XDG directories under `com.kogical.charon` (even when run from a source checkout):

| What | Path |
|---|---|
| Embedded Turso state DB (`state.db`: preferences, client version slots, multi-account metadata) | `$XDG_DATA_HOME/com.kogical.charon/state.db` |
| Per-account `.ROBLOSECURITY` cookies (dir `0700`, files `0600`; never stored in `state.db`) | `$XDG_DATA_HOME/com.kogical.charon/secrets/<user_id>` |
| Shared caches (`webclient/`, `compiled/`, `opfs/`, `ixp-settings.json`) | `$XDG_CACHE_HOME/com.kogical.charon/` |
| Player logs (`player-<unix secs>-<pid>.log` per `charon-player run`, newest 10 kept, `latest.log` links the newest; Settings → Launch → **Logs** opens the folder) | `$XDG_STATE_HOME/com.kogical.charon/logs/` |
| Desktop entries (`com.kogical.charon.desktop` for the app, `com.kogical.charon.player.desktop` with `NoDisplay=true` for the game window) | `$XDG_DATA_HOME/applications/` |

**Browser launcher** (Settings → Launch, `protocol.rs`) writes `com.kogical.charon.desktop` with the `roblox-player:`/`roblox:` MIME types and makes it the default with `xdg-mime default`. Its `Exec=` is `$APPIMAGE` when running from an AppImage (`current_exe()` there is a temporary mount that vanishes on exit), else the executable. The registered check reads `[Default Applications]` from the user `mimeapps.list` files in spec order and also requires the entry's `Exec=` to match this install; it doesn't trust `xdg-mime query`, which on KDE without `qtpaths` answers from a different lookup than `xdg-mime default` writes.

Database schema changes live as numbered SQL files in `crates/charon/migrations/` (embedded via `include_str!`), tracked in `schema_migrations` and applied transactionally on open.

## Invoking the player (`charon-player`)

`charon-player` is the stateless player binary (not meant for manual end-user invocation; invoked by `charon`, `just` recipes, or CI). `charon` locates `charon-player` next to its own executable (else in the local workspace `target/` or on `PATH`), passes `--cache $XDG_CACHE_HOME/com.kogical.charon` explicitly, and hands over the active account's `.ROBLOSECURITY` cookie via `--cookie-stdin` (piped to stdin and closed immediately, never on the command line).
