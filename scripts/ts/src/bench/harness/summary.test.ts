import { expect, test } from 'bun:test';
import type { StyxEvent } from '../../lib/util.ts';
import { digestPass, summarizeClient } from './summary.ts';

const scene = (name: string, fps: number, variant = 'default'): StyxEvent => ({
  event: 'scene_result',
  scene: name,
  variant,
  fps_avg: fps,
  low1_fps: fps / 2,
  p50_ms: 1000 / fps,
  p99_ms: 2000 / fps,
  max_ms: 3000 / fps,
});

const pass = (fpsScale: number, done = true) => {
  const events: StyxEvent[] = [
    { event: 'hello', client_version: '0.750', suite_version: 3, quality: 10 },
    scene('town', 100 * fpsScale),
    scene('geometry', 50 * fpsScale),
    scene('geometry', 200 * fpsScale, 'dense'),
    scene('effects', 80 * fpsScale),
    scene('physics', 60 * fpsScale),
    scene('luau', 1000 * fpsScale),
    { event: 'luau_result', group: 'alloc', name: 'tables', ops_per_s: 5000 * fpsScale },
  ];
  if (done) events.push({ event: 'done' });
  return { hello_s: 10 * fpsScale, digest: digestPass(events) };
};

test('digestPass keys scenes by name and variant', () => {
  const d = pass(1).digest;
  expect(Object.keys(d.scenes).toSorted()).toEqual([
    'effects',
    'geometry',
    'geometry dense',
    'luau',
    'physics',
    'town',
  ]);
  expect(d.luau).toEqual({ 'alloc.tables': 5000 });
  expect(d.complete).toBe(true);
});

test('summarizeClient takes medians over completed passes only', () => {
  const s = summarizeClient([pass(1), pass(2), pass(3), pass(100, false)]);
  expect(s.passes_ok).toBe(3);
  expect(s.passes_total).toBe(4);
  expect(s.scenes.town?.fps_avg).toBe(200);
  expect(s.luau['alloc.tables']).toBe(10000);
  // Warm start counts every pass, finished or not.
  expect(s.warm_start_s).toBe(25);
  expect(s.client_version).toBe('0.750');
});

test('the score is the geomean of scored scenes, variants folded per scene first', () => {
  const s = summarizeClient([pass(1)]);
  // geometry = geomean(50, 200) = 100; luau is unscored.
  expect(s.scene_fps).toEqual({ town: 100, geometry: 100, effects: 80, physics: 60 });
  expect(s.score).toBeCloseTo((100 * 100 * 80 * 60) ** 0.25, 1);
});

test('no score when a scored scene is missing', () => {
  const events: StyxEvent[] = [scene('town', 100), { event: 'done' }];
  expect(summarizeClient([{ hello_s: 1, digest: digestPass(events) }]).score).toBeNull();
});
