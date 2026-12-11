#!/usr/bin/env bun
// Download a web client build (engine, glue and loaders) into .cache/webclient/<version>/.
//
//   fetch.ts [version-<hash>]   default: the current production upload
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { die, ROOT, usage } from '../lib/cli.ts';

const FILES = ['WebClient.js', 'WebClient.wasm', 'WebClient.fsindex.txt', 'WasmPlayer.js', 'audio-processor-fast.js'];

export interface ClientVersion {
  /** The upload hash, `version-…`. */
  upload: string;
  /** The human version, e.g. `0.750.0.7500000`. */
  version: string;
}

/** The web client build production serves right now. */
export async function currentVersion(): Promise<ClientVersion> {
  const res = await fetch('https://clientsettings.roblox.com/v2/client-version/WebClientApp');
  if (!res.ok) die(`client-version lookup failed (HTTP ${res.status})`);
  const json = (await res.json()) as { clientVersionUpload: string; version: string };
  return { upload: json.clientVersionUpload, version: json.version };
}

/** Download `upload` (files already there are kept) and return its directory. */
export async function fetchWebclient(upload: string, log: (msg: string) => void = () => {}): Promise<string> {
  const dir = path.join(ROOT, '.cache/webclient', upload);
  const base = `https://setup.rbxcdn.com/webclient/${upload}-RobloxWebClient`;
  await mkdir(dir, { recursive: true });
  for (const f of FILES) {
    const out = Bun.file(path.join(dir, f));
    if ((await out.exists()) && out.size > 0) {
      log(`have ${f}`);
      continue;
    }
    const res = await fetch(`${base}/${f}`);
    if (!res.ok) die(`${f}: HTTP ${res.status}`);
    const bytes = await Bun.write(out, res);
    log(`got  ${f} (${bytes} bytes)`);
  }
  return dir;
}

if (import.meta.main) {
  const arg = process.argv[2];
  if (arg === '--help') usage(import.meta.path, 0);
  const upload = arg || (await currentVersion()).upload;
  console.log(await fetchWebclient(upload, (l) => console.log(l)));
}
