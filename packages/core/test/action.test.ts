import {
  type Action,
  type ActionState,
  ActionState as ActionStates,
  type ClientId,
  epochMs,
} from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import {
  ACTION_TRANSITIONS,
  type ActionContent,
  approveAction,
  canonicalJson,
  checkApproval,
  markInDoubt,
  payloadHash,
  transitionAction,
} from "../src/index.ts";
import { T0 } from "./helpers.ts";

const content: ActionContent = {
  tool: "mail.send",
  account: "acct:mail:work",
  destination: "boss@example.test",
  payload: {
    subject: "Daily report",
    attachments: [{ name: "q.xlsx", sha256: "a".repeat(64) }],
    body: "Attached.",
  },
};
const action = (over: Partial<Action> = {}): Action =>
  ({
    id: "act_000001",
    chumId: "chum_000001",
    taskId: "task_000001",
    sessionId: "ses_000001",
    tool: content.tool,
    effectClass: "external.irreversible",
    account: content.account,
    destination: content.destination,
    payloadHash: payloadHash(content),
    idempotencyKey: "openchums-act_000001",
    state: "awaiting_approval",
    tainted: false,
    createdAt: T0,
    updatedAt: T0,
    ...over,
  }) as Action;
const approval = (hash = payloadHash(content)) => ({
  payloadHash: hash,
  clientId: "client_000001" as ClientId,
  approvedAt: T0,
  expiresAt: epochMs(T0 + 24 * 3_600_000),
});

describe("canonical JSON", () => {
  it("is independent of key order and rejects non-JSON values", () => {
    expect(canonicalJson({ b: 1, a: [true, null, "x"] })).toBe(canonicalJson({ a: [true, null, "x"], b: 1 }));
    expect(canonicalJson({ a: 1, u: undefined })).toBe('{"a":1}');
    expect(() => canonicalJson({ n: Number.NaN })).toThrow(TypeError);
    expect(() => canonicalJson({ d: new Date(0) })).toThrow(TypeError);
  });
});

describe("INV-03: approval binds to content", () => {
  const variants: Array<[string, ActionContent]> = [
    ["tool", { ...content, tool: "mail.draft" }],
    ["account", { ...content, account: "acct:mail:personal" }],
    ["destination", { ...content, destination: "everyone@example.test" }],
    ["payload field", { ...content, payload: { ...(content.payload as object), body: "Attached!" } }],
    [
      "nested payload",
      {
        ...content,
        payload: {
          ...(content.payload as object),
          attachments: [{ name: "q.xlsx", sha256: "b".repeat(64) }],
        },
      },
    ],
    ["added field", { ...content, payload: { ...(content.payload as object), bcc: "x@example.test" } }],
  ];

  for (const [what, changed] of variants) {
    it(`INV-03: approval is void when the ${what} changes`, () => {
      expect(payloadHash(changed)).not.toBe(payloadHash(content));
      const approved = approveAction(action(), approval());
      expect(approved.ok).toBe(true);
      if (!approved.ok) return;
      expect(checkApproval(approved.value, content, T0)).toEqual({ valid: true });
      expect(checkApproval(approved.value, changed, T0)).toEqual({ valid: false, why: "content_changed" });
    });
  }

  it("an approval naming another hash is rejected outright", () => {
    const r = approveAction(action(), approval(payloadHash({ ...content, destination: "x@example.test" })));
    expect(r.ok).toBe(false);
  });

  it("approvals expire; a missing approval is never assumed", () => {
    const approved = approveAction(action(), approval());
    if (!approved.ok) throw new Error("setup");
    expect(checkApproval(approved.value, content, epochMs(T0 + 24 * 3_600_000))).toEqual({
      valid: false,
      why: "expired",
    });
    expect(checkApproval(action(), content, T0)).toEqual({ valid: false, why: "missing" });
  });

  it("denying or expiring drops the approval", () => {
    const approved = approveAction(action(), approval());
    if (!approved.ok) throw new Error("setup");
    const voided = transitionAction(approved.value, "denied", T0, "voided: task cancelled");
    expect(voided.ok && voided.value.approval).toBeUndefined();
  });
});

describe("action lifecycle (§10.6)", () => {
  const legal = new Set(Object.entries(ACTION_TRANSITIONS).flatMap(([f, ts]) => ts.map((t) => `${f}->${t}`)));
  for (const from of ActionStates.options) {
    for (const to of ActionStates.options) {
      it(`${legal.has(`${from}->${to}`) ? "allows" : "rejects"} ${from} → ${to}`, () => {
        expect(transitionAction(action({ state: from as ActionState }), to as ActionState, T0).ok).toBe(
          legal.has(`${from}->${to}`),
        );
      });
    }
  }

  it("INV-08: executing becomes in_doubt on recovery and can never be retried blindly", () => {
    const doubtful = markInDoubt(action({ state: "executing" }), T0);
    expect(doubtful.state).toBe("in_doubt");
    expect(transitionAction(doubtful, "executing", T0).ok).toBe(false);
    expect(markInDoubt(action({ state: "approved" }), T0).state).toBe("approved");
  });
});
