#!/usr/bin/env bun
// Check docs/ against the rules in docs/WRITING.md: size limits, the metadata line,
// relative links, the README index, and (as warnings) docs whose covered code changed
// after their "Verified" date.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { ROOT, usage } from '../lib/cli.ts';

if (process.argv[2] === '--help') usage(import.meta.path, 0);

const DOCS = join(ROOT, 'docs');
const MAX_FILE_LINES = 100;
const MAX_FILE_WORDS = 900;
const MAX_TOTAL_LINES = 950;
const MAX_TOTAL_WORDS = 12000;
const META = /^Verified: (\d{4}-\d{2}-\d{2})(?: · Covers: (.+))?$/;

const errors: string[] = [];
const warnings: string[] = [];

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });
}

function lastCommitDate(path: string): string {
  try {
    return execFileSync('git', ['log', '-1', '--format=%cs', '--', path], {
      cwd: ROOT,
      encoding: 'utf8',
    }).trim();
  } catch {
    return '';
  }
}

const files = walk(DOCS).filter((p) => p.endsWith('.md'));
for (const p of walk(DOCS)) {
  if (!p.endsWith('.md')) errors.push(`${relative(ROOT, p)}: only Markdown belongs in docs/`);
}

let totalLines = 0;
let totalWords = 0;
const readme = readFileSync(join(DOCS, 'README.md'), 'utf8');

for (const file of files) {
  const rel = relative(ROOT, file);
  const text = readFileSync(file, 'utf8');
  const lines = text.replace(/\n$/, '').split('\n');
  const words = text.split(/\s+/).filter(Boolean).length;
  totalLines += lines.length;
  totalWords += words;

  if (lines.length > MAX_FILE_LINES) errors.push(`${rel}: ${lines.length} lines (max ${MAX_FILE_LINES})`);
  if (words > MAX_FILE_WORDS) errors.push(`${rel}: ${words} words (max ${MAX_FILE_WORDS})`);

  // Header: "# Title", blank, metadata line.
  const meta = lines[0]?.startsWith('# ') ? (lines[2] ?? '').match(META) : null;
  if (!meta) {
    errors.push(`${rel}: must start with "# Title", a blank line, then "Verified: YYYY-MM-DD[ · Covers: ...]"`);
  } else {
    const verified = meta[1]!;
    const covers = meta[2] ? [...meta[2].matchAll(/`([^`]+)`/g)].map((m) => m[1]!) : [];
    for (const path of covers) {
      if (!existsSync(join(ROOT, path))) {
        errors.push(`${rel}: covered path \`${path}\` does not exist`);
        continue;
      }
      const changed = lastCommitDate(path);
      if (changed && changed > verified) {
        warnings.push(`${rel}: \`${path}\` changed on ${changed}, after the doc was verified (${verified})`);
      }
    }
  }

  // Relative links must resolve (anchors and external links are not checked).
  for (const m of text.matchAll(/\]\(([^)\s]+)\)/g)) {
    const target = m[1]!.split('#')[0];
    if (!target || /^[a-z]+:/i.test(target)) continue;
    if (!existsSync(resolve(dirname(file), target))) errors.push(`${rel}: broken link ${m[1]}`);
  }

  // Every doc is reachable from the index.
  const fromReadme = relative(DOCS, file);
  if (fromReadme !== 'README.md' && !readme.includes(`(${fromReadme})`)) {
    errors.push(`${rel}: not linked from docs/README.md`);
  }
}

if (totalLines > MAX_TOTAL_LINES) errors.push(`docs/: ${totalLines} lines in total (max ${MAX_TOTAL_LINES})`);
if (totalWords > MAX_TOTAL_WORDS) errors.push(`docs/: ${totalWords} words in total (max ${MAX_TOTAL_WORDS})`);

for (const w of warnings) console.warn(`warning: ${w}`);
for (const e of errors) console.error(`error: ${e}`);
console.log(
  `docs-check: ${files.length} files, ${totalLines}/${MAX_TOTAL_LINES} lines, ` +
    `${totalWords}/${MAX_TOTAL_WORDS} words, ${errors.length} errors, ${warnings.length} stale warnings`,
);
process.exit(errors.length ? 1 : 0);
