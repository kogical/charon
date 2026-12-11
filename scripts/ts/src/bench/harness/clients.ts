// Client adapters for the Styx cross-client harness. Each one knows how to check that its
// client is installed, launch one pass into the Styx place (with launchData where the client
// can pass it), stream the `STYX {json}` events it logs, and shut it down.
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { ClassMatch, Size } from './kwin.ts';
import {
  cacheDir,
  cookiePath,
  errorMessage,
  exists,
  optList,
  optStr,
  parseStyx,
  recentFiles,
  sleep,
  startProcess,
  tailFile,
  tailFiles,
  tryRun,
  which,
  type Opts,
  type Output,
  type Proc,
  type StyxEvent,
} from '../../lib/util.ts';

/** What a client's launch gets for one pass. */
export interface LaunchCtx {
  /** Repo root. */
  root: string;
  place: string;
  /** launchData JSON string (ignored by clients that can't pass it). */
  launchData: string;
  size: Size;
  /** True for a vsync run, false for uncapped. */
  vsync: boolean;
  /** Directory for this pass's raw files (client.log etc.). */
  passDir: string;
  /** Per-client directory shared by every pass of the run. */
  shared: string;
  /** Start from empty caches where the client allows it. */
  cold: boolean;
  opts: Opts;
}

export interface Handle {
  proc: Proc;
  stop(): Promise<void>;
}

export type Uncap = { uncapped: true; how: string; note?: string } | { uncapped: false; note: string; how?: string };
export type Check = { ok: true; info?: string } | { ok: false; reason: string };

export interface Adapter {
  name: string;
  /** Whether the client can pass launchData to the place. */
  launchData: boolean;
  windowClass: { name: string; match?: ClassMatch };
  check(a: { root: string; opts: Opts }): Promise<Check>;
  uncap(a: { root: string; opts: Opts }): Promise<Uncap>;
  version(a: { root: string; opts: Opts }): Promise<string | null>;
  prepare?(a: { root: string; out: Output; opts: Opts }): Promise<void>;
  cleanup?(shared: string): Promise<void>;
  launch(ctx: LaunchCtx, onStyx: (ev: StyxEvent) => void): Promise<Handle>;
}

// Every client runs with the in-game Maximum Frame Rate at 240, the most the engine allows (it
// stops at 240 whatever the setting). Since Roblox's FFlag allowlist (September 2025) clients
// ignore DFIntTaskSchedulerTargetFps from local overrides, so the setting is the one lever they
// all share. charon sets it with --max-fps; for the others it is set once in-game
// (`just bench-setup <client>`) and the harness checks the saved value.
export const FPS_TARGET = 240;

// The in-game Maximum Frame Rate as a client saved it: the first file under `dirs` (searched
// a few levels deep, small files only) holding a FramerateCap line. Null when none is found.
async function savedFramerateCap(dirs: string[], depth = 6): Promise<number | null> {
  const pattern = /<int name="FramerateCap">(-?\d+)<\/int>/;
  const walk = async (d: string, left: number): Promise<number | null> => {
    let entries;
    try {
      entries = await fs.readdir(d, { withFileTypes: true });
    } catch {
      return null;
    }
    for (const e of entries) {
      const p = path.join(d, e.name);
      if (e.isDirectory() && left > 0) {
        const v = await walk(p, left - 1);
        if (v !== null) return v;
      } else if (e.isFile()) {
        const st = await fs.stat(p).catch(() => null);
        if (!st || st.size > 1 << 20) continue;
        const m = (await fs.readFile(p, 'latin1').catch(() => '')).match(pattern);
        if (m) return Number(m[1]);
      }
    }
    return null;
  };
  for (const d of dirs) {
    const v = await walk(d, depth);
    if (v !== null) return v;
  }
  return null;
}

// The frame-rate check for clients that keep the setting themselves.
async function checkSavedCap(name: string, dirs: string[]): Promise<Uncap> {
  const cap = await savedFramerateCap(dirs);
  if (cap === FPS_TARGET) return { uncapped: true, how: 'in-game Maximum Frame Rate' };
  return {
    uncapped: false,
    note: `Maximum Frame Rate is ${cap === null ? 'not saved yet' : cap === -1 ? 'the default' : cap}, not ${FPS_TARGET}: run \`just bench-setup ${name}\` and set it in-game`,
  };
}

// charon's desktop-graphics overrides (crates/charon-webclient/src/graphics.rs), read from the
// source so every web-client build (charon, Chromium, Weblox) renders like the desktop app.
async function desktopGraphicsFlags(root: string): Promise<Record<string, string>> {
  const src = await fs.readFile(path.join(root, 'crates/charon-webclient/src/graphics.rs'), 'utf8');
  const table = src.slice(src.indexOf('GRAPHICS_OVERRIDES'));
  return Object.fromEntries([...table.matchAll(/\("([A-Z]\w+)",\s*"([^"]*)"\)/g)].map((m) => [m[1]!, m[2]!]));
}

async function flatpakInstalled(appId: string): Promise<boolean> {
  return (await tryRun('flatpak', ['info', appId])) !== null;
}

async function flatpakVersion(appId: string): Promise<string | null> {
  const info = await tryRun('flatpak', ['info', appId]);
  return info?.match(/^\s*Version:\s*(.+)$/m)?.[1]?.trim() ?? null;
}

// Every line of the process's own output, scraped for STYX events.
function tailOwnLog(logPath: string, onStyx: (ev: StyxEvent) => void) {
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
// no OPFS, like `just bench-coldstart`.
export async function coldCache(base: string, dir: string): Promise<void> {
  await fs.mkdir(path.join(dir, 'webclient'), { recursive: true });
  if (await exists(path.join(base, 'compiled')))
    await fs.symlink(path.join(base, 'compiled'), path.join(dir, 'compiled'));
  if (await exists(path.join(base, 'ixp-settings.json')))
    await fs.copyFile(path.join(base, 'ixp-settings.json'), path.join(dir, 'ixp-settings.json'));
  for (const v of await fs.readdir(path.join(base, 'webclient')).catch((): string[] => [])) {
    const src = path.join(base, 'webclient', v);
    if (!(await fs.stat(src)).isDirectory()) continue;
    await fs.mkdir(path.join(dir, 'webclient', v), { recursive: true });
    for (const f of await fs.readdir(src)) {
      if (f !== 'assets') await fs.symlink(path.join(src, f), path.join(dir, 'webclient', v, f));
    }
  }
}

const charonBin = (root: string) => path.join(root, 'target/release/charon-player');

const charon: Adapter = {
  name: 'charon',
  launchData: true,
  windowClass: { name: 'com.kogical.charon.player' },
  async uncap() {
    return { uncapped: true, how: '--max-fps (from its second launch on a fresh cache)' };
  },
  async check() {
    if (!(await which('cargo'))) return { ok: false, reason: 'cargo not found' };
    return { ok: true };
  },
  async prepare({ root, out }) {
    out.event('build', { client: 'charon' }, 'building charon-player (release profile)…');
    const r = Bun.spawnSync(['cargo', 'build', '--release', '-p', 'charon-player'], {
      cwd: root,
      stdio: ['ignore', 'ignore', out.json ? 'ignore' : 'inherit'],
    });
    if (r.exitCode !== 0) throw new Error('cargo build failed');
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
      'run',
      '--window',
      '--cache',
      cache,
      '--cookie-file',
      await cookiePath(ctx.root),
      '--place',
      ctx.place,
      '--launch-data',
      ctx.launchData,
      '--window-size',
      `${ctx.size.w}x${ctx.size.h}`,
      '--present-mode',
      ctx.vsync ? 'vsync' : 'immediate',
      '--mute',
      '--timeline',
      timeline,
      '--max-fps',
      String(FPS_TARGET),
    ];
    const proc = startProcess(charonBin(ctx.root), args, {
      logPath: path.join(ctx.passDir, 'client.log'),
      cwd: ctx.root,
    });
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

/** A CDP message: a reply (`id`) or an event (`method`). */
type CdpMessage = { id?: number; method?: string; params?: any; sessionId?: string; result?: any; error?: any };

// A minimal CDP client over the browser websocket, with flattened sessions.
async function cdpConnect(wsUrl: string) {
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', () => reject(new Error('CDP websocket failed')), { once: true });
  });
  let id = 0;
  const pending = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();
  const listeners: ((m: CdpMessage) => void)[] = [];
  ws.addEventListener('message', (e) => {
    const m: CdpMessage = JSON.parse(String(e.data));
    const waiter = m.id ? pending.get(m.id) : undefined;
    if (m.id && waiter) {
      pending.delete(m.id);
      if (m.error) waiter.reject(new Error(`${m.error.message}`));
      else waiter.resolve(m.result);
    } else if (m.method) for (const l of listeners) l(m);
  });
  return {
    send(method: string, params: object = {}, sessionId?: string): Promise<any> {
      const i = ++id;
      ws.send(JSON.stringify({ id: i, method, params, ...(sessionId ? { sessionId } : {}) }));
      return new Promise((resolve, reject) => pending.set(i, { resolve, reject }));
    },
    on(fn: (m: CdpMessage) => void) {
      listeners.push(fn);
    },
    close() {
      try {
        ws.close();
      } catch {}
    },
  };
}

type Browser =
  { cmd: string; prefix: string[]; kind: 'native' } | { cmd: string; prefix: string[]; appId: string; kind: 'flatpak' };

async function chromiumBinary(opts: Opts): Promise<Browser | null> {
  const bin = optStr(opts, 'chromium-bin') ?? process.env.CHROMIUM_BIN;
  if (bin) return { cmd: bin, prefix: [], kind: 'native' };
  for (const b of ['chromium', 'chromium-browser', 'google-chrome-stable', 'google-chrome']) {
    const p = await which(b);
    if (p) return { cmd: p, prefix: [], kind: 'native' };
  }
  if (await flatpakInstalled('org.chromium.Chromium'))
    return { cmd: 'flatpak', prefix: ['run'], appId: 'org.chromium.Chromium', kind: 'flatpak' };
  return null;
}

// The web client's flags come from this endpoint (with /bucket/<channel> on some channels).
const WEB_SETTINGS = '*clientsettingscdn.roblox.com/v2/settings/application/WebClientApp*';

// A browser profile kept only for benchmarks, so the in-game settings persist across runs. The
// login cookie is put in at launch and cleared again when the pass ends.
const chromiumProfile = () => path.join(cacheDir(), 'bench', 'chromium-profile');

// Its own window class, so the size rule never touches the user's own browser windows.
const CHROMIUM_CLASS = 'charon-bench-chromium';

const chromium: Adapter = {
  name: 'chromium',
  launchData: true,
  windowClass: { name: CHROMIUM_CLASS },
  async uncap() {
    return checkSavedCap('chromium', [chromiumProfile()]);
  },
  async check({ opts }) {
    const b = await chromiumBinary(opts);
    return b
      ? { ok: true, info: b.kind === 'flatpak' ? b.appId : b.cmd }
      : { ok: false, reason: 'no Chromium-based browser found (--chromium-bin PATH)' };
  },
  async version({ opts }) {
    const b = await chromiumBinary(opts);
    if (!b) return null;
    if (b.kind === 'flatpak') return flatpakVersion(b.appId);
    return tryRun(b.cmd, ['--version']);
  },
  async launch(ctx, onStyx) {
    const b = await chromiumBinary(ctx.opts);
    if (!b) throw new Error('no Chromium-based browser found');
    // The bench profile, or a throwaway one per pass with --cold. Never the user's own profile.
    const profile = ctx.cold ? path.join(ctx.passDir, 'profile') : chromiumProfile();
    await fs.mkdir(profile, { recursive: true });
    for (const lock of ['SingletonLock', 'SingletonSocket', 'SingletonCookie']) {
      await fs.rm(path.join(profile, lock), { force: true }).catch(() => {});
    }
    const port = 9300 + Math.floor(Math.random() * 500);
    const flags = [
      `--remote-debugging-port=${port}`,
      `--user-data-dir=${profile}`,
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-session-crashed-bubble',
      // An app window (no tabs or toolbar), sized by the window rule like every client.
      `--class=${CHROMIUM_CLASS}`,
      `--window-size=${ctx.size.w},${ctx.size.h}`,
      '--window-position=0,0',
      '--mute-audio',
      '--enable-unsafe-webgpu',
      '--test-type',
      '--enable-features=Vulkan',
      // Chromium rejects --enable-features=Vulkan under ozone/wayland (no window appears);
      // x11 (XWayland) allows Vulkan + WebGPU and also honors --class and --window-position.
      '--ozone-platform=x11',
      ...(ctx.vsync ? [] : ['--disable-frame-rate-limit', '--disable-gpu-vsync']),
      ...optList(ctx.opts, 'chromium-flag'),
      '--app=data:text/html,',
    ];
    const pre = b.kind === 'flatpak' ? [...b.prefix, `--filesystem=${profile}`, b.appId] : [];
    const proc = startProcess(b.cmd, [...pre, ...flags], { logPath: path.join(ctx.passDir, 'client.log') });

    let version: { webSocketDebuggerUrl: string } | null = null;
    const deadline = Date.now() + 30000;
    while (!version && Date.now() < deadline) {
      version = await fetch(`http://127.0.0.1:${port}/json/version`)
        .then((r) => r.json() as Promise<{ webSocketDebuggerUrl: string }>)
        .catch(() => null);
      if (!version) await sleep(250);
    }
    if (!version) {
      await proc.kill();
      throw new Error('Chromium did not open its debugging port');
    }
    const cdp = await cdpConnect(version.webSocketDebuggerUrl);
    const consoleLog = await fs.open(path.join(ctx.passDir, 'console.log'), 'a');
    const onConsole = (text: string) => {
      consoleLog.write(`${text}\n`).catch(() => {});
      const ev = parseStyx(text);
      if (ev) onStyx(ev);
    };
    cdp.on((m) => {
      if (m.method === 'Target.attachedToTarget') {
        const sid: string = m.params.sessionId;
        // Follow iframes and workers too: the engine may log from any of them.
        cdp.send('Runtime.enable', {}, sid).catch(() => {});
        cdp
          .send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true }, sid)
          .catch(() => {});
        cdp.send('Runtime.runIfWaitingForDebugger', {}, sid).catch(() => {});
      } else if (m.method === 'Runtime.consoleAPICalled') {
        onConsole(
          m.params.args.map((a: { value?: unknown; description?: string }) => a.value ?? a.description ?? '').join(' '),
        );
      }
    });
    // Desktop rendering, as charon does: the page takes no flag overrides, so the harness
    // rewrites the web client's settings response on the way in. The browser-wide Fetch domain
    // pauses it and fulfils it with charon's desktop-graphics overrides merged in.
    const graphics = await desktopGraphicsFlags(ctx.root);
    const flagsLog = path.join(ctx.passDir, 'flags.log');
    cdp.on(async (m) => {
      if (m.method !== 'Fetch.requestPaused') return;
      const { requestId, responseStatusCode, responseHeaders = [], request } = m.params;
      try {
        if (responseStatusCode !== 200) throw new Error(`status ${responseStatusCode}`);
        const res: { body: string; base64Encoded: boolean } = await cdp.send(
          'Fetch.getResponseBody',
          { requestId },
          m.sessionId,
        );
        const doc = JSON.parse(res.base64Encoded ? Buffer.from(res.body, 'base64').toString('utf8') : res.body);
        doc.applicationSettings = { ...doc.applicationSettings, ...graphics };
        const headers = responseHeaders.filter(
          (h: { name: string }) => !/^(content-length|content-encoding)$/i.test(h.name),
        );
        await cdp.send(
          'Fetch.fulfillRequest',
          {
            requestId,
            responseCode: 200,
            responseHeaders: headers,
            body: Buffer.from(JSON.stringify(doc)).toString('base64'),
          },
          m.sessionId,
        );
        await fs.appendFile(flagsLog, `rewrote ${request.url}\n`);
      } catch (e) {
        await fs.appendFile(flagsLog, `left ${request.url}: ${errorMessage(e)}\n`).catch(() => {});
        await cdp.send('Fetch.continueRequest', { requestId }, m.sessionId).catch(() => {});
      }
    });
    await cdp.send('Fetch.enable', { patterns: [{ urlPattern: WEB_SETTINGS, requestStage: 'Response' }] });
    await cdp.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
    // The login cookie goes straight from the secrets file into the browser's cookie store.
    const cookie = (await fs.readFile(await cookiePath(ctx.root), 'utf8')).trim().replace(/^\.ROBLOSECURITY=/, '');
    await cdp.send('Storage.setCookies', {
      cookies: [
        { name: '.ROBLOSECURITY', value: cookie, domain: '.roblox.com', path: '/', secure: true, httpOnly: true },
      ],
    });
    const url = new URL('https://play.roblox.com/games/start');
    url.searchParams.set('placeId', ctx.place);
    url.searchParams.set('launchData', ctx.launchData);
    // Navigate the app window's own page (a new target would open a normal browser window).
    const { targetInfos }: { targetInfos: { type: string; targetId: string }[] } = await cdp.send('Target.getTargets');
    const page = targetInfos.find((t) => t.type === 'page');
    if (!page) throw new Error('Chromium opened no page');
    const { sessionId }: { sessionId: string } = await cdp.send('Target.attachToTarget', {
      targetId: page.targetId,
      flatten: true,
    });
    await cdp.send('Page.navigate', { url: url.toString() }, sessionId);
    return {
      proc,
      async stop() {
        // The bench profile keeps its settings but not the login.
        await cdp.send('Storage.clearCookies').catch(() => {});
        await cdp.send('Browser.close').catch(() => {});
        cdp.close();
        await proc.kill();
        await consoleLog.close().catch(() => {});
        if (ctx.cold) await fs.rm(profile, { recursive: true, force: true });
      },
    };
  },
};

// --- roblox:// clients (Sober, Mocktail, Cordial) -------------------------------------------

// Deep link with launchData (https://create.roblox.com/docs/production/promotion/deeplinking).
function deepLink(place: string, launchData: string | null): string {
  const u = new URL('roblox://experiences/start');
  u.searchParams.set('placeId', place);
  if (launchData) u.searchParams.set('launchData', launchData);
  return u.toString();
}

interface UriClient {
  name: string;
  appId: string;
  logDir?: string;
  logDepth?: number;
  logPattern?: RegExp;
  launchData?: boolean;
  args?: (ctx: LaunchCtx) => string[];
  onOwnLine?: (ctx: LaunchCtx, appId: string) => (line: string) => void;
  uncap: (appDir: string) => Promise<Uncap>;
}

// A Flatpak client launched with a roblox:// link, whose STYX lines are scraped from every log
// file under `logDir` (or anywhere under the app's ~/.var/app directory) written after launch.
function uriClient({
  name,
  appId,
  logDir,
  logDepth = 4,
  logPattern = /\.(log|txt)$/,
  launchData = true,
  args,
  onOwnLine,
  uncap,
}: UriClient): Adapter {
  const appDir = path.join(os.homedir(), '.var/app', appId);
  return {
    name,
    launchData,
    windowClass: { name: appId },
    uncap: () => uncap(appDir),
    async check() {
      return (await flatpakInstalled(appId))
        ? { ok: true, info: appId }
        : { ok: false, reason: `Flatpak ${appId} is not installed` };
    },
    async version() {
      return flatpakVersion(appId);
    },
    async launch(ctx, onStyx) {
      const since = Date.now() - 200;
      const runArgs = args ? args(ctx) : [deepLink(ctx.place, ctx.launchData)];
      const logPath = path.join(ctx.passDir, 'client.log');
      const proc = startProcess('flatpak', ['run', appId, ...runArgs], { logPath });
      const logs = new Set<string>();
      const stopTail = tailFiles(
        () => recentFiles(logDir ?? appDir, since, logPattern, logDepth),
        (line) => {
          const ev = parseStyx(line);
          if (ev) onStyx(ev);
        },
        { onFile: (p) => logs.add(p) },
      );
      const lineHandler = onOwnLine ? onOwnLine(ctx, appId) : null;
      const stopOwn = tailFile(
        async () => logPath,
        (line) => {
          const ev = parseStyx(line);
          if (ev) onStyx(ev);
          if (lineHandler) lineHandler(line);
        },
      );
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
          await fs.writeFile(
            path.join(ctx.passDir, 'client-logs.txt'),
            [...logs].map((p, n) => `engine-${n + 1}.log\t${p}\n`).join(''),
          );
        },
      };
    },
  };
}

// The desktop and Android clients ignore local DFIntTaskSchedulerTargetFps since Roblox's
// FFlag allowlist, so the target is the in-game Maximum Frame Rate, saved under each app's
// data directory (GlobalBasicSettings_13.xml).
const sober = uriClient({
  name: 'sober',
  appId: 'org.vinegarhq.Sober',
  logDir: path.join(os.homedir(), '.var/app/org.vinegarhq.Sober/data/sober/sober_logs'),
  uncap: (dir) => checkSavedCap('sober', [path.join(dir, 'data/sober/appData')]),
});
const mocktail = uriClient({
  name: 'mocktail',
  appId: 'space.bigrat.mocktail',
  uncap: (dir) => checkSavedCap('mocktail', [path.join(dir, 'data'), path.join(dir, '.local')]),
});
// Cordial runs the Android client (which has no in-game Maximum Frame Rate row) and controls
// frame pacing and target FPS via its own CLI `--set` overrides. `--place-id` implies `--play`
// and attempts to join directly; if its cold-start deeplink races with `DID_LOG_IN`, clicking
// STYX on the home screen joins and the harness scrapes `STYX` lines from `profiles/.../logs/`.
const cordial = uriClient({
  name: 'cordial',
  appId: 'io.github.luohoa97.Cordial',
  launchData: false,
  logDir: path.join(os.homedir(), '.var/app/io.github.luohoa97.Cordial/data/cordial/profiles'),
  logDepth: 6,
  args: (ctx) => [
    '--place-id',
    ctx.place,
    '--set',
    `present_mode=${ctx.vsync ? 'fifo' : 'immediate'}`,
    '--set',
    `frame_rate_limit=cap${FPS_TARGET}`,
    '--set',
    'title_bar=hidden',
  ],
  uncap: async () => ({ uncapped: true, how: `--set present_mode=immediate, frame_rate_limit=cap${FPS_TARGET}` }),
});

// --- Weblox ---------------------------------------------------------------------------------

export function webloxDir(): string {
  return path.join(cacheDir(), 'weblox');
}

async function webloxBinary(opts: Opts): Promise<string | null> {
  const candidates = [
    optStr(opts, 'weblox-bin'),
    process.env.WEBLOX_BIN,
    path.join(cacheDir(), 'weblox-src/build/weblox'),
    path.join(webloxDir(), 'weblox-linux-x64/weblox'),
  ];
  for (const c of candidates) if (c && (await exists(c))) return c;
  return null;
}

// Weblox can't pass launchData (it never calls set_launch_params), so Styx falls back to its
// countdown and runs the full default suite. Run on its best settings: immediate present mode
// at the run's resolution.
// Weblox's docs/JOIN.md notes the engine requires the full live WebClientApp settings blob
// (~1.45 MB) to select RbxTransport; a minimal blob fails with Error 256 (no available transport).
// WC_SETTINGS accepts a file path (up to 4 MiB), so we write the merged blob into passDir.
const WEBLOX_SETTINGS_URL = 'https://clientsettingscdn.roblox.com/v2/settings/application/WebClientApp';
const WEBLOX_SETTINGS = {
  applicationSettings: {
    BaseUrl: 'https://www.roblox.com/',
    FIntWasmMemoryPages: '32768',
    FFlagWasmPreferWebGPU: 'True',
  },
  RobloxLocaleId: 'en-us',
  GameLocaleId: 'en-us',
};

async function writeWebloxSettings(root: string, passDir: string): Promise<string> {
  const res = await fetch(WEBLOX_SETTINGS_URL);
  if (!res.ok) throw new Error(`fetching WebClientApp settings failed (${res.status})`);
  const live = (await res.json()) as { applicationSettings?: Record<string, string> };
  const merged = {
    ...WEBLOX_SETTINGS,
    ...live,
    applicationSettings: {
      ...live.applicationSettings,
      ...WEBLOX_SETTINGS.applicationSettings,
      ...(await desktopGraphicsFlags(root)),
    },
  };
  const outPath = path.join(passDir, 'wc-settings.json');
  await fs.writeFile(outPath, JSON.stringify(merged));
  return outPath;
}

const weblox: Adapter = {
  name: 'weblox',
  launchData: false,
  windowClass: { name: 'weblox', match: 2 },
  async uncap({ opts }) {
    const bin = await webloxBinary(opts);
    return checkSavedCap('weblox', [bin ? path.dirname(bin) : webloxDir()]);
  },
  async check({ opts }) {
    const b = await webloxBinary(opts);
    return b
      ? { ok: true, info: b }
      : { ok: false, reason: 'weblox not found: `just bench-weblox-fetch` or --weblox-bin PATH' };
  },
  async version({ opts }) {
    const b = await webloxBinary(opts);
    const v = b ? await tryRun(b, ['--version']) : null;
    return v?.match(/commit\s+(\S+(?: \(dirty\))?)/)?.[1] ?? v?.split('\n')[0] ?? null;
  },
  async launch(ctx, onStyx) {
    const bin = await webloxBinary(ctx.opts);
    if (!bin) throw new Error('weblox not found');
    // Weblox's opfs.c creates data/opfs/ but not category subdirs (10, 11, 38), so fopen()
    // fails silently when saving UserGameSettings unless they already exist.
    const binDir = path.dirname(bin);
    for (const cat of ['10', '11', '38']) {
      await fs.mkdir(path.join(binDir, 'data/opfs', cat), { recursive: true });
    }
    const settingsPath = await writeWebloxSettings(ctx.root, ctx.passDir);
    const env = {
      WC_COOKIE_FILE: await cookiePath(ctx.root),
      WC_WINDOW_SIZE: `${ctx.size.w}x${ctx.size.h}`,
      WEBLOX_PRESENT_MODE: ctx.vsync ? 'fifo' : 'immediate',
      // Muted like the other clients: SDL's dummy driver still consumes audio in real time.
      SDL_AUDIO_DRIVER: 'dummy',
      WC_SETTINGS: settingsPath,
    };
    const logPath = path.join(ctx.passDir, 'client.log');
    const proc = startProcess(bin, ['--place-id', ctx.place], { logPath, env, cwd: binDir });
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

export const CLIENTS: Record<string, Adapter> = { charon, chromium, sober, mocktail, cordial, weblox };
