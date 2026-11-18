# ADR-0048 — Memory retrieval at session start

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: §8.1, §8.2, INV-06, INV-11, INV-16 · Step: S-091

## Context

Sessions could propose and search memory through `chum.memory.propose` and `chum.memory.search` (S-052), but nothing put remembered facts into a session's context: a session found a fact only if it thought to search. §8.2 fixes the ranking (full-text search, recency and use) but not what a session searches by, how many records it gets, or how a record's scope limits who sees it.

## Decision

- **When.** Memories are retrieved once, when a session's first turn is sent, as part of the changing suffix (ADR-0047). A running session searches with `chum.memory.search`.
- **Query.** The task's title, the goal and open questions of the handoff note it continues, and the user's messages that first turn delivers. Nothing else (no dialogue, no instructions), so the query depends on the work, not on history. An empty query retrieves nothing.
- **Selection.** The store's ranked search over active records reads at most 48 hits; the runtime keeps those in scope and takes at most 12 in rank order. The 1,200-token memories budget trims further. Superseded records never appear.
- **Scope.** `chum` records reach every session of that Chum. `responsibility:<id>` records reach a task fired by one of that responsibility's triggers, `skill:<name>` records a task pinned to that skill. Sessions without a task (conversation, learning, maintenance) see every scope of their own Chum. No session ever sees another Chum's records (INV-16).
- **Use.** Retrieved records are marked used, which ranks them higher in later searches (§8.2).
- **Labels.** Each record appears with its epistemic label and first provenance reference; the session instructions say how each label must be spoken (INV-11).

## Consequences

A fact stated in one session reaches a later, unrelated session when its work shares words with the fact. Retrieval is lexical: a fact phrased differently from the task is missed until an embedding index exists (§8.2 allows one behind the same interface). The packet's size stays bounded by the limits and budget, whatever the number of records (INV-06, SC-12 in S-095).

## Revision (S-095)

SC-12 showed unrelated history entering the packet: the query's function words ("the", "of") matched almost every record, so a routine's packet grew with the number of unrelated records until the retrieval limit filled. Full-text queries (retrieval and `chum.memory.search`) now keep only content words: words of at least three characters that are not English or French function words. A query left with no content word retrieves nothing.
