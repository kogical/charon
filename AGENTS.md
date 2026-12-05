# AGENTS.md

charon runs Roblox's web client (`WebClient.wasm`, an Emscripten build) natively, using a Rust host instead of a browser.

- Keep this file minimal: only what nearly every agent working here needs. All technical detail goes in `docs/` (start at `docs/README.md`).
- Run tasks through `just` (`just` lists them). Before finishing: `just fmt && just ci`.
- Rust workspace: crates live in `crates/<name>`; share deps and lint levels from the root `Cargo.toml` (`workspace = true`).
- Scripts go in `scripts/bash`, `scripts/js` or `scripts/just`; every task is a recipe in a `scripts/just/*.just` file imported by the root `justfile`.
- Never commit `.chrome-debug/` (login cookies) or `.cache/`. Never commit engine binaries or Roblox assets.
- Don't use "Roblox"/"blox" in crate, binary or product names.
