# ADR-0050 — Maintenance work and transcript retention

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-18, §7.1, §8.2, §15.2, §15.4, INV-15 · Step: S-093

## Context

§8.2 runs memory consolidation as `maintenance` sessions on a separate budget with separately reported usage, and §15.4 deletes session transcripts after 90 days while keeping outputs, provenance and audit. Nothing created maintenance work or deleted anything, and INV-15 forbids inference by an idle Chum, so maintenance cannot simply run on a timer.

## Decision

- **Housekeeping.** A plain-code service looks at every Chum when the runtime starts and every hour. It never calls a model.
- **When consolidation is due.** When a Chum that is not paused has written at least 20 memory records since its last consolidation task was planned, housekeeping queues a consolidation task. Its idempotency key holds the Chum's local date, so there is at most one a day. A Chum that writes nothing never consolidates (INV-15).
- **How it runs.** A task whose input carries `maintenance` runs in a `maintenance` session, records its usage under the `maintenance` category and carries its own budget (6 turns, 60,000 tokens), never drawn from execution work. Its route policy allows the base model only, without escalation: consolidation is routine work. The model consolidates with `chum.memory.search` and `chum.memory.propose`, so the usual validation, labels and supersession apply.
- **Retention.** A session that ended (closed or archived) at least 90 days ago loses its transcript: its messages and the `message.created` stream events that carried them are deleted, and a closed session becomes `archived`, in one transaction with a contentless audit entry (`retention.transcript_deleted`, session id and message count). The session record, task, actions, artifacts, workspace files, usage records, memory records (whose provenance keeps the message id) and audit log stay. Active and parked sessions are never touched.

## Consequences

Usage reports show maintenance apart from execution, per task and per Chum. A client that resumes the event stream from before a deleted transcript skips those message events; the sequence numbers of the remaining events are unchanged. Memory provenance can point to a message that no longer exists, which is the intended trade of deletion. Retention and the consolidation threshold are constants for now; making them configurable is a later configuration change.
