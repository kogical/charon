# Version drift

Roblox ships new web client builds often, and charon only works with builds whose engine ABI matches what `charon-host` implements. This page covers how charon notices a new build, what it checks, and what to do when the check fails.

## What can break

An import diff alone is not enough. The host depends on:

| What | Why it breaks | In the fingerprint |
|---|---|---|
| New imports | Unknown imports are stubbed (`imports.rs`) and return 0 | yes: name + signature |
| Changed import signatures | `func_wrap` no longer links | yes |
| Exports | The host calls `fiber_entry`, `_emscripten_thread_init` and others by name | yes: name + signature |
| Globals | Indices 0–7 have fixed meanings (`docs/host.md#module-globals`). Higher ones are TLS offsets the host copies without reading them | yes: type per index |
| `EM_ASM` blocks | `asmconst.rs` matches source text; an unmatched block returns 0 | yes: FNV-1a hash per block |
| Struct layouts (fetch, input events, WebGPU descriptors, WebTransport ring) | Not visible in the binary's tables | **no**: only a real run catches these |
| Server-side protocol | The game server may reject old builds | **no** |

So a clean fingerprint means *likely* compatible. A build only becomes `verified` after someone joins a game on it.

## Pieces

| Piece | Where | Job |
|---|---|---|
| Fingerprint + diff | `crates/charon-webclient/src/abi.rs` | Reads the sections before the code section (about 10 ms for the 104 MB module), hashes the `EM_ASM` sources |
| `charon-abi` | `crates/charon-abi` | Small CLI for CI and the just recipes. Builds without wasmtime/wgpu |
| Baseline | `compat/baseline.json` | Fingerprint of the last verified build. Embedded in `charon` at compile time |
| History | `compat/versions.json` | Every build the watcher saw, newest first, with status, summary and issue link |
| Preflight | `crates/charon-host/src/abi.rs` | `charon-player run` checks the downloaded build against the baseline before compiling |
| Watcher | `.github/workflows/abi-watch.yml` | Hourly. Records new builds, opens an `abi-drift` issue when the fingerprint changed |

Only signatures and hashes are committed. The watcher deletes the downloaded build after the check.

## Statuses (`compat/versions.json`)

| Status | Meaning |
|---|---|
| `verified` | Someone joined a game on it; it's (or was) the baseline |
| `likely-compatible` | Same fingerprint as the baseline |
| `abi-changed` | Fingerprint differs; the linked issue has the diff |

## Change classes

`AbiDiff` sorts changes into:

- **Breaking** (`charon-player run` refuses the build): added imports, changed import signatures, removed or changed exports, a change to globals 0–7 (`HOST_FIXED_GLOBALS`), or a global that isn't `mut i32`.
- **Minor** (logged): removed imports, added exports, an exported table that only changed size, `mut i32` globals added or removed at index 8 and up. Emscripten sizes `__indirect_function_table` to the build's function count, so its limits change with almost every build; the host looks it up by name and only indexes it with pointers the engine hands out.
- **`EM_ASM`** (logged, listed in the issue): new or removed block hashes. Minified argument names are part of the source, so a rebuild can change a hash without changing behaviour. Check the block in the issue before porting anything.

## When the preflight refuses a build

```
Error: web client version-X changes the engine ABI charon was verified against (version-B):
    + env.some_new_import: fn(i32) -> i32
```

- `--allow-abi-drift` runs it anyway (new imports are stubbed).
- `--client-version version-B` runs the verified build, while Roblox's CDN still serves it. Whether game servers still accept an older build isn't tested yet.

## Updating the baseline

1. `just abi-check [version]` downloads the build into `.cache/` and writes `abi-report.md` next to it (same text as the issue).
2. Port the changes in `charon-host`.
3. Join a game on it: `just play <place> 0 --client-version <version> --allow-abi-drift`.
4. `just abi-baseline <version>` rewrites `compat/baseline.json` and marks the build `verified`. Commit `compat/` with the host changes and close the issue.

## Not done yet

- Automatic fallback to the newest compatible cached build. This waits on testing whether servers accept older clients.
- Struct layout checks. These need a run.
- GitHub turns off scheduled workflows after 60 days without repo activity. Re-enable it in the Actions tab if that happens.
