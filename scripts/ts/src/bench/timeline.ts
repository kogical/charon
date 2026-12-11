#!/usr/bin/env bun
// Summarise one or more `charon-player --timeline` files (see docs/perf/profiling.md).
//
//   bun scripts/ts/timeline-summary.ts [--skip SECONDS] [--imports N] timeline.jsonl...
//
// Prints start-up milestones, steady-state frame statistics over the ticks after the first
// frame + SECONDS (default 10), and the N (default 15) imports with the most total time.
import { parseArgs } from 'node:util';
import { median as medianOrNull } from '../lib/util.ts';
import { usage } from '../lib/cli.ts';

const { values, positionals: files } = parseArgs({
  allowPositionals: true,
  options: {
    skip: { type: 'string', default: '10' },
    imports: { type: 'string', default: '15' },
    help: { type: 'boolean' },
  },
});
if (values.help || files.length === 0) usage(import.meta.path, values.help ? 0 : 2);
const skip = Number(values.skip);
const topImports = Number(values.imports);

/** One timeline line. Fields beyond `event` and `t_ms` depend on the event. */
type Ev = { event: string; t_ms: number } & Record<string, any>;

const median = (xs: number[]): number => medianOrNull(xs) ?? 0;
const fmt = (x: number, d = 1) => (Number.isFinite(x) ? x.toFixed(d) : '-');

for (const file of files) {
  const events: Ev[] = (await Bun.file(file).text())
    .split('\n')
    .filter(Boolean)
    .map((l) => JSON.parse(l));
  const first = (name: string) => events.find((e) => e.event === name);
  console.log(`== ${file}`);

  const surface = first('surface');
  const display = first('display');
  if (surface) {
    console.log(
      `surface ${surface.width}x${surface.height} ${surface.present_mode}` +
        ` (requested ${surface.requested}; supported ${surface.supported.join(', ')})`,
    );
  }
  if (display) {
    console.log(
      `display ${fmt((display.refresh_mhz ?? 0) / 1000)} Hz, rAF every ${fmt(display.raf_interval_us / 1000, 2)} ms`,
    );
  }

  const milestones = ['wasm_ready', 'instantiated', 'main_loop', 'first_frame'];
  console.log(
    'start-up: ' +
      milestones
        .map((m) => first(m))
        .filter((e): e is Ev => !!e)
        .map((e) => `${e.event} ${fmt(e.t_ms / 1000, 2)}s`)
        .join(', '),
  );

  const ticks = events.filter((e) => e.event === 'tick');
  const firstFrame = first('first_frame');
  const from = (firstFrame?.t_ms ?? 0) + skip * 1000;
  const steady = ticks.filter((t) => t.t_ms >= from && t.frames > 0);
  if (firstFrame) {
    // Seconds from the first frame until a tick reaches 90 % of the steady median FPS.
    const target = 0.9 * median(steady.map((t) => t.fps));
    const reached = ticks.find((t) => t.t_ms > firstFrame.t_ms && t.fps >= target);
    if (reached) {
      console.log(`ramp: ${fmt((reached.t_ms - firstFrame.t_ms) / 1000)}s from first frame to 90 % of steady FPS`);
    }
  }
  if (steady.length > 0) {
    const sum = (k: string) => steady.reduce((a, t) => a + t[k], 0);
    console.log(
      `steady (${steady.length} s after first frame + ${skip} s): ` +
        `median ${fmt(median(steady.map((t) => t.fps)))} FPS, ` +
        `min ${fmt(Math.min(...steady.map((t) => t.fps)))} FPS, ` +
        `p50 frame ${fmt(median(steady.map((t) => t.p50_ms)), 2)} ms, ` +
        `p99 frame ${fmt(median(steady.map((t) => t.p99_ms)), 2)} ms, ` +
        `worst ${fmt(Math.max(...steady.map((t) => t.max_ms)), 1)} ms`,
    );
    console.log(
      `  per s: ${fmt(sum('shaders') / steady.length)} shaders, ${fmt(sum('pipelines') / steady.length)} pipelines, ` +
        `${fmt(sum('vfs_reads') / steady.length)} VFS reads (${fmt(sum('vfs_blocked_ms') / steady.length)} ms blocked), ` +
        `${fmt(sum('http_done') / steady.length)} fetches`,
    );
  } else {
    console.log('steady: no frames after the skip window');
  }

  const end = events.findLast((e) => e.event === 'end');
  if (end?.imports?.length) {
    const secs = end.uptime_ms / 1000;
    console.log(`top imports by total time (${fmt(secs)} s run; inclusive wall time):`);
    console.log('       calls/s   total s    p50 µs    p99 µs  import');
    for (const r of end.imports.slice(0, topImports)) {
      console.log(
        `${fmt(r.calls / secs, 0).padStart(14)} ${fmt(r.total_ns / 1e9, 2).padStart(9)} ` +
          `${fmt(r.p50_ns / 1000, 2).padStart(9)} ${fmt(r.p99_ns / 1000, 2).padStart(9)}  ${r.name}`,
      );
    }
  }
  console.log();
}
