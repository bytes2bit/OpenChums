import { type ChumId, EpistemicLabel, epochMs, type MemoryId, type MemoryRecord } from "@openchums/protocol";
import { describe, expect, it } from "vitest";
import { applyLabelCeiling, type MemoryProposal, phraseWithLabel, planMemoryWrite } from "../src/index.ts";
import { T0 } from "./helpers.ts";

const chum = "chum_000001" as ChumId;
const proposal = (over: Partial<MemoryProposal> = {}): MemoryProposal => ({
  kind: "fact",
  subjectKey: "report.daily.count",
  statement: "Twelve reports have arrived.",
  epistemic: "observed",
  provenance: [{ kind: "artifact", ref: "a".repeat(64) }],
  scope: "chum",
  ...over,
});
const clean = { tainted: false, userMessageIds: new Set(["msg_000001"]) };
const tainted = { ...clean, tainted: true };

describe("INV-11: epistemic labels and ceilings", () => {
  it("a tainted session can write at most external_claim", () => {
    expect(applyLabelCeiling(proposal(), tainted)).toBe("external_claim");
    expect(
      applyLabelCeiling(
        proposal({ epistemic: "user_stated", provenance: [{ kind: "message", ref: "msg_000001" }] }),
        tainted,
      ),
    ).toBe("external_claim");
    expect(applyLabelCeiling(proposal({ epistemic: "inferred" }), tainted)).toBe("inferred");
    expect(applyLabelCeiling(proposal({ epistemic: "forecast" }), tainted)).toBe("forecast");
  });

  it("user_stated needs a user message; observed needs an observed resource", () => {
    expect(
      applyLabelCeiling(
        proposal({ epistemic: "user_stated", provenance: [{ kind: "message", ref: "msg_000001" }] }),
        clean,
      ),
    ).toBe("user_stated");
    expect(
      applyLabelCeiling(
        proposal({ epistemic: "user_stated", provenance: [{ kind: "message", ref: "msg_999999" }] }),
        clean,
      ),
    ).toBe("inferred");
    expect(applyLabelCeiling(proposal({ provenance: [{ kind: "session", ref: "ses_000001" }] }), clean)).toBe(
      "inferred",
    );
    expect(applyLabelCeiling(proposal(), clean)).toBe("observed");
  });

  it("SC-13 groundwork: a forecast and an observation stay distinguishable when spoken", () => {
    const forecast = phraseWithLabel("forecast", "12 reports today");
    const observed = phraseWithLabel("observed", "Twelve reports have arrived.");
    expect(forecast).toMatch(/^Expected/);
    expect(observed).toBe("Twelve reports have arrived.");
    const all = EpistemicLabel.options.map((l) => phraseWithLabel(l, "x"));
    expect(new Set(all).size).toBe(EpistemicLabel.options.length);
  });
});

describe("supersession by subject key (§8.2)", () => {
  const id = (n: number) => `mem_${String(n).padStart(6, "0")}` as MemoryId;
  const first = planMemoryWrite(chum, undefined, proposal(), clean, id(1), T0);

  it("the first record for a subject is inserted", () => {
    expect(first.kind).toBe("insert");
    expect(first.kind === "insert" && first.supersedes).toBeUndefined();
  });

  it("a new statement supersedes the active record", () => {
    const active = first.record as MemoryRecord;
    const w = planMemoryWrite(
      chum,
      active,
      proposal({ statement: "Thirteen reports have arrived." }),
      clean,
      id(2),
      epochMs(T0 + 1),
    );
    expect(w).toMatchObject({ kind: "insert", supersedes: id(1) });
  });

  it("re-proposing the same statement and label is a no-op", () => {
    expect(planMemoryWrite(chum, first.record as MemoryRecord, proposal(), clean, id(3), T0).kind).toBe(
      "unchanged",
    );
  });

  it("a weaker label for the same statement still supersedes (the label changed)", () => {
    expect(planMemoryWrite(chum, first.record as MemoryRecord, proposal(), tainted, id(4), T0).kind).toBe(
      "insert",
    );
  });

  it("refuses an active record from another Chum or subject", () => {
    const other = { ...(first.record as MemoryRecord), chumId: "chum_000002" as ChumId };
    expect(() => planMemoryWrite(chum, other, proposal(), clean, id(5), T0)).toThrow(RangeError);
  });
});
