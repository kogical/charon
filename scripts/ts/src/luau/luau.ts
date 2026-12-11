#!/usr/bin/env bun
// Format, lint and type-check the Styx benchmark place in bench/ (see docs/bench/styx-place.md).
//
//   luau.ts fmt      stylua, writes changes
//   luau.ts check    stylua --check, selene, luau-lsp analyze (--!strict, new solver), rojo build
//   luau.ts build    rojo build to .cache/styx/styx.rbxl (for publishing)
//
// Tools are pinned in rokit.toml (`rokit install`). The Roblox type definitions for luau-lsp are
// downloaded once per luau-lsp version into .cache/luau/.
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { die, need, ROOT, usage } from '../lib/cli.ts';

const BENCH = path.join(ROOT, 'bench');
const CACHE = path.join(ROOT, '.cache/luau');
const HINT = 'install rokit (https://github.com/rojo-rbx/rokit) and run `rokit install`';

// Run a tool in bench/, inheriting the terminal; true when it exits 0.
async function run(cmd: string[]): Promise<boolean> {
  const p = Bun.spawn(cmd, { cwd: BENCH, stdio: ['inherit', 'inherit', 'inherit'] });
  return (await p.exited) === 0;
}

// Roblox global type definitions matching the pinned luau-lsp release.
async function defs(): Promise<string> {
  const rokit = Bun.TOML.parse(await Bun.file(path.join(ROOT, 'rokit.toml')).text()) as {
    tools?: Record<string, string>;
  };
  const version = rokit.tools?.['luau-lsp']?.split('@')[1];
  if (!version) die('no luau-lsp version in rokit.toml');
  const file = Bun.file(path.join(CACHE, `globalTypes-${version}.d.luau`));
  if (!(await file.exists()) || file.size === 0) {
    const url = `https://raw.githubusercontent.com/JohnnyMorganz/luau-lsp/${version}/scripts/globalTypes.d.luau`;
    const res = await fetch(url);
    if (!res.ok) die(`${url}: HTTP ${res.status}`);
    await Bun.write(file, res);
  }
  return file.name!;
}

async function check(): Promise<boolean> {
  need(['stylua', 'selene', 'luau-lsp', 'rojo'], HINT);
  const types = await defs();
  await mkdir(CACHE, { recursive: true });
  let ok = true;
  console.log('==> stylua --check');
  ok = (await run(['stylua', '--check', 'src'])) && ok;
  console.log('==> selene');
  ok = (await run(['selene', '--display-style', 'quiet', 'src'])) && ok;
  console.log('==> luau-lsp analyze');
  const sourcemap = path.join(CACHE, 'sourcemap.json');
  await Bun.$`rojo sourcemap default.project.json -o ${sourcemap}`.cwd(BENCH).quiet();
  // analyze exits non-zero on type errors but not on lint warnings, so any reported problem fails.
  const analyze =
    await Bun.$`luau-lsp analyze --flag:LuauSolverV2=true --sourcemap=${sourcemap} --defs=${types} src 2>&1`
      .cwd(BENCH)
      .nothrow()
      .text();
  const problems = analyze
    .split('\n')
    .filter((l) => l && !/^\[(INFO|WARN)\]/.test(l))
    .join('\n');
  if (problems) {
    console.log(problems);
    ok = false;
  }
  console.log('==> rojo build');
  await Bun.$`rojo build default.project.json -o ${path.join(CACHE, 'styx-check.rbxl')}`.cwd(BENCH).quiet();
  return ok;
}

const cmd = process.argv[2];
if (cmd === '--help') usage(import.meta.path, 0);
if (cmd === 'fmt') {
  need(['stylua'], HINT);
  process.exit((await run(['stylua', 'src'])) ? 0 : 1);
} else if (cmd === 'check') {
  process.exit((await check()) ? 0 : 1);
} else if (cmd === 'build') {
  need(['rojo'], HINT);
  await mkdir(path.join(ROOT, '.cache/styx'), { recursive: true });
  process.exit(
    (await run(['rojo', 'build', 'default.project.json', '-o', path.join(ROOT, '.cache/styx/styx.rbxl')])) ? 0 : 1,
  );
} else usage(import.meta.path);
