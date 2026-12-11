// Turn raw passes (STYX events per pass) into a per-client median summary and a Markdown report.
import type { Env } from './env.ts';
import type { Size } from './kwin.ts';
import { geomean, median, round, type StyxEvent } from '../../lib/util.ts';

export interface Digest {
  complete: boolean;
  hello: StyxEvent | null;
  scenes: Record<string, StyxEvent>;
  luau: Record<string, number>;
  fps_series: number[] | null;
}

/** One finished pass as the summary sees it: its `pass.json` record plus its digest. */
export interface PassResult {
  hello_s: number | null;
  digest: Digest;
}

export interface SceneSummary {
  passes: number;
  [field: string]: number | null | Record<string, number> | undefined;
  metrics?: Record<string, number>;
}

export interface ClientSummary {
  passes_ok: number;
  passes_total: number;
  client_version: string | null;
  quality: number | null;
  resolution: string | null;
  standard: boolean | null;
  suite_version: string | null;
  warm_start_s: number | null;
  scenes: Record<string, SceneSummary>;
  scene_fps: Record<string, number | null>;
  score: number | null;
  luau: Record<string, number | null>;
  host_version?: string | null;
  capped?: boolean;
  notes?: string[];
}

export interface Summary {
  date: string;
  place: string;
  mode: { size: Size; vsync: boolean; window_rule: boolean; cold: boolean };
  passes: number;
  warmup: boolean;
  suite_version: string | null;
  standard: boolean;
  env: Env;
  clients: Record<string, ClientSummary>;
}

// Scenes reported on their own, outside the overall score (as in the place itself).
const UNSCORED = new Set(['replication', 'luau']);
const SCORED_SCENES = ['town', 'geometry', 'effects', 'physics'];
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
  // Burst variants.
  'excess_ms',
  'hitch_ms',
  'apply_ms',
  'total_ms',
  'baseline_ms',
  'bursts',
  'timed_out',
  'arrived_pct',
  'server_acked',
  'stray_events',
  'latest_event_ms',
];

const sceneKey = (r: StyxEvent): string => (r.variant && r.variant !== 'default' ? `${r.scene} ${r.variant}` : r.scene);

// One pass's events → what the report needs from it.
export function digestPass(events: StyxEvent[]): Digest {
  const hello = events.find((e) => e.event === 'hello') ?? null;
  const scenes: Record<string, StyxEvent> = {};
  const luau: Record<string, number> = {};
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
export function summarizeClient(passes: PassResult[]): ClientSummary {
  const ok = passes.filter((p) => p.digest.complete);
  const keys = [...new Set(ok.flatMap((p) => Object.keys(p.digest.scenes)))];
  const scenes: Record<string, SceneSummary> = {};
  for (const k of keys) {
    const rows = ok.map((p) => p.digest.scenes[k]).filter((r): r is StyxEvent => !!r);
    const s: SceneSummary = { passes: rows.length };
    for (const f of FRAME_FIELDS) s[f] = round(median(rows.map((r) => r[f])), f.endsWith('_ms') ? 3 : 2);
    s.draw_calls = round(median(rows.map((r) => r.stats?.draw_calls)), 0);
    for (const f of ['render_cpu_ms', 'render_gpu_ms', 'physics_step_ms', 'heartbeat_ms', 'memory_mb']) {
      const v = round(median(rows.map((r) => r.stats?.[f])), 2);
      if (v !== null) s[f] = v;
    }
    if (rows.some((r) => r.metrics)) {
      const metrics: Record<string, number> = {};
      for (const f of REPLICATION_FIELDS) {
        const v = round(median(rows.map((r) => r.metrics?.[f])), 2);
        if (v !== null) metrics[f] = v;
      }
      s.metrics = metrics;
    }
    scenes[k] = s;
  }
  const luauKeys = [...new Set(ok.flatMap((p) => Object.keys(p.digest.luau)))];
  const luau: Record<string, number | null> = {};
  for (const k of luauKeys) luau[k] = round(median(ok.map((p) => p.digest.luau[k])), 0);
  // Score from the medians: geomean over scored scenes of each scene's variant geomean.
  const byScene: Record<string, unknown[]> = {};
  for (const [k, s] of Object.entries(scenes)) {
    const scene = k.split(' ')[0]!;
    if (!UNSCORED.has(scene)) (byScene[scene] ??= []).push(s.fps_avg);
  }
  const sceneFps: Record<string, number | null> = Object.fromEntries(
    Object.entries(byScene).map(([k, v]) => [k, round(geomean(v))]),
  );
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
    score: SCORED_SCENES.every((s) => sceneFps[s] != null)
      ? round(geomean(SCORED_SCENES.map((s) => sceneFps[s])))
      : null,
    luau,
  };
}

const cell = (v: unknown, suffix = ''): string => {
  if (v === null || v === undefined) return '–';
  const text = typeof v === 'number' || typeof v === 'string' || typeof v === 'boolean' ? String(v) : JSON.stringify(v);
  return `${text}${suffix}`;
};

export function markdown(summary: Summary): string {
  const clients = Object.keys(summary.clients);
  const client = (c: string): ClientSummary => summary.clients[c]!;
  const lines: string[] = [];
  const mode = summary.mode;
  lines.push(`# Styx cross-client results — ${summary.date}`);
  lines.push('');
  lines.push(
    `${mode.size.w}×${mode.size.h}, ${mode.vsync ? 'vsync' : 'uncapped'}, ${mode.window_rule ? 'each client window forced to that size by a KWin rule' : '**window size not enforced (non-standard)**'}, median of ${summary.passes} passes (after ${summary.warmup ? 'one discarded warm-up launch' : 'no warm-up launch'}). Suite version ${summary.suite_version ?? '?'}${summary.standard ? '' : ', **non-standard parameters**'}. See [the methodology](../../../docs/bench/methodology.md).`,
  );
  lines.push('');
  const header = (cols: string[]) => [`| ${cols.join(' | ')} |`, `|${cols.map(() => '---').join('|')}|`];
  lines.push('## Frame rate');
  lines.push('');
  lines.push(
    'Average FPS (1 % low). The score is the geometric mean over `town`, `geometry`, `effects` and `physics`.',
  );
  lines.push('');
  // † marks a client whose engine frame cap stayed on (see the Clients table).
  const label = (c: string) => `${c}${client(c).capped ? ' †' : ''}`;
  const anyCapped = clients.some((c) => client(c).capped);
  if (anyCapped)
    lines.push(
      "† This client's engine frame-rate target isn't 240 like the others' (see the Clients table). Heavy scenes still compare.",
      '',
    );
  lines.push(...header(['Scene', ...clients.map(label)]));
  const sceneKeys = [...new Set(clients.flatMap((c) => Object.keys(client(c).scenes)))].filter(
    (k) => !k.startsWith('replication'),
  );
  lines.push(`| **Score** | ${clients.map((c) => `**${cell(client(c).score)}**`).join(' | ')} |`);
  for (const k of sceneKeys) {
    lines.push(
      `| ${k} | ${clients
        .map((c) => {
          const s = client(c).scenes[k];
          return s ? `${cell(s.fps_avg)} (${cell(s.low1_fps)})` : '–';
        })
        .join(' | ')} |`,
    );
  }
  lines.push('');
  lines.push('## Frame time (p99 / max, ms)');
  lines.push('');
  lines.push(...header(['Scene', ...clients.map(label)]));
  for (const k of sceneKeys) {
    if (!clients.some((c) => client(c).scenes[k])) continue;
    lines.push(
      `| ${k} | ${clients
        .map((c) => {
          const s = client(c).scenes[k];
          return s ? `${cell(s.p99_ms)} / ${cell(s.max_ms)}` : '–';
        })
        .join(' | ')} |`,
    );
  }
  const has = (k: string) => clients.some((c) => client(c).scenes[k]);
  const burstKeys = ['replication parts', 'replication events'].filter(has);
  if (burstKeys.length || has('replication stream')) {
    lines.push('');
    lines.push('## Replication');
    lines.push('');
    lines.push(
      "Client-side cost of replication, not network latency. A burst is a few thousand parts parented in one step (`parts`) or a volley of reliable events (`events`). **Stall** is frame time above the client's own quiet baseline, summed over the burst (lower is better); the worst frame is the longest single frame. Arrival time (first to last) also depends on bandwidth, so it is context. Medians over the measured bursts; stall and worst frame count only bursts that fully arrived within 10 s (a timed-out burst trickles in, so its stall measures the server's delivery). Arrived % is how much of a burst had arrived when it finished or timed out.",
    );
    lines.push('');
    if (burstKeys.length) {
      lines.push(
        ...header([
          'Burst',
          'Client',
          'Stall ms',
          'Worst frame ms',
          'Arrived in ms (context)',
          'Baseline frame ms',
          'Bursts (timed out)',
          'Arrived %',
        ]),
      );
      for (const k of burstKeys) {
        for (const c of clients) {
          const m = client(c).scenes[k]?.metrics;
          if (!m) continue;
          lines.push(
            `| ${k.split(' ')[1]} | ${label(c)} | **${cell(m.excess_ms)}** | ${cell(m.hitch_ms)} | ${cell(m.apply_ms)} | ${cell(m.baseline_ms)} | ${cell(m.bursts)} (${cell(m.timed_out)}) | ${cell(m.arrived_pct)} |`,
          );
        }
      }
      lines.push('');
    }
    if (has('replication stream')) {
      lines.push(
        "Steady stream (a busy game's traffic), context only. Ping depends on the server region and the connection.",
      );
      lines.push('');
      lines.push(...header(['Client', 'FPS (1 % low)', 'p99 ms', 'Payload KB/s', 'Unreliable lost %', 'Ping ms']));
      for (const c of clients) {
        const s = client(c).scenes['replication stream'];
        if (!s) continue;
        const m = s.metrics ?? {};
        lines.push(
          `| ${label(c)} | ${cell(s.fps_avg)} (${cell(s.low1_fps)}) | ${cell(s.p99_ms)} | ${cell(m.payload_kbps)} | ${cell(m.unreliable_loss_pct)} | ${cell(m.network_ping_ms)} |`,
        );
      }
    }
  }
  const groups = ['alloc', 'sched', 'bridge', 'compute'];
  if (clients.some((c) => Object.keys(client(c).luau).length)) {
    lines.push('');
    lines.push('## Luau (geometric mean ops/s per group)');
    lines.push('');
    lines.push(...header(['Group', ...clients]));
    for (const g of groups) {
      lines.push(
        `| ${g} | ${clients
          .map((c) => {
            const vals = Object.entries(client(c).luau)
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
  lines.push(
    ...header(['Client', 'Version', 'Engine version', 'Passes', 'Warm start (launch → hello, s)', 'Quality', 'Notes']),
  );
  for (const c of clients) {
    const s = client(c);
    lines.push(
      `| ${label(c)} | ${cell(s.host_version)} | ${cell(s.client_version)} | ${s.passes_ok}/${s.passes_total} | ${cell(s.warm_start_s)} | ${cell(s.quality)} | ${s.notes?.join('; ') || ''} |`,
    );
  }
  const env = summary.env;
  lines.push('');
  lines.push('## Machine');
  lines.push('');
  lines.push(`- CPU: ${env.cpu?.model ?? '?'} (${env.cpu?.threads ?? '?'} threads), ${env.memory_gib ?? '?'} GiB`);
  for (const g of env.gpus ?? [])
    lines.push(`- GPU: ${g.name ?? '?'} — ${g.driver ?? '?'} ${g.driver_info ?? ''}`.trimEnd());
  lines.push(
    `- Kernel ${env.kernel}, ${env.distro ?? '?'}, ${env.session?.desktop ?? '?'} (${env.session?.type ?? '?'})`,
  );
  lines.push(`- ${env.kwin ?? 'KWin version unknown'}; charon commit ${env.charon_commit ?? '?'}`);
  lines.push('');
  return lines.join('\n');
}
