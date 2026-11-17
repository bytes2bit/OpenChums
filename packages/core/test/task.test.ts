import { type SessionId, TaskState } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { assignOwner, canTransition, handOffOwner, TASK_TRANSITIONS, transitionTask } from "../src/index.ts";
import { makeTask, T0 } from "./helpers.ts";

const LEGAL: ReadonlyArray<[string, string]> = [
  ["queued", "ready"],
  ["queued", "cancelled"],
  ["ready", "running"],
  ["ready", "blocked"],
  ["ready", "cancelled"],
  ["running", "waiting_input"],
  ["running", "waiting_approval"],
  ["running", "blocked"],
  ["running", "succeeded"],
  ["running", "failed"],
  ["running", "cancelled"],
  ["running", "ready"],
  ["waiting_input", "running"],
  ["waiting_input", "cancelled"],
  ["waiting_approval", "running"],
  ["waiting_approval", "cancelled"],
  ["blocked", "ready"],
  ["blocked", "running"],
  ["blocked", "failed"],
  ["blocked", "cancelled"],
];
const legal = new Set(LEGAL.map(([a, b]) => `${a}->${b}`));
const blockedInfo = { reason: "lease_held", message: "Waiting for the SAP window." } as const;

describe("task state machine (§6.1)", () => {
  it("the transition table equals the documented legal set", () => {
    const table = Object.entries(TASK_TRANSITIONS).flatMap(([from, tos]) =>
      tos.map((to) => `${from}->${to}`),
    );
    expect(new Set(table)).toEqual(legal);
  });

  for (const from of TaskState.options) {
    for (const to of TaskState.options) {
      const isLegal = legal.has(`${from}->${to}`);
      it(`${isLegal ? "allows" : "rejects"} ${from} → ${to}`, () => {
        expect(canTransition(from, to)).toBe(isLegal);
        const task = makeTask(from === "blocked" ? { state: from, blocked: blockedInfo } : { state: from });
        const r = transitionTask(task, to, to === "blocked" ? { at: T0, blocked: blockedInfo } : { at: T0 });
        expect(r.ok).toBe(isLegal);
        if (r.ok) expect(r.value.task.state).toBe(to);
      });
    }
  }

  it("blocked always carries a machine reason and a plain one; leaving blocked clears it", () => {
    expect(transitionTask(makeTask({ state: "running" }), "blocked", { at: T0 }).ok).toBe(false);
    expect(
      transitionTask(makeTask({ state: "running" }), "failed", { at: T0, blocked: blockedInfo }).ok,
    ).toBe(false);
    const r = transitionTask(makeTask({ state: "blocked", blocked: blockedInfo }), "running", { at: T0 });
    expect(r.ok && r.value.task.blocked).toBeUndefined();
  });

  it("cancellation releases leases and voids pending approvals", () => {
    const r = transitionTask(
      makeTask({
        state: "waiting_approval",
        leases: ["report:daily"],
        ownerSessionId: "ses_000001" as SessionId,
      }),
      "cancelled",
      { at: T0 },
    );
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.value.effects).toEqual(["release_leases", "release_owner", "void_pending_approvals"]);
    expect(r.value.task.leases).toEqual([]);
    expect(r.value.task.ownerSessionId).toBeUndefined();
  });
});

describe("INV-09: one owner session per task", () => {
  const a = "ses_00000a" as SessionId;
  const b = "ses_00000b" as SessionId;

  it("a second session cannot take an owned task", () => {
    const owned = assignOwner(makeTask({ state: "running" }), a, T0);
    expect(owned.ok).toBe(true);
    if (!owned.ok) return;
    expect(assignOwner(owned.value, a, T0).ok).toBe(true);
    const r = assignOwner(owned.value, b, T0);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe("conflict");
  });

  it("ownership moves only by explicit handoff from the current owner", () => {
    const task = makeTask({ state: "running", ownerSessionId: a });
    expect(handOffOwner(task, b, a, T0).ok).toBe(false);
    const r = handOffOwner(task, a, b, T0);
    expect(r.ok && r.value.ownerSessionId).toBe(b);
  });

  it("terminal tasks take no owner", () => {
    expect(assignOwner(makeTask({ state: "succeeded" }), a, T0).ok).toBe(false);
  });
});
