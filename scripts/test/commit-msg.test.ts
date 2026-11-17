import { describe, expect, it } from "vitest";
import { checkCommitMessage } from "../lib/commit-msg.ts";

describe("commit message convention (S-007)", () => {
  it("accepts the plan's format with one step ID, including sub-IDs and multi-scope", () => {
    expect(checkCommitMessage("feat(core): task state machine [S-013]\n\nWhy. INV-09")).toEqual({
      ok: true,
      step: "S-013",
    });
    expect(checkCommitMessage("fix(store): groundwork [S-041a]")).toEqual({ ok: true, step: "S-041a" });
    expect(checkCommitMessage("feat(protocol,core): skeletons [S-005]")).toEqual({ ok: true, step: "S-005" });
  });

  it("rejects a missing step ID, two step IDs, unknown types and missing scope", () => {
    expect(checkCommitMessage("feat(core): no step").ok).toBe(false);
    expect(checkCommitMessage("feat(core): merges S-013 and [S-014]").ok).toBe(false);
    expect(checkCommitMessage("wip(core): thing [S-013]").ok).toBe(false);
    expect(checkCommitMessage("feat: thing [S-013]").ok).toBe(false);
  });
});
