# ADR-0029: Approvals, grants and alerts in the Client API

- Status: Accepted (default, reversible)
- Date: 2026-11-18
- Decision IDs: §10.3, §10.4, §12.2, INV-03, INV-04 · Step: S-073a, S-073

## Context
§10.3 lets only the user create, change and revoke grants, through the Client API, with a default expiry of
90 days and a daily limit whose default it does not give. §10.4 binds an approval to one payload hash. §12.2
lists `action.*` (list pending, approve, deny) and `grant.*` (list, create, revoke) but no way to read or clear
alerts, and ADR-0024 left open how a task waiting for approval continues.

## Decision
- **Approval cards.** `action.list` lists actions (by default `proposed` and `awaiting_approval`);
  `action.get` returns the card: the action (tool, account, destination, payload hash, taint flag), its task's
  title and the stored payload document whose SHA-256 is the payload hash, so a client shows exactly what an
  approval covers.
- **Decisions.** `action.approve {actionId, payloadHash}` passes the hash the user saw to the pipeline: a
  different hash is refused with `conflict` and changes nothing (INV-03); the approval expires after 24 hours.
  The approved action runs at once when current policy permits it (ADR-0011). A pause leaves the card pending.
  `action.deny` declines an action that has not started. Both decisions are audited with the client as actor.
- **Tasks continue.** A turn that ends while its task has `proposed` or `awaiting_approval` actions leaves the
  task in `waiting_approval`, never `succeeded` (S-073a). When a decision leaves the task with nothing to
  decide, it moves to `running` and the coordinator continues it; the continue prompt lists what became of
  its decided actions (at most 20), so the session neither repeats nor assumes an effect.
- **Grants.** `grant.create` is the only code that builds or inserts a grant and `grant.revoke` the only code
  that updates one (it sets `revokedAt` and nothing else); removing a connector revokes its grants. A grant
  covers an external effect class only (`egress`, `external.reversible`, `external.irreversible`), never the
  Chum's own `chum.*` tools; an irreversible one needs exact destinations. Defaults: expiry 90 days,
  **10 executions per local day**, `allowTainted` false. `grant.list` returns grants in force. The INV-04 test
  scans the workspace's production sources for every place that builds, inserts, updates or revokes a grant
  and requires exactly these.
- **Alerts.** A new `alert.*` namespace: `alert.list` (by default `unread` and `seen`, newest first),
  `alert.ack` (seen) and `alert.dismiss` (resolved). An approval request cannot be dismissed while its
  action waits; deciding the action resolves it.

## Consequences
- `SPEC.md` §10.3 records the daily-limit default and §12.2 the `alert.*` namespace.
- Resolving an `in_doubt` action by the user (`action.resolve`) arrives with SC-10 (S-078).
- An approved action whose connector is unavailable stays `approved`; its task is not held for it.
