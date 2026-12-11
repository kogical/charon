import { expect, test } from 'bun:test';
import { afterCrash, CRASH_WINDOW_S, MAX_CRASHES } from './rojo.ts';

test('backoff doubles with each crash inside the window', () => {
  let crashes: number[] = [];
  const delays: number[] = [];
  for (let t = 0; t < MAX_CRASHES - 1; t++) {
    const next = afterCrash(crashes, t);
    if (next.action !== 'restart') throw new Error('gave up too early');
    crashes = next.crashes;
    delays.push(next.delayS);
  }
  expect(delays).toEqual([1, 2, 4, 8]);
});

test(`gives up at ${MAX_CRASHES} crashes within ${CRASH_WINDOW_S} s`, () => {
  expect(afterCrash([1, 2, 3, 4], 5).action).toBe('give_up');
});

test('crashes older than the window are forgotten', () => {
  const next = afterCrash([0, 1, 2, 3], CRASH_WINDOW_S + 10);
  expect(next).toEqual({ crashes: [CRASH_WINDOW_S + 10], action: 'restart', delayS: 1 });
});
