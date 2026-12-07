// Turn raw passes (STYX events per pass) into a per-client median summary and a Markdown report.
import { geomean, median, round } from './util.mjs';

// Scenes reported on their own, outside the overall score (as in the place itself).
const UNSCORED = new Set(['replication', 'luau']);
const FRAME_FIELDS = ['fps_avg', 'low1_fps', 'p50_ms', 'p99_ms', 'max_ms'];
const REPLICATION_FIELDS = [
  'payload_kbps',
  'data_recv_kbps',
  'physics_recv_kbps',
  'reliable_events_per_s',
  'unreliable_per_s',
  'unreliable_loss_pct',
  'unreliable_out_of_order_pct',
  'property_changes_per_s',
  'attribute_changes_per_s',
  'network_ping_ms',
];

const sceneKey = (r) => (r.variant && r.variant !== 'default' ? `${r.scene} ${r.variant}` : r.scene);

// One pass's events → what the report needs from it.
export function digestPass(events) {
  const hello = events.find((e) => e.event === 'hello') ?? null;
  const scenes = {};
  const luau = {};
  for (const e of events) {
    if (e.event === 'scene_result') scenes[sceneKey(e)] = e;
    if (e.event === 'luau_result') luau[`${e.group}.${e.name}`] = e.ops_per_s;
  }
  return {
    complete: events.some((e) => e.event === 'done'),
    hello,
    scenes,
    luau,
    fps_series: events.find((e) => e.event === 'fps_series')?.fps ?? null,
  };
}

// Median over passes of every metric, per client.
export function summarizeClient(passes) {
  const ok = passes.filter((p) => p.digest.complete);
  const keys = [...new Set(ok.flatMap((p) => Object.keys(p.digest.scenes)))];
  const scenes = {};
  for (const k of keys) {
    const rows = ok.map((p) => p.digest.scenes[k]).filter(Boolean);
    const s = { passes: rows.length };
    for (const f of FRAME_FIELDS) s[f] = round(median(rows.map((r) => r[f])), f.endsWith('_ms') ? 3 : 2);
    s.draw_calls = round(median(rows.map((r) => r.stats?.draw_calls)), 0);
    if (rows.some((r) => r.metrics)) {
      s.metrics = {};
      for (const f of REPLICATION_FIELDS) s.metrics[f] = round(median(rows.map((r) => r.metrics?.[f])), 1);
    }
    scenes[k] = s;
  }
  const luauKeys = [...new Set(ok.flatMap((p) => Object.keys(p.digest.luau)))];
  const luau = {};
  for (const k of luauKeys) luau[k] = round(median(ok.map((p) => p.digest.luau[k])), 0);
  // Score from the medians: geomean over scored scenes of each scene's variant geomean.
  const byScene = {};
  for (const [k, s] of Object.entries(scenes)) {
    const scene = k.split(' ')[0];
    if (!UNSCORED.has(scene)) (byScene[scene] ??= []).push(s.fps_avg);
  }
  const sceneFps = Object.fromEntries(Object.entries(byScene).map(([k, v]) => [k, round(geomean(v))]));
  const hello = ok[0]?.digest.hello ?? passes.find((p) => p.digest.hello)?.digest.hello ?? null;
  return {
    passes_ok: ok.length,
    passes_total: passes.length,
    client_version: hello?.client_version ?? null,
    quality: hello?.quality ?? null,
    resolution: hello?.resolution ?? null,
    standard: hello ? hello.standard !== false : null,
    suite_version: hello?.suite_version ?? null,
    warm_start_s: round(median(passes.map((p) => p.hello_s)), 1),
    scenes,
    scene_fps: sceneFps,
    score: round(geomean(Object.values(sceneFps))),
    luau,
  };
}

const cell = (v, suffix = '') => (v === null || v === undefined ? '–' : `${v}${suffix}`);

export function markdown(summary) {
  const clients = Object.keys(summary.clients);
  const lines = [];
  const mode = summary.mode;
  lines.push(`# Styx cross-client results — ${summary.date}`);
  lines.push('');
  lines.push(
    `${mode.size.w}×${mode.size.h}, ${mode.vsync ? 'vsync' : 'uncapped'}, ${mode.gamescope ? 'in gamescope' : '**not in gamescope (non-standard)**'}, median of ${summary.passes} passes (after ${summary.warmup ? 'one discarded warm-up launch' : 'no warm-up launch'}). Suite version ${summary.suite_version ?? '?'}${summary.standard ? '' : ', **non-standard parameters**'}. See [the methodology](../../../docs/benchmark-methodology.md).`,
  );
  lines.push('');
  const header = (cols) => [`| ${cols.join(' | ')} |`, `|${cols.map(() => '---').join('|')}|`];
  lines.push('## Frame rate');
  lines.push('');
  lines.push('Average FPS (1 % low). The score is the geometric mean over `town`, `geometry`, `effects` and `physics`.');
  lines.push('');
  // † marks a client whose engine frame cap stayed on (see the Clients table).
  const label = (c) => `${c}${summary.clients[c].capped ? ' †' : ''}`;
  const anyCapped = clients.some((c) => summary.clients[c].capped);
  if (anyCapped)
    lines.push("† The engine's own frame cap was not lifted for this client, so its FPS can't go above it. Heavy scenes still compare.", '');
  lines.push(...header(['Scene', ...clients.map(label)]));
  const sceneKeys = [...new Set(clients.flatMap((c) => Object.keys(summary.clients[c].scenes)))].filter(
    (k) => !k.startsWith('replication'),
  );
  lines.push(`| **Score** | ${clients.map((c) => `**${cell(summary.clients[c].score)}**`).join(' | ')} |`);
  for (const k of sceneKeys) {
    lines.push(
      `| ${k} | ${clients
        .map((c) => {
          const s = summary.clients[c].scenes[k];
          return s ? `${cell(s.fps_avg)} (${cell(s.low1_fps)})` : '–';
        })
        .join(' | ')} |`,
    );
  }
  lines.push('');
  lines.push('## Frame time (p99 / max, ms)');
  lines.push('');
  lines.push(...header(['Scene', ...clients.map(label)]));
  for (const k of [...sceneKeys, ...['replication light', 'replication heavy']]) {
    if (!clients.some((c) => summary.clients[c].scenes[k])) continue;
    lines.push(
      `| ${k} | ${clients
        .map((c) => {
          const s = summary.clients[c].scenes[k];
          return s ? `${cell(s.p99_ms)} / ${cell(s.max_ms)}` : '–';
        })
        .join(' | ')} |`,
    );
  }
  const repKeys = ['replication light', 'replication heavy'].filter((k) => clients.some((c) => summary.clients[c].scenes[k]));
  if (repKeys.length) {
    lines.push('');
    lines.push('## Replication');
    lines.push('');
    lines.push(
      'Client-side cost of sustained replication, not network latency. Ping is context only (it depends on the server region and the connection).',
    );
    lines.push('');
    lines.push(...header(['Tier', 'Client', 'FPS (1 % low)', 'p99 ms', 'Payload KB/s', 'Stats received KB/s', 'Unreliable lost %', 'Ping ms (context)']));
    for (const k of repKeys) {
      for (const c of clients) {
        const s = summary.clients[c].scenes[k];
        if (!s) continue;
        const m = s.metrics ?? {};
        lines.push(
          `| ${k.split(' ')[1]} | ${label(c)} | ${cell(s.fps_avg)} (${cell(s.low1_fps)}) | ${cell(s.p99_ms)} | ${cell(m.payload_kbps)} | ${cell(m.data_recv_kbps)} | ${cell(m.unreliable_loss_pct)} | ${cell(m.network_ping_ms)} |`,
        );
      }
    }
  }
  const groups = ['alloc', 'sched', 'bridge', 'compute'];
  if (clients.some((c) => Object.keys(summary.clients[c].luau).length)) {
    lines.push('');
    lines.push('## Luau (geometric mean ops/s per group)');
    lines.push('');
    lines.push(...header(['Group', ...clients]));
    for (const g of groups) {
      lines.push(
        `| ${g} | ${clients
          .map((c) => {
            const vals = Object.entries(summary.clients[c].luau)
              .filter(([k]) => k.startsWith(`${g}.`))
              .map(([, v]) => v);
            const gm = geomean(vals);
            return gm ? Math.round(gm).toLocaleString('en-US') : '–';
          })
          .join(' | ')} |`,
      );
    }
  }
  lines.push('');
  lines.push('## Clients');
  lines.push('');
  lines.push(...header(['Client', 'Version', 'Engine version', 'Passes', 'Warm start (launch → hello, s)', 'Quality', 'Notes']));
  for (const c of clients) {
    const s = summary.clients[c];
    lines.push(
      `| ${label(c)} | ${cell(s.host_version)} | ${cell(s.client_version)} | ${s.passes_ok}/${s.passes_total} | ${cell(s.warm_start_s)} | ${cell(s.quality)} | ${s.notes?.join('; ') || ''} |`,
    );
  }
  const env = summary.env;
  lines.push('');
  lines.push('## Machine');
  lines.push('');
  lines.push(`- CPU: ${env.cpu?.model ?? '?'} (${env.cpu?.threads ?? '?'} threads), ${env.memory_gib ?? '?'} GiB`);
  for (const g of env.gpus ?? []) lines.push(`- GPU: ${g.name ?? '?'} — ${g.driver ?? '?'} ${g.driver_info ?? ''}`.trimEnd());
  lines.push(`- Kernel ${env.kernel}, ${env.distro ?? '?'}, ${env.session?.desktop ?? '?'} (${env.session?.type ?? '?'})`);
  lines.push(`- gamescope: ${env.gamescope ?? 'not used'}; charon commit ${env.charon_commit ?? '?'}`);
  lines.push('');
  return lines.join('\n');
}
