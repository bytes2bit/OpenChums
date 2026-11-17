import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Clock, type EpochMs, epochMs } from "@openchums/protocol";

export function tempDir(prefix = "openchums-"): { path: string; cleanup: () => void } {
  const path = mkdtempSync(join(tmpdir(), prefix));
  return { path, cleanup: () => rmSync(path, { recursive: true, force: true }) };
}

export function fixedClock(start = 1_763_337_600_000): Clock & { advance(ms: number): EpochMs } {
  let now = start;
  return {
    now: () => epochMs(now),
    advance(ms: number) {
      now += ms;
      return epochMs(now);
    },
  };
}
