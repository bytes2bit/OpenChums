/**
 * Recovery primitives run when the store is opened after a stop or crash (§10.6, §15.1).
 *
 * - An action left `executing` may or may not have taken effect. It becomes `in_doubt` and is reconciled later;
 *   it is never retried blindly (INV-08). The runtime raises an `action_in_doubt` alert for each.
 * - Expired leases are released.
 *
 * Recovery never assumes an interrupted side effect failed.
 */
import { markInDoubt } from "@openchums/core";
import type { Action, Clock, Lease } from "@openchums/protocol";
import type { Database } from "./db.ts";
import { actionRepository } from "./repos-control.ts";
import { leaseRepository } from "./repos-work.ts";

export interface RecoveryReport {
  readonly inDoubt: readonly Action[];
  readonly releasedLeases: readonly Lease[];
}

export function recoverOnOpen(db: Database, clock: Clock): RecoveryReport {
  const now = clock.now();
  return db.transaction(() => {
    const actions = actionRepository(db);
    const inDoubt = actions.listByState(["executing"]).map((a) => {
      const next = {
        ...markInDoubt(a, now),
        outcome:
          "The runtime stopped while this action was executing; its outcome is unknown until reconciled.",
      };
      actions.update(next);
      return next;
    });
    const releasedLeases = leaseRepository(db, {
      next: () => {
        throw new Error("recovery acquires no lease");
      },
    }).expire(now);
    return { inDoubt, releasedLeases };
  });
}
