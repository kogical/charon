// Machine and environment metadata recorded with every cross-client run. Hostnames, user
// names and serial numbers are left out: results may be committed and shared.
import { promises as fs } from 'node:fs';
import os from 'node:os';
import { tryRun } from './util.mjs';

async function read(p) {
  return fs.readFile(p, 'utf8').catch(() => '');
}

async function cpu() {
  const info = await read('/proc/cpuinfo');
  const model = info.match(/^model name\s*:\s*(.+)$/m)?.[1]?.trim() ?? os.cpus()[0]?.model ?? null;
  return { model, threads: os.cpus().length };
}

async function distro() {
  const rel = await read('/etc/os-release');
  return rel.match(/^PRETTY_NAME="?([^"\n]+)"?$/m)?.[1] ?? null;
}

// GPUs from `vulkaninfo --summary` (name, driver, driver version), else `lspci`.
async function gpus() {
  const summary = await tryRun('vulkaninfo', ['--summary']);
  if (summary) {
    const out = [];
    for (const block of summary.split(/^GPU\d+:$/m).slice(1)) {
      const field = (k) => block.match(new RegExp(`^\\s*${k}\\s*=\\s*(.+)$`, 'm'))?.[1]?.trim() ?? null;
      out.push({
        name: field('deviceName'),
        type: field('deviceType'),
        driver: field('driverName'),
        driver_info: field('driverInfo'),
        api: field('apiVersion'),
      });
    }
    if (out.length) return out.filter((g) => g.type !== 'PHYSICAL_DEVICE_TYPE_CPU');
  }
  const lspci = await tryRun('lspci', []);
  return (lspci ?? '')
    .split('\n')
    .filter((l) => /VGA|3D controller|Display controller/.test(l))
    .map((l) => ({ name: l.replace(/^\S+\s+/, ''), type: null, driver: null, driver_info: null, api: null }));
}

export async function collect({ root }) {
  const mem = (await read('/proc/meminfo')).match(/^MemTotal:\s+(\d+) kB/m);
  return {
    cpu: await cpu(),
    gpus: await gpus(),
    memory_gib: mem ? Math.round((Number(mem[1]) / 1024 / 1024) * 10) / 10 : null,
    kernel: os.release(),
    distro: await distro(),
    session: {
      desktop: process.env.XDG_CURRENT_DESKTOP ?? null,
      type: process.env.XDG_SESSION_TYPE ?? null,
    },
    // gamescope prints its version to stderr, with colour codes.
    gamescope:
      (await tryRun('sh', ['-c', 'gamescope --version 2>&1']))
        ?.replace(/\x1b\[[0-9;]*m/g, '')
        .match(/gamescope version \S+/)?.[0] ?? null,
    node: process.version,
    charon_commit: await tryRun('git', ['-C', root, 'rev-parse', '--short=12', 'HEAD']),
  };
}

// A short, non-identifying name for the machine: CPU and first GPU model.
export function machineSlug(env) {
  const strip = (s) =>
    (s ?? 'unknown')
      .replace(/\(R\)|\(TM\)|\bProcessor\b|\bCPU\b|\b\d+-Core\b|AMD|Intel|NVIDIA|GeForce|Radeon|Graphics|\(.*?\)/gi, ' ')
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-|-$/g, '');
  return `${strip(env.cpu?.model)}_${strip(env.gpus?.[0]?.name)}`.slice(0, 60);
}
