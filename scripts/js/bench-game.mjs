#!/usr/bin/env node
// Frame-rate comparison in a real game (default Brookhaven RP) between charon and Sober.
//
//   bench-game.mjs [options]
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
import { fileURLToPath } from 'node:url';
import { collect } from './bench/env.mjs';
import { forceWindowSize } from './bench/kwin.mjs';
import { exists, median, round, sleep, startProcess, stateDir, timestamp, tryRun } from './bench/util.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const SOBER = 'org.vinegarhq.Sober';
const MANGO_REF = 'org.freedesktop.Platform.VulkanLayer.MangoHud';

function parseArgs(argv) {
  const opts = { place: '4924922222', clients: 'charon,sober', passes: 3, seconds: 150, measure: 60, size: '1920x1080', position: '0,0', 'charon-arg': [], 'charon-env': [] };
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i].replace(/^--/, '');
    if (Array.isArray(opts[k])) opts[k].push(argv[++i]);
    else opts[k] = argv[++i];
  }
  const [w, h] = opts.size.split('x').map(Number);
  const [x, y] = opts.position.split(',').map(Number);
  return { ...opts, pos: { x, y }, passes: Number(opts.passes), seconds: Number(opts.seconds), measure: Number(opts.measure), w, h };
}

// The MangoHud extension's files on the host (user or system installation).
async function mangoDir() {
  for (const base of [path.join(os.homedir(), '.local/share/flatpak'), '/var/lib/flatpak']) {
    const root = path.join(base, 'runtime', MANGO_REF, 'x86_64');
    for (const branch of await fs.readdir(root).catch(() => [])) {
      const files = path.join(root, branch, 'active/files');
      if (await exists(path.join(files, 'lib/x86_64-linux-gnu/libMangoHud.so'))) return files;
    }
  }
  throw new Error(`${MANGO_REF} is not installed (flatpak install --user flathub ${MANGO_REF}//<Sober's runtime branch>)`);
}

// A layer manifest pointing at the extension's library by its host path.
async function hostLayerDir(files, dir) {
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
const mangoConfig = (folder, seconds) =>
  `fps_only,output_folder=${folder},autostart_log=1,log_interval=0,log_duration=${seconds - 4}`;

async function cookiePath() {
  const common = await tryRun('git', ['-C', ROOT, 'rev-parse', '--path-format=absolute', '--git-common-dir']);
  for (const p of [path.join(ROOT, '.secrets/roblosecurity'), common && path.join(path.dirname(common), '.secrets/roblosecurity')]) {
    if (p && (await exists(p))) return p;
  }
  throw new Error('.secrets/roblosecurity is missing (run `just secret-set`)');
}

async function runCharon(opts, passDir, layerDir) {
  const cache = process.env.CHARON_BENCH_CACHE || path.join(ROOT, '.cache');
  const args = [
    'run', '--window', '--cache', cache, '--cookie-file', await cookiePath(),
    '--place', opts.place, '--seconds', String(opts.seconds),
    '--window-size', `${opts.w}x${opts.h}`, '--present-mode', 'immediate',
    '--mute', '--max-fps', '240', '--timeline', path.join(passDir, 'timeline.jsonl'),
    ...opts['charon-arg'],
  ];
  const env = { MANGOHUD: '1', VK_ADD_IMPLICIT_LAYER_PATH: layerDir, MANGOHUD_CONFIG: mangoConfig(passDir, opts.seconds) };
  for (const kv of opts['charon-env']) {
    const i = kv.indexOf('=');
    env[kv.slice(0, i)] = kv.slice(i + 1);
  }
  const bin = opts.bin ?? path.join(ROOT, 'target/profiling/charon-player');
  const proc = startProcess(bin, args, { logPath: path.join(passDir, 'client.log'), env, cwd: ROOT });
  await Promise.race([proc.wait(), sleep((opts.seconds + 60) * 1000)]);
  await proc.kill();
}

async function runSober(opts, passDir) {
  const link = `roblox://experiences/start?placeId=${opts.place}`;
  const args = ['run', '--env=MANGOHUD=1', `--env=MANGOHUD_CONFIG=${mangoConfig(passDir, opts.seconds)}`, `--filesystem=${passDir}`, SOBER, link];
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
async function readFrames(dir) {
  // A pass can leave more than one log (MangoHud's Shift+F2 toggles logging); take the longest.
  let csv = null;
  let size = -1;
  for (const f of await fs.readdir(dir)) {
    if (!f.endsWith('.csv') || f.endsWith('_summary.csv')) continue;
    const s = (await fs.stat(path.join(dir, f))).size;
    if (s > size) [csv, size] = [f, s];
  }
  if (!csv) return null;
  const lines = (await fs.readFile(path.join(dir, csv), 'utf8')).split('\n');
  const head = lines.findIndex((l) => l.startsWith('fps,'));
  const cols = lines[head].split(',');
  const ft = cols.indexOf('frametime');
  const frames = [];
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
// low: 1000 / mean frame time of the slowest 1 % of frames (docs/benchmark-methodology.md).
function stats(frames, measure) {
  const end = frames.at(-1).t - 10;
  const win = frames.filter((f) => f.t > end - measure && f.t <= end);
  const total = win.reduce((s, f) => s + f.ms, 0);
  const sorted = win.map((f) => f.ms).sort((a, b) => b - a);
  const slow = sorted.slice(0, Math.max(1, Math.floor(sorted.length / 100)));
  return {
    frames: win.length,
    fps_avg: round((win.length * 1000) / total),
    low1_fps: round(1000 / (slow.reduce((s, v) => s + v, 0) / slow.length)),
    p50_ms: round(sorted[Math.floor(sorted.length / 2)], 3),
    max_ms: round(sorted[0], 2),
    logged_s: round(frames.at(-1).t, 1),
  };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const clients = opts.clients.split(',');
  const out = opts.out ?? path.join(stateDir(), `${timestamp()}-game`);
  await fs.mkdir(out, { recursive: true });
  const files = await mangoDir();
  const layerDir = await hostLayerDir(files, path.join(out, 'layer'));
  const env = await collect({ root: ROOT });
  const passes = Object.fromEntries(clients.map((c) => [c, []]));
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
      let s = frames && frames.length ? stats(frames, opts.measure) : { error: 'no MangoHud log' };
      if (!s.error && s.logged_s < opts.measure + 15) s = { error: `MangoHud log cut short (${s.logged_s} s)` };
      passes[client].push(s);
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
        const ok = ps.filter((s) => !s.error);
        return [c, { passes: ps, fps_avg: median(ok.map((s) => s.fps_avg)), low1_fps: median(ok.map((s) => s.low1_fps)) }];
      }),
    ),
  };
  await fs.writeFile(path.join(out, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`);
  process.stdout.write(`${JSON.stringify(summary.clients, null, 2)}\nresults: ${out}\n`);
}

main().catch((e) => {
  process.stderr.write(`${e.stack ?? e}\n`);
  process.exit(1);
});
