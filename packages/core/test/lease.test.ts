import {
  type EpochMs,
  epochMs,
  type LeaseId,
  type LeaseName,
  makeId,
  type TaskId,
} from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  acquireLeases,
  emptyLeaseTable,
  expireLeases,
  heartbeatLeases,
  type LeaseTable,
  leaseHeldBlock,
  releaseLeases,
} from "../src/index.ts";

let n = 0;
const ids = (k: number): LeaseId[] =>
  Array.from({ length: k }, () => makeId("lease", String(++n).padStart(6, "0")));
const task = (i: number) => makeId("task", String(i).padStart(6, "0")) as TaskId;
const t = (s: number) => epochMs(s * 1000);
const SAP = "sap:main" as LeaseName;
const DESK = "device:laptop/desktop" as LeaseName;

function acquire(table: LeaseTable, names: LeaseName[], holder: TaskId, now: EpochMs, ttlMs = 60_000) {
  return acquireLeases(table, { names, holder, now, ttlMs, leaseIds: ids(names.length) });
}

describe("lease manager (§6.3, INV-09)", () => {
  it("a second task cannot take a held lease and gets a plain-language reason", () => {
    const a = acquire(emptyLeaseTable(), [SAP], task(1), t(0));
    expect(a.ok).toBe(true);
    if (!a.ok) return;
    const b = acquire(a.table, [SAP], task(2), t(1));
    expect(b.ok).toBe(false);
    if (b.ok) return;
    expect(b.conflicts).toEqual([{ name: SAP, holderTaskId: task(1) }]);
    expect(leaseHeldBlock(b.conflicts[0]!, "the monthly export")).toEqual({
      reason: "lease_held",
      message: "Waiting for the SAP window; the monthly export is using it.",
    });
  });

  it("acquisition is all-or-nothing", () => {
    const a = acquire(emptyLeaseTable(), [SAP], task(1), t(0));
    if (!a.ok) throw new Error("setup");
    const b = acquire(a.table, [DESK, SAP], task(2), t(1));
    expect(b.ok).toBe(false);
    expect(a.table.has(DESK)).toBe(false);
  });

  it("heartbeats extend live leases; an expired lease is lost and can be taken", () => {
    const a = acquire(emptyLeaseTable(), [SAP], task(1), t(0), 10_000);
    if (!a.ok) throw new Error("setup");
    const hb = heartbeatLeases(a.table, task(1), t(8), 10_000);
    expect(hb.ok && hb.value.get(SAP)?.expiresAt).toBe(t(18));
    const late = heartbeatLeases(a.table, task(1), t(11), 10_000);
    expect(late.ok).toBe(false);
    const { table, expired } = expireLeases(a.table, t(10));
    expect(expired.map((l) => l.holderTaskId)).toEqual([task(1)]);
    expect(acquire(table, [SAP], task(2), t(10)).ok).toBe(true);
    // Without the sweep, a dead holder's lease is still takeable once expired.
    expect(acquire(a.table, [SAP], task(2), t(10)).ok).toBe(true);
  });

  it("re-acquiring by the same holder renews without changing the lease id; release frees it", () => {
    const a = acquire(emptyLeaseTable(), [SAP], task(1), t(0));
    if (!a.ok) throw new Error("setup");
    const again = acquire(a.table, [SAP], task(1), t(5));
    expect(again.ok && again.leases[0]!.leaseId).toBe(a.leases[0]!.leaseId);
    const released = releaseLeases(a.table, task(1));
    expect(released.size).toBe(0);
    expect(releaseLeases(released, task(1)).size).toBe(0);
  });

  it("concurrent contenders never share a resource and never hold a partial set", async () => {
    const names = ["sap:main", "device:laptop/desktop", "report:daily", "file:/out/q.xlsx"] as LeaseName[];
    let seed = 42;
    const rand = (k: number) => {
      seed = (seed * 1103515245 + 12345) % 2 ** 31;
      return seed % k;
    };
    let table: LeaseTable = emptyLeaseTable();
    let clock = 0;
    const completed: number[] = [];

    const contender = async (id: number) => {
      const wanted = names.filter(() => rand(2) === 0);
      if (wanted.length === 0) wanted.push(names[id % names.length]!);
      for (;;) {
        await Promise.resolve(); // yield: other contenders interleave here
        const r = acquire(table, wanted, task(id), epochMs(clock), 1_000_000);
        if (!r.ok) continue;
        table = r.table;
        for (let i = 0; i < 1 + rand(3); i++) {
          await Promise.resolve();
          clock += 1;
          // Invariant while held: every wanted name is ours, all at once.
          for (const name of wanted) expect(table.get(name)?.holderTaskId).toBe(task(id));
        }
        table = releaseLeases(table, task(id));
        completed.push(id);
        return;
      }
    };
    await Promise.all(Array.from({ length: 24 }, (_, i) => contender(i + 1)));
    expect(completed.sort((a, b) => a - b)).toEqual(Array.from({ length: 24 }, (_, i) => i + 1));
    expect(table.size).toBe(0);
  });
});
