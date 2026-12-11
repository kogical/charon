import { expect, test } from 'bun:test';
import { withWindowRule } from './kwin.ts';

const size = { w: 1920, h: 1080 };
const origin = { x: 0, y: 0 };

test('with no rules file, ours is the only rule', () => {
  const text = withWindowRule(null, 'sober', size, 1, origin);
  expect(text).toStartWith('[General]\ncount=1\nrules=charon-bench-window\n');
  expect(text).toContain('[charon-bench-window]\n');
  expect(text).toContain('wmclass=sober\n');
  expect(text).toContain('size=1920,1080\n');
});

test("the user's own rules are kept and ours is appended", () => {
  const before = '[General]\ncount=1\nrules=mine\n\n[mine]\nDescription=my rule\nwmclass=firefox\n';
  const text = withWindowRule(before, 'weblox', size, 2, { x: 2560, y: 0 });
  expect(text).toStartWith('[General]\ncount=2\nrules=mine,charon-bench-window\n');
  expect(text).toContain('[mine]\nDescription=my rule\nwmclass=firefox\n');
  expect(text).toContain('wmclassmatch=2\n');
  expect(text).toContain('position=2560,0\n');
});
