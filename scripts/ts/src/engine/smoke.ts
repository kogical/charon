#!/usr/bin/env bun
// End-to-end smoke test of charon-player (see docs/dev/testing.md). Not run in CI: it needs the
// network, and step 2 needs a login.
//
//   smoke.ts [--seconds N]
//
// 1. Downloads the current web client, compiles and instantiates it headless, then exits.
// 2. With .secrets/roblosecurity present: joins the Styx place headless with the `town` scene and
//    passes once Styx reports a `scene_result` that drew something. Gives up after --seconds
//    (default 180). Skipped, not failed, without a cookie.
//
// Output goes to ${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-smoke/.
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { die, exe, ROOT, usage } from '../lib/cli.ts';
import { sleep, startProcess, stateDir, type StyxEvent, tailFile, timestamp } from '../lib/util.ts';

const STYX_PLACE = '88977160148247';
const COOKIE = path.join(ROOT, '.secrets/roblosecurity');
const BIN = path.join(ROOT, 'target/profiling', exe('charon-player'));

/** How far a run got, from its `--timeline` lines. */
export interface Progress {
  hello: boolean;
  /** A `scene_result` with frames and drawn primitives: the engine rendered a real scene. */
  scene: StyxEvent | null;
}

export function readProgress(lines: readonly string[]): Progress {
  const p: Progress = { hello: false, scene: null };
  for (const line of lines) {
    let v: any;
    try {
      v = JSON.parse(line);
    } catch {
      continue;
    }
    if (v?.event !== 'styx' || typeof v.data?.event !== 'string') continue;
    const e = v.data as StyxEvent;
    if (e.event === 'hello') p.hello = true;
    if (e.event === 'scene_result' && e.fps_avg > 0 && (e.stats?.primitives ?? 0) > 0) p.scene = e;
  }
  return p;
}

async function build(): Promise<void> {
  const p = Bun.spawn(['cargo', 'build', '--profile', 'profiling', '-p', 'charon-player'], {
    cwd: ROOT,
    stdio: ['inherit', 'inherit', 'inherit'],
  });
  if ((await p.exited) !== 0) die('build failed');
}

async function instantiate(out: string): Promise<void> {
  console.log('smoke 1/2: download, compile and instantiate the engine');
  const proc = startProcess(BIN, ['run', '--cache', path.join(ROOT, '.cache'), '--instantiate-only'], {
    logPath: path.join(out, 'instantiate.log'),
  });
  const { code } = await proc.wait();
  if (code !== 0) die(`instantiate failed (exit ${code}); see ${out}/instantiate.log`);
  console.log('  ok');
}

async function join(out: string, seconds: number): Promise<void> {
  if (!(await Bun.file(COOKIE).exists())) {
    console.log('smoke 2/2: skipped (no .secrets/roblosecurity)');
    return;
  }
  console.log(`smoke 2/2: join Styx headless, wait up to ${seconds} s for a rendered scene`);
  const timeline = path.join(out, 'timeline.jsonl');
  const proc = startProcess(
    BIN,
    [
      'run',
      '--cache',
      path.join(ROOT, '.cache'),
      '--cookie-file',
      COOKIE,
      '--place',
      STYX_PLACE,
      '--launch-data',
      '{"mode":"auto","scenes":["town"]}',
      '--seconds',
      String(seconds),
      '--mute',
      '--timeline',
      timeline,
    ],
    { logPath: path.join(out, 'player.log') },
  );
  const lines: string[] = [];
  const stop = tailFile(
    async () => ((await Bun.file(timeline).exists()) ? timeline : null),
    (l) => lines.push(l),
  );
  let progress = readProgress(lines);
  while (!proc.exited() && !progress.scene) {
    await sleep(500);
    progress = readProgress(lines);
  }
  stop();
  await proc.kill();
  progress = readProgress(lines);
  if (!progress.hello) die(`Styx never said hello; see ${out}/player.log`);
  if (!progress.scene) die(`no rendered scene_result within ${seconds} s; see ${out}/player.log`);
  const s = progress.scene;
  console.log(`  ok: ${s.scene} at ${Math.round(s.fps_avg)} fps, ${s.stats?.primitives} primitives`);
}

if (import.meta.main) {
  const { values } = parseArgs({
    options: { seconds: { type: 'string', default: '180' }, help: { type: 'boolean', short: 'h' } },
  });
  if (values.help) usage(import.meta.path, 0);
  const seconds = Number(values.seconds);
  if (!(seconds > 0)) usage(import.meta.path);
  const out = path.join(stateDir(), `${timestamp()}-smoke`);
  await mkdir(out, { recursive: true });
  await build();
  await instantiate(out);
  await join(out, seconds);
  console.log('smoke passed');
}
