# Benchmark results

Curated cross-client results, one directory per run: `<date>-<cpu>_<gpu>-<WxH>-<uncapped|vsync>/` with `summary.json` (medians per client and scene, client versions, machine metadata) and `README.md` (the report). They are written by `just bench-compare` or `just bench-report` when you choose to save a run. Raw passes and client logs stay in `${XDG_STATE_HOME:-~/.local/state}/charon/bench/` and are not committed.

How the numbers are produced, and how to read them: [docs/bench/methodology.md](../../docs/bench/methodology.md).

Real-game comparisons (`just bench-game`, see [docs/bench/methodology.md](../../docs/bench/methodology.md#real-game-comparisons)) use `<date>-<place>-<cpu>_<gpu>-<WxH>-<uncapped|vsync>/` with the same two files, curated by hand from the run's `summary.json`.
