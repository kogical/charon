#!/usr/bin/env bun
// Single-client benchmark runs of charon-player (see docs/perf/profiling.md).
//
//   run.ts tools                            check profiling tools, print install hints
//   run.ts run       PLACE SECONDS [ARGS]   uncapped 1920x1080 run with a per-second timeline
//   run.ts coldstart PLACE SECONDS [ARGS]   cold (empty asset cache) then warm run, one timeline each
//   run.ts profile   PLACE SECONDS [ARGS]   `run` under samply with wasm perf maps
//   run.ts tracy     PLACE SECONDS [ARGS]   `run` streaming spans to Tracy
//
// Raw output goes to ${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-<kind>/. The
// login cookie is read from .secrets/roblosecurity by charon-player itself; it never appears in
// argv or output here.
import { mkdir, mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { exe, have, ROOT, runTee, usage } from '../lib/cli.ts';
import { stateDir, timestamp } from '../lib/util.ts';
import { coldCache } from './harness/clients.ts';

const CACHE = process.env.CHARON_BENCH_CACHE || path.join(ROOT, '.cache');
const COOKIE = path.join(ROOT, '.secrets/roblosecurity');
const BIN = path.join(ROOT, 'target/profiling', exe('charon-player'));

async function tools(): Promise<boolean> {
  let ok = true;
  const check = (name: string, hint: string) => {
    const p = Bun.which(name);
    console.log(`  ${name.padEnd(10)} ${p ? `ok (${p})` : `missing — ${hint}`}`);
    if (!p) ok = false;
  };
  console.log('profiling tools:');
  check('samply', 'cargo install --locked samply');
  check('perf', 'sudo pacman -S perf   (apt: linux-tools-common, dnf: perf)');
  check('tracy', 'sudo pacman -S tracy (or build the profiler GUI matching tracy-client 0.19 / Tracy 0.12)');
  const paranoid = Bun.file('/proc/sys/kernel/perf_event_paranoid');
  if (await paranoid.exists()) {
    const p = Number((await paranoid.text()).trim());
    if (p > 1) {
      console.log(`  note: kernel.perf_event_paranoid=${p}; samply/perf need <= 1:`);
      console.log('        echo 1 | sudo tee /proc/sys/kernel/perf_event_paranoid');
    }
  }
  return ok;
}

async function build(extra: string[] = []) {
  const p = Bun.spawn(['cargo', 'build', '--profile', 'profiling', '-p', 'charon-player', ...extra], {
    cwd: ROOT,
    stdio: ['inherit', 'inherit', 'inherit'],
  });
  if ((await p.exited) !== 0) process.exit(1);
}

async function outdir(kind: string): Promise<string> {
  const d = path.join(stateDir(), `${timestamp()}-${kind}`);
  await mkdir(d, { recursive: true });
  return d;
}

// charon-player arguments every run shares: fixed size, uncapped, timeline. Pass
// `--import-timing` as an extra arg when diagnosing host-call overhead.
const playerArgs = (out: string, place: string, seconds: string, cache = CACHE) => [
  'run',
  '--window',
  '--cache',
  cache,
  '--cookie-file',
  COOKIE,
  '--place',
  place,
  '--seconds',
  seconds,
  '--window-size',
  '1920x1080',
  '--present-mode',
  'immediate',
  '--mute',
  '--timeline',
  path.join(out, 'timeline.jsonl'),
];

const runPlayer = (out: string, place: string, seconds: string, extra: string[], cache?: string) =>
  runTee([BIN, ...playerArgs(out, place, seconds, cache), ...extra], path.join(out, 'player.log'), { cwd: ROOT });

const [cmd, place, seconds, ...extra] = process.argv.slice(2);
if (cmd === '--help') usage(import.meta.path, 0);
if (cmd === 'tools') process.exit((await tools()) ? 0 : 1);
if (!cmd || !place || !seconds) usage(import.meta.path);

switch (cmd) {
  case 'run': {
    await build();
    const out = await outdir('run');
    await runPlayer(out, place, seconds, extra);
    console.log(`results: ${out}`);
    break;
  }
  case 'coldstart': {
    await build();
    const out = await outdir('coldstart');
    // A cache sharing the compiled module and client files, but with no assets or OPFS.
    const tmp = await mkdtemp(path.join(os.tmpdir(), 'charon-cold-'));
    try {
      await coldCache(CACHE, tmp);
      for (const pass of ['cold', 'warm']) {
        await mkdir(path.join(out, pass), { recursive: true });
        await runPlayer(path.join(out, pass), place, seconds, extra, tmp);
      }
    } finally {
      await rm(tmp, { recursive: true, force: true });
    }
    console.log(`results: ${out}/{cold,warm}`);
    break;
  }
  case 'profile': {
    if (!have('samply')) {
      await tools();
      process.exit(1);
    }
    await build();
    const out = await outdir('profile');
    const profile = path.join(out, 'profile.json.gz');
    await runTee(
      [
        'samply',
        'record',
        '--save-only',
        '-o',
        profile,
        '--',
        BIN,
        ...playerArgs(out, place, seconds),
        '--wasm-profiler',
        'perfmap',
        ...extra,
      ],
      path.join(out, 'player.log'),
      { cwd: ROOT },
    );
    console.log(`results: ${out} (open with: samply load ${profile})`);
    break;
  }
  case 'tracy': {
    await build(['--features', 'tracy']);
    const out = await outdir('tracy');
    process.stderr.write('open the Tracy profiler and connect to 127.0.0.1; events are buffered from start-up\n');
    await runPlayer(out, place, seconds, [...extra, '--tracy']);
    console.log(`results: ${out}`);
    break;
  }
  default:
    usage(import.meta.path);
}
