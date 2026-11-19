# ADR-0063: Targeted corrections

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: D-16, SPEC §9.5, INV-10, INV-11 · Step: S-112

## Context

A correction needs a target as well as a scope. A Chum can be learning while
more than one task exists, and an ordinary answer to a task can also describe
a permanent rule.

## Decision

The authenticated `conversation.correct` method takes a task, skill version or
preference subject. Explicit scope words in task-addressed chat use the same
path. The runtime asks for scope when a rule correction is unclear. The client
can submit the same correction with the user's explicit choice. A preference
with unclear scope becomes reversible `user_stated` memory with message
provenance.

A one-time correction is stored on the targeted task and appears in its brief
or continuation. The task must be queued, ready or waiting for input, so an
already running turn or action approval cannot race a correction.

A standing rule change starts a learning session and makes a draft copy of the
selected version with the user's correction and provenance. Its files and
fixtures can be read through the lesson gateway. The original version and
every existing task pin retain their identity.

## Consequences

Clients have a scope choice with no model dependency. Script changes belong in
the revision lesson. Draft previews are needed again for the new version.
