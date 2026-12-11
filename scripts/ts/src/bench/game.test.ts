import { expect, test } from 'bun:test';
import { parseMangoCsv, stats } from './game.ts';

test('parseMangoCsv reads the frametime column after the header line', () => {
  const csv = [
    'os,cpu,gpu',
    'Linux,Ryzen,RTX',
    'fps,frametime,cpu_load',
    '100,10,5',
    '50,20,5',
    'bad,row',
    '200,0,5',
    '',
  ].join('\n');
  expect(parseMangoCsv(csv)).toEqual([
    { t: 0.01, ms: 10 },
    { t: 0.03, ms: 20 },
  ]);
  expect(parseMangoCsv('no header here')).toEqual([]);
});

test('stats measures the window ending 10 s before the log ends', () => {
  // 100 s of steady 10 ms frames, with one 100 ms hitch inside the measured window and slow frames
  // in the last 10 s, which must not count.
  const frames: { t: number; ms: number }[] = [];
  let t = 0;
  let hitch = true;
  while (t < 100) {
    let ms = t > 90 ? 50 : 10;
    if (hitch && t > 60) {
      ms = 100;
      hitch = false;
    }
    t += ms / 1000;
    frames.push({ t, ms });
  }
  const s = stats(frames, 60);
  expect(s.max_ms).toBe(100);
  expect(s.p50_ms).toBe(10);
  expect(s.fps_avg).toBeGreaterThan(99);
  expect(s.fps_avg).toBeLessThan(100);
  expect(s.logged_s).toBeCloseTo(t, 1);
});
