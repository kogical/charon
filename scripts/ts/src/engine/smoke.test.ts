import { expect, test } from 'bun:test';
import { readProgress } from './smoke.ts';

const styx = (data: object) => JSON.stringify({ event: 'styx', t: 1, data });

test('a run passes only on a scene_result that drew something', () => {
  const lines = [
    '{"event":"tick","t":0.5}',
    'not json',
    styx({ event: 'hello', suite_version: 3 }),
    styx({ event: 'scene_result', scene: 'town', fps_avg: 0, stats: { primitives: 900 } }),
    styx({ event: 'scene_result', scene: 'town', fps_avg: 60, stats: { primitives: 0 } }),
  ];
  expect(readProgress(lines)).toEqual({ hello: true, scene: null });

  lines.push(styx({ event: 'scene_result', scene: 'town', fps_avg: 60, stats: { primitives: 900 } }));
  expect(readProgress(lines).scene?.scene).toBe('town');
});

test('STYX text that is not an event is ignored', () => {
  expect(readProgress([styx({ scene: 'town' }), JSON.stringify({ event: 'styx', data: 'oops' })])).toEqual({
    hello: false,
    scene: null,
  });
});
