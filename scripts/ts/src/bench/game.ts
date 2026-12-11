#!/usr/bin/env bun
// Frame-rate comparison in a real game (default Brookhaven RP) between charon and Sober.
//
//   bench-game.ts [options]
//
// Styx's harness can't measure a place that doesn't print STYX lines, so this one times every
// presented frame from outside with MangoHud's Vulkan layer, the same way in both clients
// (Sober through the org.freedesktop.Platform.VulkanLayer.MangoHud Flatpak extension, charon
// by loading that extension's library on the host). The avatar stands at spawn; other players
// move, so passes alternate clients and the median of N passes is reported.
//
// options:
//   --place ID         place (default 4924922222, Brookhaven RP)
//   --clients a,b      charon, sober (default both)
//   --passes N         passes per client (default 3)
//   --seconds S        time in the place per pass, join included (default 150)
//   --measure S        seconds measured, ending 10 s before the client is stopped (default 60)
//   --size WxH         window size (default 1920x1080)
//   --position X,Y     window position in the desktop layout, e.g. a second monitor's origin
//                      (default 0,0)
//   --bin PATH         charon-player (default target/profiling/charon-player)
//   --out DIR          raw output (default ${XDG_STATE_HOME:-~/.local/state}/charon/bench/<ts>-game)
//   --charon-arg ARG   extra charon-player argument (repeatable)
//   --charon-env K=V   extra environment for charon-player (repeatable)
//
// Prints a JSON summary and writes it to <out>/summary.json.
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parseArgs as parseFlags } from 'node:util';
import { collect } from './harness/env.ts';
import { ROOT, usage } from '../lib/cli.ts';
import { forceWindowSize } from './harness/kwin.ts';
import {
  cookiePath,
  errorMessage,
  exists,
  median,
  round,
  sleep,
  startProcess,
  stateDir,
  timestamp,
  tryRun,
} from '../lib/util.ts';

const SOBER = 'org.vinegarhq.Sober';
const MANGO_REF = 'org.freedesktop.Platform.VulkanLayer.MangoHud';

interface GameOpts {
  place: string;
  clients: string[];
  passes: number;
  seconds: number;
  measure: number;
  w: number;
  h: number;
  pos: { x: number; y: number };
  bin: string;
  out: string | undefined;
  charonArgs: string[];
  charonEnv: Record<string, string>;
}

function parseArgs(argv: string[]): GameOpts {
  const { values: v } = parseFlags({
    args: argv,
    options: {
      place: { type: 'string', default: '4924922222' },
      clients: { type: 'string', default: 'charon,sober' },
      passes: { type: 'string', default: '3' },
      seconds: { type: 'string', default: '150' },
      measure: { type: 'string', default: '60' },
      size: { type: 'string', default: '1920x1080' },
      position: { type: 'string', default: '0,0' },
      bin: { type: 'string', default: path.join(ROOT, 'target/profiling/charon-player') },
      out: { type: 'string' },
      'charon-arg': { type: 'string', multiple: true, default: [] },
      'charon-env': { type: 'string', multiple: true, default: [] },
      help: { type: 'boolean' },
    },
  });
  if (v.help) usage(import.meta.path, 0);
  const pair = (s: string, sep: string, what: string): [number, number] => {
    const [a, b] = s.split(sep).map(Number);
    if (!Number.isFinite(a) || !Number.isFinite(b)) throw new Error(`bad --${what} ${s}`);
    return [a!, b!];
  };
  const [w, h] = pair(v.size, 'x', 'size');
  const [x, y] = pair(v.position, ',', 'position');
  const charonEnv: Record<string, string> = {};
  for (const kv of v['charon-env']) {
    const i = kv.indexOf('=');
    charonEnv[kv.slice(0, i)] = kv.slice(i + 1);
  }
  return {
    place: v.place,
    clients: v.clients.split(',').filter(Boolean),
    passes: Number(v.passes),
    seconds: Number(v.seconds),
    measure: Number(v.measure),
    w,
    h,
    pos: { x, y },
    bin: v.bin,
    out: v.out,
    charonArgs: v['charon-arg'],
    charonEnv,
  };
}

// The MangoHud extension's files on the host (user or system installation).
async function mangoDir(): Promise<string> {
  for (const base of [path.join(os.homedir(), '.local/share/flatpak'), '/var/lib/flatpak']) {
    const root = path.join(base, 'runtime', MANGO_REF, 'x86_64');
    for (const branch of await fs.readdir(root).catch((): string[] => [])) {
      const files = path.join(root, branch, 'active/files');
      if (await exists(path.join(files, 'lib/x86_64-linux-gnu/libMangoHud.so'))) return files;
    }
  }
  throw new Error(
    `${MANGO_REF} is not installed (flatpak install --user flathub ${MANGO_REF}//<Sober's runtime branch>)`,
  );
}

// A layer manifest pointing at the extension's library by its host path.
async function hostLayerDir(files: string, dir: string): Promise<string> {
  await fs.mkdir(dir, { recursive: true });
  const manifest = {
    file_format_version: '1.0.0',
    layer: {
      name: 'VK_LAYER_MANGOHUD_overlay_x86_64',
      type: 'GLOBAL',
      api_version: '1.3.0',
      library_path: path.join(files, 'lib/x86_64-linux-gnu/libMangoHud.so'),
      implementation_version: '1',
      description: 'Vulkan Hud Overlay',
      functions: { vkNegotiateLoaderLayerInterfaceVersion: 'vkNegotiateLoaderLayerInterfaceVersion' },
      enable_environment: { MANGOHUD: '1' },
      disable_environment: { DISABLE_MANGOHUD: '1' },
    },
  };
  await fs.writeFile(path.join(dir, 'MangoHud.x86_64.json'), JSON.stringify(manifest));
  return dir;
}

// Log every frame from 1 s after start for the whole pass. `no_display` would also stop the
// log, so a small FPS-only HUD stays on screen (the same in both clients).
const mangoConfig = (folder: string, seconds: number) =>
  `fps_only,output_folder=${folder},autostart_log=1,log_interval=0,log_duration=${seconds - 4}`;

async function runCharon(opts: GameOpts, passDir: string, layerDir: string) {
  const cache = process.env.CHARON_BENCH_CACHE || path.join(ROOT, '.cache');
  const args = [
    'run',
    '--window',
    '--cache',
    cache,
    '--cookie-file',
    await cookiePath(ROOT),
    '--place',
    opts.place,
    '--seconds',
    String(opts.seconds),
    '--window-size',
    `${opts.w}x${opts.h}`,
    '--present-mode',
    'immediate',
    '--mute',
    '--max-fps',
    '240',
    '--timeline',
    path.join(passDir, 'timeline.jsonl'),
    ...opts.charonArgs,
  ];
  const env = {
    MANGOHUD: '1',
    VK_ADD_IMPLICIT_LAYER_PATH: layerDir,
    MANGOHUD_CONFIG: mangoConfig(passDir, opts.seconds),
    ...opts.charonEnv,
  };
  const proc = startProcess(opts.bin, args, { logPath: path.join(passDir, 'client.log'), env, cwd: ROOT });
  await Promise.race([proc.wait(), sleep((opts.seconds + 60) * 1000)]);
  await proc.kill();
}

async function runSober(opts: GameOpts, passDir: string) {
  const link = `roblox://experiences/start?placeId=${opts.place}`;
  const args = [
    'run',
    '--env=MANGOHUD=1',
    `--env=MANGOHUD_CONFIG=${mangoConfig(passDir, opts.seconds)}`,
    `--filesystem=${passDir}`,
    SOBER,
    link,
  ];
  const proc = startProcess('flatpak', args, { logPath: path.join(passDir, 'client.log') });
  await sleep(opts.seconds * 1000);
  await tryRun('flatpak', ['kill', SOBER]);
  await proc.kill();
  // A new launch while the old instance is still exiting hands off to it and quits at once.
  for (let i = 0; i < 30; i++) {
    if (!(await tryRun('flatpak', ['ps', '--columns=application']))?.includes(SOBER)) break;
    await sleep(1000);
  }
}

// Frame times (ms) from the MangoHud CSV in `dir`, with each frame's end time (s since start).
export interface Frame {
  /** End of the frame, seconds since the log started. */
  t: number;
  ms: number;
}

async function readFrames(dir: string): Promise<Frame[] | null> {
  // A pass can leave more than one log (MangoHud's Shift+F2 toggles logging); take the longest.
  let csv: string | null = null;
  let size = -1;
  for (const f of await fs.readdir(dir)) {
    if (!f.endsWith('.csv') || f.endsWith('_summary.csv')) continue;
    const s = (await fs.stat(path.join(dir, f))).size;
    if (s > size) [csv, size] = [f, s];
  }
  if (!csv) return null;
  return parseMangoCsv(await fs.readFile(path.join(dir, csv), 'utf8'));
}

// Frames from a MangoHud CSV log: the `frametime` column after the `fps,…` header line.
export function parseMangoCsv(text: string): Frame[] {
  const lines = text.split('\n');
  const head = lines.findIndex((l) => l.startsWith('fps,'));
  if (head < 0) return [];
  const ft = lines[head]!.split(',').indexOf('frametime');
  if (ft < 0) return [];
  const frames: Frame[] = [];
  let t = 0;
  for (const l of lines.slice(head + 1)) {
    const v = l.split(',');
    const ms = Number(v[ft]);
    if (!Number.isFinite(ms) || ms <= 0) continue;
    t += ms / 1000;
    frames.push({ t, ms });
  }
  return frames;
}

// FPS over the measured window (`measure` seconds ending 10 s before the log ends) and the 1 %
// low: 1000 / mean frame time of the slowest 1 % of frames (docs/bench/methodology.md).
export interface PassStats {
  frames: number;
  fps_avg: number | null;
  low1_fps: number | null;
  p50_ms: number | null;
  max_ms: number | null;
  logged_s: number | null;
}

export function stats(frames: Frame[], measure: number): PassStats {
  const last = frames.at(-1)?.t ?? 0;
  const end = last - 10;
  const win = frames.filter((f) => f.t > end - measure && f.t <= end);
  const total = win.reduce((s, f) => s + f.ms, 0);
  const sorted = win.map((f) => f.ms).toSorted((a, b) => b - a);
  const slow = sorted.slice(0, Math.max(1, Math.floor(sorted.length / 100)));
  return {
    frames: win.length,
    fps_avg: round((win.length * 1000) / total),
    low1_fps: round(1000 / (slow.reduce((s, v) => s + v, 0) / slow.length)),
    p50_ms: round(sorted[Math.floor(sorted.length / 2)], 3),
    max_ms: round(sorted[0], 2),
    logged_s: round(last, 1),
  };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const clients = opts.clients;
  const out = opts.out ?? path.join(stateDir(), `${timestamp()}-game`);
  await fs.mkdir(out, { recursive: true });
  const files = await mangoDir();
  const layerDir = await hostLayerDir(files, path.join(out, 'layer'));
  const env = await collect({ root: ROOT });
  const passes: Record<string, (PassStats | { error: string })[]> = Object.fromEntries(clients.map((c) => [c, []]));
  for (let p = 1; p <= opts.passes; p++) {
    for (const client of clients) {
      const passDir = path.join(out, `${client}-${p}`);
      await fs.mkdir(passDir, { recursive: true });
      const windowClass = client === 'sober' ? SOBER : 'com.kogical.charon.player';
      const restore = await forceWindowSize(windowClass, { w: opts.w, h: opts.h }, 1, opts.pos);
      process.stderr.write(`pass ${p}/${opts.passes}: ${client}…\n`);
      try {
        if (client === 'sober') await runSober(opts, passDir);
        else await runCharon(opts, passDir, layerDir);
      } finally {
        if (restore) await restore();
      }
      await sleep(3000);
      const frames = await readFrames(passDir);
      let s: PassStats | { error: string } =
        frames && frames.length ? stats(frames, opts.measure) : { error: 'no MangoHud log' };
      if ('logged_s' in s && (s.logged_s ?? 0) < opts.measure + 15)
        s = { error: `MangoHud log cut short (${s.logged_s} s)` };
      passes[client]!.push(s);
      process.stderr.write(`  ${JSON.stringify(s)}\n`);
    }
  }
  const summary = {
    place: opts.place,
    size: `${opts.w}x${opts.h}`,
    seconds: opts.seconds,
    measure_s: opts.measure,
    env,
    clients: Object.fromEntries(
      Object.entries(passes).map(([c, ps]) => {
        const ok = ps.filter((s): s is PassStats => !('error' in s));
        return [
          c,
          {
            passes: ps,
            fps_avg: median(ok.map((s) => s.fps_avg)),
            low1_fps: median(ok.map((s) => s.low1_fps)),
          },
        ];
      }),
    ),
  };
  await fs.writeFile(path.join(out, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`);
  process.stdout.write(`${JSON.stringify(summary.clients, null, 2)}\nresults: ${out}\n`);
}

if (import.meta.main) {
  main().catch((e) => {
    process.stderr.write(`${e instanceof Error ? (e.stack ?? e.message) : errorMessage(e)}\n`);
    process.exit(1);
  });
}
