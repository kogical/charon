# Development

## Toolchain

- Rust version is pinned in `rust-toolchain.toml` (with rustfmt + clippy); rustup picks it up automatically.
- [just](https://github.com/casey/just) runs every task. Root `justfile` only imports `scripts/just/*.just`.
- [taplo](https://taplo.tamasfe.dev) formats TOML.
- Node.js runs the small analysis scripts in `scripts/js/`.

## Recipes

Run `just` to list them. Main ones:

| Recipe | Does |
|---|---|
| `just fmt` | rustfmt + taplo, writes changes |
| `just lint` | `fmt --check`, taplo check, clippy with `-D warnings` |
| `just test` | `cargo test --workspace` |
| `just ci` | lint + test (what CI should run) |
| `just engine [place] [seconds]` | Boot the engine natively for a place, headless, and print import hits (see [host.md](host.md)) |
| `just play [place] [seconds] [--screenshot f.png]` | Same in a window, rendered with wgpu |
| `just engine-instantiate` | Compile/cache and instantiate the engine only |
| `just secret-check` | Check `.secrets/roblosecurity` is a valid login (prints user id/name only) |
| `just webclient-fetch [version]` | Download the current web client into `.cache/webclient/<version>/` |
| `just wasm-info <path>` | Print a wasm file's imports/exports |
| `just chrome` / `just chrome-refresh` | Debug Chrome on CDP port 9222 using `.chrome-debug/profile` (a copy of `~/.config/google-chrome`; `refresh` re-copies) |
| `just inspect [url]` | Load a page in that Chrome; dump console, network errors, screenshot |

## Lints

Workspace-wide lint levels are in `[workspace.lints]` in the root `Cargo.toml`; each crate opts in with `[lints] workspace = true`. `unsafe_code` is denied by default. Crates that must use it (the host, for raw wasm memory) allow it in their own `lib.rs` with a comment saying why.

## Layout

```
crates/<name>/      one directory per crate, package name = directory name
docs/               all technical docs
scripts/bash|js|just
.cache/             downloads and scratch output (gitignored)
.chrome-debug/      debug Chrome profile, contains login cookies (gitignored)
```

## Why Chrome needs a separate profile

Chrome 136+ refuses `--remote-debugging-port` on the default profile directory, so the debug instance runs from a copy.
