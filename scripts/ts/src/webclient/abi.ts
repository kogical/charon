#!/usr/bin/env bun
// Fingerprint a web client build and compare it with compat/baseline.json, or make it the
// baseline (see docs/webclient/version-drift.md).
//
//   abi.ts check [version-<hash>]      write a Markdown report next to the build
//   abi.ts baseline [version-<hash>]   update compat/baseline.json and compat/versions.json
//
// The version defaults to the current production upload.
import path from 'node:path';
import { ROOT, usage } from '../lib/cli.ts';
import { currentVersion, fetchWebclient } from './fetch.ts';

const [mode, arg] = process.argv.slice(2);
if (mode === '--help') usage(import.meta.path, 0);
if (mode !== 'check' && mode !== 'baseline') usage(import.meta.path);

// The human version is only known for the production build.
const current = arg ? null : await currentVersion();
const upload = arg || current!.upload;
const dir = await fetchWebclient(upload);
const build = [
  '--wasm',
  path.join(dir, 'WebClient.wasm'),
  '--js',
  path.join(dir, 'WebClient.js'),
  '--version',
  upload,
  ...(current ? ['--client-version', current.version] : []),
];
const cargo = ['cargo', 'run', '-q', '--release', '-p', 'charon-abi', '--'];
const run = (args: string[]) =>
  Bun.spawn([...cargo, ...args], { cwd: ROOT, stdio: ['inherit', 'inherit', 'inherit'] }).exited;

if (mode === 'check') {
  const report = path.join(dir, 'abi-report.md');
  const code = await run(['check', ...build, '--report', report]);
  console.log(`report: ${path.relative(ROOT, report)}`);
  process.exit(code);
} else {
  const code = await run(['baseline', ...build, '--date', new Date().toISOString().slice(0, 10)]);
  if (code === 0)
    console.log('updated compat/baseline.json and compat/versions.json; commit them with the host changes');
  process.exit(code);
}
