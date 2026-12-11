#!/usr/bin/env bun
// Print the imports, exports and custom sections of a WebAssembly module.
//
//   wasm-info.ts PATH
import { usage } from '../lib/cli.ts';

const file = process.argv[2];
if (!file || file === '--help') usage(import.meta.path, file ? 0 : 2);

const m = new WebAssembly.Module(await Bun.file(file).arrayBuffer());
const imps = WebAssembly.Module.imports(m);
const exps = WebAssembly.Module.exports(m);
const byMod: Record<string, string[]> = {};
for (const i of imps) (byMod[i.module] ??= []).push(`${i.name}:${i.kind}`);
console.log('IMPORTS', imps.length);
for (const [k, v] of Object.entries(byMod)) console.log(k, v.length, '\n  ', v.join(' '));
console.log('EXPORTS', exps.length, '\n  ', exps.map((e) => `${e.name}:${e.kind}`).join(' '));
const sections = [
  'name',
  'target_features',
  'producers',
  '.debug_info',
  'sourceMappingURL',
  'external_debug_info',
  'emscripten_metadata',
];
console.log('CUSTOM', sections.map((n) => `${n}=${WebAssembly.Module.customSections(m, n).length}`).join(' '));
for (const n of ['target_features', 'producers'])
  for (const s of WebAssembly.Module.customSections(m, n))
    console.log(
      n,
      Buffer.from(s)
        .toString('latin1')
        .replace(/[^\x20-\x7e]/g, '|'),
    );
