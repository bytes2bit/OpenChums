import { type IdGen, type IdKind, type IdTypes, makeId } from "@openchums/protocol";

/** Deterministic ids: `<prefix>_000001`, `<prefix>_000002`, … counted per kind. */
export class SequentialIds implements IdGen {
  private readonly counters = new Map<IdKind, number>();

  next<K extends IdKind>(kind: K): IdTypes[K] {
    const n = (this.counters.get(kind) ?? 0) + 1;
    this.counters.set(kind, n);
    return makeId(kind, String(n).padStart(6, "0"));
  }
}
