# The desktop app (`crates/charon`)

Verified: 2026-12-11 · Covers: `crates/charon/src`

The `charon` app (`com.kogical.charon`): accounts, settings, client builds, and launching `charon-player`. Run it with `just run` (or `just run-release`).

## UI

Built on [gpui](https://gpui.rs), the crates.io release of [zed-industries/gpui](https://github.com/zed-industries/gpui) (bump `gpui` and `gpui_platform` together in the root `Cargo.toml`). gpui and UI-design agent skills are vendored in `.agents/skills/` (`.claude/skills` links to it); load them before UI work.

| File | What |
|---|---|
| `app.rs` | App state, actions, shared chrome, launching the player |
| `app/home.rs`, `app/settings_view.rs`, `app/sidebar.rs` | Home screen, Settings, its sidebar |
| `app/quick_login.rs`, `auth.rs` | Account sign-in and cookie handling |
| `pipeline.rs`, `visualizer.rs` | Install / update / warm-up steps and their progress visuals |
| `readiness.rs` | Is the player built, the client downloaded and compiled for the chosen backend? |
| `versions.rs` | The two client builds kept (current and previous) |
| `protocol.rs` | `roblox-player:` / `roblox:` link handler registration |
| `db.rs`, `paths.rs`, `settings.rs` | State database, XDG paths, settings model |
| `theme.rs`, `widgets.rs`, `scroll.rs` | Brand tokens, shared widgets, smooth scrolling |

The look is dark only; tokens and colours are in `theme.rs`. Fonts (Fraunces, IBM Plex Sans, JetBrains Mono) are bundled in `crates/charon/assets/fonts/`.

Settings sections (Graphics, Client build, Launch, Engine, Logs) each turn into `charon-player run` flags; Launch shows the exact command. Settings sections can be opened directly with `--settings[=graphics|client|launch]`.

## Storage

Always XDG, under `com.kogical.charon`, even from a source checkout:

| What | Where |
|---|---|
| State DB (`state.db`, system SQLite via `rusqlite`; Turso wrote the same file format): preferences, build slots, account metadata | `$XDG_DATA_HOME/…/state.db` |
| Per-account cookies (dir `0700`, files `0600`; never in the DB) | `$XDG_DATA_HOME/…/secrets/<user_id>` |
| Client builds, compiled engines, OPFS | `$XDG_CACHE_HOME/…/` |
| Player logs (newest 10, `latest.log` links the newest) | `$XDG_STATE_HOME/…/logs/` |

Schema changes are numbered SQL files in `crates/charon/migrations/`, applied in a transaction on open.

## Launching the player

The app finds `charon-player` next to its own executable (else the workspace `target/` or `PATH`), passes `--cache` explicitly, and hands the active account's cookie over `--cookie-stdin`, never on the command line.

The browser launcher (`protocol.rs`) writes the `.desktop` entry and makes it the default handler. It checks registration by reading `mimeapps.list` itself, because `xdg-mime query` can disagree with what `xdg-mime default` wrote on KDE. From an AppImage, `Exec=` must be `$APPIMAGE`, not the temporary mount path.
