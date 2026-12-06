# charon-manager

`crates/charon-manager` is a desktop window for charon's settings. It saves them and starts `charon run` with matching flags. Run it with `just manager` (or pass `--settings`, `--settings=graphics`, `--settings=client`, or `--settings=launch` to open directly to a settings section).

## UI stack

[gpui](https://gpui.rs), Zed's GPU UI framework. The standalone `zed-industries/gpui` repo is still a placeholder, so the workspace pulls `gpui` and `gpui_platform` from the zed monorepo at a pinned `rev` (root `Cargo.toml`). Bump both together. The first build compiles a lot (wgpu, font stack, Wayland/X11); later builds are incremental.

Agent skills for gpui and UI design are vendored in `.agents/skills/` (`.claude/skills` symlinks to it) (installed with `npx skills add`, pinned in `skills-lock.json`; `npx skills update -p` refreshes them).

## Views

The window opens on **Home**: a readiness pill showing the active client build, an editorial headline, a unified launch console (place ID input with `Ctrl+V` link parsing, `Ctrl+A`/`Ctrl+C`, plus the cobalt Play button and `Ctrl+Enter` shortcut), and a three-column configuration strip. Each column opens **Settings** (`Ctrl+,` toggles, `Esc` closes) directly at its section:

| Section | What it sets | Becomes |
|---|---|---|
| Graphics | One switch per desktop-graphics override group, all on by default | Nothing when all are on; otherwise `--no-desktop-graphics` plus `--fflag K=V` for each group still on |
| Client build | Latest (follow production) or Previous | `--client-version <previous>` for Previous |
| Launch | Experience, wasm memory, stats overlay; shows and copies the full command | `--place`, `--memory-mb`, `--show-debug` |

The override groups live in `charon_webclient::graphics::GRAPHICS_OVERRIDES`; `charon-host` applies the same list, so both stay in sync.

## Look

Brand tokens live in `theme.rs`. The palette is dark only (`#000000` canvas, `#0b0e12` raised surfaces, `#050709` inset wells). Text and hover states stay in the ink greys; cobalt (`#5b9cf6`) and the teal detent (`#2dd4bf`) belong to the mechanism (Play, switches, selection marks, focus, readiness, copy confirmation). Display type is Fraunces, body is IBM Plex Sans, and ids, flags and the command use JetBrains Mono. All three are bundled under `assets/fonts/` with their OFL licences and registered at start-up. Home sits over a fading 32px crosshair drafting field, and Settings uses grouped surface containers with hairline dividers and a custom thin scrollbar.

Code layout: `app.rs` (state, actions, shared chrome and place input), `app/home.rs`, `app/settings_view.rs`, `scroll.rs` (smooth scroll, scrollspy, scrollbar metrics), `widgets.rs` (switch, radio, buttons, emblem, icons, drafting field), `theme.rs`, `settings.rs`, `versions.rs`.

Settings scrolls smoothly (`scroll.rs`): mouse-wheel notches and sidebar jumps approach their target via frame-rate-independent exponential decay so consecutive wheel ticks blend seamlessly, touchpad deltas are followed 1:1, and scrolling updates the active sidebar section automatically.

## Builds kept

The manager tracks two builds (`versions.rs`): the current one and the one it replaced. When a newer build shows up, current becomes previous and the old previous is dropped (and its download is deleted). The build before that is never offered. The manager syncs on start (`VersionStore::sync_with_cache`), after any launched `charon` process exits, and on demand via **Refresh build cache** in the Settings sidebar.

Draft gaps: compiled modules in `.cache/compiled` are not pruned when a build is evicted, and `workdir` is read-only in the UI (editable in `manager.json`).

## Settings file

`$XDG_CONFIG_HOME/charon/manager.json` (default `~/.config/charon/manager.json`). `workdir` is where `charon run` starts (it reads `.cache/` and `.secrets/` from there); it defaults to the directory the manager was first started in. Launch runs the `charon` binary next to the manager, else `charon` from `PATH`, and reports non-zero exit codes back in the UI.
