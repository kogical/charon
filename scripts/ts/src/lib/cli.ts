// Small helpers every script shares: the repo root, usage text and fatal errors.
import { readFileSync } from 'node:fs';
import { chmod, copyFile, mkdir } from 'node:fs/promises';
import path from 'node:path';

/** The repository root (this file is scripts/ts/src/lib/cli.ts). */
export const ROOT = path.resolve(import.meta.dir, '../../../..');

// The comment block at the top of `file` (after the shebang), without the `//` markers. Every
// script documents its usage there, so `--help` prints that instead of a second copy.
export function header(file: string): string {
  const lines = readFileSync(file, 'utf8').split('\n');
  const out: string[] = [];
  for (const l of lines.slice(lines[0]?.startsWith('#!') ? 1 : 0)) {
    if (!l.startsWith('//')) break;
    out.push(l.replace(/^\/\/ ?/, ''));
  }
  return `${out.join('\n')}\n`;
}

/** Print the script's header to stderr and exit (0 when asked for, 2 on a usage error). */
export function usage(file: string, code = 2): never {
  process.stderr.write(header(file));
  process.exit(code);
}

/** Print `error: message` to stderr and exit 1. */
export function die(message: string, code = 1): never {
  process.stderr.write(`error: ${message}\n`);
  process.exit(code);
}

/** True when `bin` is on PATH. */
export const have = (bin: string): boolean => Bun.which(bin) !== null;

/** Exit with an install hint unless every tool in `bins` is on PATH. */
export function need(bins: string[], hint = ''): void {
  for (const b of bins) if (!have(b)) die(`${b} not found on PATH${hint ? ` (${hint})` : ''}`);
}

/** The `[workspace.package]` version in the root Cargo.toml. */
export async function cargoVersion(root = ROOT): Promise<string> {
  const toml = Bun.TOML.parse(await Bun.file(path.join(root, 'Cargo.toml')).text()) as {
    workspace?: { package?: { version?: string } };
  };
  const v = toml.workspace?.package?.version;
  if (!v) die('could not find [workspace.package].version in Cargo.toml');
  return v;
}

/** `name` with the platform's executable suffix (`.exe` on Windows). */
export const exe = (name: string): string => (process.platform === 'win32' ? `${name}.exe` : name);

/** Exit unless running on Linux, for scripts that drive Linux-only tools. */
export function linuxOnly(what: string): void {
  if (process.platform !== 'linux') die(`${what} only works on Linux`);
}

/** Copy `src` to `dst` with `mode`, creating `dst`'s directory (like `install -D -m`). */
export async function installFile(src: string, dst: string, mode: number): Promise<void> {
  await mkdir(path.dirname(dst), { recursive: true });
  await copyFile(src, dst);
  await chmod(dst, mode);
}

/**
 * Run `cmd`, copying its stdout and stderr to this process's stdout and to `logPath` (like
 * `cmd 2>&1 | tee log`). Resolves to the exit code.
 */
export async function runTee(cmd: string[], logPath: string, opts: { cwd?: string } = {}): Promise<number> {
  const log = Bun.file(logPath).writer();
  const proc = Bun.spawn(cmd, { cwd: opts.cwd, stdin: 'inherit', stdout: 'pipe', stderr: 'pipe' });
  const pump = async (stream: ReadableStream<Uint8Array>) => {
    for await (const chunk of stream) {
      process.stdout.write(chunk);
      void log.write(chunk);
    }
  };
  await Promise.all([pump(proc.stdout), pump(proc.stderr)]);
  const code = await proc.exited;
  await log.end();
  return code;
}
