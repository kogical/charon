import { describe, expect, test } from 'bun:test';
import { addRelease, nextVersion, setWorkspaceVersion } from './bump.ts';
import { archFor } from './package.ts';

describe('nextVersion', () => {
  test('bumps each part and resets the lower ones', () => {
    expect(nextVersion('0.2.3', 'patch')).toBe('0.2.4');
    expect(nextVersion('0.2.3', 'minor')).toBe('0.3.0');
    expect(nextVersion('0.2.3', 'major')).toBe('1.0.0');
  });

  test('takes an explicit version, with or without a leading v', () => {
    expect(nextVersion('0.2.3', '0.3.0-rc.1')).toBe('0.3.0-rc.1');
    expect(nextVersion('0.2.3', 'v1.0.0')).toBe('1.0.0');
  });

  test('rejects invalid or unchanged versions', () => {
    expect(() => nextVersion('0.2.3', 'next')).toThrow('must be patch, minor, major');
    expect(() => nextVersion('0.2.3', '0.2.3')).toThrow('identical');
    expect(() => nextVersion('banana', 'patch')).toThrow('not valid SemVer');
  });
});

test('setWorkspaceVersion only touches [workspace.package]', () => {
  const toml = [
    '[package]',
    'version = "9.9.9"',
    '',
    '[workspace.package]',
    'edition = "2024"',
    'version = "0.2.3"',
    '',
    '[workspace.dependencies]',
    'version = "1"',
  ].join('\n');
  const out = setWorkspaceVersion(toml, '0.3.0').split('\n');
  expect(out[1]).toBe('version = "9.9.9"');
  expect(out[5]).toBe('version = "0.3.0"');
  expect(out[8]).toBe('version = "1"');
});

test('addRelease adds one entry at the top of <releases>', () => {
  const xml =
    '<component>\n  <releases>\n    <release version="0.2.3" date="2026-12-01"/>\n  </releases>\n</component>\n';
  const once = addRelease(xml, '0.2.4', '2026-12-11');
  expect(once).toContain('<releases>\n    <release version="0.2.4" date="2026-12-11"/>\n    <release version="0.2.3"');
  expect(addRelease(once, '0.2.4', '2026-12-12')).toBe(once);
});

test('archFor names architectures the way each packager expects', () => {
  expect(archFor('deb', 'x64')).toBe('amd64');
  expect(archFor('rpm', 'aarch64')).toBe('arm64');
  expect(archFor('appimage', 'amd64')).toBe('x86_64');
  expect(archFor('flatpak', 'arm64')).toBe('aarch64');
});
