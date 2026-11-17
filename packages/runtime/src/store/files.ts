import { createHash, randomBytes } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, normalize, sep } from "node:path";

export const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

/** A relative path that stays inside its root: no absolute paths, no `..`, no empty segments. */
export function safeRelativePath(p: string): string {
  const n = normalize(p);
  if (
    p.length === 0 ||
    n.startsWith(sep) ||
    n.startsWith("/") ||
    n.split(/[\\/]/).some((s) => s === ".." || s === "") ||
    /^[a-zA-Z]:/.test(n)
  ) {
    throw new RangeError(`unsafe path: ${JSON.stringify(p)}`);
  }
  return n;
}

/** Writes a file atomically (temp + rename) in a private directory. Fails if the target exists and `exclusive`. */
export function writeAtomic(
  path: string,
  bytes: Uint8Array,
  opts: { exclusive?: boolean; mode?: number } = {},
): boolean {
  if (opts.exclusive && existsSync(path)) return false;
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const tmp = `${path}.tmp-${randomBytes(6).toString("hex")}`;
  writeFileSync(tmp, bytes, { mode: opts.mode ?? 0o600 });
  try {
    if (opts.exclusive && existsSync(path)) return false;
    renameSync(tmp, path);
    return true;
  } finally {
    rmSync(tmp, { force: true });
  }
}

export function readVerified(path: string, expected: string, what: string): Uint8Array {
  const bytes = readFileSync(path);
  const actual = sha256(bytes);
  if (actual !== expected)
    throw new Error(`${what}: content hash mismatch (expected ${expected}, found ${actual})`);
  return bytes;
}

/** Makes a written tree read-only (files 0400, directories 0500). */
export function freeze(paths: readonly string[], dirs: readonly string[]): void {
  for (const p of paths) chmodSync(p, 0o400);
  for (const d of [...dirs].sort((a, b) => b.length - a.length)) chmodSync(d, 0o500);
}
