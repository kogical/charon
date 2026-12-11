# AGENTS.md

charon runs Roblox's web client (`WebClient.wasm`, an Emscripten build) natively, using a Rust host instead of a browser.

- Keep this file minimal: only what nearly every agent working here needs. All technical detail goes in `docs/` (start at `docs/README.md`).
- When you touch `docs/`, follow `docs/WRITING.md`. When you change documented behaviour, update or delete the doc in the same commit.
- Run tasks through `just` (`just` lists them). Before finishing: `just fmt && just ci`.
- CI checks run on every PR, and they can take a moment to show up: with Claude Code running inside T3 Code, a new PR has shown 0 checks before CI started (we haven't tested which side causes it). Wait up to 30 seconds; if no checks have appeared by then, tell the human that something may be wrong. Never merge before CI passes.
- Rust workspace: crates live in `crates/<name>`; share deps and lint levels from the root `Cargo.toml` (`workspace = true`).
- Scripts go in `scripts/bash`, `scripts/js` or `scripts/just`; every task is a recipe in a `scripts/just/*.just` file imported by the root `justfile`.
- Never commit `.chrome-debug/`, `.secrets/` or `.cache/`, or engine binaries/Roblox assets.
- The Roblox login cookie is in `.secrets/roblosecurity` (`just secret-check` validates it). Read it from that file at runtime; never print, log, commit or pass it on a command line.
- Don't use "Roblox", "blox" or a "Ro" prefix in crate, binary or product names.
