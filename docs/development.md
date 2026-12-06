# Development

## Toolchain

- Rust version is pinned in `rust-toolchain.toml` (with rustfmt + clippy); rustup picks it up automatically.
- [just](https://github.com/casey/just) runs every task. Root `justfile` only imports `scripts/just/*.just`.
- [taplo](https://taplo.tamasfe.dev) formats TOML.
- Node.js runs the small analysis scripts in `scripts/js/`.
- [Rokit](https://github.com/rojo-rbx/rokit) installs the Luau tools for the Styx place in `bench/`, pinned in `rokit.toml`: rojo, stylua, selene and luau-lsp. Run `rokit install` once. `just lint` downloads the Roblox type definitions matching the pinned luau-lsp into `.cache/luau/`.

### First-time setup (Linux)

Rust needs only [rustup](https://rustup.rs). `rust-toolchain.toml` pins the version and rustup downloads it on the first `cargo` command. The C libraries can't come from rustup, so `scripts/bash/setup.sh` (`just setup` once `just` exists) checks for them, and `--install` installs anything missing with pacman, apt or dnf (it uses sudo), then `cargo install`s `just`/`taplo` where the distro lacks them. It covers clang/cmake/pkg-config for the `-sys` crates, ALSA and PipeWire (audio), xkbcommon/Wayland/X11 (windows and input), fontconfig/freetype (app text), and the Vulkan loader (GPU).

## Recipes

Run `just` to list them. Main ones:

| Recipe | Does |
|---|---|
| `just setup [--install]` | Check (or install) the system libraries and tools above |
| `just fmt` | rustfmt + taplo + stylua (`bench/`), writes changes |
| `just lint` | `fmt --check`, taplo check, clippy with `-D warnings`, and `luau-lint` |
| `just luau-fmt` / `just luau-lint` | stylua for `bench/`; or stylua `--check`, selene, `luau-lsp analyze` (`--!strict`, new type solver, Roblox definitions) and a `rojo build` |
| `just bench-place` | Build the Styx place to `.cache/styx/styx.rbxl` (see [benchmarking.md](benchmarking.md)) |
| `just test` | `cargo test --workspace` |
| `just ci` | lint + test (what CI should run) |
| `just build` / `just build-release` | Build the core app (`charon`) and player (`charon-player`) (debug / release) |
| `just run` / `just run-release` | Build the player and open the core `charon` app (debug / release; see [app.md](app.md)) |
| `just player [args...]` | Run the `charon-player` player binary directly |
| `just engine [place] [seconds]` | Boot the player headless for a place and print import hits (see [host.md](host.md)) |
| `just play [place] [seconds] [--screenshot f.png]` | Boot the player in a window, rendered with wgpu |
| `just engine-instantiate` | Compile/cache and instantiate the engine only |
| `just bench-run` / `bench-coldstart` / `bench-profile` / `bench-tracy` | Benchmark and profile the player (see [benchmarking.md](benchmarking.md)) |
| `just icons` | Render hicolor PNG/SVG icons, `com.kogical.charon.desktop`, and `com.kogical.charon.player.desktop` into `.cache/icons/` |
| `just icons-install` | Build and install icons + `.desktop` entry into `$XDG_DATA_HOME` so Wayland shows the app icon |
| `just icons-uninstall` | Remove the installed icons and `.desktop` entry from `$XDG_DATA_HOME` |
| `just webclient-fetch [version]` | Download the current web client into `.cache/webclient/<version>/` |
| `just wasm-info <path>` | Print a wasm file's imports/exports |
| `just chrome` / `just chrome-refresh` | Debug Chrome on CDP port 9222 using `.chrome-debug/profile` (a copy of `~/.config/google-chrome`; `refresh` re-copies) |
| `just inspect [url]` | Load a page in that Chrome; dump console, network errors, screenshot |

## Platform policy: Wayland and PipeWire first

On Linux, charon targets **Wayland** for windowing/input and **PipeWire** for audio. X11 and PulseAudio/ALSA are best-effort: if they work, they work.

- Design and test windowing/input code for Wayland (`charon` logs `window backend: Wayland` at start-up) and audio code for PipeWire (`charon` logs `[Audio] backend: PipeWire`).
- Don't add X11-only or PulseAudio/ALSA-only workarounds or legacy patch-ups. Where winit or cpal offers a Wayland/PipeWire path with a fallback (pointer lock: `CursorGrabMode::Locked`, falling back to `Confined`; audio: `HostId::PipeWire`, falling back to `default_host()`), keep the fallback trivial.
- An X11-only or non-PipeWire audio bug is not a blocker.

## Testing input

`charon-player run --input "<seconds> <action>"` (repeatable) plays scripted input through the same path as the window: `move X Y`, `click X Y [button]`, `key CODE [hold]`, `down CODE`, `up CODE`, `wheel DY`. Coordinates are canvas pixels and codes are DOM codes (`KeyW`, `Space`). Example: in the default place (2551991523), clicking PLAY spawns the avatar:

```
cargo run -p charon-player -- run --window --cache .cache --cookie-file .secrets/roblosecurity \
    --place 2551991523 --seconds 38 --screenshot .cache/shot.png \
    --input "25 click 640 455" --input "30 key KeyW 3"
```

Prefer this to OS-level injection (uinput, ydotool), which would drive the user's real desktop.

## Lints

Workspace-wide lint levels are in `[workspace.lints]` in the root `Cargo.toml`; each crate opts in with `[lints] workspace = true`. `unsafe_code` is denied by default. Crates that must use it (the host, for raw wasm memory) allow it in their own `lib.rs` with a comment saying why.

Luau in `bench/` is `--!strict` and checked with the new type solver. Style is in `bench/stylua.toml`, lint levels in `bench/selene.toml`; the agent skills `modern-roblox-luau`, `rojo-studio-workflow` and `rblxui-guidelines` in `.agents/skills/` describe the conventions.

## Layout

```
crates/<name>/      one directory per crate, package name = directory name
bench/              Styx benchmark place (Rojo project, Luau)
docs/               all technical docs
scripts/bash|js|just
.cache/             downloads and scratch output (gitignored)
.chrome-debug/      debug Chrome profile, contains login cookies (gitignored)
```

## Why Chrome needs a separate profile

Chrome 136+ refuses `--remote-debugging-port` on the default profile directory, so the debug instance runs from a copy.

## Login cookie (`.ROBLOSECURITY`)

The engine needs a logged-in session. The cookie lives in `.secrets/roblosecurity` (gitignored, directory `0700`, file `0600`).

| Recipe | Does |
|---|---|
| `just secret-from-chrome` | Copies the cookie from the running debug Chrome over CDP (`just chrome` first, logged in) |
| `just secret-set` | Paste it by hand; input is hidden |
| `just secret-check` | Calls `users.roblox.com/v1/users/authenticated`; prints only the username |

Rules: code reads the file at runtime (or from a path passed in); never put the value in argv, env dumps, logs, test fixtures or error messages. `secret-check` passes it to curl through a config on stdin so it never shows up in `ps`. The cookie gives full access to the account, so prefer a throwaway account. If it leaks, logging out of all sessions on roblox.com invalidates it.
