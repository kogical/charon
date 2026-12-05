// Copy the .ROBLOSECURITY cookie from the debug Chrome (CDP :9222) into a file (mode 0600).
// Never prints the cookie value.
import fs from 'node:fs';
import path from 'node:path';

const out = process.argv[2];
if (!out) throw new Error('usage: cookie-from-chrome.mjs <out-file>');

const { webSocketDebuggerUrl } = await (await fetch('http://localhost:9222/json/version')).json();
const ws = new WebSocket(webSocketDebuggerUrl);
await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
const reply = await new Promise((r) => {
  ws.onmessage = (e) => r(JSON.parse(e.data));
  ws.send(JSON.stringify({ id: 1, method: 'Storage.getCookies' }));
});
ws.close();

const c = (reply.result?.cookies ?? []).find((c) => c.name === '.ROBLOSECURITY' && c.domain.endsWith('roblox.com'));
if (!c) { console.error('No .ROBLOSECURITY cookie in the debug Chrome. Log in there first.'); process.exit(1); }

fs.mkdirSync(path.dirname(out), { recursive: true, mode: 0o700 });
fs.writeFileSync(out, c.value, { mode: 0o600 });
fs.chmodSync(out, 0o600);
console.log(`saved .ROBLOSECURITY (${c.value.length} chars) to ${out}`);
