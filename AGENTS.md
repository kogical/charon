# AGENTS.md

charon runs Roblox's web client (`WebClient.wasm`, an Emscripten build) natively, using a Rust host instead of a browser.

- Keep this file minimal: only what nearly every agent working here needs. All technical detail goes in `docs/` (start at `docs/README.md`).
- When you touch `docs/`, follow `docs/WRITING.md`. When you change documented behaviour, update or delete the doc in the same commit.
- Keep `README.md` user-facing and high-level (concepts like WebAssembly or WebGPU are fine, but no implementation details, crate lists, or internals — those belong in `docs/`). Use the `copywriting` skill in `.agents/skills/copywriting/` when editing `README.md`.
- Run tasks through `just` (`just` lists them). Before finishing: `just fmt && just ci`.
- Rust workspace: crates live in `crates/<name>`; share deps and lint levels from the root `Cargo.toml` (`workspace = true`).
- Scripts go in `scripts/bash`, `scripts/js` or `scripts/just`; every task is a recipe in a `scripts/just/*.just` file imported by the root `justfile`.
- Never commit `.chrome-debug/`, `.secrets/` or `.cache/`, or engine binaries/Roblox assets.
- The Roblox login cookie is in `.secrets/roblosecurity` (`just secret-check` validates it). Read it from that file at runtime; never print, log, commit or pass it on a command line.
- Don't use "Roblox"/"blox" in crate, binary or product names.
