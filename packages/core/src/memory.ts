/**
 * Memory rules (§8.2, INV-11).
 *
 * - Ceilings: the runtime, not the session, decides how strong a label may be. Labels are ranked by evidential
 *   strength (observed > user_stated > external_claim > inferred); `forecast` is about the future and is never
 *   promoted. A proposal above its ceiling is lowered to the ceiling:
 *     · a tainted session writes at most `external_claim`;
 *     · `user_stated` needs a user message in the provenance, otherwise it becomes `inferred`;
 *     · `observed` needs an artifact or connector-resource provenance, otherwise it becomes `inferred`.
 * - Supersession: one active record per (chum, subject_key). A new statement supersedes the old record, which is
 *   kept for history. Re-proposing the identical statement and label changes nothing.
 */
import type {
  ChumId,
  EpistemicLabel,
  EpochMs,
  MemoryId,
  MemoryKind,
  MemoryRecord,
  MemoryScope,
  ProvenanceRef,
  SubjectKey,
} from "@openchums/protocol";

const STRENGTH: Readonly<Record<Exclude<EpistemicLabel, "forecast">, number>> = {
  observed: 3,
  user_stated: 2,
  external_claim: 1,
  inferred: 0,
};

export interface MemoryProposal {
  readonly kind: MemoryKind;
  readonly subjectKey: SubjectKey;
  readonly statement: string;
  readonly epistemic: EpistemicLabel;
  readonly provenance: readonly ProvenanceRef[];
  readonly scope: MemoryScope;
}

export interface ProposalSource {
  readonly tainted: boolean;
  /** Message ids in the provenance that the runtime knows are user-authored. */
  readonly userMessageIds: ReadonlySet<string>;
}

/** The label the runtime will store for a proposal. */
export function applyLabelCeiling(p: MemoryProposal, source: ProposalSource): EpistemicLabel {
  if (p.epistemic === "forecast") return "forecast";
  let label: Exclude<EpistemicLabel, "forecast"> = p.epistemic;
  const lower = (to: Exclude<EpistemicLabel, "forecast">) => {
    if (STRENGTH[label] > STRENGTH[to]) label = to;
  };
  if (
    label === "user_stated" &&
    !p.provenance.some((r) => r.kind === "message" && source.userMessageIds.has(r.ref))
  ) {
    lower("inferred");
  }
  if (
    label === "observed" &&
    !p.provenance.some((r) => r.kind === "artifact" || r.kind === "connector_resource")
  ) {
    lower("inferred");
  }
  if (source.tainted) lower("external_claim");
  return label;
}

export type MemoryWrite =
  | { readonly kind: "unchanged"; readonly record: MemoryRecord }
  | { readonly kind: "insert"; readonly record: MemoryRecord; readonly supersedes?: MemoryId };

/**
 * Applies a validated proposal against the currently active record for the same subject key.
 * The store performs the returned write in one transaction (the database enforces one active record).
 */
export function planMemoryWrite(
  chumId: ChumId,
  active: MemoryRecord | undefined,
  proposal: MemoryProposal,
  source: ProposalSource,
  id: MemoryId,
  now: EpochMs,
): MemoryWrite {
  if (
    active &&
    (active.chumId !== chumId || active.subjectKey !== proposal.subjectKey || active.supersededBy)
  ) {
    throw new RangeError("active record does not belong to this chum and subject key");
  }
  const epistemic = applyLabelCeiling(proposal, source);
  if (
    active &&
    active.statement === proposal.statement &&
    active.epistemic === epistemic &&
    active.kind === proposal.kind
  ) {
    return { kind: "unchanged", record: active };
  }
  const record: MemoryRecord = {
    id,
    chumId,
    kind: proposal.kind,
    subjectKey: proposal.subjectKey,
    statement: proposal.statement,
    epistemic,
    provenance: [...proposal.provenance],
    scope: proposal.scope,
    createdAt: now,
  };
  return active ? { kind: "insert", record, supersedes: active.id } : { kind: "insert", record };
}

/**
 * How the Chum must phrase a record so its label survives into what it says (INV-11, §8.2 "Speaking").
 * Observations are stated plainly; everything else is marked.
 */
export function phraseWithLabel(label: EpistemicLabel, statement: string, source?: string): string {
  switch (label) {
    case "observed":
      return statement;
    case "user_stated":
      return `You told me: ${statement}`;
    case "external_claim":
      return `${source ? `According to ${source}` : "According to an outside source"}: ${statement}`;
    case "inferred":
      return `I infer (not confirmed): ${statement}`;
    case "forecast":
      return `Expected (not yet observed): ${statement}`;
  }
}
