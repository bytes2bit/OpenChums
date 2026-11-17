import { chmodSync, mkdtempSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export interface TempDir {
  readonly path: string;
  cleanup(): void;
}

/** A private temporary directory. Cleanup restores write permission on read-only trees (skill versions). */
export function tempDir(prefix = "openchums-test-"): TempDir {
  const path = mkdtempSync(join(tmpdir(), prefix));
  return {
    path,
    cleanup() {
      const unlock = (p: string) => {
        try {
          const st = statSync(p);
          if (st.isDirectory()) {
            chmodSync(p, 0o700);
            for (const e of readdirSync(p)) unlock(join(p, e));
          }
        } catch {
          // already gone
        }
      };
      unlock(path);
      rmSync(path, { recursive: true, force: true });
    },
  };
}
