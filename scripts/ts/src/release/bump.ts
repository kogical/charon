#!/usr/bin/env bun
// Bump the workspace SemVer version in Cargo.toml, sync Cargo.lock and the AppStream metainfo,
// commit, and create an annotated git tag `v<version>`.
//
//   bump.ts <patch|minor|major|X.Y.Z[-pre]> [--no-tag] [--dry-run]
import path from 'node:path';
import { parseArgs } from 'node:util';
import { cargoVersion, die, ROOT, usage } from '../lib/cli.ts';

const SEMVER = /^(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$/;

/** The version after `current` for `target` (patch, minor, major or an explicit version). */
export function nextVersion(current: string, target: string): string {
  const m = SEMVER.exec(current);
  if (!m) throw new Error(`current version '${current}' is not valid SemVer`);
  const [major, minor, patch] = [Number(m[1]), Number(m[2]), Number(m[3])];
  let next: string;
  if (target === 'patch') next = `${major}.${minor}.${patch + 1}`;
  else if (target === 'minor') next = `${major}.${minor + 1}.0`;
  else if (target === 'major') next = `${major + 1}.0.0`;
  else {
    next = target.replace(/^v/, '');
    if (!SEMVER.test(next))
      throw new Error(`'${target}' must be patch, minor, major, or a SemVer version (e.g. 0.2.0 or 0.2.0-rc.1)`);
  }
  if (next === current) throw new Error(`new version '${next}' is identical to current version`);
  return next;
}

/** Cargo.toml with the `version` line in `[workspace.package]` set to `version`. */
export function setWorkspaceVersion(toml: string, version: string): string {
  let inSection = false;
  let done = false;
  return toml
    .split('\n')
    .map((line) => {
      if (line.startsWith('[')) inSection = line.startsWith('[workspace.package]');
      if (inSection && !done && /^version\s*=/.test(line)) {
        done = true;
        return `version = "${version}"`;
      }
      return line;
    })
    .join('\n');
}

/** The metainfo with a `<release>` entry for `version` first in `<releases>` (once). */
export function addRelease(xml: string, version: string, date: string): string {
  if (xml.includes(`version="${version}"`)) return xml;
  return xml.replace(
    /<releases>\n?/,
    (m) => `${m.endsWith('\n') ? m : `${m}\n`}    <release version="${version}" date="${date}"/>\n`,
  );
}

if (import.meta.main) {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: { 'no-tag': { type: 'boolean' }, 'dry-run': { type: 'boolean' }, help: { type: 'boolean' } },
  });
  if (values.help) usage(import.meta.path, 0);
  const target = positionals[0];
  if (!target || positionals.length > 1) usage(import.meta.path);
  const $ = Bun.$.cwd(ROOT);

  const current = await cargoVersion();
  let next: string;
  try {
    next = nextVersion(current, target);
  } catch (e) {
    die((e as Error).message);
  }
  const tag = `v${next}`;
  console.log(`Bumping version: ${current} -> ${next} (tag ${tag})`);
  if (values['dry-run']) {
    console.log('(dry-run) no files modified');
    process.exit(0);
  }
  if ((await $`git diff --quiet`.nothrow()).exitCode || (await $`git diff --cached --quiet`.nothrow()).exitCode)
    die('working tree has uncommitted changes; commit or stash them before bumping');
  if (!values['no-tag'] && (await $`git rev-parse -q --verify refs/tags/${tag}`.nothrow().quiet()).exitCode === 0)
    die(`git tag '${tag}' already exists`);

  const cargoToml = Bun.file(path.join(ROOT, 'Cargo.toml'));
  await Bun.write(cargoToml, setWorkspaceVersion(await cargoToml.text(), next));
  // Keep Cargo.lock in sync with the bumped workspace crates.
  if ((await $`cargo update --workspace --offline`.nothrow().quiet()).exitCode) await $`cargo update --workspace`;

  const files = ['Cargo.toml', 'Cargo.lock'];
  const metainfo = Bun.file(path.join(ROOT, 'packaging/com.kogical.charon.metainfo.xml'));
  if (await metainfo.exists()) {
    await Bun.write(metainfo, addRelease(await metainfo.text(), next, new Date().toISOString().slice(0, 10)));
    files.push(path.relative(ROOT, metainfo.name!));
  }
  await $`git add ${files}`;
  await $`git commit -m ${`release: ${tag}`}`;
  console.log();
  if (!values['no-tag']) {
    await $`git tag -a ${tag} -m ${`Release ${tag}`}`;
    console.log(`Created commit and tag ${tag}.`);
    console.log('Push to trigger release builds:');
    console.log(`  git push origin HEAD && git push origin ${tag}`);
  } else console.log(`Created release commit for ${tag} (skipped tag due to --no-tag).`);
}
