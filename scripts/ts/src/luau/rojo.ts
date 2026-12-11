#!/usr/bin/env bun
// Supervised `rojo serve` of the Styx place (bench/) inside a tmux session, built to be driven by
// AI agents. Run through `just bench-rojo <command>`.
//
//   rojo.ts start      Start rojo serve in tmux (auto-restarts on crash)
//   rojo.ts stop       Stop the session
//   rojo.ts restart    Stop + start (clears a crash-loop "failed" state)
//   rojo.ts status     One-line health report (exit codes below)
//   rojo.ts watch      Block until rojo becomes unhealthy or crashes, then exit non-zero.
//                      Agents: run this as a BACKGROUND command; its exit is your alert.
//   rojo.ts logs [N]   Last N lines of rojo output (default 40)
//   rojo.ts events [N] Last N supervisor events (starts, crashes, restarts)
//   rojo.ts attach     Attach to the tmux session (humans)
//
// status / watch exit codes:
//   0 healthy   1 not running   2 running but HTTP API not responding   3 crash loop, supervisor gave up
//   4 (watch only) rojo crashed and auto-restarted: Studio must reconnect
//
// After any restart, the Studio Rojo plugin must be reconnected by a human (click Connect).
// Needs tmux, so Linux or macOS.
import { appendFile, mkdir, readdir, readlink, rm } from 'node:fs/promises';
import path from 'node:path';
import { die, need, ROOT, usage } from '../lib/cli.ts';

const PROJECT_DIR = path.join(ROOT, 'bench');
const SESSION = process.env.ROJO_TMUX_SESSION || 'charon-styx-rojo';
const STATE = path.join(ROOT, '.cache/rojo');
const LOG = path.join(STATE, 'serve.log');
const EVENTS = path.join(STATE, 'events.log');
const STOP_FLAG = path.join(STATE, 'stop');
const FAILED_FLAG = path.join(STATE, 'failed');
const PROJECT = 'default.project.json';

export const MAX_CRASHES = 5; // crashes allowed within CRASH_WINDOW_S before giving up
export const CRASH_WINDOW_S = 60;
const WATCH_INTERVAL_MS = 3000; // between health polls in `watch`
const UNHEALTHY_GRACE = 3; // consecutive failed polls before `watch` alerts

// What the supervisor does after a crash at `now` (seconds), given earlier crash times: the
// crashes still inside the window, and either the backoff before restarting or `give_up`.
export function afterCrash(
  crashes: number[],
  now: number,
): { crashes: number[]; action: 'give_up' } | { crashes: number[]; action: 'restart'; delayS: number } {
  const recent = [...crashes, now].filter((c) => now - c < CRASH_WINDOW_S);
  if (recent.length >= MAX_CRASHES) return { crashes: recent, action: 'give_up' };
  return { crashes: recent, action: 'restart', delayS: 2 ** (recent.length - 1) };
}

const now = () => {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
};
const logEvent = (msg: string) => appendFile(EVENTS, `[${now()}] ${msg}\n`);
const exists = (p: string) => Bun.file(p).exists();
const tail = async (file: string, n: number) => {
  const f = Bun.file(file);
  if (!(await f.exists())) return null;
  return (await f.text()).trimEnd().split('\n').slice(-n).join('\n');
};

async function port(): Promise<string> {
  if (process.env.ROJO_PORT) return process.env.ROJO_PORT;
  const project = await Bun.file(path.join(PROJECT_DIR, PROJECT))
    .json()
    .catch(() => ({}));
  return String((project as { servePort?: number }).servePort ?? 34872);
}

const tmux = (...args: string[]) => Bun.spawnSync(['tmux', ...args], { stdout: 'ignore', stderr: 'ignore' });
const sessionAlive = () => tmux('has-session', '-t', `=${SESSION}`).exitCode === 0;

async function apiOk(): Promise<boolean> {
  try {
    const res = await fetch(`http://localhost:${await port()}/api/rojo`, { signal: AbortSignal.timeout(2000) });
    return res.ok;
  } catch {
    return false;
  }
}

// PIDs of `rojo serve` processes whose working directory is this project. Reads /proc, so on
// systems without it no stray server is ever found.
async function projectRojoPids(): Promise<number[]> {
  const pids: number[] = [];
  for (const entry of await readdir('/proc').catch((): string[] => [])) {
    if (!/^\d+$/.test(entry)) continue;
    const cmdline = await Bun.file(`/proc/${entry}/cmdline`)
      .text()
      .catch(() => '');
    const argv = cmdline.split('\0');
    if (!path.basename(argv[0] ?? '').startsWith('rojo') || argv[1] !== 'serve') continue;
    if ((await readlink(`/proc/${entry}/cwd`).catch(() => '')) === PROJECT_DIR) pids.push(Number(entry));
  }
  return pids;
}

async function restartCount(): Promise<number> {
  return ((await tail(EVENTS, Number.MAX_SAFE_INTEGER)) ?? '').split('\n').filter((l) => l.includes('restarting'))
    .length;
}

// Runs inside tmux. Loops rojo serve, restarting on crash with backoff.
async function supervise(): Promise<void> {
  await rm(STOP_FLAG, { force: true });
  await rm(FAILED_FLAG, { force: true });
  let crashes: number[] = [];
  await logEvent(`supervisor started (port ${await port()})`);
  for (;;) {
    await logEvent('rojo serve starting');
    await appendFile(LOG, `===== [${now()}] rojo serve starting =====\n`);
    const log = Bun.file(LOG).writer();
    const proc = Bun.spawn(['rojo', 'serve', PROJECT, '--port', await port()], {
      cwd: PROJECT_DIR,
      stdout: 'pipe',
      stderr: 'pipe',
    });
    const pump = async (s: ReadableStream<Uint8Array>) => {
      for await (const chunk of s) {
        process.stdout.write(chunk);
        log.write(chunk);
      }
    };
    await Promise.all([pump(proc.stdout), pump(proc.stderr)]);
    const code = await proc.exited;
    await log.end();

    if (await exists(STOP_FLAG)) {
      await logEvent(`rojo serve stopped by request (exit ${code})`);
      return;
    }
    const lastError = ((await tail(LOG, Number.MAX_SAFE_INTEGER)) ?? '')
      .split('\n')
      .filter((l) => /panic|error/i.test(l))
      .at(-1);
    await logEvent(`CRASH: rojo serve exited with code ${code}${lastError ? ` — ${lastError}` : ''}`);
    const next = afterCrash(crashes, Date.now() / 1000);
    crashes = next.crashes;
    if (next.action === 'give_up') {
      await logEvent(
        `FAILED: ${MAX_CRASHES} crashes within ${CRASH_WINDOW_S}s; giving up. Fix the cause, then just bench-rojo restart`,
      );
      await Bun.write(FAILED_FLAG, '');
      console.log(`Supervisor gave up after repeated crashes. See ${EVENTS}`);
      // Keep the pane open so the output stays inspectable via attach.
      return new Promise<void>(() => {});
    }
    await logEvent(`restarting in ${next.delayS}s (crash ${crashes.length}/${MAX_CRASHES} in window)`);
    await Bun.sleep(next.delayS * 1000);
  }
}

async function logs(n = 40) {
  console.log((await tail(LOG, n)) ?? '(no log yet)');
}

async function start(takeover: boolean): Promise<number> {
  need(['tmux']);
  need(['rojo'], 'run `rokit install`');
  if (sessionAlive()) {
    console.log(`Already running in tmux session '${SESSION}'.`);
    await status();
    return 0;
  }
  const stray = await projectRojoPids();
  if (stray.length) {
    if (!takeover) {
      console.log(`An unmanaged 'rojo serve' for this project is already running (pid: ${stray.join(' ')}).`);
      console.log('Re-run with: just bench-rojo start --takeover');
      return 1;
    }
    console.log(`Stopping unmanaged rojo serve for this project: ${stray.join(' ')}`);
    for (const pid of stray) {
      try {
        process.kill(pid);
      } catch {}
    }
    await Bun.sleep(1000);
  }
  const self = [process.execPath, import.meta.path, '_supervise'].map((a) => `'${a}'`).join(' ');
  // A new tmux session gets the tmux server's environment, so pass the port override along.
  const env = process.env.ROJO_PORT ? ['-e', `ROJO_PORT=${process.env.ROJO_PORT}`] : [];
  tmux('new-session', '-d', '-s', SESSION, '-c', PROJECT_DIR, ...env, self);
  for (let i = 0; i < 20; i++) {
    if (await apiOk()) {
      console.log(`rojo serve is up on port ${await port()} (tmux session '${SESSION}').`);
      console.log('In Studio: Rojo plugin -> Connect.');
      return 0;
    }
    await Bun.sleep(500);
  }
  console.log(`Started tmux session '${SESSION}' but the Rojo API isn't responding yet.`);
  await logs(20);
  return 2;
}

async function stop() {
  if (!sessionAlive()) {
    console.log('Not running.');
    return;
  }
  await Bun.write(STOP_FLAG, '');
  tmux('send-keys', '-t', `=${SESSION}`, 'C-c');
  await Bun.sleep(1000);
  tmux('kill-session', '-t', `=${SESSION}`);
  await logEvent('session stopped');
  console.log('Stopped.');
}

// Prints one line (plus recent events on a problem); returns the exit code documented above.
async function status(quiet = false): Promise<number> {
  const say = (s: string | null) => {
    if (!quiet && s) console.log(s);
  };
  if (await exists(FAILED_FLAG)) {
    say('FAILED: crash loop, supervisor gave up. Last events:');
    say(await tail(EVENTS, 5));
    say('Fix the cause (just bench-rojo logs), then just bench-rojo restart');
    return 3;
  }
  if (!sessionAlive()) {
    if ((await projectRojoPids()).length)
      say('NOT MANAGED: rojo serve is running outside tmux. Use: just bench-rojo start --takeover');
    else say('NOT RUNNING: start with just bench-rojo start');
    return 1;
  }
  if (await apiOk()) {
    say(
      `HEALTHY: rojo serve on port ${await port()}, tmux session '${SESSION}', ${await restartCount()} auto-restart(s) logged.`,
    );
    return 0;
  }
  say(`UNHEALTHY: session up but Rojo API on port ${await port()} not responding (may be restarting). Last events:`);
  say(await tail(EVENTS, 3));
  return 2;
}

// Blocks while healthy. Exits with the status code on the first problem (or 4 if a
// crash + auto-restart happened, since Studio must reconnect).
async function watch(): Promise<number> {
  const events = async () => ((await tail(EVENTS, Number.MAX_SAFE_INTEGER)) ?? '').split('\n').filter(Boolean);
  const baseline = (await events()).length;
  const initial = await status(true);
  if (initial !== 0) return status();
  console.log(`Watching rojo serve (poll every ${WATCH_INTERVAL_MS / 1000}s)...`);
  let bad = 0;
  for (;;) {
    await Bun.sleep(WATCH_INTERVAL_MS);
    const fresh = (await events()).slice(baseline);
    if (fresh.some((l) => l.includes('CRASH'))) {
      // Give the supervisor a moment to come back up before reporting.
      await Bun.sleep(4000);
      console.log('ALERT: rojo serve crashed. New events:');
      console.log((await events()).slice(baseline).join('\n'));
      const code = await status();
      if (code === 0) {
        console.log('It auto-restarted. Ask the human to reconnect the Rojo plugin in Studio.');
        return 4;
      }
      return code;
    }
    const code = await status(true);
    if (code === 0) {
      bad = 0;
      continue;
    }
    bad += 1;
    if (code !== 2 || bad >= UNHEALTHY_GRACE) {
      console.log('ALERT:');
      return status();
    }
  }
}

if (import.meta.main) {
  const [cmd = 'status', arg] = process.argv.slice(2);
  if (process.platform === 'win32') die('bench-rojo needs tmux (Linux or macOS)');
  await mkdir(STATE, { recursive: true });
  switch (cmd) {
    case 'start':
      process.exit(await start(arg === '--takeover'));
    case 'stop':
      await stop();
      break;
    case 'restart':
      await stop();
      await rm(FAILED_FLAG, { force: true });
      await logEvent('manual restart requested');
      process.exit(await start(arg === '--takeover'));
    case 'status':
      process.exit(await status());
    case 'watch':
      process.exit(await watch());
    case 'logs':
      await logs(Number(arg ?? 40));
      break;
    case 'events':
      console.log((await tail(EVENTS, Number(arg ?? 20))) ?? '(no events yet)');
      break;
    case 'attach':
      process.exit(
        Bun.spawnSync(['tmux', 'attach', '-t', `=${SESSION}`], { stdio: ['inherit', 'inherit', 'inherit'] }).exitCode,
      );
    case '_supervise':
      await supervise();
      break;
    case '-h':
    case '--help':
    case 'help':
      usage(import.meta.path, 0);
    default:
      console.log(`Unknown command: ${cmd} (try: help)`);
      process.exit(64);
  }
}
