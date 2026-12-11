# Development setup

Verified: 2026-12-11 · Covers: `rust-toolchain.toml`, `scripts/just/rust.just`, `scripts/bash/setup.sh`

Toolchain, everyday recipes, repo layout and lint policy.

## Toolchain

- Rust is pinned in `rust-toolchain.toml`; rustup installs it on the first `cargo` run.
- `just setup` checks the system libraries (clang, cmake, audio, Wayland/X11, fonts, Vulkan, SQLite); `just setup --install` installs missing ones with pacman, apt or dnf.
- Also used: [just](https://github.com/casey/just), [taplo](https://taplo.tamasfe.dev) for TOML, [Bun](https://bun.sh) for the scripts in `scripts/ts/` (see [scripts.md](scripts.md)), and [Rokit](https://github.com/rojo-rbx/rokit) (`rokit install`) for the Luau tools in `bench/` (pinned in `rokit.toml`).
- The LLVM backend needs libLLVM ≥ 20 and `ld.lld` at run time only.

## Recipes

`just` lists every recipe with a one-line description; `just help <recipe>` explains one. Each lives in `scripts/just/<topic>.just`. The ones you'll use most:

| Recipe | Does |
|---|---|
| `just fmt` | Format Rust, TOML and Luau |
| `just ci` | The checks CI runs (CI also builds packages for releases): lint (clippy `-D warnings`, script type check), Luau checks, docs check, tests |
| `just run` | Build the player and open the desktop app |
| `just play [place] [seconds]` | Run a game in a window |
| `just engine [place] [seconds]` | Run a game headless (add `--stats` for import hit counts) |

Before finishing a change: `just fmt && just ci`.

## Layout

```
crates/<name>/      one crate per directory (package name = directory name)
bench/              Styx benchmark place (Rojo, Luau) and saved results
compat/             ABI baseline and build history
assets/brand/       logos, icons, banners (see its README)
docs/               these docs
scripts/just|ts     recipes, and the TypeScript they run (see scripts.md)
.cache/ .secrets/ .chrome-debug/   local only, never committed
```

## Lints and policy

- Lint levels live in `[workspace.lints]` in the root `Cargo.toml`; crates opt in with `[lints] workspace = true`. `unsafe_code` is denied unless a crate allows it in its `lib.rs` with a comment saying why.
- **Wayland and PipeWire first.** X11 and PulseAudio/ALSA are best-effort: keep their fallbacks trivial, don't add workarounds for them, and don't treat their bugs as blockers.
- Shared dependencies are declared once in the root `Cargo.toml` (`workspace = true`).
