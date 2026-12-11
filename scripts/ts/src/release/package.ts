#!/usr/bin/env bun
// Package prebuilt `charon` and `charon-player` binaries for Linux.
//
//   package.ts deb|rpm     with nfpm (packaging/nfpm.yaml)
//   package.ts appimage    with appimagetool ($APPIMAGETOOL, default appimagetool on PATH)
//   package.ts flatpak     a single-file bundle, with flatpak-builder
//
// Environment overrides:
//   CHARON_VERSION   default: [workspace.package].version from Cargo.toml
//   CHARON_ARCH      default: this machine's (amd64/arm64 for deb and rpm, x86_64/aarch64 otherwise)
//   CHARON_BIN_DIR   default: target/release
//   CHARON_ICONS_DIR default: .cache/icons (built first if missing)
//   CHARON_DIST_DIR  default: dist
import { chmod, mkdir, mkdtemp, rm, stat, symlink } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { cargoVersion, die, have, installFile, linuxOnly, need, ROOT, usage } from '../lib/cli.ts';
import { APP_ID, buildIcons, ICON_SIZES, ICONS_OUT } from '../icons/icons.ts';

type Format = 'deb' | 'rpm' | 'appimage' | 'flatpak';

// The architecture name each packager uses: Debian-style for nfpm, kernel-style otherwise.
export function archFor(format: Format, arch: string): string {
  const debian = format === 'deb' || format === 'rpm';
  if (['x86_64', 'amd64', 'x64'].includes(arch)) return debian ? 'amd64' : 'x86_64';
  if (['aarch64', 'arm64'].includes(arch)) return debian ? 'arm64' : 'aarch64';
  return die(`unsupported arch '${arch}'`);
}

interface Ctx {
  version: string;
  arch: string;
  binDir: string;
  iconsDir: string;
  distDir: string;
}

const run = async (cmd: string[], env: Record<string, string> = {}) => {
  const p = Bun.spawn(cmd, { cwd: ROOT, env: { ...process.env, ...env }, stdio: ['inherit', 'inherit', 'inherit'] });
  if ((await p.exited) !== 0) die(`${cmd[0]} failed`);
};

async function report(file: string) {
  const mib = (await stat(file)).size / (1 << 20);
  const rel = path.relative(ROOT, file);
  console.log(`${rel.startsWith('..') ? file : rel} (${mib.toFixed(1)} MiB)`);
}

// The files every format ships, as [source, destination under `prefix`, mode].
function payload(ctx: Ctx): [string, string, number][] {
  const icons = (p: string) => path.join(ctx.iconsDir, p);
  return [
    [path.join(ctx.binDir, 'charon'), 'bin/charon', 0o755],
    [path.join(ctx.binDir, 'charon-player'), 'bin/charon-player', 0o755],
    [icons(`applications/${APP_ID}.desktop`), `share/applications/${APP_ID}.desktop`, 0o644],
    [icons(`applications/${APP_ID}.player.desktop`), `share/applications/${APP_ID}.player.desktop`, 0o644],
    [path.join(ROOT, `packaging/${APP_ID}.metainfo.xml`), `share/metainfo/${APP_ID}.metainfo.xml`, 0o644],
    [icons(`hicolor/scalable/apps/${APP_ID}.svg`), `share/icons/hicolor/scalable/apps/${APP_ID}.svg`, 0o644],
    ...ICON_SIZES.map((sz): [string, string, number] => [
      icons(`hicolor/${sz}x${sz}/apps/${APP_ID}.png`),
      `share/icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png`,
      0o644,
    ]),
  ];
}

async function nfpm(ctx: Ctx, format: 'deb' | 'rpm') {
  need(['nfpm'], 'https://nfpm.goreleaser.com');
  const vars: Record<string, string> = {
    NFPM_ARCH: ctx.arch,
    CHARON_VERSION: ctx.version,
    CHARON_BIN_DIR: ctx.binDir,
    CHARON_ICONS_DIR: ctx.iconsDir,
  };
  const config = (await Bun.file(path.join(ROOT, 'packaging/nfpm.yaml')).text()).replace(
    /\$\{(\w+)\}/g,
    (m, k: string) => vars[k] ?? m,
  );
  const tmp = await mkdtemp(path.join(os.tmpdir(), 'charon-nfpm-'));
  try {
    const cfg = path.join(tmp, 'nfpm.yaml');
    await Bun.write(cfg, config);
    await mkdir(ctx.distDir, { recursive: true });
    await run(['nfpm', 'package', '--config', cfg, '--packager', format, '--target', ctx.distDir]);
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
  for (const f of new Bun.Glob(`*.${format}`).scanSync(ctx.distDir)) await report(path.join(ctx.distDir, f));
}

// The AppImage's entry point: `--player` (or `--engine`) runs charon-player, anything else charon.
const APP_RUN = `#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:\${PATH:-}"
if [[ "\${1:-}" == "--player" || "\${1:-}" == "--engine" ]]; then
    shift
    exec "$HERE/usr/bin/charon-player" "$@"
fi
exec "$HERE/usr/bin/charon" "$@"
`;

async function appimage(ctx: Ctx) {
  const tool = process.env.APPIMAGETOOL || 'appimagetool';
  if (!have(tool) && !(await Bun.file(tool).exists()))
    die('appimagetool not found (set APPIMAGETOOL or add appimagetool to PATH)');
  const work = await mkdtemp(path.join(os.tmpdir(), 'charon-appimage-'));
  try {
    const appDir = path.join(work, 'Charon.AppDir');
    for (const [src, dst, mode] of payload(ctx)) await installFile(src, path.join(appDir, 'usr', dst), mode);
    await installFile(
      path.join(ctx.iconsDir, `applications/${APP_ID}.desktop`),
      path.join(appDir, `${APP_ID}.desktop`),
      0o644,
    );
    await installFile(
      path.join(ctx.iconsDir, `hicolor/256x256/apps/${APP_ID}.png`),
      path.join(appDir, `${APP_ID}.png`),
      0o644,
    );
    await symlink(`${APP_ID}.png`, path.join(appDir, '.DirIcon'));
    await Bun.write(path.join(appDir, 'AppRun'), APP_RUN);
    await chmod(path.join(appDir, 'AppRun'), 0o755);
    await mkdir(ctx.distDir, { recursive: true });
    const out = path.join(ctx.distDir, `Charon-${ctx.version}-${ctx.arch}.AppImage`);
    await run([tool, '--no-appstream', appDir, out], { ARCH: ctx.arch, APPIMAGE_EXTRACT_AND_RUN: '1' });
    await chmod(out, 0o755);
    await report(out);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function flatpak(ctx: Ctx) {
  need(['flatpak', 'flatpak-builder']);
  const work = await mkdtemp(path.join(os.tmpdir(), 'charon-flatpak-'));
  try {
    const manifest = path.join(work, `${APP_ID}.yml`);
    await Bun.write(manifest, Bun.file(path.join(ROOT, `packaging/flatpak/${APP_ID}.yml`)));
    const stage = path.join(work, 'stage');
    for (const [src, dst, mode] of payload(ctx)) await installFile(src, path.join(stage, dst), mode);
    await installFile(path.join(ROOT, 'LICENSE'), path.join(stage, 'LICENSE'), 0o644);
    const repo = path.join(work, 'repo');
    await run([
      'flatpak-builder',
      '--user',
      `--arch=${ctx.arch}`,
      '--force-clean',
      '--disable-rofiles-fuse',
      `--repo=${repo}`,
      path.join(work, 'build-dir'),
      manifest,
    ]);
    await mkdir(ctx.distDir, { recursive: true });
    const out = path.join(ctx.distDir, `Charon-${ctx.version}-${ctx.arch}.flatpak`);
    await run(['flatpak', 'build-bundle', `--arch=${ctx.arch}`, repo, out, APP_ID]);
    await report(out);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

if (import.meta.main) {
  const format = process.argv[2];
  if (format === '--help') usage(import.meta.path, 0);
  if (format !== 'deb' && format !== 'rpm' && format !== 'appimage' && format !== 'flatpak') usage(import.meta.path);
  linuxOnly('packaging');
  const env = process.env;
  const ctx: Ctx = {
    version: env.CHARON_VERSION || (await cargoVersion()),
    arch: archFor(format, env.CHARON_ARCH || process.arch),
    binDir: path.resolve(ROOT, env.CHARON_BIN_DIR || 'target/release'),
    iconsDir: path.resolve(ROOT, env.CHARON_ICONS_DIR || ICONS_OUT),
    distDir: path.resolve(ROOT, env.CHARON_DIST_DIR || 'dist'),
  };
  for (const bin of ['charon', 'charon-player']) {
    if (!(await Bun.file(path.join(ctx.binDir, bin)).exists()))
      die(`missing ${path.join(ctx.binDir, bin)} (build with 'cargo build --release -p charon -p charon-player')`);
  }
  if (!(await Bun.file(path.join(ctx.iconsDir, `applications/${APP_ID}.player.desktop`)).exists())) await buildIcons();
  if (format === 'deb' || format === 'rpm') await nfpm(ctx, format);
  else if (format === 'appimage') await appimage(ctx);
  else await flatpak(ctx);
}
