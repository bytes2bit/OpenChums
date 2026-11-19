# ADR-0056: Morning briefing on first contact

- Status: Accepted (default, reversible)
- Date: 2026-11-19
- Decision IDs: §14.2, INV-11, INV-15 · Step: S-103

The owner selects Chums in `[runtime] briefing_chums = ["chum_…"]` in the daemon's
`config.toml`. The first accepted user message, including a status question or task answer,
queues a briefing for the Chum's local date. The message and the task are stored in the same
transaction. A durable key scoped to the Chum and local date deduplicates contacts across
clients and restarts. Enabling the setting leaves the ordinary message route in place.

The coordinator runs the briefing as a separate task. Its brief includes a bounded snapshot of
unfinished work and blockers. The session can search memory for established routines and use
authorized read tools for mail and calendar. The gateway exposes only tools classified as
`read` to the briefing. Mail and calendar are exercised with in-process test connectors until M7.

The turn returns separate JSON fields for the sections of the briefing. The runtime formats
forecast entries as expectations and requires a source citation for each arrival entry. The
session is responsible for grounding each citation in the read results. A malformed answer
fails the task with a plain-language reason. On success the rendered briefing is a Chum message
in the shared history and event stream, committed with the task outcome.
