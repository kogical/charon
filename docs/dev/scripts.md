# Scripts and recipes

Verified: 2026-12-11 · Covers: `scripts/ts`, `scripts/just/scripts.just`, `scripts/bash/setup.sh`

Where the repo's tooling scripts live, how to run them, and the rules for writing one.

## Layout

- Every task is a `just` recipe in `scripts/just/<topic>.just`, imported by the root `justfile`. A recipe is one line that calls a script; the logic goes in the script.
- Scripts are TypeScript run by [Bun](https://bun.sh), in `scripts/ts/src/<topic>/`, one folder per `.just` file. Shared helpers live in `src/lib/`: `cli.ts` (repo root, `--help`, errors, required tools) and `util.ts` (processes, log tailing, medians).
- `scripts/ts/` also holds `package.json` (it pins Bun in `packageManager`; CI and `setup.sh` read it there), `tsconfig.json`, `bunfig.toml` (formatter settings), `.oxlintrc.json` (linter rules) and `bun.lock`.
- The only shell script is `scripts/bash/setup.sh`, because it runs before Bun is installed. The package hooks in `packaging/scripts/` run on users' machines, so they stay `sh` too.

## Running

- Through `just` (`just` lists the recipes). Directly: `bun scripts/ts/src/<topic>/<name>.ts`.
- Every script takes `--help`, which prints the comment block at the top of its file.
- Scripts run without `bun install`. The dev dependencies (`@types/bun`) only matter for type-checking; `just scripts-install` installs them from the lockfile.

## Checks

| Recipe | Runs | Included in |
|---|---|---|
| `just scripts-fmt` | `bun fmt` | `just fmt` |
| `just scripts-lint` | `bun fmt --check`, `oxlint`, then `bun check` | `just lint`, `just ci` |
| `just scripts-test` | `bun test` (`*.test.ts` files next to the code) | `just test`, `just ci` |

Bun has a formatter but no linter, so oxlint lints. It is type-aware (through `oxlint-tsgolint`) and runs its correctness, suspicious and perf rules plus a few style rules from `.oxlintrc.json`. `no-await-in-loop` is off because the scripts run steps one after another on purpose, and `no-unsafe-type-assertion` is off because casting parsed JSON is allowed (see below). Run `bunx oxlint --fix` in `scripts/ts` for the fixable ones. Keep `oxlint` and `oxlint-tsgolint` on versions released together: a mismatched pair crashes on unknown rules.

## Writing a script

- TypeScript only, under the strict settings in `tsconfig.json` (including `noUncheckedIndexedAccess`). Use `any` only for parsed JSON whose shape this repo doesn't own, such as CDP messages and STYX events.
- Prefer Bun and Node built-ins to packages: `fetch`, `Bun.spawn`, `Bun.$`, `Bun.file`/`Bun.write`, `Bun.TOML`, `Bun.Glob`, `Bun.CryptoHasher`, `node:util` `parseArgs`. Add a package only when it replaces code we would otherwise maintain, pinned to an exact version.
- Start the file with `#!/usr/bin/env bun` and a comment block saying what it does, then its usage lines. `usage(import.meta.path)` prints that block, so don't write the usage twice.
- Put logic worth testing in exported functions without side effects, run the entry point under `if (import.meta.main)`, and test those functions in a `*.test.ts` beside the file.
- Call other programs with `Bun.spawn` and an argument array. Use `Bun.$` only for short pipelines; it quotes interpolated values itself.
- Never put the login cookie on a command line or in output. Read the file in the script and send it with the request (see `secrets/secret.ts`).

## Portability

charon itself only runs on Linux, and CI only runs Linux, but scripts are written so the portable ones also work on macOS and Windows:

- Build paths with `path.join`, and use `os.homedir()` and `os.tmpdir()`. Name binaries with `exe()`. Use no GNU-only flags of tools like `sed`, `stat` or `install`.
- Where a path or program differs by OS, branch on `process.platform` (see `browser/chrome.ts` and `stateDir()` in `lib/util.ts`).
- Scripts that drive Linux-only tools (packaging, Freedesktop icons, Weblox) call `linuxOnly()` and stop with a clear message elsewhere. `bench-rojo` needs tmux, so it doesn't run on Windows.
- The `justfile` sets `windows-shell` to PowerShell, which is why recipes avoid shell syntax beyond `&&`.
