#!/usr/bin/env node
// Styx cross-client harness (see docs/benchmark-methodology.md).
//
//   bench-harness.mjs run [options]       run Styx in each client, median of N passes
//   bench-harness.mjs report RUN_DIR      rebuild the summary of an earlier run
//   bench-harness.mjs env                 print the machine metadata recorded with runs
//
// run options:
//   --clients a,b,…        charon, chromium, sober, mocktail, cordial, weblox (default: all
//                          installed; missing clients are skipped with a warning)
//   --place ID             place (default Styx, 88977160148247)
//   --passes N             measured passes per client (default 3)
//   --no-warmup            skip the discarded warm-up launch per client
//   --vsync                vsync instead of uncapped
//   --refresh HZ           gamescope's refresh for --vsync runs (default 60)
//   --size WxH             resolution (default 1920x1080)
//   --scenes a,b,…         scenes to run (clients without launchData run all of them)
//   --cold                 start each pass from empty caches where that is safe (charon,
//                          Chromium); other clients are run warm and noted
//   --window               show the nested gamescope window (default: gamescope's headless
//                          backend, so nothing appears on the desktop; rendering is the same)
//   --no-gamescope         run without gamescope (results are marked non-standard)
//   --hello-timeout S      seconds to wait for the place to start (default 300)
//   --run-timeout S        seconds to wait for a pass to finish (default 2400)
//   --chromium-bin PATH, --chromium-flag FLAG (repeatable), --weblox-bin PATH
//   --save / --no-save     save the curated summary to bench/results/ without asking
//   --json                 JSON lines on stdout instead of human-readable progress
//
// Raw output (STYX events, client logs, metadata) goes to
// ${XDG_STATE_HOME:-~/.local/state}/charon/bench/<timestamp>-compare/.
import { promises as fs, readFileSync } from 'node:fs';
import path from 'node:path';
import readline from 'node:readline/promises';
import { fileURLToPath } from 'node:url';
import { CLIENTS } from './bench/clients.mjs';
import { collect, machineSlug } from './bench/env.mjs';
import { digestPass, markdown, summarizeClient } from './bench/summary.mjs';
import { makeOutput, sleep, stateDir, timestamp, which } from './bench/util.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const STYX_PLACE = '88977160148247';
const BOOLEAN = new Set(['no-warmup', 'vsync', 'cold', 'no-gamescope', 'window', 'save', 'no-save', 'json', 'help']);
const REPEATABLE = new Set(['chromium-flag']);
const PASS_GAP_MS = 5000;
const UNCAPPED_REFRESH = 1000;

function parseArgs(argv) {
  const opts = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) {
      opts._.push(a);
      continue;
    }
    let [k, v] = a.slice(2).split(/=(.*)/s, 2);
    if (BOOLEAN.has(k)) {
      opts[k] = true;
      continue;
    }
    if (v === undefined) v = argv[++i];
    if (v === undefined) throw new Error(`--${k} needs a value`);
    if (REPEATABLE.has(k)) (opts[k] ??= []).push(v);
    else opts[k] = v;
  }
  return opts;
}

function usage() {
  const text = readFileSync(fileURLToPath(import.meta.url), 'utf8');
  process.stderr.write(`${text.split('\n').slice(1, 30).map((l) => l.replace(/^\/\/ ?/, '')).join('\n')}\n`);
}

const parseSize = (s) => {
  const m = /^(\d+)x(\d+)$/.exec(s);
  if (!m) throw new Error(`bad --size ${s} (want WxH)`);
  return { w: Number(m[1]), h: Number(m[2]) };
};

// Wrap a command in a nested gamescope at the run's resolution, so compositor scaling and
// window clamping are identical for every client. By default gamescope uses its headless
// backend: clients still render and present on the GPU, but no window appears. Uncapped runs
// allow immediate flips so gamescope itself doesn't pace the client.
function makeWrap(useGamescope, size, vsync, showWindow, refresh) {
  if (!useGamescope) return (cmd, args) => [cmd, args];
  // gamescope paces nested clients at its own refresh (about 60 Hz by default, focused or
  // not), so uncapped runs raise it far above any client's frame rate.
  const hz = String(vsync ? refresh : UNCAPPED_REFRESH);
  return (cmd, args) => [
    'gamescope',
    [
      ...(showWindow ? [] : ['--backend', 'headless']),
      '-W', String(size.w), '-H', String(size.h), '-w', String(size.w), '-h', String(size.h),
      '-r', hz, '-o', hz,
      ...(vsync ? [] : ['--immediate-flips']),
      '--', cmd, ...args,
    ],
  ];
}

// One launch of one client: collect STYX events until `done`, a timeout or an early exit.
async function runPass({ adapter, client, label, warmup, runDir, shared, opts, wrap, size, out, place, scenes, runId }) {
  const passDir = path.join(runDir, client, label);
  await fs.mkdir(passDir, { recursive: true });
  const launch = { mode: 'auto', run: runId, client, ...(scenes ? { scenes } : {}) };
  const events = [];
  const seen = new Set();
  const styxFile = await fs.open(path.join(passDir, 'styx.jsonl'), 'a');
  let resolveHello;
  let resolveDone;
  const helloP = new Promise((r) => (resolveHello = r));
  const doneP = new Promise((r) => (resolveDone = r));
  const parts = new Map();
  const onStyx = (ev) => {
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
          onStyx(JSON.parse([...p.entries()].sort((a, b) => a[0] - b[0]).map(([, c]) => c).join('')));
        } catch {
          out.event('warning', { client, pass: label, message: `part ${ev.id} did not decode` }, `part ${ev.id} did not decode`, 'warn');
        }
      }
      return;
    }
    events.push(ev);
    styxFile.write(`${key}\n`).catch(() => {});
    if (ev.event === 'hello') resolveHello(ev);
    if (ev.event === 'done') resolveDone(ev);
    if (ev.event === 'scene_result') {
      out.event('scene_result', { client, pass: label, result: ev }, `${ev.scene}${ev.variant && ev.variant !== 'default' ? ` ${ev.variant}` : ''}: ${ev.fps_avg} FPS, 1% low ${ev.low1_fps}, p99 ${ev.p99_ms} ms`);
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
    wrap,
    opts,
  };
  const record = { client, pass: label, warmup, ok: false, reason: null, hello_s: null, seconds: null };
  let handle = null;
  let cleanupTimers = () => {};
  try {
    handle = await adapter.launch(ctx, onStyx);
    const exited = handle.proc.wait().then(() => 'exited');
    // Cleared once the pass ends, so a pending timer doesn't keep the process alive.
    const timers = [];
    const timeout = (s) =>
      new Promise((resolve) => {
        timers.push(setTimeout(() => resolve('timeout'), s * 1000));
      });
    cleanupTimers = () => timers.forEach(clearTimeout);
    const hello = await Promise.race([helloP, exited, timeout(Number(opts['hello-timeout'] ?? 300))]);
    if (hello === 'exited' || hello === 'timeout') {
      record.reason = hello === 'exited' ? 'client exited before the place started' : 'no STYX hello (not signed in, join failed, or logs not found)';
    } else {
      record.hello_s = (Date.now() - started) / 1000;
      out.event('hello', { client, pass: label, hello_s: record.hello_s, client_version: hello.client_version }, `in the place after ${record.hello_s.toFixed(1)} s`);
      const done = await Promise.race([doneP, exited, timeout(Number(opts['run-timeout'] ?? 2400))]);
      if (done === 'exited') record.reason = 'client exited mid-run';
      else if (done === 'timeout') record.reason = 'run timed out';
      else record.ok = true;
    }
  } catch (e) {
    record.reason = e.message;
  } finally {
    cleanupTimers();
    if (handle) await handle.stop().catch(() => {});
    await styxFile.close().catch(() => {});
  }
  record.seconds = (Date.now() - started) / 1000;
  await fs.writeFile(path.join(passDir, 'pass.json'), `${JSON.stringify(record, null, 2)}\n`);
  if (record.ok) out.event('pass_done', record, `done in ${record.seconds.toFixed(0)} s`, 'ok');
  else out.event('pass_failed', record, `failed: ${record.reason}`, 'error');
  return { ...record, digest: digestPass(events) };
}

async function readPasses(runDir, client) {
  const passes = [];
  const dir = path.join(runDir, client);
  for (const label of (await fs.readdir(dir).catch(() => [])).sort()) {
    const rec = JSON.parse(await fs.readFile(path.join(dir, label, 'pass.json'), 'utf8').catch(() => 'null'));
    if (!rec || rec.warmup) continue;
    const raw = await fs.readFile(path.join(dir, label, 'styx.jsonl'), 'utf8').catch(() => '');
    const events = raw.split('\n').filter(Boolean).map((l) => JSON.parse(l));
    passes.push({ ...rec, digest: digestPass(events) });
  }
  return passes;
}

async function buildSummary(runDir) {
  const run = JSON.parse(await fs.readFile(path.join(runDir, 'run.json'), 'utf8'));
  const clients = {};
  for (const c of run.clients) {
    const passes = await readPasses(runDir, c.name);
    if (passes.length === 0) continue;
    clients[c.name] = { ...summarizeClient(passes), host_version: c.version, capped: !!c.capped, notes: c.notes };
  }
  const versions = Object.values(clients).map((c) => c.suite_version).filter((v) => v !== null);
  return {
    date: run.date,
    place: run.place,
    mode: run.mode,
    passes: run.passes,
    warmup: run.warmup,
    suite_version: versions[0] ?? null,
    standard: run.mode.gamescope && !run.scenes_override && Object.values(clients).every((c) => c.standard !== false),
    env: run.env,
    clients,
  };
}

async function writeSummary(runDir, out) {
  const summary = await buildSummary(runDir);
  await fs.writeFile(path.join(runDir, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`);
  await fs.writeFile(path.join(runDir, 'summary.md'), markdown(summary));
  out.event('summary', { run_dir: runDir, summary }, `summary: ${path.join(runDir, 'summary.md')}`, 'ok');
  return summary;
}

// Copy the curated summary into bench/results/, after asking (or as --save/--no-save say).
async function maybeSave(summary, opts, out) {
  const mode = `${summary.mode.size.w}x${summary.mode.size.h}-${summary.mode.vsync ? 'vsync' : 'uncapped'}`;
  const dest = path.join(ROOT, 'bench/results', `${summary.date}-${machineSlug(summary.env)}-${mode}`);
  let save = opts.save ? true : opts['no-save'] ? false : null;
  if (save === null) {
    if (out.json || !process.stdin.isTTY || !process.stderr.isTTY) {
      out.event('save_skipped', { reason: 'no --save and no terminal to ask', dest: path.relative(ROOT, dest) }, 'not saved (pass --save to keep it)', 'warn');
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

async function cmdRun(opts, out) {
  const size = parseSize(opts.size ?? '1920x1080');
  const place = String(opts.place ?? STYX_PLACE);
  const passes = Number(opts.passes ?? 3);
  if (!Number.isInteger(passes) || passes < 1) throw new Error('--passes must be a positive integer');
  const scenes = opts.scenes ? opts.scenes.split(',').filter(Boolean) : null;
  const useGamescope = !opts['no-gamescope'];
  if (useGamescope && !(await which('gamescope')))
    throw new Error('gamescope not found: install it (sudo pacman -S gamescope) or pass --no-gamescope (non-standard)');
  const refresh = Number(opts.refresh ?? 60);
  const wrap = makeWrap(useGamescope, size, !!opts.vsync, !!opts.window, refresh);
  const names = opts.clients ? opts.clients.split(',').filter(Boolean) : Object.keys(CLIENTS);
  const explicit = !!opts.clients;
  for (const name of names) {
    if (!CLIENTS[name]) throw new Error(`unknown client ${name} (known: ${Object.keys(CLIENTS).join(', ')})`);
  }

  const date = new Date();
  const runDir = path.join(stateDir(), `${timestamp(date)}-compare`);
  await fs.mkdir(runDir, { recursive: true });
  const env = await collect({ root: ROOT });
  out.event('run_start', { run_dir: runDir, env, size, vsync: !!opts.vsync, passes }, `raw output: ${runDir}`);

  const active = [];
  for (const name of names) {
    const adapter = CLIENTS[name];
    const check = await adapter.check({ root: ROOT, opts });
    if (!check.ok) {
      out.event('client_skipped', { client: name, reason: check.reason }, `skipped: ${check.reason}`, explicit ? 'error' : 'warn');
      if (explicit) throw new Error(`${name}: ${check.reason}`);
      continue;
    }
    const notes = [];
    if (!adapter.launchData) notes.push('no launchData: runs the full default suite after the menu countdown');
    // A capped engine only matters when the display could show more than 60 FPS.
    const uncap = await adapter.uncap();
    const capped = !uncap.uncapped && (!opts.vsync || refresh > 60);
    if (capped) notes.push(uncap.note);
    if (opts.cold && !['charon', 'chromium'].includes(name)) notes.push('--cold not applied (caches not safely clearable)');
    const shared = path.join(runDir, name, '_shared');
    await fs.mkdir(shared, { recursive: true });
    if (adapter.prepare) await adapter.prepare({ root: ROOT, out, opts });
    const version = await adapter.version({ root: ROOT, opts });
    out.event('client_ready', { client: name, version, capped, uncap: uncap.how ?? null, notes }, `${version ?? 'version unknown'}${notes.length ? ` (${notes.join('; ')})` : ''}`);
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
        mode: { size, vsync: !!opts.vsync, refresh: opts.vsync ? refresh : UNCAPPED_REFRESH, gamescope: useGamescope, headless: useGamescope && !opts.window, cold: !!opts.cold },
        env,
        clients: active.map(({ name, version, capped, notes }) => ({ name, version, capped, notes })),
      },
      null,
      2,
    )}\n`,
  );

  // Warm-up launches first, then the measured passes in rounds, rotating which client goes
  // first, so slow drift (thermals, server load, time of day) is spread over every client.
  const rounds = [];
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
        wrap,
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
  if (Object.values(summary.clients).every((c) => c.passes_ok === 0)) throw new Error('no pass completed; see pass_failed above');
  await maybeSave(summary, opts, out);
}

async function cmdReport(opts, out) {
  const runDir = opts._[1];
  if (!runDir) throw new Error('usage: bench-harness.mjs report RUN_DIR');
  const summary = await writeSummary(path.resolve(runDir), out);
  if (!out.json) process.stdout.write(`${markdown(summary)}\n`);
  await maybeSave(summary, opts, out);
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (e) {
    process.stderr.write(`${e.message}\n`);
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
    else if (cmd === 'env') {
      const env = await collect({ root: ROOT });
      if (out.json) out.event('env', { env, slug: machineSlug(env) });
      else process.stdout.write(`${JSON.stringify({ ...env, slug: machineSlug(env) }, null, 2)}\n`);
    } else throw new Error(`unknown command ${cmd}`);
  } catch (e) {
    out.event('error', { message: e.message }, e.message, 'error');
    process.exit(1);
  }
}

main();
