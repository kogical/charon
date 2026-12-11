// Shared helpers for the Styx cross-client harness: STYX line parsing, log tailing, process
// control and output (human or JSON lines).
import { execFile, spawn, type ChildProcess, type ExecFileOptions } from 'node:child_process';
import { closeSync, promises as fs, openSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';

export const execFileP = promisify(execFile);
export const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

/** One `STYX {json}` event. Fields beyond `event` depend on the event. */
export type StyxEvent = { event: string } & Record<string, any>;

// `… STYX {json}` anywhere in a line (each client adds its own prefix) → the event, or null.
export function parseStyx(line: string): StyxEvent | null {
  const i = line.indexOf('STYX {');
  if (i < 0) return null;
  const end = line.lastIndexOf('}');
  if (end < i) return null;
  try {
    const ev = JSON.parse(line.slice(i + 5, end + 1));
    return ev && typeof ev.event === 'string' ? ev : null;
  } catch {
    return null;
  }
}

// Run `cmd args` and return trimmed stdout, or null if it fails or is missing.
export async function tryRun(cmd: string, args: string[] = [], opts: ExecFileOptions = {}): Promise<string | null> {
  try {
    const { stdout } = await execFileP(cmd, args, { timeout: 15000, maxBuffer: 16 << 20, ...opts, encoding: 'utf8' });
    return stdout.trim();
  } catch {
    return null;
  }
}

export async function which(cmd: string): Promise<string | null> {
  return Bun.which(cmd);
}

export async function exists(p: string): Promise<boolean> {
  try {
    await fs.access(p);
    return true;
  } catch {
    return false;
  }
}

export type StopFn = () => void;

// Follow a growing text file from `offset` and call `onLine` for every complete line. `resolve`
// returns the path to follow (or null while it doesn't exist yet), so a client that creates a
// new log file per launch can be followed once it appears. Returns a stop function.
export function tailFile(
  resolve: () => Promise<string | null>,
  onLine: (line: string) => void,
  { intervalMs = 250 } = {},
): StopFn {
  let stopped = false;
  let file: string | null = null;
  let offset = 0;
  let rest = '';
  const loop = async () => {
    // oxlint-disable-next-line no-unmodified-loop-condition -- the returned stop function sets it
    while (!stopped) {
      try {
        if (!file) {
          file = await resolve();
          offset = 0;
        }
        if (file) {
          const st = await fs.stat(file);
          if (st.size < offset) offset = 0; // truncated or replaced
          if (st.size > offset) {
            const fh = await fs.open(file, 'r');
            const buf = Buffer.alloc(st.size - offset);
            await fh.read(buf, 0, buf.length, offset);
            await fh.close();
            offset = st.size;
            const text = rest + buf.toString('utf8');
            const lines = text.split(/\r?\n/);
            rest = lines.pop() ?? '';
            for (const l of lines) onLine(l);
          }
        }
      } catch {
        // The file may be mid-rotation; try again next tick.
      }
      await sleep(intervalMs);
    }
  };
  void loop();
  return () => {
    stopped = true;
    if (rest) onLine(rest);
  };
}

export interface Proc {
  child: ChildProcess;
  exited: () => boolean;
  wait: () => Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
  kill: (graceMs?: number) => Promise<void>;
}

// Start a detached process group with stdout and stderr appended to `logPath`.
export function startProcess(
  cmd: string,
  args: string[],
  { logPath, env, cwd }: { logPath: string; env?: Record<string, string>; cwd?: string },
): Proc {
  const fd = openSync(logPath, 'a');
  const child = spawn(cmd, args, {
    detached: true,
    stdio: ['ignore', fd, fd],
    env: { ...process.env, ...env },
    cwd,
  });
  closeSync(fd);
  let exited = false;
  const exitedP = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((r) =>
    child.on('exit', (code, signal) => {
      exited = true;
      r({ code, signal });
    }),
  );
  child.on('error', () => {
    exited = true;
  });
  const signalGroup = (sig: NodeJS.Signals) => {
    try {
      if (child.pid) process.kill(-child.pid, sig);
    } catch {}
  };
  return {
    child,
    exited: () => exited,
    wait: () => exitedP,
    // SIGTERM the whole group, then SIGKILL after `graceMs`.
    async kill(graceMs = 5000) {
      if (exited) return;
      signalGroup('SIGTERM');
      const done = await Promise.race([exitedP, sleep(graceMs).then(() => null)]);
      if (!done) {
        signalGroup('SIGKILL');
        await Promise.race([exitedP, sleep(2000)]);
      }
    },
  };
}

const finite = (x: unknown): x is number => typeof x === 'number' && Number.isFinite(x);

export function median(values: readonly unknown[]): number | null {
  const v = values.filter(finite).toSorted((a, b) => a - b);
  if (v.length === 0) return null;
  const m = v.length >> 1;
  return v.length % 2 ? v[m]! : (v[m - 1]! + v[m]!) / 2;
}

export function geomean(values: readonly unknown[]): number | null {
  const v = values.filter((x): x is number => typeof x === 'number' && x > 0);
  if (v.length === 0) return null;
  return Math.exp(v.reduce((s, x) => s + Math.log(x), 0) / v.length);
}

export const round = (v: unknown, digits = 2): number | null =>
  finite(v) ? Math.round(v * 10 ** digits) / 10 ** digits : null;

// Per-user state and cache roots: the XDG directories, or %LOCALAPPDATA% on Windows.
function userDir(xdg: string | undefined, fallback: string): string {
  if (process.platform === 'win32') return process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData/Local');
  return xdg || path.join(os.homedir(), fallback);
}

export function stateDir(): string {
  return path.join(userDir(process.env.XDG_STATE_HOME, '.local/state'), 'charon/bench');
}

export function cacheDir(): string {
  return path.join(userDir(process.env.XDG_CACHE_HOME, '.cache'), 'charon');
}

export function timestamp(d = new Date()): string {
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
}

export type Level = 'info' | 'ok' | 'warn' | 'error';

export interface Output {
  json: boolean;
  event(event: string, fields?: Record<string, any>, message?: string | null, level?: Level): void;
}

// Progress output. With `json`, one JSON object per line on stdout and nothing else; without,
// readable lines on stderr (coloured on a terminal), keeping stdout for final paths.
export function makeOutput(json: boolean): Output {
  const color = !json && process.stderr.isTTY && !process.env.NO_COLOR;
  const c = (code: string, s: string) => (color ? `\x1b[${code}m${s}\x1b[0m` : s);
  const levels: Record<Level, string> = { info: '36', ok: '32', warn: '33', error: '31' };
  return {
    json,
    event(event, fields = {}, message = null, level = 'info') {
      if (json) {
        process.stdout.write(`${JSON.stringify({ event, t: new Date().toISOString(), ...fields })}\n`);
        return;
      }
      if (message === null) return;
      const tag = fields.client ? `[${fields.client}${fields.pass !== undefined ? ` ${fields.pass}` : ''}] ` : '';
      process.stderr.write(`${c(levels[level], '›')} ${c('2', tag)}${message}\n`);
    },
  };
}

// Every regular file under `dir` (recursively, up to `depth`) modified at or after `sinceMs`
// whose name matches `pattern`.
export async function recentFiles(dir: string, sinceMs: number, pattern = /\.log$/, depth = 4): Promise<string[]> {
  const found: string[] = [];
  const walk = async (d: string, left: number) => {
    let entries;
    try {
      entries = await fs.readdir(d, { withFileTypes: true });
    } catch {
      return;
    }
    for (const e of entries) {
      const p = path.join(d, e.name);
      if (e.isDirectory() && left > 0) await walk(p, left - 1);
      else if (e.isFile() && pattern.test(e.name)) {
        const st = await fs.stat(p).catch(() => null);
        if (!st) continue;
        // Created since then, where the filesystem records it: a log an earlier, still-closing
        // instance keeps writing to would otherwise be picked up too.
        const born = st.birthtimeMs > 0 ? st.birthtimeMs : st.mtimeMs;
        if (born >= sinceMs) found.push(p);
      }
    }
  };
  await walk(dir, depth);
  return found;
}

// Follow every file `list()` returns (rescanned every `rescanMs`), for clients whose log file
// isn't known in advance. `onFile` is called once for each new file. Returns a stop function.
export function tailFiles(
  list: () => Promise<string[]>,
  onLine: (line: string) => void,
  { rescanMs = 2000, onFile = (_p: string): void => {} } = {},
): () => string[] {
  const tails = new Map<string, StopFn>();
  let stopped = false;
  const loop = async () => {
    // oxlint-disable-next-line no-unmodified-loop-condition -- the returned stop function sets it
    while (!stopped) {
      for (const p of await list().catch((): string[] => [])) {
        if (!tails.has(p) && !stopped) {
          onFile(p);
          tails.set(
            p,
            tailFile(async () => p, onLine),
          );
        }
      }
      await sleep(rescanMs);
    }
  };
  void loop();
  return () => {
    stopped = true;
    for (const stop of tails.values()) stop();
    return [...tails.keys()];
  };
}

// The repo's cookie file: this checkout's, else the main checkout's (`.secrets/` is gitignored, so
// a linked git worktree doesn't have one). Only the path is passed around, never the value.
export async function cookiePath(root: string): Promise<string> {
  const rel = '.secrets/roblosecurity';
  const candidates = [path.join(root, rel)];
  const common = await tryRun('git', ['-C', root, 'rev-parse', '--path-format=absolute', '--git-common-dir']);
  if (common) candidates.push(path.join(path.dirname(common), rel));
  for (const p of candidates) if (await exists(p)) return p;
  throw new Error(`${rel} is missing (run \`just secret-set\`)`);
}

/** Parsed command-line options: positional arguments in `_`, flags by name. */
export type Opts = { _: string[]; [flag: string]: string | string[] | boolean | undefined };

/** A flag's string value (the last one, if it was repeated). */
export function optStr(opts: Opts, k: string): string | undefined {
  const v = opts[k];
  if (Array.isArray(v)) return v.at(-1);
  return typeof v === 'string' ? v : undefined;
}

/** Every value of a repeatable flag. */
export function optList(opts: Opts, k: string): string[] {
  const v = opts[k];
  if (Array.isArray(v)) return v;
  return typeof v === 'string' ? [v] : [];
}

export const errorMessage = (e: unknown): string => (e instanceof Error ? e.message : String(e));
