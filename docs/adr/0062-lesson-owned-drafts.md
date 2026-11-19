# ADR-0062: Lesson-owned drafts

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: SPEC §7.1, §9.4, INV-10 · Step: S-111

## Context

Skills on disk are immutable. Learning needs to revise and exercise proposed files
without changing the version another session may be executing.

## Decision

The learning gateway saves an entire UTF-8 package snapshot with a new version number
and a runtime-assigned reference to the root session of the lesson. The runtime generates
the frontmatter and metadata, validates portable package paths, and uses the skill
store's content hash. Only the active foreground lesson may save or preview its draft.
Continuations inherit the root through the stored session lineage. Draft previews use
the regular worker gate and the lesson's own workspace. Their outputs are compared
with the expected files in that workspace. The lesson sees read-only connector tools.

## Consequences

Clients can list and inspect the same immutable snapshots. Parking a lesson removes
its ability to preview until resumed. A draft preview tests declared behavior on
fixtures. Publication and the provenance required for verification are handled in S-113.
