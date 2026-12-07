// Shared helpers for the Styx cross-client harness: STYX line parsing, log tailing, process
// control and output (human or JSON lines).
import { spawn, execFile } from 'node:child_process';
import { promises as fs, openSync, closeSync } from 'node:fs';
import path from 'node:path';
import { promisify } from 'node:util';

export const execFileP = promisify(execFile);
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// `… STYX {json}` anywhere in a line (each client adds its own prefix) → the event, or null.
export function parseStyx(line) {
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
export async function tryRun(cmd, args = [], opts = {}) {
  try {
    const { stdout } = await execFileP(cmd, args, { timeout: 15000, maxBuffer: 16 << 20, ...opts });
    return stdout.trim();
  } catch {
    return null;
  }
}

export async function which(cmd) {
  return tryRun('sh', ['-c', `command -v -- "$1"`, 'sh', cmd]);
}

export async function exists(p) {
  try {
    await fs.access(p);
    return true;
  } catch {
    return false;
  }
}

// Follow a growing text file from `offset` and call `onLine` for every complete line. `resolve`
// returns the path to follow (or null while it doesn't exist yet), so a client that creates a
// new log file per launch can be followed once it appears. Returns a stop function.
export function tailFile(resolve, onLine, { intervalMs = 250 } = {}) {
  let stopped = false;
  let file = null;
  let offset = 0;
  let rest = '';
  const loop = async () => {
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
            rest = lines.pop();
            for (const l of lines) onLine(l);
          }
        }
      } catch {
        // The file may be mid-rotation; try again next tick.
      }
      await sleep(intervalMs);
    }
  };
  loop();
  return () => {
    stopped = true;
    if (rest) onLine(rest);
  };
}

// Start a detached process group with stdout and stderr appended to `logPath`.
export function startProcess(cmd, args, { logPath, env, cwd } = {}) {
  const fd = openSync(logPath, 'a');
  const child = spawn(cmd, args, {
    detached: true,
    stdio: ['ignore', fd, fd],
    env: { ...process.env, ...env },
    cwd,
  });
  closeSync(fd);
  let exited = false;
  const exitedP = new Promise((r) =>
    child.on('exit', (code, signal) => {
      exited = true;
      r({ code, signal });
    }),
  );
  child.on('error', () => {
    exited = true;
  });
  return {
    child,
    exited: () => exited,
    wait: () => exitedP,
    // SIGTERM the whole group, then SIGKILL after `graceMs`.
    async kill(graceMs = 5000) {
      if (exited) return;
      try {
        process.kill(-child.pid, 'SIGTERM');
      } catch {}
      const done = await Promise.race([exitedP, sleep(graceMs).then(() => null)]);
      if (!done) {
        try {
          process.kill(-child.pid, 'SIGKILL');
        } catch {}
        await Promise.race([exitedP, sleep(2000)]);
      }
    },
  };
}

export function median(values) {
  const v = values.filter((x) => typeof x === 'number' && Number.isFinite(x)).sort((a, b) => a - b);
  if (v.length === 0) return null;
  const m = v.length >> 1;
  return v.length % 2 ? v[m] : (v[m - 1] + v[m]) / 2;
}

export function geomean(values) {
  const v = values.filter((x) => typeof x === 'number' && x > 0);
  if (v.length === 0) return null;
  return Math.exp(v.reduce((s, x) => s + Math.log(x), 0) / v.length);
}

export const round = (v, digits = 2) =>
  typeof v === 'number' && Number.isFinite(v) ? Math.round(v * 10 ** digits) / 10 ** digits : null;

export function stateDir() {
  return path.join(process.env.XDG_STATE_HOME || path.join(process.env.HOME, '.local/state'), 'charon/bench');
}

export function cacheDir() {
  return path.join(process.env.XDG_CACHE_HOME || path.join(process.env.HOME, '.cache'), 'charon');
}

export function timestamp(d = new Date()) {
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
}

// Progress output. With `json`, one JSON object per line on stdout and nothing else; without,
// readable lines on stderr (coloured on a terminal), keeping stdout for final paths.
export function makeOutput(json) {
  const color = !json && process.stderr.isTTY && !process.env.NO_COLOR;
  const c = (code, s) => (color ? `\x1b[${code}m${s}\x1b[0m` : s);
  const levels = { info: '36', ok: '32', warn: '33', error: '31' };
  return {
    json,
    event(event, fields = {}, message = null, level = 'info') {
      if (json) {
        process.stdout.write(`${JSON.stringify({ event, t: new Date().toISOString(), ...fields })}\n`);
        return;
      }
      if (message === null) return;
      const tag = fields.client ? `[${fields.client}${fields.pass !== undefined ? ` ${fields.pass}` : ''}] ` : '';
      process.stderr.write(`${c(levels[level] ?? '0', '›')} ${c('2', tag)}${message}\n`);
    },
  };
}

// Every regular file under `dir` (recursively, up to `depth`) modified at or after `sinceMs`
// whose name matches `pattern`.
export async function recentFiles(dir, sinceMs, pattern = /\.log$/, depth = 4) {
  const found = [];
  const walk = async (d, left) => {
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
        // Created since then, where the filesystem records it: a log an earlier, still-closing
        // instance keeps writing to would otherwise be picked up too.
        const born = st?.birthtimeMs > 0 ? st.birthtimeMs : st?.mtimeMs;
        if (st && born >= sinceMs) found.push(p);
      }
    }
  };
  await walk(dir, depth);
  return found;
}

// Follow every file `list()` returns (rescanned every `rescanMs`), for clients whose log file
// isn't known in advance. `onFile` is called once for each new file. Returns a stop function.
export function tailFiles(list, onLine, { rescanMs = 2000, onFile = () => {} } = {}) {
  const tails = new Map();
  let stopped = false;
  const loop = async () => {
    while (!stopped) {
      for (const p of await list().catch(() => [])) {
        if (!tails.has(p) && !stopped) {
          onFile(p);
          tails.set(p, tailFile(async () => p, onLine));
        }
      }
      await sleep(rescanMs);
    }
  };
  loop();
  return () => {
    stopped = true;
    for (const stop of tails.values()) stop();
    return [...tails.keys()];
  };
}
