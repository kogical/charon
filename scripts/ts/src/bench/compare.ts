#!/usr/bin/env bun
// Styx cross-client harness (see docs/bench/methodology.md).
//
//   bench-harness.ts run [options]       run Styx in each client, median of N passes
//   bench-harness.ts report RUN_DIR      rebuild the summary of an earlier run
//   bench-harness.ts env                 print the machine metadata recorded with runs
//   bench-harness.ts setup CLIENT        open a client in the Styx place (manual mode) to set
//                                         its in-game settings once
//
// run options:
//   --clients a,b,…        charon, chromium, sober, mocktail, cordial, weblox (default: all
//                          installed; missing clients are skipped with a warning)
//   --place ID             place (default Styx, 88977160148247)
//   --passes N             measured passes per client (default 3)
//   --no-warmup            skip the discarded warm-up launch per client
//   --vsync                vsync instead of uncapped
//   --size WxH             resolution (default 1920x1080)
//   --scenes a,b,…         scenes to run (clients without launchData run all of them)
//   --cold                 start each pass from empty caches where that is safe (charon,
//                          Chromium); other clients are run warm and noted
//   --hello-timeout S      seconds to wait for the place to start (default 300)
//   --run-timeout S        seconds to wait for a pass to finish (default 2400)
//   --chromium-bin PATH, --chromium-flag FLAG (repeatable), --weblox-bin PATH
//   --save / --no-save     save the curated summary to bench/results/ without asking
//   --json                 JSON lines on stdout instead of human-readable progress
//
// Raw output (STYX events, client logs, metadata) goes to
// ${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-compare/.
import { promises as fs } from 'node:fs';
import path from 'node:path';
import readline from 'node:readline/promises';
import { CLIENTS, type Adapter } from './harness/clients.ts';
import { header, ROOT } from '../lib/cli.ts';
import { collect, machineSlug } from './harness/env.ts';
import { forceWindowSize, type Size } from './harness/kwin.ts';
import {
  digestPass,
  markdown,
  summarizeClient,
  type ClientSummary,
  type PassResult,
  type Summary,
} from './harness/summary.ts';
import {
  errorMessage,
  makeOutput,
  optStr,
  sleep,
  stateDir,
  timestamp,
  which,
  type Opts,
  type Output,
  type StyxEvent,
} from '../lib/util.ts';

const STYX_PLACE = '88977160148247';
const BOOLEAN = new Set(['no-warmup', 'vsync', 'cold', 'save', 'no-save', 'json', 'help']);
const REPEATABLE = new Set(['chromium-flag']);
const PASS_GAP_MS = 5000;

function parseArgs(argv: string[]): Opts {
  const opts: Opts = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]!;
    if (!a.startsWith('--')) {
      opts._.push(a);
      continue;
    }
    const [k = '', inline] = a.slice(2).split(/=(.*)/s, 2);
    let v: string | undefined = inline;
    if (BOOLEAN.has(k)) {
      opts[k] = true;
      continue;
    }
    if (v === undefined) v = argv[++i];
    if (v === undefined) throw new Error(`--${k} needs a value`);
    if (REPEATABLE.has(k)) {
      const list = opts[k];
      opts[k] = Array.isArray(list) ? [...list, v] : [v];
    } else opts[k] = v;
  }
  return opts;
}

function usage() {
  process.stderr.write(header(import.meta.path));
}

const parseSize = (s: string): Size => {
  const m = /^(\d+)x(\d+)$/.exec(s);
  if (!m) throw new Error(`bad --size ${s} (want WxH)`);
  return { w: Number(m[1]), h: Number(m[2]) };
};

// The KWin rule of the pass in progress, restored on Ctrl+C or a kill too, so it never outlives
// the run.
let restoreWindowRule: (() => Promise<void>) | null = null;
for (const sig of ['SIGINT', 'SIGTERM']) {
  process.on(sig, async () => {
    const restore = restoreWindowRule;
    if (restore) await restore().catch(() => {});
    process.exit(130);
  });
}

// How long the warm-up launch stays in the place after `hello`. It only has to download the
// place's assets and save the client's settings; it runs no scenes to the end, so it takes about
// a minute instead of a full pass. The first measured scenes' own 5 s warm-up absorbs the rest.
const WARMUP_LINGER_S = 30;

// One launch of one client: collect STYX events until `done`, a timeout or an early exit.
interface PassArgs {
  adapter: Adapter;
  client: string;
  label: string;
  warmup: boolean;
  runDir: string;
  shared: string;
  opts: Opts;
  size: Size;
  out: Output;
  place: string;
  scenes: string[] | null;
  runId: string;
}

interface PassRecord {
  client: string;
  pass: string;
  warmup: boolean;
  ok: boolean;
  reason: string | null;
  hello_s: number | null;
  seconds: number | null;
}

async function runPass({
  adapter,
  client,
  label,
  warmup,
  runDir,
  shared,
  opts,
  size,
  out,
  place,
  scenes,
  runId,
}: PassArgs): Promise<PassRecord & PassResult> {
  const passDir = path.join(runDir, client, label);
  await fs.mkdir(passDir, { recursive: true });
  const launch = { mode: 'auto', run: runId, client, ...(scenes ? { scenes } : {}) };
  const events: StyxEvent[] = [];
  const seen = new Set<string>();
  const styxFile = await fs.open(path.join(passDir, 'styx.jsonl'), 'a');
  let resolveHello: (ev: StyxEvent) => void = () => {};
  let resolveDone: (ev: StyxEvent) => void = () => {};
  const helloP = new Promise<StyxEvent>((r) => (resolveHello = r));
  const doneP = new Promise<StyxEvent>((r) => (resolveDone = r));
  const parts = new Map<string, Map<number, string>>();
  const onStyx = (ev: StyxEvent): void => {
    // The same line can be scraped from two sources (process output and the client's log).
    const key = JSON.stringify(ev);
    if (seen.has(key)) return;
    seen.add(key);
    // Long events arrive as `part` events (log lines are cut at ~970 characters): join them.
    if (ev.event === 'part') {
      const p = parts.get(ev.id) ?? new Map();
      p.set(ev.i, ev.chunk);
      parts.set(ev.id, p);
      if (p.size === ev.n) {
        parts.delete(ev.id);
        try {
          onStyx(
            JSON.parse(
              [...p.entries()]
                .toSorted((a, b) => a[0] - b[0])
                .map(([, c]) => c)
                .join(''),
            ),
          );
        } catch {
          out.event(
            'warning',
            { client, pass: label, message: `part ${ev.id} did not decode` },
            `part ${ev.id} did not decode`,
            'warn',
          );
        }
      }
      return;
    }
    events.push(ev);
    styxFile.write(`${key}\n`).catch(() => {});
    if (ev.event === 'hello') resolveHello(ev);
    if (ev.event === 'done') resolveDone(ev);
    if (ev.event === 'scene_result') {
      out.event(
        'scene_result',
        { client, pass: label, result: ev },
        `${ev.scene}${ev.variant && ev.variant !== 'default' ? ` ${ev.variant}` : ''}: ${ev.fps_avg} FPS, 1% low ${ev.low1_fps}, p99 ${ev.p99_ms} ms`,
      );
    }
  };
  out.event('pass_start', { client, pass: label, warmup }, warmup ? 'warm-up launch (discarded)' : 'launching');
  const started = Date.now();
  const ctx = {
    root: ROOT,
    place,
    launchData: JSON.stringify(launch),
    size,
    vsync: !!opts.vsync,
    passDir,
    shared,
    cold: !!opts.cold && !warmup,
    opts,
  };
  const record: PassRecord = { client, pass: label, warmup, ok: false, reason: null, hello_s: null, seconds: null };
  let handle: Awaited<ReturnType<Adapter['launch']>> | null = null;
  let cleanupTimers = () => {};
  try {
    // Every client's window at the run's size, borderless at the top left (KDE Plasma).
    restoreWindowRule = await forceWindowSize(adapter.windowClass.name, size, adapter.windowClass.match);
    handle = await adapter.launch(ctx, onStyx);
    const exited = handle.proc.wait().then(() => 'exited' as const);
    // Cleared once the pass ends, so a pending timer doesn't keep the process alive.
    const timers: ReturnType<typeof setTimeout>[] = [];
    const timeout = (s: number) =>
      new Promise<'timeout'>((resolve) => {
        timers.push(setTimeout(() => resolve('timeout'), s * 1000));
      });
    cleanupTimers = () => timers.forEach(clearTimeout);
    const hello = await Promise.race([helloP, exited, timeout(Number(optStr(opts, 'hello-timeout') ?? 300))]);
    if (hello === 'exited' || hello === 'timeout') {
      record.reason =
        hello === 'exited'
          ? 'client exited before the place started'
          : 'no STYX hello (not signed in, join failed, or logs not found)';
    } else {
      const helloS = (Date.now() - started) / 1000;
      record.hello_s = helloS;
      out.event(
        'hello',
        { client, pass: label, hello_s: record.hello_s, client_version: hello.client_version },
        `in the place after ${helloS.toFixed(1)} s`,
      );
      const done = warmup
        ? await Promise.race([exited, timeout(WARMUP_LINGER_S).then(() => 'lingered' as const)])
        : await Promise.race([doneP, exited, timeout(Number(optStr(opts, 'run-timeout') ?? 2400))]);
      if (done === 'exited') record.reason = 'client exited mid-run';
      else if (done === 'timeout') record.reason = 'run timed out';
      else record.ok = true;
    }
  } catch (e) {
    record.reason = errorMessage(e);
  } finally {
    cleanupTimers();
    if (handle) await handle.stop().catch(() => {});
    const restore = restoreWindowRule;
    restoreWindowRule = null;
    if (restore) await restore().catch(() => {});
    await styxFile.close().catch(() => {});
  }
  const seconds = (Date.now() - started) / 1000;
  record.seconds = seconds;
  await fs.writeFile(path.join(passDir, 'pass.json'), `${JSON.stringify(record, null, 2)}\n`);
  if (record.ok) out.event('pass_done', record, `done in ${seconds.toFixed(0)} s`, 'ok');
  else out.event('pass_failed', record, `failed: ${record.reason}`, 'error');
  return { ...record, digest: digestPass(events) };
}

async function readPasses(runDir: string, client: string): Promise<PassResult[]> {
  const passes: PassResult[] = [];
  const dir = path.join(runDir, client);
  for (const label of (await fs.readdir(dir).catch((): string[] => [])).toSorted()) {
    const rec: PassRecord | null = JSON.parse(
      await fs.readFile(path.join(dir, label, 'pass.json'), 'utf8').catch(() => 'null'),
    );
    if (!rec || rec.warmup) continue;
    const raw = await fs.readFile(path.join(dir, label, 'styx.jsonl'), 'utf8').catch(() => '');
    const events = raw
      .split('\n')
      .filter(Boolean)
      .map((l) => JSON.parse(l));
    passes.push({ ...rec, digest: digestPass(events) });
  }
  return passes;
}

interface RunFile {
  date: string;
  place: string;
  passes: number;
  warmup: boolean;
  scenes_override: string[] | null;
  mode: Summary['mode'];
  env: Summary['env'];
  clients: { name: string; version: string | null; capped: boolean; notes: string[] }[];
}

async function buildSummary(runDir: string): Promise<Summary> {
  const run: RunFile = JSON.parse(await fs.readFile(path.join(runDir, 'run.json'), 'utf8'));
  const clients: Record<string, ClientSummary> = {};
  for (const c of run.clients) {
    const passes = await readPasses(runDir, c.name);
    if (passes.length === 0) continue;
    clients[c.name] = { ...summarizeClient(passes), host_version: c.version, capped: c.capped, notes: c.notes };
  }
  const suiteVersion = Object.values(clients)
    .map((c) => c.suite_version)
    .find((v) => v !== null);
  return {
    date: run.date,
    place: run.place,
    mode: run.mode,
    passes: run.passes,
    warmup: run.warmup,
    suite_version: suiteVersion ?? null,
    standard: run.mode.window_rule && !run.scenes_override && Object.values(clients).every((c) => c.standard !== false),
    env: run.env,
    clients,
  };
}

async function writeSummary(runDir: string, out: Output): Promise<Summary> {
  const summary = await buildSummary(runDir);
  await fs.writeFile(path.join(runDir, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`);
  await fs.writeFile(path.join(runDir, 'summary.md'), markdown(summary));
  out.event('summary', { run_dir: runDir, summary }, `summary: ${path.join(runDir, 'summary.md')}`, 'ok');
  return summary;
}

// Copy the curated summary into bench/results/, after asking (or as --save/--no-save say).
async function maybeSave(summary: Summary, opts: Opts, out: Output): Promise<string | null> {
  const mode = `${summary.mode.size.w}x${summary.mode.size.h}-${summary.mode.vsync ? 'vsync' : 'uncapped'}`;
  const dest = path.join(ROOT, 'bench/results', `${summary.date}-${machineSlug(summary.env)}-${mode}`);
  let save = opts.save ? true : opts['no-save'] ? false : null;
  if (save === null) {
    if (out.json || !process.stdin.isTTY || !process.stderr.isTTY) {
      out.event(
        'save_skipped',
        { reason: 'no --save and no terminal to ask', dest: path.relative(ROOT, dest) },
        'not saved (pass --save to keep it)',
        'warn',
      );
      return null;
    }
    const rl = readline.createInterface({ input: process.stdin, output: process.stderr });
    const answer = await rl.question(`Save the curated summary to ${path.relative(ROOT, dest)}/? [y/N] `);
    rl.close();
    save = /^y(es)?$/i.test(answer.trim());
  }
  if (!save) {
    out.event('save_skipped', { reason: 'declined', dest: path.relative(ROOT, dest) }, 'not saved');
    return null;
  }
  await fs.mkdir(dest, { recursive: true });
  await fs.writeFile(path.join(dest, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`);
  await fs.writeFile(path.join(dest, 'README.md'), markdown(summary));
  out.event('saved', { path: path.relative(ROOT, dest) }, `saved to ${path.relative(ROOT, dest)}/`, 'ok');
  return dest;
}

// Open one client in the place in manual mode (nothing starts on its own), in a normal window,
// so its in-game settings can be set: Maximum Frame Rate 240 and graphics at the top level.
// They persist in the client's own storage (charon sets the frame rate itself).
async function cmdSetup(opts: Opts, out: Output) {
  const name = opts._[1] ?? '';
  const adapter = CLIENTS[name];
  if (!adapter) throw new Error(`setup needs a client: ${Object.keys(CLIENTS).join(', ')}`);
  const check = await adapter.check({ root: ROOT, opts });
  if (!check.ok) throw new Error(`${name}: ${check.reason}`);
  if (adapter.prepare) await adapter.prepare({ root: ROOT, out, opts });
  const dir = path.join(stateDir(), `${timestamp()}-setup`, name);
  await fs.mkdir(dir, { recursive: true });
  out.event(
    'setup_start',
    { client: name },
    `opening ${name}: in the in-game settings, set Maximum Frame Rate to 240 and Graphics Quality to the top level, then close the client`,
  );
  const handle = await adapter.launch(
    {
      root: ROOT,
      place: optStr(opts, 'place') ?? STYX_PLACE,
      launchData: JSON.stringify({ mode: 'manual', client: name }),
      size: parseSize(optStr(opts, 'size') ?? '1920x1080'),
      vsync: true,
      passDir: dir,
      shared: dir,
      cold: false,
      opts,
    },
    () => {},
  );
  await handle.proc.wait();
  await handle.stop().catch(() => {});
  const uncap = await adapter.uncap({ root: ROOT, opts });
  out.event(
    'setup_done',
    { client: name, ...uncap },
    uncap.uncapped ? `${name}: Maximum Frame Rate is 240` : uncap.note,
    uncap.uncapped ? 'ok' : 'warn',
  );
}

async function cmdRun(opts: Opts, out: Output) {
  const size = parseSize(optStr(opts, 'size') ?? '1920x1080');
  const place = optStr(opts, 'place') ?? STYX_PLACE;
  const passes = Number(optStr(opts, 'passes') ?? 3);
  if (!Number.isInteger(passes) || passes < 1) throw new Error('--passes must be a positive integer');
  const scenes = optStr(opts, 'scenes')?.split(',').filter(Boolean) ?? null;
  // Window sizes are enforced with a KWin rule; elsewhere the run is marked non-standard.
  const windowRule = /KDE/i.test(process.env.XDG_CURRENT_DESKTOP ?? '') && !!(await which('qdbus6'));
  if (!windowRule)
    out.event('warn', {}, 'not a KDE Plasma session: client window sizes are not enforced (non-standard)', 'warn');
  const names = optStr(opts, 'clients')?.split(',').filter(Boolean) ?? Object.keys(CLIENTS);
  const explicit = !!opts.clients;
  for (const name of names) {
    if (!CLIENTS[name]) throw new Error(`unknown client ${name} (known: ${Object.keys(CLIENTS).join(', ')})`);
  }

  const date = new Date();
  const runDir = path.join(stateDir(), `${timestamp(date)}-compare`);
  await fs.mkdir(runDir, { recursive: true });
  const env = await collect({ root: ROOT });
  out.event('run_start', { run_dir: runDir, env, size, vsync: !!opts.vsync, passes }, `raw output: ${runDir}`);

  const active: {
    name: string;
    adapter: Adapter;
    shared: string;
    version: string | null;
    capped: boolean;
    notes: string[];
  }[] = [];
  for (const name of names) {
    const adapter = CLIENTS[name]!;
    const check = await adapter.check({ root: ROOT, opts });
    if (!check.ok) {
      out.event(
        'client_skipped',
        { client: name, reason: check.reason },
        `skipped: ${check.reason}`,
        explicit ? 'error' : 'warn',
      );
      if (explicit) throw new Error(`${name}: ${check.reason}`);
      continue;
    }
    const notes: string[] = [];
    if (!adapter.launchData) notes.push('no launchData: runs the full default suite after the menu countdown');
    // A capped engine only matters when the display could show more than 60 FPS.
    const uncap = await adapter.uncap({ root: ROOT, opts });
    const capped = !uncap.uncapped;
    if (uncap.note) notes.push(uncap.note);
    if (opts.cold && !['charon', 'chromium'].includes(name))
      notes.push('--cold not applied (caches not safely clearable)');
    const shared = path.join(runDir, name, '_shared');
    await fs.mkdir(shared, { recursive: true });
    if (adapter.prepare) await adapter.prepare({ root: ROOT, out, opts });
    const version = await adapter.version({ root: ROOT, opts });
    out.event(
      'client_ready',
      { client: name, version, capped, uncap: uncap.how ?? null, notes },
      `${version ?? 'version unknown'}${notes.length ? ` (${notes.join('; ')})` : ''}`,
    );
    active.push({ name, adapter, shared, version, capped, notes });
  }
  if (active.length === 0) throw new Error('no clients to run');

  await fs.writeFile(
    path.join(runDir, 'run.json'),
    `${JSON.stringify(
      {
        date: date.toISOString().slice(0, 10),
        place,
        passes,
        warmup: !opts['no-warmup'],
        scenes_override: scenes,
        mode: { size, vsync: !!opts.vsync, window_rule: windowRule, cold: !!opts.cold },
        env,
        clients: active.map(({ name, version, capped, notes }) => ({ name, version, capped, notes })),
      },
      null,
      2,
    )}\n`,
  );

  // Warm-up launches first, then the measured passes in rounds, rotating which client goes
  // first, so slow drift (thermals, server load, time of day) is spread over every client.
  const rounds: { label: string; warmup: boolean; order: typeof active }[] = [];
  if (!opts['no-warmup']) rounds.push({ label: 'warmup', warmup: true, order: active });
  for (let p = 1; p <= passes; p++) {
    const shift = (p - 1) % active.length;
    rounds.push({ label: `pass-${p}`, warmup: false, order: [...active.slice(shift), ...active.slice(0, shift)] });
  }
  const runId = timestamp(date);
  for (const round of rounds) {
    for (const c of round.order) {
      await runPass({
        adapter: c.adapter,
        client: c.name,
        label: round.label,
        warmup: round.warmup,
        runDir,
        shared: c.shared,
        opts,
        size,
        out,
        place,
        scenes,
        runId: `${runId}-${c.name}-${round.label}`,
      });
      await sleep(PASS_GAP_MS);
    }
  }
  for (const c of active) {
    if (c.adapter.cleanup) await c.adapter.cleanup(c.shared).catch(() => {});
    await fs.rm(c.shared, { recursive: true, force: true }).catch(() => {});
  }
  const summary = await writeSummary(runDir, out);
  if (!out.json) process.stdout.write(`${await fs.readFile(path.join(runDir, 'summary.md'), 'utf8')}\n`);
  if (Object.values(summary.clients).every((c) => c.passes_ok === 0))
    throw new Error('no pass completed; see pass_failed above');
  await maybeSave(summary, opts, out);
}

async function cmdReport(opts: Opts, out: Output) {
  const runDir = opts._[1];
  if (!runDir) throw new Error('usage: bench-harness.ts report RUN_DIR');
  const summary = await writeSummary(path.resolve(runDir), out);
  if (!out.json) process.stdout.write(`${markdown(summary)}\n`);
  await maybeSave(summary, opts, out);
}

async function main() {
  let opts: Opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (e) {
    process.stderr.write(`${errorMessage(e)}\n`);
    process.exit(2);
  }
  const out = makeOutput(!!opts.json);
  const cmd = opts._[0];
  if (!cmd || opts.help) {
    usage();
    process.exit(cmd ? 0 : 2);
  }
  try {
    if (cmd === 'run') await cmdRun(opts, out);
    else if (cmd === 'report') await cmdReport(opts, out);
    else if (cmd === 'setup') await cmdSetup(opts, out);
    else if (cmd === 'env') {
      const env = await collect({ root: ROOT });
      if (out.json) out.event('env', { env, slug: machineSlug(env) });
      else process.stdout.write(`${JSON.stringify({ ...env, slug: machineSlug(env) }, null, 2)}\n`);
    } else throw new Error(`unknown command ${cmd}`);
  } catch (e) {
    out.event('error', { message: errorMessage(e) }, errorMessage(e), 'error');
    process.exit(1);
  }
}

void main();
