#!/usr/bin/env bun
// Freedesktop icons and desktop entries for Charon, rendered from assets/brand/ into .cache/icons/,
// and optionally installed into $XDG_DATA_HOME (~/.local/share) so Wayland compositors match the
// window's app_id (`com.kogical.charon`) to the Charon icon. Linux only.
//
//   icons.ts [build]    render into .cache/icons/
//   icons.ts install    build, then install for this user
//   icons.ts uninstall  remove what install put there
import { copyFile, mkdir, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { die, have, installFile, linuxOnly, ROOT, usage } from '../lib/cli.ts';

export const APP_ID = 'com.kogical.charon';
const PLAYER_APP_ID = 'com.kogical.charon.player';
const LEGACY_MANAGER_APP_ID = 'com.kogical.charon.manager';
export const ICON_SIZES = [16, 24, 32, 48, 64, 96, 128, 256, 512];
const SRC_SVG = path.join(ROOT, 'assets/brand/charon-app-icon-squircle.svg');
export const ICONS_OUT = path.join(ROOT, '.cache/icons');
const DATA_DIR = process.env.XDG_DATA_HOME || path.join(os.homedir(), '.local/share');

const quiet = async (cmd: string[]) => {
  await Bun.spawn(cmd, { stdout: 'ignore', stderr: 'ignore' }).exited;
};

async function renderPng(size: number, dst: string) {
  const s = String(size);
  let cmd: string[];
  if (have('rsvg-convert')) cmd = ['rsvg-convert', '-w', s, '-h', s, SRC_SVG, '-o', dst];
  else if (have('inkscape'))
    cmd = [
      'inkscape',
      '--export-type=png',
      `--export-width=${s}`,
      `--export-height=${s}`,
      `--export-filename=${dst}`,
      SRC_SVG,
    ];
  else if (have('magick'))
    cmd = ['magick', '-background', 'none', '-density', '384', SRC_SVG, '-resize', `${s}x${s}`, dst];
  else die('need rsvg-convert (librsvg), inkscape, or magick (ImageMagick) to render PNG icons');
  if ((await Bun.spawn(cmd, { stdout: 'ignore', stderr: 'inherit' }).exited) !== 0) die(`${cmd[0]} failed for ${dst}`);
}

const desktopEntry = (fields: Record<string, string>) =>
  `[Desktop Entry]\n${Object.entries(fields)
    .map(([k, v]) => `${k}=${v}`)
    .join('\n')}\n`;

/** Render the icons and desktop entries into .cache/icons/. */
export async function buildIcons(): Promise<void> {
  if (!(await Bun.file(SRC_SVG).exists())) die(`missing ${SRC_SVG}`);
  await mkdir(path.join(ICONS_OUT, 'hicolor/scalable/apps'), { recursive: true });
  await mkdir(path.join(ICONS_OUT, 'applications'), { recursive: true });
  await copyFile(SRC_SVG, path.join(ICONS_OUT, `hicolor/scalable/apps/${APP_ID}.svg`));
  for (const sz of ICON_SIZES) {
    const dir = path.join(ICONS_OUT, `hicolor/${sz}x${sz}/apps`);
    await mkdir(dir, { recursive: true });
    await renderPng(sz, path.join(dir, `${APP_ID}.png`));
  }
  const desktop = path.join(ICONS_OUT, `applications/${APP_ID}.desktop`);
  await Bun.write(
    desktop,
    desktopEntry({
      Type: 'Application',
      Name: 'Charon',
      Comment: "Run Roblox's official web client natively",
      Exec: `${process.env.CHARON_EXEC || 'charon'} %u`,
      Icon: APP_ID,
      Terminal: 'false',
      Categories: 'Game;',
      StartupNotify: 'false',
      StartupWMClass: APP_ID,
      MimeType: 'x-scheme-handler/roblox-player;x-scheme-handler/roblox;',
    }),
  );
  const playerDesktop = path.join(ICONS_OUT, `applications/${PLAYER_APP_ID}.desktop`);
  await Bun.write(
    playerDesktop,
    desktopEntry({
      Type: 'Application',
      Name: 'Charon Player',
      Comment: 'Charon game window',
      Exec: process.env.CHARON_PLAYER_EXEC || 'charon-player',
      Icon: APP_ID,
      NoDisplay: 'true',
      Terminal: 'false',
      Categories: 'Game;',
      StartupNotify: 'false',
      StartupWMClass: PLAYER_APP_ID,
    }),
  );
  if (have('desktop-file-validate')) {
    for (const f of [desktop, playerDesktop]) {
      if ((await Bun.spawn(['desktop-file-validate', f], { stdio: ['ignore', 'inherit', 'inherit'] }).exited) !== 0)
        die(`${f} is not a valid desktop entry`);
    }
  }
  console.log(`Built icons and desktop entries in ${ICONS_OUT}`);
}

// Rebuild the icon and desktop-entry caches desktops read, where the tools exist.
async function refreshCaches() {
  const hicolor = path.join(DATA_DIR, 'icons/hicolor');
  const apps = path.join(DATA_DIR, 'applications');
  if (have('gtk-update-icon-cache')) {
    const index = await Bun.file(path.join(hicolor, 'index.theme')).exists();
    await quiet(['gtk-update-icon-cache', '-f', '-t', ...(index ? [] : ['--ignore-theme-index']), hicolor]);
  }
  if (have('update-desktop-database')) await quiet(['update-desktop-database', apps]);
  if (have('kbuildsycoca6')) await quiet(['kbuildsycoca6', '--noincremental']);
}

// Every file install puts in place, as [source in .cache/icons, destination].
const installed = (): [string, string][] => [
  [`hicolor/scalable/apps/${APP_ID}.svg`, `icons/hicolor/scalable/apps/${APP_ID}.svg`],
  ...ICON_SIZES.map((sz): [string, string] => [
    `hicolor/${sz}x${sz}/apps/${APP_ID}.png`,
    `icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png`,
  ]),
  [`applications/${APP_ID}.desktop`, `applications/${APP_ID}.desktop`],
  [`applications/${PLAYER_APP_ID}.desktop`, `applications/${PLAYER_APP_ID}.desktop`],
];

async function install() {
  await buildIcons();
  for (const [src, dst] of installed()) await installFile(path.join(ICONS_OUT, src), path.join(DATA_DIR, dst), 0o644);
  await rm(path.join(DATA_DIR, `applications/${LEGACY_MANAGER_APP_ID}.desktop`), { force: true });
  if (have('xdg-mime')) {
    for (const scheme of ['roblox-player', 'roblox'])
      await quiet(['xdg-mime', 'default', `${APP_ID}.desktop`, `x-scheme-handler/${scheme}`]);
  }
  await refreshCaches();
  console.log(`Installed ${APP_ID} icons and desktop entries to ${DATA_DIR}`);
}

async function uninstall() {
  for (const [, dst] of installed()) await rm(path.join(DATA_DIR, dst), { force: true });
  await rm(path.join(DATA_DIR, `applications/${LEGACY_MANAGER_APP_ID}.desktop`), { force: true });
  await refreshCaches();
  console.log(`Removed ${APP_ID} icons and desktop entries from ${DATA_DIR}`);
}

if (import.meta.main) {
  const cmd = process.argv[2] ?? 'build';
  if (cmd === '--help') usage(import.meta.path, 0);
  linuxOnly('icons');
  if (cmd === 'build') await buildIcons();
  else if (cmd === 'install') await install();
  else if (cmd === 'uninstall') await uninstall();
  else usage(import.meta.path);
}
