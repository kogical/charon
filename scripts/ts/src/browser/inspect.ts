#!/usr/bin/env bun
// Open a URL in the debug Chrome (`just chrome`, CDP on :9222), wait, then print the page state
// and its console, failed requests and navigations, and save a screenshot.
//
//   inspect.ts URL OUT_PNG [WAIT_MS]   URL `-` keeps the current page (default wait 20000)
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { die, usage } from '../lib/cli.ts';

const [url, out, waitMs = '20000'] = process.argv.slice(2);
if (url === '--help') usage(import.meta.path, 0);
if (!url || !out) usage(import.meta.path);

type CdpMessage = { id?: number; method?: string; params?: any; result?: any };

const tabs = (await fetch('http://localhost:9222/json')
  .then((r) => r.json())
  .catch(() => die('no debug Chrome on :9222 (run `just chrome`)'))) as {
  type: string;
  webSocketDebuggerUrl: string;
}[];
const tab = tabs.find((t) => t.type === 'page');
if (!tab) die('the debug Chrome has no open page');

const ws = new WebSocket(tab.webSocketDebuggerUrl);
let id = 0;
const pending = new Map<number, (m: CdpMessage) => void>();
const logs: string[] = [];
ws.addEventListener('message', (e) => {
  const m: CdpMessage = JSON.parse(String(e.data));
  const p = m.params;
  const waiter = m.id ? pending.get(m.id) : undefined;
  if (m.id && waiter) {
    waiter(m);
    pending.delete(m.id);
  } else if (m.method === 'Runtime.consoleAPICalled')
    logs.push(
      `[console.${p.type}] ${p.args.map((a: { value?: unknown; description?: string }) => a.value ?? a.description).join(' ')}`,
    );
  else if (m.method === 'Runtime.exceptionThrown')
    logs.push(`[exception] ${p.exceptionDetails.exception?.description}`);
  else if (m.method === 'Network.loadingFailed') logs.push(`[netfail] ${p.errorText} ${p.requestId}`);
  else if (m.method === 'Network.responseReceived' && p.response.status >= 400)
    logs.push(`[http ${p.response.status}] ${p.response.url}`);
  else if (m.method === 'Page.frameNavigated' && !p.frame.parentId) logs.push(`[nav] ${p.frame.url}`);
});
await new Promise((r) => ws.addEventListener('open', r, { once: true }));
const send = (method: string, params: object = {}) =>
  new Promise<CdpMessage>((r) => {
    const i = ++id;
    pending.set(i, r);
    ws.send(JSON.stringify({ id: i, method, params }));
  });

await send('Page.enable');
await send('Runtime.enable');
await send('Network.enable');
if (url !== '-') await send('Page.navigate', { url });
await Bun.sleep(Number(waitMs));
const ev = await send('Runtime.evaluate', {
  returnByValue: true,
  expression: `({url: location.href, title: document.title, canvases: [...document.querySelectorAll('canvas')].map(c=>({w:c.width,h:c.height,ctx: c.getContext && 'x'})), iframes: [...document.querySelectorAll('iframe')].map(f=>f.src), text: document.body?.innerText.slice(0,1500)})`,
});
console.log(JSON.stringify(ev.result.result.value, null, 2));
const shot = await send('Page.captureScreenshot', { format: 'png' });
await mkdir(path.dirname(path.resolve(out)), { recursive: true });
await Bun.write(out, Buffer.from(shot.result.data, 'base64'));
console.log(logs.slice(0, 80).join('\n'));
ws.close();
