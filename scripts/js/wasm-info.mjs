import fs from 'fs';
const buf = fs.readFileSync(process.argv[2]);
const m = new WebAssembly.Module(buf);
const imps = WebAssembly.Module.imports(m), exps = WebAssembly.Module.exports(m);
const byMod = {}; for (const i of imps) (byMod[i.module] ??= []).push(`${i.name}:${i.kind}`);
console.log('IMPORTS', imps.length); for (const [k,v] of Object.entries(byMod)) console.log(k, v.length, '\n  ', v.join(' '));
console.log('EXPORTS', exps.length, '\n  ', exps.map(e=>`${e.name}:${e.kind}`).join(' '));
// custom sections
console.log('CUSTOM', ['name','target_features','producers','.debug_info','sourceMappingURL','external_debug_info','emscripten_metadata'].map(n=>`${n}=${WebAssembly.Module.customSections(m,n).length}`).join(' '));
for (const n of ['target_features','producers']) for (const s of WebAssembly.Module.customSections(m,n)) console.log(n, Buffer.from(s).toString('latin1').replace(/[^\x20-\x7e]/g,'|'));
