// Client adapters for the Styx cross-client harness. Each one knows how to check that its
// client is installed, launch one pass into the Styx place (with launchData where the client
// can pass it), stream the `STYX {json}` events it logs, and shut it down.
//
// launch(ctx, onStyx) gets:
//   ctx.root        repo root
//   ctx.place       place ID
//   ctx.launchData  launchData JSON string (ignored by clients that can't pass it)
//   ctx.size        { w, h }
//   ctx.vsync       true for a vsync run, false for uncapped
//   ctx.passDir     directory for this pass's raw files (client.log etc.)
//   ctx.shared      per-client directory shared by every pass of the run
//   ctx.cold        start from empty caches where the client allows it
//   ctx.wrap        (cmd, args) => [cmd, args] wrapping the command in gamescope (or not)
//   ctx.opts        parsed command-line options
// and returns { stop: async () => void }.
import { promises as fs } from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { cacheDir, exists, parseStyx, recentFiles, sleep, startProcess, tailFile, tailFiles, tryRun, which } from './util.mjs';

const COOKIE_REL = '.secrets/roblosecurity';

// The cookie file: this checkout's, else the main checkout's (`.secrets/` is gitignored, so a
// linked git worktree doesn't have one). Only the path is passed around, never the value.
async function cookiePath(root) {
  const candidates = [path.join(root, COOKIE_REL)];
  const common = await tryRun('git', ['-C', root, 'rev-parse', '--path-format=absolute', '--git-common-dir']);
  if (common) candidates.push(path.join(path.dirname(common), COOKIE_REL));
  for (const p of candidates) if (await exists(p)) return p;
  throw new Error(`${COOKIE_REL} is missing (run \`just secret-set\`)`);
}

async function flatpakInstalled(appId) {
  return (await tryRun('flatpak', ['info', appId])) !== null;
}

async function flatpakVersion(appId) {
  const info = await tryRun('flatpak', ['info', appId]);
  return info?.match(/^\s*Version:\s*(.+)$/m)?.[1]?.trim() ?? null;
}

// Every line of the process's own output, scraped for STYX events.
function tailOwnLog(logPath, onStyx) {
  return tailFile(
    async () => logPath,
    (line) => {
      const ev = parseStyx(line);
      if (ev) onStyx(ev);
    },
  );
}

// --- charon ---------------------------------------------------------------------------------

// A cache sharing the compiled module and client files with `base` but with no CDN assets and
// no OPFS, like `bench.sh coldstart`.
async function coldCache(base, dir) {
  await fs.mkdir(path.join(dir, 'webclient'), { recursive: true });
  if (await exists(path.join(base, 'compiled'))) await fs.symlink(path.join(base, 'compiled'), path.join(dir, 'compiled'));
  if (await exists(path.join(base, 'ixp-settings.json')))
    await fs.copyFile(path.join(base, 'ixp-settings.json'), path.join(dir, 'ixp-settings.json'));
  for (const v of await fs.readdir(path.join(base, 'webclient')).catch(() => [])) {
    const src = path.join(base, 'webclient', v);
    if (!(await fs.stat(src)).isDirectory()) continue;
    await fs.mkdir(path.join(dir, 'webclient', v), { recursive: true });
    for (const f of await fs.readdir(src)) {
      if (f !== 'assets') await fs.symlink(path.join(src, f), path.join(dir, 'webclient', v, f));
    }
  }
}

const charon = {
  name: 'charon',
  launchData: true,
  bin: (root) => path.join(root, 'target/profiling/charon-player'),
  async check({ root }) {
    if (!(await which('cargo'))) return { ok: false, reason: 'cargo not found' };
    return { ok: true };
  },
  async prepare({ root, out }) {
    out.event('build', { client: 'charon' }, 'building charon-player (profiling profile)…');
    const { spawnSync } = await import('node:child_process');
    const r = spawnSync('cargo', ['build', '--profile', 'profiling', '-p', 'charon-player'], {
      cwd: root,
      stdio: ['ignore', 'ignore', out.json ? 'ignore' : 'inherit'],
    });
    if (r.status !== 0) throw new Error('cargo build failed');
  },
  async version({ root }) {
    return tryRun('git', ['-C', root, 'describe', '--always', '--dirty', '--abbrev=12']);
  },
  async launch(ctx, onStyx) {
    const base = process.env.CHARON_BENCH_CACHE || path.join(ctx.root, '.cache');
    let cache = base;
    if (ctx.cold) {
      cache = path.join(ctx.passDir, 'cold-cache');
      await coldCache(base, cache);
    }
    const timeline = path.join(ctx.passDir, 'timeline.jsonl');
    const args = [
      'run', '--window', '--cache', cache, '--cookie-file', await cookiePath(ctx.root),
      '--place', String(ctx.place), '--launch-data', ctx.launchData,
      '--window-size', `${ctx.size.w}x${ctx.size.h}`,
      '--present-mode', ctx.vsync ? 'vsync' : 'immediate',
      '--mute', '--timeline', timeline,
    ];
    const [cmd, argv] = ctx.wrap(this.bin(ctx.root), args);
    const proc = startProcess(cmd, argv, { logPath: path.join(ctx.passDir, 'client.log'), cwd: ctx.root });
    const stopTail = tailFile(
      async () => ((await exists(timeline)) ? timeline : null),
      (line) => {
        try {
          const ev = JSON.parse(line);
          if (ev.event !== 'styx' || !ev.data) return;
          // charon keeps a line it couldn't decode (a truncated one) as a string.
          if (typeof ev.data === 'string') {
            const parsed = parseStyx(`STYX ${ev.data}`);
            if (parsed) onStyx(parsed);
          } else onStyx(ev.data);
        } catch {}
      },
    );
    return {
      proc,
      async stop() {
        await proc.kill();
        stopTail();
        if (ctx.cold) await fs.rm(cache, { recursive: true, force: true });
      },
    };
  },
};

// --- Chromium (CDP) -------------------------------------------------------------------------

// A minimal CDP client over the browser websocket, with flattened sessions.
async function cdpConnect(wsUrl) {
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = () => reject(new Error('CDP websocket failed'));
  });
  let id = 0;
  const pending = new Map();
  const listeners = [];
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id && pending.has(m.id)) {
      const { resolve, reject } = pending.get(m.id);
      pending.delete(m.id);
      if (m.error) reject(new Error(`${m.error.message}`));
      else resolve(m.result);
    } else if (m.method) for (const l of listeners) l(m);
  };
  return {
    send(method, params = {}, sessionId) {
      const i = ++id;
      ws.send(JSON.stringify({ id: i, method, params, ...(sessionId ? { sessionId } : {}) }));
      return new Promise((resolve, reject) => pending.set(i, { resolve, reject }));
    },
    on(fn) {
      listeners.push(fn);
    },
    close() {
      try {
        ws.close();
      } catch {}
    },
  };
}

async function chromiumBinary(opts) {
  if (opts['chromium-bin']) return { cmd: opts['chromium-bin'], prefix: [], kind: 'native' };
  if (process.env.CHROMIUM_BIN) return { cmd: process.env.CHROMIUM_BIN, prefix: [], kind: 'native' };
  for (const b of ['chromium', 'chromium-browser', 'google-chrome-stable', 'google-chrome']) {
    const p = await which(b);
    if (p) return { cmd: p, prefix: [], kind: 'native' };
  }
  if (await flatpakInstalled('org.chromium.Chromium'))
    return { cmd: 'flatpak', prefix: ['run'], appId: 'org.chromium.Chromium', kind: 'flatpak' };
  return null;
}

const chromium = {
  name: 'chromium',
  launchData: true,
  async check({ opts }) {
    const b = await chromiumBinary(opts);
    return b ? { ok: true, info: b.appId ?? b.cmd } : { ok: false, reason: 'no Chromium-based browser found (--chromium-bin PATH)' };
  },
  async version({ opts }) {
    const b = await chromiumBinary(opts);
    if (!b) return null;
    if (b.kind === 'flatpak') return flatpakVersion(b.appId);
    return tryRun(b.cmd, ['--version']);
  },
  async launch(ctx, onStyx) {
    const b = await chromiumBinary(ctx.opts);
    // One throwaway profile per run (so the warm-up pass warms its caches), or per pass with
    // --cold. Never the user's own profile.
    const profile = ctx.cold ? path.join(ctx.passDir, 'profile') : path.join(ctx.shared, 'profile');
    await fs.mkdir(profile, { recursive: true });
    const port = 9300 + Math.floor(Math.random() * 500);
    const flags = [
      `--remote-debugging-port=${port}`,
      `--user-data-dir=${profile}`,
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-session-crashed-bubble',
      '--kiosk',
      `--window-size=${ctx.size.w},${ctx.size.h}`,
      '--window-position=0,0',
      '--mute-audio',
      '--enable-unsafe-webgpu',
      '--enable-features=Vulkan',
      ...(ctx.vsync ? [] : ['--disable-frame-rate-limit', '--disable-gpu-vsync']),
      ...[].concat(ctx.opts['chromium-flag'] ?? []),
      'about:blank',
    ];
    const pre = b.kind === 'flatpak' ? [...b.prefix, `--filesystem=${profile}`, b.appId] : [];
    const [cmd, argv] = ctx.wrap(b.cmd, [...pre, ...flags]);
    const proc = startProcess(cmd, argv, { logPath: path.join(ctx.passDir, 'client.log') });

    let version = null;
    const deadline = Date.now() + 30000;
    while (!version && Date.now() < deadline) {
      version = await fetch(`http://127.0.0.1:${port}/json/version`).then((r) => r.json()).catch(() => null);
      if (!version) await sleep(250);
    }
    if (!version) {
      await proc.kill();
      throw new Error('Chromium did not open its debugging port');
    }
    const cdp = await cdpConnect(version.webSocketDebuggerUrl);
    const consoleLog = await fs.open(path.join(ctx.passDir, 'console.log'), 'a');
    const onConsole = (text) => {
      consoleLog.write(`${text}\n`).catch(() => {});
      const ev = parseStyx(text);
      if (ev) onStyx(ev);
    };
    cdp.on((m) => {
      if (m.method === 'Target.attachedToTarget') {
        const sid = m.params.sessionId;
        // Follow iframes and workers too: the engine may log from any of them.
        cdp.send('Runtime.enable', {}, sid).catch(() => {});
        cdp.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true }, sid).catch(() => {});
        cdp.send('Runtime.runIfWaitingForDebugger', {}, sid).catch(() => {});
      } else if (m.method === 'Runtime.consoleAPICalled') {
        onConsole(m.params.args.map((a) => a.value ?? a.description ?? '').join(' '));
      }
    });
    await cdp.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
    // The login cookie goes straight from the secrets file into the browser's cookie store.
    const cookie = (await fs.readFile(await cookiePath(ctx.root), 'utf8')).trim().replace(/^\.ROBLOSECURITY=/, '');
    await cdp.send('Storage.setCookies', {
      cookies: [{ name: '.ROBLOSECURITY', value: cookie, domain: '.roblox.com', path: '/', secure: true, httpOnly: true }],
    });
    const url = new URL('https://play.roblox.com/games/start');
    url.searchParams.set('placeId', String(ctx.place));
    url.searchParams.set('launchData', ctx.launchData);
    await cdp.send('Target.createTarget', { url: url.toString() });
    return {
      proc,
      async stop() {
        await cdp.send('Browser.close').catch(() => {});
        cdp.close();
        await proc.kill();
        await consoleLog.close().catch(() => {});
        if (ctx.cold) await fs.rm(profile, { recursive: true, force: true });
      },
    };
  },
  async cleanup(shared) {
    await fs.rm(path.join(shared, 'profile'), { recursive: true, force: true });
  },
};

// --- roblox:// clients (Sober, Mocktail, Cordial) -------------------------------------------

// Deep link with launchData (https://create.roblox.com/docs/production/promotion/deeplinking).
function deepLink(place, launchData) {
  const u = new URL('roblox://experiences/start');
  u.searchParams.set('placeId', String(place));
  if (launchData) u.searchParams.set('launchData', launchData);
  return u.toString();
}

// A Flatpak client launched with a roblox:// link, whose STYX lines are scraped from every log
// file under `logDir` (or anywhere under the app's ~/.var/app directory) written after launch.
function uriClient({ name, appId, logDir, logPattern = /\.(log|txt)$/ }) {
  const appDir = path.join(os.homedir(), '.var/app', appId);
  return {
    name,
    launchData: true,
    uncapNote: `enable ${name}'s own FPS unlock for uncapped runs; the harness can't set it`,
    async check() {
      return (await flatpakInstalled(appId)) ? { ok: true, info: appId } : { ok: false, reason: `Flatpak ${appId} is not installed` };
    },
    async version() {
      return flatpakVersion(appId);
    },
    async launch(ctx, onStyx) {
      const since = Date.now() - 1000;
      const [cmd, argv] = ctx.wrap('flatpak', ['run', appId, deepLink(ctx.place, ctx.launchData)]);
      const proc = startProcess(cmd, argv, { logPath: path.join(ctx.passDir, 'client.log') });
      const logs = new Set();
      const stopTail = tailFiles(
        () => recentFiles(logDir ?? appDir, since, logPattern),
        (line) => {
          const ev = parseStyx(line);
          if (ev) onStyx(ev);
        },
        { onFile: (p) => logs.add(p) },
      );
      const stopOwn = tailOwnLog(path.join(ctx.passDir, 'client.log'), onStyx);
      return {
        proc,
        async stop() {
          await tryRun('flatpak', ['kill', appId]);
          await proc.kill();
          stopTail();
          stopOwn();
          // Keep a copy of each client log this pass wrote, and where it came from.
          let i = 0;
          for (const p of logs) {
            i += 1;
            await fs.copyFile(p, path.join(ctx.passDir, `engine-${i}.log`)).catch(() => {});
          }
          await fs.writeFile(path.join(ctx.passDir, 'client-logs.txt'), [...logs].map((p, n) => `engine-${n + 1}.log\t${p}\n`).join(''));
        },
      };
    },
  };
}

const sober = uriClient({
  name: 'sober',
  appId: 'org.vinegarhq.Sober',
  logDir: path.join(os.homedir(), '.var/app/org.vinegarhq.Sober/data/sober/sober_logs'),
});
const mocktail = uriClient({ name: 'mocktail', appId: 'space.bigrat.mocktail' });
const cordial = uriClient({ name: 'cordial', appId: 'io.github.luohoa97.Cordial' });

// --- Weblox ---------------------------------------------------------------------------------

export function webloxDir() {
  return path.join(cacheDir(), 'weblox');
}

async function webloxBinary(opts) {
  const candidates = [opts['weblox-bin'], process.env.WEBLOX_BIN, path.join(webloxDir(), 'weblox-linux-x64/weblox')];
  for (const c of candidates) if (c && (await exists(c))) return c;
  return null;
}

// Weblox can't pass launchData (it never calls set_launch_params), so Styx falls back to its
// countdown and runs the full default suite. Run on its best settings: immediate present mode
// at the run's resolution.
const weblox = {
  name: 'weblox',
  launchData: false,
  async check({ opts }) {
    const b = await webloxBinary(opts);
    return b ? { ok: true, info: b } : { ok: false, reason: 'weblox not found: `just bench-weblox-fetch` or --weblox-bin PATH' };
  },
  async version({ opts }) {
    const b = await webloxBinary(opts);
    const v = b ? await tryRun(b, ['--version']) : null;
    return v?.match(/commit\s+(\S+(?: \(dirty\))?)/)?.[1] ?? v?.split('\n')[0] ?? null;
  },
  async launch(ctx, onStyx) {
    const bin = await webloxBinary(ctx.opts);
    const [cmd, argv] = ctx.wrap(bin, ['--place-id', String(ctx.place)]);
    const env = {
      WC_COOKIE_FILE: await cookiePath(ctx.root),
      WC_WINDOW_SIZE: `${ctx.size.w}x${ctx.size.h}`,
      WEBLOX_PRESENT_MODE: ctx.vsync ? 'fifo' : 'immediate',
      // Muted like the other clients: SDL's dummy driver still consumes audio in real time.
      SDL_AUDIO_DRIVER: 'dummy',
    };
    const logPath = path.join(ctx.passDir, 'client.log');
    const proc = startProcess(cmd, argv, { logPath, env, cwd: path.dirname(bin) });
    const stopTail = tailOwnLog(logPath, onStyx);
    return {
      proc,
      async stop() {
        await proc.kill();
        stopTail();
      },
    };
  },
};

export const CLIENTS = { charon, chromium, sober, mocktail, cordial, weblox };
