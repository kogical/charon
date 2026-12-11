#!/usr/bin/env bun
// Download the latest published Weblox client bundle (weblox-linux-x64.tar.zst from
// github.com/kingdudely/Weblox releases) into ${XDG_CACHE_HOME:-~/.cache}/charon/weblox/, for
// `just bench-compare`. Unmodified: the harness runs it as published. Linux x64 only, the one
// build Weblox publishes.
import { mkdtemp, rename, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { die, linuxOnly, need, usage } from '../lib/cli.ts';
import { webloxDir } from './harness/clients.ts';

const REPO = 'kingdudely/Weblox';
const ASSET = 'weblox-linux-x64.tar.zst';

if (process.argv[2] === '--help') usage(import.meta.path, 0);
linuxOnly('Weblox');
need(['tar', 'zstd']);

type Release = { tag_name: string; assets: { name: string; browser_download_url: string; updated_at: string }[] };
const res = await fetch(`https://api.github.com/repos/${REPO}/releases`);
if (!res.ok) die(`GitHub releases: HTTP ${res.status}`);
let found: { url: string; tag: string; updated: string } | null = null;
for (const r of (await res.json()) as Release[]) {
  const a = r.assets.find((x) => x.name === ASSET);
  if (a) {
    found = { url: a.browser_download_url, tag: r.tag_name, updated: a.updated_at };
    break;
  }
}
if (!found) die(`no release has ${ASSET}`);

const dest = webloxDir();
const tmp = await mkdtemp(path.join(os.tmpdir(), 'weblox-'));
try {
  process.stderr.write(`downloading ${ASSET} from ${found.tag} (updated ${found.updated})\n`);
  const dl = await fetch(found.url);
  if (!dl.ok) die(`download: HTTP ${dl.status}`);
  const bytes = new Uint8Array(await dl.arrayBuffer());
  const archive = path.join(tmp, ASSET);
  await Bun.write(archive, bytes);
  const staged = `${dest}.new`;
  await rm(staged, { recursive: true, force: true });
  await Bun.$`mkdir -p ${staged} && tar --zstd -xf ${archive} -C ${staged}`;
  await rm(dest, { recursive: true, force: true });
  await rename(staged, dest);
  const sha = new Bun.CryptoHasher('sha256').update(bytes).digest('hex');
  await Bun.write(path.join(dest, 'release.txt'), `${found.tag}\n${found.updated}\n${sha}\n`);
  process.stderr.write(`weblox: ${path.join(dest, 'weblox-linux-x64/weblox')}\n`);
} finally {
  await rm(tmp, { recursive: true, force: true });
}
