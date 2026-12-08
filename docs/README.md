# charon docs

All technical detail lives here. `AGENTS.md` at the repo root only holds what nearly every contributor needs.

| Doc | What it covers |
|---|---|
| [architecture.md](architecture.md) | How charon hosts the web client natively; crate layout; open problems |
| [host.md](host.md) | The native engine host: status, threads, fibers, globals, EM_ASM, fetch |
| [version-drift.md](version-drift.md) | How new client builds are detected and checked (ABI fingerprint, preflight, CI watcher) |
| [app.md](app.md) | The core `charon` app: accounts, XDG storage, settings, builds, launching the player |
| [benchmarking.md](benchmarking.md) | Styx benchmarking: present modes, per-import timing, timelines, samply/Tracy profiling |
| [benchmark-methodology.md](benchmark-methodology.md) | Cross-client Styx runs: fairness rules, passes, start-up, output, reading the tables |
| [performance-audit.md](performance-audit.md) | Prioritized CPU performance audit and optimization roadmap (Tiers 0–3, cross-checked) |
| [FINDINGS.md](FINDINGS.md) | Verified LLVM AOT & host runtime performance findings, parity guardrails, and next steps |
| [development.md](development.md) | Toolchain, `just` recipes, lint/format setup, debug Chrome |
| [brand/README.md](brand/README.md) | Vector brand assets (mark, logotypes, app icons, README banner) |
| [webclient/boot-chain.md](webclient/boot-chain.md) | How `play.roblox.com` loads and starts the engine, step by step |
| [webclient/downloads.md](webclient/downloads.md) | Every file and HTTP endpoint the web client touches |
| [webclient/wasm-module.md](webclient/wasm-module.md) | The `WebClient.wasm` binary: features, memory, threads, import groups |
| [webclient/engine-api.md](webclient/engine-api.md) | Functions the page calls into the engine (embind + exports) and launch params |
| [webclient/imports-exports.md](webclient/imports-exports.md) | Generated full list of wasm imports/exports |

Facts in `webclient/` were captured from client `version-aef21dbbee1e453e` (0.749.0.7491426) on 2026-12-05. The web client is in beta and changes often; re-verify against a fresh download (`just webclient-fetch`) before relying on details.
