# Version drift

Verified: 2026-12-11 · Covers: `crates/charon-webclient/src/abi.rs`, `crates/charon-host/src/abi.rs`, `crates/charon-abi`, `.github/workflows/abi-watch.yml`

How charon notices a new web client build, decides whether it's safe, and what to do when it isn't.

## The pieces

| Piece | Where | Job |
|---|---|---|
| Fingerprint and diff | `crates/charon-webclient/src/abi.rs` | Reads imports, exports and globals; hashes each `EM_ASM` source |
| Preflight | `crates/charon-host/src/abi.rs` | `charon-player run` checks the build against the baseline before compiling |
| `charon-abi` | `crates/charon-abi` | Small CLI for CI and the `abi-*` recipes |
| Baseline | `compat/baseline.json` | Fingerprint of the last verified build (embedded at compile time) |
| History | `compat/versions.json` | Every build seen, with status: `verified`, `likely-compatible` or `abi-changed` |
| Watcher | `.github/workflows/abi-watch.yml` | Hourly; opens an `abi-drift` issue when the fingerprint changes |

## What the fingerprint can't see

Struct layouts (fetch, input events, WebGPU descriptors, the WebTransport ring) and server-side protocol changes. A matching fingerprint means *likely* compatible; a build is `verified` only after someone joins a game on it.

## Change classes (`AbiDiff`)

- **Breaking** (preflight refuses): new imports, changed import signatures, removed or changed exports, any change to globals 0–7, or a global that isn't `mut i32`.
- **Minor** (logged): removed imports, added exports, a table that only changed size, `mut i32` globals added or removed at index 8 and up.
- **`EM_ASM`** (logged, listed in the issue): new or removed block hashes. Minified argument names are part of the source, so a hash can change without a behaviour change; read the block before porting anything.

## When a build is refused

- `--allow-abi-drift` runs it anyway (new imports are stubbed to return 0).
- `--client-version <verified version>` runs an older build while the CDN still has it.

## Moving the baseline

1. `just abi-check [version]` downloads the build and writes `abi-report.md` next to it.
2. Port the changes in `charon-host`.
3. Join a game: `just play <place> 0 --client-version <version> --allow-abi-drift`.
4. `just abi-baseline <version>` rewrites `compat/baseline.json` and marks the build `verified` in `compat/versions.json`. Commit `compat/` together with the host changes.

GitHub disables scheduled workflows after 60 days without repo activity; re-enable the watcher in the Actions tab if it stops.
