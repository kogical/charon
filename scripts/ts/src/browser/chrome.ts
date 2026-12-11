#!/usr/bin/env bun
// Launch Google Chrome with remote debugging on port 9222, using a copy of your own profile in
// .chrome-debug/profile (so it is logged in, but your real profile is never touched).
//
//   chrome.ts [--refresh] [URL...]   --refresh copies your real profile again first
import { cp, readdir, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { die, ROOT, usage } from '../lib/cli.ts';

const PROFILE = path.join(ROOT, '.chrome-debug/profile');

// Chrome's binary and its default profile directory on this OS.
function chrome(): { bin: string; profile: string } {
  const home = os.homedir();
  switch (process.platform) {
    case 'darwin':
      return {
        bin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
        profile: path.join(home, 'Library/Application Support/Google/Chrome'),
      };
    case 'win32': {
      const local = process.env.LOCALAPPDATA || path.join(home, 'AppData/Local');
      const programs = process.env.PROGRAMFILES || 'C:\\Program Files';
      return {
        bin: path.join(programs, 'Google/Chrome/Application/chrome.exe'),
        profile: path.join(local, 'Google/Chrome/User Data'),
      };
    }
    default:
      return {
        bin: Bun.which('google-chrome-stable') ?? Bun.which('google-chrome') ?? 'google-chrome-stable',
        profile: path.join(process.env.XDG_CONFIG_HOME || path.join(home, '.config'), 'google-chrome'),
      };
  }
}

const args = process.argv.slice(2);
if (args[0] === '--help') usage(import.meta.path, 0);
const refresh = args[0] === '--refresh';
const urls = refresh ? args.slice(1) : args;
const { bin, profile } = chrome();

if (refresh || !(await Bun.file(path.join(PROFILE, 'Local State')).exists())) {
  if (!(await Bun.file(path.join(profile, 'Local State')).exists())) die(`no Chrome profile at ${profile}`);
  await rm(PROFILE, { recursive: true, force: true });
  await cp(profile, PROFILE, { recursive: true, preserveTimestamps: true, verbatimSymlinks: true });
}
// A copied profile still holds the running browser's lock files.
for (const f of await readdir(PROFILE)) if (f.startsWith('Singleton')) await rm(path.join(PROFILE, f), { force: true });

const proc = Bun.spawn(
  [
    bin,
    '--remote-debugging-port=9222',
    `--user-data-dir=${PROFILE}`,
    '--no-first-run',
    ...(urls.length ? urls : ['about:blank']),
  ],
  { stdio: ['inherit', 'inherit', 'inherit'] },
);
process.exit(await proc.exited);
