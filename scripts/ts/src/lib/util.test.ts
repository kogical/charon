import { describe, expect, test } from 'bun:test';
import { geomean, median, optList, optStr, parseStyx, round } from './util.ts';

describe('parseStyx', () => {
  test('finds the event after any client prefix', () => {
    expect(parseStyx('12:00:01 [FLog::Output] STYX {"event":"hello","suite_version":3}')).toEqual({
      event: 'hello',
      suite_version: 3,
    });
  });

  test('ignores trailing text after the JSON', () => {
    expect(parseStyx('STYX {"event":"done"} (from console)')?.event).toBe('done');
  });

  test('rejects lines without an event name or with broken JSON', () => {
    expect(parseStyx('nothing here')).toBeNull();
    expect(parseStyx('STYX {"scene":"town"}')).toBeNull();
    expect(parseStyx('STYX {"event":"hello"')).toBeNull();
  });
});

describe('median, geomean and round', () => {
  test('median skips values that are not finite numbers', () => {
    expect(median([3, 1, 2])).toBe(2);
    expect(median([4, 1, 3, 2])).toBe(2.5);
    expect(median([null, undefined, Number.NaN, 5])).toBe(5);
    expect(median([])).toBeNull();
  });

  test('geomean ignores zero and negative values', () => {
    expect(geomean([4, 9])).toBeCloseTo(6);
    expect(geomean([0, -1])).toBeNull();
  });

  test('round keeps null for missing values', () => {
    expect(round(1.23456, 2)).toBe(1.23);
    expect(round(null)).toBeNull();
    expect(round(Number.POSITIVE_INFINITY)).toBeNull();
  });
});

test('optStr and optList read single and repeated flags', () => {
  const opts = { _: [], place: '1', 'chromium-flag': ['--a', '--b'], json: true };
  expect(optStr(opts, 'place')).toBe('1');
  expect(optStr(opts, 'chromium-flag')).toBe('--b');
  expect(optStr(opts, 'json')).toBeUndefined();
  expect(optList(opts, 'chromium-flag')).toEqual(['--a', '--b']);
  expect(optList(opts, 'place')).toEqual(['1']);
  expect(optList(opts, 'missing')).toEqual([]);
});
