#!/usr/bin/env bun
// The .ROBLOSECURITY login cookie file (see docs/dev/running.md). The value is never printed,
// logged or put on a command line: it goes from the file or prompt straight into the request.
//
//   secret.ts set FILE           prompt for the cookie (hidden input) and store it, mode 0600
//   secret.ts check FILE         check it against users.roblox.com (prints the user name only)
//   secret.ts from-chrome FILE   copy it from the debug Chrome (`just chrome`, CDP on :9222)
import { chmod, mkdir, stat, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { die, usage } from '../lib/cli.ts';

const COOKIE = '.ROBLOSECURITY';

async function save(file: string, value: string): Promise<void> {
  await mkdir(path.dirname(file), { recursive: true, mode: 0o700 });
  await writeFile(file, value, { mode: 0o600 });
  await chmod(file, 0o600);
  console.log(`saved ${COOKIE} (${value.length} chars) to ${file}`);
}

// One line from the terminal without echoing it.
async function readHidden(prompt: string): Promise<string> {
  const stdin = process.stdin;
  if (!stdin.isTTY) die('secret set needs a terminal');
  process.stderr.write(prompt);
  stdin.setRawMode(true);
  stdin.resume();
  let value = '';
  try {
    for await (const chunk of stdin) {
      for (const ch of String(chunk)) {
        if (ch === '\r' || ch === '\n') return value;
        if (ch === '\u0003') die('cancelled', 130);
        if (ch === '\u007f' || ch === '\b') value = value.slice(0, -1);
        else value += ch;
      }
    }
    return value;
  } finally {
    stdin.setRawMode(false);
    stdin.pause();
    process.stderr.write('\n');
  }
}

async function set(file: string) {
  const value = (await readHidden(`Paste ${COOKIE} value (input hidden): `)).trim();
  if (!value) die('empty, nothing saved');
  await save(file, value);
}

async function check(file: string) {
  const f = Bun.file(file);
  if (!(await f.exists()) || f.size === 0)
    die(`missing ${file}: run \`just secret-from-chrome\` (or \`just secret-set\`)`);
  // Windows has no Unix permission bits to check.
  if (process.platform !== 'win32') {
    const mode = (await stat(file)).mode & 0o777;
    if (mode !== 0o600) process.stderr.write(`warning: ${file} has mode ${mode.toString(8)}, expected 600\n`);
  }
  const cookie = (await f.text()).trim().replace(/^\.ROBLOSECURITY=/, '');
  const res = await fetch('https://users.roblox.com/v1/users/authenticated', {
    headers: { cookie: `${COOKIE}=${cookie}` },
  });
  if (!res.ok) die(`invalid (HTTP ${res.status})`);
  const user = (await res.json()) as { id: number; name: string };
  console.log(`valid: user ${user.name} (id ${user.id})`);
}

async function fromChrome(file: string) {
  const version = await fetch('http://localhost:9222/json/version')
    .then((r) => r.json() as Promise<{ webSocketDebuggerUrl: string }>)
    .catch(() => die('no debug Chrome on :9222 (run `just chrome` and log in first)'));
  const ws = new WebSocket(version.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', () => reject(new Error('CDP websocket failed')), { once: true });
  });
  const reply = await new Promise<{ result?: { cookies?: { name: string; domain: string; value: string }[] } }>(
    (resolve) => {
      ws.addEventListener('message', (e) => resolve(JSON.parse(String(e.data))), { once: true });
      ws.send(JSON.stringify({ id: 1, method: 'Storage.getCookies' }));
    },
  );
  ws.close();
  const c = (reply.result?.cookies ?? []).find((k) => k.name === COOKIE && k.domain.endsWith('roblox.com'));
  if (!c) die(`no ${COOKIE} cookie in the debug Chrome: log in there first`);
  await save(file, c.value);
}

const [cmd, file] = process.argv.slice(2);
if (cmd === '--help') usage(import.meta.path, 0);
if (!file) usage(import.meta.path);
if (cmd === 'set') await set(file);
else if (cmd === 'check') await check(file);
else if (cmd === 'from-chrome') await fromChrome(file);
else usage(import.meta.path);
