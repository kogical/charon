// Temporary KWin window rules for cross-client runs on KDE Plasma.
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { tryRun, which } from '../../lib/util.ts';

export interface Size {
  w: number;
  h: number;
}

/** KWin's window-class match: 1 exact, 2 substring. */
export type ClassMatch = 1 | 2;

const RULE_ID = 'charon-bench-window';

// The kwinrulesrc text with our rule added to `before` (the current file, or null when there is
// none). The user's own rules stay: ours is appended to the General list.
export function withWindowRule(
  before: string | null,
  windowClass: string,
  size: Size,
  match: ClassMatch,
  pos: { x: number; y: number },
): string {
  const group = (name: string, entries: Record<string, string | number>) =>
    `[${name}]\n${Object.entries(entries)
      .map(([k, v]) => `${k}=${v}`)
      .join('\n')}\n`;
  const general = before?.match(/^\[General\]\n([\s\S]*?)(?=^\[|(?![\s\S]))/m)?.[1] ?? '';
  const rules =
    general
      .match(/^rules=(.*)$/m)?.[1]
      ?.split(',')
      .filter(Boolean) ?? [];
  const rest = (before ?? '').replace(/^\[General\]\n[\s\S]*?(?=^\[|(?![\s\S]))/m, '');
  return [
    group('General', { count: rules.length + 1, rules: [...rules, RULE_ID].join(',') }),
    rest.trim() ? `${rest.trim()}\n` : '',
    group(RULE_ID, {
      Description: 'charon bench: force window size',
      wmclass: windowClass,
      wmclassmatch: match,
      size: `${size.w},${size.h}`,
      sizerule: 2,
      position: `${pos.x},${pos.y}`,
      positionrule: 2,
      noborder: 'true',
      noborderrule: 2,
      above: 'true',
      aboverule: 2,
    }),
  ]
    .filter(Boolean)
    .join('\n');
}

// A KWin window rule forcing a client's window to the run's size, borderless at the top left of
// the screen (or at `pos`, e.g. another monitor's origin) and above other windows, so every
// client draws the same number of pixels.
// Written to ~/.config/kwinrulesrc for the pass and taken out again afterwards (the file is
// restored exactly, or removed if it didn't exist). Returns the restore function, or null outside
// a KDE Plasma session.
export async function forceWindowSize(
  windowClass: string,
  size: Size,
  match: ClassMatch = 1,
  pos = { x: 0, y: 0 },
): Promise<(() => Promise<void>) | null> {
  if (!/KDE/i.test(process.env.XDG_CURRENT_DESKTOP ?? '') || !(await which('qdbus6'))) return null;
  const file = path.join(process.env.XDG_CONFIG_HOME || path.join(os.homedir(), '.config'), 'kwinrulesrc');
  const before = await fs.readFile(file, 'utf8').catch(() => null);
  await fs.writeFile(file, withWindowRule(before, windowClass, size, match, pos));
  await tryRun('qdbus6', ['org.kde.KWin', '/KWin', 'reconfigure']);
  return async () => {
    if (before === null) await fs.rm(file, { force: true });
    else await fs.writeFile(file, before);
    await tryRun('qdbus6', ['org.kde.KWin', '/KWin', 'reconfigure']);
    // KWin writes an empty file back when it reloads with none there; remove that again.
    if (before === null && !(await fs.readFile(file, 'utf8').catch(() => '')).trim())
      await fs.rm(file, { force: true });
  };
}
